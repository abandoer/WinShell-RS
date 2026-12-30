//! Outer-shell data layer (P4): taskbar window list, window activation and
//! primary-screen geometry. Everything uses documented Win32 / DWM APIs.

#![cfg(windows)]

use std::collections::HashMap;
use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0,
    WIN32_ERROR, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CallWindowProcW, CreatePopupMenu, DefWindowProcW, DestroyMenu,
    EnumWindows, FindWindowW, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GWLP_WNDPROC, GetClassNameW,
    GetClientRect, GetForegroundWindow, GetPropW, GetSystemMetrics, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HWND_BOTTOM,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, IsZoomed, MF_SEPARATOR,
    MF_STRING, PostMessageW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SW_HIDE, SW_MINIMIZE,
    SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, SwitchToThisWindow,
    SystemParametersInfoW, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOWPOS, WM_CLOSE,
    WM_NCDESTROY, WM_NULL, WM_WINDOWPOSCHANGING, WNDPROC, WS_CAPTION, WS_CHILD, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// Primary-screen geometry in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }
}

/// Full primary monitor rectangle (`SM_CXSCREEN`/`SM_CYSCREEN`).
pub fn primary_screen_rect() -> ScreenRect {
    let width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    ScreenRect {
        left: 0,
        top: 0,
        right: width.max(1),
        bottom: height.max(1),
    }
}

/// Primary monitor work area (screen minus taskbar/docked AppBars).
pub fn primary_work_area() -> ScreenRect {
    let mut rect = RECT::default();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut rect as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() && rect.right > rect.left && rect.bottom > rect.top {
        ScreenRect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    } else {
        primary_screen_rect()
    }
}

/// Initial logical client bounds for a top-level app window: the desired
/// design size, shrunk to fit the primary monitor's logical work area and
/// centred there. Without this, `Bounds::centered(None, 1220x780, …)` produces
/// negative origins at 150%/200% scaling (logical screen 1280x720 / 960x540),
/// pushing the native title bar above the screen when Windows clamps the size.
pub fn centered_window_bounds_logical(desired_w: f32, desired_h: f32) -> (f32, f32, f32, f32) {
    const MARGIN: f32 = 16.0;
    let primary = enumerate_monitors().into_iter().find(|m| m.primary);
    let (work, scale) = match primary {
        Some(monitor) => {
            let scale = if monitor.dpi >= 48 {
                monitor.dpi as f32 / 96.0
            } else {
                1.0
            };
            let work = if monitor.work.width() > 0 && monitor.work.height() > 0 {
                monitor.work
            } else {
                monitor.rect
            };
            (work, scale.max(0.25))
        }
        None => (primary_work_area(), 1.0),
    };
    let work_left = work.left as f32 / scale;
    let work_top = work.top as f32 / scale;
    let work_w = (work.width() as f32 / scale).max(1.0);
    let work_h = (work.height() as f32 / scale).max(1.0);
    let width = desired_w.min((work_w - MARGIN * 2.0).max(1.0)).max(1.0);
    let height = desired_h.min((work_h - MARGIN * 2.0).max(1.0)).max(1.0);
    let left = work_left + ((work_w - width) / 2.0).max(0.0);
    let top = work_top + ((work_h - height) / 2.0).max(0.0);
    (left, top, width, height)
}

/// Like [`centered_window_bounds_logical`], but centers on the monitor that
/// currently hosts the foreground window (falling back to the primary
/// monitor). Used by the WinShell Open With picker so it always appears on the
/// same display as the window that was double-clicked.
pub fn centered_window_bounds_logical_for_foreground(
    desired_w: f32,
    desired_h: f32,
) -> (f32, f32, f32, f32) {
    const MARGIN: f32 = 16.0;
    let foreground = unsafe { GetForegroundWindow() };
    let target_handle = if foreground.0.is_null() {
        None
    } else {
        let monitor = unsafe { MonitorFromWindow(foreground, MONITOR_DEFAULTTONEAREST) };
        (!monitor.0.is_null()).then_some(monitor.0 as u64)
    };
    let monitors = enumerate_monitors();
    let target = target_handle
        .and_then(|id| {
            monitors
                .iter()
                .find(|m| m.display_id == id && m.display_id != 0)
        })
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or_else(|| monitors.first())
        .cloned();
    let (work, scale) = match target {
        Some(monitor) => {
            let scale = if monitor.dpi >= 48 {
                monitor.dpi as f32 / 96.0
            } else {
                1.0
            };
            let work = if monitor.work.width() > 0 && monitor.work.height() > 0 {
                monitor.work
            } else {
                monitor.rect
            };
            (work, scale.max(0.25))
        }
        None => (primary_work_area(), 1.0),
    };
    let work_left = work.left as f32 / scale;
    let work_top = work.top as f32 / scale;
    let work_w = (work.width() as f32 / scale).max(1.0);
    let work_h = (work.height() as f32 / scale).max(1.0);
    let width = desired_w.min((work_w - MARGIN * 2.0).max(1.0)).max(1.0);
    let height = desired_h.min((work_h - MARGIN * 2.0).max(1.0)).max(1.0);
    let left = work_left + ((work_w - width) / 2.0).max(0.0);
    let top = work_top + ((work_h - height) / 2.0).max(0.0);
    (left, top, width, height)
}

/// Per-monitor geometry (physical pixels), device name, DPI and primary flag.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorInfo {
    pub rect: ScreenRect,
    pub work: ScreenRect,
    pub primary: bool,
    pub dpi: u32,
    pub device: String,
    /// Raw `HMONITOR` handle value, matching GPUI's `DisplayId`.
    pub display_id: u64,
}

impl MonitorInfo {
    /// Monitor rect translated to be local to this monitor's own origin.
    pub fn local_rect(&self) -> ScreenRect {
        ScreenRect {
            left: 0,
            top: 0,
            right: self.rect.width(),
            bottom: self.rect.height(),
        }
    }
}

unsafe extern "system" fn enum_monitor_proc(
    monitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> windows::core::BOOL {
    let monitors = unsafe { &mut *(lparam.0 as *mut Vec<MonitorInfo>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe {
        GetMonitorInfoW(
            monitor,
            &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
        )
    };
    if ok.as_bool() {
        let rc = info.monitorInfo.rcMonitor;
        let work = info.monitorInfo.rcWork;
        let len = info
            .szDevice
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(info.szDevice.len());
        let device = OsString::from_wide(&info.szDevice[..len])
            .to_string_lossy()
            .into_owned();
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
        monitors.push(MonitorInfo {
            rect: ScreenRect {
                left: rc.left,
                top: rc.top,
                right: rc.right,
                bottom: rc.bottom,
            },
            work: ScreenRect {
                left: work.left,
                top: work.top,
                right: work.right,
                bottom: work.bottom,
            },
            primary: (info.monitorInfo.dwFlags & 1) != 0,
            dpi: if dpi_x >= 48 { dpi_x } else { 96 },
            device,
            display_id: monitor.0 as u64,
        });
    }
    windows::core::BOOL(1)
}

/// Enumerates all active monitors in virtual-desktop coordinates. Always
/// returns at least the primary monitor even if enumeration fails.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM((&mut monitors as *mut Vec<MonitorInfo>) as isize),
        )
    };
    if ok.as_bool() && !monitors.is_empty() {
        // Keep a deterministic physical order (left-to-right, top-to-bottom).
        monitors.sort_by_key(|m| (m.rect.left, m.rect.top, m.rect.right, m.rect.bottom));
        return monitors;
    }
    let screen = primary_screen_rect();
    let work = primary_work_area();
    vec![MonitorInfo {
        rect: screen,
        work,
        primary: true,
        dpi: 96,
        device: String::new(),
        display_id: 0,
    }]
}

/// Union rectangle spanning every active monitor (virtual desktop bounds).
pub fn virtual_screen_rect() -> ScreenRect {
    let monitors = enumerate_monitors();
    let mut out = ScreenRect::default();
    let mut first = true;
    for monitor in monitors {
        if first {
            out = monitor.rect;
            first = false;
        } else {
            out.left = out.left.min(monitor.rect.left);
            out.top = out.top.min(monitor.rect.top);
            out.right = out.right.max(monitor.rect.right);
            out.bottom = out.bottom.max(monitor.rect.bottom);
        }
    }
    if out.right <= out.left || out.bottom <= out.top {
        primary_screen_rect()
    } else {
        out
    }
}

/// Local wall-clock snapshot for the taskbar tray clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalClock {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub weekday: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

pub fn local_clock() -> LocalClock {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    LocalClock {
        year: st.wYear,
        month: st.wMonth,
        day: st.wDay,
        weekday: st.wDayOfWeek,
        hour: st.wHour,
        minute: st.wMinute,
        second: st.wSecond,
    }
}

/// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\HideDesktopIcons\NewStartPanel`
/// for a namespace CLSID (`{...}`). Returns `Some(1)` when hidden, `Some(0)` when
/// explicitly shown, and `None` when the value is absent.
pub fn desktop_icon_hidden(clsid: &str) -> Option<u32> {
    let subkey: Vec<u16> =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
    let name: Vec<u16> = clsid.encode_utf16().chain(std::iter::once(0)).collect();
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(subkey.as_ptr()),
            windows::core::PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut _ as *mut _),
            Some(&mut size),
        )
    };
    (rc.0 == 0).then_some(value)
}

/// One top-level application window shown as a taskbar button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellWindow {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub class_name: String,
    pub minimized: bool,
    pub foreground: bool,
    pub exe_path: Option<PathBuf>,
    /// Full bounds of the monitor owning the window (used by multi-monitor
    /// taskbar app-placement policies).
    pub monitor: ScreenRect,
}

/// Identifies which single-exe GUI mode owns a window, based on the fixed
/// window titles used by Files, Task Manager, Settings and Island.
pub fn shell_window_mode(window: &ShellWindow) -> Option<&'static str> {
    let is_shell_exe = window
        .exe_path
        .as_ref()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("win-shell.exe"));
    if !is_shell_exe {
        return None;
    }
    let title = window.title.trim();
    if title == "任务管理器" {
        Some("taskmgr")
    } else if title == "设置" {
        Some("settings")
    } else if title == "WinShellIsland" {
        Some("island")
    } else if title.contains("文件资源管理器") || title == "打开方式" {
        Some("files")
    } else {
        None
    }
}

/// Command-line arguments stored in a pinned shortcut for a single-exe mode.
pub fn shell_mode_shortcut_arguments(mode: &str) -> Option<&'static str> {
    match mode {
        "files" => Some("files"),
        "taskmgr" => Some("taskmgr"),
        "settings" => Some("host --settings"),
        "island" => Some("island"),
        _ => None,
    }
}

/// Maps pinned-shortcut arguments back to a single-exe window mode.
pub fn shell_mode_from_shortcut_arguments(arguments: &str) -> Option<&'static str> {
    let tokens: Vec<String> = arguments
        .split_whitespace()
        .map(|token| token.trim_matches('"').to_ascii_lowercase())
        .collect();
    match tokens.first().map(String::as_str) {
        Some("files") => Some("files"),
        Some("taskmgr") => Some("taskmgr"),
        Some("island") => Some("island"),
        Some("host") if tokens.iter().any(|token| token == "--settings") => Some("settings"),
        _ => None,
    }
}

/// Taskbar grouping key for an application window. Under the single-exe
/// layout every WinShell GUI shares `win-shell.exe`; separate its modes by
/// their fixed window title so Task Manager, Settings and Files keep their own
/// taskbar buttons and hover previews instead of merging into one group.
pub fn taskbar_group_key(window: &ShellWindow) -> String {
    let base = window
        .exe_path
        .as_ref()
        .map(|path| path.to_string_lossy().to_ascii_lowercase())
        .filter(|key| !key.is_empty())
        .unwrap_or_else(|| format!("pid:{}", window.pid));
    match shell_window_mode(window) {
        Some(mode) => format!("{base}#{mode}"),
        None => base,
    }
}

/// Full bounds of the monitor nearest to a top-level window. Minimized windows
/// still resolve to their restore monitor via `MONITOR_DEFAULTTONEAREST`.
pub fn window_monitor_rect(hwnd: isize) -> ScreenRect {
    if hwnd == 0 {
        return ScreenRect::default();
    }
    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let monitor_handle = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST) };
    if monitor_handle.is_invalid() {
        return ScreenRect::default();
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor_handle, &mut info).as_bool() } {
        return ScreenRect::default();
    }
    ScreenRect {
        left: info.rcMonitor.left,
        top: info.rcMonitor.top,
        right: info.rcMonitor.right,
        bottom: info.rcMonitor.bottom,
    }
}

/// Window classes owned by the shell / input plumbing that must never appear
/// as taskbar buttons.
const SHELL_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "ApplicationManager_ImmersiveShellWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "TaskListThumbnailWnd",
    "WinShellRsTrayWindow",
    "WinShellRsTaskmgrHotkey",
];

fn is_shell_class(class_name: &str) -> bool {
    SHELL_CLASSES
        .iter()
        .any(|candidate| class_name.eq_ignore_ascii_case(candidate))
}

struct WindowFilter {
    visible: bool,
    owned: bool,
    tool_window: bool,
    no_activate: bool,
    cloaked: bool,
    class_name: String,
    title: String,
    same_process: bool,
    width: i32,
    height: i32,
}

fn should_list_window(filter: &WindowFilter) -> bool {
    filter.visible
        && !filter.owned
        && !filter.tool_window
        && !filter.no_activate
        && !filter.cloaked
        && !filter.same_process
        && !filter.title.trim().is_empty()
        && !is_shell_class(&filter.class_name)
        && filter.width > 0
        && filter.height > 0
}

fn window_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize + 1).min(4096)];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    ok.is_ok() && cloaked != 0
}

fn process_exe_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = vec![0u16; 32768];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = windows::Win32::Foundation::CloseHandle(process);
        if ok.is_ok() && size > 0 {
            buffer.truncate(size as usize);
            Some(PathBuf::from(OsString::from_wide(&buffer)))
        } else {
            None
        }
    }
}

/// Enumerates visible top-level application windows in Z-order (top first).
/// Minimized windows are included; cloaked UWP ghost windows, tool windows,
/// owned dialogs, shell plumbing and this process's own windows are excluded.
pub fn enumerate_shell_windows() -> Vec<ShellWindow> {
    let mut raw: Vec<(isize, u32, String, String, bool)> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_window_proc),
            LPARAM((&mut raw as *mut Vec<(isize, u32, String, String, bool)>) as isize),
        );
    }
    // The callback filters with `should_list_window`; resolve process paths
    // after enumeration to keep the callback allocation-light.
    raw.into_iter()
        .map(|(hwnd, pid, title, class_name, minimized)| {
            let handle = HWND(hwnd as *mut core::ffi::c_void);
            let foreground = unsafe { GetForegroundWindow() } == handle;
            ShellWindow {
                hwnd,
                pid,
                title,
                class_name,
                minimized,
                foreground,
                exe_path: process_exe_path(pid),
                monitor: window_monitor_rect(hwnd),
            }
        })
        .collect()
}

unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<(isize, u32, String, String, bool)>) };
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    if !visible {
        return windows::core::BOOL(1);
    }
    let owned = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok();
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    let tool_window = ex_style & WS_EX_TOOLWINDOW.0 != 0;
    let no_activate = ex_style & WS_EX_NOACTIVATE.0 != 0;
    let cloaked = is_cloaked(hwnd);
    let class_name = class_name(hwnd);
    let title = window_text(hwnd);
    let mut rect = RECT::default();
    let has_rect = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
    let width = if has_rect { rect.right - rect.left } else { 0 };
    let height = if has_rect { rect.bottom - rect.top } else { 0 };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    let filter = WindowFilter {
        visible,
        owned,
        tool_window,
        no_activate,
        cloaked,
        class_name,
        title,
        same_process: pid == std::process::id(),
        width,
        height,
    };
    if !should_list_window(&filter) {
        return windows::core::BOOL(1);
    }
    let minimized = unsafe { IsIconic(hwnd).as_bool() };
    out.push((
        hwnd.0 as isize,
        pid,
        filter.title,
        filter.class_name,
        minimized,
    ));
    windows::core::BOOL(1)
}

fn hwnd_from(raw: isize) -> HWND {
    HWND(raw as *mut core::ffi::c_void)
}

/// Shell plumbing classes that must never trigger fullscreen taskbar hiding.
/// Unlike `SHELL_CLASSES`, this keeps `Windows.UI.Core.CoreWindow` eligible so
/// fullscreen UWP / Store games still hide the taskbar.
const FULLSCREEN_EXCLUDED_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "ApplicationManager_ImmersiveShellWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "TaskListThumbnailWnd",
    "WinShellRsTrayWindow",
    "WinShellRsTaskmgrHotkey",
    "#32768",
];

/// A few borderless games round their client rect by a pixel or two; Windows
/// Explorer treats a client area that covers the monitor as fullscreen too.
const FULLSCREEN_TOLERANCE_PX: i32 = 2;

/// Foreground top-level window whose client area fills a monitor. This mirrors
/// Explorer's automatic fullscreen taskbar suppression without depending on
/// Explorer's taskbar COM object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullscreenWindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub class_name: String,
    pub title: String,
    pub monitor: ScreenRect,
}

fn client_covers_monitor(client: ScreenRect, monitor: ScreenRect, tolerance: i32) -> bool {
    let tolerance = tolerance.max(0);
    monitor.width() > 0
        && monitor.height() > 0
        && client.width() > 0
        && client.height() > 0
        && client.left <= monitor.left + tolerance
        && client.top <= monitor.top + tolerance
        && client.right >= monitor.right - tolerance
        && client.bottom >= monitor.bottom - tolerance
}

fn window_style_allows_fullscreen(style: u32, ex_style: u32, zoomed: bool) -> bool {
    if style & WS_CHILD.0 != 0 {
        return false;
    }
    // A normal maximized window keeps its caption and fills the work area; it
    // must not hide the taskbar. Borderless/exclusive games use a captionless
    // popup (or a non-maximized frame covering the whole monitor).
    let captioned = style & WS_CAPTION.0 != 0;
    let popup = style & WS_POPUP.0 != 0;
    if zoomed && captioned {
        return false;
    }
    if captioned && !popup {
        return false;
    }
    let blocked_ex =
        WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
    ex_style & blocked_ex == 0
}

/// Returns the foreground window when it is a fullscreen app covering a
/// monitor. Owned overlays, cloaked windows, shell plumbing, tool windows and
/// standard maximized windows are ignored; `NonRudeHWND` is respected.
pub fn foreground_fullscreen_window() -> Option<FullscreenWindowInfo> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    fullscreen_window_info(hwnd.0 as isize)
}

/// Classifies a specific top-level window as a fullscreen app covering a
/// monitor. Shared by the foreground path and isolated hidden-desktop
/// verification, where a non-input desktop has no foreground window.
pub fn fullscreen_window_info(hwnd: isize) -> Option<FullscreenWindowInfo> {
    if hwnd == 0 {
        return None;
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(handle, Some(&mut pid));
    }
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    if !unsafe { IsWindowVisible(handle).as_bool() } || unsafe { IsIconic(handle).as_bool() } {
        return None;
    }
    if is_cloaked(handle) {
        return None;
    }
    let style = unsafe { GetWindowLongW(handle, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongW(handle, GWL_EXSTYLE) } as u32;
    let zoomed = unsafe { IsZoomed(handle).as_bool() };
    if !window_style_allows_fullscreen(style, ex_style, zoomed) {
        return None;
    }
    let class = class_name(handle);
    if FULLSCREEN_EXCLUDED_CLASSES
        .iter()
        .any(|candidate| class.eq_ignore_ascii_case(candidate))
    {
        return None;
    }
    // Explorer honors windows that opt out of triggering fullscreen taskbar
    // behavior (e.g. accessibility/overlay helpers) through this property.
    let non_rude = unsafe { GetPropW(handle, w!("NonRudeHWND")) };
    if !non_rude.is_invalid() {
        return None;
    }

    let monitor_handle = unsafe { MonitorFromWindow(handle, MONITOR_DEFAULTTONEAREST) };
    if monitor_handle.is_invalid() {
        return None;
    }
    let mut monitor_info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor_handle, &mut monitor_info).as_bool() } {
        return None;
    }
    let monitor = ScreenRect {
        left: monitor_info.rcMonitor.left,
        top: monitor_info.rcMonitor.top,
        right: monitor_info.rcMonitor.right,
        bottom: monitor_info.rcMonitor.bottom,
    };

    let mut client = RECT::default();
    if unsafe { GetClientRect(handle, &mut client) }.is_err()
        || client.right <= client.left
        || client.bottom <= client.top
    {
        return None;
    }
    let mut origin = POINT { x: 0, y: 0 };
    if !unsafe { ClientToScreen(handle, &mut origin).as_bool() } {
        return None;
    }
    let client_rect = ScreenRect {
        left: origin.x,
        top: origin.y,
        right: origin.x + (client.right - client.left),
        bottom: origin.y + (client.bottom - client.top),
    };
    if !client_covers_monitor(client_rect, monitor, FULLSCREEN_TOLERANCE_PX) {
        return None;
    }

    Some(FullscreenWindowInfo {
        hwnd,
        pid,
        class_name: class,
        title: window_text(handle),
        monitor,
    })
}

/// Best-effort foreground handoff used after a taskbar click or restore.
///
/// `SetForegroundWindow` alone can be refused or lose a race against another
/// queue's pending activation. Attach the caller's input queue to the current
/// foreground and target threads for the retry so the window reliably reaches
/// the top and receives focus; failures (e.g. a non-interactive hidden desktop)
/// are non-fatal.
pub(crate) fn force_foreground_hwnd(handle: HWND) {
    if handle.0.is_null() {
        return;
    }
    unsafe {
        if GetForegroundWindow() == handle {
            return;
        }
        let _ = SetForegroundWindow(handle);
        if GetForegroundWindow() == handle {
            return;
        }
        let _ = BringWindowToTop(handle);
        let _ = SetForegroundWindow(handle);
        if GetForegroundWindow() == handle {
            return;
        }
        let foreground = GetForegroundWindow();
        let current_thread = GetCurrentThreadId();
        let foreground_thread = if foreground.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, None)
        };
        let target_thread = GetWindowThreadProcessId(handle, None);
        let attach_foreground = foreground_thread != 0 && foreground_thread != current_thread;
        let attach_target = target_thread != 0
            && target_thread != current_thread
            && target_thread != foreground_thread;
        let mut attached_foreground = false;
        let mut attached_target = false;
        if attach_foreground {
            attached_foreground =
                AttachThreadInput(current_thread, foreground_thread, true).as_bool();
        }
        if attach_target {
            attached_target = AttachThreadInput(current_thread, target_thread, true).as_bool();
        }
        let _ = BringWindowToTop(handle);
        let _ = SetForegroundWindow(handle);
        if attached_target {
            let _ = AttachThreadInput(current_thread, target_thread, false);
        }
        if attached_foreground {
            let _ = AttachThreadInput(current_thread, foreground_thread, false);
        }
    }
}

/// `consent.exe`'s interim dialog, shown on the taskbar when UAC decides an
/// elevation is a background request (e.g. the caller's hwnd is not foreground).
const UAC_INTERIM_CLASS: &str = "$$$Secure UAP Dummy Window Class For Interim Dialog";

/// Whether `hwnd` is the UAC background-elevation interim dialog window.
pub fn is_uac_interim_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd_from(hwnd), &mut buf) };
    len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == UAC_INTERIM_CLASS
}

/// Clicking that taskbar button must hand the interim dialog foreground with
/// `SwitchToThisWindow` (what the stock taskbar does): consent only then
/// switches to the secure desktop and shows the real UAC prompt.
pub fn raise_uac_interim_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe { SwitchToThisWindow(hwnd_from(hwnd), true) };
}

/// Restores (if minimized) and activates a window.
pub fn activate_shell_window(hwnd: isize) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    if is_uac_interim_window(hwnd) {
        raise_uac_interim_window(hwnd);
        return Ok(());
    }
    let handle = hwnd_from(hwnd);
    unsafe {
        if IsIconic(handle).as_bool() {
            let guard = crate::window_anim::hold_transitions_disabled(hwnd);
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(handle, SW_RESTORE);
            crate::window_anim::flush_dwm();
            drop(guard);
        } else {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(handle, SW_SHOW);
        }
        force_foreground_hwnd(handle);
        Ok(())
    }
}

/// Minimizes a window without playing DWM's default bottom-left minimize
/// transition (WinShell supplies its own taskbar-anchored animation for the
/// primary click path; all other minimize routes must at least leave no
/// lingering dark DWM frame at the corner).
pub fn minimize_shell_window(hwnd: isize) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    // Remember a snapshot before minimizing so a later restore from the
    // taskbar can still expand from the clicked button instead of jumping.
    crate::window_anim::remember_window_snapshot(hwnd);
    let guard = crate::window_anim::hold_transitions_disabled(hwnd);
    let ok = unsafe {
        windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd_from(hwnd), SW_MINIMIZE).as_bool()
    };
    if ok {
        crate::window_anim::release_hidden_region(hwnd);
    }
    crate::window_anim::flush_dwm();
    drop(guard);
    if ok { Ok(()) } else { Err(5) }
}

/// Closes a window gracefully (respects save prompts).
///
/// `WM_CLOSE` posted from the medium-integrity shell to an elevated window is
/// blocked by UIPI with `ERROR_ACCESS_DENIED`. UI Automation's
/// `WindowPattern.Close` is brokered through UIA and works across integrity
/// levels, so use it as the fallback when posting `WM_CLOSE` is denied.
pub fn close_shell_window(hwnd: isize) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    match unsafe {
        PostMessageW(
            Some(hwnd_from(hwnd)),
            WM_CLOSE,
            windows::Win32::Foundation::WPARAM(0),
            LPARAM(0),
        )
    } {
        Ok(()) => Ok(()),
        Err(err) if is_access_denied(&err) => close_window_via_uia(hwnd),
        Err(err) => Err(err.code().0 as u32),
    }
}

fn is_access_denied(error: &windows::core::Error) -> bool {
    WIN32_ERROR::from_error(error) == Some(ERROR_ACCESS_DENIED)
        || error.code().0 as u32 == ERROR_ACCESS_DENIED.0
}

fn close_window_via_uia(hwnd: isize) -> Result<(), u32> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationWindowPattern, UIA_WindowPatternId,
    };

    let init_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> Result<(), u32> {
        let automation: IUIAutomation = unsafe {
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .map_err(|err| err.code().0 as u32)?
        };
        let element = unsafe {
            automation
                .ElementFromHandle(hwnd_from(hwnd))
                .map_err(|err| err.code().0 as u32)?
        };
        let pattern: IUIAutomationWindowPattern = unsafe {
            element
                .GetCurrentPatternAs(UIA_WindowPatternId)
                .map_err(|err| err.code().0 as u32)?
        };
        unsafe { pattern.Close() }.map_err(|err| err.code().0 as u32)
    })();
    if init_hr.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowToggle {
    Restore,
    Minimize,
    Activate,
}

/// Native taskbar button behavior: clicking a minimized window restores it,
/// clicking the active foreground window minimizes it, otherwise activates it.
pub fn toggle_plan(hwnd: isize) -> WindowToggle {
    let handle = hwnd_from(hwnd);
    unsafe {
        if IsIconic(handle).as_bool() {
            WindowToggle::Restore
        } else if GetForegroundWindow() == handle {
            WindowToggle::Minimize
        } else {
            WindowToggle::Activate
        }
    }
}

/// Performs the native taskbar click action on `hwnd`.
pub fn toggle_shell_window(hwnd: isize) -> Result<(), u32> {
    match toggle_plan(hwnd) {
        WindowToggle::Restore | WindowToggle::Activate => activate_shell_window(hwnd),
        WindowToggle::Minimize => minimize_shell_window(hwnd),
    }
}

/// One `Zed::Window` owned by this process, with its screen rect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnWindow {
    pub hwnd: isize,
    pub width: i32,
    pub height: i32,
}

/// Enumerates `Zed::Window` top-level windows belonging to this process.
pub fn enumerate_own_windows() -> Vec<OwnWindow> {
    let self_pid = std::process::id();
    let mut out: Vec<OwnWindow> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_own_shell_window),
            LPARAM((&mut out as *mut Vec<OwnWindow>) as isize),
        );
    }
    let _ = self_pid;
    out
}

unsafe extern "system" fn enum_own_shell_window(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<OwnWindow>) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != std::process::id() {
        return windows::core::BOOL(1);
    }
    if class_name(hwnd) != "Zed::Window" {
        return windows::core::BOOL(1);
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return windows::core::BOOL(1);
    }
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width > 0 && height > 0 {
        // Own windows are per-monitor DPI aware; normalize physical pixels back
        // to 96-DPI logical units so size-range lookups match at every scale.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = if dpi >= 48 { dpi as f64 / 96.0 } else { 1.0 };
        let logical_width = (width as f64 / scale).round() as i32;
        let logical_height = (height as f64 / scale).round() as i32;
        out.push(OwnWindow {
            hwnd: hwnd.0 as isize,
            width: logical_width.max(1),
            height: logical_height.max(1),
        });
    }
    windows::core::BOOL(1)
}

/// Locates one of this process's `Zed::Window` windows by a width/height range.
/// Used by the shell host to find its auxiliary flyout window without tracking
/// raw HWNDs across GPUI callbacks.
pub fn find_own_window_by_size(min_w: i32, max_w: i32, min_h: i32, max_h: i32) -> Option<isize> {
    enumerate_own_windows()
        .into_iter()
        .filter(|w| (min_w..=max_w).contains(&w.width) && (min_h..=max_h).contains(&w.height))
        .max_by_key(|w| w.width as i64 * w.height as i64)
        .map(|w| w.hwnd)
}

/// Locates one of this process's `Zed::Window` windows by its Win32 title.
/// Titles are assigned by `win-shell-host` when each window is created, so
/// role lookup stays reliable at every DPI (where size-based matching breaks
/// once the logical screen shrinks or several windows clamp to similar sizes).
pub fn find_own_window_by_title(title: &str) -> Option<isize> {
    struct Search<'a> {
        pid: u32,
        title: &'a str,
        found: Option<isize>,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let search = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        if search.found.is_some() {
            return windows::core::BOOL(0);
        }
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != search.pid {
            return windows::core::BOOL(1);
        }
        if class_name(hwnd) != "Zed::Window" {
            return windows::core::BOOL(1);
        }
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return windows::core::BOOL(1);
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
        let text = String::from_utf16_lossy(&buf[..copied]);
        if text == search.title {
            search.found = Some(hwnd.0 as isize);
            return windows::core::BOOL(0);
        }
        windows::core::BOOL(1)
    }
    let mut search = Search {
        pid: std::process::id(),
        title,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(callback),
            LPARAM((&mut search as *mut Search<'_>) as isize),
        );
    }
    search.found
}

/// Whether a `Shell_TrayWnd` notification-area window exists on this desktop.
pub fn shell_tray_wnd_exists() -> bool {
    let class: Vec<u16> = "Shell_TrayWnd".encode_utf16().chain(Some(0)).collect();
    matches!(
        unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) },
        Ok(hwnd) if !hwnd.0.is_null()
    )
}

/// Returns whether any top-level window on this desktop currently exposes an
/// exact title and is visible. Used by the taskbar auto-hide hover policy to
/// keep the bar on screen while the Start menu (owned by `win-start.exe`) is
/// open. Cross-process lookup, unlike `find_own_window_by_title`.
pub fn top_level_window_visible_with_title(title: &str) -> bool {
    let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
    let found = unsafe { FindWindowW(None, PCWSTR(wide.as_ptr())) };
    match found {
        Ok(hwnd) if !hwnd.0.is_null() => unsafe { IsWindowVisible(hwnd).as_bool() },
        _ => false,
    }
}

/// Expected logical size of the self-drawn Task View overlay for a display.
/// Clamped to the logical screen so a window at 150%/200% scaling is never
/// created larger than the display (which Windows would silently clamp,
/// desynchronising bounds from the layout math).
pub fn task_view_size(screen: ScreenRect) -> (f32, f32) {
    let screen_w = (screen.width() as f32).max(1.0);
    let screen_h = (screen.height() as f32).max(1.0);
    let width = (screen_w - 120.0).clamp(1420.0, 2460.0).min(screen_w);
    let height = (screen_h - 110.0).clamp(820.0, 1380.0).min(screen_h);
    (width, height)
}

/// Locates the Task View overlay. Uses the dedicated window title assigned at
/// creation; size-based lookup collided at 200% scaling where several shell
/// windows share the logical screen dimensions.
pub fn find_task_view_window() -> Option<isize> {
    const TASK_VIEW_TITLE: &str = "WinShellTaskView";
    find_own_window_by_title(TASK_VIEW_TITLE)
}

/// Whether own (or given) window is currently visible.
pub fn is_own_window_visible(hwnd: isize) -> bool {
    if hwnd == 0 || !is_window_alive(hwnd) {
        return false;
    }
    unsafe { IsWindowVisible(hwnd_from(hwnd)).as_bool() }
}

/// Shows or hides an auxiliary window owned by this process. Showing tries to
/// bring it to the foreground but tolerates foreground denial (hidden desktop).
pub fn set_own_window_visible(hwnd: isize, visible: bool) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    unsafe {
        if visible {
            let _ = ShowWindowAsync(handle, SW_SHOW);
            let _ = SetForegroundWindow(handle);
        } else {
            let _ = ShowWindowAsync(handle, SW_HIDE);
        }
    }
    Ok(())
}

/// Shows an auxiliary window without activating it or stealing foreground
/// focus from the user's active application (taskbar thumbnail preview).
pub fn show_own_window_no_activate(hwnd: isize) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    unsafe {
        let _ = ShowWindowAsync(handle, SW_SHOWNOACTIVATE);
    }
    Ok(())
}

/// Restores the taskbar after fullscreen suppression without stealing focus
/// from the fullscreen app that just exited or lost foreground, while
/// reasserting its topmost band.
pub fn show_own_window_no_activate_topmost(hwnd: isize) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    unsafe {
        let _ = ShowWindowAsync(handle, SW_SHOWNOACTIVATE);
        SetWindowPos(
            handle,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Adds `WS_EX_NOACTIVATE` to an own auxiliary window so clicking its buttons
/// never activates the popup itself (taskbar thumbnail preview close/end-app
/// controls). Safe to call repeatedly.
pub fn set_own_window_no_activate(hwnd: isize) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    let ex_style = unsafe { GetWindowLongW(handle, GWL_EXSTYLE) } as u32;
    if ex_style & WS_EX_NOACTIVATE.0 != 0 {
        return Ok(());
    }
    let previous = unsafe {
        SetWindowLongPtrW(
            handle,
            GWL_EXSTYLE,
            (ex_style | WS_EX_NOACTIVATE.0) as isize,
        )
    };
    if previous == 0 {
        let err = unsafe { GetLastError() };
        if err.0 != 0 {
            return Err(err.0);
        }
    }
    Ok(())
}

/// Ends the process that owns `hwnd` (taskbar preview "结束应用").
///
/// Refuses system/shell processes and WinShell's own binaries so this can
/// never tear down the running desktop; returns the ended image name on
/// success. UWP frame-host windows are rejected here so callers can fall back
/// to a normal window close instead of killing ApplicationFrameHost.
pub fn end_task_for_window(hwnd: isize) -> Result<String, String> {
    const PROTECTED_IMAGES: &[&str] = &[
        "explorer.exe",
        "win-shell.exe",
        "win-shell-host.exe",
        "win-shell-watchdog.exe",
        "win-shell-launcher.exe",
        "win-start.exe",
        "win-files.exe",
        "win-taskmgr.exe",
        "win-shell-install.exe",
        "win-taskmgr-install.exe",
        "applicationframehost.exe",
        "shellexperiencehost.exe",
        "startmenuexperiencehost.exe",
        "searchhost.exe",
        "textinputhost.exe",
        "system",
        "registry",
        "smss.exe",
        "csrss.exe",
        "wininit.exe",
        "services.exe",
        "lsass.exe",
        "winlogon.exe",
        "dwm.exe",
        "fontdrvhost.exe",
        "svchost.exe",
        "sihost.exe",
        "taskhostw.exe",
        "runtimebroker.exe",
        "lockapp.exe",
        "dllhost.exe",
        "conhost.exe",
    ];
    if hwnd == 0 {
        return Err(win_locale::tr("无效的窗口句柄").to_string());
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd_from(hwnd), Some(&mut pid));
    }
    if pid == 0 || pid == 4 || pid == std::process::id() {
        return Err(win_locale::tr("拒绝结束系统或 WinShell 自身进程").to_string());
    }
    let process = unsafe {
        OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )
    }
    .map_err(|err| {
        win_locale::tr_format!("无法打开目标应用进程（错误 {}）", err.code().0 as u32)
    })?;
    let mut buffer = vec![0u16; 32768];
    let mut size = buffer.len() as u32;
    let query = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
    };
    if query.is_err() || size == 0 {
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(process) };
        return Err(win_locale::tr("无法读取目标应用的可执行文件路径").to_string());
    }
    buffer.truncate(size as usize);
    let image_path = PathBuf::from(OsString::from_wide(&buffer));
    let image_name = image_path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if image_name.is_empty()
        || PROTECTED_IMAGES
            .iter()
            .any(|protected| image_name.eq_ignore_ascii_case(protected))
    {
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(process) };
        return Err(win_locale::tr_format!(
            "为保护系统，不允许结束 {image_name}"
        ));
    }
    let terminated = unsafe { TerminateProcess(process, 1) };
    if let Err(err) = terminated {
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(process) };
        return Err(win_locale::tr_format!(
            "结束 {image_name} 失败（错误 {}）",
            err.code().0 as u32
        ));
    }
    let wait = unsafe { WaitForSingleObject(process, 2000) };
    let _ = unsafe { windows::Win32::Foundation::CloseHandle(process) };
    if wait != WAIT_OBJECT_0 {
        return Err(win_locale::tr_format!(
            "已请求结束 {image_name}，但进程未在 2 秒内退出"
        ));
    }
    Ok(image_name)
}

/// Moves and resizes an auxiliary window owned by this process without
/// activating it or changing its Z-order.
pub fn move_own_window(hwnd: isize, x: i32, y: i32, width: i32, height: i32) -> Result<(), u32> {
    if hwnd == 0 || width <= 0 || height <= 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    unsafe {
        SetWindowPos(
            handle,
            None,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Physical client size and popup frame padding of a top-level window owned
/// by this process. GPUI positions popup windows by their client rectangle
/// and extends the outer HWND by half of the DPI-scaled frame width on each
/// side, so relocation helpers need these measured values rather than
/// hard-coded pixel offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnWindowMetrics {
    pub client_w: i32,
    pub client_h: i32,
    pub frame_w: i32,
    pub frame_h: i32,
    pub left_offset: i32,
    pub top_offset: i32,
}

/// Measures a live window's outer/client geometry in physical pixels.
pub fn own_window_metrics(hwnd: isize) -> Option<OwnWindowMetrics> {
    if hwnd == 0 {
        return None;
    }
    let handle = hwnd_from(hwnd);
    let mut outer = RECT::default();
    let mut client = RECT::default();
    if unsafe { GetWindowRect(handle, &mut outer) }.is_err() {
        return None;
    }
    if unsafe { GetClientRect(handle, &mut client) }.is_err() {
        return None;
    }
    let client_w = (client.right - client.left).max(1);
    let client_h = (client.bottom - client.top).max(1);
    let frame_w = (outer.right - outer.left - client_w).max(0);
    let frame_h = (outer.bottom - outer.top - client_h).max(0);
    // Borderless Win11 popup windows keep the whole invisible resize frame
    // below the client area (WM_NCCALCSIZE restores the top edge to the
    // window top), so the client origin is not necessarily centred within
    // the outer frame. Measure it directly instead of assuming half/half.
    let mut origin = POINT { x: 0, y: 0 };
    let measured = unsafe { ClientToScreen(handle, &mut origin).as_bool() };
    let left_offset = if measured {
        (origin.x - outer.left).clamp(0, frame_w)
    } else {
        frame_w / 2
    };
    let top_offset = if measured {
        (origin.y - outer.top).clamp(0, frame_h)
    } else {
        frame_h / 2
    };
    Some(OwnWindowMetrics {
        client_w,
        client_h,
        frame_w,
        frame_h,
        left_offset,
        top_offset,
    })
}

/// Aligns the client area of a window owned by this process to the given
/// physical-pixel rectangle without activating it or changing its Z-order.
/// GPUI assumes the native popup frame is split evenly between the two
/// vertical edges, which leaves borderless windows shifted up by one pixel
/// and one pixel short along the bottom edge. Callers use this after window
/// creation so full-edge surfaces cover the pixels they own.
pub fn align_own_window_client(
    hwnd: isize,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<(), u32> {
    if hwnd == 0 || width <= 0 || height <= 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    let mut outer = RECT::default();
    let mut client = RECT::default();
    if unsafe { GetWindowRect(handle, &mut outer) }.is_err()
        || unsafe { GetClientRect(handle, &mut client) }.is_err()
    {
        return Err(1400);
    }
    let client_w = (client.right - client.left).max(1);
    let client_h = (client.bottom - client.top).max(1);
    let frame_w = (outer.right - outer.left - client_w).max(0);
    let frame_h = (outer.bottom - outer.top - client_h).max(0);
    let mut origin = POINT { x: 0, y: 0 };
    if !unsafe { ClientToScreen(handle, &mut origin).as_bool() } {
        return Err(1400);
    }
    let left_offset = (origin.x - outer.left).clamp(0, frame_w);
    let top_offset = (origin.y - outer.top).clamp(0, frame_h);
    let target_x = left - left_offset;
    let target_y = top - top_offset;
    let outer_w = width + frame_w;
    let outer_h = height + frame_h;
    unsafe {
        SetWindowPos(
            handle,
            None,
            target_x,
            target_y,
            outer_w,
            outer_h,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Moves an auxiliary window owned by this process without resizing,
/// activating it or changing its Z-order.
pub fn move_own_window_position(hwnd: isize, x: i32, y: i32) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    unsafe {
        SetWindowPos(
            handle,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Resizes an auxiliary window owned by this process without moving,
/// activating it or changing its Z-order. `width`/`height` are outer-frame
/// physical pixels (include the invisible popup resize border).
pub fn resize_own_window(hwnd: isize, width: i32, height: i32) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    if width <= 0 || height <= 0 {
        return Err(87);
    }
    unsafe {
        SetWindowPos(
            handle,
            None,
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Physical screen rectangle of a top-level window (`GetWindowRect`).
pub fn own_window_rect(hwnd: isize) -> Option<ScreenRect> {
    if hwnd == 0 {
        return None;
    }
    let handle = hwnd_from(hwnd);
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(handle, &mut rect) }.is_err() {
        return None;
    }
    Some(ScreenRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

/// Sets a top-level window's outer frame rectangle in physical pixels without
/// activating it, changing Z-order or touching its owner.
pub fn set_own_window_outer_rect(
    hwnd: isize,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    if width <= 0 || height <= 0 {
        return Err(87);
    }
    let handle = hwnd_from(hwnd);
    if !unsafe { IsWindow(Some(handle)).as_bool() } {
        return Err(1400);
    }
    unsafe {
        SetWindowPos(
            handle,
            None,
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Flips an auxiliary window's visibility and returns its new visible state.
pub fn toggle_own_window_visibility(hwnd: isize) -> Result<bool, u32> {
    let next = !is_own_window_visible(hwnd);
    set_own_window_visible(hwnd, next)?;
    Ok(next)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostShellWindows {
    pub desktop: isize,
    pub taskbar: isize,
}

/// Returns whether a raw HWND still refers to an existing window.
pub fn is_window_alive(raw: isize) -> bool {
    if raw == 0 {
        return false;
    }
    unsafe { IsWindow(Some(HWND(raw as *mut core::ffi::c_void))).as_bool() }
}

/// Current caption text of a live top-level window. Used by the taskbar
/// preview flyout to keep the title (and sibling list labels) in sync with
/// the target application while the preview is open.
pub fn live_window_title(raw: isize) -> Option<String> {
    if raw == 0 || !is_window_alive(raw) {
        return None;
    }
    let title = window_text(HWND(raw as *mut core::ffi::c_void));
    (!title.is_empty()).then_some(title)
}

/// Keeps the full-screen desktop window at the bottom of the Z-order and the
/// short taskbar window topmost. Returns the two HWNDs once both are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarPinnedMenuAction {
    ActivateWindow(usize),
    NewWindow,
    Unpin,
    CloseWindow,
}

/// Maps a native popup menu command id returned by `TrackPopupMenuEx` back to
/// a taskbar action. Kept pure so the id contract is unit-tested.
pub fn taskbar_menu_action_for_command(command: i32) -> Option<TaskbarPinnedMenuAction> {
    match command {
        1000..=1007 => Some(TaskbarPinnedMenuAction::ActivateWindow(
            (command - 1000) as usize,
        )),
        2000 => Some(TaskbarPinnedMenuAction::NewWindow),
        2001 => Some(TaskbarPinnedMenuAction::Unpin),
        2002 => Some(TaskbarPinnedMenuAction::CloseWindow),
        _ => None,
    }
}

/// Shows a native Win32 popup menu for a taskbar pinned app at physical screen
/// coordinates `(screen_x, screen_y)`. Window titles are listed first (up to
/// 8) so multi-window apps can be switched directly, then "打开新窗口" and
/// "从任务栏取消固定". Blocks until the menu closes, matching
/// `TrackPopupMenuEx` modal behaviour.
///
/// The menu is hosted by a hidden owner window created on the calling thread
/// rather than the GPUI taskbar window, so this function must be called from a
/// background thread, never from a GPUI input callback.
pub fn show_taskbar_pinned_menu(
    screen_x: i32,
    screen_y: i32,
    window_titles: &[String],
) -> Option<TaskbarPinnedMenuAction> {
    let owner_window = super::popup_owner::PopupMenuOwner::create(screen_x, screen_y)?;
    let owner = owner_window.hwnd();
    unsafe { super::popup_owner::enable_dark_native_menus(owner) };
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    let make_wide =
        |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let titles: Vec<String> = window_titles
        .iter()
        .take(8)
        .map(|title| {
            let trimmed = title.trim();
            let shown = if trimmed.is_empty() {
                win_locale::tr("未命名窗口")
            } else {
                trimmed
            };
            let mut chars: Vec<char> = shown.chars().collect();
            if chars.len() > 48 {
                chars.truncate(47);
                chars.push('…');
            }
            chars.iter().collect::<String>()
        })
        .collect();
    unsafe {
        for (index, title) in titles.iter().enumerate() {
            let wide = make_wide(title);
            let _ = AppendMenuW(menu, MF_STRING, 1000 + index, PCWSTR(wide.as_ptr()));
        }
        if !titles.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        let new_window = make_wide(win_locale::tr("打开新窗口"));
        let _ = AppendMenuW(menu, MF_STRING, 2000, PCWSTR(new_window.as_ptr()));
        let unpin = make_wide(win_locale::tr("从任务栏取消固定"));
        let _ = AppendMenuW(menu, MF_STRING, 2001, PCWSTR(unpin.as_ptr()));
        if !titles.is_empty() {
            let close = make_wide(if titles.len() > 1 {
                win_locale::tr("关闭所有窗口")
            } else {
                win_locale::tr("关闭窗口")
            });
            let _ = AppendMenuW(menu, MF_STRING, 2002, PCWSTR(close.as_ptr()));
        }
        let command = super::popup_owner::track_popup_menu_following_right_click(
            menu,
            TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0 | TPM_NONOTIFY.0,
            screen_x,
            screen_y,
            owner,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        taskbar_menu_action_for_command(command)
    }
}

fn clamp_menu_title(title: &str) -> String {
    let trimmed = title.trim();
    let shown = if trimmed.is_empty() {
        win_locale::tr("未命名窗口")
    } else {
        trimmed
    };
    let mut chars: Vec<char> = shown.chars().collect();
    if chars.len() > 48 {
        chars.truncate(47);
        chars.push('…');
    }
    chars.iter().collect::<String>()
}

fn truncate_menu_titles(window_titles: &[String]) -> Vec<String> {
    window_titles
        .iter()
        .take(8)
        .map(|title| clamp_menu_title(title))
        .collect()
}

/// Menu commands for a running taskbar app that is not pinned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarWindowMenuAction {
    ActivateWindow(usize),
    PinToTaskbar,
    CloseWindow,
}

/// Maps a native popup command id from [`show_taskbar_window_menu`] back to
/// an action. Kept pure so the id contract is unit-tested.
pub fn taskbar_window_menu_action_for_command(command: i32) -> Option<TaskbarWindowMenuAction> {
    match command {
        1000..=1007 => Some(TaskbarWindowMenuAction::ActivateWindow(
            (command - 1000) as usize,
        )),
        2002 => Some(TaskbarWindowMenuAction::PinToTaskbar),
        2003 => Some(TaskbarWindowMenuAction::CloseWindow),
        _ => None,
    }
}

/// Shows the native right-click menu for a running (unpinned) taskbar app at
/// physical screen coordinates `(screen_x, screen_y)`: window titles first,
/// then “固定到任务栏” and “关闭窗口” (“关闭所有窗口” for grouped windows).
/// Must be called from a background thread like [`show_taskbar_pinned_menu`].
pub fn show_taskbar_window_menu(
    screen_x: i32,
    screen_y: i32,
    window_titles: &[String],
) -> Option<TaskbarWindowMenuAction> {
    let owner_window = super::popup_owner::PopupMenuOwner::create(screen_x, screen_y)?;
    let owner = owner_window.hwnd();
    unsafe { super::popup_owner::enable_dark_native_menus(owner) };
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    let make_wide =
        |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let titles = truncate_menu_titles(window_titles);
    let grouped = titles.len() > 1;
    unsafe {
        for (index, title) in titles.iter().enumerate() {
            let wide = make_wide(title);
            let _ = AppendMenuW(menu, MF_STRING, 1000 + index, PCWSTR(wide.as_ptr()));
        }
        if !titles.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        let pin = make_wide(win_locale::tr("固定到任务栏"));
        let _ = AppendMenuW(menu, MF_STRING, 2002, PCWSTR(pin.as_ptr()));
        let close = make_wide(if grouped {
            win_locale::tr("关闭所有窗口")
        } else {
            win_locale::tr("关闭窗口")
        });
        let _ = AppendMenuW(menu, MF_STRING, 2003, PCWSTR(close.as_ptr()));
        let command = super::popup_owner::track_popup_menu_following_right_click(
            menu,
            TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0 | TPM_NONOTIFY.0,
            screen_x,
            screen_y,
            owner,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        taskbar_window_menu_action_for_command(command)
    }
}

/// Menu commands for right-clicking blank taskbar space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarContextMenuAction {
    TaskManager,
    TaskbarSettings,
}

/// Maps native popup command ids from [`show_taskbar_context_menu`] back to
/// an action. Kept pure so the id contract is unit-tested.
pub fn taskbar_context_menu_action_for_command(command: i32) -> Option<TaskbarContextMenuAction> {
    match command {
        3000 => Some(TaskbarContextMenuAction::TaskManager),
        3001 => Some(TaskbarContextMenuAction::TaskbarSettings),
        _ => None,
    }
}

/// Shows the Windows 11-style native right-click menu for blank taskbar space
/// at physical screen coordinates `(screen_x, screen_y)`: "任务管理器" and
/// "任务栏设置". Must be called from a background thread like
/// [`show_taskbar_pinned_menu`] because `TrackPopupMenuEx` runs its own modal
/// message loop.
pub fn show_taskbar_context_menu(screen_x: i32, screen_y: i32) -> Option<TaskbarContextMenuAction> {
    let owner_window = super::popup_owner::PopupMenuOwner::create(screen_x, screen_y)?;
    let owner = owner_window.hwnd();
    unsafe { super::popup_owner::enable_dark_native_menus(owner) };
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    let make_wide =
        |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let task_manager = make_wide(win_locale::tr("任务管理器"));
    let taskbar_settings = make_wide(win_locale::tr("任务栏设置"));
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, 3000, PCWSTR(task_manager.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3001, PCWSTR(taskbar_settings.as_ptr()));
        let command = super::popup_owner::track_popup_menu_following_right_click(
            menu,
            TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0 | TPM_NONOTIFY.0,
            screen_x,
            screen_y,
            owner,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        taskbar_context_menu_action_for_command(command)
    }
}

/// System-tray icons that own a native Windows 11 right-click menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconKind {
    Network,
    Volume,
    Battery,
    Clock,
}

/// Actions returned by [`show_tray_icon_menu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayIconMenuAction {
    NetworkSettings,
    SoundSettings,
    PowerSettings,
    DateTimeSettings,
    TaskbarSettings,
}

/// Maps native popup command ids from [`show_tray_icon_menu`] back to an
/// action. Kept pure so the id contract is unit-tested.
pub fn tray_icon_menu_action_for_command(command: i32) -> Option<TrayIconMenuAction> {
    match command {
        3100 => Some(TrayIconMenuAction::NetworkSettings),
        3101 => Some(TrayIconMenuAction::TaskbarSettings),
        3110 => Some(TrayIconMenuAction::SoundSettings),
        3120 => Some(TrayIconMenuAction::PowerSettings),
        3130 => Some(TrayIconMenuAction::DateTimeSettings),
        _ => None,
    }
}

/// Shows the Windows 11-style right-click menu for a tray system icon at
/// physical screen coordinates `(screen_x, screen_y)`. The first item is the
/// icon-specific settings page followed by a separator and "任务栏设置".
/// Must be called from a background thread like
/// [`show_taskbar_context_menu`] because `TrackPopupMenuEx` runs a modal loop.
pub fn show_tray_icon_menu(
    kind: TrayIconKind,
    screen_x: i32,
    screen_y: i32,
) -> Option<TrayIconMenuAction> {
    let (primary_label, primary_id) = match kind {
        TrayIconKind::Network => (win_locale::tr("网络和 Internet 设置"), 3100),
        TrayIconKind::Volume => (win_locale::tr("声音设置"), 3110),
        TrayIconKind::Battery => (win_locale::tr("电源和电池"), 3120),
        TrayIconKind::Clock => (win_locale::tr("调整日期和时间"), 3130),
    };
    let owner_window = super::popup_owner::PopupMenuOwner::create(screen_x, screen_y)?;
    let owner = owner_window.hwnd();
    unsafe { super::popup_owner::enable_dark_native_menus(owner) };
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    let make_wide =
        |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let primary = make_wide(primary_label);
    let taskbar_settings = make_wide(win_locale::tr("任务栏设置"));
    unsafe {
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            primary_id as usize,
            PCWSTR(primary.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3101, PCWSTR(taskbar_settings.as_ptr()));
        let command = super::popup_owner::track_popup_menu_following_right_click(
            menu,
            TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0 | TPM_NONOTIFY.0,
            screen_x,
            screen_y,
            owner,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        tray_icon_menu_action_for_command(command)
    }
}

fn desktop_old_proc_table() -> &'static Mutex<HashMap<isize, isize>> {
    static TABLE: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Subclass for shell desktop windows: a native Windows desktop never rises
/// above application windows when the user clicks it. GPUI uses an ordinary
/// top-level window, and default activation would bring it to the top of the
/// Z-order, covering the foreground app (users perceive that as "the app was
/// minimized"). Intercept `WM_WINDOWPOSCHANGING` and redirect every attempted
/// Z-order change to `HWND_BOTTOM`, which keeps focus/keyboard behavior intact
/// while pinning the desktop to the back like the real shell.
unsafe extern "system" fn desktop_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGING && lparam.0 != 0 {
        let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
        let flags = pos.flags.0;
        if (flags & SWP_NOZORDER.0) == 0 {
            pos.hwndInsertAfter = HWND_BOTTOM;
        }
    }
    // Drop bookkeeping on destruction so a later window that reuses the same
    // HWND value is subclassed again instead of being mistaken for a live
    // entry (which would leave its Z-order unpinned).
    let old = if msg == WM_NCDESTROY {
        desktop_old_proc_table()
            .lock()
            .ok()
            .and_then(|mut table| table.remove(&(hwnd.0 as isize)))
            .unwrap_or(0)
    } else {
        desktop_old_proc_table()
            .lock()
            .ok()
            .and_then(|table| table.get(&(hwnd.0 as isize)).copied())
            .unwrap_or(0)
    };
    if old != 0 {
        let proc: WNDPROC = unsafe { std::mem::transmute(old) };
        unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

/// Idempotently installs the always-at-bottom subclass on a shell desktop
/// window. Returns true when the window is subclassed (now or previously).
pub fn pin_shell_desktop_to_bottom(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let Ok(mut table) = desktop_old_proc_table().lock() else {
        return false;
    };
    if table.contains_key(&hwnd) {
        return true;
    }
    let proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
        desktop_subclass_proc;
    let old = unsafe {
        SetWindowLongPtrW(
            HWND(hwnd as *mut std::ffi::c_void),
            GWLP_WNDPROC,
            proc as usize as isize,
        )
    };
    if old == 0 {
        return false;
    }
    table.insert(hwnd, old);
    true
}

/// Arranges all shell host windows: every monitor's desktop is non-topmost at
/// the bottom of the Z-order and every monitor's taskbar is topmost. Returns
/// the primary monitor's `(desktop, taskbar)` only once every monitor's pair
/// has been created.
pub fn arrange_shell_host_windows() -> Option<HostShellWindows> {
    let monitors = enumerate_monitors();
    let primary = monitors
        .iter()
        .find(|monitor| monitor.primary)
        .map(|monitor| monitor.rect)
        .unwrap_or_else(primary_screen_rect);
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    let mut origins: Vec<(i32, i32)> = Vec::new();
    for monitor in &monitors {
        let origin = (monitor.rect.left, monitor.rect.top);
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    let mut all_found = !origins.is_empty();
    let mut primary_pair: Option<(isize, isize)> = None;
    let mut any_pair: Option<(isize, isize)> = None;
    for origin in &origins {
        let desktop_title = format!("WinShellDesktop:{}:{}", origin.0, origin.1);
        let taskbar_title = format!("WinShellTaskbar:{}:{}", origin.0, origin.1);
        let desktop = find_own_window_by_title(&desktop_title);
        let taskbar = find_own_window_by_title(&taskbar_title);
        if desktop.is_none() || taskbar.is_none() {
            all_found = false;
        }
        if let Some(desktop_hwnd) = desktop {
            let _ = pin_shell_desktop_to_bottom(desktop_hwnd);
            let handle = hwnd_from(desktop_hwnd);
            unsafe {
                let _ = SetWindowPos(handle, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
                let _ = SetWindowPos(handle, Some(HWND_BOTTOM), 0, 0, 0, 0, flags);
            }
        }
        if let Some(taskbar_hwnd) = taskbar {
            let handle = hwnd_from(taskbar_hwnd);
            unsafe {
                let _ = SetWindowPos(handle, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            }
        }
        if let (Some(desktop), Some(taskbar)) = (desktop, taskbar) {
            any_pair.get_or_insert((desktop, taskbar));
            if *origin == (primary.left, primary.top) {
                primary_pair = Some((desktop, taskbar));
            }
        }
    }
    if !all_found {
        return None;
    }
    let pair = primary_pair.or(any_pair).or_else(|| {
        let desktop_title = format!("WinShellDesktop:{}:{}", primary.left, primary.top);
        let taskbar_title = format!("WinShellTaskbar:{}:{}", primary.left, primary.top);
        Some((
            find_own_window_by_title(&desktop_title)?,
            find_own_window_by_title(&taskbar_title)?,
        ))
    })?;
    Some(HostShellWindows {
        desktop: pair.0,
        taskbar: pair.1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_menu_command_mapping_is_bounded() {
        assert_eq!(
            taskbar_menu_action_for_command(1000),
            Some(TaskbarPinnedMenuAction::ActivateWindow(0))
        );
        assert_eq!(
            taskbar_menu_action_for_command(1007),
            Some(TaskbarPinnedMenuAction::ActivateWindow(7))
        );
        assert_eq!(
            taskbar_menu_action_for_command(2000),
            Some(TaskbarPinnedMenuAction::NewWindow)
        );
        assert_eq!(
            taskbar_menu_action_for_command(2001),
            Some(TaskbarPinnedMenuAction::Unpin)
        );
        // Out-of-range window ids, the separator, and cancel (0) are ignored.
        assert_eq!(taskbar_menu_action_for_command(1008), None);
        assert_eq!(
            taskbar_menu_action_for_command(2002),
            Some(TaskbarPinnedMenuAction::CloseWindow)
        );
        assert_eq!(taskbar_menu_action_for_command(2003), None);
        assert_eq!(taskbar_menu_action_for_command(0), None);

        assert_eq!(
            taskbar_window_menu_action_for_command(1003),
            Some(TaskbarWindowMenuAction::ActivateWindow(3))
        );
        assert_eq!(
            taskbar_window_menu_action_for_command(2002),
            Some(TaskbarWindowMenuAction::PinToTaskbar)
        );
        assert_eq!(
            taskbar_window_menu_action_for_command(2003),
            Some(TaskbarWindowMenuAction::CloseWindow)
        );
        assert_eq!(taskbar_window_menu_action_for_command(1008), None);
        assert_eq!(taskbar_window_menu_action_for_command(2000), None);
        assert_eq!(taskbar_window_menu_action_for_command(2001), None);
        assert_eq!(taskbar_window_menu_action_for_command(0), None);

        assert_eq!(
            taskbar_context_menu_action_for_command(3000),
            Some(TaskbarContextMenuAction::TaskManager)
        );
        assert_eq!(
            taskbar_context_menu_action_for_command(3001),
            Some(TaskbarContextMenuAction::TaskbarSettings)
        );
        assert_eq!(taskbar_context_menu_action_for_command(0), None);
        assert_eq!(taskbar_context_menu_action_for_command(2000), None);

        assert_eq!(
            tray_icon_menu_action_for_command(3100),
            Some(TrayIconMenuAction::NetworkSettings)
        );
        assert_eq!(
            tray_icon_menu_action_for_command(3110),
            Some(TrayIconMenuAction::SoundSettings)
        );
        assert_eq!(
            tray_icon_menu_action_for_command(3120),
            Some(TrayIconMenuAction::PowerSettings)
        );
        assert_eq!(
            tray_icon_menu_action_for_command(3130),
            Some(TrayIconMenuAction::DateTimeSettings)
        );
        assert_eq!(
            tray_icon_menu_action_for_command(3101),
            Some(TrayIconMenuAction::TaskbarSettings)
        );
        assert_eq!(tray_icon_menu_action_for_command(0), None);
    }

    fn base_filter() -> WindowFilter {
        WindowFilter {
            visible: true,
            owned: false,
            tool_window: false,
            no_activate: false,
            cloaked: false,
            class_name: "Notepad".to_string(),
            title: "无标题 - 记事本".to_string(),
            same_process: false,
            width: 800,
            height: 600,
        }
    }

    #[test]
    fn window_filter_matches_taskbar_rules() {
        assert!(should_list_window(&base_filter()));

        let mut f = base_filter();
        f.visible = false;
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.owned = true;
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.tool_window = true;
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.cloaked = true;
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.title = "  ".to_string();
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.class_name = "Shell_TrayWnd".to_string();
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.same_process = true;
        assert!(!should_list_window(&f));

        let mut f = base_filter();
        f.no_activate = true;
        assert!(!should_list_window(&f));
    }

    #[test]
    fn monitor_enumeration_covers_primary_and_virtual_desktop() {
        let monitors = enumerate_monitors();
        assert!(!monitors.is_empty());
        let primary = monitors
            .iter()
            .find(|monitor| monitor.primary)
            .expect("a primary monitor must be reported");
        assert!(primary.rect.width() >= 640 && primary.rect.height() >= 480);
        assert!(primary.dpi >= 48);
        let virtual_rect = virtual_screen_rect();
        for monitor in &monitors {
            assert!(monitor.work.width() > 0 && monitor.work.height() > 0);
            assert!(monitor.rect.left >= virtual_rect.left);
            assert!(monitor.rect.top >= virtual_rect.top);
            assert!(monitor.rect.right <= virtual_rect.right);
            assert!(monitor.rect.bottom <= virtual_rect.bottom);
        }
    }

    #[test]
    fn screen_and_work_area_are_plausible() {
        let screen = primary_screen_rect();
        let work = primary_work_area();
        assert!(screen.width() >= 640 && screen.height() >= 480);
        assert!(work.width() > 0 && work.height() > 0);
        assert!(work.width() <= screen.width() && work.height() <= screen.height());
    }

    #[test]
    fn local_clock_has_valid_calendar_fields() {
        let now = local_clock();
        assert!((2020..2100).contains(&now.year));
        assert!((1..=12).contains(&now.month));
        assert!((1..=31).contains(&now.day));
        assert!(now.hour < 24 && now.minute < 60 && now.second < 60);
    }

    #[test]
    fn auxiliary_window_helpers_validate_inputs() {
        assert_eq!(set_own_window_visible(0, true), Err(87));
        assert!(!is_own_window_visible(0));
        assert!(find_own_window_by_size(100_000, 100_001, 100_000, 100_001).is_none());
    }

    #[test]
    fn shell_window_enumeration_runs_without_panicking() {
        // Must be safe to call in any session (may return zero windows in a
        // hidden desktop); verifies COM-free Win32 plumbing.
        let windows = enumerate_shell_windows();
        for window in &windows {
            assert_ne!(window.hwnd, 0);
            assert_ne!(window.pid, std::process::id());
            assert!(!window.title.trim().is_empty());
        }
    }

    #[test]
    fn fullscreen_client_rect_must_cover_monitor() {
        let monitor = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(client_covers_monitor(monitor, monitor, 2));
        assert!(client_covers_monitor(
            ScreenRect {
                left: -1,
                top: -1,
                right: 1921,
                bottom: 1081,
            },
            monitor,
            2
        ));
        assert!(client_covers_monitor(
            ScreenRect {
                left: 1,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            monitor,
            2
        ));
        // A standard maximized window leaves the 48 px taskbar strip exposed.
        assert!(!client_covers_monitor(
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1032,
            },
            monitor,
            2
        ));
        assert!(!client_covers_monitor(
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            ScreenRect {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1080,
            },
            2
        ));
    }

    #[test]
    fn fullscreen_style_accepts_borderless_and_rejects_maximized_or_layered() {
        let popup = WS_POPUP.0;
        assert!(window_style_allows_fullscreen(popup, 0, false));
        assert!(window_style_allows_fullscreen(
            popup | WS_CAPTION.0,
            0,
            false
        ));
        assert!(!window_style_allows_fullscreen(
            WS_CAPTION.0 | 0x0001,
            0,
            true
        ));
        assert!(!window_style_allows_fullscreen(WS_CAPTION.0, 0, false));
        assert!(!window_style_allows_fullscreen(
            popup,
            WS_EX_LAYERED.0,
            false
        ));
        assert!(!window_style_allows_fullscreen(
            popup,
            WS_EX_TRANSPARENT.0,
            false
        ));
        assert!(!window_style_allows_fullscreen(
            popup,
            WS_EX_TOOLWINDOW.0,
            false
        ));
        assert!(!window_style_allows_fullscreen(
            popup,
            WS_EX_NOACTIVATE.0,
            false
        ));
    }

    fn taskbar_window(exe: &str, title: &str) -> ShellWindow {
        ShellWindow {
            hwnd: 1,
            pid: 42,
            title: title.to_string(),
            class_name: "Zed::Window".to_string(),
            minimized: false,
            foreground: false,
            exe_path: Some(PathBuf::from(exe)),
            monitor: ScreenRect::default(),
        }
    }

    #[test]
    fn taskbar_group_key_separates_single_exe_gui_modes() {
        let exe = r"C:\Apps\WinShell\win-shell.exe";
        let files = taskbar_group_key(&taskbar_window(exe, "文件资源管理器"));
        let taskmgr = taskbar_group_key(&taskbar_window(exe, "任务管理器"));
        let settings = taskbar_group_key(&taskbar_window(exe, "设置"));
        let island = taskbar_group_key(&taskbar_window(exe, "WinShellIsland"));
        assert_ne!(files, taskmgr);
        assert_ne!(taskmgr, settings);
        assert_ne!(files, settings);
        assert_ne!(settings, island);
        assert_eq!(
            taskbar_group_key(&taskbar_window(exe, "任务管理器")),
            taskbar_group_key(&taskbar_window(exe, "任务管理器")),
            "two windows of the same mode stay grouped"
        );
        let notepad_a = taskbar_group_key(&taskbar_window(r"C:\Windows\notepad.exe", "a"));
        let notepad_b = taskbar_group_key(&taskbar_window(r"C:\Windows\notepad.exe", "b"));
        assert_eq!(notepad_a, notepad_b);
    }

    #[test]
    fn access_denied_hresult_is_detected() {
        assert!(is_access_denied(&windows::core::Error::from(
            ERROR_ACCESS_DENIED
        )));
    }

    #[test]
    fn close_shell_window_rejects_invalid_hwnd() {
        assert_eq!(close_shell_window(0), Err(87));
    }

    #[test]
    fn close_window_via_uia_closes_top_level_window() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        use windows::Win32::Foundation::HINSTANCE;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostQuitMessage,
            RegisterClassW, TranslateMessage, UnregisterClassW, WINDOW_EX_STYLE, WNDCLASSW,
            WS_OVERLAPPED,
        };

        const WM_DESTROY_MSG: u32 = 0x0002;

        unsafe extern "system" fn close_test_wndproc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            match msg {
                WM_CLOSE => {
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                WM_DESTROY_MSG => {
                    unsafe { PostQuitMessage(0) };
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }

        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let class_name = format!("WinShellCloseTest{}", std::process::id());
            let class_wide: Vec<u16> = class_name.encode_utf16().chain(Some(0)).collect();
            let class_ptr = PCWSTR(class_wide.as_ptr());
            let hinstance = GetModuleHandleW(None).expect("module handle");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(close_test_wndproc),
                hInstance: hinstance.into(),
                lpszClassName: class_ptr,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_ptr,
                w!("WinShellCloseTest"),
                WS_OVERLAPPED,
                0,
                0,
                200,
                150,
                None,
                None,
                Some(HINSTANCE(hinstance.0)),
                None,
            )
            .expect("create test window");
            tx.send(hwnd.0 as isize).expect("send hwnd");
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            let _ = UnregisterClassW(class_ptr, Some(HINSTANCE(hinstance.0)));
        });

        let hwnd = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("window hwnd");
        assert!(unsafe { IsWindow(Some(hwnd_from(hwnd))) }.as_bool());
        assert_eq!(close_window_via_uia(hwnd), Ok(()));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && unsafe { IsWindow(Some(hwnd_from(hwnd))) }.as_bool() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !unsafe { IsWindow(Some(hwnd_from(hwnd))) }.as_bool(),
            "UIA WindowPattern.Close must destroy the window"
        );
        thread.join().expect("window thread exits");
    }

    #[test]
    fn single_exe_mode_args_round_trip_for_pinned_shortcuts() {
        for mode in ["files", "taskmgr", "settings", "island"] {
            let args = shell_mode_shortcut_arguments(mode).expect("known mode");
            assert_eq!(shell_mode_from_shortcut_arguments(args), Some(mode));
        }
        assert_eq!(shell_mode_from_shortcut_arguments(""), None);
        assert_eq!(shell_mode_from_shortcut_arguments("host"), None);
        assert_eq!(shell_mode_from_shortcut_arguments("--settings"), None);
    }
}
