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
use std::slice;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    CloseHandle, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow,
    DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetIconInfo, GetMessageW,
    GetWindowTextW, GetWindowThreadProcessId, HICON, HWND_BROADCAST, ICONINFO, IsWindow, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterShellHookWindow,
    RegisterWindowMessageW, TranslateMessage, UnregisterClassW, WINDOW_EX_STYLE, WM_CLOSE,
    WM_COPYDATA, WM_DESTROY, WNDCLASSEXW, WS_OVERLAPPED, WS_POPUP,
};

#[link(name = "user32")]
unsafe extern "system" {
    fn SetShellWindow(hwnd: HWND) -> i32;
    fn GetShellWindow() -> HWND;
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
                    "当前桌面已存在 Shell_TrayWnd（Explorer 正在运行），已跳过托盘协议监听"
                )
            }
            TrayError::RegisterClassFailed(code) => {
                write!(f, "注册 Shell_TrayWnd 窗口类失败（错误 {code}）")
            }
            TrayError::CreateWindowFailed(code) => {
                write!(f, "创建 Shell_TrayWnd 消息窗口失败（错误 {code}）")
            }
            TrayError::Timeout => write!(f, "托盘协议监听线程启动超时"),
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

/// A balloon/toast notification captured from `NIM_MODIFY` + `NIF_INFO`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayNotification {
    pub title: String,
    pub body: String,
    pub source: String,
    pub time_label: String,
    /// Full image path of the tray icon owner, used by taskbar badges and
    /// per-app notification clearing. Empty when the owner could not be
    /// resolved (or in parser tests).
    pub owner_exe: String,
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
        title: if title.is_empty() {
            "通知".to_string()
        } else {
            title.to_string()
        },
        body: body.to_string(),
        source: if source.is_empty() {
            "托盘图标".to_string()
        } else {
            source.to_string()
        },
        time_label,
        owner_exe: String::new(),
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
                let previous_png = existing.png.clone();
                *existing = entry;
                if existing.png.is_none() {
                    existing.png = keep_png;
                }
                if existing.png != previous_png {
                    existing.attention_at_ms = unix_ms_now();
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
            if event.flags & NIF_MESSAGE != 0 {
                entry.callback_message = event.callback_message;
            }
            if event.flags & NIF_ICON != 0
                && let Some(png) = png
            {
                if entry.png.as_deref() != Some(png.as_slice()) {
                    entry.attention_at_ms = unix_ms_now();
                }
                entry.png = Some(png);
            }
            if event.flags & NIF_TIP != 0 {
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

fn pack_rect_pair(low: i32, high: i32) -> isize {
    let low = (low as i16 as u16) as u32;
    let high = (high as i16 as u16) as u32;
    (low | (high << 16)) as i32 as isize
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
    let found = {
        let icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
        icons.iter().any(|entry| {
            if query_guid != [0u8; 16] && entry.guid == Some(query_guid) {
                return true;
            }
            entry.owner_hwnd as u32 == query_hwnd && entry.id == query_id
        })
    };
    if !found {
        return 0;
    }
    let (x, y) = shared_tray_click_anchors()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(query_hwnd, query_id))
        .copied()
        .unwrap_or_else(|| {
            let mut point = POINT::default();
            if unsafe { GetCursorPos(&mut point) }.is_ok() {
                (point.x, point.y)
            } else {
                (0, 0)
            }
        });
    let width = 24i32;
    let height = 24i32;
    let left = x - width / 2;
    let top = y - height / 2;
    static DEBUG_GETRECT: OnceLock<bool> = OnceLock::new();
    if *DEBUG_GETRECT.get_or_init(|| std::env::var_os("WIN_SHELL_TRAY_DEBUG_MESSAGES").is_some()) {
        tray_log(&format!(
            "getrect query opcode={opcode} hwnd={query_hwnd:#x} id={query_id} found={found} anchor={x},{y}"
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

unsafe fn bitmap_to_rgba(
    hbm_color: HBITMAP,
    hbm_mask: Option<HBITMAP>,
) -> Result<(u32, u32, Vec<u8>), u32> {
    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(hbm_color.0),
            size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut _),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return Err(2);
    }
    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight as u32;
    let pixels = (width as usize).saturating_mul(height as usize);
    let hdc: HDC = unsafe { GetDC(None) };
    if hdc.is_invalid() {
        return Err(2);
    }
    let mut color_bmi = dib_bmi(width, height);
    let mut color = vec![0u8; pixels * 4];
    let rows = unsafe {
        GetDIBits(
            hdc,
            hbm_color,
            0,
            height,
            Some(color.as_mut_ptr() as *mut _),
            &mut color_bmi,
            DIB_RGB_COLORS,
        )
    };
    if rows == 0 {
        unsafe { ReleaseDC(None, hdc) };
        return Err(2);
    }
    let has_alpha = color.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
    if !has_alpha {
        let alpha_set = match hbm_mask.filter(|mask| !mask.is_invalid()) {
            Some(mask_bitmap) => {
                let mut mask_bmi = dib_bmi(width, height);
                let mut mask = vec![0u8; pixels * 4];
                let mask_rows = unsafe {
                    GetDIBits(
                        hdc,
                        mask_bitmap,
                        0,
                        height,
                        Some(mask.as_mut_ptr() as *mut _),
                        &mut mask_bmi,
                        DIB_RGB_COLORS,
                    )
                };
                if mask_rows > 0 {
                    for index in 0..pixels {
                        color[index * 4 + 3] = if mask[index * 4] == 0 { 255 } else { 0 };
                    }
                    true
                } else {
                    false
                }
            }
            None => false,
        };
        if !alpha_set {
            for px in color.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
    }
    unsafe { ReleaseDC(None, hdc) };
    for px in color.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Ok((width, height, color))
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, u32> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| 2u32)?;
        writer.write_image_data(rgba).map_err(|_| 2u32)?;
    }
    Ok(out)
}

/// Converts a cross-process `HICON` handle carried in `NOTIFYICONDATAW` into
/// PNG bytes. Returns `None` if the handle is not usable (caller falls back to
/// a generic icon while still showing the tooltip).
pub fn icon_handle_to_png(icon: usize) -> Option<Vec<u8>> {
    if icon == 0 {
        return None;
    }
    let hicon = HICON(icon as *mut c_void);
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    let result = if info.hbmColor.is_invalid() {
        None
    } else {
        unsafe { bitmap_to_rgba(info.hbmColor, Some(info.hbmMask)) }
            .ok()
            .and_then(|(width, height, rgba)| encode_png(width, height, &rgba).ok())
    };
    if !info.hbmColor.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
        }
    }
    if !info.hbmMask.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
        }
    }
    result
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
        let applied = apply_tray_event(&mut icons, &event, png.clone());
        let needs_exe = applied
            && matches!(event.message, NIM_ADD | NIM_MODIFY)
            && icons
                .iter()
                .any(|entry| entry.same_icon(&event) && entry.owner_exe.is_empty());
        drop(icons);
        if needs_exe {
            // Resolve the owning executable outside the store lock.
            let exe = process_image_for_window(event.owner_hwnd);
            if !exe.is_empty() {
                let mut icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = icons.iter_mut().find(|entry| entry.same_icon(&event))
                    && entry.owner_exe.is_empty()
                {
                    entry.owner_exe = exe;
                }
            }
        }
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
            let len = cds.cbData as usize;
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
                {
                    let mut icons = shared_icons().lock().unwrap_or_else(|e| e.into_inner());
                    icons.clear();
                    let mut notifications = shared_notifications()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    notifications.clear();
                }
                let _ = tx.send(Ok(hwnd.0 as usize));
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
        self.icons.lock().unwrap_or_else(|e| e.into_inner()).clone()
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

        assert!(apply_tray_event(
            &mut icons,
            &same_icon,
            Some(vec![4, 5, 6])
        ));
        assert!(
            icons[0].attention_at_ms > 0,
            "changed icon frame must request attention"
        );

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
    fn tray_get_rect_query_resolves_matching_icon_and_click_anchor() {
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
        remember_tray_click_anchor(owner, id, 500, 700);
        let mut payload = [0u8; 40];
        payload[0..4].copy_from_slice(&TRAY_NOTIFY_SIGNATURE.to_le_bytes());
        payload[4..8].copy_from_slice(&2u32.to_le_bytes());
        payload[8..12].copy_from_slice(&32u32.to_le_bytes());
        payload[16..20].copy_from_slice(&(owner as u32).to_le_bytes());
        payload[20..24].copy_from_slice(&id.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(24, 24) as u32
        );
        payload[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            handle_tray_get_rect_query(&payload) as u32,
            pack_rect_pair(488, 688) as u32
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
}
