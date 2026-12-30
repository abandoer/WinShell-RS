//! Windows Push Notification Platform (WPN) toast capture.
//!
//! WinShell replaces `explorer.exe` as the interactive shell, so the native
//! Action Center UI that normally consumes WPN notifications is not running.
//! Third-party apps still publish their toasts through Windows' public
//! `ToastNotificationManager` / Windows App SDK APIs into the per-user WPN
//! store (`%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db`);
//! this module reads that store (read-only, via the inbox `winsqlite3.dll`)
//! and converts the toast XML into the same `TrayNotification` model used by
//! `Shell_NotifyIcon` balloons.
//!
//! Only documented / inspectable local data is read:
//! * the WPN SQLite database is opened read-only (`SQLITE_OPEN_READONLY`),
//! * `winsqlite3.dll` is loaded dynamically so the MinGW toolchain needs no
//!   import library,
//! * app display names come from `shell:AppsFolder` and icons are extracted by
//!   the host through `win-fs` using the same Shell item.
//!
//! Dismissed notification IDs live in a small per-user state file so "clear
//! all"/per-notification dismissal stays idempotent while the WPN database
//! itself is left untouched (WpnUserService owns all writes to it).

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, RRF_RT_REG_DWORD,
    RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::PCWSTR;

use crate::tray_icons::{NotificationAction, TrayNotification};

const FILETIME_UNIX_EPOCH: i64 = 116_444_736_000_000_000;
const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;

type SqliteOpenV2 =
    unsafe extern "system" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type SqlitePrepareV2 = unsafe extern "system" fn(
    *mut c_void,
    *const c_char,
    c_int,
    *mut *mut c_void,
    *mut *mut c_char,
) -> c_int;
type SqliteStep = unsafe extern "system" fn(*mut c_void) -> c_int;
type SqliteColumnInt64 = unsafe extern "system" fn(*mut c_void, c_int) -> i64;
type SqliteColumnText = unsafe extern "system" fn(*mut c_void, c_int) -> *const u8;
type SqliteColumnBlob = unsafe extern "system" fn(*mut c_void, c_int) -> *const c_void;
type SqliteColumnBytes = unsafe extern "system" fn(*mut c_void, c_int) -> c_int;
type SqliteFinalize = unsafe extern "system" fn(*mut c_void) -> c_int;
type SqliteClose = unsafe extern "system" fn(*mut c_void) -> c_int;
type SqliteBusyTimeout = unsafe extern "system" fn(*mut c_void, c_int) -> c_int;

unsafe extern "system" {
    fn LoadLibraryW(filename: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[derive(Clone, Copy)]
struct SqliteApi {
    open_v2: SqliteOpenV2,
    prepare_v2: SqlitePrepareV2,
    step: SqliteStep,
    column_int64: SqliteColumnInt64,
    column_text: SqliteColumnText,
    column_blob: SqliteColumnBlob,
    column_bytes: SqliteColumnBytes,
    finalize: SqliteFinalize,
    close: SqliteClose,
    busy_timeout: SqliteBusyTimeout,
}

static SQLITE_API: OnceLock<Option<SqliteApi>> = OnceLock::new();

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn load_sqlite_api() -> Option<SqliteApi> {
    *SQLITE_API.get_or_init(|| unsafe {
        let dll = wide("winsqlite3.dll");
        let module = LoadLibraryW(dll.as_ptr());
        if module.is_null() {
            return None;
        }
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let proc = GetProcAddress(module, concat!($name, "\0").as_ptr().cast());
                if proc.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, $ty>(proc)
            }};
        }
        Some(SqliteApi {
            open_v2: sym!("sqlite3_open_v2", SqliteOpenV2),
            prepare_v2: sym!("sqlite3_prepare_v2", SqlitePrepareV2),
            step: sym!("sqlite3_step", SqliteStep),
            column_int64: sym!("sqlite3_column_int64", SqliteColumnInt64),
            column_text: sym!("sqlite3_column_text", SqliteColumnText),
            column_blob: sym!("sqlite3_column_blob", SqliteColumnBlob),
            column_bytes: sym!("sqlite3_column_bytes", SqliteColumnBytes),
            finalize: sym!("sqlite3_finalize", SqliteFinalize),
            close: sym!("sqlite3_close", SqliteClose),
            busy_timeout: sym!("sqlite3_busy_timeout", SqliteBusyTimeout),
        })
    })
}

fn reg_dword(subkey: &str, name: &str) -> Option<u32> {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (rc.0 == 0).then_some(value)
}

fn set_reg_dword(subkey: &str, name: &str, value: u32) -> bool {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut hkey = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if rc.0 != 0 {
        return false;
    }
    let bytes = value.to_le_bytes();
    let rc = unsafe {
        RegSetValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            Some(0),
            REG_DWORD,
            Some(bytes.as_slice()),
        )
    };
    let _ = unsafe { RegCloseKey(hkey) };
    rc.0 == 0
}

fn env_bool(name: &str) -> Option<bool> {
    std::env::var(name).ok().and_then(|value| {
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        }
    })
}

fn wpn_log(message: &str) {
    let Ok(path) = std::env::var("WIN_SHELL_NOTIFICATION_LOG") else {
        return;
    };
    if path.trim().is_empty() {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write as _;
        let _ = writeln!(file, "{message}");
    }
}

/// Persistent WinShell Do Not Disturb toggle
/// (`HKCU\Software\WinShell-RS\Notifications\DoNotDisturb`).  Native Windows
/// calls this Focus Assist; WinShell keeps its own persisted flag so the bell
/// panel toggle, toast banners and the notification center all agree.
pub fn dnd_enabled() -> bool {
    if let Some(value) = env_bool("WIN_SHELL_NOTIFICATION_DND") {
        return value;
    }
    reg_dword("Software\\WinShell-RS\\Notifications", "DoNotDisturb") == Some(1)
}

pub fn set_dnd_enabled(enabled: bool) -> bool {
    if env_bool("WIN_SHELL_NOTIFICATION_DND").is_some() {
        // Hidden-desktop probes can force DND via the environment without
        // touching the real user's saved preference.
        return true;
    }
    set_reg_dword(
        "Software\\WinShell-RS\\Notifications",
        "DoNotDisturb",
        u32::from(enabled),
    )
}

/// Whether Windows' global "Get notifications from apps and other senders"
/// switch allows toasts. Absent values mean enabled (Windows default).
pub fn system_notifications_enabled() -> bool {
    if let Some(value) = env_bool("WIN_SHELL_SYSTEM_TOASTS_ENABLED") {
        return value;
    }
    if reg_dword(
        "Software\\Policies\\Microsoft\\Windows\\CurrentVersion\\PushNotifications",
        "NoToastApplicationNotification",
    ) == Some(1)
    {
        return false;
    }
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings",
        "NOC_GLOBAL_SETTING_TOASTS_ENABLED",
    ) != Some(0)
}

/// Parsed subset of a toast XML payload that WinShell renders and activates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedToast {
    pub title: String,
    pub body: String,
    pub launch: String,
    pub activation_type: String,
    pub header_title: String,
    pub actions: Vec<NotificationAction>,
    pub banner_timeout_ms: i64,
}

fn collect_text(node: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for descendant in node.descendants() {
        if descendant.is_text()
            && let Some(text) = descendant.text()
        {
            out.push_str(text);
        }
    }
    out
}

fn attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attribute(name)
}

/// Parses the toast XML stored in `Notification.Payload`.
///
/// Supports `ToastGeneric` (Win10/11 modern toasts) and the classic
/// `ToastText*` / `ToastImageAndText*` templates, plus click activation,
/// conversation header titles and action buttons.  `placement="contextMenu"`
/// actions are ignored because they are not inline buttons on the toast card.
pub fn parse_toast_payload(xml: &str) -> Option<ParsedToast> {
    let doc = roxmltree::Document::parse(xml.trim().trim_end_matches('\0')).ok()?;
    let root = doc.root_element();
    let launch = attr(root, "launch").unwrap_or("").trim().to_string();
    let activation_type = attr(root, "activationType")
        .unwrap_or("foreground")
        .trim()
        .to_string();
    let duration = attr(root, "duration")
        .unwrap_or("short")
        .trim()
        .to_ascii_lowercase();
    let scenario = attr(root, "scenario")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let banner_timeout_ms = if matches!(scenario.as_str(), "reminder" | "alarm" | "incomingcall") {
        0
    } else if duration == "long" {
        25_000
    } else {
        6_000
    };

    let binding = root
        .descendants()
        .find(|node| {
            node.is_element()
                && node.tag_name().name().eq_ignore_ascii_case("binding")
                && node
                    .attribute("template")
                    .is_some_and(|value| value.eq_ignore_ascii_case("ToastGeneric"))
        })
        .or_else(|| {
            root.descendants().find(|node| {
                node.is_element() && node.tag_name().name().eq_ignore_ascii_case("binding")
            })
        });

    let mut texts = Vec::new();
    if let Some(binding) = binding {
        for node in binding
            .children()
            .filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("text"))
        {
            let text = collect_text(node).trim().to_string();
            if !text.is_empty() {
                texts.push(text);
            }
        }
    }
    if texts.is_empty() {
        for node in root
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("text"))
        {
            let text = collect_text(node).trim().to_string();
            if !text.is_empty() {
                texts.push(text);
            }
        }
    }
    let title = texts.first().cloned().unwrap_or_default();
    let body = texts.iter().skip(1).cloned().collect::<Vec<_>>().join("\n");
    if title.is_empty() && body.is_empty() {
        return None;
    }

    let header_title = root
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("header"))
        .find_map(|node| {
            node.attribute("title")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let mut actions = Vec::new();
    for action in root
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name().eq_ignore_ascii_case("action"))
    {
        if action
            .attribute("placement")
            .is_some_and(|value| value.eq_ignore_ascii_case("contextMenu"))
        {
            continue;
        }
        let label = action.attribute("content").unwrap_or("").trim();
        if label.is_empty() {
            continue;
        }
        actions.push(NotificationAction {
            label: label.to_string(),
            arguments: action
                .attribute("arguments")
                .unwrap_or("")
                .trim()
                .to_string(),
            activation_type: action
                .attribute("activationType")
                .unwrap_or("foreground")
                .trim()
                .to_string(),
        });
        if actions.len() >= 4 {
            break;
        }
    }

    Some(ParsedToast {
        title,
        body,
        launch,
        activation_type,
        header_title,
        actions,
        banner_timeout_ms,
    })
}

fn now_filetime() -> i64 {
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0);
    unix_ms
        .saturating_mul(10_000)
        .saturating_add(FILETIME_UNIX_EPOCH)
}

fn filetime_to_unix_ms(filetime: i64) -> i64 {
    (filetime - FILETIME_UNIX_EPOCH) / 10_000
}

fn time_label_from_filetime(filetime: i64) -> String {
    let filetime = if filetime > 0 {
        filetime
    } else {
        now_filetime()
    };
    let raw = FILETIME {
        dwLowDateTime: filetime as u32,
        dwHighDateTime: (filetime >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    if unsafe { FileTimeToSystemTime(&raw, &mut utc) }.is_err() {
        return "--:--".to_string();
    }
    let mut local = SYSTEMTIME::default();
    let converted = unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.is_ok()
        && local.wYear != 0;
    let time = if converted { local } else { utc };
    format!("{:02}:{:02}", time.wHour, time.wMinute)
}

#[derive(Default)]
struct AppNameCache {
    fetched_at: Option<Instant>,
    names: HashMap<String, String>,
}

static APP_NAMES: OnceLock<Mutex<AppNameCache>> = OnceLock::new();

fn known_system_app_name(aumid: &str) -> Option<&'static str> {
    let lower = aumid.to_ascii_lowercase();
    if lower.starts_with("windows.defender") {
        Some(win_locale::tr("Windows 安全中心"))
    } else if lower == "microsoft.windows.explorer" {
        Some(win_locale::tr("Windows 资源管理器"))
    } else {
        None
    }
}

/// Resolves an AUMID to the user-visible app name shown on native toasts.
/// `shell:AppsFolder` is the authoritative list Windows itself uses in Start
/// and Settings; its result is cached briefly because notifications arrive in
/// small bursts.
fn resolve_app_name(aumid: &str, header_title: &str) -> String {
    let trimmed = aumid.trim();
    if let Some(name) = known_system_app_name(trimmed) {
        return name.to_string();
    }
    if !trimmed.is_empty() {
        let key = trimmed.to_ascii_lowercase();
        let cache = APP_NAMES.get_or_init(|| Mutex::new(AppNameCache::default()));
        let refresh = {
            let guard = cache.lock().unwrap_or_else(|err| err.into_inner());
            match guard.fetched_at {
                None => true,
                Some(at) => at.elapsed() > Duration::from_secs(60),
            }
        };
        if refresh {
            let entries = crate::enumerate_apps_folder();
            let mut guard = cache.lock().unwrap_or_else(|err| err.into_inner());
            if !entries.is_empty() {
                guard.names = entries
                    .into_iter()
                    .filter(|entry| {
                        !entry.name.trim().is_empty() && !entry.target.trim().is_empty()
                    })
                    .map(|entry| (entry.target.to_ascii_lowercase(), entry.name))
                    .collect();
            }
            guard.fetched_at = Some(Instant::now());
        }
        let guard = cache.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(name) = guard.names.get(&key) {
            return name.clone();
        }
    }
    if !header_title.trim().is_empty() {
        return header_title.trim().to_string();
    }
    if !trimmed.is_empty() {
        trimmed.to_string()
    } else {
        win_locale::tr("应用").to_string()
    }
}

fn wpn_database_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("WIN_SHELL_WPN_DB")
        && !explicit.is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local)
            .join("Microsoft")
            .join("Windows")
            .join("Notifications")
            .join("wpndatabase.db"),
    )
}

struct WpnRow {
    id: i64,
    aumid: String,
    payload: String,
    arrival_filetime: i64,
    expiry_filetime: i64,
    toast_enabled: bool,
    banner_enabled: bool,
}

struct SqliteDb(*mut c_void);
impl Drop for SqliteDb {
    fn drop(&mut self) {
        if let Some(api) = load_sqlite_api() {
            unsafe {
                let _ = (api.close)(self.0);
            }
        }
    }
}

struct SqliteStmt(*mut c_void, SqliteFinalize);
impl Drop for SqliteStmt {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.1)(self.0);
        }
    }
}

fn read_wpn_rows() -> Result<Vec<WpnRow>, String> {
    let Some(path) = wpn_database_path() else {
        return Err(win_locale::tr("LOCALAPPDATA 不可用").to_string());
    };
    if !path.exists() {
        return Ok(Vec::new());
    }
    let Some(api) = load_sqlite_api() else {
        return Err(win_locale::tr("无法加载 winsqlite3.dll").to_string());
    };
    let path_text = path.to_string_lossy();
    let path_c = CString::new(path_text.as_bytes())
        .map_err(|_| win_locale::tr("无效数据库路径").to_string())?;
    let mut db: *mut c_void = ptr::null_mut();
    let rc = unsafe { (api.open_v2)(path_c.as_ptr(), &mut db, SQLITE_OPEN_READONLY, ptr::null()) };
    if rc != SQLITE_OK || db.is_null() {
        if !db.is_null() {
            unsafe {
                let _ = (api.close)(db);
            }
        }
        return Err(win_locale::tr_format!(
            "无法打开 WPN 数据库 (sqlite rc={rc})"
        ));
    }
    let _db_guard = SqliteDb(db);
    unsafe {
        let _ = (api.busy_timeout)(db, 250);
    }
    let query = c"SELECT n.Id, n.Payload, n.ArrivalTime, n.ExpiryTime,
                         COALESCE(h.PrimaryId, ''),
                         COALESCE(st.Value, 1),
                         COALESCE(sb.Value, 1)
                  FROM Notification n
                  LEFT JOIN NotificationHandler h ON h.RecordId = n.HandlerId
                  LEFT JOIN HandlerSettings st ON st.HandlerId = h.RecordId AND st.SettingKey = 's:toast'
                  LEFT JOIN HandlerSettings sb ON sb.HandlerId = h.RecordId AND sb.SettingKey = 's:banner'
                  WHERE n.Type = 'toast'
                  ORDER BY n.\"Order\" ASC, n.Id ASC";
    let mut stmt: *mut c_void = ptr::null_mut();
    let rc = unsafe {
        (api.prepare_v2)(
            db,
            query.as_ptr().cast::<c_char>(),
            -1,
            &mut stmt,
            ptr::null_mut(),
        )
    };
    if rc != SQLITE_OK || stmt.is_null() {
        if !stmt.is_null() {
            unsafe {
                let _ = (api.finalize)(stmt);
            }
        }
        return Err(win_locale::tr_format!(
            "无法查询 WPN 通知表 (sqlite rc={rc})"
        ));
    }
    let _stmt_guard = SqliteStmt(stmt, api.finalize);

    let col_text = |index: c_int| -> String {
        unsafe {
            let ptr = (api.column_text)(stmt, index);
            let len = (api.column_bytes)(stmt, index).max(0) as usize;
            if ptr.is_null() || len == 0 {
                return String::new();
            }
            String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
        }
    };
    let col_blob = |index: c_int| -> String {
        unsafe {
            let ptr = (api.column_blob)(stmt, index) as *const u8;
            let len = (api.column_bytes)(stmt, index).max(0) as usize;
            if ptr.is_null() || len == 0 {
                return String::new();
            }
            String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
        }
    };

    let mut rows = Vec::new();
    loop {
        let rc = unsafe { (api.step)(stmt) };
        if rc == SQLITE_DONE {
            break;
        }
        if rc != SQLITE_ROW {
            return Err(win_locale::tr_format!("读取 WPN 通知失败 (sqlite rc={rc})"));
        }
        let id = unsafe { (api.column_int64)(stmt, 0) };
        let payload = col_blob(1);
        let arrival_filetime = unsafe { (api.column_int64)(stmt, 2) };
        let expiry_filetime = unsafe { (api.column_int64)(stmt, 3) };
        let aumid = col_text(4);
        let toast_enabled = unsafe { (api.column_int64)(stmt, 5) } != 0;
        let banner_enabled = unsafe { (api.column_int64)(stmt, 6) } != 0;
        rows.push(WpnRow {
            id,
            aumid,
            payload,
            arrival_filetime,
            expiry_filetime,
            toast_enabled,
            banner_enabled,
        });
    }
    Ok(rows)
}

#[derive(Default)]
struct DismissedStore {
    loaded: bool,
    ids: HashSet<i64>,
}

static DISMISSED: OnceLock<Mutex<DismissedStore>> = OnceLock::new();

fn dismissed_state_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("WIN_SHELL_NOTIFICATION_STATE_FILE")
        && !explicit.is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(
        PathBuf::from(local)
            .join("win-shell-rs")
            .join("dismissed-windows-notifications.txt"),
    )
}

fn persist_dismissed(ids: &HashSet<i64>) -> bool {
    let Some(path) = dismissed_state_path() else {
        return false;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut sorted: Vec<i64> = ids.iter().copied().collect();
    sorted.sort_unstable();
    let contents = sorted
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&path, contents).is_ok()
}

fn with_dismissed<R>(f: impl FnOnce(&mut DismissedStore) -> R) -> R {
    let store = DISMISSED.get_or_init(|| Mutex::new(DismissedStore::default()));
    let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
    if !guard.loaded {
        guard.loaded = true;
        if let Some(path) = dismissed_state_path()
            && let Ok(text) = std::fs::read_to_string(path)
        {
            guard.ids.extend(
                text.lines()
                    .filter_map(|line| line.trim().parse::<i64>().ok())
                    .filter(|id| *id > 0),
            );
        }
    }
    f(&mut guard)
}

fn dismissed_snapshot() -> HashSet<i64> {
    with_dismissed(|store| store.ids.clone())
}

/// Marks one WPN notification as dismissed/cleared in WinShell. The WPN
/// service still owns the underlying row; WinShell hides it persistently so
/// "clear all" stays cleared across shell restarts.
pub fn dismiss_windows_notification(id: i64) {
    if id <= 0 {
        return;
    }
    with_dismissed(|store| {
        if store.ids.insert(id) {
            // Keep the state file bounded if the WPN id space runs for years.
            if store.ids.len() > 5000
                && let Some(cutoff) = store
                    .ids
                    .iter()
                    .copied()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .nth(3999)
            {
                store.ids.retain(|existing| *existing >= cutoff);
            }
            let ok = persist_dismissed(&store.ids);
            wpn_log(&format!("dismiss id={id} persisted={ok}"));
        }
    });
}

/// Marks every toast currently stored by WPN as dismissed.
pub fn clear_windows_notifications() -> Result<usize, String> {
    let mut rows = read_wpn_rows()?;
    rows.retain(|row| row.toast_enabled);
    let ids: Vec<i64> = rows.into_iter().map(|row| row.id).collect();
    with_dismissed(|store| {
        for id in &ids {
            store.ids.insert(*id);
        }
        let persisted = persist_dismissed(&store.ids);
        wpn_log(&format!("clear count={} persisted={persisted}", ids.len()));
    });
    Ok(ids.len())
}

/// Snapshot of Windows toast notifications visible in WinShell, sorted oldest
/// first. Returns `Err` when the WPN database or sqlite host cannot be read so
/// callers can keep their previous list instead of flashing empty.
pub fn windows_notifications_snapshot() -> Result<Vec<TrayNotification>, String> {
    let rows = read_wpn_rows()?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let dismissed = dismissed_snapshot();
    let now_ft = now_filetime();
    let system_enabled = system_notifications_enabled();
    let mut out = Vec::new();
    for row in rows {
        if !row.toast_enabled || dismissed.contains(&row.id) {
            continue;
        }
        if row.expiry_filetime > 0 && row.expiry_filetime <= now_ft {
            continue;
        }
        let Some(parsed) = parse_toast_payload(&row.payload) else {
            continue;
        };
        let source = resolve_app_name(&row.aumid, &parsed.header_title);
        let title = if parsed.title.trim().is_empty() {
            win_locale::tr("通知").to_string()
        } else {
            parsed.title
        };
        let body = parsed.body;
        out.push(TrayNotification {
            id: format!("win:{}", row.id),
            title,
            body,
            source,
            time_label: time_label_from_filetime(row.arrival_filetime),
            owner_exe: String::new(),
            app_id: row.aumid,
            launch: parsed.launch,
            activation_type: parsed.activation_type,
            actions: parsed.actions,
            arrival_ms: if row.arrival_filetime > 0 {
                filetime_to_unix_ms(row.arrival_filetime)
            } else {
                0
            },
            allow_banner: row.banner_enabled && system_enabled && !dnd_enabled(),
            banner_timeout_ms: parsed.banner_timeout_ms,
            is_windows_toast: true,
        });
    }
    out.sort_by(|a, b| {
        a.arrival_ms
            .cmp(&b.arrival_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

fn activate_app_target(aumid: &str) -> Result<(), String> {
    let aumid = aumid.trim();
    if aumid.is_empty() {
        return Err(win_locale::tr("通知没有关联应用").to_string());
    }
    let lower = aumid.to_ascii_lowercase();
    if lower.starts_with("windows.defender") {
        return crate::open_shell_target("windowsdefender://").map_err(|code| {
            win_locale::tr_format!("ShellExecute windowsdefender:// 失败 ({code})")
        });
    }
    let packaged = aumid.contains('!');
    if !packaged {
        let shell_target = format!("shell:AppsFolder\\{aumid}");
        if crate::open_shell_target(&shell_target).is_ok() {
            return Ok(());
        }
    }
    if crate::activate_packaged_app(aumid).is_ok() {
        return Ok(());
    }
    let shell_target = format!("shell:AppsFolder\\{aumid}");
    crate::open_shell_target(&shell_target)
        .map_err(|code| win_locale::tr_format!("无法打开通知所属应用 {aumid}（错误 {code}）"))
}

/// Activates the app/URI associated with a native toast (clicking its body).
pub fn activate_windows_notification(notification: &TrayNotification) -> Result<(), String> {
    if !notification.is_windows_toast {
        return Err(win_locale::tr("仅 Windows 原生 Toast 支持激活").to_string());
    }
    let launch = notification.launch.trim();
    let activation_type = notification.activation_type.as_str();
    let looks_like_uri = launch.contains("://") || launch.starts_with("ms-");
    if !launch.is_empty() && (activation_type.eq_ignore_ascii_case("protocol") || looks_like_uri) {
        match crate::open_shell_target(launch) {
            Ok(()) => return Ok(()),
            Err(code) => {
                wpn_log(&format!(
                    "activate protocol failed launch={launch:?} code={code} fallback=aumid"
                ));
            }
        }
    }
    activate_app_target(&notification.app_id)
}

/// Activates one inline toast action button.
pub fn activate_notification_action(
    action: &NotificationAction,
    app_id: &str,
) -> Result<(), String> {
    let activation = action.activation_type.trim();
    let arguments = action.arguments.trim();
    if activation.eq_ignore_ascii_case("system") {
        // System "dismiss" actions are handled by the caller's dismissal path.
        return Ok(());
    }
    if activation.eq_ignore_ascii_case("protocol") && !arguments.is_empty() {
        return crate::open_shell_target(arguments)
            .map_err(|code| win_locale::tr_format!("ShellExecute {arguments} 失败 ({code})"));
    }
    activate_app_target(app_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toast_generic_title_body_launch_and_actions() {
        let xml = r#"<toast launch="workbuddy-ai://task-notification?sessionId=42" activationType="protocol" duration="long">
            <visual><binding template="ToastGeneric">
                <text>任务已完成</text>
                <text>分离国内外版数据并防止更新合并</text>
            </binding></visual>
            <actions>
                <action content="打开任务" arguments="workbuddy-ai://task/42" activationType="protocol"/>
                <action content="忽略" arguments="dismiss" activationType="system"/>
                <action content="减少通知查看" arguments="ms-settings:notifications" activationType="protocol" placement="contextMenu"/>
            </actions>
        </toast>"#;
        let parsed = parse_toast_payload(xml).expect("toast parses");
        assert_eq!(parsed.title, "任务已完成");
        assert_eq!(parsed.body, "分离国内外版数据并防止更新合并");
        assert_eq!(
            parsed.launch,
            "workbuddy-ai://task-notification?sessionId=42"
        );
        assert_eq!(parsed.activation_type, "protocol");
        assert_eq!(parsed.banner_timeout_ms, 25_000);
        assert_eq!(parsed.actions.len(), 2);
        assert_eq!(parsed.actions[0].label, "打开任务");
        assert_eq!(parsed.actions[1].activation_type, "system");
    }

    #[test]
    fn parses_defender_toast_with_header_and_skips_context_menu() {
        let xml = r#"<toast duration="short" launch="439#enable&amp;av&amp;火绒安全软件" activationType="background">
            <visual><binding template="ToastGeneric">
                <text id="1">启用病毒防护</text><text id="2"></text>
            </binding></visual>
            <actions>
                <action activationType="protocol" placement="contextMenu" arguments="windowsdefender://settings" content="减少通知查看"/>
                <action activationType="system" content="关闭" arguments="dismiss"/>
            </actions>
            <header activationType="protocol" id="defender" title="Windows 安全中心" arguments=""/>
        </toast>"#;
        let parsed = parse_toast_payload(xml).expect("defender toast parses");
        assert_eq!(parsed.title, "启用病毒防护");
        assert_eq!(parsed.body, "");
        assert_eq!(parsed.header_title, "Windows 安全中心");
        assert_eq!(parsed.actions.len(), 1);
        assert_eq!(parsed.actions[0].label, "关闭");
        assert_eq!(parsed.banner_timeout_ms, 6_000);
    }

    #[test]
    fn parses_legacy_text_template_and_rejects_blank_toast() {
        let xml = r#"<toast>
            <visual><binding template="ToastText02">
                <text id="1">旧版标题</text><text id="2">旧版正文</text>
            </binding></visual>
        </toast>"#;
        let parsed = parse_toast_payload(xml).expect("legacy toast parses");
        assert_eq!(parsed.title, "旧版标题");
        assert_eq!(parsed.body, "旧版正文");
        assert_eq!(parsed.activation_type, "foreground");
        assert!(parse_toast_payload("<toast><visual/></toast>").is_none());
        assert!(parse_toast_payload("not xml").is_none());
    }

    #[test]
    fn reminder_scenario_is_sticky_and_filetime_epoch_matches_unix() {
        let xml = r#"<toast scenario="reminder"><visual><binding template="ToastGeneric"><text>提醒</text></binding></visual></toast>"#;
        let parsed = parse_toast_payload(xml).unwrap();
        assert_eq!(parsed.banner_timeout_ms, 0);
        assert_eq!(filetime_to_unix_ms(FILETIME_UNIX_EPOCH), 0);
        assert_eq!(filetime_to_unix_ms(FILETIME_UNIX_EPOCH + 10_000), 1);
    }

    #[test]
    fn known_system_app_names_map_to_localized_labels() {
        assert_eq!(
            resolve_app_name("Windows.Defender.SecurityCenter", ""),
            "Windows 安全中心"
        );
    }

    #[test]
    fn reads_live_wpn_database_when_present() {
        if wpn_database_path().is_some_and(|path| path.exists()) {
            let rows = read_wpn_rows().expect("live WPN database is readable via winsqlite3");
            assert!(rows.iter().all(|row| row.id > 0));
        }
    }
}
