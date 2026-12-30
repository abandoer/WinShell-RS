//! Guard for the system "Open With" chooser (`OpenWith.exe`).
//!
//! When a file has no registered default handler, `ShellExecuteExW` hands the
//! request to `OpenWith.exe`, which creates a top-level window with the class
//! name `Open With`.  That process can briefly create the window hidden at a
//! parking position (for example `(0, 1920)` on a dual-monitor desktop) before
//! centering it.  If it fails to finish that transition — or was launched
//! without a valid owner window — the chooser stays off-screen or hidden even
//! though its process exists.
//!
//! This module supplies two complementary safeguards:
//! 1. The caller passes the foreground window of this process as the shell
//!    execute owner, matching what Explorer does, so the chooser knows which
//!    monitor it belongs to.
//! 2. A short-lived background watcher tracks newly created `Open With`
//!    windows (through `EnumWindows`, the foreground window, and per-thread
//!    `GetGUIThreadInfo`, since current Windows 11 builds may keep the chooser
//!    outside the normal desktop z-order chain), and repositions/shows one if
//!    it is visible but not reachable on any monitor, or if it remains hidden
//!    at an off-screen position for longer than the normal startup transition.

use std::collections::HashMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GUITHREADINFO, GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowRect, HWND_TOP, IsWindow, IsWindowVisible, SW_SHOWNORMAL, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow,
};
use windows::core::BOOL;

use crate::shell_windows::MonitorInfo;

fn wide_str(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

const OPEN_WITH_CLASS: &str = "Open With";
/// A hidden parking position is part of the normal OpenWith startup on slow
/// machines (observed up to roughly two seconds), so only force-show after
/// this grace period.
const HIDDEN_OFFSCREEN_GRACE: Duration = Duration::from_millis(3000);
/// Normal file associations never start `OpenWith.exe`; stop watching after
/// this grace period when no `OpenWith.exe` process exists so ordinary opens
/// do not leave a background guard running for the full watch window.
const NO_OPENWITH_GIVE_UP: Duration = Duration::from_secs(4);
const WATCH_TOTAL: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
const IDLE_AFTER_WINDOW_CLOSED: Duration = Duration::from_millis(1200);
const RETRY_INTERVAL: Duration = Duration::from_millis(600);
const MAX_CORRECTIONS_PER_WINDOW: u32 = 3;

/// A screen rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RectI {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl RectI {
    fn from_win32(rect: RECT) -> Self {
        Self {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }

    fn width(self) -> i32 {
        (self.right - self.left).max(0)
    }

    fn height(self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    fn intersection_area(self, other: Self) -> i64 {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        let w = (right - left).max(0) as i64;
        let h = (bottom - top).max(0) as i64;
        w * h
    }
}

fn hwnd_from_isize(value: isize) -> HWND {
    HWND(value as *mut c_void)
}

fn hwnd_to_isize(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

fn is_open_with_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    len > 0 && String::from_utf16_lossy(&buf[..len as usize]).eq_ignore_ascii_case(OPEN_WITH_CLASS)
}

/// The foreground window when it belongs to this process; otherwise `None`.
///
/// Only our own window is passed as the shell owner so we never reparent or
/// center dialogs relative to an unrelated application.
pub fn local_foreground_owner() -> Option<isize> {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() || !unsafe { IsWindow(Some(fg)).as_bool() } {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, Some(&mut pid));
    }
    (pid == std::process::id()).then_some(hwnd_to_isize(fg))
}

/// Snapshot of the currently existing `Open With` windows, captured before
/// `ShellExecuteExW` so the watcher only considers windows created by the
/// launch that follows.
pub struct OpenWithSnapshot {
    hwnds: Vec<isize>,
}

pub fn snapshot_for_launch() -> OpenWithSnapshot {
    OpenWithSnapshot {
        hwnds: collect_open_with_windows(),
    }
}

fn open_with_process_ids() -> Vec<u32> {
    let mut pids = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return pids;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case("OpenWith.exe") && entry.th32ProcessID != 0 {
                pids.push(entry.th32ProcessID);
            }
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    pids
}

fn open_with_thread_ids(pids: &[u32]) -> Vec<u32> {
    let mut tids = Vec::new();
    if pids.is_empty() {
        return tids;
    }
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return tids;
        };
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut ok = Thread32First(snapshot, &mut entry).is_ok();
        while ok {
            if entry.th32OwnerProcessID != 0
                && pids.contains(&entry.th32OwnerProcessID)
                && entry.th32ThreadID != 0
            {
                tids.push(entry.th32ThreadID);
            }
            ok = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    tids
}

/// Collects `Open With` windows of running `OpenWith.exe` processes through
/// `GetGUIThreadInfo`.
///
/// On current Windows 11 builds the chooser window is not always present in
/// the desktop z-order chain returned by `EnumWindows` (it is still visible
/// and can be `GetForegroundWindow`), so the GUI thread state is the reliable
/// way to locate both its visible and hidden parking states.
fn open_with_gui_windows() -> Vec<isize> {
    let pids = open_with_process_ids();
    let tids = open_with_thread_ids(&pids);
    let mut windows = Vec::new();
    for tid in tids {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(tid, &mut info) }.is_ok() {
            for hwnd in [
                info.hwndActive,
                info.hwndFocus,
                info.hwndCapture,
                info.hwndMenuOwner,
                info.hwndMoveSize,
                info.hwndCaret,
            ] {
                if is_open_with_window(hwnd) {
                    windows.push(hwnd_to_isize(hwnd));
                }
            }
        }
    }
    windows
}

fn collect_open_with_windows() -> Vec<isize> {
    let mut windows: Vec<isize> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_open_with_window),
            LPARAM(&mut windows as *mut Vec<isize> as isize),
        );
    }
    windows.extend(open_with_gui_windows());
    let fg = unsafe { GetForegroundWindow() };
    if is_open_with_window(fg) {
        windows.push(hwnd_to_isize(fg));
    }
    windows.sort_unstable();
    windows.dedup();
    windows
}

unsafe extern "system" fn enum_open_with_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let windows = &mut *(lparam.0 as *mut Vec<isize>);
        if is_open_with_window(hwnd) {
            windows.push(hwnd_to_isize(hwnd));
        }
    }
    BOOL(1)
}

/// Starts a bounded watcher for a newly launched `Open With` chooser.
///
/// `before` must be the result of [`snapshot_for_launch`] captured before
/// `ShellExecuteExW` was invoked.  `owner` is the HWND passed to the shell
/// execute call, used to pick the monitor the chooser should appear on.
pub fn watch_new_open_with(before: OpenWithSnapshot, owner: Option<isize>) {
    let _ = std::thread::Builder::new()
        .name("open-with-guard".into())
        .spawn(move || watch_loop(before.hwnds, owner));
}

fn watch_loop(before: Vec<isize>, owner: Option<isize>) {
    let started = Instant::now();
    let mut hidden_since: HashMap<isize, Instant> = HashMap::new();
    let mut corrections: HashMap<isize, (Instant, u32)> = HashMap::new();
    let mut saw_any = false;
    let mut gone_since: Option<Instant> = None;
    // On current Windows 11 builds the chooser can drop out of both EnumWindows
    // and the GUI thread's active/focus fields once it is moved off-screen or
    // hidden.  Remember validated handles while they remain valid windows so
    // the correction / hidden grace period keeps working in that state.
    let mut known_windows: Vec<isize> = Vec::new();

    while started.elapsed() < WATCH_TOTAL {
        if !saw_any
            && known_windows.is_empty()
            && started.elapsed() >= NO_OPENWITH_GIVE_UP
            && open_with_process_ids().is_empty()
        {
            break;
        }
        let mut current: Vec<isize> = collect_open_with_windows();
        for known in &known_windows {
            if !current.contains(known) {
                let hwnd = hwnd_from_isize(*known);
                if unsafe { IsWindow(Some(hwnd)).as_bool() } && is_open_with_window(hwnd) {
                    current.push(*known);
                }
            }
        }
        current.retain(|hwnd| !before.contains(hwnd));

        if current.is_empty() {
            if saw_any {
                let since = *gone_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= IDLE_AFTER_WINDOW_CLOSED {
                    break;
                }
            }
            std::thread::sleep(POLL_INTERVAL);
            continue;
        }

        saw_any = true;
        gone_since = None;
        let now = Instant::now();
        let monitors = crate::shell_windows::enumerate_monitors();
        let monitor_rects: Vec<RectI> = monitors
            .iter()
            .map(|m| RectI {
                left: m.rect.left,
                top: m.rect.top,
                right: m.rect.right,
                bottom: m.rect.bottom,
            })
            .collect();

        current.sort_unstable();
        current.dedup();
        let open_with_pids = open_with_process_ids();
        let mut alive_known: Vec<isize> = Vec::new();
        for &hwnd_value in &current {
            let hwnd = hwnd_from_isize(hwnd_value);
            if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
                continue;
            }
            // Only ever touch windows owned by the system OpenWith.exe process,
            // never an unrelated window that happens to share the class name.
            let mut pid = 0u32;
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                    hwnd,
                    Some(&mut pid),
                );
            }
            if !open_with_pids.contains(&pid) {
                continue;
            }
            alive_known.push(hwnd_value);
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
                continue;
            }
            let window_rect = RectI::from_win32(rect);
            if window_rect.width() <= 0 || window_rect.height() <= 0 {
                continue;
            }
            let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
            let accessible = rect_is_accessible_on_monitors(window_rect, &monitor_rects);

            if visible {
                hidden_since.remove(&hwnd_value);
                if !accessible
                    && correction_allowed(&corrections, hwnd_value, now)
                    && reposition_and_show(hwnd, window_rect, owner, &monitors)
                {
                    record_correction(&mut corrections, hwnd_value, now);
                }
            } else {
                let since = *hidden_since.entry(hwnd_value).or_insert(now);
                if since.elapsed() >= HIDDEN_OFFSCREEN_GRACE
                    && !accessible
                    && correction_allowed(&corrections, hwnd_value, now)
                    && reposition_and_show(hwnd, window_rect, owner, &monitors)
                {
                    record_correction(&mut corrections, hwnd_value, now);
                }
            }
        }
        known_windows = alive_known;

        std::thread::sleep(POLL_INTERVAL);
    }
}

fn correction_allowed(
    corrections: &HashMap<isize, (Instant, u32)>,
    hwnd: isize,
    now: Instant,
) -> bool {
    match corrections.get(&hwnd) {
        None => true,
        Some((last, count)) => {
            *count < MAX_CORRECTIONS_PER_WINDOW && now.duration_since(*last) >= RETRY_INTERVAL
        }
    }
}

fn record_correction(corrections: &mut HashMap<isize, (Instant, u32)>, hwnd: isize, now: Instant) {
    let entry = corrections.entry(hwnd).or_insert((now, 0));
    entry.0 = now;
    entry.1 = entry.1.saturating_add(1);
}

/// A window is reachable when most of it (at least 85% of its area) is inside
/// one monitor. A top-left parking offset can still leave a 240x120 clickable
/// patch visible while the dialog is mostly off-screen; ratio-based checking
/// catches that case.
fn rect_is_accessible_on_monitors(rect: RectI, monitors: &[RectI]) -> bool {
    let width = rect.width() as i64;
    let height = rect.height() as i64;
    if width <= 0 || height <= 0 {
        return false;
    }
    let area = width * height;
    monitors.iter().any(|monitor| {
        let left = rect.left.max(monitor.left);
        let top = rect.top.max(monitor.top);
        let right = rect.right.min(monitor.right);
        let bottom = rect.bottom.min(monitor.bottom);
        let visible_w = (right - left).max(0) as i64;
        let visible_h = (bottom - top).max(0) as i64;
        visible_w * visible_h * 100 >= area * 85
    })
}

fn pick_target_monitor_at(
    owner_rect: Option<RectI>,
    cursor: Option<(i32, i32)>,
    monitors: &[MonitorInfo],
) -> Option<&MonitorInfo> {
    if let Some(owner_rect) = owner_rect
        && let Some((monitor, area)) = monitors
            .iter()
            .map(|m| {
                let r = RectI {
                    left: m.rect.left,
                    top: m.rect.top,
                    right: m.rect.right,
                    bottom: m.rect.bottom,
                };
                (m, owner_rect.intersection_area(r))
            })
            .max_by_key(|(_, area)| *area)
        && area > 0
    {
        return Some(monitor);
    }
    if let Some((x, y)) = cursor
        && let Some(monitor) = monitors
            .iter()
            .find(|m| x >= m.rect.left && x < m.rect.right && y >= m.rect.top && y < m.rect.bottom)
    {
        return Some(monitor);
    }
    monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| monitors.first())
}

fn pick_target_monitor(
    owner_rect: Option<RectI>,
    monitors: &[MonitorInfo],
) -> Option<&MonitorInfo> {
    let mut point = POINT::default();
    let cursor = unsafe { GetCursorPos(&mut point) }
        .ok()
        .map(|_| (point.x, point.y));
    pick_target_monitor_at(owner_rect, cursor, monitors)
}

fn axis_center(
    monitor_start: i32,
    monitor_len: i32,
    work_start: i32,
    work_len: i32,
    size: i32,
) -> i32 {
    let centered = monitor_start + (monitor_len - size) / 2;
    if size >= work_len {
        return work_start;
    }
    let work_end = work_start + work_len - size;
    centered.clamp(work_start, work_end)
}

/// Computes the top-left position that centers the window on its target
/// monitor (matching OpenWith's normal centered placement) while keeping it
/// inside that monitor's work area when possible.
fn centered_on_monitor(window_rect: RectI, monitor: &MonitorInfo) -> (i32, i32) {
    let x = axis_center(
        monitor.rect.left,
        monitor.rect.right - monitor.rect.left,
        monitor.work.left,
        monitor.work.right - monitor.work.left,
        window_rect.width(),
    );
    let y = axis_center(
        monitor.rect.top,
        monitor.rect.bottom - monitor.rect.top,
        monitor.work.top,
        monitor.work.bottom - monitor.work.top,
        window_rect.height(),
    );
    (x, y)
}

fn reposition_and_show(
    hwnd: HWND,
    window_rect: RectI,
    owner: Option<isize>,
    monitors: &[MonitorInfo],
) -> bool {
    let owner_rect = owner.and_then(|value| {
        let hwnd = hwnd_from_isize(value);
        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect) }
            .ok()
            .map(|_| RectI::from_win32(rect))
            .filter(|r| r.width() > 0 && r.height() > 0)
    });
    let Some(monitor) = pick_target_monitor(owner_rect, monitors) else {
        return false;
    };
    let (x, y) = centered_on_monitor(window_rect, monitor);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let placed = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_SHOWWINDOW,
        )
        .is_ok();
        if placed {
            let _ = SetForegroundWindow(hwnd);
        }
        placed
    }
}

/// One application row shown in the WinShell Open With chooser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppChoice {
    pub ui_name: String,
    /// `IAssocHandler::GetName()` for shell handlers, or an executable path for
    /// the `shell:AppsFolder` fallback list.
    pub handler_id: String,
    pub icon_source: String,
    pub icon_index: i32,
    pub kind: AppChoiceKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppChoiceKind {
    AssocHandler,
    Executable,
}

/// Builds an executable chooser entry for a user-selected `.exe` path.
///
/// Used by the picker's “选择其他应用…” action so users are not limited to
/// applications already registered for the file extension.
pub fn choice_from_executable(path: &std::path::Path) -> Option<AppChoice> {
    if !path.is_file() {
        return None;
    }
    let handler_id = path.to_string_lossy().trim().to_string();
    if handler_id.is_empty() {
        return None;
    }
    let ui_name = crate::file_description(&handler_id)
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::trim)
                .filter(|stem| !stem.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| friendly_fallback_name(&handler_id))
        });
    Some(AppChoice {
        ui_name,
        handler_id: handler_id.clone(),
        icon_source: handler_id,
        icon_index: 0,
        kind: AppChoiceKind::Executable,
    })
}

/// Opens the standard Windows file picker owned by `owner` to let the user
/// choose an arbitrary executable. Returns `None` when cancelled or when the
/// selected path is not a usable file.
pub fn pick_executable_choice(owner: isize) -> Option<AppChoice> {
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    let mut buffer = vec![0u16; 32768];
    let filter_text = format!(
        "{}\0*.exe\0{}\0*.*\0\0",
        win_locale::tr("应用程序 (*.exe)"),
        win_locale::tr("所有文件 (*.*)")
    );
    let filter: Vec<u16> = filter_text.encode_utf16().collect();
    let title: Vec<u16> = win_locale::tr("选择其他应用")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as *mut c_void),
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: windows::core::PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn).as_bool() } {
        return None;
    }
    let len = buffer.iter().position(|unit| *unit == 0).unwrap_or(0);
    if len == 0 {
        return None;
    }
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
    choice_from_executable(&path)
}

fn extension_key(path: &std::path::Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{}", ext.trim().to_ascii_lowercase()))
        .filter(|ext| ext.len() > 1)
        .unwrap_or_else(|| "*".to_string())
}

fn friendly_fallback_name(handler_id: &str) -> String {
    let trimmed = handler_id.trim_matches('"');
    let stem = std::path::Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .or_else(|| {
            std::path::Path::new(trimmed)
                .file_name()
                .and_then(|s| s.to_str())
        })
        .unwrap_or(trimmed);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => win_locale::tr("应用").to_string(),
    }
}

fn looks_like_path_name(name: &str) -> bool {
    let trimmed = name.trim().trim_matches('"');
    trimmed.contains('\\')
        || trimmed.contains('/')
        || trimmed.to_ascii_lowercase().ends_with(".exe")
}

/// Shell handlers normally return a friendly UI name, but the `shell:AppsFolder`
/// fallback on Windows 10 / Server 2022 returns the executable path for
/// unpackaged apps. Prefer the exe's FileDescription and finally its stem so
/// the picker never displays a raw path as the app name.
fn friendly_app_name(raw_name: &str, executable_or_id: &str) -> String {
    let raw = raw_name.trim();
    if !raw.is_empty() && !looks_like_path_name(raw) {
        return raw.to_string();
    }
    let candidate = executable_or_id.trim().trim_matches('"');
    crate::file_description(candidate)
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty() && !looks_like_path_name(name))
        .unwrap_or_else(|| friendly_fallback_name(candidate))
}

fn query_assoc_command(ext: &str) -> Option<String> {
    use windows::Win32::UI::Shell::{ASSOCF_NOTRUNCATE, ASSOCSTR_COMMAND, AssocQueryStringW};
    let ext_w = wide_str(ext);
    let mut len = 1024u32;
    let mut buf = vec![0u16; len as usize];
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE,
            ASSOCSTR_COMMAND,
            windows::core::PCWSTR(ext_w.as_ptr()),
            windows::core::PCWSTR::null(),
            Some(windows::core::PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if hr.is_ok() && len > 1 && buf[0] != 0 {
        let used = (len as usize).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..used]))
    } else {
        None
    }
}

/// True when the file has no registered default handler and should be routed
/// to the WinShell Open With picker instead of the system `OpenWith.exe`
/// chooser (which can show an empty application list when Explorer is not the
/// active shell).
pub fn needs_app_chooser(path: &std::path::Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let ext = extension_key(path);
    // Shell-native targets have no AssocQueryString command (or are handled
    // directly by ShellExecute) and must keep the regular double-click path.
    if matches!(
        ext.as_str(),
        ".lnk" | ".url" | ".exe" | ".com" | ".bat" | ".cmd" | ".msi" | ".scr" | ".cpl" | ".ps1"
    ) {
        return false;
    }
    match query_assoc_command(&ext) {
        None => true,
        Some(command) => {
            let lower = command.to_ascii_lowercase();
            lower.contains("openwith.exe") || lower.trim().is_empty()
        }
    }
}

fn take_pwstr_owned(raw: windows::core::PWSTR) -> String {
    if raw.0.is_null() {
        return String::new();
    }
    let text = unsafe { raw.to_string().unwrap_or_default() };
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
    }
    text
}

/// Enumerates applications Windows itself offers for this file type via the
/// documented `SHAssocEnumHandlers` API. Falls back to `shell:AppsFolder`
/// executables on systems where the handler enumerator returns nothing.
pub fn list_app_choices(path: &std::path::Path) -> Vec<AppChoice> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{ASSOC_FILTER_NONE, IEnumAssocHandlers, SHAssocEnumHandlers};
    let ext = extension_key(path);
    let ext_w = wide_str(&ext);
    let mut choices: Vec<AppChoice> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    unsafe {
        let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result: windows::core::Result<Vec<AppChoice>> = (|| {
            let enumerator: IEnumAssocHandlers =
                SHAssocEnumHandlers(windows::core::PCWSTR(ext_w.as_ptr()), ASSOC_FILTER_NONE)?;
            let mut out = Vec::new();
            loop {
                let mut item = [None];
                if enumerator.Next(&mut item, None).is_err() {
                    break;
                }
                let Some(handler) = item[0].take() else {
                    break;
                };
                let handler_id = handler
                    .GetName()
                    .map(take_pwstr_owned)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if handler_id.is_empty() {
                    continue;
                }
                let mut ui_name = handler
                    .GetUIName()
                    .map(take_pwstr_owned)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if ui_name.is_empty() || looks_like_path_name(&ui_name) {
                    ui_name = friendly_app_name(&ui_name, &handler_id);
                }
                let mut icon_source = String::new();
                let mut icon_index = -1i32;
                let mut raw_icon: windows::core::PWSTR = windows::core::PWSTR::null();
                if handler
                    .GetIconLocation(&mut raw_icon, &mut icon_index)
                    .is_ok()
                {
                    icon_source = take_pwstr_owned(raw_icon);
                }
                if icon_source.trim().is_empty() {
                    icon_source = handler_id.clone();
                }
                out.push(AppChoice {
                    ui_name,
                    handler_id,
                    icon_source,
                    icon_index,
                    kind: AppChoiceKind::AssocHandler,
                });
            }
            Ok(out)
        })();
        if co.is_ok() {
            CoUninitialize();
        }
        if let Ok(found) = result {
            for choice in found {
                let key = choice.handler_id.to_ascii_lowercase();
                if seen.insert(key) {
                    choices.push(choice);
                }
            }
        }
    }
    if choices.is_empty() {
        for entry in crate::enumerate_apps_folder() {
            let target = entry.target.trim();
            if !target.to_ascii_lowercase().ends_with(".exe") {
                continue;
            }
            let exe = std::path::Path::new(target);
            if !exe.is_file() {
                continue;
            }
            let key = target.to_ascii_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let ui_name = friendly_app_name(&entry.name, target);
            choices.push(AppChoice {
                ui_name,
                handler_id: target.to_string(),
                icon_source: target.to_string(),
                icon_index: 0,
                kind: AppChoiceKind::Executable,
            });
        }
        choices.sort_by_key(|a| a.ui_name.to_lowercase());
    }
    choices
}

fn launch_executable_with_file(exe: &str, file: &std::path::Path) -> Result<(), u32> {
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = exe.trim().trim_matches('"');
    if exe.is_empty() {
        return Err(87);
    }
    let exe_w = wide_str(exe);
    let params = format!("\"{}\"", file.to_string_lossy());
    let params_w = wide_str(&params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpFile: windows::core::PCWSTR(exe_w.as_ptr()),
        lpParameters: windows::core::PCWSTR(params_w.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => {
            if !info.hProcess.is_invalid() {
                unsafe {
                    let _ = CloseHandle(info.hProcess);
                }
            }
            Ok(())
        }
        Err(err) => Err(err.code().0 as u32),
    }
}

/// Result of invoking a chooser entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvokeOutcome {
    /// Only meaningful when `always` was requested: whether Windows actually
    /// persisted the new default association. On Windows 11 most third-party
    /// `MakeDefault` calls are silently ignored, so callers should tell the
    /// user when this is `false`.
    pub default_applied: bool,
}

/// Invokes the selected application for `path` through its shell handler
/// (`IAssocHandler::Invoke`). With `always == true`, calls `MakeDefault` first
/// as a best-effort default association request and verifies whether Windows
/// accepted it.
pub fn invoke_app_choice(
    path: &std::path::Path,
    choice: &AppChoice,
    always: bool,
) -> Result<InvokeOutcome, u32> {
    if matches!(choice.kind, AppChoiceKind::Executable) {
        return launch_executable_with_file(&choice.handler_id, path).map(|()| InvokeOutcome {
            default_applied: false,
        });
    }
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IDataObject,
    };
    use windows::Win32::UI::Shell::{
        ASSOC_FILTER_NONE, BHID_DataObject, IEnumAssocHandlers, IShellItem, SHAssocEnumHandlers,
        SHCreateItemFromParsingName,
    };
    let ext = extension_key(path);
    let ext_w = wide_str(&ext);
    let file_w = wide_str(&path.to_string_lossy());
    let desc_w = wide_str(&choice.ui_name);
    unsafe {
        let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let invocation: windows::core::Result<bool> = (|| {
            let enumerator: IEnumAssocHandlers =
                SHAssocEnumHandlers(windows::core::PCWSTR(ext_w.as_ptr()), ASSOC_FILTER_NONE)?;
            let mut handler = None;
            loop {
                let mut item = [None];
                if enumerator.Next(&mut item, None).is_err() {
                    break;
                }
                let Some(candidate) = item[0].take() else {
                    break;
                };
                let name = candidate
                    .GetName()
                    .map(take_pwstr_owned)
                    .unwrap_or_default();
                if name.trim().eq_ignore_ascii_case(choice.handler_id.trim()) {
                    handler = Some(candidate);
                    break;
                }
            }
            let handler = handler.ok_or_else(|| {
                windows::core::Error::new(
                    windows::Win32::Foundation::E_FAIL,
                    "application handler not found",
                )
            })?;
            let mut default_applied = false;
            if always {
                // Best effort: modern Windows may route default changes through
                // its own trusted UI and ignore third-party MakeDefault calls.
                let _ = handler.MakeDefault(windows::core::PCWSTR(desc_w.as_ptr()));
                default_applied = match query_assoc_command(&ext) {
                    Some(command) => {
                        let lower = command.to_ascii_lowercase();
                        !lower.trim().is_empty() && !lower.contains("openwith.exe")
                    }
                    None => true,
                };
            }
            let item: IShellItem =
                SHCreateItemFromParsingName(windows::core::PCWSTR(file_w.as_ptr()), None)?;
            let data_object: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
            handler.Invoke(&data_object)?;
            Ok(default_applied)
        })();
        if co.is_ok() {
            CoUninitialize();
        }
        match invocation {
            Ok(default_applied) => Ok(InvokeOutcome { default_applied }),
            Err(err) => {
                let code = err.code().0 as u32;
                // Fallback for handlers whose COM Invoke failed: launch the
                // executable directly with the file as its first argument.
                let icon = choice.icon_source.trim().trim_matches('"');
                let icon_path = icon.split(',').next().unwrap_or(icon).trim();
                if std::path::Path::new(icon_path)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    && std::path::Path::new(icon_path).is_file()
                    && launch_executable_with_file(icon_path, path).is_ok()
                {
                    Ok(InvokeOutcome {
                        default_applied: false,
                    })
                } else {
                    Err(code)
                }
            }
        }
    }
}

fn find_win_files_launch() -> Option<(std::path::PathBuf, bool)> {
    let current = std::env::current_exe().ok()?;
    let name = current
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match name.as_deref() {
        Some("win-shell.exe") => return Some((current, true)),
        Some("win-files.exe") => return Some((current, false)),
        _ => {}
    }
    let dir = current.parent()?;
    let multi = dir.join(crate::WIN_SHELL_EXE);
    if multi.is_file() {
        return Some((multi, true));
    }
    let sibling = dir.join("win-files.exe");
    sibling.is_file().then_some((sibling, false))
}

/// Opens the WinShell Open With picker process for an unassociated file.
pub fn launch_app_chooser(path: &std::path::Path) -> Result<(), u32> {
    let (files, needs_mode) = find_win_files_launch().ok_or(2u32)?;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = std::process::Command::new(&files);
    if needs_mode {
        command.arg("files");
    }
    command
        .arg("--open-with")
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|err| err.raw_os_error().unwrap_or(2) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell_windows::ScreenRect;

    fn monitor(left: i32, top: i32, right: i32, bottom: i32, primary: bool) -> MonitorInfo {
        MonitorInfo {
            rect: ScreenRect {
                left,
                top,
                right,
                bottom,
            },
            work: ScreenRect {
                left,
                top,
                right,
                bottom: bottom - 48,
            },
            primary,
            ..Default::default()
        }
    }

    #[test]
    fn offscreen_parking_rect_is_not_accessible() {
        let monitors = [
            RectI {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            RectI {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1080,
            },
        ];
        let parking = RectI {
            left: 0,
            top: 1920,
            right: 448,
            bottom: 2544,
        };
        assert!(!rect_is_accessible_on_monitors(parking, &monitors));

        let centered = RectI {
            left: 736,
            top: 228,
            right: 1184,
            bottom: 852,
        };
        assert!(rect_is_accessible_on_monitors(centered, &monitors));
    }

    #[test]
    fn tiny_visible_strip_is_not_accessible() {
        let monitors = [RectI {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }];
        // Only 100 px of the right edge stays on screen: title bar cannot be
        // grabbed and the content is unreadable.
        let mostly_offscreen = RectI {
            left: 1820,
            top: 200,
            right: 2268,
            bottom: 824,
        };
        assert!(!rect_is_accessible_on_monitors(mostly_offscreen, &monitors));
        // Top-left parking offset: 240x120+ still visible, but most of the
        // dialog is outside the screen.
        let top_left_offscreen = RectI {
            left: -200,
            top: -150,
            right: 248,
            bottom: 474,
        };
        assert!(!rect_is_accessible_on_monitors(
            top_left_offscreen,
            &monitors
        ));
    }

    #[test]
    fn centers_on_owner_monitor_and_matches_native_placement() {
        let monitors = [
            monitor(0, 0, 1920, 1080, true),
            monitor(1920, 0, 3840, 1080, false),
        ];
        let dialog = RectI {
            left: 0,
            top: 1920,
            right: 448,
            bottom: 2544,
        };
        let owner_on_secondary = Some(RectI {
            left: 2500,
            top: 100,
            right: 3700,
            bottom: 900,
        });
        let target = pick_target_monitor_at(owner_on_secondary, None, &monitors).unwrap();
        assert_eq!(centered_on_monitor(dialog, target), (2656, 228));

        let target = pick_target_monitor_at(None, None, &monitors).unwrap();
        assert_eq!(centered_on_monitor(dialog, target), (736, 228));

        // Context-menu launches use a hidden popup owner; when its rect is
        // unusable the monitor under the cursor (where the menu was opened)
        // must win over the primary monitor.
        let target = pick_target_monitor_at(None, Some((3000, 400)), &monitors).unwrap();
        assert_eq!(centered_on_monitor(dialog, target), (2656, 228));
    }

    #[test]
    fn missing_association_is_detected_and_lists_unique_nonempty_choices() {
        let dir = std::env::temp_dir();
        let probe = dir.join(format!(
            "winshell-open-with-probe-{}.winshellprobe",
            std::process::id()
        ));
        let txt = dir.join(format!(
            "winshell-open-with-probe-{}.txt",
            std::process::id()
        ));
        let lnk = dir.join(format!(
            "winshell-open-with-probe-{}.lnk",
            std::process::id()
        ));
        let noext = dir.join(format!(
            "winshell-open-with-probe-noext-{}",
            std::process::id()
        ));
        std::fs::write(&probe, b"probe").unwrap();
        std::fs::write(&txt, b"probe").unwrap();
        std::fs::write(&lnk, b"probe").unwrap();
        std::fs::write(&noext, b"probe").unwrap();
        eprintln!(
            "assoc commands: .winshellprobe={:?} .txt={:?} .lnk={:?} *={:?} .exe={:?}",
            query_assoc_command(".winshellprobe"),
            query_assoc_command(".txt"),
            query_assoc_command(".lnk"),
            query_assoc_command("*"),
            query_assoc_command(".exe")
        );
        assert!(needs_app_chooser(&probe), "unknown extension needs chooser");
        assert!(!needs_app_chooser(&txt), ".txt should have default handler");
        assert!(!needs_app_chooser(&lnk), ".lnk is shell-native");
        eprintln!("noext needs chooser: {}", needs_app_chooser(&noext));
        let choices = list_app_choices(&probe);
        eprintln!("chooser choices for .winshellprobe: {choices:?}");
        let mut seen = std::collections::HashSet::new();
        for choice in &choices {
            assert!(!choice.ui_name.trim().is_empty());
            assert!(!choice.handler_id.trim().is_empty());
            assert!(seen.insert(choice.handler_id.to_ascii_lowercase()));
        }
        let _ = std::fs::remove_file(&probe);
        let _ = std::fs::remove_file(&txt);
        let _ = std::fs::remove_file(&lnk);
        let _ = std::fs::remove_file(&noext);
    }

    #[test]
    fn oversized_dialog_clamps_to_work_area_origin() {
        let m = monitor(0, 0, 1920, 1080, true);
        let huge = RectI {
            left: 0,
            top: 0,
            right: 2400,
            bottom: 1400,
        };
        assert_eq!(
            centered_on_monitor(huge, &m),
            (m.work.left.min(0), m.work.top)
        );
        let taller = RectI {
            left: 0,
            top: 0,
            right: 600,
            bottom: 1100,
        };
        let (x, y) = centered_on_monitor(taller, &m);
        assert_eq!(x, 660);
        assert_eq!(y, 0);
    }

    #[test]
    fn path_like_app_names_fall_back_to_friendly_name() {
        assert!(looks_like_path_name(r"C:\Windows\System32\mspaint.exe"));
        assert!(looks_like_path_name("\"C:/Tools/notepad.exe\""));
        assert!(!looks_like_path_name("画图"));
        assert_eq!(
            friendly_app_name("画图", r"C:\Windows\System32\mspaint.exe"),
            "画图"
        );
        assert_eq!(
            friendly_app_name(r"C:\Missing\MyTool.exe", r"C:\Missing\MyTool.exe"),
            "MyTool"
        );
    }

    #[test]
    fn builds_custom_executable_choice_from_selected_file() {
        let dir = std::env::temp_dir();
        let exe = dir.join(format!("winshell-custom-app-{}.exe", std::process::id()));
        std::fs::write(&exe, b"not a real executable").unwrap();
        let choice = choice_from_executable(&exe).expect("existing file becomes a choice");
        assert_eq!(choice.kind, AppChoiceKind::Executable);
        assert_eq!(choice.handler_id, exe.to_string_lossy());
        assert_eq!(choice.icon_source, exe.to_string_lossy());
        assert!(!choice.ui_name.trim().is_empty());
        let _ = std::fs::remove_file(&exe);
        assert!(choice_from_executable(&exe).is_none());
    }
}
