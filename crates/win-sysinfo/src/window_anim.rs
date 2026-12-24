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
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BitBlt,
    CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDC, GetMonitorInfoW, HALFTONE, HGDIOBJ, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowPlacement, GetWindowRect, IsIconic,
    IsZoomed, RegisterClassW, SetForegroundWindow, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
    WINDOWPLACEMENT, WNDCLASSW, WPF_RESTORETOMAXIMIZED, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
};
use windows::core::PCWSTR;

use crate::shell_windows::ScreenRect;

const SNAPSHOT_MAX_W: u32 = 1280;
const SNAPSHOT_MAX_H: u32 = 720;
const CAPTURE_MAX_W: i32 = 2560;
const CAPTURE_MAX_H: i32 = 1600;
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

fn take_snapshot(hwnd: isize) -> Option<Snapshot> {
    let mut cache = snapshot_cache()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache.remove(&hwnd)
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

fn monitor_work_rect(hwnd: HWND) -> Option<ScreenRect> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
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
    let out = ScreenRect {
        left: info.rcWork.left,
        top: info.rcWork.top,
        right: info.rcWork.right,
        bottom: info.rcWork.bottom,
    };
    (out.width() > 1 && out.height() > 1).then_some(out)
}

fn restored_rect(hwnd: HWND) -> Option<ScreenRect> {
    // A minimized maximized window reports IsZoomed == false; the maximized
    // state is preserved in WINDOWPLACEMENT.flags as WPF_RESTORETOMAXIMIZED.
    // Check both so the restore animation expands to the work area instead of
    // the smaller normal rectangle and then jumps when SW_RESTORE maximizes it.
    if unsafe { IsZoomed(hwnd) }.as_bool()
        && let Some(work) = monitor_work_rect(hwnd)
    {
        return Some(work);
    }
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_ok() {
        if placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0
            && let Some(work) = monitor_work_rect(hwnd)
        {
            return Some(work);
        }
        let r = placement.rcNormalPosition;
        let out = ScreenRect {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        if out.width() > 1 && out.height() > 1 {
            return Some(out);
        }
    }
    None
}

/// Captures the screen region `rect` into a downscaled opaque BGRA snapshot.
fn capture_screen(rect: ScreenRect) -> Option<Snapshot> {
    let w = rect.width();
    let h = rect.height();
    if w <= 1 || h <= 1 || w > CAPTURE_MAX_W || h > CAPTURE_MAX_H {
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
        })
    }
}

struct Overlay {
    hwnd: HWND,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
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
    fn new(snapshot: &Snapshot, dest: ScreenRect, alpha: u8) -> Option<Self> {
        let w = dest.width().max(1);
        let h = dest.height().max(1);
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
                dest.left,
                dest.top,
                w,
                h,
                None,
                None,
                Some(HINSTANCE(hinstance.0)),
                None,
            )
        }
        .ok()?;
        let overlay = Self { hwnd };
        overlay.draw(snapshot, dest, alpha).then_some(overlay)
    }

    /// Draws `snapshot` resized to `dest` with constant opacity `alpha`.
    fn draw(&self, snapshot: &Snapshot, dest: ScreenRect, alpha: u8) -> bool {
        let dst_w = dest.width().max(1) as u32;
        let dst_h = dest.height().max(1) as u32;
        if dst_w > 4096 || dst_h > 4096 {
            return false;
        }
        let scaled = scale_bgra_opaque(
            &snapshot.pixels,
            snapshot.width,
            snapshot.height,
            dst_w,
            dst_h,
        );
        if scaled.is_empty() {
            return false;
        }
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.is_invalid() {
                return false;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: dst_w as i32,
                    biHeight: -(dst_h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap =
                match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(bitmap) if !bits.is_null() => bitmap,
                    _ => {
                        let _ = DeleteDC(mem_dc);
                        return false;
                    }
                };
            std::ptr::copy_nonoverlapping(scaled.as_ptr(), bits as *mut u32, scaled.len());
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let dst_point = POINT {
                x: dest.left,
                y: dest.top,
            };
            let src_point = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: dst_w as i32,
                cy: dst_h as i32,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let ok = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dst_point),
                Some(&size),
                Some(mem_dc),
                Some(&src_point),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok();
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem_dc);
            ok
        }
    }
}

fn run_overlay_animation(
    overlay: &Overlay,
    snapshot: &Snapshot,
    from: ScreenRect,
    to: ScreenRect,
    duration_ms: u64,
    fade_out: bool,
) {
    let start = Instant::now();
    let duration = Duration::from_millis(duration_ms);
    loop {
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
        let _ = overlay.draw(snapshot, rect, alpha);
        if elapsed >= duration {
            break;
        }
        std::thread::sleep(Duration::from_millis(FRAME_INTERVAL_MS));
    }
}

/// Minimizes `hwnd` with an animation that shrinks a snapshot of the window
/// into `button_rect` (the clicked taskbar button in physical screen pixels).
pub fn minimize_to_taskbar(hwnd: isize, button_rect: ScreenRect) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = HWND(hwnd as *mut c_void);
    let source = window_rect(handle);
    let snapshot = source.and_then(capture_screen);
    let overlay = match (snapshot.as_ref(), source) {
        (Some(snapshot), Some(source)) => Overlay::new(snapshot, source, 255),
        _ => None,
    };
    set_transitions_disabled(handle, true);
    let ok = unsafe { ShowWindow(handle, windows::Win32::UI::WindowsAndMessaging::SW_MINIMIZE) }
        .as_bool();
    set_transitions_disabled(handle, false);
    if !ok {
        return Err(5);
    }
    if let Some(snapshot) = snapshot
        && let (Some(overlay), Some(source)) = (overlay, source)
    {
        store_snapshot(hwnd, snapshot.clone());
        run_overlay_animation(
            &overlay,
            &snapshot,
            source,
            button_rect,
            MINIMIZE_DURATION_MS,
            true,
        );
    }
    Ok(())
}

/// Restores a minimized `hwnd` with an animation that expands its cached
/// snapshot from `button_rect` (the clicked taskbar button) to its restored
/// window rectangle, then restores and activates the window.
pub fn restore_from_taskbar(hwnd: isize, button_rect: ScreenRect) -> Result<(), u32> {
    if hwnd == 0 {
        return Err(87);
    }
    let handle = HWND(hwnd as *mut c_void);
    if !unsafe { IsIconic(handle) }.as_bool() {
        return crate::shell_windows::activate_shell_window(hwnd);
    }
    let dest = restored_rect(handle);
    let snapshot = take_snapshot(hwnd);
    let overlay = match (snapshot.as_ref(), dest) {
        (Some(snapshot), Some(dest)) => {
            Overlay::new(snapshot, button_rect, 255).map(|overlay| (overlay, dest))
        }
        _ => None,
    };
    if let (Some(snapshot), Some((overlay, dest))) = (snapshot.as_ref(), overlay.as_ref()) {
        run_overlay_animation(
            overlay,
            snapshot,
            button_rect,
            *dest,
            RESTORE_DURATION_MS,
            false,
        );
    }
    set_transitions_disabled(handle, true);
    let ok = unsafe { ShowWindow(handle, windows::Win32::UI::WindowsAndMessaging::SW_RESTORE) }
        .as_bool();
    set_transitions_disabled(handle, false);
    if !ok {
        return Err(5);
    }
    let _ = unsafe { SetForegroundWindow(handle) };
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
                },
            );
        }
        let cache = snapshot_cache()
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        assert!(cache.len() <= MAX_CACHED_SNAPSHOTS);
        drop(cache);
        let last = MAX_CACHED_SNAPSHOTS + 3;
        assert!(take_snapshot(last as isize).is_some());
    }
}
