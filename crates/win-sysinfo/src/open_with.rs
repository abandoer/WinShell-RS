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

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetWindowRect, HWND_TOP, IsWindow, IsWindowVisible, SW_SHOWNORMAL, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowPos, ShowWindow,
};
use windows::core::BOOL;

use crate::shell_windows::MonitorInfo;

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
/// center the system dialog relative to an unrelated application.
pub(crate) fn local_foreground_owner() -> Option<isize> {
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
pub(crate) struct OpenWithSnapshot {
    hwnds: Vec<isize>,
}

pub(crate) fn snapshot_for_launch() -> OpenWithSnapshot {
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
pub(crate) fn watch_new_open_with(before: OpenWithSnapshot, owner: Option<isize>) {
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

/// A window is reachable when enough of it intersects at least one monitor:
/// at least 240 px wide (or its full width when narrower) and 120 px tall (or
/// its full height when shorter), so both the title bar and content are
/// visible and clickable.
fn rect_is_accessible_on_monitors(rect: RectI, monitors: &[RectI]) -> bool {
    let width = rect.width();
    let height = rect.height();
    if width <= 0 || height <= 0 {
        return false;
    }
    let need_w = width.min(240) as i64;
    let need_h = height.min(120) as i64;
    monitors.iter().any(|monitor| {
        let left = rect.left.max(monitor.left);
        let top = rect.top.max(monitor.top);
        let right = rect.right.min(monitor.right);
        let bottom = rect.bottom.min(monitor.bottom);
        let visible_w = (right - left).max(0) as i64;
        let visible_h = (bottom - top).max(0) as i64;
        visible_w >= need_w && visible_h >= need_h
    })
}

fn pick_target_monitor(
    owner_rect: Option<RectI>,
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
    monitors
        .iter()
        .find(|m| m.primary)
        .or_else(|| monitors.first())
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
        let target = pick_target_monitor(owner_on_secondary, &monitors).unwrap();
        assert_eq!(centered_on_monitor(dialog, target), (2656, 228));

        let target = pick_target_monitor(None, &monitors).unwrap();
        assert_eq!(centered_on_monitor(dialog, target), (736, 228));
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
}
