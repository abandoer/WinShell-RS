//! Taskbar-anchored minimize/restore animation.
//!
//! Windows' DWM minimize transition derives its destination from Explorer's
//! taskbar button. With WinShell's own taskbar those buttons do not exist, so
//! DWM shrinks windows toward a default corner and leaves an unexplained dark
//! box at the bottom-right. This module suppresses the per-window DWM
//! transition and plays a taskbar-anchored snapshot animation instead:
//!
//! * minimize captures the window's on-screen content, minimizes instantly,
//!   then shrinks/fades the snapshot from the window rectangle into the exact
//!   clicked taskbar button rectangle;
//! * restore plays the cached snapshot from that button rectangle out to the
//!   window's restored rectangle, then restores and activates the window.
//!
//! All APIs used are documented Win32/GDI (`DwmSetWindowAttribute`,
//! `BitBlt`, `CreateDIBSection`, `UpdateLayeredWindow`).

#![cfg(windows)]

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, CreateRectRgn, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDC, GetMonitorInfoW, HALFTONE, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromRect, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode,
    SetWindowRgn, StretchBlt,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, GetForegroundWindow, GetMessageW, GetWindowPlacement,
    GetWindowRect, IsIconic, IsZoomed, MSG, RegisterClassW, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WINDOWPLACEMENT, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WNDCLASSW, WPF_RESTORETOMAXIMIZED, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use crate::shell_windows::ScreenRect;

const SNAPSHOT_MAX_W: u32 = 1280;
const SNAPSHOT_MAX_H: u32 = 720;
/// The largest raw screen rectangle we can safely copy through a GDI DIB.
/// Maximized windows extend a few invisible-border pixels past the monitor
/// (e.g. 2576x1408 on a 2560x1440 desktop), so callers clamp to the monitor /
/// work area first instead of rejecting the whole capture.
const CAPTURE_MAX_W: i32 = 4096;
const CAPTURE_MAX_H: i32 = 2304;
const CAPTURE_MAX_PIXELS: i64 = 33_554_432;
/// Below this many bright basis points (0.5%) a capture is treated as blank /
/// protected content instead of a real window frame.
const MIN_SNAPSHOT_BRIGHT_BP: u32 = 50;
const MAX_CACHED_SNAPSHOTS: usize = 6;
const MINIMIZE_DURATION_MS: u64 = 150;
const RESTORE_DURATION_MS: u64 = 175;
const FRAME_INTERVAL_MS: u64 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    width: u32,
    height: u32,
    /// Top-down BGRA pixels (`B | G<<8 | R<<16 | 0xFF<<24`).
    pixels: Vec<u32>,
    /// Visible screen rectangle the snapshot was captured from.  Cached
    /// snapshots are only reused when this geometry still matches the
    /// window's pending restore rectangle, so a stale normal-size frame is
    /// never stretched across a maximized restore (or vice versa).
    source: ScreenRect,
}

fn snapshot_cache() -> &'static Mutex<HashMap<isize, Snapshot>> {
    static CACHE: OnceLock<Mutex<HashMap<isize, Snapshot>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_snapshot(hwnd: isize, snapshot: Snapshot) {
    let mut cache = snapshot_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if cache.len() >= MAX_CACHED_SNAPSHOTS
        && !cache.contains_key(&hwnd)
        && let Some(oldest) = cache.keys().copied().next()
    {
        cache.remove(&oldest);
    }
    cache.insert(hwnd, snapshot);
}

#[cfg_attr(not(test), allow(dead_code))]
fn take_snapshot(hwnd: isize) -> Option<Snapshot> {
    let mut cache = snapshot_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache.remove(&hwnd)
}

fn clone_snapshot(hwnd: isize) -> Option<Snapshot> {
    let cache = snapshot_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache.get(&hwnd).cloned()
}

/// Drops any cached frame for `hwnd`; used whenever a capture failed or a
/// stale/blank frame is detected so a wrong image is never replayed later.
fn remove_snapshot(hwnd: isize) {
    let mut cache = snapshot_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache.remove(&hwnd);
}

/// Basis points (0..=10000) of pixels that are not near-black.
fn snapshot_bright_bp(snapshot: &Snapshot) -> u32 {
    let total = snapshot.pixels.len().max(1);
    let bright = snapshot
        .pixels
        .iter()
        .filter(|px| {
            let b = *px & 0xFF;
            let g = (*px >> 8) & 0xFF;
            let r = (*px >> 16) & 0xFF;
            r + g + b > 150
        })
        .count();
    (bright as u64 * 10_000 / total as u64) as u32
}

fn snapshot_is_usable(snapshot: &Snapshot) -> bool {
    snapshot.width > 0
        && snapshot.height > 0
        && snapshot.pixels.len() == snapshot.width as usize * snapshot.height as usize
        && snapshot_bright_bp(snapshot) >= MIN_SNAPSHOT_BRIGHT_BP
}

/// Captures the visible part of `hwnd` and returns `(capture_rect, snapshot)`.
/// The rect is clamped to the screen region where the window is actually
/// visible (monitor work area for maximized / normal windows, monitor bounds
/// for fullscreen borderless windows) and blank captures are rejected.
fn capture_window_snapshot(hwnd: isize) -> Option<(ScreenRect, Snapshot)> {
    let handle = hwnd_handle(hwnd);
    let raw = window_rect(handle)?;
    let capture_rect = window_visible_capture_rect(handle, raw)?;
    let snapshot = capture_screen(capture_rect)?;
    if !snapshot_is_usable(&snapshot) {
        return None;
    }
    Some((capture_rect, snapshot))
}

/// Captures and caches an on-screen snapshot before a minimize route or while
/// a visible window is hovered. Refreshed every time so a later restore from
/// the taskbar expands the window's latest appearance from the clicked button.
pub fn remember_window_snapshot(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let handle = hwnd_handle(hwnd);
    if unsafe { IsIconic(handle) }.as_bool() {
        return;
    }
    match capture_window_snapshot(hwnd) {
        Some((_, snapshot)) => {
            store_snapshot(hwnd, snapshot);
            record_host_snapshot_capture(hwnd);
        }
        None => remove_snapshot(hwnd),
    }
}

/// Remembers which window the host itself captured most recently, so the
/// global minimize-event hook does not overwrite the clean pre-minimize
/// snapshot with a frame taken after the DWM transition has already started.
fn last_host_capture() -> &'static Mutex<Option<(isize, Instant)>> {
    static LAST: OnceLock<Mutex<Option<(isize, Instant)>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(None))
}

fn record_host_snapshot_capture(hwnd: isize) {
    *last_host_capture()
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some((hwnd, Instant::now()));
}

fn host_captured_just_now(hwnd: isize) -> bool {
    last_host_capture()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .is_some_and(|(last, at)| last == hwnd && at.elapsed() < Duration::from_millis(650))
}

/// Title-bar / system-menu minimize is handled by Windows itself and never
/// reaches the shell's taskbar-button minimize route. This hook snapshots the
/// window as the minimize begins so a later taskbar restore can still expand
/// the latest appearance from the taskbar button instead of first flashing the
/// fully restored window at its old position.
///
/// Uses a documented out-of-context WinEvent hook on a dedicated message-only
/// thread; the callback only performs a bounded GDI screen grab + cache store.
pub fn install_minimize_snapshot_hook() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    if INSTALLED.set(()).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("winshell-min-snapshot".into())
        .spawn(|| unsafe {
            let hook = SetWinEventHook(
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(minimize_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hook.0.is_null() {
                anim_log("hook install failed");
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWinEvent(hook);
        });
    if spawned.is_err() {
        anim_log("hook thread spawn failed");
    }
}

unsafe extern "system" fn minimize_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_MINIMIZESTART || hwnd.0.is_null() {
        return;
    }
    // OBJID_WINDOW = 0, CHILDID_SELF = 0: top-level windows only.
    if id_object != 0 || id_child != 0 {
        return;
    }
    let raw = hwnd.0 as isize;
    if host_captured_just_now(raw) {
        anim_log(&format!(
            "minimize_event hwnd={raw} skipped=host_snapshot_fresh"
        ));
        return;
    }
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    let foreground = unsafe { GetForegroundWindow() };
    let is_foreground = foreground.0.is_null() || foreground.0 as isize == raw;
    let live = window_rect(hwnd);
    let fallback = restored_rect(hwnd);
    if iconic || !is_foreground {
        anim_log(&format!(
            "minimize_event hwnd={raw} iconic={iconic} foreground={is_foreground} skipped=not_visible_owner live={}",
            live.map(format_rect).unwrap_or_else(|| "none".to_string())
        ));
        return;
    }
    // Never fall back to `rcNormalPosition`: once the window is already
    // minimized that rect is just empty desktop, and caching it makes later
    // restores play a desktop / stale screenshot as if it were the app.
    let capture_rect = live.and_then(|rect| window_visible_capture_rect(hwnd, rect));
    let captured = capture_rect.and_then(|rect| {
        capture_screen(rect).map(|snapshot| {
            let bright_bp = snapshot_bright_bp(&snapshot);
            (rect, snapshot, bright_bp)
        })
    });
    match captured {
        Some((rect, snapshot, bright_bp)) if bright_bp >= MIN_SNAPSHOT_BRIGHT_BP => {
            store_snapshot(raw, snapshot.clone());
            record_host_snapshot_capture(raw);
            anim_log(&format!(
                "minimize_event hwnd={raw} iconic={iconic} rect={} snapshot={}x{} fallback=false bright_bp={bright_bp}",
                format_rect(rect),
                snapshot.width,
                snapshot.height
            ));
        }
        Some((rect, snapshot, bright_bp)) => {
            remove_snapshot(raw);
            anim_log(&format!(
                "minimize_event hwnd={raw} iconic={iconic} rect={} snapshot=blank {}x{} fallback=false bright_bp={bright_bp}",
                format_rect(rect),
                snapshot.width,
                snapshot.height
            ));
        }
        None => anim_log(&format!(
            "minimize_event hwnd={raw} iconic={iconic} snapshot=none live={} fallback={}",
            live.map(format_rect).unwrap_or_else(|| "none".to_string()),
            fallback
                .map(format_rect)
                .unwrap_or_else(|| "none".to_string())
        )),
    }
}

/// Ease-out cubic curve on `t in [0, 1]`.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Linear interpolation between two screen rectangles (`t` clamped to 0..1).
pub fn lerp_rect(from: ScreenRect, to: ScreenRect, t: f32) -> ScreenRect {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: i32, b: i32| (a as f32 + (b as f32 - a as f32) * t).round() as i32;
    ScreenRect {
        left: mix(from.left, to.left),
        top: mix(from.top, to.top),
        right: mix(from.right, to.right),
        bottom: mix(from.bottom, to.bottom),
    }
}

/// Fits `src_w × src_h` within `max_w × max_h`, preserving aspect ratio.
pub fn fit_snapshot_dims(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (0, 0);
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let w = ((src_w as f64 * scale).round() as u32).clamp(1, max_w);
    let h = ((src_h as f64 * scale).round() as u32).clamp(1, max_h);
    (w, h)
}

/// Bilinear BGRA resize producing opaque pixels (alpha forced to 255).
pub fn scale_bgra_opaque(src: &[u32], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u32> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Vec::new();
    }
    if src.len() != src_w as usize * src_h as usize {
        return Vec::new();
    }
    if src_w == dst_w && src_h == dst_h {
        return src.iter().map(|px| px | 0xFF00_0000).collect();
    }
    let mut out = vec![0xFF00_0000u32; dst_w as usize * dst_h as usize];
    let sample = |px: u32, py: u32| -> (f32, f32, f32) {
        let v = src[py as usize * src_w as usize + px as usize];
        (
            (v & 0xFF) as f32,
            ((v >> 8) & 0xFF) as f32,
            ((v >> 16) & 0xFF) as f32,
        )
    };
    for y in 0..dst_h {
        let fy = ((y as f32 + 0.5) * src_h as f32 / dst_h as f32 - 0.5)
            .clamp(0.0, src_h.saturating_sub(1) as f32);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - y0 as f32;
        for x in 0..dst_w {
            let fx = ((x as f32 + 0.5) * src_w as f32 / dst_w as f32 - 0.5)
                .clamp(0.0, src_w.saturating_sub(1) as f32);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - x0 as f32;
            let (b00, g00, r00) = sample(x0, y0);
            let (b10, g10, r10) = sample(x1, y0);
            let (b01, g01, r01) = sample(x0, y1);
            let (b11, g11, r11) = sample(x1, y1);
            let mix = |a00: f32, a10: f32, a01: f32, a11: f32| -> u32 {
                let top = a00 * (1.0 - wx) + a10 * wx;
                let bottom = a01 * (1.0 - wx) + a11 * wx;
                (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u32
            };
            let b = mix(b00, b10, b01, b11);
            let g = mix(g00, g10, g01, g11);
            let r = mix(r00, r10, r01, r11);
            out[y as usize * dst_w as usize + x as usize] = b | (g << 8) | (r << 16) | 0xFF00_0000;
        }
    }
    out
}

fn anim_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_ANIM_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{message}");
    }
}

fn format_rect(rect: ScreenRect) -> String {
    format!(
        "({},{},{},{})",
        rect.left, rect.top, rect.right, rect.bottom
    )
}

fn set_transitions_disabled(hwnd: HWND, disabled: bool) {
    let value: i32 = i32::from(disabled);
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&value as *const i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };
}

pub(crate) fn flush_dwm() {
    let _ = unsafe { DwmFlush() };
}

/// Keeps DWM transitions disabled for `hwnd` until this guard drops.
///
/// Setting `DWMWA_TRANSITIONS_FORCEDISABLED` and immediately clearing it right
/// after `ShowWindow` is racy: DWM evaluates the attribute when it composes
/// the minimize/restore transition asynchronously, so the transition can still
/// run toward its default bottom-left target (the lingering dark box) or play
/// from that corner on restore. The guard flushes DWM after enabling the flag
/// and holds it across the whole animation/restore frame sequence.
pub(crate) struct TransitionGuard {
    hwnd: isize,
    previous: i32,
}

pub(crate) fn hold_transitions_disabled(hwnd: isize) -> TransitionGuard {
    let handle = HWND(hwnd as *mut c_void);
    let mut previous: i32 = 0;
    let got = unsafe {
        DwmGetWindowAttribute(
            handle,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&mut previous as *mut i32).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    }
    .is_ok();
    if !got || (previous != 0 && previous != 1) {
        previous = 0;
    }
    set_transitions_disabled(handle, true);
    flush_dwm();
    TransitionGuard { hwnd, previous }
}

fn hwnd_handle(hwnd: isize) -> HWND {
    HWND(hwnd as *mut c_void)
}

impl Drop for TransitionGuard {
    fn drop(&mut self) {
        flush_dwm();
        set_transitions_disabled(hwnd_handle(self.hwnd), self.previous != 0);
        flush_dwm();
    }
}

fn window_rect(hwnd: HWND) -> Option<ScreenRect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    let out = ScreenRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    (out.width() > 1 && out.height() > 1).then_some(out)
}

fn screen_rect_from_rect(rect: RECT) -> ScreenRect {
    ScreenRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

fn valid_screen_rect(rect: ScreenRect) -> Option<ScreenRect> {
    (rect.width() > 1 && rect.height() > 1).then_some(rect)
}

fn window_placement(hwnd: HWND) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }
        .ok()
        .map(|_| placement)
}

fn intersect_rects(a: ScreenRect, b: ScreenRect) -> Option<ScreenRect> {
    let out = ScreenRect {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    valid_screen_rect(out)
}

fn rect_covers(outer: ScreenRect, inner: ScreenRect) -> bool {
    outer.left <= inner.left
        && outer.top <= inner.top
        && outer.right >= inner.right
        && outer.bottom >= inner.bottom
}

fn monitor_info_for_rect(rect: ScreenRect) -> Option<MONITORINFO> {
    let r = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    let monitor = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(HMONITOR(monitor.0), &mut info) }.as_bool() {
        return None;
    }
    Some(info)
}

fn monitor_work_rect_for_rect(rect: ScreenRect) -> Option<ScreenRect> {
    valid_screen_rect(screen_rect_from_rect(monitor_info_for_rect(rect)?.rcWork))
}

/// Returns the on-screen rectangle whose pixels actually belong to `hwnd`.
///
/// * A maximized window extends past the monitor by its invisible resize
///   border (Edge / Win11: 2576x1408 on a 2560x1440 desktop).  Its visible
///   pixels are clamped to that monitor's work area, otherwise GDI capture
///   hits the size limit or grabs neighboring monitors / the taskbar.
/// * A borderless fullscreen window that covers the whole monitor is kept at
///   monitor bounds (the taskbar is hidden behind it).
/// * Every other window is clamped to the work area because the taskbar sits
///   above it.
///
/// Minimized windows return `None`; callers must never capture while the
/// window is already iconic (that just grabs whatever desktop is behind it).
fn window_visible_capture_rect(hwnd: HWND, raw: ScreenRect) -> Option<ScreenRect> {
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return None;
    }
    let placement = window_placement(hwnd);
    let maximized = unsafe { IsZoomed(hwnd) }.as_bool()
        || placement
            .as_ref()
            .is_some_and(|p| p.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0);
    let normal = placement
        .as_ref()
        .map(|p| screen_rect_from_rect(p.rcNormalPosition))
        .and_then(valid_screen_rect);
    let reference = if maximized {
        normal.unwrap_or(raw)
    } else {
        raw
    };
    let info = monitor_info_for_rect(reference)?;
    let monitor = valid_screen_rect(screen_rect_from_rect(info.rcMonitor))?;
    let work = valid_screen_rect(screen_rect_from_rect(info.rcWork))?;
    clamp_capture_rect(raw, maximized, monitor, work)
}

/// Pure geometry part of [`window_visible_capture_rect`] (unit-testable).
fn clamp_capture_rect(
    raw: ScreenRect,
    maximized: bool,
    monitor: ScreenRect,
    work: ScreenRect,
) -> Option<ScreenRect> {
    let bounds = if maximized {
        work
    } else if rect_covers(raw, monitor) {
        monitor
    } else {
        work
    };
    intersect_rects(raw, bounds)
}

/// A cached snapshot may be replayed only when its aspect ratio and size
/// match the rectangle the window is about to restore to.  Otherwise it is a
/// stale frame from the previous state (for example a normal-size Edge frame
/// left over after the window became maximized), which would animate as a
/// half-screen image that suddenly jumps to full screen.
fn snapshot_matches_restore(snapshot: &Snapshot, dest: ScreenRect) -> bool {
    let source = snapshot.source;
    let sw = source.width().max(1) as f32;
    let sh = source.height().max(1) as f32;
    let dw = dest.width().max(1) as f32;
    let dh = dest.height().max(1) as f32;
    let ratio_w = sw / dw;
    let ratio_h = sh / dh;
    (0.88..=1.16).contains(&ratio_w) && (0.88..=1.16).contains(&ratio_h)
}

fn restored_rect(hwnd: HWND) -> Option<ScreenRect> {
    // A minimized maximized window reports IsZoomed == false; the maximized
    // state is preserved in WINDOWPLACEMENT.flags as WPF_RESTORETOMAXIMIZED.
    // Check both so the restore animation expands to the work area instead of
    // the smaller normal rectangle and then jumps when SW_RESTORE maximizes it.
    // The monitor must be chosen from the window's normal placement rect:
    // while minimized `GetWindowRect` is (-32000, -32000) and
    // MonitorFromWindow would pick an arbitrary monitor on multi-monitor setups.
    let placement = window_placement(hwnd);
    let normal = placement
        .as_ref()
        .map(|p| screen_rect_from_rect(p.rcNormalPosition))
        .and_then(valid_screen_rect);
    let restore_to_maximized = placement
        .as_ref()
        .is_some_and(|p| p.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0);
    if unsafe { IsZoomed(hwnd) }.as_bool() || restore_to_maximized {
        let reference = normal.or_else(|| window_rect(hwnd))?;
        return monitor_work_rect_for_rect(reference);
    }
    normal
}

/// Captures the screen region `rect` into a downscaled opaque BGRA snapshot.
fn capture_screen(rect: ScreenRect) -> Option<Snapshot> {
    let w = rect.width();
    let h = rect.height();
    if w <= 1
        || h <= 1
        || w > CAPTURE_MAX_W
        || h > CAPTURE_MAX_H
        || i64::from(w) * i64::from(h) > CAPTURE_MAX_PIXELS
    {
        return None;
    }
    let (cap_w, cap_h) = fit_snapshot_dims(w as u32, h as u32, SNAPSHOT_MAX_W, SNAPSHOT_MAX_H);
    if cap_w == 0 || cap_h == 0 {
        return None;
    }
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: cap_w as i32,
                biHeight: -(cap_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            Ok(bitmap) if !bits.is_null() => bitmap,
            _ => {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return None;
            }
        };
        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        let copied = if cap_w == w as u32 && cap_h == h as u32 {
            BitBlt(
                mem_dc,
                0,
                0,
                cap_w as i32,
                cap_h as i32,
                Some(screen_dc),
                rect.left,
                rect.top,
                SRCCOPY | CAPTUREBLT,
            )
            .is_ok()
        } else {
            let _ = SetStretchBltMode(mem_dc, HALFTONE);
            StretchBlt(
                mem_dc,
                0,
                0,
                cap_w as i32,
                cap_h as i32,
                Some(screen_dc),
                rect.left,
                rect.top,
                w,
                h,
                SRCCOPY,
            )
            .as_bool()
        };
        let pixels = if copied {
            let count = cap_w as usize * cap_h as usize;
            let slice = std::slice::from_raw_parts(bits as *const u32, count);
            Some(slice.iter().map(|px| px | 0xFF00_0000).collect())
        } else {
            None
        };
        SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        pixels.map(|pixels| Snapshot {
            width: cap_w,
            height: cap_h,
            pixels,
            source: rect,
        })
    }
}

struct Overlay {
    hwnd: HWND,
    /// Compatible DC holding the cached snapshot as a 32-bit top-down DIB.
    src_dc: windows::Win32::Graphics::Gdi::HDC,
    src_bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    src_old: HGDIOBJ,
    snapshot_w: i32,
    snapshot_h: i32,
    /// Reusable destination DIB sized to cover every frame of the animation
    /// (`max(from, to)` + 2px rounding margin). Avoids allocating and freeing
    /// a multi-megabyte DIB section on every 12 ms frame.
    dst_dc: windows::Win32::Graphics::Gdi::HDC,
    dst_bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    dst_old: HGDIOBJ,
    dst_bits: usize,
    origin_x: i32,
    origin_y: i32,
    buf_w: i32,
    buf_h: i32,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.src_dc, self.src_old);
            let _ = DeleteObject(HGDIOBJ(self.src_bitmap.0));
            let _ = DeleteDC(self.src_dc);
            let _ = SelectObject(self.dst_dc, self.dst_old);
            let _ = DeleteObject(HGDIOBJ(self.dst_bitmap.0));
            let _ = DeleteDC(self.dst_dc);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn overlay_window_class() -> PCWSTR {
    static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
    let class = CLASS.get_or_init(|| {
        let name: Vec<u16> = "WinShellAnimOverlay"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        if let Ok(module) = unsafe { GetModuleHandleW(None) } {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wndproc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: PCWSTR(name.as_ptr()),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassW(&wc);
            }
        }
        name
    });
    PCWSTR(class.as_ptr())
}

impl Overlay {
    /// Creates a topmost click-through layered popup showing the first frame.
    fn new(snapshot: &Snapshot, from: ScreenRect, to: ScreenRect, alpha: u8) -> Option<Self> {
        // Fixed canvas covering both endpoints. The layered window and its
        // UpdateLayeredWindow size never change between frames, so the compositor
        // reuses one backing surface instead of reallocating it per frame; frames
        // simply clear to transparent and draw the scaled frame at its offset.
        let origin_x = from.left.min(to.left);
        let origin_y = from.top.min(to.top);
        let right = (from.left + from.width()).max(to.left + to.width());
        let bottom = (from.top + from.height()).max(to.top + to.height());
        let buf_w = (right - origin_x).saturating_add(2);
        let buf_h = (bottom - origin_y).saturating_add(2);
        if buf_w <= 0 || buf_h <= 0 || buf_w > 4096 || buf_h > 4096 {
            return None;
        }
        let hinstance = unsafe { GetModuleHandleW(None) }.ok()?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                overlay_window_class(),
                PCWSTR::null(),
                WS_POPUP | WS_VISIBLE,
                origin_x,
                origin_y,
                buf_w,
                buf_h,
                None,
                None,
                Some(HINSTANCE(hinstance.0)),
                None,
            )
        }
        .ok()?;
        let Some(overlay) =
            (unsafe { Self::with_surfaces(hwnd, snapshot, origin_x, origin_y, buf_w, buf_h) })
        else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return None;
        };
        overlay.draw(from, alpha).then_some(overlay)
    }

    /// Uploads `snapshot.pixels` once into a top-down 32-bit DIB owned by
    /// `self.src_dc` and allocates a reusable `buf_w x buf_h` destination DIB.
    unsafe fn with_surfaces(
        hwnd: HWND,
        snapshot: &Snapshot,
        origin_x: i32,
        origin_y: i32,
        buf_w: i32,
        buf_h: i32,
    ) -> Option<Self> {
        let pixel_count = snapshot.width as usize * snapshot.height as usize;
        if snapshot.width == 0 || snapshot.height == 0 || snapshot.pixels.len() != pixel_count {
            return None;
        }
        unsafe fn make_surface(
            w: i32,
            h: i32,
        ) -> Option<(
            windows::Win32::Graphics::Gdi::HDC,
            windows::Win32::Graphics::Gdi::HBITMAP,
            HGDIOBJ,
            *mut c_void,
        )> {
            let dc = unsafe { CreateCompatibleDC(None) };
            if dc.is_invalid() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            match unsafe { CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) } {
                Ok(bmp) if !bits.is_null() => {
                    let old = unsafe { SelectObject(dc, HGDIOBJ(bmp.0)) };
                    Some((dc, bmp, old, bits))
                }
                _ => {
                    let _ = unsafe { DeleteDC(dc) };
                    None
                }
            }
        }
        let (src_dc, src_bitmap, src_old, src_bits) =
            unsafe { make_surface(snapshot.width as i32, snapshot.height as i32) }?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                snapshot.pixels.as_ptr(),
                src_bits as *mut u32,
                pixel_count,
            );
        }
        let (dst_dc, dst_bitmap, dst_old, dst_bits) = match unsafe { make_surface(buf_w, buf_h) } {
            Some(v) => v,
            None => {
                unsafe {
                    let _ = SelectObject(src_dc, src_old);
                    let _ = DeleteObject(HGDIOBJ(src_bitmap.0));
                    let _ = DeleteDC(src_dc);
                }
                return None;
            }
        };
        Some(Self {
            hwnd,
            src_dc,
            src_bitmap,
            src_old,
            snapshot_w: snapshot.width as i32,
            snapshot_h: snapshot.height as i32,
            dst_dc,
            dst_bitmap,
            dst_old,
            dst_bits: dst_bits as usize,
            origin_x,
            origin_y,
            buf_w,
            buf_h,
        })
    }

    /// Draws the cached snapshot scaled to `dest` with constant opacity
    /// `alpha` on the fixed transparent canvas.
    fn draw(&self, dest: ScreenRect, alpha: u8) -> bool {
        let dst_w = dest.width().max(1);
        let dst_h = dest.height().max(1);
        let rel_x = dest.left - self.origin_x;
        let rel_y = dest.top - self.origin_y;
        if rel_x < 0 || rel_y < 0 || rel_x + dst_w > self.buf_w || rel_y + dst_h > self.buf_h {
            return false;
        }
        unsafe {
            std::ptr::write_bytes(
                self.dst_bits as *mut u32,
                0,
                (self.buf_w as usize) * (self.buf_h as usize),
            );
            let _ = SetStretchBltMode(self.dst_dc, HALFTONE);
            let copied = StretchBlt(
                self.dst_dc,
                rel_x,
                rel_y,
                dst_w,
                dst_h,
                Some(self.src_dc),
                0,
                0,
                self.snapshot_w,
                self.snapshot_h,
                SRCCOPY,
            )
            .as_bool();
            if !copied {
                return false;
            }
            // GDI StretchBlt into a BI_RGB 32-bpp DIB zeroes the alpha channel,
            // which would make an AC_SRC_ALPHA layered window fully invisible.
            // Restore opaque alpha only inside the scaled frame rectangle.
            let bits = self.dst_bits as *mut u32;
            let stride = self.buf_w as usize;
            for y in (rel_y as usize)..((rel_y + dst_h) as usize) {
                let row = std::slice::from_raw_parts_mut(
                    bits.add(y * stride + (rel_x as usize)),
                    dst_w as usize,
                );
                for px in row {
                    *px |= 0xFF00_0000;
                }
            }
            let dst_point = POINT {
                x: self.origin_x,
                y: self.origin_y,
            };
            let src_point = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: self.buf_w,
                cy: self.buf_h,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst_point),
                Some(&size),
                Some(self.dst_dc),
                Some(&src_point),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        }
    }
}

static ANIMATION_EPOCH: AtomicU64 = AtomicU64::new(0);

fn region_owners() -> &'static Mutex<HashMap<isize, u64>> {
    static OWNERS: OnceLock<Mutex<HashMap<isize, u64>>> = OnceLock::new();
    OWNERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Clips the real window to an empty region so it is not painted while the
/// restore overlay expands from the clicked taskbar button. The region is
/// removed when the overlay reaches the window rectangle (or on cancel), so
/// the user never sees the full window appear behind the animation.
fn set_empty_window_region(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
    if region.is_invalid() {
        return false;
    }
    let ok = unsafe { SetWindowRgn(hwnd_handle(hwnd), Some(region), true) } != 0;
    if !ok {
        let _ = unsafe { DeleteObject(HGDIOBJ(region.0)) };
    }
    ok
}

fn clear_window_region(hwnd: isize) {
    if hwnd != 0 {
        unsafe {
            let _ = SetWindowRgn(hwnd_handle(hwnd), None, true);
        }
    }
}

/// Clears a pending hidden region and invalidates any in-flight restore
/// animation ownership so an older thread cannot reveal the window later.
pub(crate) fn release_hidden_region(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    region_owners()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .remove(&hwnd);
    clear_window_region(hwnd);
}

fn finish_reveal_if_owner(hwnd: isize, epoch: u64) {
    let owns = {
        let mut owners = region_owners()
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if owners.get(&hwnd) == Some(&epoch) {
            owners.remove(&hwnd);
            true
        } else {
            false
        }
    };
    if owns {
        clear_window_region(hwnd);
        anim_log(&format!("action=reveal hwnd={hwnd} epoch={epoch}"));
        if !unsafe { IsIconic(hwnd_handle(hwnd)) }.as_bool() {
            crate::shell_windows::force_foreground_hwnd(hwnd_handle(hwnd));
            flush_dwm();
        }
    }
}

fn run_overlay_animation(
    overlay: &Overlay,
    from: ScreenRect,
    to: ScreenRect,
    duration_ms: u64,
    fade_out: bool,
    epoch: u64,
) {
    let start = Instant::now();
    let duration = Duration::from_millis(duration_ms);
    let mut frames = 0u32;
    let mut max_draw_ms = 0u128;
    loop {
        if ANIMATION_EPOCH.load(Ordering::SeqCst) != epoch {
            break;
        }
        let elapsed = start.elapsed();
        let t = (elapsed.as_secs_f32() / duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
        let eased = ease_out_cubic(t);
        let rect = lerp_rect(from, to, eased);
        let alpha = if fade_out {
            // Hold full opacity through the first 55% then fade out smoothly.
            let fade = ((t - 0.55) / 0.45).clamp(0.0, 1.0);
            ((1.0 - fade) * 255.0).round() as u8
        } else {
            255
        };
        let draw_start = Instant::now();
        let _ = overlay.draw(rect, alpha);
        frames += 1;
        max_draw_ms = max_draw_ms.max(draw_start.elapsed().as_millis());
        if elapsed >= duration {
            break;
        }
        // Keep a steady ~12 ms frame cadence: subtract the time spent drawing
        // the frame from the sleep so fast GDI frames stay evenly spaced.
        let frame_cost = draw_start.elapsed();
        let wait = Duration::from_millis(FRAME_INTERVAL_MS).saturating_sub(frame_cost);
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
    anim_log(&format!(
        "action=anim_end fade_out={fade_out} frames={frames} max_draw_ms={max_draw_ms} elapsed_ms={}",
        start.elapsed().as_millis()
    ));
}

/// Plays the taskbar-anchored snapshot animation off the UI thread.
///
/// `hidden_region_hwnd` is set for restores: the real window has already been
/// restored logically and clipped to an empty region, so the expanding
/// snapshot is the only thing visible until it reaches the destination. The
/// region is removed on completion, revealing the real window exactly where
/// the overlay ended; a superseded animation never reveals a newer one.
/// A prepared animation whose overlay thread has already created and painted
/// the first frame, but is still waiting for the caller to perform the window
/// transition (minimize/restore). Call `start()` after the transition, or drop
/// it to abort and clean up the hidden region.
struct PreparedOverlayAnimation {
    go: Option<SyncSender<bool>>,
}

impl PreparedOverlayAnimation {
    fn start(mut self) {
        if let Some(tx) = self.go.take() {
            let _ = tx.send(true);
        }
    }
}

/// Starts the animation thread and waits briefly for its first overlay frame
/// to be committed to screen. The thread creates and later destroys the
/// layered window on the same thread (Win32 window affinity), while the caller
/// keeps the real window untouched until the overlay is ready. That ordering
/// removes both the fully-restored flash (SW_RESTORE before an empty region
/// took effect) and the uncovered frame between minimizing and the shrink
/// animation appearing.
fn prepare_overlay_animation(
    snapshot: Snapshot,
    from: ScreenRect,
    to: ScreenRect,
    duration_ms: u64,
    fade_out: bool,
    transition_guard: Option<TransitionGuard>,
    hidden_region_hwnd: Option<isize>,
) -> PreparedOverlayAnimation {
    let epoch = ANIMATION_EPOCH.fetch_add(1, Ordering::SeqCst) + 1;
    if let Some(hwnd) = hidden_region_hwnd {
        region_owners()
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(hwnd, epoch);
    }
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);
    let (go_tx, go_rx) = mpsc::sync_channel::<bool>(1);
    let joined = std::thread::Builder::new()
        .name("winshell-window-anim".to_string())
        .spawn(move || {
            let _guard = transition_guard;
            let overlay = Overlay::new(&snapshot, from, to, 255);
            let _ = ready_tx.send(overlay.is_some());
            // Wait until the caller has finished SW_MINIMIZE / SW_RESTORE and
            // flushed DWM. Dropping the sender (caller aborted) means skip the
            // animation and clean up any hidden region we own.
            let run = go_rx
                .recv_timeout(Duration::from_millis(750))
                .unwrap_or(false);
            if run && let Some(overlay) = overlay {
                run_overlay_animation(&overlay, from, to, duration_ms, fade_out, epoch);
            }
            if let Some(hwnd) = hidden_region_hwnd {
                finish_reveal_if_owner(hwnd, epoch);
            }
        });
    match joined {
        Ok(_) => {
            // The overlay thread signals as soon as its layered window and first
            // frame exist; cap the wait so a stalled thread cannot freeze input.
            let _ = ready_rx.recv_timeout(Duration::from_millis(120));
            PreparedOverlayAnimation { go: Some(go_tx) }
        }
        Err(_) => {
            if let Some(hwnd) = hidden_region_hwnd {
                finish_reveal_if_owner(hwnd, epoch);
            }
            PreparedOverlayAnimation { go: None }
        }
    }
}

/// Minimizes `hwnd` with an animation that shrinks a snapshot of the window
/// into `button_rect` (the clicked taskbar button in physical screen pixels).
///
/// The minimize itself completes before this function returns; the snapshot
/// overlay animation continues asynchronously.
pub fn minimize_to_taskbar(hwnd: isize, button_rect: ScreenRect) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_handle(hwnd);
    let guard = hold_transitions_disabled(hwnd);
    // A rapid minimize during a restore animation owns the window state: clear
    // any stale hidden region first so the fresh capture sees the real window.
    release_hidden_region(hwnd);
    // Capture the live window right before minimizing so the overlay that
    // covers the real window during the transition matches what the user sees.
    // Never reuse an old cached frame here: a stale normal-size frame shown
    // full-screen on a maximized minimize looks like a desktop color flash /
    // double reload.  If capture fails, minimize directly without an overlay.
    let raw = window_rect(handle);
    let captured = capture_window_snapshot(hwnd);
    if let Some((source, snapshot)) = captured {
        anim_log(&format!(
            "action=minimize hwnd={hwnd} from={} button={} snapshot={}x{}",
            format_rect(source),
            format_rect(button_rect),
            snapshot.width,
            snapshot.height
        ));
        store_snapshot(hwnd, snapshot.clone());
        // Keep the clean pre-minimize frame: the WinEvent hook fired by the
        // ShowWindow below must not replace it with a mid-transition grab.
        record_host_snapshot_capture(hwnd);
        // Create the overlay thread and wait until its first frame covers the
        // live window before minimizing, so there is never an uncovered frame
        // between the real window vanishing and the shrink animation starting.
        let prepared = prepare_overlay_animation(
            snapshot,
            source,
            button_rect,
            MINIMIZE_DURATION_MS,
            true,
            Some(guard),
            None,
        );
        let ok =
            unsafe { ShowWindow(handle, windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE) }
                .as_bool();
        if !ok {
            drop(prepared);
            return Err(5);
        }
        flush_dwm();
        prepared.start();
    } else {
        remove_snapshot(hwnd);
        let ok =
            unsafe { ShowWindow(handle, windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE) }
                .as_bool();
        if !ok {
            drop(guard);
            return Err(5);
        }
        flush_dwm();
        anim_log(&format!(
            "action=minimize hwnd={hwnd} from={} button={} snapshot=none",
            raw.map(format_rect).unwrap_or_else(|| "none".to_string()),
            format_rect(button_rect)
        ));
        drop(guard);
    }
    Ok(())
}

/// Restores a minimized `hwnd`, activates it, and expands a cached snapshot
/// from the clicked taskbar button to the restored window rectangle.
///
/// The logical restore and foreground hand-off happen immediately (so the
/// taskbar/toggle state is correct at once), while the real window is clipped
/// to an empty region BEFORE `SW_RESTORE` until the overlay finishes. Clipping
/// before the restore is what stops a fully restored/maximized frame from
/// flashing at its destination before the taskbar-anchored expand starts.
pub fn restore_from_taskbar(hwnd: isize, button_rect: ScreenRect) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = hwnd_handle(hwnd);
    if !unsafe { IsIconic(handle) }.as_bool() {
        return crate::shell_windows::activate_shell_window(hwnd);
    }
    let dest = restored_rect(handle);
    let cached = clone_snapshot(hwnd);
    let cached_present = cached.is_some();
    // Replay the cached frame only when it was captured from the same visible
    // geometry the window is restoring to.  A leftover normal-size Edge frame
    // restored into a maximized work area is what produced the half-size
    // image in the middle of the screen followed by a full-screen pop.
    let usable = match (cached, dest) {
        (Some(snapshot), Some(dest)) if snapshot_matches_restore(&snapshot, dest) => Some(snapshot),
        _ => None,
    };
    if let (Some(snapshot), Some(dest)) = (usable, dest) {
        let guard = hold_transitions_disabled(hwnd);
        let (snap_w, snap_h) = (snapshot.width, snapshot.height);
        // Clip the minimized window before restoring it; re-assert the empty
        // region right after SW_RESTORE in case the restore path resets it.
        let region_hidden_pre = set_empty_window_region(hwnd);
        // Prepare the taskbar-anchored overlay before the real window changes
        // so the animation's first frame is already on screen at the button.
        let prepared = prepare_overlay_animation(
            snapshot,
            button_rect,
            dest,
            RESTORE_DURATION_MS,
            false,
            Some(guard),
            Some(hwnd),
        );
        let ok = unsafe { ShowWindow(handle, windows::Win32::UI::WindowsAndMessaging::SW_RESTORE) }
            .as_bool();
        if !ok {
            release_hidden_region(hwnd);
            drop(prepared);
            return Err(5);
        }
        let region_hidden_post = set_empty_window_region(hwnd);
        let region_hidden = region_hidden_pre || region_hidden_post;
        crate::shell_windows::force_foreground_hwnd(handle);
        flush_dwm();
        anim_log(&format!(
            "action=restore hwnd={hwnd} button={} dest={} snapshot={}x{} region_hidden={region_hidden}",
            format_rect(button_rect),
            format_rect(dest),
            snap_w,
            snap_h
        ));
        prepared.start();
    } else {
        if cached_present {
            remove_snapshot(hwnd);
        }
        let snapshot_state = if cached_present { "stale" } else { "none" };
        let guard = hold_transitions_disabled(hwnd);
        let ok = unsafe { ShowWindow(handle, windows::Win32::UI::WindowsAndMessaging::SW_RESTORE) }
            .as_bool();
        if !ok {
            drop(guard);
            return Err(5);
        }
        crate::shell_windows::force_foreground_hwnd(handle);
        flush_dwm();
        drop(guard);
        anim_log(&format!(
            "action=restore hwnd={hwnd} button={} dest={} snapshot={snapshot_state}",
            format_rect(button_rect),
            dest.map(format_rect).unwrap_or_else(|| "none".to_string())
        ));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> ScreenRect {
        ScreenRect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn ease_out_cubic_is_clamped_and_monotonic() {
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.5);
        assert!(ease_out_cubic(0.6) > ease_out_cubic(0.5));
    }

    #[test]
    fn lerp_rect_interpolates_endpoints_and_middle() {
        let from = rect(100, 100, 500, 400);
        let to = rect(200, 300, 240, 340);
        assert_eq!(lerp_rect(from, to, 0.0), from);
        assert_eq!(lerp_rect(from, to, 1.0), to);
        let mid = lerp_rect(from, to, 0.5);
        assert_eq!(mid, rect(150, 200, 370, 370));
        assert_eq!(lerp_rect(from, to, -5.0), from);
        assert_eq!(lerp_rect(from, to, 5.0), to);
    }

    #[test]
    fn fit_snapshot_dims_preserves_aspect_and_caps() {
        assert_eq!(fit_snapshot_dims(800, 600, 1280, 720), (800, 600));
        assert_eq!(fit_snapshot_dims(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(fit_snapshot_dims(2560, 1080, 1280, 720), (1280, 540));
        assert_eq!(fit_snapshot_dims(0, 100, 1280, 720), (0, 0));
    }

    #[test]
    fn scale_bgra_opaque_solid_color_and_alpha() {
        let src = vec![0x0011_2233u32; 4];
        let scaled = scale_bgra_opaque(&src, 2, 2, 4, 4);
        assert_eq!(scaled.len(), 16);
        assert!(scaled.iter().all(|px| *px == 0xFF11_2233));
        assert!(scale_bgra_opaque(&src, 2, 2, 0, 4).is_empty());
        assert!(scale_bgra_opaque(&src[..3], 2, 2, 4, 4).is_empty());
    }

    #[test]
    fn snapshot_cache_roundtrips_and_bounds_entries() {
        for i in 0..(MAX_CACHED_SNAPSHOTS + 3) {
            store_snapshot(
                i as isize + 1,
                Snapshot {
                    width: 1,
                    height: 1,
                    pixels: vec![0xFF00_0000],
                    source: rect(0, 0, 1, 1),
                },
            );
        }
        let cache = snapshot_cache()
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        assert!(cache.len() <= MAX_CACHED_SNAPSHOTS);
        drop(cache);
        let last = MAX_CACHED_SNAPSHOTS + 3;
        let taken = take_snapshot(last as isize).expect("last snapshot");
        assert_eq!(taken.source, rect(0, 0, 1, 1));
        remove_snapshot(last as isize);
        assert!(clone_snapshot(last as isize).is_none());
    }

    #[test]
    fn maximized_invisible_border_clamps_to_work_area() {
        // Edge maximized on 2560x1440 (taskbar 48px tall): raw rect extends
        // 8px beyond every monitor edge, but only the work area is visible.
        let raw = rect(-8, -8, 2568, 1400);
        let monitor = rect(0, 0, 2560, 1440);
        let work = rect(0, 0, 2560, 1392);
        let clamped = clamp_capture_rect(raw, true, monitor, work).expect("maximized capture rect");
        assert_eq!(clamped, rect(0, 0, 2560, 1392));
        assert!(clamped.width() <= CAPTURE_MAX_W);
    }

    #[test]
    fn fullscreen_borderless_covers_monitor_bounds() {
        let raw = rect(0, 0, 2560, 1440);
        let monitor = rect(0, 0, 2560, 1440);
        let work = rect(0, 0, 2560, 1392);
        let clamped = clamp_capture_rect(raw, false, monitor, work).expect("fullscreen rect");
        assert_eq!(clamped, monitor);
    }

    #[test]
    fn normal_window_overlapping_taskbar_clamps_to_work_area() {
        let raw = rect(100, 1000, 1200, 1440);
        let monitor = rect(0, 0, 2560, 1440);
        let work = rect(0, 0, 2560, 1392);
        let clamped = clamp_capture_rect(raw, false, monitor, work).expect("normal rect");
        assert_eq!(clamped, rect(100, 1000, 1200, 1392));
    }

    #[test]
    fn restore_rejects_stale_small_snapshot_for_maximized_dest() {
        let stale_normal = Snapshot {
            width: 638,
            height: 691,
            pixels: vec![0xFFFF_FFFF; 638 * 691],
            source: rect(10, 10, 1275, 1382),
        };
        let dest_max = rect(0, 0, 2560, 1392);
        assert!(!snapshot_matches_restore(&stale_normal, dest_max));
        let matching_max = Snapshot {
            source: rect(0, 0, 2560, 1392),
            ..stale_normal.clone()
        };
        assert!(snapshot_matches_restore(&matching_max, dest_max));
        // Normal window roundtrip with a few invisible-border pixels also fits.
        let dest_normal = rect(10, 10, 1275, 1382);
        assert!(snapshot_matches_restore(&stale_normal, dest_normal));
    }

    #[test]
    fn blank_or_black_snapshot_is_not_usable() {
        let black = Snapshot {
            width: 2,
            height: 2,
            pixels: vec![0xFF00_0000; 4],
            source: rect(0, 0, 2, 2),
        };
        assert_eq!(snapshot_bright_bp(&black), 0);
        assert!(!snapshot_is_usable(&black));
        let normal = Snapshot {
            width: 2,
            height: 2,
            pixels: vec![0xFF80_8080; 4],
            source: rect(0, 0, 2, 2),
        };
        assert_eq!(snapshot_bright_bp(&normal), 10_000);
        assert!(snapshot_is_usable(&normal));
    }

    /// Temporary diagnostic: run on an isolated (hidden) desktop so creating
    /// topmost layered overlays never appears on the user's active desktop.
    #[test]
    #[ignore = "diagnostic: requires isolated desktop via verification/hidden-anim-probe.ps1"]
    fn overlay_gdi_probe_hidden_desktop() {
        let (w, h) = (1280u32, 696u32);
        let mut pixels = vec![0xFFFF_FFFFu32; (w * h) as usize];
        for y in 0..h {
            let band = [0xFFCC6633u32, 0xFF55AA22, 0xFFFFAA33, 0xFF3377CC][(y * 4 / h) as usize];
            for x in 0..w {
                pixels[(y * w + x) as usize] = band;
            }
        }
        let snapshot = Snapshot {
            width: w,
            height: h,
            pixels,
            source: rect(0, 0, 2560, 1392),
        };
        let button = rect(1180, 1352, 1244, 1392);
        let full = rect(0, 0, 2560, 1392);
        let half = rect(1280, 700, 2300, 1250);
        let t0 = Instant::now();
        let overlay = Overlay::new(&snapshot, button, full, 255).expect("overlay create");
        let create_ms = t0.elapsed().as_millis();
        let mut max_ms = 0u128;
        for (i, dest) in [button, half, full, full, full].iter().enumerate() {
            let t = Instant::now();
            let ok = overlay.draw(*dest, 255);
            let ms = t.elapsed().as_millis();
            max_ms = max_ms.max(ms);
            println!(
                "overlay_draw#{i} dest={} ok={ok} ms={ms}",
                format_rect(*dest)
            );
            assert!(ok, "overlay draw failed");
            assert!(ms < 40, "overlay draw too slow: {ms} ms");
            let base = overlay.dst_bits as *const u32;
            let px = |x: i32, y: i32| unsafe {
                *base.add((y as usize) * (overlay.buf_w as usize) + (x as usize)) >> 24
            };
            assert_eq!(
                px(
                    dest.left - overlay.origin_x + 2,
                    dest.top - overlay.origin_y + 2
                ),
                0xFF,
                "drawn frame pixel must be opaque"
            );
            assert_eq!(
                px(overlay.buf_w - 1, overlay.buf_h - 1),
                0,
                "outside destination must stay transparent (no ghost pixels)"
            );
        }
        println!("overlay_probe_ok create_ms={create_ms} max_draw_ms={max_ms}");
    }
}
