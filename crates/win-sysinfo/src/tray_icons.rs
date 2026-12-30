//! `Shell_TrayWnd` notification-area protocol (P4 slice).
//!
//! Applications register tray icons through `Shell_NotifyIcon`, which finds the
//! top-level window class `Shell_TrayWnd` and sends `WM_COPYDATA` with
//! `dwData = 1` and a `TRAYNOTIFYDATAW` payload:
//!
//! ```text
//! offset 0x00  DWORD  signature (0x34753423)
//! offset 0x04  DWORD  message   (NIM_ADD / NIM_MODIFY / NIM_DELETE / ...)
//! offset 0x08  ...    wire NOTIFYICONDATAW
//! ```
//!
//! Unlike the public `NOTIFYICONDATAW` struct, the wire payload uses **32-bit**
//! window/icon handle fields (`window_handle: u32`, `icon_handle: u32`,
//! `balloon_icon_handle: u32`) on every architecture, so its offsets differ
//! from the native 64-bit struct layout: `uID` is at nid+8, `uFlags` at nid+12,
//! `szTip` at nid+24, `dwState` at nid+280, `szInfo` at nid+288 and so on.
//! The preview host parses this wire layout defensively.
//!
//! The preview host creates its own hidden `Shell_TrayWnd` window **only when
//! no other one exists** (i.e. never while Explorer owns the interactive
//! desktop). The window runs a dedicated message-loop thread, parses icon
//! mutations into a thread-safe store, converts `HICON` payloads to PNG for
//! GPUI rendering, and broadcasts `TaskbarCreated` so applications re-register
//! icons that were added before the preview host started.
//!
//! Documented Win32 APIs only for the window plumbing (`RegisterClassExW`,
//! `CreateWindowExW`, `WM_COPYDATA`); the payload layout follows the public
//! reverse-engineering record of `TRAYNOTIFYDATAW`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Write;
use std::mem::size_of;
use std::process::Child;
use std::slice;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, HBITMAP, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MonitorFromPoint,
    MonitorFromWindow, SelectObject,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::{ExtractIconExW, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    ARW_HIDE, AllowSetForegroundWindow, CreateWindowExW, DI_NORMAL, DefWindowProcW,
    DeregisterShellHookWindow, DestroyIcon, DestroyWindow, DispatchMessageW, DrawIconEx,
    FindWindowW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowTextW,
    GetWindowThreadProcessId, HICON, HWND_BROADCAST, IsWindow, MINIMIZEDMETRICS,
    MINIMIZEDMETRICS_ARRANGE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterShellHookWindow, RegisterWindowMessageW, SM_CXSCREEN, SM_CXSMICON, SM_CYSCREEN,
    SPI_GETMINIMIZEDMETRICS, SPI_GETWORKAREA, SPI_SETMINIMIZEDMETRICS, SPIF_SENDCHANGE,
    SPIF_UPDATEINIFILE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowPos, SystemParametersInfoW, TranslateMessage,
    UnregisterClassW, WINDOW_EX_STYLE, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WNDCLASSEXW,
    WS_OVERLAPPED, WS_POPUP,
};

#[link(name = "user32")]
unsafe extern "system" {
    fn SetShellWindow(hwnd: HWND) -> i32;
    fn GetShellWindow() -> HWND;
    fn SetWindowsHookExW(
        idhook: i32,
        lpfn: *const c_void,
        hmod: *mut c_void,
        dwthreadid: u32,
    ) -> *mut c_void;
    fn UnhookWindowsHookEx(hhk: *mut c_void) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(hmod: *mut c_void, name: *const u8) -> *mut c_void;
    fn FreeLibrary(hmod: *mut c_void) -> i32;
}
use windows::core::{PCWSTR, w};

/// Signature at the start of a `TRAYNOTIFYDATAW` payload.
pub const TRAY_NOTIFY_SIGNATURE: u32 = 0x34753423;
/// `Shell_NotifyIcon` message codes.
pub const NIM_ADD: u32 = 0x0000_0000;
pub const NIM_MODIFY: u32 = 0x0000_0001;
pub const NIM_DELETE: u32 = 0x0000_0002;
pub const NIM_SETFOCUS: u32 = 0x0000_0003;
pub const NIM_SETVERSION: u32 = 0x0000_0004;

pub const NIF_MESSAGE: u32 = 0x0000_0001;
pub const NIF_ICON: u32 = 0x0000_0002;
pub const NIF_TIP: u32 = 0x0000_0004;
pub const NIF_STATE: u32 = 0x0000_0008;
pub const NIF_INFO: u32 = 0x0000_0010;
pub const NIF_GUID: u32 = 0x0000_0020;

pub const NIS_HIDDEN: u32 = 0x0000_0001;

/// Tray mouse/keyboard events sent to the owner window's callback message.
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
pub const WM_RBUTTONDOWN: u32 = 0x0204;
pub const WM_RBUTTONUP: u32 = 0x0205;
pub const WM_CONTEXTMENU: u32 = 0x007B;
/// `NOTIFYICON_VERSION_4` click events (WM_USER + n).
pub const NIN_SELECT: u32 = 0x0400;
pub const NIN_KEYSELECT: u32 = 0x0401;

/// Mouse gesture to replay to a notification icon owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClickKind {
    Left,
    DoubleClick,
    Right,
}

/// Native `Shell_TrayWnd` callback sequence (empirically verified against
/// Explorer on Windows 11): version 4 apps receive the raw mouse messages plus
/// the high-level event (`NIN_SELECT` after every left release, including the
/// first click of a double click; `WM_CONTEXTMENU` after right release).
/// Legacy apps receive only the raw mouse sequence, with `WM_LBUTTONDBLCLK`
/// replacing the second `WM_LBUTTONDOWN`.
pub fn tray_click_messages(version: u32, kind: TrayClickKind) -> &'static [u32] {
    if version >= 4 {
        match kind {
            TrayClickKind::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
            TrayClickKind::DoubleClick => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP, NIN_SELECT],
            TrayClickKind::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
        }
    } else {
        match kind {
            TrayClickKind::Left => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
            TrayClickKind::DoubleClick => &[WM_LBUTTONDBLCLK, WM_LBUTTONUP],
            TrayClickKind::Right => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
        }
    }
}

fn pack_tray_coords(x: i32, y: i32) -> usize {
    ((x as i16 as u16) as usize) | (((y as i16 as u16) as usize) << 16)
}

fn tray_callback_params(version: u32, id: u32, message: u32, x: i32, y: i32) -> (usize, usize) {
    if version >= 4 {
        (
            pack_tray_coords(x, y),
            ((message & 0xffff) as usize) | (((id & 0xffff) as usize) << 16),
        )
    } else {
        (id as usize, message as usize)
    }
}

const CLASS_NAME: PCWSTR = w!("Shell_TrayWnd");

/// Error starting the preview tray protocol listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayError {
    /// A `Shell_TrayWnd` window already exists on this desktop (Explorer is
    /// running); the preview host must not create a competing window.
    AlreadyExists,
    /// RegisterClassExW failed with the given Win32 error code.
    RegisterClassFailed(u32),
    /// CreateWindowExW failed with the given Win32 error code.
    CreateWindowFailed(u32),
    /// The listener thread did not report readiness in time.
    Timeout,
}

impl std::fmt::Display for TrayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrayError::AlreadyExists => {
                write!(
                    f,
                    "{}",
                    win_locale::tr_format!(
                        "当前桌面已存在 Shell_TrayWnd（Explorer 正在运行），已跳过托盘协议监听"
                    )
                )
            }
            TrayError::RegisterClassFailed(code) => {
                write!(
                    f,
                    "{}",
                    win_locale::tr_format!("注册 Shell_TrayWnd 窗口类失败（错误 {code}）")
                )
            }
            TrayError::CreateWindowFailed(code) => {
                write!(
                    f,
                    "{}",
                    win_locale::tr_format!("创建 Shell_TrayWnd 消息窗口失败（错误 {code}）")
                )
            }
            TrayError::Timeout => {
                write!(f, "{}", win_locale::tr_format!("托盘协议监听线程启动超时"))
            }
        }
    }
}

/// Parsed `TRAYNOTIFYDATAW` notification icon event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayNotifyEvent {
    pub message: u32,
    pub cb_size: u32,
    pub owner_hwnd: usize,
    pub id: u32,
    pub flags: u32,
    pub callback_message: u32,
    pub icon: usize,
    pub tip: String,
    pub state: u32,
    pub state_mask: u32,
    pub version: u32,
    pub info: String,
    pub info_title: String,
    pub info_flags: u32,
    pub guid: [u8; 16],
    pub balloon_icon: usize,
}

/// `SHELLHOOK` notification code sent when a window is requesting attention
/// (`FlashWindow` / `FlashWindowEx` / denied `SetForegroundWindow`).
pub const HSHELL_FLASH: u32 = 0x8006;
/// `SHELLHOOK` window messages last until the application is activated; cap
/// stale entries defensively if the activation notification is missed.
const FLASH_DURATION: Duration = Duration::from_secs(15);
static SHELL_HOOK_MESSAGE: AtomicU32 = AtomicU32::new(0);

/// A window currently requesting user attention via `HSHELL_FLASH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlashEvent {
    pub hwnd: isize,
    pub pid: u32,
    pub exe_path: String,
    pub title: String,
}

struct FlashRecord {
    event: FlashEvent,
    expires_at: Instant,
}

fn shared_flashes() -> &'static Arc<Mutex<HashMap<isize, FlashRecord>>> {
    static FLASHES: OnceLock<Arc<Mutex<HashMap<isize, FlashRecord>>>> = OnceLock::new();
    FLASHES.get_or_init(|| Arc::new(Mutex::new(HashMap::new())))
}

/// Returns the `SHELLHOOK` message id and shell-hook code predicate.
pub fn is_shell_hook_flash(shell_hook_message: u32, msg: u32, wparam: usize) -> bool {
    shell_hook_message != 0 && msg == shell_hook_message && (wparam as u32) == HSHELL_FLASH
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn window_title_text(hwnd: isize) -> String {
    let mut buffer = [0u16; 512];
    let len = unsafe { GetWindowTextW(HWND(hwnd as *mut c_void), &mut buffer) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buffer[..len as usize])
    }
}

fn record_window_flash(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    let event = FlashEvent {
        hwnd,
        pid,
        exe_path: process_image_for_window(hwnd as usize),
        title: window_title_text(hwnd),
    };
    let mut flashes = shared_flashes().lock().unwrap_or_else(|e| e.into_inner());
    flashes.insert(
        hwnd,
        FlashRecord {
            event: event.clone(),
            expires_at: Instant::now() + FLASH_DURATION,
        },
    );
    drop(flashes);
    tray_log(&format!(
        "shellhook flash hwnd={hwnd} pid={pid} exe={:?} title={:?}",
        event.exe_path, event.title
    ));
}

/// Active attention requests, pruned of expired or destroyed windows.
pub fn flash_snapshot() -> Vec<FlashEvent> {
    let now = Instant::now();
    let mut flashes = shared_flashes().lock().unwrap_or_else(|e| e.into_inner());
    flashes.retain(|hwnd, record| {
        record.expires_at > now && unsafe { IsWindow(Some(HWND(*hwnd as *mut c_void))) }.as_bool()
    });
    let mut events: Vec<FlashEvent> = flashes
        .values()
        .map(|record| record.event.clone())
        .collect();
    events.sort_by_key(|event| event.hwnd);
    events
}

/// Removes a flash request when its window is activated or clicked.
pub fn clear_window_flash(hwnd: isize) {
    shared_flashes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&hwnd);
}

/// Clears every flash request owned by the given executable (case-insensitive).
pub fn clear_flash_for_exe(exe_path: &str) {
    if exe_path.is_empty() {
        return;
    }
    shared_flashes()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, record| !record.event.exe_path.eq_ignore_ascii_case(exe_path));
}

/// A notification icon currently registered with the preview tray host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayIconEntry {
    pub owner_hwnd: usize,
    pub id: u32,
    pub callback_message: u32,
    pub tip: String,
    pub png: Option<Vec<u8>>,
    /// True while the owner app sends a `NIF_ICON` frame with `hIcon = 0` (WeChat
    /// flashes its tray icon by alternating `hIcon` between 0 and a real handle).
    /// Explorer renders nothing for that frame instead of falling back to text.
    pub icon_blank: bool,
    pub hidden: bool,
    pub state: u32,
    pub version: u32,
    pub guid: Option<[u8; 16]>,
    pub info_title: String,
    pub info: String,
    pub info_flags: u32,
    /// Full image path of the owning process, resolved by the protocol host so
    /// user "show on taskbar / move into overflow" preferences survive app
    /// restarts and handle changes. Empty in pure parser unit tests.
    pub owner_exe: String,
    /// Unix-ms timestamp of the last attention-worthy change (blinking icon
    /// frame or `NIF_INFO` message). `0` means no attention request; the host
    /// renders a short orange blink after this timestamp.
    pub attention_at_ms: u64,
}

impl TrayIconEntry {
    /// Identity used to match modify/delete/version calls back to the entry.
    pub fn same_icon(&self, event: &TrayNotifyEvent) -> bool {
        // Many GUID-registered icons (Tauri / Electron / WinUI NotifyIcon)
        // send `guidItem` on NIM_MODIFY / NIM_SETVERSION / NIM_DELETE while
        // leaving NIF_GUID out of `uFlags` (the flag is documented as ignored
        // for those calls). Match any non-zero GUID carried by the event so
        // NIM_SETVERSION still upgrades the stored version to 4; otherwise the
        // callback falls back to legacy (wParam=uID, lParam=message) and apps
        // that require v4 (coordinates in wParam, notification code in lParam)
        // silently ignore both left and right clicks.
        if event.guid != [0u8; 16] {
            if self.guid == Some(event.guid) {
                return true;
            }
            if event.flags & NIF_GUID != 0 {
                return false;
            }
        }
        self.owner_hwnd == event.owner_hwnd && self.id == event.id
    }
}

/// An inline action button parsed from a Windows toast XML payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationAction {
    pub label: String,
    pub arguments: String,
    pub activation_type: String,
}

/// One notification shown in the WinShell notification center and taskbar
/// bell.  Produced from two sources:
/// * `Shell_NotifyIcon` `NIM_MODIFY` + `NIF_INFO` tray balloons (legacy), and
/// * the Windows Push Notification Platform database, which receives every
///   third-party WinRT / Windows App SDK / classic `ToastNotificationManager`
///   toast even when WinShell replaced `explorer.exe`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayNotification {
    /// Stable per-notification key (`tray:<seq>` or `win:<WPN id>`).
    pub id: String,
    pub title: String,
    pub body: String,
    pub source: String,
    pub time_label: String,
    /// Full image path of the tray icon owner, used by taskbar badges and
    /// per-app notification clearing. Empty when the owner could not be
    /// resolved (or for WPN toasts / parser tests).
    pub owner_exe: String,
    /// AppUserModelId for WPN toasts; empty for tray balloons.
    pub app_id: String,
    /// Protocol URI / arguments declared by the toast's click activation.
    pub launch: String,
    pub activation_type: String,
    pub actions: Vec<NotificationAction>,
    /// Arrival time in Unix milliseconds (used to merge both sources).
    pub arrival_ms: i64,
    /// Whether this notification may show a transient banner popup.
    pub allow_banner: bool,
    /// Auto-dismiss delay for the banner (0 = sticky until clicked/closed).
    pub banner_timeout_ms: i64,
    pub is_windows_toast: bool,
}

static TRAY_NOTIFICATION_SEQ: AtomicU64 = AtomicU64::new(0);

fn now_unix_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Formats the notification timestamp for display in the notification center.
pub fn format_notification_time(clock: crate::shell_windows::LocalClock) -> String {
    format!("{:02}:{:02}", clock.hour, clock.minute)
}

/// Extracts a user-visible notification from apply-time event data.
///
/// Empty bodies are ignored; empty titles fall back to “通知”; the source is
/// the owning icon's tooltip (or the event tip) with “托盘图标” as fallback.
pub fn notification_from_event(
    event: &TrayNotifyEvent,
    source_tip: &str,
    time_label: String,
) -> Option<TrayNotification> {
    if event.message != NIM_MODIFY || event.flags & NIF_INFO == 0 {
        return None;
    }
    let body = event.info.trim();
    if body.is_empty() {
        return None;
    }
    let title = event.info_title.trim();
    let source = if source_tip.trim().is_empty() {
        event.tip.trim()
    } else {
        source_tip.trim()
    };
    Some(TrayNotification {
        id: format!(
            "tray:{}",
            TRAY_NOTIFICATION_SEQ.fetch_add(1, Ordering::Relaxed)
        ),
        title: if title.is_empty() {
            win_locale::tr("通知").to_string()
        } else {
            title.to_string()
        },
        body: body.to_string(),
        source: if source.is_empty() {
            win_locale::tr("托盘图标").to_string()
        } else {
            source.to_string()
        },
        time_label,
        owner_exe: String::new(),
        app_id: String::new(),
        launch: String::new(),
        activation_type: String::new(),
        actions: Vec::new(),
        arrival_ms: now_unix_ms_i64(),
        allow_banner: false,
        banner_timeout_ms: 6000,
        is_windows_toast: false,
    })
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_utf16(data: &[u8], offset: usize, units: usize) -> String {
    let Some(full_end) = offset.checked_add(units.saturating_mul(2)) else {
        return String::new();
    };
    if offset >= data.len() {
        return String::new();
    }
    let end = full_end.min(data.len()) & !1;
    let mut words = Vec::with_capacity(units.min((end - offset) / 2));
    for chunk in data[offset..end].as_chunks::<2>().0 {
        let word = u16::from_le_bytes([chunk[0], chunk[1]]);
        if word == 0 {
            break;
        }
        words.push(word);
    }
    String::from_utf16_lossy(&words)
}

/// Parses the `lpData` bytes of a `WM_COPYDATA` (`dwData = 1`) tray message.
///
/// String fields are bounded by the actual buffer length so truncated legacy
/// `cbSize` payloads never panic; offsets follow the 32-bit wire layout emitted
/// by shell32 (`ShellTrayMessage` + wire `NotifyIconData`).
pub fn parse_tray_notify(data: &[u8]) -> Option<TrayNotifyEvent> {
    if data.len() < 8 {
        return None;
    }
    let signature = read_u32(data, 0)?;
    if signature != TRAY_NOTIFY_SIGNATURE {
        return None;
    }
    let message = read_u32(data, 4)?;
    let nid = &data[8..];
    if nid.len() < 24 {
        return None;
    }
    let cb_size = read_u32(nid, 0)?;
    let owner_hwnd = read_u32(nid, 4)? as usize;
    let id = read_u32(nid, 8)?;
    let flags = read_u32(nid, 12)?;
    let callback_message = read_u32(nid, 16)?;
    let icon = read_u32(nid, 20).unwrap_or(0) as usize;
    let tip = read_utf16(nid, 24, 128);
    let state = read_u32(nid, 280).unwrap_or(0);
    let state_mask = read_u32(nid, 284).unwrap_or(0);
    let info = read_utf16(nid, 288, 256);
    let version = read_u32(nid, 800).unwrap_or(0);
    let info_title = read_utf16(nid, 804, 64);
    let info_flags = read_u32(nid, 932).unwrap_or(0);
    let mut guid = [0u8; 16];
    if let Some(bytes) = nid.get(936..952) {
        guid.copy_from_slice(bytes);
    }
    let balloon_icon = read_u32(nid, 952).unwrap_or(0) as usize;
    Some(TrayNotifyEvent {
        message,
        cb_size,
        owner_hwnd,
        id,
        flags,
        callback_message,
        icon,
        tip,
        state,
        state_mask,
        version,
        info,
        info_title,
        info_flags,
        guid,
        balloon_icon,
    })
}

/// Applies a parsed event to the icon list. `png` is the already-converted
/// icon payload for add/modify calls that carry `NIF_ICON`.
pub fn apply_tray_event(
    icons: &mut Vec<TrayIconEntry>,
    event: &TrayNotifyEvent,
    png: Option<Vec<u8>>,
) -> bool {
    match event.message {
        NIM_ADD => {
            let has_guid = event.guid != [0u8; 16]
                && (event.flags & NIF_GUID != 0
                    || icons.iter().any(|entry| entry.guid == Some(event.guid)));
            let guid = has_guid.then_some(event.guid);
            let entry = TrayIconEntry {
                owner_hwnd: event.owner_hwnd,
                id: event.id,
                callback_message: event.callback_message,
                tip: event.tip.clone(),
                png,
                icon_blank: !has_guid && event.flags & NIF_ICON != 0 && event.icon == 0,
                hidden: event.flags & NIF_STATE != 0
                    && event.state_mask & NIS_HIDDEN != 0
                    && event.state & NIS_HIDDEN != 0,
                state: event.state,
                version: 0,
                guid,
                info_title: String::new(),
                info: String::new(),
                info_flags: 0,
                owner_exe: String::new(),
                attention_at_ms: 0,
            };
            if let Some(existing) = icons.iter_mut().find(|entry| entry.same_icon(event)) {
                let keep_png = existing.png.clone();
                let keep_tip = existing.tip.clone();
                let keep_exe = existing.owner_exe.clone();
                *existing = entry;
                if existing.png.is_none() {
                    existing.png = keep_png;
                }
                if existing.tip.trim().is_empty() {
                    existing.tip = keep_tip;
                }
                if existing.owner_exe.is_empty() {
                    existing.owner_exe = keep_exe;
                }
            } else {
                icons.push(entry);
            }
            true
        }
        NIM_MODIFY => {
            let Some(entry) = icons.iter_mut().find(|entry| entry.same_icon(event)) else {
                return false;
            };
            // Some GUID-based icons recreate their message window; keep the
            // callback handle fresh so clicks/right-clicks never target a dead HWND.
            if event.owner_hwnd != 0 && entry.owner_hwnd != event.owner_hwnd {
                entry.owner_hwnd = event.owner_hwnd;
            }
            if event.flags & NIF_MESSAGE != 0 {
                entry.callback_message = event.callback_message;
            }
            // App-driven icon swaps (WeChat alternates hIcon 0 <-> real handle
            // on its own timer) are rendered verbatim, without local orange
            // attention overlays. `NIF_INFO` balloons still use attention.
            if event.flags & NIF_ICON != 0 {
                if event.icon == 0 {
                    // WeChat alternates hIcon 0 <-> real handle for its own
                    // tray icon; keep that blank-frame behavior for HWND/UID
                    // icons, but never blank a GUID icon (Tailscale/walk sends
                    // icon payloads with hIcon = 0 and relies on NIM_MODIFY
                    // icon frames / cached snapshot/exe fallback).
                    entry.icon_blank = entry.guid.is_none();
                } else if let Some(png) = png {
                    entry.icon_blank = false;
                    entry.png = Some(png);
                } else {
                    entry.icon_blank = false;
                }
            }
            // Empty `szTip` updates (or app restarts sending bare NIM_MODIFY) must
            // not wipe a previously valid tooltip/friendly name.
            if event.flags & NIF_TIP != 0 && !event.tip.trim().is_empty() {
                entry.tip = event.tip.clone();
            }
            if event.flags & NIF_STATE != 0 {
                entry.state = (entry.state & !event.state_mask) | (event.state & event.state_mask);
                if event.state_mask & NIS_HIDDEN != 0 {
                    entry.hidden = event.state & NIS_HIDDEN != 0;
                }
            }
            if event.flags & NIF_INFO != 0 {
                entry.info_title = event.info_title.clone();
                entry.info = event.info.clone();
                entry.info_flags = event.info_flags;
                if !event.info.trim().is_empty() {
                    entry.attention_at_ms = unix_ms_now();
                }
            }
            true
        }
        NIM_DELETE => {
            let removed: Vec<(usize, u32)> = icons
                .iter()
                .filter(|entry| entry.same_icon(event))
                .map(|entry| (entry.owner_hwnd, entry.id))
                .collect();
            for (hwnd, icon_id) in removed {
                forget_tray_slot_rect(hwnd, icon_id);
            }
            let before = icons.len();
            icons.retain(|entry| !entry.same_icon(event));
            icons.len() != before
        }
        NIM_SETVERSION => {
            let index = icons
                .iter()
                .position(|entry| entry.same_icon(event))
                .or_else(|| {
                    // Some apps pass a zero GUID/uID on NIM_SETVERSION even
                    // though the icon was registered by GUID. If the owner has
                    // exactly one icon, upgrading that icon is unambiguous.
                    if event.guid != [0u8; 16] {
                        return None;
                    }
                    let mut matches = icons
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| entry.owner_hwnd == event.owner_hwnd)
                        .map(|(index, _)| index);
                    let first = matches.next()?;
                    matches.next().is_none().then_some(first)
                });
            let Some(entry) = index.and_then(|index| icons.get_mut(index)) else {
                return false;
            };
            entry.version = event.version;
            true
        }
        NIM_SETFOCUS => true,
        _ => false,
    }
}

fn prune_stale_icons_with(
    icons: &mut Vec<TrayIconEntry>,
    is_alive: impl Fn(usize) -> bool,
) -> usize {
    let before = icons.len();
    // Entries with a zero owner handle cannot be validated (some GUID-only
    // registrations omit hWnd); keep them. A non-zero owner whose window no
    // longer exists belongs to a crashed or force-terminated process and would
    // otherwise remain a permanently unclickable ghost icon.
    icons.retain(|entry| entry.owner_hwnd == 0 || is_alive(entry.owner_hwnd));
    before - icons.len()
}

/// Drops notification icons whose owner window has been destroyed. Windows
/// destroys the HWND of a process when it exits, even after `TerminateProcess`
/// without `WM_DESTROY` / `NIM_DELETE`; pruning here keeps the taskbar tray
/// from showing a dead icon and from showing two icons after the app restarts
/// with a fresh HWND.
pub fn prune_stale_icons(icons: &mut Vec<TrayIconEntry>) -> usize {
    prune_stale_icons_with(icons, |hwnd| unsafe {
        IsWindow(Some(HWND(hwnd as *mut c_void))).as_bool()
    })
}

/// Returns the user-configured double-click interval in milliseconds.
///
/// GPUI counts repeated clicks from its own `GetDoubleClickTime()` window, so
/// the host uses the same system value to keep transient tray UI (the overflow
/// flyout) alive long enough for a second click to arrive. Clamped to a sane
/// range so a bogus system value cannot stall the UI.
pub fn double_click_time_ms() -> u64 {
    let ms = unsafe { GetDoubleClickTime() } as u64;
    ms.clamp(100, 10_000)
}

/// Screen anchor of the last click delivered to a tray icon. `tray-icon`-based
/// apps (Tauri / Microsoft Rewards) call `Shell_NotifyIconGetRect` from their
/// callback and drop the click if it fails; returning a rect around the click
/// anchor keeps both the click event and the popup menu placement working.
type TrayClickAnchors = Mutex<HashMap<(u32, u32), (i32, i32)>>;

fn shared_tray_click_anchors() -> &'static TrayClickAnchors {
    static ANCHORS: OnceLock<TrayClickAnchors> = OnceLock::new();
    ANCHORS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember_tray_click_anchor(owner_hwnd: usize, id: u32, x: i32, y: i32) {
    let mut anchors = shared_tray_click_anchors()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if anchors.len() >= 256 && !anchors.contains_key(&(owner_hwnd as u32, id)) {
        anchors.clear();
    }
    anchors.insert((owner_hwnd as u32, id), (x, y));
}

/// Fixed screen slot rect `(left, top, right, bottom)` of each tray icon cell.
/// Unlike click anchors (which track the last click point), slot rects never
/// drift with cursor movement: `Shell_NotifyIconGetRect` returns this stable
/// slot rect so apps that position hover popups from icon geometry (WeChat's
/// Qt preview card among them) always anchor directly above their tray icon
/// instead of chasing a stale or mid-transition cursor coordinate.
type TraySlotRects = Mutex<HashMap<(u32, u32), (i32, i32, i32, i32)>>;

fn shared_tray_slot_rects() -> &'static TraySlotRects {
    static RECTS: OnceLock<TraySlotRects> = OnceLock::new();
    RECTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn register_tray_slot_rect(owner_hwnd: usize, id: u32, rect: (i32, i32, i32, i32)) {
    let (l, t, r, b) = rect;
    if r <= l || b <= t {
        return;
    }
    let mut rects = shared_tray_slot_rects()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if rects.len() >= 512 && !rects.contains_key(&(owner_hwnd as u32, id)) {
        rects.clear();
    }
    rects.insert((owner_hwnd as u32, id), (l, t, r, b));
}

pub fn tray_slot_rect(owner_hwnd: usize, id: u32) -> Option<(i32, i32, i32, i32)> {
    shared_tray_slot_rects()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(owner_hwnd as u32, id))
        .copied()
}

fn forget_tray_slot_rect(owner_hwnd: usize, id: u32) {
    shared_tray_slot_rects()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(owner_hwnd as u32, id));
}

type TrayFallbackRect = Mutex<Vec<(i32, i32, i32, i32)>>;

fn shared_tray_fallback_rect() -> &'static TrayFallbackRect {
    static FALLBACK: OnceLock<TrayFallbackRect> = OnceLock::new();
    FALLBACK.get_or_init(|| Mutex::new(Vec::new()))
}

/// Registers a stable tray-area fallback rectangle (e.g. the chevron slot)
/// used by `Shell_NotifyIconGetRect` when a specific icon has no exact cell
/// rect (such as an icon tucked inside the closed overflow flyout). Keeping
/// this anchored inside the taskbar tray area prevents apps like WeChat from
/// placing hover popups at `(0,0)` or at an unrelated cursor position.
/// Multiple monitor rects are retained and resolved per query window monitor.
pub fn register_tray_fallback_slot_rect(rect: (i32, i32, i32, i32)) {
    let (l, t, r, b) = rect;
    if r <= l || b <= t {
        return;
    }
    let mut slots = shared_tray_fallback_rect()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !slots.contains(&rect) {
        if slots.len() >= 16 {
            slots.remove(0);
        }
        slots.push(rect);
    }
}

fn tray_fallback_slot_rect(query_hwnd: u32) -> Option<(i32, i32, i32, i32)> {
    let slots = shared_tray_fallback_rect()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if slots.is_empty() {
        return None;
    }
    let hwnd = HWND(query_hwnd as usize as *mut c_void);
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    slots
        .iter()
        .copied()
        .find(|&(l, t, r, b)| {
            let pt = POINT {
                x: (l + r) / 2,
                y: (t + b) / 2,
            };
            unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) == monitor }
        })
        .or_else(|| slots.first().copied())
}

fn pack_rect_pair(low: i32, high: i32) -> isize {
    let low = (low as i16 as u16) as u32;
    let high = (high as i16 as u16) as u32;
    (low | (high << 16)) as i32 as isize
}

/// Live primary taskbar edge/rect reported to `SHAppBarMessage`
/// (`ABM_GETTASKBARPOS`). Edge encoding matches Win32 `ABE_*`:
/// 0 = left, 1 = top, 2 = right, 3 = bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TrayTaskbarGeometry {
    edge: u32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

static TRAY_PROTOCOL_WINDOW: AtomicIsize = AtomicIsize::new(0);

fn taskbar_geometry_slot() -> &'static Mutex<Option<TrayTaskbarGeometry>> {
    static SLOT: OnceLock<Mutex<Option<TrayTaskbarGeometry>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Publishes the live primary taskbar edge/rect from the WinShell taskbar.
/// Used to answer the `SHAppBarMessage(ABM_GETTASKBARPOS)` protocol query and
/// to keep the hidden `Shell_TrayWnd` protocol window's rect in sync (WeChat
/// uses `FindWindow("Shell_TrayWnd")` + `GetWindowRect` as a secondary taskbar
/// check; keeping the window hidden and positioned at the taskbar strip matches
/// Explorer without ever covering or stealing input from the real taskbar).
pub fn register_tray_taskbar_geometry(edge: i32, left: i32, top: i32, right: i32, bottom: i32) {
    if right <= left || bottom <= top {
        return;
    }
    let geometry = TrayTaskbarGeometry {
        edge: edge.clamp(0, 3) as u32,
        left,
        top,
        right,
        bottom,
    };
    {
        let mut slot = taskbar_geometry_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *slot == Some(geometry) {
            return;
        }
        *slot = Some(geometry);
    }
    let hwnd = TRAY_PROTOCOL_WINDOW.load(Ordering::SeqCst);
    if hwnd != 0 {
        sync_tray_protocol_window_rect(hwnd, geometry);
    }
}

/// Positions the hidden `Shell_TrayWnd` protocol window over the live taskbar
/// strip without activating or showing it.
fn sync_tray_protocol_window_rect(hwnd: isize, geometry: TrayTaskbarGeometry) {
    unsafe {
        let _ = SetWindowPos(
            HWND(hwnd as *mut c_void),
            None,
            geometry.left,
            geometry.top,
            geometry.right - geometry.left,
            geometry.bottom - geometry.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW,
        );
    }
}

/// Applies the already-published taskbar geometry to a newly created protocol
/// window. `register_tray_taskbar_geometry` may run before the tray thread has
/// created `Shell_TrayWnd`; without this catch-up the window keeps its default
/// 0x0-or-minimum rect and WeChat's `FindWindow` + `GetWindowRect` taskbar
/// check fails (pushing hover bubbles to the top-left corner).
fn sync_new_tray_protocol_window(hwnd: isize) {
    let geometry = *taskbar_geometry_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(geometry) = geometry {
        sync_tray_protocol_window_rect(hwnd, geometry);
    }
}

/// Fallback taskbar geometry derived from the work area and primary screen
/// when the host has not published a live taskbar rect yet.
fn fallback_taskbar_geometry() -> Option<TrayTaskbarGeometry> {
    let mut wa = RECT::default();
    let has_wa = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut wa as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
        && wa.right > wa.left
        && wa.bottom > wa.top;
    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    if screen_w <= 0 || screen_h <= 0 {
        return None;
    }
    if has_wa {
        if wa.bottom < screen_h {
            return Some(TrayTaskbarGeometry {
                edge: 3,
                left: wa.left,
                top: wa.bottom,
                right: wa.right,
                bottom: screen_h,
            });
        }
        if wa.top > 0 {
            return Some(TrayTaskbarGeometry {
                edge: 1,
                left: 0,
                top: 0,
                right: screen_w,
                bottom: wa.top,
            });
        }
        if wa.left > 0 {
            return Some(TrayTaskbarGeometry {
                edge: 0,
                left: 0,
                top: wa.top,
                right: wa.left,
                bottom: wa.bottom,
            });
        }
        if wa.right < screen_w {
            return Some(TrayTaskbarGeometry {
                edge: 2,
                left: wa.right,
                top: wa.top,
                right: screen_w,
                bottom: wa.bottom,
            });
        }
    }
    // Auto-hidden taskbar (work area covers the full screen): keep a bottom
    // strip so AppBar consumers still treat the taskbar as present.
    Some(TrayTaskbarGeometry {
        edge: 3,
        left: 0,
        top: screen_h - 48,
        right: screen_w,
        bottom: screen_h,
    })
}

fn current_taskbar_geometry() -> Option<TrayTaskbarGeometry> {
    taskbar_geometry_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .or_else(fallback_taskbar_geometry)
}

/// Writes the taskbar edge/rect into the 40-byte shared payload returned by
/// `shcore.dll` ordinal 184 (the shell maps a caller-local copy of the
/// `APPBARDATA` object there; only offsets 12..32 are ours to fill).
fn write_appbar_get_taskbar_pos(payload: &mut [u8], geometry: &TrayTaskbarGeometry) -> bool {
    if payload.len() < 32 {
        return false;
    }
    payload[12..16].copy_from_slice(&geometry.edge.to_le_bytes());
    payload[16..20].copy_from_slice(&geometry.left.to_le_bytes());
    payload[20..24].copy_from_slice(&geometry.top.to_le_bytes());
    payload[24..28].copy_from_slice(&geometry.right.to_le_bytes());
    payload[28..32].copy_from_slice(&geometry.bottom.to_le_bytes());
    true
}

/// Looks up `shcore.dll` ordinal 184, the internal mapper shell32 uses to
/// resolve the `SHAppBarMessage(ABM_GETTASKBARPOS)` cross-process payload.
fn resolve_appbar_payload(atom: u16) -> *mut c_void {
    if atom == 0 {
        return std::ptr::null_mut();
    }
    // Keep shcore.dll loaded for the process lifetime: the returned payload is
    // a shared view owned by the shell mapping machinery, so unloading the
    // module after writing could invalidate it before shell32 consumes it.
    static SHCORE_MODULE: OnceLock<usize> = OnceLock::new();
    let module = *SHCORE_MODULE.get_or_init(|| unsafe { LoadLibraryW(w!("shcore.dll").0) as usize })
        as *mut c_void;
    if module.is_null() {
        return std::ptr::null_mut();
    }
    let proc = unsafe { GetProcAddress(module, 184usize as *const u8) };
    if proc.is_null() {
        return std::ptr::null_mut();
    }
    let map_fn: unsafe extern "system" fn(usize, u32) -> *mut c_void =
        unsafe { std::mem::transmute(proc) };
    // Second argument must be 0: a non-zero pid selects a different lookup
    // branch (probed on Windows 11 26H2; passing the current pid fails).
    unsafe { map_fn(atom as usize, 0) }
}

/// Answers `SHAppBarMessage(ABM_GETTASKBARPOS)` which shell32 sends to
/// `Shell_TrayWnd` as `WM_COPYDATA(dwData = 0, cbData = 64)`.
/// WeChat uses the returned edge/rect to place its tray hover bubble above the
/// icon; Tailscale's `walk` tray library calls it as `isTaskbarPresent()` and
/// skips `NIM_ADD` entirely when it returns 0.
fn parse_appbar_query(bytes: &[u8]) -> Option<(u32, u16)> {
    if bytes.len() < 64 {
        return None;
    }
    let msg = u32::from_le_bytes(bytes[40..44].try_into().ok()?);
    let atom = u16::from_le_bytes(bytes[48..50].try_into().ok()?);
    Some((msg, atom))
}

fn handle_tray_appbar_query(bytes: &[u8]) -> isize {
    let Some((msg, atom)) = parse_appbar_query(bytes) else {
        return 0;
    };
    if msg != 5 || atom == 0 {
        return 0;
    }
    let Some(geometry) = current_taskbar_geometry() else {
        return 0;
    };
    let payload = resolve_appbar_payload(atom);
    if payload.is_null() {
        tray_log(&format!("appbar query atom={atom} payload unavailable"));
        return 0;
    }
    let slice = unsafe { slice::from_raw_parts_mut(payload as *mut u8, 40) };
    let written = write_appbar_get_taskbar_pos(slice, &geometry);
    static DEBUG_APPBAR: OnceLock<bool> = OnceLock::new();
    if *DEBUG_APPBAR.get_or_init(|| std::env::var_os("WIN_SHELL_TRAY_DEBUG_MESSAGES").is_some()) {
        tray_log(&format!(
            "appbar query atom={atom} written={written} edge={} rect={},{},{},{}",
            geometry.edge, geometry.left, geometry.top, geometry.right, geometry.bottom
        ));
    }
    if written { 1 } else { 0 }
}

/// Answers Windows' private `Shell_NotifyIconGetRect` query
/// (`WM_COPYDATA` `dwData = 3`): opcode 2 returns packed icon width/height,
/// opcode 1 returns packed screen left/top. `shell32` assembles the final
/// `RECT` and returns `S_OK` only when both calls succeed.
fn handle_tray_get_rect_query(bytes: &[u8]) -> isize {
    if bytes.len() < 40 {
        return 0;
    }
    let signature = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if signature != TRAY_NOTIFY_SIGNATURE {
        return 0;
    }
    let opcode = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let cb_size = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if cb_size != 32 {
        return 0;
    }
    let query_hwnd = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let query_id = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let mut query_guid = [0u8; 16];
    query_guid.copy_from_slice(&bytes[24..40]);
    // Resolve the matched icon's real owner identity. GUID-only queries
    // (HWND = 0, uID = 0, as sent by walk/Tailscale) must still map to the
    // entry's live slot rect registered under its owner window + uID.
    let matched = {
        let icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
        if query_guid != [0u8; 16] {
            icons
                .iter()
                .find(|entry| entry.guid == Some(query_guid))
                .map(|entry| (entry.owner_hwnd as u32, entry.id))
        } else {
            icons
                .iter()
                .find(|entry| entry.owner_hwnd as u32 == query_hwnd && entry.id == query_id)
                .map(|entry| (entry.owner_hwnd as u32, entry.id))
        }
    };
    let Some((owner_hwnd, owner_id)) = matched else {
        return 0;
    };
    let slot_rect = tray_slot_rect(owner_hwnd as usize, owner_id);
    let resolved_rect = slot_rect.or_else(|| {
        tray_fallback_slot_rect(if query_hwnd != 0 {
            query_hwnd
        } else {
            owner_hwnd
        })
    });
    let (left, top, width, height) = if let Some((sl, st, sr, sb)) = resolved_rect {
        (sl, st, (sr - sl).max(1), (sb - st).max(1))
    } else {
        // Last-resort fixed rect anchored at the bottom-right primary screen
        // corner (never GetCursorPos or stale click points, which sent WeChat
        // popups to random cursor positions or the top-left corner).
        let mut wa = RECT::default();
        let (bx, by) = unsafe {
            if SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some((&mut wa as *mut RECT).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
                && wa.right > wa.left
            {
                (wa.right - 240, wa.bottom)
            } else {
                let mut point = POINT::default();
                let _ = GetCursorPos(&mut point);
                (point.x.max(320) - 160, point.y.max(200))
            }
        };
        (bx, by - 48, 32i32, 48i32)
    };
    static DEBUG_GETRECT: OnceLock<bool> = OnceLock::new();
    if *DEBUG_GETRECT.get_or_init(|| std::env::var_os("WIN_SHELL_TRAY_DEBUG_MESSAGES").is_some()) {
        tray_log(&format!(
            "getrect query opcode={opcode} hwnd={query_hwnd:#x} id={query_id} owner={owner_hwnd:#x} owner_id={owner_id} guid={} slot={slot_rect:?} left_top={left},{top} size={width}x{height}",
            query_guid != [0u8; 16]
        ));
    }
    match opcode {
        2 => pack_rect_pair(width, height),
        1 => pack_rect_pair(left, top),
        _ => 0,
    }
}

/// Posts the full native callback sequence for a tray icon gesture.
///
/// Version 0/3 icons receive `(wParam = uID, lParam = message)`;
/// version 4 icons receive `(wParam = x | y << 16, lParam = message | id << 16)`
/// using the current cursor position as the anchor, matching Explorer's
/// `Shell_TrayWnd` behavior (verified on Windows 11 for left click, double
/// click, and right click).
pub fn post_tray_click(entry: &TrayIconEntry, kind: TrayClickKind) -> bool {
    if entry.callback_message == 0 || entry.owner_hwnd == 0 {
        return false;
    }
    let hwnd = HWND(entry.owner_hwnd as *mut c_void);
    let mut point = POINT::default();
    if unsafe { GetCursorPos(&mut point) }.is_err() {
        point = POINT::default();
    }
    remember_tray_click_anchor(entry.owner_hwnd, entry.id, point.x, point.y);
    // Let the owner's context menu / window come to the foreground when the
    // user clicks its tray icon (same behaviour as the system tray).
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != 0 {
        let _ = unsafe { AllowSetForegroundWindow(pid) };
    }
    let mut any = false;
    for message in tray_click_messages(entry.version, kind) {
        let (wparam, lparam) =
            tray_callback_params(entry.version, entry.id, *message, point.x, point.y);
        any |= unsafe {
            PostMessageW(
                Some(hwnd),
                entry.callback_message,
                WPARAM(wparam),
                LPARAM(lparam as isize),
            )
        }
        .is_ok();
    }
    any
}

/// Sends the standard Explorer hover callback (`WM_MOUSEMOVE`) to a tray icon
/// owner so apps that draw their own hover preview window (such as WeChat's
/// unread-message popup) can open it, just as they do under native Explorer.
/// Mouse-leave intentionally sends nothing (Explorer never sends
/// `WM_MOUSELEAVE` over tray callbacks; owners poll `GetCursorPos` themselves).
/// Hover callbacks never overwrite the click anchor; anchor coordinates are
/// snapped to the icon's fixed slot rect by the caller so `Shell_NotifyIconGetRect`
/// and callback coordinates agree on one stable position.
pub fn post_tray_mouse_move(entry: &TrayIconEntry, x: i32, y: i32) -> bool {
    if entry.callback_message == 0 || entry.owner_hwnd == 0 {
        return false;
    }
    let hwnd = HWND(entry.owner_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return false;
    }
    let (wparam, lparam) = tray_callback_params(entry.version, entry.id, WM_MOUSEMOVE, x, y);
    unsafe {
        PostMessageW(
            Some(hwnd),
            entry.callback_message,
            WPARAM(wparam),
            LPARAM(lparam as isize),
        )
    }
    .is_ok()
}

fn dib_bmi(width: u32, height: u32) -> BITMAPINFO {
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width as i32;
    bmi.bmiHeader.biHeight = -(height as i32);
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;
    bmi
}

/// Draws `hicon` into a local 32bpp top-down DIBSection (owned by *this*
/// process) instead of calling `GetDIBits` on `GetIconInfo().hbmColor`.
///
/// `HICON` handles are globally shared, but `HBITMAP` handles returned by
/// `GetIconInfo` belong to the *registering* process's GDI handle table:
/// calling `GetDIBits` on them from the shell host can fail outright or read a
/// completely unrelated local bitmap (which produced solid-white squares and
/// corrupted tray icons for Tailscale, Huawei MBAMessageCenter, etc.).
/// `DrawIconEx` renders across process boundaries into our own surface safely.
fn render_icon_bgra_pixels(hicon: HICON, size: u32, fill_bgra: [u8; 4]) -> Option<Vec<u8>> {
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let bmi = dib_bmi(size, size);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp: HBITMAP =
            match CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) if !b.is_invalid() && !bits.is_null() => b,
                _ => {
                    let _ = DeleteDC(hdc);
                    return None;
                }
            };
        let old = SelectObject(hdc, HGDIOBJ(bmp.0));
        let pixel_count = (size as usize).saturating_mul(size as usize);
        let bytes = slice::from_raw_parts_mut(bits as *mut u8, pixel_count * 4);
        for px in bytes.as_chunks_mut::<4>().0.iter_mut() {
            px.copy_from_slice(&fill_bgra);
        }
        let drawn = DrawIconEx(
            hdc,
            0,
            0,
            hicon,
            size as i32,
            size as i32,
            0,
            None,
            DI_NORMAL,
        )
        .is_ok();
        let out = bytes.to_vec();
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(hdc);
        if drawn { Some(out) } else { None }
    }
}

/// Converts premultiplied BGRA pixels (as written by `DrawIconEx` on a 32bpp
/// DIBSection) into straight-alpha RGBA bytes for PNG encoding.
fn premul_bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.as_chunks::<4>().0.iter() {
        let (b, g, r, a) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        } else {
            let conv = |v: u32| ((v * 255 + a / 2) / a).min(255) as u8;
            rgba.extend_from_slice(&[conv(r), conv(g), conv(b), a as u8]);
        }
    }
    rgba
}

/// Recovers straight RGBA from legacy icons that do not write alpha by drawing
/// them once over black and once over white (`C_w - C_b = (1 - alpha) * 255`).
fn black_white_composite_to_rgba(black_bgra: &[u8], white_bgra: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(black_bgra.len());
    for (b_px, w_px) in black_bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(white_bgra.as_chunks::<4>().0.iter())
    {
        let mut alpha_sum = 0u32;
        for c in 0..3 {
            let diff = (w_px[c] as i32 - b_px[c] as i32).clamp(0, 255) as u32;
            alpha_sum += 255 - diff;
        }
        let a = ((alpha_sum + 1) / 3).min(255);
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let fg = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255) as u8;
            rgba.extend_from_slice(&[fg(b_px[2]), fg(b_px[1]), fg(b_px[0]), a as u8]);
        }
    }
    rgba
}

/// Converts a cross-process `HICON` handle carried in `NOTIFYICONDATAW` into
/// PNG bytes by drawing it with `DrawIconEx` into a local DIBSection. Returns
/// `None` if the handle is unusable or renders completely transparent so the
/// caller can fall back to the owning executable's icon.
pub fn icon_handle_to_png(icon: usize) -> Option<Vec<u8>> {
    if icon == 0 {
        return None;
    }
    let hicon = HICON(icon as *mut c_void);
    let size = (unsafe { GetSystemMetrics(SM_CXSMICON) }).max(32) as u32;
    if let Some(bgra) = render_icon_bgra_pixels(hicon, size, [0, 0, 0, 0])
        && bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0)
    {
        let rgba = premul_bgra_to_rgba(&bgra);
        return crate::encode_rgba_png(size, size, &rgba);
    }
    // Legacy icons without an alpha channel: recover alpha from black/white backgrounds.
    let black = render_icon_bgra_pixels(hicon, size, [0, 0, 0, 255])?;
    let white = render_icon_bgra_pixels(hicon, size, [255, 255, 255, 255])?;
    let rgba = black_white_composite_to_rgba(&black, &white);
    if !rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0) {
        return None;
    }
    crate::encode_rgba_png(size, size, &rgba)
}

/// Extracts the associated icon from an executable as a last-resort tray image.
pub fn icon_from_exe_to_png(exe_path: &str) -> Option<Vec<u8>> {
    if exe_path.trim().is_empty() {
        return None;
    }
    let mut wide: Vec<u16> = exe_path.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let mut large = HICON::default();
        let mut small = HICON::default();
        let got = ExtractIconExW(
            PCWSTR(wide.as_ptr()),
            0,
            Some(&mut large),
            Some(&mut small),
            1,
        );
        if got == 0 || (large.0.is_null() && small.0.is_null()) {
            return None;
        }
        let chosen = if !large.0.is_null() { large } else { small };
        let other = if !large.0.is_null() { small } else { large };
        let png = icon_handle_to_png(chosen.0 as usize);
        if !other.0.is_null() && other.0 != chosen.0 {
            let _ = DestroyIcon(other);
        }
        if !chosen.0.is_null() {
            let _ = DestroyIcon(chosen);
        }
        png
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TrayRegistryRecord {
    subkey_name: String,
    guid: Option<[u8; 16]>,
    uid: Option<u32>,
    promoted: Option<u32>,
    exe_path: String,
    initial_tip: String,
    /// Native 16x16 `IconSnapshot` PNG cached by Explorer in NotifyIconSettings.
    /// Used as the preferred fallback for GUID-only icons whose NIM_ADD carries
    /// `hIcon = 0` (e.g. Tailscale/walk), matching what native Explorer paints.
    icon_snapshot: Option<Vec<u8>>,
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn hex_pair(bytes: &[u8]) -> Option<u8> {
    Some((hex_nibble(*bytes.first()?)? << 4) | hex_nibble(*bytes.get(1)?)?)
}

/// Converts a standard `{XXXXXXXX-XXXX-...}` GUID string into its 16 in-memory
/// `GUID` bytes (Data1/2/3 little-endian), matching `guidItem` from the tray wire
/// payload and `tray_icon_key`'s `guid:` hex representation.
fn guid_string_to_memory_bytes(text: &str) -> Option<[u8; 16]> {
    let trimmed = text.trim().trim_start_matches('{').trim_end_matches('}');
    let compact: Vec<u8> = trimmed.bytes().filter(|b| *b != b'-').collect();
    if compact.len() != 32 {
        return None;
    }
    let hex_u32 = |s: &[u8]| -> Option<u32> {
        Some(
            ((hex_pair(s)? as u32) << 24)
                | ((hex_pair(&s[2..])? as u32) << 16)
                | ((hex_pair(&s[4..])? as u32) << 8)
                | (hex_pair(&s[6..])? as u32),
        )
    };
    let hex_u16 = |s: &[u8]| -> Option<u16> {
        Some(((hex_pair(s)? as u16) << 8) | (hex_pair(&s[2..])? as u16))
    };
    let d1 = hex_u32(&compact[0..8])?.to_le_bytes();
    let d2 = hex_u16(&compact[8..12])?.to_le_bytes();
    let d3 = hex_u16(&compact[12..16])?.to_le_bytes();
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&d1);
    out[4..6].copy_from_slice(&d2);
    out[6..8].copy_from_slice(&d3);
    for i in 0..8 {
        out[8 + i] = hex_pair(&compact[16 + i * 2..18 + i * 2])?;
    }
    Some(out)
}

fn first_nonempty_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

fn expand_known_folder_path(raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with('{') && raw.len() > 39 && raw.as_bytes().get(38) == Some(&b'\\') {
        let guid_text = &raw[..38];
        let rest = &raw[39..];
        if let Some(b) = guid_string_to_memory_bytes(guid_text) {
            let guid = windows::core::GUID {
                data1: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                data2: u16::from_le_bytes([b[4], b[5]]),
                data3: u16::from_le_bytes([b[6], b[7]]),
                data4: [b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]],
            };
            if let Ok(pwstr) = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) } {
                let base = unsafe { pwstr.to_string() }.unwrap_or_default();
                unsafe { CoTaskMemFree(Some(pwstr.0 as *const c_void)) };
                if !base.trim().is_empty() {
                    return format!("{base}\\{rest}");
                }
            }
        }
        // Environment fallback for common shell known folders if COM lookup fails.
        let lower = guid_text.to_ascii_lowercase();
        let base = if lower.contains("6d809377-6af0-444b-8957-a3773f02200e") {
            std::env::var("ProgramFiles").ok()
        } else if lower.contains("1ac14e77-02e7-4e5d-b744-2eb1ae5198b7") {
            std::env::var("windir")
                .ok()
                .map(|w| format!("{w}\\System32"))
        } else if lower.contains("f38bf404-1d43-42f2-9305-67de0b28fc23") {
            std::env::var("windir").ok()
        } else {
            None
        };
        if let Some(base) = base.filter(|b| !b.trim().is_empty()) {
            return format!("{base}\\{rest}");
        }
        String::new()
    } else {
        raw.to_string()
    }
}

struct RegistryKeyGuard(HKEY);

impl Drop for RegistryKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            };
        }
    }
}

fn reg_value_string(key: HKEY, name: &str) -> Option<String> {
    let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || size == 0 || (kind != REG_SZ && kind.0 != 2) {
        return None;
    }
    let mut buf = vec![0u16; (size as usize / 2) + 1];
    let mut written = size;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut written),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let count = (written as usize / 2).min(buf.len());
    let slice = &buf[..count];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let text = String::from_utf16_lossy(&slice[..end]);
    if text.trim().is_empty() {
        None
    } else {
        Some(text.trim().to_string())
    }
}

fn reg_value_dword(key: HKEY, name: &str) -> Option<u32> {
    let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut kind = REG_VALUE_TYPE(0);
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut kind),
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
    };
    if rc == ERROR_SUCCESS && kind == REG_DWORD {
        Some(value)
    } else {
        None
    }
}

/// Bounded read of a `REG_BINARY` registry value (used for cached tray icon
/// snapshots). Rejects oversized values and unexpected registry types.
fn reg_value_binary(key: HKEY, name: &str) -> Option<Vec<u8>> {
    const MAX_BINARY_VALUE: u32 = 256 * 1024;
    let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut kind = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || kind != REG_BINARY || size == 0 || size > MAX_BINARY_VALUE {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let mut written = size;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut written),
        )
    };
    if rc != ERROR_SUCCESS || kind != REG_BINARY {
        return None;
    }
    buf.truncate((written as usize).min(buf.len()));
    Some(buf)
}

/// Validates a cached tray icon snapshot: PNG signature, an IHDR chunk, and a
/// terminating IEND chunk, so corrupted registry data is never handed to the
/// image decoder.
fn valid_tray_png_snapshot(bytes: &[u8]) -> bool {
    const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    bytes.len() >= 33
        && bytes.starts_with(PNG_SIGNATURE)
        && bytes.get(12..16) == Some(b"IHDR")
        && bytes.windows(4).any(|w| w == b"IEND")
}

fn notify_icon_settings_subkey() -> String {
    std::env::var("WIN_SHELL_TRAY_NOTIFY_REG_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| r"Control Panel\NotifyIconSettings".to_string())
}

fn load_notify_icon_records_from_key(subkey: &str) -> Vec<TrayRegistryRecord> {
    let mut raw = HKEY::default();
    let sub_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            None,
            KEY_READ,
            &mut raw,
        )
    };
    if rc != ERROR_SUCCESS || raw.is_invalid() {
        return Vec::new();
    }
    let _root_guard = RegistryKeyGuard(raw);
    let mut out = Vec::new();
    for index in 0u32..512 {
        let mut name_buf = vec![0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                raw,
                index,
                Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        name_buf.truncate((name_len as usize).min(name_buf.len()));
        let child_name = String::from_utf16_lossy(&name_buf);
        if child_name.trim().is_empty() {
            continue;
        }
        let child_sub = format!("{subkey}\\{child_name}");
        let child_w: Vec<u16> = child_sub.encode_utf16().chain(std::iter::once(0)).collect();
        let mut child_raw = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(child_w.as_ptr()),
                None,
                KEY_READ,
                &mut child_raw,
            )
        };
        if rc != ERROR_SUCCESS || child_raw.is_invalid() {
            continue;
        }
        let child_guard = RegistryKeyGuard(child_raw);
        let Some(exe_raw) = reg_value_string(child_guard.0, "ExecutablePath") else {
            continue;
        };
        let exe_path = expand_known_folder_path(&exe_raw);
        if exe_path.trim().is_empty() {
            continue;
        }
        let guid = reg_value_string(child_guard.0, "IconGuid")
            .as_deref()
            .and_then(guid_string_to_memory_bytes);
        let uid = reg_value_dword(child_guard.0, "UID");
        let initial_tip = reg_value_string(child_guard.0, "InitialTooltip")
            .as_deref()
            .map(first_nonempty_line)
            .unwrap_or_default();
        let promoted = reg_value_dword(child_guard.0, "IsPromoted");
        let icon_snapshot = reg_value_binary(child_guard.0, "IconSnapshot")
            .filter(|bytes| valid_tray_png_snapshot(bytes));
        out.push(TrayRegistryRecord {
            subkey_name: child_name,
            guid,
            uid,
            promoted,
            exe_path,
            initial_tip,
            icon_snapshot,
        });
    }
    out
}

type NotifyRecordsCache = Mutex<Option<(Instant, String, Arc<Vec<TrayRegistryRecord>>)>>;

fn notify_records_cache() -> &'static NotifyRecordsCache {
    static CACHE: OnceLock<NotifyRecordsCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn cached_notify_records() -> Arc<Vec<TrayRegistryRecord>> {
    let subkey = notify_icon_settings_subkey();
    let mut cache = notify_records_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((at, cached_key, records)) = cache.as_ref()
        && cached_key == &subkey
        && at.elapsed() < Duration::from_secs(30)
    {
        return records.clone();
    }
    let records = Arc::new(load_notify_icon_records_from_key(&subkey));
    *cache = Some((Instant::now(), subkey, records.clone()));
    records
}

/// Matches a tray icon to its `NotifyIconSettings` record without mixing up
/// sibling icons of the same process (e.g. Huorong U-disk protection `UID=420`
/// vs main shield `UID=421`).
fn match_tray_registry_record<'a>(
    records: &'a [TrayRegistryRecord],
    guid: Option<[u8; 16]>,
    owner_exe: &str,
    id: u32,
) -> Option<&'a TrayRegistryRecord> {
    if let Some(g) = guid.filter(|g| *g != [0u8; 16])
        && let Some(found) = records.iter().find(|r| r.guid.as_ref() == Some(&g))
    {
        return Some(found);
    }
    // GUID missing from registry (or synthetic shell GUID): fall back to path+UID.
    if owner_exe.trim().is_empty() {
        return None;
    }
    if let Some(exact) = records
        .iter()
        .find(|r| r.uid == Some(id) && r.exe_path.eq_ignore_ascii_case(owner_exe))
    {
        return Some(exact);
    }
    // Only fall back to path-only match when the process has a single distinct
    // non-empty InitialTooltip so multi-icon apps never get mislabelled.
    let mut tips = records
        .iter()
        .filter(|r| r.exe_path.eq_ignore_ascii_case(owner_exe))
        .filter(|r| !r.initial_tip.trim().is_empty())
        .map(|r| r.initial_tip.trim().to_string());
    let first = tips.next()?;
    if tips.all(|t| t == first) {
        records
            .iter()
            .find(|r| r.exe_path.eq_ignore_ascii_case(owner_exe) && r.initial_tip.trim() == first)
    } else {
        None
    }
}

fn lookup_registry_record(
    guid: Option<[u8; 16]>,
    owner_exe: &str,
    id: u32,
) -> Option<TrayRegistryRecord> {
    let records = cached_notify_records();
    match_tray_registry_record(&records, guid, owner_exe, id).cloned()
}

/// Returns the native Windows promotion state from `NotifyIconSettings`:
/// `Some(true)` for explicit `IsPromoted=1`, `Some(false)` for explicit
/// `IsPromoted=0`, and `None` when `IsPromoted` is absent (or no record matches).
/// On Windows 11 only icons with explicit `IsPromoted=1` are promoted to the
/// main taskbar; an absent value or `0` stays tucked inside the `^` overflow
/// flyout by default.
pub fn tray_native_promoted(guid: Option<[u8; 16]>, owner_exe: &str, id: u32) -> Option<bool> {
    let records = cached_notify_records();
    match_tray_registry_record(&records, guid, owner_exe, id)
        .and_then(|record| record.promoted)
        .map(|value| value != 0)
}

/// Mirrors a user visibility choice into an existing matching
/// `NotifyIconSettings` subkey (`IsPromoted` DWORD) so native Explorer and
/// WinShell agree. Never creates new subkeys or touches unrelated records.
pub fn set_tray_native_promoted(
    guid: Option<[u8; 16]>,
    owner_exe: &str,
    id: u32,
    promoted: bool,
) -> bool {
    let subkey_name = {
        let records = cached_notify_records();
        match_tray_registry_record(&records, guid, owner_exe, id)
            .map(|record| record.subkey_name.trim().to_string())
            .filter(|name| !name.is_empty())
    };
    let Some(subkey_name) = subkey_name else {
        return false;
    };
    let full_subkey = format!("{}\\{}", notify_icon_settings_subkey(), subkey_name);
    let ok = write_promoted_dword(&full_subkey, promoted);
    if ok && let Ok(mut cache) = notify_records_cache().lock() {
        *cache = None;
    }
    ok
}

fn write_promoted_dword(full_subkey: &str, promoted: bool) -> bool {
    let sub_w: Vec<u16> = full_subkey
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut raw = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut raw,
        )
    };
    if rc != ERROR_SUCCESS || raw.is_invalid() {
        return false;
    }
    let guard = RegistryKeyGuard(raw);
    let name_w: Vec<u16> = "IsPromoted"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let value: u32 = if promoted { 1 } else { 0 };
    let bytes = unsafe { std::slice::from_raw_parts(&value as *const u32 as *const u8, 4) };
    let rc = unsafe {
        RegSetValueExW(
            guard.0,
            PCWSTR(name_w.as_ptr()),
            None,
            REG_DWORD,
            Some(bytes),
        )
    };
    rc == ERROR_SUCCESS
}

fn friendly_title_from_parts(owner_exe: &str, initial_tip: &str) -> String {
    if !initial_tip.trim().is_empty() {
        return initial_tip.trim().to_string();
    }
    if owner_exe.trim().is_empty() {
        return String::new();
    }
    if let Some(name) = crate::file_product_name(owner_exe).filter(|n| !n.trim().is_empty()) {
        return name.trim().to_string();
    }
    if let Some(name) = crate::file_description(owner_exe).filter(|n| !n.trim().is_empty()) {
        return name.trim().to_string();
    }
    if !std::path::Path::new(owner_exe).is_file() {
        return String::new();
    }
    std::path::Path::new(owner_exe)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Unified display title for a tray icon (taskbar tooltip, TSV snapshot and
/// Settings "Other system tray icons" list).
pub fn tray_display_title(entry: &TrayIconEntry) -> String {
    if !entry.tip.trim().is_empty() {
        return entry.tip.trim().to_string();
    }
    let record = lookup_registry_record(entry.guid, &entry.owner_exe, entry.id);
    let initial = record
        .as_ref()
        .map(|r| r.initial_tip.as_str())
        .unwrap_or("");
    let mut exe = entry.owner_exe.clone();
    if exe.trim().is_empty()
        && let Some(r) = &record
    {
        exe = r.exe_path.clone();
    }
    let resolved = friendly_title_from_parts(&exe, initial);
    if !resolved.is_empty() {
        resolved
    } else {
        win_locale::tr("托盘图标").to_string()
    }
}

fn exe_fallback_png(exe_path: &str) -> Option<Vec<u8>> {
    type CacheMap = HashMap<String, (Instant, Option<Vec<u8>>)>;
    static CACHE: OnceLock<Mutex<CacheMap>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, png)) = guard.get(exe_path)
            && at.elapsed() < Duration::from_secs(60)
        {
            return png.clone();
        }
    }
    let png = icon_from_exe_to_png(exe_path);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= 64 {
        guard.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
    }
    guard.insert(exe_path.to_string(), (Instant::now(), png.clone()));
    png
}

/// Fills missing `owner_exe`, `tip` (empty tooltip from apps such as Tailscale /
/// Huorong) and `png` outside the store lock so IO/GDI never blocks writers.
fn enrich_tray_entry_for_event(event: &TrayNotifyEvent) {
    if !matches!(event.message, NIM_ADD | NIM_MODIFY) {
        return;
    }
    let (need_exe, need_tip, need_png, guid, owner_exe, owner_hwnd, id) = {
        let icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = icons.iter().find(|e| e.same_icon(event)) else {
            return;
        };
        (
            entry.owner_exe.trim().is_empty(),
            entry.tip.trim().is_empty(),
            entry.png.is_none(),
            entry.guid,
            entry.owner_exe.clone(),
            entry.owner_hwnd,
            entry.id,
        )
    };
    if !(need_exe || need_tip || need_png) {
        return;
    }
    // Resolve `owner_exe` FIRST: NotifyIconSettings path/UID matching requires the
    // executable path, which is still empty on the freshly inserted NIM_ADD entry.
    let mut resolved_exe = if need_exe {
        process_image_for_window(owner_hwnd)
    } else {
        owner_exe
    };
    let mut record = lookup_registry_record(guid, &resolved_exe, id);
    if resolved_exe.trim().is_empty()
        && let Some(r) = &record
    {
        resolved_exe = r.exe_path.clone();
        record = lookup_registry_record(guid, &resolved_exe, id);
    }
    let resolved_tip = if need_tip {
        let initial = record
            .as_ref()
            .map(|r| r.initial_tip.as_str())
            .unwrap_or("");
        friendly_title_from_parts(&resolved_exe, initial)
    } else {
        String::new()
    };
    let resolved_png = if need_png {
        // Prefer Explorer's cached native snapshot (transparent 16x16 icon)
        // for GUID-only icons registered with hIcon = 0 before any icon frame
        // arrives; fall back to the owning executable's associated icon.
        record
            .as_ref()
            .and_then(|r| r.icon_snapshot.clone())
            .or_else(|| {
                if resolved_exe.trim().is_empty() {
                    None
                } else {
                    exe_fallback_png(&resolved_exe)
                }
            })
    } else {
        None
    };
    let mut icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = icons.iter_mut().find(|e| e.same_icon(event)) {
        if entry.owner_exe.trim().is_empty() && !resolved_exe.trim().is_empty() {
            entry.owner_exe = resolved_exe;
        }
        if entry.tip.trim().is_empty() && !resolved_tip.trim().is_empty() {
            entry.tip = resolved_tip;
        }
        if entry.png.is_none()
            && let Some(png) = resolved_png
        {
            entry.png = Some(png);
        }
    }
}

fn shared_icons() -> &'static Arc<Mutex<Vec<TrayIconEntry>>> {
    static ICONS: OnceLock<Arc<Mutex<Vec<TrayIconEntry>>>> = OnceLock::new();
    ICONS.get_or_init(|| Arc::new(Mutex::new(Vec::new())))
}

fn shared_notifications() -> &'static Arc<Mutex<Vec<TrayNotification>>> {
    static NOTIFICATIONS: OnceLock<Arc<Mutex<Vec<TrayNotification>>>> = OnceLock::new();
    NOTIFICATIONS.get_or_init(|| Arc::new(Mutex::new(Vec::new())))
}

/// Drops every captured notification (used by the flyout's clear button).
pub fn clear_notifications() {
    if let Ok(mut list) = shared_notifications().lock() {
        list.clear();
    }
}

/// Drops one captured tray notification by its stable id (per-notification
/// close button in the notification center).
pub fn remove_notification(id: &str) {
    if let Ok(mut list) = shared_notifications().lock() {
        list.retain(|item| item.id != id);
    }
}

/// Drops captured notifications belonging to one executable (taskbar badge
/// acknowledgement when the user activates/clicks that app).
pub fn clear_notifications_for_exe(exe_path: &str) {
    let target = exe_path.trim();
    if target.is_empty() {
        return;
    }
    if let Ok(mut list) = shared_notifications().lock() {
        list.retain(|item| !item.owner_exe.eq_ignore_ascii_case(target));
    }
}

/// Snapshot of captured tray notifications (oldest first).
pub fn notifications_snapshot() -> Vec<TrayNotification> {
    shared_notifications()
        .lock()
        .map(|list| list.clone())
        .unwrap_or_default()
}

fn tray_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_TRAY_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn process_image_for_window(hwnd: usize) -> String {
    if hwnd == 0 {
        return String::new();
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buffer = vec![0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(process);
        if ok.is_ok() && size > 0 {
            buffer.truncate(size as usize);
            return String::from_utf16_lossy(&buffer);
        }
    }
    String::new()
}

fn handle_payload(data: &[u8]) -> bool {
    let Some(event) = parse_tray_notify(data) else {
        return false;
    };
    let png = if event.flags & NIF_ICON != 0
        && matches!(event.message, NIM_ADD | NIM_MODIFY)
        && event.icon != 0
    {
        icon_handle_to_png(event.icon)
    } else {
        None
    };
    let (applied, source_tip, owner_exe) = {
        let mut icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
        let pruned = prune_stale_icons(&mut icons);
        if pruned > 0 {
            tray_log(&format!(
                "pruned={pruned} stale tray icons before event={}",
                event.message
            ));
        }
        let applied = apply_tray_event(&mut icons, &event, png.clone());
        drop(icons);
        enrich_tray_entry_for_event(&event);
        let icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
        let (source_tip, owner_exe) = if applied {
            icons
                .iter()
                .find(|entry| entry.same_icon(&event))
                .map(|entry| (entry.tip.clone(), entry.owner_exe.clone()))
                .unwrap_or_else(|| (event.tip.clone(), String::new()))
        } else {
            (event.tip.clone(), String::new())
        };
        drop(icons);
        (applied, source_tip, owner_exe)
    };
    let mut notified = false;
    if applied
        && let Some(mut notification) = notification_from_event(
            &event,
            &source_tip,
            format_notification_time(crate::shell_windows::local_clock()),
        )
    {
        notification.owner_exe = owner_exe;
        let mut list = shared_notifications()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if list.len() >= 50 {
            list.remove(0);
        }
        list.push(notification.clone());
        notified = true;
        tray_log(&format!(
            "notification title={:?} body={:?} source={:?}",
            notification.title, notification.body, notification.source
        ));
    }
    let icon_count = shared_icons().lock().map(|icons| icons.len()).unwrap_or(0);
    tray_log(&format!(
        "message={} applied={} owner={:#x} id={} flags={:#x} callback={:#x} icon={:#x} tip={:?} png={} notify={} icons={}",
        event.message,
        applied,
        event.owner_hwnd,
        event.id,
        event.flags,
        event.callback_message,
        event.icon,
        event.tip,
        png.is_some(),
        notified,
        icon_count
    ));
    applied
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shell_hook_msg = SHELL_HOOK_MESSAGE.load(Ordering::SeqCst);
    if shell_hook_msg != 0 && msg == shell_hook_msg {
        static DEBUG_SHELLHOOK: OnceLock<bool> = OnceLock::new();
        let debug = *DEBUG_SHELLHOOK
            .get_or_init(|| std::env::var_os("WIN_SHELL_DEBUG_SHELLHOOK").is_some());
        if debug {
            tray_log(&format!(
                "shellhook message wparam={:#x} lparam={:#x}",
                wparam.0, lparam.0
            ));
        }
        if is_shell_hook_flash(shell_hook_msg, msg, wparam.0) && lparam.0 != 0 {
            record_window_flash(lparam.0);
            return LRESULT(0);
        }
    }
    match msg {
        WM_COPYDATA => {
            if lparam.0 == 0 {
                return LRESULT(0);
            }
            let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            static DEBUG_TRAY_MSG: OnceLock<bool> = OnceLock::new();
            if *DEBUG_TRAY_MSG
                .get_or_init(|| std::env::var_os("WIN_SHELL_TRAY_DEBUG_MESSAGES").is_some())
            {
                let len = cds.cbData as usize;
                let mut head = String::new();
                if !cds.lpData.is_null() && len > 0 && len <= 256 {
                    let bytes = unsafe { slice::from_raw_parts(cds.lpData as *const u8, len) };
                    for b in bytes.iter().take(64) {
                        head.push_str(&format!("{b:02x}"));
                    }
                }
                tray_log(&format!(
                    "copydata dwData={:#x} cbData={} wparam={:#x} head={}",
                    cds.dwData, cds.cbData, wparam.0, head
                ));
            }
            // The wire payload is < 1 KiB; reject oversized/garbage copy-data blocks
            // before slicing the kernel-provided buffer.
            // Shell_TrayWnd protocol queries:
            // - dwData = 0, 64-byte wire header, msg = ABM_GETTASKBARPOS(5):
            //   shell32's SHAppBarMessage; used by WeChat bubble placement and
            //   walk/Tailscale's isTaskbarPresent() gate before NIM_ADD.
            // - dwData = 3, 40-byte payload: Shell_NotifyIconGetRect.
            // - dwData = 1, TRAYNOTIFYDATAW: Shell_NotifyIcon mutations.
            let len = cds.cbData as usize;
            if cds.dwData == 0 && !cds.lpData.is_null() && len == 64 {
                let bytes = unsafe { slice::from_raw_parts(cds.lpData as *const u8, len) };
                return LRESULT(handle_tray_appbar_query(bytes));
            }
            if cds.dwData == 3 && !cds.lpData.is_null() && len == 40 {
                let bytes = unsafe { slice::from_raw_parts(cds.lpData as *const u8, len) };
                return LRESULT(handle_tray_get_rect_query(bytes));
            }
            if cds.dwData == 1 && !cds.lpData.is_null() && (8..=8192).contains(&len) {
                let bytes = unsafe { slice::from_raw_parts(cds.lpData as *const u8, len) };
                return LRESULT(if handle_payload(bytes) { 1 } else { 0 });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { DeregisterShellHookWindow(hwnd) };
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            SHELL_HOOK_MESSAGE.store(0, Ordering::SeqCst);
            TRAY_PROTOCOL_WINDOW.store(0, Ordering::SeqCst);
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            static DEBUG_TRAY_MSG_OTHER: OnceLock<bool> = OnceLock::new();
            if msg != 0x0084
                && msg != 0x0003
                && msg != 0x0001
                && *DEBUG_TRAY_MSG_OTHER
                    .get_or_init(|| std::env::var_os("WIN_SHELL_TRAY_DEBUG_MESSAGES").is_some())
            {
                tray_log(&format!(
                    "msg={:#x} wparam={:#x} lparam={:#x}",
                    msg, wparam.0, lparam.0
                ));
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// Minimal `Progman` (`Program Manager`) window proc used on desktops where
/// WinShell has become the shell (no Explorer shell window present).
/// Kept invisible and 0x0 so it never paints over the host's own desktop icons
/// or wallpaper, while `FindWindow("Progman", "Program Manager")` and
/// `GetShellWindow()` resolve to a valid, long-lived shell window.
unsafe extern "system" fn progman_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CLOSE {
        let _ = unsafe { DestroyWindow(hwnd) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Preview notification-area listener owning a hidden `Shell_TrayWnd` window
/// on a background message-loop thread.
pub struct TrayIconServer {
    icons: Arc<Mutex<Vec<TrayIconEntry>>>,
    hwnd: usize,
    thread: Option<JoinHandle<()>>,
}

const WH_SHELL_HOOK_ID: i32 = 10;

/// Keeps the native `WH_SHELL` hook module loaded for the lifetime of the
/// tray protocol thread, together with the 32-bit helper that covers x86
/// applications.
struct WhShellHookGuard {
    module: *mut c_void,
    hook: *mut c_void,
    helper32: Option<Child>,
}

impl Drop for WhShellHookGuard {
    fn drop(&mut self) {
        // The 32-bit helper exits by itself when the host process dies; during
        // a graceful tray-thread shutdown terminate and reap it explicitly so
        // it cannot outlive the host or keep hooking a desktop we left.
        if let Some(mut child) = self.helper32.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        unsafe {
            if !self.hook.is_null() {
                let _ = UnhookWindowsHookEx(self.hook);
            }
            if !self.module.is_null() {
                let _ = FreeLibrary(self.module);
            }
        }
    }
}

/// Starts `win-shellhook32.exe` next to the host. That 32-bit process loads
/// `win_shellhook32.dll` and installs a separate `WH_SHELL` hook, because a
/// single hook module can only cover processes of its own bitness.
fn spawn_wh_shell32_helper(dir: &std::path::Path) -> Result<Child, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let helper = dir.join("win-shellhook32.exe");
    if !helper.is_file() {
        return Err(format!("missing {}", helper.display()));
    }
    let mut command = std::process::Command::new(&helper);
    command
        .current_dir(dir)
        .arg("--parent")
        .arg(std::process::id().to_string())
        .creation_flags(CREATE_NO_WINDOW);
    let child = command
        .spawn()
        .map_err(|err| format!("spawn {} failed: {err}", helper.display()))?;
    tray_log(&format!(
        "wh_shell_hook32 spawned pid={} exe={}",
        child.id(),
        helper.display()
    ));
    Ok(child)
}

/// Installs `win_shellhook.dll`'s `WH_SHELL` procedure system-wide.
///
/// Explorer normally relays `FlashWindowEx` attention requests to windows
/// registered with `RegisterShellHookWindow`. When WinShell replaces Explorer
/// there is no relay, so the native hook catches `HSHELL_REDRAW` callbacks
/// with `fNewFlash` set and posts the equivalent `SHELLHOOK` flash message to
/// our hidden `Shell_TrayWnd` protocol window. Missing/broken helper DLLs are
/// non-fatal: the host keeps running and logs the reason.
fn install_wh_shell_hook() -> Result<WhShellHookGuard, String> {
    use std::os::windows::ffi::OsStrExt;

    let exe = std::env::current_exe().map_err(|err| format!("current_exe failed: {err}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "current_exe has no parent directory".to_string())?;
    let dll_path = dir.join("win_shellhook.dll");
    let x64_result: Result<(*mut c_void, *mut c_void), String> = (|| {
        if !dll_path.is_file() {
            return Err(format!("missing {}", dll_path.display()));
        }
        let wide: Vec<u16> = dll_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return Err(format!(
                "LoadLibraryW failed error={}",
                unsafe { GetLastError() }.0
            ));
        }
        let proc = unsafe { GetProcAddress(module, c"wh_shell_proc".as_ptr().cast()) };
        if proc.is_null() {
            let err = unsafe { GetLastError() }.0;
            unsafe { FreeLibrary(module) };
            return Err(format!("GetProcAddress(wh_shell_proc) failed error={err}"));
        }
        let hook = unsafe { SetWindowsHookExW(WH_SHELL_HOOK_ID, proc, module, 0) };
        if hook.is_null() {
            let err = unsafe { GetLastError() }.0;
            unsafe { FreeLibrary(module) };
            return Err(format!("SetWindowsHookExW(WH_SHELL) failed error={err}"));
        }
        Ok((module, hook))
    })();

    let helper32 = match spawn_wh_shell32_helper(dir) {
        Ok(child) => Some(child),
        Err(err) => {
            tray_log(&format!("wh_shell_hook32 unavailable error={err}"));
            None
        }
    };

    match x64_result {
        Ok((module, hook)) => Ok(WhShellHookGuard {
            module,
            hook,
            helper32,
        }),
        Err(err) => {
            // Keep the x86 half alive when only the 64-bit DLL is missing:
            // it still gives x86 applications their flash support. If neither
            // hook exists, clean up and surface the diagnostic.
            if helper32.is_some() {
                tray_log(&format!(
                    "wh_shell_hook x64 unavailable error={err}; continuing with x86 helper only"
                ));
                Ok(WhShellHookGuard {
                    module: std::ptr::null_mut(),
                    hook: std::ptr::null_mut(),
                    helper32,
                })
            } else {
                Err(err)
            }
        }
    }
}

/// Replacement shells get no `WH_SHELL`/`SHELLHOOK` notifications (including
/// `HSHELL_FLASH` from `FlashWindowEx`) until they hide minimized windows the
/// way Explorer does: `SPI_SETMINIMIZEDMETRICS` with `ARW_HIDE`.
fn enable_replacement_shell_notifications() {
    let mut metrics = MINIMIZEDMETRICS {
        cbSize: size_of::<MINIMIZEDMETRICS>() as u32,
        ..Default::default()
    };
    let query = unsafe {
        SystemParametersInfoW(
            SPI_GETMINIMIZEDMETRICS,
            metrics.cbSize,
            Some((&mut metrics as *mut MINIMIZEDMETRICS).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if let Err(err) = query {
        tray_log(&format!("minimized metrics query failed error={err}"));
        return;
    }
    if metrics.iArrange.0 & ARW_HIDE != 0 {
        tray_log("shell notifications enabled (ARW_HIDE present)");
        return;
    }
    metrics.iArrange = MINIMIZEDMETRICS_ARRANGE(metrics.iArrange.0 | ARW_HIDE);
    let set = unsafe {
        SystemParametersInfoW(
            SPI_SETMINIMIZEDMETRICS,
            metrics.cbSize,
            Some((&mut metrics as *mut MINIMIZEDMETRICS).cast()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    };
    tray_log(&format!(
        "shell notifications enabled ARW_HIDE ok={} arrange={:#x}",
        set.is_ok(),
        metrics.iArrange.0
    ));
}

impl TrayIconServer {
    /// Creates the hidden `Shell_TrayWnd` window unless one already exists on
    /// this desktop (Explorer's). Never replaces or subclasses Explorer.
    pub fn start() -> Result<Self, TrayError> {
        if unsafe { FindWindowW(CLASS_NAME, PCWSTR::null()) }.is_ok() {
            return Err(TrayError::AlreadyExists);
        }
        let (tx, rx) = mpsc::channel::<Result<usize, TrayError>>();
        let thread = thread::Builder::new()
            .name("win-tray-protocol".to_string())
            .spawn(move || {
                let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(tray_wnd_proc),
                    hInstance: hinstance.into(),
                    lpszClassName: CLASS_NAME,
                    ..Default::default()
                };
                let atom = unsafe { RegisterClassExW(&wc) };
                if atom == 0 {
                    let code = unsafe { GetLastError() }.0;
                    let _ = tx.send(Err(TrayError::RegisterClassFailed(code)));
                    return;
                }
                let hwnd = match unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        CLASS_NAME,
                        w!("WinShellRsTrayProtocol"),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(HINSTANCE(hinstance.0)),
                        None,
                    )
                } {
                    Ok(hwnd) => hwnd,
                    Err(err) => {
                        let _ = tx.send(Err(TrayError::CreateWindowFailed(err.code().0 as u32)));
                        let _ =
                            unsafe { UnregisterClassW(CLASS_NAME, Some(HINSTANCE(hinstance.0))) };
                        return;
                    }
                };
                TRAY_PROTOCOL_WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
                sync_new_tray_protocol_window(hwnd.0 as isize);
                {
                    let mut icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
                    icons.clear();
                    let mut notifications = shared_notifications()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    notifications.clear();
                }
                let _ = tx.send(Ok(hwnd.0 as usize));
                // Must precede RegisterShellHookWindow/WH_SHELL: replacing
                // Explorer suppresses shell notifications without ARW_HIDE.
                enable_replacement_shell_notifications();
                let shell_hook_msg = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
                if shell_hook_msg != 0 {
                    SHELL_HOOK_MESSAGE.store(shell_hook_msg, Ordering::SeqCst);
                    let registered = unsafe { RegisterShellHookWindow(hwnd) }.as_bool();
                    tray_log(&format!(
                        "shellhook register hwnd={:#x} msg={} ok={registered}",
                        hwnd.0 as usize, shell_hook_msg
                    ));
                } else {
                    tray_log("shellhook register hwnd unavailable");
                }
                let _wh_shell_guard = match install_wh_shell_hook() {
                    Ok(guard) => {
                        tray_log(&format!(
                            "wh_shell_hook installed hhook={:#x} helper32_pid={:?}",
                            guard.hook as usize,
                            guard.helper32.as_ref().map(|child| child.id())
                        ));
                        Some(guard)
                    }
                    Err(err) => {
                        tray_log(&format!("wh_shell_hook unavailable error={err}"));
                        None
                    }
                };
                // Ask already-running apps to re-register notification icons.
                let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
                if taskbar_created != 0 {
                    let _ = unsafe {
                        PostMessageW(Some(HWND_BROADCAST), taskbar_created, WPARAM(0), LPARAM(0))
                    };
                }
                // Shell window anchor (Progman + SetShellWindow): only when
                // there is no active Explorer/shell window on this desktop.
                // `SetShellWindow` is per-desktop state, so it never affects
                // Explorer on another desktop. Win32 automatically clears the
                // shell-window pointer when the window is destroyed below.
                let mut progman_hwnd = HWND::default();
                let mut progman_class_registered = false;
                let existing_shell = unsafe { GetShellWindow() };
                if existing_shell.0.is_null() {
                    let wc_prog = WNDCLASSEXW {
                        cbSize: size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(progman_wnd_proc),
                        hInstance: hinstance.into(),
                        lpszClassName: w!("Progman"),
                        ..Default::default()
                    };
                    progman_class_registered = unsafe { RegisterClassExW(&wc_prog) } != 0;
                    if let Ok(p) = unsafe {
                        CreateWindowExW(
                            WINDOW_EX_STYLE(0),
                            w!("Progman"),
                            w!("Program Manager"),
                            WS_POPUP,
                            0,
                            0,
                            0,
                            0,
                            None,
                            None,
                            Some(HINSTANCE(hinstance.0)),
                            None,
                        )
                    } {
                        progman_hwnd = p;
                        let set_ok = unsafe { SetShellWindow(p) };
                        let now_shell = unsafe { GetShellWindow() };
                        tray_log(&format!(
                            "progman created hwnd={:#x} set_shell_ok={} shell_window={:#x}",
                            p.0 as usize, set_ok, now_shell.0 as usize
                        ));
                    } else {
                        tray_log("progman create failed");
                    }
                } else {
                    tray_log(&format!(
                        "progman skipped existing_shell={:#x}",
                        existing_shell.0 as usize
                    ));
                }
                let mut msg = MSG::default();
                loop {
                    let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                    if ret.0 <= 0 {
                        break;
                    }
                    let _ = unsafe { TranslateMessage(&msg) };
                    unsafe { DispatchMessageW(&msg) };
                }
                if !progman_hwnd.0.is_null() {
                    let _ = unsafe { DestroyWindow(progman_hwnd) };
                    tray_log(&format!(
                        "progman destroyed shell_window={:#x}",
                        unsafe { GetShellWindow() }.0 as usize
                    ));
                }
                if progman_class_registered {
                    let _ =
                        unsafe { UnregisterClassW(w!("Progman"), Some(HINSTANCE(hinstance.0))) };
                }
                TRAY_PROTOCOL_WINDOW.store(0, Ordering::SeqCst);
                let _ = unsafe { UnregisterClassW(CLASS_NAME, Some(HINSTANCE(hinstance.0))) };
            })
            .map_err(|_| TrayError::Timeout)?;
        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(hwnd)) => Ok(Self {
                icons: shared_icons().clone(),
                hwnd,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => Err(TrayError::Timeout),
        }
    }

    /// Hidden message window handle.
    pub fn hwnd(&self) -> usize {
        self.hwnd
    }

    /// Shared icon store (lock, clone, release) for background polling.
    pub fn store(&self) -> Arc<Mutex<Vec<TrayIconEntry>>> {
        self.icons.clone()
    }

    /// Shared notification feed (captured from `NIF_INFO` balloon updates).
    pub fn notifications_store(&self) -> Arc<Mutex<Vec<TrayNotification>>> {
        shared_notifications().clone()
    }

    /// Snapshot of the currently registered notification icons.
    pub fn snapshot(&self) -> Vec<TrayIconEntry> {
        let mut icons = self.icons.lock().unwrap_or_else(|e| e.into_inner());
        prune_stale_icons(&mut icons);
        icons.clone()
    }
}

impl Drop for TrayIconServer {
    fn drop(&mut self) {
        if self.hwnd != 0 {
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.hwnd as *mut c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Ok(mut icons) = self.icons.lock() {
            icons.clear();
        }
        if let Ok(mut notifications) = shared_notifications().lock() {
            notifications.clear();
        }
        shared_flashes()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_payload(
        message: u32,
        owner: usize,
        id: u32,
        flags: u32,
        callback: u32,
        tip: &str,
        icon: usize,
    ) -> Vec<u8> {
        let mut nid = vec![0u8; 956];
        nid[0..4].copy_from_slice(&(956u32).to_le_bytes());
        nid[4..8].copy_from_slice(&(owner as u32).to_le_bytes());
        nid[8..12].copy_from_slice(&id.to_le_bytes());
        nid[12..16].copy_from_slice(&flags.to_le_bytes());
        nid[16..20].copy_from_slice(&callback.to_le_bytes());
        nid[20..24].copy_from_slice(&(icon as u32).to_le_bytes());
        for (i, unit) in tip.encode_utf16().take(127).enumerate() {
            nid[24 + i * 2..26 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        let mut out = Vec::with_capacity(8 + nid.len());
        out.extend_from_slice(&TRAY_NOTIFY_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&message.to_le_bytes());
        out.extend_from_slice(&nid);
        out
    }

    #[test]
    fn icon_handle_to_png_renders_real_pixels_without_white_square() {
        use windows::Win32::Graphics::Gdi::CreateBitmap;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateIconIndirect, DestroyIcon as UiDestroyIcon, ICONINFO, IDI_APPLICATION, LoadIconW,
        };

        // Load standard system icon (works for mask/color icons).
        let app_icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.expect("load IDI_APPLICATION");
        let app_png = icon_handle_to_png(app_icon.0 as usize).expect("system icon converts");
        assert!(app_png.starts_with(&[0x89, b'P', b'N', b'G']));

        // Build a 32x32 opaque red icon with alpha and verify pixels stay red (not white).
        let size = 32u32;
        let bmi = dib_bmi(size, size);
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .expect("create color dib");
        let pixel_bytes = (size * size * 4) as usize;
        unsafe {
            let raw = slice::from_raw_parts_mut(bits as *mut u8, pixel_bytes);
            for px in raw.as_chunks_mut::<4>().0.iter_mut() {
                px.copy_from_slice(&[0, 0, 255, 255]); // BGRA pure red
            }
        }
        let mask_bits = vec![0u8; (size * size / 8) as usize];
        let mask_bmp = unsafe {
            CreateBitmap(
                size as i32,
                size as i32,
                1,
                1,
                Some(mask_bits.as_ptr() as *const c_void),
            )
        };
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: bmp,
        };
        let hicon = unsafe { CreateIconIndirect(&info) }.expect("create red icon");
        let png_bytes = icon_handle_to_png(hicon.0 as usize).expect("red icon converts");
        let decoder = png::Decoder::new(std::io::Cursor::new(&png_bytes[..]));
        let mut reader = decoder.read_info().expect("png info");
        let mut buf = vec![0u8; reader.output_buffer_size().expect("png buffer size")];
        let out = reader.next_frame(&mut buf).expect("png frame");
        let frame = &buf[..out.buffer_size()];
        assert_eq!(out.width, size);
        assert_eq!(out.height, size);
        let center = ((size / 2 * size + size / 2) * 4) as usize;
        let px = &frame[center..center + 4];
        assert!(
            px[0] > 240 && px[1] < 15 && px[2] < 15 && px[3] == 255,
            "expected red pixel, got {px:?}"
        );

        unsafe {
            let _ = UiDestroyIcon(hicon);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            if !mask_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(mask_bmp.0));
            }
        }

        // exe fallback extracts a real icon too.
        let notepad_png = icon_from_exe_to_png(r"C:\Windows\System32\notepad.exe");
        assert!(
            notepad_png.is_some(),
            "notepad.exe fallback icon must exist"
        );
    }

    #[test]
    fn guid_bytes_match_windows_guid_memory_layout() {
        let cases = [
            (
                "{FBED1924-0F0E-4AE6-87D3-246DCD41EEE1}",
                "2419edfb0e0fe64a87d3246dcd41eee1",
            ),
            (
                "{3DE0B4EB-0B4E-4B01-830B-B505100E9F82}",
                "ebb4e03d4e0b014b830bb505100e9f82",
            ),
            (
                "{B4DC4F1F-85C1-4F15-8B1A-60CF5F1C4B3F}",
                "1f4fdcb4c185154f8b1a60cf5f1c4b3f",
            ),
        ];
        for (guid_str, expected_hex) in cases {
            let b = guid_string_to_memory_bytes(guid_str).expect("valid guid");
            let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
            assert_eq!(hex, expected_hex);
        }
        assert!(guid_string_to_memory_bytes("not-a-guid").is_none());
    }

    #[test]
    fn registry_match_distinguishes_huorong_uids_and_guid_records() {
        let huorong_exe = r"C:\Program Files\Huorong\Sysdiag\bin\HipsTray.exe";
        let records = vec![
            TrayRegistryRecord {
                uid: Some(420),
                exe_path: huorong_exe.to_string(),
                initial_tip: "火绒U盘防护".to_string(),
                ..Default::default()
            },
            TrayRegistryRecord {
                uid: Some(421),
                promoted: Some(0),
                exe_path: huorong_exe.to_string(),
                initial_tip: "火绒安全软件".to_string(),
                ..Default::default()
            },
            TrayRegistryRecord {
                guid: guid_string_to_memory_bytes("{FBED1924-0F0E-4AE6-87D3-246DCD41EEE1}"),
                exe_path: r"C:\Program Files\Tailscale\tailscale-ipn.exe".to_string(),
                ..Default::default()
            },
        ];
        let main_hr = match_tray_registry_record(&records, None, huorong_exe, 421).unwrap();
        assert_eq!(main_hr.initial_tip, "火绒安全软件");
        assert_eq!(main_hr.promoted, Some(0));
        let usb_hr = match_tray_registry_record(&records, None, huorong_exe, 420).unwrap();
        assert_eq!(usb_hr.initial_tip, "火绒U盘防护");
        assert_eq!(usb_hr.promoted, None);
        // Wrong UID on a multi-icon app must not silently take another icon's name.
        let unknown_id = match_tray_registry_record(&records, None, huorong_exe, 999);
        assert!(unknown_id.is_none());
        // Synthetic / unrecorded non-zero GUID must still fall back to path+UID.
        let unrecorded_guid = Some([0xAB; 16]);
        let fallback_uid =
            match_tray_registry_record(&records, unrecorded_guid, huorong_exe, 420).unwrap();
        assert_eq!(fallback_uid.initial_tip, "火绒U盘防护");

        let tailscale_guid = guid_string_to_memory_bytes("{FBED1924-0F0E-4AE6-87D3-246DCD41EEE1}");
        let ts = match_tray_registry_record(&records, tailscale_guid, "", 0).unwrap();
        assert!(ts.exe_path.ends_with("tailscale-ipn.exe"));
        if std::path::Path::new(&ts.exe_path).exists() {
            let title = friendly_title_from_parts(&ts.exe_path, "");
            assert!(
                !title.is_empty() && !title.to_ascii_lowercase().ends_with(".exe"),
                "got {title}"
            );
        }
        assert_eq!(
            first_nonempty_line("火绒安全软件\n版本号：6.0.9.5\n病毒库：2026-05-02"),
            "火绒安全软件"
        );
    }

    #[test]
    fn promoted_dword_registry_roundtrip_and_unset_default() {
        use windows::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, RegCreateKeyExW, RegDeleteTreeW,
        };
        let root = format!(
            r"Software\WinShell-RS-Test\TrayPromoted{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0)
        );
        let root_w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut root_h = HKEY::default();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(root_w.as_ptr()),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut root_h,
                None,
            )
        };
        assert_eq!(rc, ERROR_SUCCESS);
        let _root_guard = RegistryKeyGuard(root_h);

        let ts_guid_str = "{FBED1924-0F0E-4AE6-87D3-246DCD41EEE1}";
        let ts_guid = guid_string_to_memory_bytes(ts_guid_str);
        let ts_exe = r"C:\Program Files\Tailscale\tailscale-ipn.exe";
        // Child "111": Tailscale-like record with GUID and NO IsPromoted value.
        for (name, guid_opt, is_promoted_init) in [
            ("111", Some(ts_guid_str), None),
            (
                "222",
                Some("{AAAAAAAA-1111-2222-3333-BBBBBBBBBBBB}"),
                Some(1u32),
            ),
        ] {
            let sub = format!("{root}\\{name}");
            let sub_w: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
            let mut h = HKEY::default();
            assert_eq!(
                unsafe {
                    RegCreateKeyExW(
                        HKEY_CURRENT_USER,
                        PCWSTR(sub_w.as_ptr()),
                        None,
                        None,
                        REG_OPTION_NON_VOLATILE,
                        KEY_WRITE,
                        None,
                        &mut h,
                        None,
                    )
                },
                ERROR_SUCCESS
            );
            let g = RegistryKeyGuard(h);
            let set_str = |k: HKEY, nm: &str, val: &str| {
                let nm_w: Vec<u16> = nm.encode_utf16().chain(std::iter::once(0)).collect();
                let v_w: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes =
                    unsafe { std::slice::from_raw_parts(v_w.as_ptr() as *const u8, v_w.len() * 2) };
                assert_eq!(
                    unsafe { RegSetValueExW(k, PCWSTR(nm_w.as_ptr()), None, REG_SZ, Some(bytes)) },
                    ERROR_SUCCESS
                );
            };
            set_str(g.0, "IconGuid", guid_opt.unwrap());
            set_str(g.0, "ExecutablePath", ts_exe);
            if let Some(p) = is_promoted_init {
                let nm_w: Vec<u16> = "IsPromoted"
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let bytes = unsafe { std::slice::from_raw_parts(&p as *const u32 as *const u8, 4) };
                assert_eq!(
                    unsafe {
                        RegSetValueExW(g.0, PCWSTR(nm_w.as_ptr()), None, REG_DWORD, Some(bytes))
                    },
                    ERROR_SUCCESS
                );
            }
        }

        // 1. Tailscale-like record without IsPromoted -> None (native Win11 keeps it in overflow).
        let records = load_notify_icon_records_from_key(&root);
        let ts_rec = match_tray_registry_record(&records, ts_guid, "", 0).unwrap();
        assert_eq!(ts_rec.promoted, None);
        assert!(!ts_rec.promoted.map(|v| v != 0).unwrap_or(false));

        // 2. Record with explicit IsPromoted=1 -> Some(1); write 0 -> Some(0); write 1 -> Some(1).
        let g2 = guid_string_to_memory_bytes("{AAAAAAAA-1111-2222-3333-BBBBBBBBBBBB}");
        let rec2 = match_tray_registry_record(&records, g2, "", 0).unwrap();
        assert_eq!(rec2.promoted, Some(1u32));
        let sub222 = format!("{root}\\222");
        assert!(write_promoted_dword(&sub222, false));
        let reread = load_notify_icon_records_from_key(&root);
        assert_eq!(
            match_tray_registry_record(&reread, g2, "", 0)
                .unwrap()
                .promoted,
            Some(0u32)
        );
        assert!(write_promoted_dword(&sub222, true));
        let reread2 = load_notify_icon_records_from_key(&root);
        assert_eq!(
            match_tray_registry_record(&reread2, g2, "", 0)
                .unwrap()
                .promoted,
            Some(1u32)
        );
        // Never creates missing subkeys.
        assert!(!write_promoted_dword(&format!("{root}\\999"), true));

        let del_w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(del_w.as_ptr()));
        };
    }

    #[test]
    fn empty_tip_and_owner_does_not_wipe_known_fields() {
        let mut icons = Vec::new();
        let add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x77,
            5,
            NIF_TIP,
            0x99,
            "Tailscale",
            0,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &add, Some(vec![1, 2])));
        icons[0].owner_exe = r"C:\Program Files\Tailscale\tailscale-ipn.exe".to_string();

        // Re-ADD with empty szTip (app restart / re-register without tip).
        let readd =
            parse_tray_notify(&build_payload(NIM_ADD, 0x77, 5, NIF_ICON, 0x99, "", 0)).unwrap();
        assert!(apply_tray_event(&mut icons, &readd, None));
        assert_eq!(icons[0].tip, "Tailscale");
        assert_eq!(
            icons[0].owner_exe,
            r"C:\Program Files\Tailscale\tailscale-ipn.exe"
        );
        assert!(
            icons[0].png.is_some(),
            "png preserved when NIM_ADD has no converted png"
        );

        // MODIFY NIF_TIP with empty string must not clear the friendly title either.
        let mod_empty =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x77, 5, NIF_TIP, 0, "", 0)).unwrap();
        assert!(apply_tray_event(&mut icons, &mod_empty, None));
        assert_eq!(icons[0].tip, "Tailscale");

        // Non-empty real tip still updates normally.
        let mod_real = parse_tray_notify(&build_payload(
            NIM_MODIFY,
            0x77,
            5,
            NIF_TIP,
            0,
            "Tailscale 已连接",
            0,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &mod_real, None));
        assert_eq!(icons[0].tip, "Tailscale 已连接");
    }

    #[test]
    fn real_notify_icon_settings_readonly_matches_huorong_and_tailscale() {
        let records = load_notify_icon_records_from_key(r"Control Panel\NotifyIconSettings");
        if records.is_empty() {
            return; // Non-standard machine without Explorer tray settings.
        }
        let huorong_exe = r"C:\Program Files\Huorong\Sysdiag\bin\HipsTray.exe";
        if records
            .iter()
            .any(|r| r.exe_path.eq_ignore_ascii_case(huorong_exe))
        {
            let rec = match_tray_registry_record(&records, None, huorong_exe, 421)
                .expect("huorong UID=421 record");
            assert!(
                rec.initial_tip.contains("火绒"),
                "unexpected tip {}",
                rec.initial_tip
            );
            assert!(
                !expand_known_folder_path(
                    r"{6D809377-6AF0-444B-8957-A3773F02200E}\Tailscale\tailscale-ipn.exe"
                )
                .contains('{')
            );
        }
        let ts_guid = guid_string_to_memory_bytes("{FBED1924-0F0E-4AE6-87D3-246DCD41EEE1}");
        if records.iter().any(|r| r.guid == ts_guid) {
            let rec =
                match_tray_registry_record(&records, ts_guid, "", 0).expect("tailscale record");
            assert!(
                rec.exe_path
                    .eq_ignore_ascii_case(r"C:\Program Files\Tailscale\tailscale-ipn.exe"),
                "expanded exe={}",
                rec.exe_path
            );
        }
    }

    #[test]
    fn parses_tray_notify_payload_and_rejects_bad_signature() {
        let payload = build_payload(
            NIM_ADD,
            0x1234,
            7,
            NIF_ICON | NIF_TIP | NIF_MESSAGE,
            0x8001,
            "测试托盘",
            0x2222,
        );
        let event = parse_tray_notify(&payload).expect("valid payload");
        assert_eq!(event.message, NIM_ADD);
        assert_eq!(event.owner_hwnd, 0x1234);
        assert_eq!(event.id, 7);
        assert_eq!(event.flags, NIF_ICON | NIF_TIP | NIF_MESSAGE);
        assert_eq!(event.callback_message, 0x8001);
        assert_eq!(event.tip, "测试托盘");
        assert_eq!(event.icon, 0x2222);
        let mut bad = payload.clone();
        bad[0] = 0;
        assert!(parse_tray_notify(&bad).is_none());
        assert!(parse_tray_notify(&payload[..6]).is_none());
    }

    #[test]
    fn add_modify_delete_lifecycle_tracks_identity_and_fields() {
        let mut icons = Vec::new();
        let add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x10,
            1,
            NIF_TIP | NIF_MESSAGE,
            0x9000,
            "旧提示",
            0,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &add, Some(vec![1, 2, 3])));
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].tip, "旧提示");
        assert_eq!(icons[0].callback_message, 0x9000);
        assert!(icons[0].png.is_some());

        let modify =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x10, 1, NIF_TIP, 0, "新提示", 0))
                .unwrap();
        assert!(apply_tray_event(&mut icons, &modify, None));
        assert_eq!(icons[0].tip, "新提示");
        assert_eq!(icons[0].callback_message, 0x9000);
        assert!(
            icons[0].png.is_some(),
            "modify without NIF_ICON keeps the icon"
        );

        // Same uID on another owner is independent.
        let other = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x20,
            1,
            NIF_TIP,
            0x9100,
            "另一图标",
            0,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &other, None));
        assert_eq!(icons.len(), 2);

        let delete = parse_tray_notify(&build_payload(NIM_DELETE, 0x10, 1, 0, 0, "", 0)).unwrap();
        assert!(apply_tray_event(&mut icons, &delete, None));
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].owner_hwnd, 0x20);
        assert!(!apply_tray_event(&mut icons, &delete, None));
    }

    #[test]
    fn prune_stale_icons_drops_dead_owner_windows() {
        let mut icons = vec![
            click_test_entry(0x1111, 0),
            click_test_entry(0x2222, 4),
            click_test_entry(0, 0),
        ];
        icons[1].id = 0x88;
        let pruned = prune_stale_icons_with(&mut icons, |hwnd| hwnd != 0x2222);
        assert_eq!(pruned, 1);
        assert_eq!(icons.len(), 2);
        assert_eq!(icons[0].owner_hwnd, 0x1111);
        // Zero-handle entries stay because their owner cannot be validated.
        assert_eq!(icons[1].owner_hwnd, 0);
        // Pruning is idempotent.
        assert_eq!(prune_stale_icons_with(&mut icons, |hwnd| hwnd != 0x2222), 0);
    }

    #[test]
    fn shell_hook_flash_predicate_matches_only_shellhook_flash() {
        assert!(is_shell_hook_flash(0xC123, 0xC123, HSHELL_FLASH as usize));
        assert!(!is_shell_hook_flash(0, 0xC123, HSHELL_FLASH as usize));
        assert!(!is_shell_hook_flash(0xC123, 0xC124, HSHELL_FLASH as usize));
        assert!(!is_shell_hook_flash(0xC123, 0xC123, 0x0003));
    }

    #[test]
    fn icon_or_balloon_changes_mark_attention_but_initial_add_does_not() {
        let mut icons = Vec::new();
        let add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x40,
            3,
            NIF_TIP | NIF_MESSAGE,
            0x9000,
            "微信",
            0,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &add, Some(vec![1, 2, 3])));
        assert_eq!(icons[0].attention_at_ms, 0);

        let same_icon =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x40, 3, NIF_ICON, 0, "微信", 0)).unwrap();
        assert!(apply_tray_event(
            &mut icons,
            &same_icon,
            Some(vec![1, 2, 3])
        ));
        assert_eq!(icons[0].attention_at_ms, 0);

        // App-driven icon swaps (e.g. WeChat's hIcon alternation) must NOT raise
        // local orange-background attention; the icon frames themselves render
        // the blink natively, exactly like Explorer.
        assert!(apply_tray_event(
            &mut icons,
            &same_icon,
            Some(vec![4, 5, 6])
        ));
        assert_eq!(icons[0].attention_at_ms, 0);

        let mut balloon =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x40, 3, NIF_INFO, 0, "微信", 0)).unwrap();
        balloon.info_title = "新消息".to_string();
        balloon.info = "你好".to_string();
        assert!(apply_tray_event(&mut icons, &balloon, None));
        assert!(icons[0].attention_at_ms > 0);
    }

    #[test]
    fn guid_icon_setversion_without_nif_guid_flag_upgrades_callback_to_v4() {
        const GUID: [u8; 16] = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
            0xff, 0x01,
        ];
        let mut icons = Vec::new();
        let mut add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x60,
            0,
            NIF_TIP | NIF_MESSAGE | NIF_GUID,
            0x9001,
            "自写托盘程序",
            0,
        ))
        .unwrap();
        add.guid = GUID;
        assert!(apply_tray_event(&mut icons, &add, None));
        assert_eq!(icons[0].guid, Some(GUID));

        // NIM_SETVERSION carries the GUID in guidItem but leaves uFlags = 0.
        let mut version =
            parse_tray_notify(&build_payload(NIM_SETVERSION, 0x60, 0, 0, 0, "", 0)).unwrap();
        version.guid = GUID;
        version.version = 4;
        assert!(apply_tray_event(&mut icons, &version, None));
        assert_eq!(icons[0].version, 4);

        let (wparam, lparam) =
            tray_callback_params(icons[0].version, icons[0].id, NIN_SELECT, 640, 480);
        assert_eq!(wparam as u32, 640 | (480 << 16));
        assert_eq!(lparam as u32, NIN_SELECT);

        let mut modify = parse_tray_notify(&build_payload(
            NIM_MODIFY,
            0x60,
            77,
            NIF_TIP,
            0,
            "提示刷新",
            0,
        ))
        .unwrap();
        modify.guid = GUID;
        assert!(apply_tray_event(&mut icons, &modify, None));
        assert_eq!(icons[0].tip, "提示刷新");

        let mut delete =
            parse_tray_notify(&build_payload(NIM_DELETE, 0x60, 0, 0, 0, "", 0)).unwrap();
        delete.guid = GUID;
        assert!(apply_tray_event(&mut icons, &delete, None));
        assert!(icons.is_empty());
    }

    #[test]
    fn modify_missing_icon_fails_and_state_version_are_applied() {
        let mut icons = Vec::new();
        let modify =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x30, 2, NIF_TIP, 0, "x", 0)).unwrap();
        assert!(!apply_tray_event(&mut icons, &modify, None));
        let add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x30,
            2,
            NIF_TIP | NIF_MESSAGE,
            0x7777,
            "a",
            0,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &add, None));
        let hidden =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x30, 2, NIF_STATE, 0, "", 0)).unwrap();
        let mut hidden = hidden;
        hidden.state = NIS_HIDDEN;
        hidden.state_mask = NIS_HIDDEN;
        assert!(apply_tray_event(&mut icons, &hidden, None));
        assert!(icons[0].hidden);
        let version =
            parse_tray_notify(&build_payload(NIM_SETVERSION, 0x30, 2, 0, 0, "", 0)).unwrap();
        let mut version = version;
        version.version = 4;
        assert!(apply_tray_event(&mut icons, &version, None));
        assert_eq!(icons[0].version, 4);
    }

    #[test]
    fn notification_from_nif_info_uses_title_body_and_source() {
        let mut event = parse_tray_notify(&build_payload(
            NIM_MODIFY,
            0x50,
            1,
            NIF_INFO | NIF_TIP,
            0,
            "来源提示",
            0,
        ))
        .unwrap();
        event.info_title = "测试通知".to_string();
        event.info = "来自托盘气泡的正文".to_string();
        let notification = notification_from_event(&event, "来源提示", "12:30".to_string())
            .expect("NIF_INFO with body yields a notification");
        assert_eq!(notification.title, "测试通知");
        assert_eq!(notification.body, "来自托盘气泡的正文");
        assert_eq!(notification.source, "来源提示");
        assert_eq!(notification.time_label, "12:30");

        // Empty title falls back, empty body is ignored, non-NIM_MODIFY ignored.
        event.info_title.clear();
        event.info = "正文".to_string();
        assert_eq!(
            notification_from_event(&event, "", "09:05".into())
                .unwrap()
                .title,
            "通知"
        );
        assert_eq!(
            notification_from_event(&event, "", "09:05".into())
                .unwrap()
                .source,
            "来源提示"
        );
        event.info = "   ".to_string();
        assert!(notification_from_event(&event, "来源提示", "09:05".into()).is_none());
        event.info = "正文".to_string();
        event.message = NIM_ADD;
        assert!(notification_from_event(&event, "来源提示", "09:05".into()).is_none());
    }

    #[test]
    fn truncated_payload_does_not_panic() {
        let full = build_payload(NIM_ADD, 0x40, 3, NIF_TIP, 0, "truncated", 0);
        for len in 0..=full.len() {
            let _ = parse_tray_notify(&full[..len]);
        }
        assert!(parse_tray_notify(&full[..30]).is_none());
        let event = parse_tray_notify(&full[..40]).unwrap();
        assert_eq!(event.id, 3);
        assert_eq!(event.tip, "trun");
    }

    #[test]
    fn tray_click_messages_match_explorer_v4_and_legacy_sequences() {
        assert_eq!(
            tray_click_messages(4, TrayClickKind::Left),
            &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]
        );
        assert_eq!(
            tray_click_messages(4, TrayClickKind::DoubleClick),
            &[WM_LBUTTONDBLCLK, WM_LBUTTONUP, NIN_SELECT]
        );
        assert_eq!(
            tray_click_messages(4, TrayClickKind::Right),
            &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]
        );
        assert_eq!(
            tray_click_messages(3, TrayClickKind::Left),
            &[WM_LBUTTONDOWN, WM_LBUTTONUP]
        );
        assert_eq!(
            tray_click_messages(0, TrayClickKind::DoubleClick),
            &[WM_LBUTTONDBLCLK, WM_LBUTTONUP]
        );
        assert_eq!(
            tray_click_messages(0, TrayClickKind::Right),
            &[WM_RBUTTONDOWN, WM_RBUTTONUP]
        );
    }

    #[test]
    fn double_click_time_is_clamped_system_value() {
        let expected = (unsafe { GetDoubleClickTime() } as u64).clamp(100, 10_000);
        assert_eq!(double_click_time_ms(), expected);
        assert!((100..=10_000).contains(&double_click_time_ms()));
    }

    #[test]
    fn tray_callback_params_pack_v4_coordinates_and_legacy_ids() {
        let (w, l) = tray_callback_params(4, 0x77, WM_LBUTTONDOWN, 1610, 953);
        assert_eq!(w & 0xffff, 1610);
        assert_eq!(w >> 16, 953);
        assert_eq!(l & 0xffff, WM_LBUTTONDOWN as usize);
        assert_eq!(l >> 16, 0x77);
        // Negative multi-monitor coordinates keep their two's-complement bits.
        let (w, _) = tray_callback_params(4, 1, NIN_SELECT, -1920, 20);
        assert_eq!(w & 0xffff, (-1920i16) as u16 as usize);
        assert_eq!(w >> 16, 20);
        let (w, l) = tray_callback_params(3, 0x55, WM_LBUTTONUP, 10, 20);
        assert_eq!((w, l), (0x55, WM_LBUTTONUP as usize));
    }

    #[test]
    fn tray_get_rect_packs_size_and_signed_origin_for_shell32() {
        assert_eq!(pack_rect_pair(24, 20) as u32, (24u32) | (20u32 << 16));
        let packed = pack_rect_pair(-1920, 20) as u32;
        assert_eq!(packed & 0xffff, (-1920i16) as u16 as u32);
        assert_eq!(packed >> 16, 20);
    }

    #[test]
    fn tray_get_rect_query_resolves_matching_icon_and_tray_fallback() {
        let owner = 0x1234_ABCDusize;
        let id = 0x55AAu32;
        let entry = TrayIconEntry {
            owner_hwnd: owner,
            id,
            ..click_test_entry(owner as isize, 0)
        };
        shared_icons()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
        shared_tray_fallback_rect()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        remember_tray_click_anchor(owner, id, 500, 700);
        register_tray_fallback_slot_rect((1600, 1032, 1632, 1080));
        let mut payload = [0u8; 40];
        payload[0..4].copy_from_slice(&TRAY_NOTIFY_SIGNATURE.to_le_bytes());
        payload[4..8].copy_from_slice(&2u32.to_le_bytes());
        payload[8..12].copy_from_slice(&32u32.to_le_bytes());
        payload[16..20].copy_from_slice(&(owner as u32).to_le_bytes());
        payload[20..24].copy_from_slice(&id.to_le_bytes());
        // Never returns stale click anchors like (488, 688); falls back to the tray anchor.
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(32, 48) as u32
        );
        payload[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(1600, 1032) as u32
        );
        // Unknown identity must fail so shell32 returns E_FAIL instead of a bogus rect.
        payload[20..24].copy_from_slice(&0x7777u32.to_le_bytes());
        assert_eq!(handle_tray_get_rect_query(&payload), 0);
        shared_icons()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|item| !(item.owner_hwnd == owner && item.id == id));
        shared_tray_click_anchors()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(owner as u32, id));
        shared_tray_fallback_rect()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    #[test]
    fn tray_get_rect_prefers_fixed_slot_rect_over_drifted_anchors() {
        let owner = 0x2345_BCDEusize;
        let id = 0x66BBu32;
        let entry = TrayIconEntry {
            owner_hwnd: owner,
            id,
            ..click_test_entry(owner as isize, 0)
        };
        shared_icons()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
        remember_tray_click_anchor(owner, id, 500, 700);
        // Fixed slot rect near the bottom-right taskbar tray.
        register_tray_slot_rect(owner, id, (2214, 1392, 2246, 1440));
        assert_eq!(tray_slot_rect(owner, id), Some((2214, 1392, 2246, 1440)));

        let mut payload = [0u8; 40];
        payload[0..4].copy_from_slice(&TRAY_NOTIFY_SIGNATURE.to_le_bytes());
        payload[4..8].copy_from_slice(&2u32.to_le_bytes());
        payload[8..12].copy_from_slice(&32u32.to_le_bytes());
        payload[16..20].copy_from_slice(&(owner as u32).to_le_bytes());
        payload[20..24].copy_from_slice(&id.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(32, 48) as u32
        );
        payload[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(2214, 1392) as u32
        );
        // Even if a click or stray anchor write records a far-away point (e.g.
        // upper-left screen area), Shell_NotifyIconGetRect keeps returning the
        // stable icon slot rect so hover popups never chase the cursor away.
        remember_tray_click_anchor(owner, id, 512, 405);
        payload[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(32, 48) as u32
        );
        payload[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(2214, 1392) as u32
        );

        forget_tray_slot_rect(owner, id);
        assert_eq!(tray_slot_rect(owner, id), None);
        shared_icons()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|item| !(item.owner_hwnd == owner && item.id == id));
        shared_tray_click_anchors()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(owner as u32, id));
    }

    static CLICK_TEST_RECEIVED: Mutex<Vec<(u32, usize, isize)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn click_test_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // Only the callback message reaches an application's tray handler;
        // the actual tray event is packed into the low word of lParam.
        if msg == 0x8001 {
            CLICK_TEST_RECEIVED
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .push((msg, wparam.0, lparam.0));
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn pump_click_messages(expected: usize) -> Vec<(u32, usize, isize)> {
        let deadline = std::time::Instant::now() + Duration::from_millis(800);
        loop {
            let mut msg = MSG::default();
            while unsafe {
                windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
            }
            .as_bool()
            {
                let _ = unsafe { DispatchMessageW(&msg) };
            }
            let snapshot = CLICK_TEST_RECEIVED
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .clone();
            if snapshot.len() >= expected || std::time::Instant::now() >= deadline {
                return snapshot;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn click_test_entry(owner: isize, version: u32) -> TrayIconEntry {
        TrayIconEntry {
            owner_hwnd: owner as usize,
            id: 0x77,
            callback_message: 0x8001,
            tip: String::new(),
            png: None,
            icon_blank: false,
            hidden: false,
            state: 0,
            version,
            guid: None,
            info_title: String::new(),
            info: String::new(),
            info_flags: 0,
            owner_exe: String::new(),
            attention_at_ms: 0,
        }
    }

    /// End-to-end Win32 check: real hidden owner window + real PostMessage queue,
    /// confirming the same callback sequences Explorer produces on Windows 11.
    #[test]
    fn post_tray_click_posts_native_sequences_to_real_window() {
        let class_name = format!("WinShellTrayClickTest{}", std::process::id());
        let class_wide: Vec<u16> = class_name.encode_utf16().chain(Some(0)).collect();
        let class_ptr = PCWSTR(class_wide.as_ptr());
        let hinstance = unsafe { GetModuleHandleW(None) }.expect("module handle");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(click_test_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_ptr,
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassExW(&wc) }, 0, "register test class");
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_ptr,
                w!("WinShellTrayClickTest"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(HINSTANCE(hinstance.0)),
                None,
            )
        }
        .expect("create hidden owner window");

        let mut cursor = POINT::default();
        let _ = unsafe { GetCursorPos(&mut cursor) };
        let expected_wparam =
            ((cursor.x as i16 as u16) as usize) | (((cursor.y as i16 as u16) as usize) << 16);

        CLICK_TEST_RECEIVED
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
        let v4 = click_test_entry(hwnd.0 as isize, 4);
        assert!(post_tray_click(&v4, TrayClickKind::Left));
        let received = pump_click_messages(3);
        assert_eq!(
            received
                .iter()
                .map(|m| (m.2 as usize) & 0xffff)
                .collect::<Vec<_>>(),
            vec![
                WM_LBUTTONDOWN as usize,
                WM_LBUTTONUP as usize,
                NIN_SELECT as usize
            ]
        );
        for (msg, wparam, lparam) in &received {
            assert_eq!(*msg, 0x8001);
            assert_eq!(*wparam, expected_wparam);
            assert_eq!(((*lparam as usize) >> 16) & 0xffff, 0x77);
        }

        CLICK_TEST_RECEIVED
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
        assert!(post_tray_click(&v4, TrayClickKind::DoubleClick));
        let received = pump_click_messages(3);
        assert_eq!(
            received
                .iter()
                .map(|m| (m.2 as usize) & 0xffff)
                .collect::<Vec<_>>(),
            vec![
                WM_LBUTTONDBLCLK as usize,
                WM_LBUTTONUP as usize,
                NIN_SELECT as usize
            ]
        );

        CLICK_TEST_RECEIVED
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
        assert!(post_tray_click(&v4, TrayClickKind::Right));
        let received = pump_click_messages(3);
        assert_eq!(
            received
                .iter()
                .map(|m| (m.2 as usize) & 0xffff)
                .collect::<Vec<_>>(),
            vec![
                WM_RBUTTONDOWN as usize,
                WM_RBUTTONUP as usize,
                WM_CONTEXTMENU as usize
            ]
        );

        // Legacy v3 apps still receive their original two-message protocol:
        // wParam = uID, lParam = raw mouse message.
        CLICK_TEST_RECEIVED
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clear();
        let legacy = click_test_entry(hwnd.0 as isize, 3);
        assert!(post_tray_click(&legacy, TrayClickKind::Left));
        let received = pump_click_messages(2);
        assert_eq!(
            received,
            vec![
                (0x8001, 0x77, WM_LBUTTONDOWN as isize),
                (0x8001, 0x77, WM_LBUTTONUP as isize),
            ]
        );

        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = unsafe { UnregisterClassW(class_ptr, Some(HINSTANCE(hinstance.0))) };
    }

    #[test]
    fn weixin_hicon_zero_alternation_drives_icon_blank_not_attention() {
        let mut icons = Vec::new();
        let add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x100,
            0,
            NIF_ICON | NIF_TIP,
            0x8001,
            "微信",
            0x1234,
        ))
        .unwrap();
        assert!(apply_tray_event(&mut icons, &add, Some(vec![1, 2, 3])));
        assert!(!icons[0].icon_blank);
        icons[0].attention_at_ms = 12345;

        let mut cached_png = vec![1, 2, 3];
        for _ in 0..5 {
            let hide = parse_tray_notify(&build_payload(
                NIM_MODIFY, 0x100, 0, NIF_ICON, 0x8001, "微信", 0,
            ))
            .unwrap();
            assert!(apply_tray_event(&mut icons, &hide, None));
            assert!(icons[0].icon_blank);
            assert_eq!(icons[0].png.as_deref(), Some(cached_png.as_slice()));
            assert_eq!(icons[0].attention_at_ms, 12345);

            let next_png = if cached_png == vec![1, 2, 3] {
                vec![4, 5, 6]
            } else {
                vec![1, 2, 3]
            };
            let show = parse_tray_notify(&build_payload(
                NIM_MODIFY, 0x100, 0, NIF_ICON, 0x8001, "微信", 0x5678,
            ))
            .unwrap();
            assert!(apply_tray_event(&mut icons, &show, Some(next_png.clone())));
            cached_png = next_png;
            assert!(!icons[0].icon_blank);
            assert_eq!(icons[0].png.as_deref(), Some(cached_png.as_slice()));
            assert_eq!(icons[0].attention_at_ms, 12345);
        }

        // NIF_INFO balloon still raises attention.
        let mut balloon = parse_tray_notify(&build_payload(
            NIM_MODIFY, 0x100, 0, NIF_INFO, 0x8001, "微信", 0,
        ))
        .unwrap();
        balloon.info = "新消息".to_string();
        assert!(apply_tray_event(&mut icons, &balloon, None));
        assert!(icons[0].attention_at_ms > 12345);
    }

    static MOVE_TEST_RECEIVED: Mutex<Vec<(u32, usize, isize)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn move_test_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == 0x8002 {
            MOVE_TEST_RECEIVED
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .push((msg, wparam.0, lparam.0));
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    #[test]
    fn post_tray_mouse_move_packs_v4_and_legacy_params() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CS_HREDRAW, CS_VREDRAW, CreateWindowExW, RegisterClassW, WINDOW_EX_STYLE,
        };
        let hinstance = unsafe { GetModuleHandleW(None) }.unwrap();
        let class_name: Vec<u16> = "WinShellMoveTestWnd\0".encode_utf16().collect();
        let wc = windows::Win32::UI::WindowsAndMessaging::WNDCLASSW {
            lpfnWndProc: Some(move_test_wndproc),
            hInstance: HINSTANCE(hinstance.0),
            lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
            style: CS_HREDRAW | CS_VREDRAW,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassW(&wc) };
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::PCWSTR(class_name.as_ptr()),
                windows::core::PCWSTR(class_name.as_ptr()),
                WS_OVERLAPPED,
                0,
                0,
                10,
                10,
                None,
                None,
                Some(HINSTANCE(hinstance.0)),
                None,
            )
        }
        .unwrap();

        MOVE_TEST_RECEIVED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let v4 = TrayIconEntry {
            version: 4,
            id: 0x42,
            ..click_test_entry(hwnd.0 as isize, 4)
        };
        let mut v4_entry = v4.clone();
        v4_entry.callback_message = 0x8002;
        assert!(post_tray_mouse_move(&v4_entry, 1500, 1040));
        let legacy = TrayIconEntry {
            version: 3,
            callback_message: 0x8002,
            ..click_test_entry(hwnd.0 as isize, 3)
        };
        assert!(post_tray_mouse_move(&legacy, 1500, 1040));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut received = Vec::new();
        while std::time::Instant::now() < deadline {
            unsafe {
                let mut msg = MSG::default();
                while windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
                .as_bool()
                {
                    let _ = DispatchMessageW(&msg);
                }
            }
            received = MOVE_TEST_RECEIVED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            if received.len() >= 2 {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            received.len(),
            2,
            "expected v4 + legacy WM_MOUSEMOVE, got {received:?}"
        );
        let (w4, l4) = (received[0].1, received[0].2);
        assert_eq!(w4 & 0xffff, (1500u16 as usize));
        assert_eq!(w4 >> 16, (1040u16 as usize));
        assert_eq!(l4 & 0xffff, WM_MOUSEMOVE as isize);
        assert_eq!((l4 >> 16) & 0xffff, 0x42);
        assert_eq!(
            (received[1].1, received[1].2),
            (0x77usize, WM_MOUSEMOVE as isize)
        );

        // Missing callback or null owner must safely return false.
        let no_cb = TrayIconEntry {
            callback_message: 0,
            ..click_test_entry(hwnd.0 as isize, 0)
        };
        assert!(!post_tray_mouse_move(&no_cb, 1, 1));

        let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::UnregisterClassW(
                windows::core::PCWSTR(class_name.as_ptr()),
                Some(HINSTANCE(hinstance.0)),
            )
        };
    }

    #[test]
    fn appbar_get_taskbar_pos_parses_wire_and_fills_only_taskbar_fields() {
        let mut wire = [0u8; 64];
        wire[0..4].copy_from_slice(&40u32.to_le_bytes()); // cbSize
        wire[4..8].copy_from_slice(&0x1234u32.to_le_bytes()); // caller hwnd
        wire[8..12].copy_from_slice(&0x8001u32.to_le_bytes()); // callback
        wire[40..44].copy_from_slice(&5u32.to_le_bytes()); // ABM_GETTASKBARPOS
        wire[48..50].copy_from_slice(&0x0042u16.to_le_bytes()); // global atom
        assert_eq!(parse_appbar_query(&wire), Some((5, 0x0042)));
        assert_eq!(parse_appbar_query(&wire[..63]), None);

        let geometry = TrayTaskbarGeometry {
            edge: 3,
            left: 0,
            top: 1032,
            right: 1920,
            bottom: 1080,
        };
        let mut payload = [0xAAu8; 40];
        assert!(write_appbar_get_taskbar_pos(&mut payload, &geometry));
        // Only uEdge (offset 12) and rc (offset 16..32) are overwritten; the
        // caller's hwnd/callback/lParam fields stay untouched.
        assert_eq!(&payload[0..12], &[0xAAu8; 12]);
        assert_eq!(u32::from_le_bytes(payload[12..16].try_into().unwrap()), 3);
        assert_eq!(i32::from_le_bytes(payload[16..20].try_into().unwrap()), 0);
        assert_eq!(
            i32::from_le_bytes(payload[20..24].try_into().unwrap()),
            1032
        );
        assert_eq!(
            i32::from_le_bytes(payload[24..28].try_into().unwrap()),
            1920
        );
        assert_eq!(
            i32::from_le_bytes(payload[28..32].try_into().unwrap()),
            1080
        );
        assert_eq!(&payload[32..40], &[0xAAu8; 8]);
        let mut too_small = [0u8; 31];
        assert!(!write_appbar_get_taskbar_pos(&mut too_small, &geometry));
    }

    #[test]
    fn cached_icon_snapshot_requires_valid_png() {
        assert!(!valid_tray_png_snapshot(b""));
        assert!(!valid_tray_png_snapshot(
            b"\x89PNG\r\n\x1a\nnot-a-png-at-all"
        ));
        // Minimal synthetic PNG marker sequence with signature + IHDR + IEND.
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&[0u8; 20]);
        png.extend_from_slice(b"IEND");
        assert!(valid_tray_png_snapshot(&png));
        png[12] = b'X';
        assert!(!valid_tray_png_snapshot(&png));
    }

    #[test]
    fn guid_icon_with_zero_hicon_never_renders_blank() {
        const GUID: [u8; 16] = [
            0x24, 0xed, 0x19, 0xfb, 0x0e, 0x0f, 0xe6, 0x4a, 0x87, 0xd3, 0x24, 0x6d, 0xcd, 0x41,
            0xee, 0xe1,
        ];
        let mut icons = Vec::new();
        let mut add = parse_tray_notify(&build_payload(
            NIM_ADD,
            0x70,
            0,
            NIF_MESSAGE | NIF_STATE | NIF_GUID,
            0x9002,
            "",
            0,
        ))
        .unwrap();
        add.guid = GUID;
        add.state_mask = NIS_HIDDEN;
        add.state = NIS_HIDDEN;
        assert!(apply_tray_event(&mut icons, &add, None));
        assert_eq!(icons[0].guid, Some(GUID));
        assert!(!icons[0].icon_blank);
        // Even if a later NIM_MODIFY carries NIF_ICON with hIcon = 0, a GUID
        // entry is never blanked out (Tailscale/walk icon-protocol behavior).
        let mut modify =
            parse_tray_notify(&build_payload(NIM_MODIFY, 0x70, 0, NIF_ICON, 0x9002, "", 0))
                .unwrap();
        modify.guid = GUID;
        assert!(apply_tray_event(&mut icons, &modify, None));
        assert!(!icons[0].icon_blank);
    }
}
