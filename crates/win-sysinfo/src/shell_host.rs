//! Start-menu shell host helpers: a low-level Win-key hook that toggles the
//! Start window and an optional notification-area (tray) icon with a menu.
//!
//! Everything here uses documented Win32 APIs (WH_KEYBOARD_LL, Shell_NotifyIconW,
//! ShowWindowAsync, SetForegroundWindow). The message loop runs on a dedicated
//! thread so the GPUI UI thread is never blocked.

use std::mem::size_of;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Foundation::{
    CloseHandle, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, DispatchMessageW, EnumWindows, FindWindowW, GW_OWNER, GWL_EXSTYLE,
    GetClassNameW, GetCursorPos, GetMessageW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HICON, IDI_APPLICATION,
    IMAGE_ICON, IsIconic, IsWindow, IsWindowVisible, LR_DEFAULTSIZE, LR_SHARED, LoadIconW,
    LoadImageW, MF_SEPARATOR, MF_STRING, MSLLHOOKSTRUCT, PostMessageW, RegisterClassW, SW_HIDE,
    SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, SetWindowsHookExW, ShowWindow,
    ShowWindowAsync, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONUP, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

const VK_LWIN: u32 = 0x5B;
const VK_RWIN: u32 = 0x5C;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_MENU: u32 = 0x12;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const VK_LMENU: u32 = 0xA4;
const VK_RMENU: u32 = 0xA5;
const VK_ESCAPE: u32 = 0x1B;
const VK_R: u32 = 0x52;
const VK_D: u32 = 0x44;
const WM_TRAY: u32 = 0x8001; // WM_APP + 1
/// Internal command: toggle the Start window (Win key / taskbar Start button).
const WM_TOGGLE_START: u32 = 0x8002; // WM_APP + 2
/// Internal command: reveal the Start window on its search page (taskbar Search button).
const WM_SHOW_START_SEARCH: u32 = 0x8003; // WM_APP + 3
/// Internal test-only command (enabled by `WIN_SHELL_TEST_ACTION=1`):
/// wparam 1 = Win+R, 2 = Win+D, 3 = Win+<lparam>, 4 = toggle Start.
const WM_TEST_SHELL_ACTION: u32 = 0x8004; // WM_APP + 4
/// Internal command: toggle the Start window after the shell host has
/// positioned it on the monitor whose taskbar was clicked.
const WM_TOGGLE_START_AT: u32 = 0x8005; // WM_APP + 5
/// Internal command: reveal the Start window on its search page after the
/// shell host positioned it on the taskbar-specified monitor.
const WM_SHOW_START_SEARCH_AT: u32 = 0x8006; // WM_APP + 6
/// Internal asynchronous shell action command posted by the low-level keyboard
/// hook: wparam 1 = Win+R, 2 = Win+D, 3 = Win+<lparam>. The tray message loop
/// hands the actual work to a detached worker thread so neither the global
/// hook callback nor the message loop can ever block on shell activation.
const WM_SHELL_ACTION: u32 = 0x8007; // WM_APP + 7
/// Internal command: open WinShell Task Manager (Ctrl+Shift+Esc when the
/// per-user Task Manager takeover is armed).
const WM_OPEN_TASKMGR: u32 = 0x8008; // WM_APP + 8
/// Start menu logical client size and spacing above the taskbar, measured on
/// the Windows 11 26H2 native SearchHost "搜索" window: 858×890, centred and
/// flush with the 48-DIP taskbar.
pub const START_MENU_LOGICAL_W: f32 = 858.0;
pub const START_MENU_LOGICAL_H: f32 = 890.0;
pub const START_MENU_TASKBAR_LOGICAL_H: f32 = 48.0;
pub const START_MENU_BOTTOM_GAP_LOGICAL: f32 = 0.0;
/// Pending presentation mode for the Start window, consumed by its UI loop.
/// 0 = none, 1 = Start home, 2 = Search page.
pub const START_SHOW_NONE: u8 = 0;
pub const START_SHOW_HOME: u8 = 1;
pub const START_SHOW_SEARCH: u8 = 2;

/// Target monitor (physical pixels + DPI scale) for the next taskbar-driven
/// Start menu reveal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StartMonitorTarget {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub scale: f32,
}

/// Logical height of the Start panel on a monitor: native 890 DIPs when the
/// work area allows it, otherwise the available logical monitor height so the
/// panel never overflows a 768p/600p or heavily scaled display.
pub fn start_menu_logical_height_for_dock(
    dock: crate::appbar::DockEdge,
    _left: i32,
    top: i32,
    _right: i32,
    bottom: i32,
    scale: f32,
) -> f32 {
    use crate::appbar::DockEdge;
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let logical_h = (bottom - top).max(0) as f32 / scale;
    let reserved = match dock {
        DockEdge::Top | DockEdge::Bottom => {
            START_MENU_TASKBAR_LOGICAL_H + START_MENU_BOTTOM_GAP_LOGICAL
        }
        DockEdge::Left | DockEdge::Right => 0.0,
    };
    START_MENU_LOGICAL_H.min((logical_h - reserved).max(1.0))
}

/// Bottom-docked logical height convenience wrapper.
pub fn start_menu_logical_height_on_monitor(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f32,
) -> f32 {
    start_menu_logical_height_for_dock(
        crate::appbar::DockEdge::Bottom,
        left,
        top,
        right,
        bottom,
        scale,
    )
}

/// Logical top-left origin of the Start panel on the taskbar monitor for the
/// given dock edge. The panel height shrinks when the logical monitor is
/// shorter than the native 890-DIP layout. Follows the current taskbar
/// alignment: centered on Windows 11 default, left-anchored on Windows 10
/// default or when the user selects left alignment.
pub fn start_logical_origin_on_monitor_for_dock(
    dock: crate::appbar::DockEdge,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f32,
) -> (f32, f32) {
    start_logical_origin_on_monitor_for_dock_aligned(
        dock,
        left,
        top,
        right,
        bottom,
        scale,
        crate::desktop_style::taskbar_aligned_left(),
    )
}

pub fn start_logical_origin_on_monitor_for_dock_aligned(
    dock: crate::appbar::DockEdge,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f32,
    align_left: bool,
) -> (f32, f32) {
    use crate::appbar::DockEdge;
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let logical_left = left as f32 / scale;
    let logical_top = top as f32 / scale;
    let logical_w = (right - left).max(0) as f32 / scale;
    let logical_h = (bottom - top).max(0) as f32 / scale;
    let bar = START_MENU_TASKBAR_LOGICAL_H;
    let gap = START_MENU_BOTTOM_GAP_LOGICAL;
    let menu_w = START_MENU_LOGICAL_W;
    let menu_h = start_menu_logical_height_for_dock(dock, left, top, right, bottom, scale);
    let centered_x = logical_left + ((logical_w - menu_w) / 2.0).max(0.0);
    let horizontal_x = if align_left { logical_left } else { centered_x };
    let (x, y) = match dock {
        DockEdge::Top => (horizontal_x, logical_top + bar + gap),
        DockEdge::Left => (
            logical_left + bar + gap,
            (logical_top + logical_h - menu_h - gap).max(logical_top),
        ),
        DockEdge::Right => (
            (logical_left + logical_w - bar - gap - menu_w).max(logical_left),
            (logical_top + logical_h - menu_h - gap).max(logical_top),
        ),
        DockEdge::Bottom => (
            horizontal_x,
            (logical_top + logical_h - bar - menu_h - gap).max(logical_top),
        ),
    };
    (x, y)
}

/// Bottom-docked compatibility wrapper.
pub fn start_logical_origin_on_monitor(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    scale: f32,
) -> (f32, f32) {
    start_logical_origin_on_monitor_for_dock(
        crate::appbar::DockEdge::Bottom,
        left,
        top,
        right,
        bottom,
        scale,
    )
}

static START_SHOW_MODE: AtomicU8 = AtomicU8::new(START_SHOW_NONE);
static START_HWND: AtomicIsize = AtomicIsize::new(0);
/// Hidden tray message window owned by `win-start` (`WinShellRsTrayWindow`).
/// Used by the low-level hooks to post non-blocking commands instead of
/// calling window APIs synchronously from inside the hook callback.
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static FOUND_HWND: AtomicIsize = AtomicIsize::new(0);
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
static LAST_TOGGLE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_OUTSIDE_DISMISS_MS: AtomicU64 = AtomicU64::new(0);
/// After an outside mouse click hides the Start menu, the taskbar Start button
/// click that may follow (when the outside click was on Start itself) must not
/// immediately re-open it. This grace window absorbs that toggle.
const OUTSIDE_DISMISS_TOGGLE_GRACE_MS: u64 = 350;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_RBUTTONDOWN: u32 = 0x0204;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Milliseconds since the shell host last toggled the Start window. The UI
/// uses this as a short grace period so transient activation messages emitted
/// while the window is being revealed do not immediately dismiss it again.
pub fn ms_since_last_toggle() -> u64 {
    now_ms().saturating_sub(LAST_TOGGLE_MS.load(Ordering::SeqCst))
}

/// Pure state machine for the Win-key gesture so it can be unit-tested.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WinKeyState {
    win_down: bool,
    used_in_combo: bool,
    owned_combo: bool,
    ctrl_down: bool,
    alt_down: bool,
    shift_down: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinKeyAction {
    Pass,
    Swallow,
    ToggleStart,
    OpenRun,
    ToggleShowDesktop,
    ActivatePinned(u8),
}

impl WinKeyState {
    /// Feeds one keyboard event. A lone Windows key toggles our Start menu;
    /// Win+R / Win+D / Win+1..9 are handled by the shell (the owning keydown
    /// and the trailing Win key-up are swallowed); all other Win combos pass
    /// through to the system.
    pub fn on_key(&mut self, vk: u32, is_up: bool) -> WinKeyAction {
        match vk {
            VK_SHIFT | VK_LSHIFT | VK_RSHIFT => {
                self.shift_down = !is_up;
                return WinKeyAction::Pass;
            }
            VK_CONTROL | VK_LCONTROL | VK_RCONTROL => {
                self.ctrl_down = !is_up;
                return WinKeyAction::Pass;
            }
            VK_MENU | VK_LMENU | VK_RMENU => {
                self.alt_down = !is_up;
                return WinKeyAction::Pass;
            }
            _ => {}
        }
        let is_win = vk == VK_LWIN || vk == VK_RWIN;
        if is_win {
            if is_up {
                let trigger = self.win_down && !self.used_in_combo;
                let swallow = self.win_down && self.owned_combo;
                self.win_down = false;
                self.used_in_combo = false;
                self.owned_combo = false;
                if trigger {
                    WinKeyAction::ToggleStart
                } else if swallow {
                    WinKeyAction::Swallow
                } else {
                    WinKeyAction::Pass
                }
            } else {
                if !self.win_down {
                    self.win_down = true;
                    self.used_in_combo = false;
                    self.owned_combo = false;
                }
                WinKeyAction::Pass
            }
        } else if is_up {
            WinKeyAction::Pass
        } else if self.win_down {
            if self.owned_combo {
                return WinKeyAction::Swallow;
            }
            if self.used_in_combo {
                return WinKeyAction::Pass;
            }
            self.used_in_combo = true;
            if !self.ctrl_down && !self.alt_down && !self.shift_down {
                let owned = match vk {
                    VK_R => Some(WinKeyAction::OpenRun),
                    VK_D => Some(WinKeyAction::ToggleShowDesktop),
                    0x31..=0x39 => Some(WinKeyAction::ActivatePinned((vk - 0x30) as u8)),
                    _ => None,
                };
                if let Some(action) = owned {
                    self.owned_combo = true;
                    return action;
                }
            }
            WinKeyAction::Pass
        } else {
            WinKeyAction::Pass
        }
    }
}

static WIN_KEY_STATE: Mutex<WinKeyState> = Mutex::new(WinKeyState {
    win_down: false,
    used_in_combo: false,
    owned_combo: false,
    ctrl_down: false,
    alt_down: false,
    shift_down: false,
});

static TASKMGR_HOTKEY_STATE: Mutex<crate::hotkey::CtrlShiftEscState> =
    Mutex::new(crate::hotkey::CtrlShiftEscState::new());
static TASKMGR_ESC_SWALLOWED: AtomicBool = AtomicBool::new(false);

static SHOW_DESKTOP_MINIMIZED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

fn action_log(line: &str) {
    let Some(path) = std::env::var_os("WIN_SHELL_SHELLHOST_LOG") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{line}");
    }
}

unsafe fn process_exe_name(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buffer = [0u16; 520];
    let mut len = buffer.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    let _ = unsafe { CloseHandle(handle) };
    if !ok || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buffer[..len as usize]);
    full.rsplit(['\\', '/'])
        .next()
        .map(|name| name.to_ascii_lowercase())
}

/// Legacy standalone shell executables; older upgrades may still run them.
fn is_shell_owned_process(name: &str) -> bool {
    matches!(name, "win-shell-host.exe" | "win-start.exe")
}

fn is_internal_shell_title(title: &str) -> bool {
    title == "开始"
        || title == "Start"
        || title == win_locale::tr("开始")
        || title == "WinShellIsland"
        || title.starts_with("WinShellDesktop:")
        || title.starts_with("WinShellTaskbar:")
}

fn is_internal_shell_window_title(hwnd: HWND, exe_name: &str) -> bool {
    if exe_name != crate::WIN_SHELL_EXE {
        return false;
    }
    let mut title = [0u16; 128];
    let len = unsafe { GetWindowTextW(hwnd, &mut title) };
    if len <= 0 {
        return false;
    }
    is_internal_shell_title(&String::from_utf16_lossy(&title[..len as usize]))
}

fn is_shell_window_class(class: &str) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "ApplicationManager_DesktopShellWindow"
            | "MultitaskingViewFrame"
            | "ForegroundStaging"
            | "XamlExplorerHostIslandWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "tooltips_class32"
            | "SysShadow"
            | "IME"
            | "MSCTFIME UI"
            | "CiceroUIWndFrame"
            | "CiceroUIWndOwnerWindow"
            | "UAC Input Indicator"
    )
}

unsafe extern "system" fn collect_minimizable_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        if GetWindowTextLengthW(hwnd) == 0 {
            return BOOL(1);
        }
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER)
            && !owner.0.is_null()
        {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
            return BOOL(1);
        }
        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let class = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if is_shell_window_class(&class) {
                return BOOL(1);
            }
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return BOOL(1);
        }
        if let Some(name) = process_exe_name(pid)
            && (is_shell_owned_process(&name) || is_internal_shell_window_title(hwnd, &name))
        {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err()
            || rect.right - rect.left <= 0
            || rect.bottom - rect.top <= 0
        {
            return BOOL(1);
        }
        out.push(hwnd.0 as isize);
    }
    BOOL(1)
}

/// Toggles "show desktop" (Win+D): first call minimizes normal application
/// windows and remembers them; the next call restores the remembered windows
/// that are still minimized. Shell-owned windows (host/start) are excluded.
pub fn toggle_show_desktop() -> Result<usize, u32> {
    let mut tracked = SHOW_DESKTOP_MINIMIZED
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut restored = 0usize;
    tracked.retain(|raw| {
        let hwnd = HWND(*raw as *mut core::ffi::c_void);
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() && IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                restored += 1;
                false
            } else {
                !IsWindow(Some(hwnd)).as_bool()
            }
        }
    });
    if restored > 0 || !tracked.is_empty() {
        let count = restored;
        tracked.clear();
        action_log(&format!("show-desktop action=restore count={count}"));
        return Ok(count);
    }
    let mut targets: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect_minimizable_window),
            LPARAM((&mut targets as *mut Vec<isize>) as isize),
        );
    }
    let mut minimized = 0usize;
    for raw in &targets {
        let hwnd = HWND(*raw as *mut core::ffi::c_void);
        unsafe {
            if ShowWindowAsync(hwnd, SW_MINIMIZE).as_bool() {
                minimized += 1;
            }
        }
    }
    *tracked = targets;
    action_log(&format!("show-desktop action=minimize count={minimized}"));
    Ok(minimized)
}

/// Launches the 1-based pinned taskbar slot (`Win+1`..`Win+9`), following the
/// same pinned-shortcut order as the taskbar. The File Explorer pin maps to
/// our own `win-files.exe --this-pc` when present beside win-start.
pub fn activate_pinned_slot(slot: u8) -> Result<std::path::PathBuf, u32> {
    let shortcuts = crate::desktop_style::ordered_pinned_taskbar_shortcuts();
    let index = slot.saturating_sub(1) as usize;
    let Some(shortcut) = shortcuts.get(index) else {
        action_log(&format!("win-number slot={slot} launched=none"));
        return Err(2);
    };
    let label = shortcut
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_default();
    let target =
        crate::desktop_style::resolve_shortcut_target(shortcut).unwrap_or_else(|| shortcut.clone());
    let exe_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_ascii_lowercase());
    let is_explorer = exe_name.as_deref() == Some("explorer.exe")
        || label.eq_ignore_ascii_case("file explorer")
        || label == "文件资源管理器";
    if is_explorer
        && let Ok(current) = std::env::current_exe()
        && let Some(dir) = current.parent()
    {
        let current_is_multi = current
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(crate::WIN_SHELL_EXE));
        let files = if current_is_multi {
            current.clone()
        } else {
            dir.join("win-files.exe")
        };
        if files.is_file() {
            use std::os::windows::process::CommandExt;
            let mut command = std::process::Command::new(&files);
            if current_is_multi {
                command.arg("files");
            }
            command
                .arg("--this-pc")
                .creation_flags(0x0800_0000)
                .spawn()
                .map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
            action_log(&format!(
                "win-number slot={slot} launched={}",
                files.display()
            ));
            return Ok(files);
        }
    }
    crate::open_path(&target)?;
    action_log(&format!(
        "win-number slot={slot} launched={}",
        target.display()
    ));
    Ok(target)
}

fn perform_win_action(action: WinKeyAction) {
    match action {
        WinKeyAction::OpenRun => {
            use std::os::windows::process::CommandExt;
            let result = std::process::Command::new("rundll32.exe")
                .args(["shell32.dll,#61"])
                .creation_flags(0x0800_0000)
                .spawn();
            match result {
                Ok(child) => action_log(&format!("win-run launched pid={}", child.id())),
                Err(err) => action_log(&format!("win-run failed error={err}")),
            }
        }
        WinKeyAction::ToggleShowDesktop => {
            if let Err(code) = toggle_show_desktop() {
                action_log(&format!("show-desktop failed error={code}"));
            }
        }
        WinKeyAction::ActivatePinned(slot) => {
            if let Err(code) = activate_pinned_slot(slot) {
                action_log(&format!("win-number slot={slot} failed error={code}"));
            }
        }
        _ => {}
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Takes the pending Start presentation mode (home/search), resetting it to none.
/// The Start menu UI polls this so taskbar Start/Search clicks and Win-key
/// reveals can select the right page without a second IPC channel.
pub fn take_start_show_mode() -> u8 {
    START_SHOW_MODE.swap(START_SHOW_NONE, Ordering::SeqCst)
}

unsafe fn show_hwnd(hwnd: HWND, mode: u8) {
    START_SHOW_MODE.store(mode, Ordering::SeqCst);
    LAST_TOGGLE_MS.store(now_ms(), Ordering::SeqCst);
    // A failed UAC consent / secure-desktop switch can leave the window with
    // WS_DISABLED (seen on this machine: Start opened but every click dinged
    // and did nothing). A disabled window silently drops mouse input, so make
    // sure it is enabled again before revealing it.
    if !unsafe { IsWindowEnabled(hwnd) }.as_bool() {
        let _ = unsafe { EnableWindow(hwnd, true) };
    }
    // Async variants only: callers may be hook/message-loop threads and must
    // never wait for the GPUI UI thread to pump a cross-thread message.
    let _ = unsafe { ShowWindowAsync(hwnd, SW_SHOW) };
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
        )
    };
    let _ = unsafe { SetForegroundWindow(hwnd) };
}

/// Moves a live Start window so its client area sits adjacent to the taskbar
/// on the clicked monitor for `dock`, compensating for GPUI's invisible resize
/// frame using the measured outer/client offsets.
fn place_hwnd_on_monitor(hwnd: HWND, target: StartMonitorTarget, dock: crate::appbar::DockEdge) {
    use crate::appbar::DockEdge;
    let scale = if target.scale.is_finite() && target.scale > 0.25 {
        target.scale
    } else {
        1.0
    };
    let client_w = (START_MENU_LOGICAL_W * scale).round() as i32;
    let menu_h = start_menu_logical_height_for_dock(
        dock,
        target.left,
        target.top,
        target.right,
        target.bottom,
        scale,
    );
    let client_h = (menu_h * scale).round() as i32;
    let taskbar_h = (START_MENU_TASKBAR_LOGICAL_H * scale).round() as i32;
    let gap = (START_MENU_BOTTOM_GAP_LOGICAL * scale).round() as i32;
    let mon_w = (target.right - target.left).max(client_w);
    let max_x = (target.right - client_w).max(target.left);
    let max_y = (target.bottom - client_h).max(target.top);
    let align_left = crate::desktop_style::taskbar_aligned_left();
    let horizontal_x = if align_left {
        target.left
    } else {
        target.left + (mon_w - client_w) / 2
    };
    let (raw_x, raw_y) = match dock {
        DockEdge::Bottom => (horizontal_x, target.bottom - taskbar_h - client_h - gap),
        DockEdge::Top => (horizontal_x, target.top + taskbar_h + gap),
        DockEdge::Left => (
            target.left + taskbar_h + gap,
            target.bottom - client_h - gap,
        ),
        DockEdge::Right => (
            target.right - taskbar_h - gap - client_w,
            target.bottom - client_h - gap,
        ),
    };
    let client_x = raw_x.clamp(target.left, max_x);
    let client_y = raw_y.clamp(target.top, max_y);
    let (outer_x, outer_y) = match crate::shell_windows::own_window_metrics(hwnd.0 as isize) {
        Some(metrics) => (
            client_x - metrics.left_offset,
            client_y - metrics.top_offset,
        ),
        None => (client_x, client_y),
    };
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            None,
            outer_x,
            outer_y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// Moves this process's freshly created Start window off-screen before its
/// first frame. Logon prewarming needs GPUI to render one complete frame
/// (hidden windows do not present frames on Windows) without flashing the
/// Start panel on the user's desktop; the window is shown off-screen, painted,
/// then moved back and hidden by `finish_hidden_start_warmup`.
pub fn move_process_window_offscreen_for_warmup() {
    let raw = find_process_window();
    if raw == 0 {
        return;
    }
    let _ = unsafe {
        SetWindowPos(
            HWND(raw as *mut core::ffi::c_void),
            None,
            -32_000,
            -32_000,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// Finishes the hidden logon prewarm after the first frame was rendered
/// off-screen: restore the window to its taskbar-aligned Start position and
/// hide it synchronously so the retained frame is ready for an instant reveal.
pub fn finish_hidden_start_warmup(
    monitor: Option<(i32, i32, i32, i32, f32)>,
    dock: crate::appbar::DockEdge,
) {
    let raw = find_process_window();
    if raw == 0 {
        return;
    }
    let target = if let Some((left, top, right, bottom, scale)) = monitor {
        StartMonitorTarget {
            left,
            top,
            right,
            bottom,
            scale,
        }
    } else {
        let monitors = crate::shell_windows::enumerate_monitors();
        match monitors
            .iter()
            .find(|monitor| monitor.primary)
            .or_else(|| monitors.first())
        {
            Some(monitor) => StartMonitorTarget {
                left: monitor.rect.left,
                top: monitor.rect.top,
                right: monitor.rect.right,
                bottom: monitor.rect.bottom,
                scale: if monitor.dpi > 0 {
                    monitor.dpi as f32 / 96.0
                } else {
                    1.0
                },
            },
            None => return,
        }
    };
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    place_hwnd_on_monitor(hwnd, target, dock);
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
}

struct StartWindowSearch {
    pid: u32,
    hwnd: isize,
}

unsafe extern "system" fn find_start_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let search = unsafe { &mut *(lparam.0 as *mut StartWindowSearch) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != search.pid {
        return BOOL(1);
    }
    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if len > 0 && String::from_utf16_lossy(&class_buf[..len as usize]) == "Zed::Window" {
        search.hwnd = hwnd.0 as isize;
        return BOOL(0);
    }
    BOOL(1)
}

/// Finds the Start menu's GPUI window by walking the top-level windows owned
/// by the process that owns the taskbar tray window.
fn find_start_window_for_tray(tray_raw: isize) -> isize {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(HWND(tray_raw as *mut core::ffi::c_void), Some(&mut pid)) };
    if pid == 0 {
        return 0;
    }
    let mut search = StartWindowSearch { pid, hwnd: 0 };
    let _ = unsafe {
        EnumWindows(
            Some(find_start_window_proc),
            LPARAM((&mut search as *mut StartWindowSearch) as isize),
        )
    };
    search.hwnd
}

fn monitor_target_from(rect: crate::shell_windows::ScreenRect, scale: f32) -> StartMonitorTarget {
    StartMonitorTarget {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
        scale,
    }
}

/// Determines the taskbar-driven Start reveal target for the monitor the user
/// clicked on. Returns true when a live tray host was notified.
pub fn toggle_existing_start_on_monitor(
    rect: crate::shell_windows::ScreenRect,
    scale: f32,
    dock: crate::appbar::DockEdge,
) -> bool {
    let raw = find_top_window_by_class("WinShellRsTrayWindow");
    if raw == 0 {
        return false;
    }
    // Per-monitor placement must happen in this process: the tray window
    // procedure runs inside win-start, so a static target stored here would
    // never be visible to it. Move the hidden Start window before asking
    // win-start to reveal it at its current position.
    let start_raw = find_start_window_for_tray(raw);
    if start_raw != 0 {
        let start_hwnd = HWND(start_raw as *mut core::ffi::c_void);
        let visible = unsafe { IsWindowVisible(start_hwnd) }.as_bool();
        if !visible {
            place_hwnd_on_monitor(start_hwnd, monitor_target_from(rect, scale), dock);
        }
    }
    unsafe {
        PostMessageW(
            Some(HWND(raw as *mut core::ffi::c_void)),
            WM_TOGGLE_START_AT,
            WPARAM(0),
            LPARAM(0),
        )
        .is_ok()
    }
}

/// Reveals the live Start window on its search page, positioned on the
/// clicked taskbar's monitor. Returns false when no tray host exists.
pub fn request_existing_start_search_on_monitor(
    rect: crate::shell_windows::ScreenRect,
    scale: f32,
    dock: crate::appbar::DockEdge,
) -> bool {
    let raw = find_top_window_by_class("WinShellRsTrayWindow");
    if raw == 0 {
        return false;
    }
    let start_raw = find_start_window_for_tray(raw);
    if start_raw != 0 {
        place_hwnd_on_monitor(
            HWND(start_raw as *mut core::ffi::c_void),
            monitor_target_from(rect, scale),
            dock,
        );
    }
    unsafe {
        PostMessageW(
            Some(HWND(raw as *mut core::ffi::c_void)),
            WM_SHOW_START_SEARCH_AT,
            WPARAM(0),
            LPARAM(0),
        )
        .is_ok()
    }
}

unsafe fn toggle_hwnd(hwnd: HWND) {
    LAST_TOGGLE_MS.store(now_ms(), Ordering::SeqCst);
    if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        unsafe { show_hwnd(hwnd, START_SHOW_HOME) };
    } else {
        let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
    }
}

/// Posts a shell action to the tray message loop without blocking. When no
/// tray window is present (hidden-desktop tests use `with_tray = false`), the
/// action is still dispatched on a detached thread.
fn dispatch_shell_action(action: WinKeyAction) {
    if let Some((code, slot)) = win_action_message_parts(action) {
        let tray = TRAY_HWND.load(Ordering::SeqCst);
        if tray != 0 {
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(tray as *mut core::ffi::c_void)),
                    WM_SHELL_ACTION,
                    WPARAM(code),
                    LPARAM(slot as isize),
                )
            };
            if posted.is_ok() {
                return;
            }
        }
    }
    std::thread::spawn(move || perform_win_action(action));
}

fn win_action_message_parts(action: WinKeyAction) -> Option<(usize, u8)> {
    match action {
        WinKeyAction::OpenRun => Some((1, 0)),
        WinKeyAction::ToggleShowDesktop => Some((2, 0)),
        WinKeyAction::ActivatePinned(slot) => Some((3, slot)),
        _ => None,
    }
}

fn win_action_from_message(wparam: usize, lparam: isize) -> Option<WinKeyAction> {
    match wparam {
        1 => Some(WinKeyAction::OpenRun),
        2 => Some(WinKeyAction::ToggleShowDesktop),
        3 => Some(WinKeyAction::ActivatePinned((lparam & 0xff) as u8)),
        _ => None,
    }
}

fn taskmgr_launcher_armed_value(value: Option<&str>) -> bool {
    value
        .and_then(|path| {
            std::path::Path::new(path.trim().trim_matches('"'))
                .file_name()
                .and_then(|name| name.to_str())
        })
        .is_some_and(|name| name.eq_ignore_ascii_case("win-taskmgr-launcher.exe"))
}

/// True when the current user's `taskmgr.exe` App Paths takeover is active.
/// Checked only on the Esc key-down trigger, so the low-level hook does not
/// touch the registry for ordinary typing.
fn taskmgr_hotkey_takeover_armed() -> bool {
    taskmgr_launcher_armed_value(crate::current_user_app_path("taskmgr.exe").as_deref())
}

fn spawn_taskmgr_mode() {
    if let Ok(current) = std::env::current_exe() {
        let _ = std::process::Command::new(current)
            .arg("taskmgr")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

unsafe extern "system" fn keyboard_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if matches!(msg, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
            let info = unsafe {
                &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::KBDLLHOOKSTRUCT)
            };
            let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
            let (taskmgr_trigger, esc_was_down) = TASKMGR_HOTKEY_STATE
                .lock()
                .map(|mut state| {
                    let esc_was_down = info.vkCode == VK_ESCAPE && state.esc_is_down();
                    (state.on_key(info.vkCode, is_up), esc_was_down)
                })
                .unwrap_or((false, false));
            if info.vkCode == VK_ESCAPE {
                if is_up && TASKMGR_ESC_SWALLOWED.swap(false, Ordering::SeqCst) {
                    return LRESULT(1);
                }
                if !is_up && TASKMGR_ESC_SWALLOWED.load(Ordering::SeqCst) {
                    if esc_was_down {
                        // Auto-repeat Escape keydown while the initial trigger
                        // is still held: swallow it too instead of leaking it
                        // to the foreground window.
                        return LRESULT(1);
                    }
                    // A stale flag after a missed key-up must not eat the next
                    // fresh Esc press.
                    TASKMGR_ESC_SWALLOWED.store(false, Ordering::SeqCst);
                }
            }
            if taskmgr_trigger && taskmgr_hotkey_takeover_armed() {
                // Swallow both the triggering Esc down and its matching up so
                // the desktop does not also receive a stray Escape, and let
                // the tray message loop perform the actual process spawn.
                TASKMGR_ESC_SWALLOWED.store(true, Ordering::SeqCst);
                let tray = TRAY_HWND.load(Ordering::SeqCst);
                if tray != 0 {
                    let posted = unsafe {
                        PostMessageW(
                            Some(HWND(tray as *mut core::ffi::c_void)),
                            WM_OPEN_TASKMGR,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                    if posted.is_err() {
                        std::thread::spawn(spawn_taskmgr_mode);
                    }
                } else {
                    std::thread::spawn(spawn_taskmgr_mode);
                }
                return LRESULT(1);
            }
            let action = WIN_KEY_STATE
                .lock()
                .map(|mut state| state.on_key(info.vkCode, is_up))
                .unwrap_or(WinKeyAction::Pass);
            if action == WinKeyAction::ToggleStart {
                // WH_KEYBOARD_LL callbacks run on the system's raw input path
                // and must return immediately. Never call ShowWindow /
                // SetForegroundWindow / ShellExecute synchronously here: doing
                // so on a busy UI thread drops keys and stalls system input.
                let tray = TRAY_HWND.load(Ordering::SeqCst);
                if tray != 0 {
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(tray as *mut core::ffi::c_void)),
                            WM_TOGGLE_START,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                } else {
                    let raw = START_HWND.load(Ordering::SeqCst);
                    if raw != 0 {
                        std::thread::spawn(move || unsafe {
                            toggle_hwnd(HWND(raw as *mut core::ffi::c_void));
                        });
                    }
                }
                // Swallow the Win key-up so the native Start menu does not open.
                return LRESULT(1);
            }
            match action {
                WinKeyAction::Swallow => return LRESULT(1),
                WinKeyAction::OpenRun
                | WinKeyAction::ToggleShowDesktop
                | WinKeyAction::ActivatePinned(_) => {
                    if !is_up {
                        dispatch_shell_action(action);
                    }
                    // Swallow the owning keydown so the native shell does not
                    // also run Win+R/Win+D/Win+number; the Win key-up is
                    // swallowed by the state machine on the trailing event.
                    return LRESULT(1);
                }
                WinKeyAction::Pass | WinKeyAction::ToggleStart => {}
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Low-level mouse hook: Windows 11 dismisses Start as soon as the user clicks
/// anywhere outside the panel (desktop, another app, taskbar button, tray).
/// Relying on window activation alone misses non-activating shell windows
/// such as our own desktop/taskbar, so watch the global click stream and hide
/// the Start window whenever a press lands outside its rectangle.
unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN {
            let raw = START_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                let hwnd = HWND(raw as *mut core::ffi::c_void);
                if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                    let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
                    let mut rect = RECT::default();
                    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok() {
                        let inside = info.pt.x >= rect.left
                            && info.pt.x < rect.right
                            && info.pt.y >= rect.top
                            && info.pt.y < rect.bottom;
                        if !inside {
                            // Only a left click can be the Start-button click
                            // that also posts WM_TOGGLE_START_AT and must have
                            // its toggle consumed. A right click outside (e.g.
                            // opening the desktop context menu) dismisses Start
                            // without the button toggle, so it must not make
                            // the next Start click within the grace window
                            // disappear.
                            if msg == WM_LBUTTONDOWN {
                                LAST_OUTSIDE_DISMISS_MS.store(now_ms(), Ordering::SeqCst);
                            }
                            // Never call blocking ShowWindow inside a global
                            // low-level mouse hook: the target thread may be
                            // busy, which would stall system-wide mouse input
                            // and all WinShell windows. Post the hide instead.
                            let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
                        }
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TOGGLE_START => {
            // Internal toggle command (same code path as the Win-key gesture);
            // used by the shell host self-test without injecting global input.
            let raw = START_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                unsafe { toggle_hwnd(HWND(raw as *mut core::ffi::c_void)) };
            }
            return LRESULT(0);
        }
        WM_SHOW_START_SEARCH => {
            // Taskbar Search button: always reveal the window on its search
            // page, even when it was already visible (e.g. Start is open).
            let raw = START_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                unsafe { show_hwnd(HWND(raw as *mut core::ffi::c_void), START_SHOW_SEARCH) };
            }
            return LRESULT(0);
        }
        WM_TOGGLE_START_AT => {
            // Per-monitor placement is performed by the shell host before
            // posting this message; reveal or hide at the current position.
            // If the outside-click hook just dismissed Start because the user
            // clicked the Start button itself, consume that toggle instead of
            // immediately re-opening the panel.
            let dismissed_at = LAST_OUTSIDE_DISMISS_MS.swap(0, Ordering::SeqCst);
            if dismissed_at != 0
                && now_ms().saturating_sub(dismissed_at) < OUTSIDE_DISMISS_TOGGLE_GRACE_MS
            {
                return LRESULT(0);
            }
            let raw = START_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                let hwnd = HWND(raw as *mut core::ffi::c_void);
                if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                    LAST_TOGGLE_MS.store(now_ms(), Ordering::SeqCst);
                    let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
                } else {
                    unsafe { show_hwnd(hwnd, START_SHOW_HOME) };
                }
            }
            return LRESULT(0);
        }
        WM_SHOW_START_SEARCH_AT => {
            // Positioned beforehand by the shell host (see above).
            let raw = START_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                unsafe { show_hwnd(HWND(raw as *mut core::ffi::c_void), START_SHOW_SEARCH) };
            }
            return LRESULT(0);
        }
        WM_TEST_SHELL_ACTION => {
            if std::env::var_os("WIN_SHELL_TEST_ACTION").is_some() {
                match wparam.0 as u32 {
                    1 => dispatch_shell_action(WinKeyAction::OpenRun),
                    2 => dispatch_shell_action(WinKeyAction::ToggleShowDesktop),
                    3 => {
                        dispatch_shell_action(WinKeyAction::ActivatePinned((lparam.0 & 0xff) as u8))
                    }
                    4 => {
                        let raw = START_HWND.load(Ordering::SeqCst);
                        if raw != 0 {
                            std::thread::spawn(move || unsafe {
                                toggle_hwnd(HWND(raw as *mut core::ffi::c_void));
                            });
                        }
                    }
                    _ => {}
                }
            }
            return LRESULT(0);
        }
        WM_SHELL_ACTION => {
            if let Some(action) = win_action_from_message(wparam.0, lparam.0) {
                std::thread::spawn(move || perform_win_action(action));
            }
            return LRESULT(0);
        }
        WM_OPEN_TASKMGR => {
            std::thread::spawn(spawn_taskmgr_mode);
            return LRESULT(0);
        }
        WM_TRAY => {
            let event = (lparam.0 as u32) & 0xFFFF;
            if event == WM_LBUTTONUP {
                let raw = START_HWND.load(Ordering::SeqCst);
                if raw != 0 {
                    unsafe { show_hwnd(HWND(raw as *mut core::ffi::c_void), START_SHOW_HOME) };
                }
                return LRESULT(0);
            }
            if event == WM_RBUTTONUP {
                if let Ok(menu) = unsafe { CreatePopupMenu() } {
                    let open_label = wide(win_locale::tr("打开开始菜单"));
                    let quit_label = wide(win_locale::tr("退出 win-start"));
                    let _ = unsafe { AppendMenuW(menu, MF_STRING, 1, PCWSTR(open_label.as_ptr())) };
                    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
                    let _ = unsafe { AppendMenuW(menu, MF_STRING, 2, PCWSTR(quit_label.as_ptr())) };
                    let mut pt = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    let _ = unsafe { SetForegroundWindow(hwnd) };
                    let _ = unsafe {
                        TrackPopupMenuEx(menu, TPM_RIGHTBUTTON.0, pt.x, pt.y, hwnd, None)
                    };
                    let _ = unsafe { DestroyMenu(menu) };
                }
                return LRESULT(0);
            }
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let raw = START_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                let target = HWND(raw as *mut core::ffi::c_void);
                if id == 1 {
                    unsafe { show_hwnd(target, START_SHOW_HOME) };
                } else if id == 2 {
                    let _ = unsafe { PostMessageW(Some(target), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                }
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn create_tray_window(register_icon: bool) -> Option<HWND> {
    let class = wide("WinShellRsTrayWindow");
    let title = wide("win-start tray");
    let hmodule = unsafe { GetModuleHandleW(None) }.ok()?;
    let hinstance = HINSTANCE(hmodule.0);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(tray_wndproc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .ok()?;
    if !register_icon {
        // Launched by the WinShell host: the host owns Start and its taskbar,
        // so the Start process must stay as a hidden IPC/message window only.
        // Registering a notification icon here made "win-start 开始菜单" show
        // up as a bogus background task inside the overflow flyout.
        return Some(hwnd);
    }
    let icon = unsafe {
        LoadImageW(
            Some(hinstance),
            PCWSTR(1 as _),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
        .map(|handle| HICON(handle.0))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))
        .unwrap_or_default()
    };
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip: Vec<u16> = win_locale::tr("win-start 开始菜单")
        .encode_utf16()
        .collect();
    let count = tip.len().min(nid.szTip.len() - 1);
    nid.szTip[..count].copy_from_slice(&tip[..count]);
    let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    if !added {
        // Hidden desktops have no taskbar notification area; keep the message
        // window alive so the keyboard host and toggle command still work.
        eprintln!(
            "win-start: Shell_NotifyIconW(NIM_ADD) failed; tray icon unavailable on this desktop"
        );
    }
    Some(hwnd)
}

unsafe fn remove_tray_window(hwnd: HWND, icon_registered: bool) {
    if icon_registered {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    }
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// Starts the background shell host thread. `with_tray` keeps the hidden
/// `WinShellRsTrayWindow` message window alive (needed for Win-key toggling
/// and host IPC); `with_tray_icon` additionally registers the standalone
/// notification-area icon; `start_hidden` hides the Start window immediately.
pub fn start_shell_host(
    start_hwnd: isize,
    with_tray: bool,
    with_tray_icon: bool,
    start_hidden: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || unsafe {
        START_HWND.store(start_hwnd, Ordering::SeqCst);
        if start_hidden {
            // `StartMenuApp` renders one off-screen frame and hides itself via
            // `finish_hidden_start_warmup`. Keep a slow fallback for abnormal
            // starts (e.g. GPU frame never arrives), but never hide a window
            // the user already toggled open after launch.
            let launched_ms = now_ms();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                if LAST_TOGGLE_MS.load(Ordering::SeqCst) <= launched_ms {
                    hide_window(start_hwnd);
                }
            });
        }
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), None, 0) {
            Ok(hook) => Some(hook),
            Err(err) => {
                eprintln!("win-start: failed to install WH_KEYBOARD_LL hook: {err}");
                None
            }
        };
        let mouse_hook = if with_tray {
            match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) {
                Ok(hook) => Some(hook),
                Err(err) => {
                    eprintln!("win-start: failed to install WH_MOUSE_LL hook: {err}");
                    None
                }
            }
        } else {
            None
        };
        let tray = if with_tray {
            create_tray_window(with_tray_icon)
        } else {
            None
        };
        let tray_icon_registered = tray.is_some() && with_tray_icon;
        TRAY_HWND.store(
            tray.map(|hwnd| hwnd.0 as isize).unwrap_or(0),
            Ordering::SeqCst,
        );
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        TRAY_HWND.store(0, Ordering::SeqCst);
        if let Some(tray) = tray {
            remove_tray_window(tray, tray_icon_registered);
        }
        if let Some(hook) = hook {
            let _ = UnhookWindowsHookEx(hook);
        }
        if let Some(hook) = mouse_hook {
            let _ = UnhookWindowsHookEx(hook);
        }
    })
}

/// Hides the Start window (tray/blur dismissal) without destroying it.
pub fn hide_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let _ = ShowWindowAsync(HWND(hwnd as *mut core::ffi::c_void), SW_HIDE);
    }
}

/// Finds a top-level window by class name (e.g. `WinShellRsTrayWindow`).
pub fn find_top_window_by_class(class_name: &str) -> isize {
    let class = wide(class_name);
    unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }
        .map(|hwnd| hwnd.0 as isize)
        .unwrap_or(0)
}

/// Asks a running `win-start --tray` instance to toggle its menu via the same
/// internal command used by the Win-key gesture. Returns false when no Start
/// host window exists.
pub fn toggle_existing_start_window() -> bool {
    let raw = find_top_window_by_class("WinShellRsTrayWindow");
    if raw == 0 {
        return false;
    }
    unsafe {
        PostMessageW(
            Some(HWND(raw as *mut core::ffi::c_void)),
            WM_TOGGLE_START,
            WPARAM(0),
            LPARAM(0),
        )
        .is_ok()
    }
}

/// Asks a running `win-start --tray` instance to reveal its window on the
/// search page (taskbar Search button). Returns false when no Start host
/// window exists so the caller can spawn a fresh instance with `--search`.
pub fn request_existing_start_search() -> bool {
    let raw = find_top_window_by_class("WinShellRsTrayWindow");
    if raw == 0 {
        return false;
    }
    unsafe {
        PostMessageW(
            Some(HWND(raw as *mut core::ffi::c_void)),
            WM_SHOW_START_SEARCH,
            WPARAM(0),
            LPARAM(0),
        )
        .is_ok()
    }
}

/// Finds this process's Start window and hides it.
pub fn hide_process_window() {
    hide_window(find_process_window());
}

/// Enumerates top-level windows of this process and returns the GPUI main
/// window (`Zed::Window`, at least 200x200) as a raw handle.
pub fn find_process_window() -> isize {
    TARGET_PID.store(std::process::id(), Ordering::SeqCst);
    FOUND_HWND.store(0, Ordering::SeqCst);
    unsafe {
        let _ = EnumWindows(Some(enum_own_window), LPARAM(0));
    }
    FOUND_HWND.load(Ordering::SeqCst)
}

unsafe extern "system" fn enum_own_window(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != TARGET_PID.load(Ordering::SeqCst) {
        return BOOL(1);
    }
    let mut class_buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if len <= 0 {
        return BOOL(1);
    }
    let class = String::from_utf16_lossy(&class_buf[..len as usize]);
    if class != "Zed::Window" {
        return BOOL(1);
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && rect.right - rect.left > 200
        && rect.bottom - rect.top > 200
    {
        FOUND_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        return BOOL(0);
    }
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskmgr_hotkey_arms_only_for_our_launcher_app_path() {
        assert!(taskmgr_launcher_armed_value(Some(
            r"C:\Users\a\AppData\Local\Programs\WinShell-RS\win-taskmgr-launcher.exe"
        )));
        assert!(taskmgr_launcher_armed_value(Some(
            "\"C:\\Win Shell\\WIN-TASKMGR-LAUNCHER.EXE\""
        )));
        assert!(!taskmgr_launcher_armed_value(Some(
            r"C:\Windows\System32\taskmgr.exe"
        )));
        assert!(!taskmgr_launcher_armed_value(Some(
            r"C:\demo\win-shell.exe"
        )));
        assert!(!taskmgr_launcher_armed_value(None));
    }

    #[test]
    fn win_key_down_and_up_alone_toggles() {
        let mut state = WinKeyState::default();
        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::ToggleStart);
        assert_eq!(state.on_key(VK_RWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_RWIN, true), WinKeyAction::ToggleStart);
    }

    #[test]
    fn win_key_used_in_combo_does_not_toggle() {
        let mut state = WinKeyState::default();
        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(0x45, false), WinKeyAction::Pass); // Win+E
        assert_eq!(state.on_key(0x45, true), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::ToggleStart);
    }

    #[test]
    fn plain_key_press_never_toggles() {
        let mut state = WinKeyState::default();
        assert_eq!(state.on_key(0x41, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(0x41, true), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Pass);
    }

    #[test]
    fn owned_win_combos_dispatch_and_swallow_win_release() {
        let mut state = WinKeyState::default();
        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_R, false), WinKeyAction::OpenRun);
        assert_eq!(state.on_key(VK_R, false), WinKeyAction::Swallow); // key repeat
        assert_eq!(state.on_key(VK_R, true), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Swallow);

        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_D, false), WinKeyAction::ToggleShowDesktop);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Swallow);

        for (vk, slot) in [(0x31, 1u8), (0x39, 9u8)] {
            assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
            assert_eq!(state.on_key(vk, false), WinKeyAction::ActivatePinned(slot));
            assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Swallow);
        }
    }

    #[test]
    fn modified_win_number_and_other_win_combos_pass_through() {
        let mut state = WinKeyState::default();
        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_CONTROL, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(0x31, false), WinKeyAction::Pass); // Win+Ctrl+1
        assert_eq!(state.on_key(VK_CONTROL, true), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Pass);
        // Shift modifier suppresses Win+digit takeover without breaking Win up.
        assert_eq!(state.on_key(VK_SHIFT, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(0x32, false), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_LWIN, true), WinKeyAction::Pass);
        assert_eq!(state.on_key(VK_SHIFT, true), WinKeyAction::Pass);
    }

    #[test]
    fn start_origin_is_bottom_centered_on_each_monitor_scale() {
        use crate::appbar::DockEdge;
        let centered = |left, top, right, bottom, scale| {
            start_logical_origin_on_monitor_for_dock_aligned(
                DockEdge::Bottom,
                left,
                top,
                right,
                bottom,
                scale,
                false,
            )
        };
        // 1920x1080 @ 100%: 858x890 panel centred, flush with the 48px taskbar.
        let (x, y) = centered(0, 0, 1920, 1080, 1.0);
        assert_eq!((x, y), (531.0, 142.0));
        // Secondary 1920x1080 to the right: origin shifts by the full monitor width.
        let (x, y) = centered(1920, 0, 3840, 1080, 1.0);
        assert_eq!((x, y), (2451.0, 142.0));
        // 2400x1350 physical @ 125% is a 1920x1080 logical monitor: same logical origin.
        let (x, y) = centered(0, 0, 2400, 1350, 1.25);
        assert!(
            (x - 531.0).abs() < 0.01 && (y - 142.0).abs() < 0.01,
            "got {x},{y}"
        );
        // 2880x1620 physical @ 150% and 3840x2160 physical @ 200% both map to
        // the same 1920x1080 logical monitor and therefore the same origin.
        let (x, y) = centered(0, 0, 2880, 1620, 1.5);
        assert!(
            (x - 531.0).abs() < 0.01 && (y - 142.0).abs() < 0.01,
            "150%: got {x},{y}"
        );
        let (x, y) = centered(0, 0, 3840, 2160, 2.0);
        assert!(
            (x - 531.0).abs() < 0.01 && (y - 142.0).abs() < 0.01,
            "200%: got {x},{y}"
        );
        // Invalid scale falls back to 1.0 instead of producing NaN/infinity.
        let (x, y) = centered(0, 0, 1920, 1080, f32::NAN);
        assert_eq!((x, y), (531.0, 142.0));
    }

    #[test]
    fn start_origin_follows_other_taskbar_edges() {
        use crate::appbar::DockEdge;
        let origin = |dock, left, top, right, bottom, scale| {
            start_logical_origin_on_monitor_for_dock_aligned(
                dock, left, top, right, bottom, scale, false,
            )
        };
        let top = origin(DockEdge::Top, 0, 0, 1920, 1080, 1.0);
        assert_eq!(top, (531.0, 48.0));
        let left = origin(DockEdge::Left, 0, 0, 1920, 1080, 1.0);
        assert_eq!(left, (48.0, 190.0));
        let right = origin(DockEdge::Right, 0, 0, 1920, 1080, 1.0);
        assert_eq!(right, (1014.0, 190.0));
        let hidpi = origin(DockEdge::Left, 0, 0, 2880, 1620, 1.5);
        assert!(
            (hidpi.0 - 48.0).abs() < 0.01 && (hidpi.1 - 190.0).abs() < 0.01,
            "got {hidpi:?}"
        );
        // Left-aligned taskbar (Windows 10 default) anchors the Start panel to
        // the left edge for horizontal docks; vertical docks keep their edge.
        let bottom_left = start_logical_origin_on_monitor_for_dock_aligned(
            DockEdge::Bottom,
            0,
            0,
            1920,
            1080,
            1.0,
            true,
        );
        assert_eq!(bottom_left, (0.0, 142.0));
        let top_left = start_logical_origin_on_monitor_for_dock_aligned(
            DockEdge::Top,
            0,
            0,
            1920,
            1080,
            1.0,
            true,
        );
        assert_eq!(top_left, (0.0, 48.0));
    }

    #[test]
    fn short_monitors_shrink_start_height_to_available_work_area() {
        use crate::appbar::DockEdge;
        // 1366x768 @100%: 768 - 48 taskbar = 720, flush above taskbar.
        assert_eq!(
            start_menu_logical_height_on_monitor(0, 0, 1366, 768, 1.0),
            720.0
        );
        let (x, y) = start_logical_origin_on_monitor_for_dock_aligned(
            DockEdge::Bottom,
            0,
            0,
            1366,
            768,
            1.0,
            false,
        );
        assert_eq!((x, y), (254.0, 0.0));
        let (x, y) = start_logical_origin_on_monitor_for_dock_aligned(
            DockEdge::Bottom,
            0,
            0,
            1366,
            768,
            1.0,
            true,
        );
        assert_eq!((x, y), (0.0, 0.0));
        // 1280x720 @100% -> 672.
        assert_eq!(
            start_menu_logical_height_on_monitor(0, 0, 1280, 720, 1.0),
            672.0
        );
        // 1280x600 @100% -> 552.
        assert_eq!(
            start_menu_logical_height_on_monitor(0, 0, 1280, 600, 1.0),
            552.0
        );
        // 2400x1350 @125% logical 1920x1080 still fits the native 890 panel.
        assert_eq!(
            start_menu_logical_height_on_monitor(0, 0, 2400, 1350, 1.25),
            890.0
        );
        // 1920x1080 @125% logical 1536x864 -> 816.
        assert_eq!(
            start_menu_logical_height_on_monitor(0, 0, 2400, 1080, 1.25),
            816.0
        );
        // Side docks do not subtract the horizontal taskbar height.
        assert_eq!(
            start_menu_logical_height_for_dock(DockEdge::Left, 0, 0, 1366, 768, 1.0),
            768.0
        );
        let left_small = start_logical_origin_on_monitor_for_dock_aligned(
            DockEdge::Left,
            0,
            0,
            1366,
            768,
            1.0,
            false,
        );
        assert_eq!(left_small, (48.0, 0.0));
    }

    #[test]
    fn internal_shell_titles_exclude_host_desktop_and_taskbar() {
        assert!(is_internal_shell_title("WinShellDesktop:0:0"));
        assert!(is_internal_shell_title("WinShellTaskbar:0:0"));
        assert!(is_internal_shell_title("开始"));
        assert!(is_internal_shell_title("WinShellIsland"));
        assert!(!is_internal_shell_title("文件资源管理器"));
        assert!(!is_internal_shell_title("任务管理器"));
        assert!(!is_internal_shell_title("设置"));
    }
}
