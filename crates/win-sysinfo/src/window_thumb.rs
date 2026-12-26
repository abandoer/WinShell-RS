//! Taskbar thumbnail captures: rasterize a visible window with `PrintWindow`
//! and scale it down to a small RGBA/PNG image. Uses documented Win32 GDI APIs.
//!
//! Minimized windows are intentionally not restored here: doing so made the
//! real window flash at its original position before minimizing again. The
//! taskbar preview uses a live DWM thumbnail (`dwm_thumb`) for minimized and
//! visible windows alike; this module remains the static raster path used by
//! Task View cards for visible windows.

#![cfg(windows)]

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, PW_RENDERFULLCONTENT};

/// Error returned when a static raster is requested for a minimized window.
/// Callers should use the live DWM thumbnail preview instead of restoring it.
pub const MINIMIZED_THUMB_UNSUPPORTED: u32 = 1223;

/// A captured, downscaled window snapshot ready to be decoded as PNG.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowThumbnail {
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
    pub png: Vec<u8>,
    /// True when `png` is a one-off frozen frame captured for a minimized
    /// window. Polling code should keep showing it without recapturing until
    /// the window is restored.
    pub minimized: bool,
}

/// Returns whether `target_hwnd` is currently minimized.
pub fn is_window_minimized(target_hwnd: isize) -> bool {
    target_hwnd != 0 && unsafe { IsIconic(HWND(target_hwnd as *mut c_void)).as_bool() }
}

/// Fits a source size inside `max_w` × `max_h` while preserving the aspect ratio.
pub fn fit_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (0, 0);
    }
    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }
    let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
    let dst_w = (src_w as f64 * scale).round().max(1.0) as u32;
    let dst_h = (src_h as f64 * scale).round().max(1.0) as u32;
    (dst_w.min(max_w), dst_h.min(max_h))
}

/// Resizes tightly packed RGBA pixels with bilinear interpolation.
pub fn scale_rgba_bilinear(src: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return Vec::new();
    }
    // Reject truncated input instead of indexing out of bounds in the loop below.
    let expected_src = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    if expected_src != Some(src.len()) {
        return Vec::new();
    }
    let Some(expected_dst) = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return Vec::new();
    };
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0u8; expected_dst];
    for y in 0..dst_h {
        let fy = ((y as f64 + 0.5) * src_h as f64 / dst_h as f64 - 0.5)
            .clamp(0.0, src_h.saturating_sub(1) as f64);
        let y0 = fy.floor() as u32;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - y0 as f64;
        for x in 0..dst_w {
            let fx = ((x as f64 + 0.5) * src_w as f64 / dst_w as f64 - 0.5)
                .clamp(0.0, src_w.saturating_sub(1) as f64);
            let x0 = fx.floor() as u32;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - x0 as f64;
            let idx = |px: u32, py: u32| ((py as usize * src_w as usize) + px as usize) * 4;
            let i00 = idx(x0, y0);
            let i10 = idx(x1, y0);
            let i01 = idx(x0, y1);
            let i11 = idx(x1, y1);
            let o = ((y as usize * dst_w as usize) + x as usize) * 4;
            for c in 0..3 {
                let top = src[i00 + c] as f64 * (1.0 - wx) + src[i10 + c] as f64 * wx;
                let bottom = src[i01 + c] as f64 * (1.0 - wx) + src[i11 + c] as f64 * wx;
                let value = top * (1.0 - wy) + bottom * wy;
                out[o + c] = value.round().clamp(0.0, 255.0) as u8;
            }
            out[o + 3] = 255;
        }
    }
    out
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, u32> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|_| 13u32)?;
        writer.write_image_data(rgba).map_err(|_| 13u32)?;
    }
    Ok(out)
}

fn encode_thumbnail(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    max_w: u32,
    max_h: u32,
    minimized: bool,
) -> Result<WindowThumbnail, u32> {
    let (dst_w, dst_h) = fit_dimensions(src_w, src_h, max_w, max_h);
    if dst_w == 0 || dst_h == 0 {
        return Err(87);
    }
    let scaled = scale_rgba_bilinear(rgba, src_w, src_h, dst_w, dst_h);
    if scaled.is_empty() {
        return Err(87);
    }
    let png = encode_png(dst_w, dst_h, &scaled)?;
    Ok(WindowThumbnail {
        width: dst_w,
        height: dst_h,
        source_width: src_w,
        source_height: src_h,
        png,
        minimized,
    })
}

fn valid_source_size(src_w: u32, src_h: u32) -> bool {
    src_w > 0
        && src_h > 0
        && src_w <= 8192
        && src_h <= 8192
        && src_w.saturating_mul(src_h) <= 33_554_432
}

/// `PrintWindow` a window rectangle into tightly packed RGBA (alpha forced
/// opaque). Returns `(width, height, rgba)` or the raw Win32 error code.
fn capture_rect_rgba(hwnd: HWND, src_w: u32, src_h: u32) -> Result<Vec<u8>, u32> {
    if !valid_source_size(src_w, src_h) {
        return Err(87);
    }
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err(1400);
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            return Err(1400);
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, src_w as i32, src_h as i32);
        if bitmap.is_invalid() {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
            return Err(1400);
        }
        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        let mut painted =
            PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        if !painted {
            painted = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(0)).as_bool();
        }
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: src_w as i32,
                biHeight: -(src_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // Deselect the bitmap before GetDIBits: the documented contract requires
        // that the bitmap is not selected into any device context.
        SelectObject(mem_dc, old);
        let mut bgra = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        let rows = if painted {
            GetDIBits(
                mem_dc,
                bitmap,
                0,
                src_h,
                Some(bgra.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        if !painted || rows as u32 != src_h {
            return Err(1400);
        }

        let mut rgba = vec![0u8; (src_w as usize) * (src_h as usize) * 4];
        for (src, dst) in bgra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        Ok(rgba)
    }
}

/// True when any sampled pixel is brighter than near-black. Used to avoid
/// latching a freshly restored window's zero-filled bitmap before its first
/// frame has been painted.
#[cfg_attr(not(test), allow(dead_code))]
fn rgba_has_content(rgba: &[u8]) -> bool {
    if rgba.len() < 4 {
        return false;
    }
    let pixels = rgba.len() / 4;
    let step = (pixels / 4096).max(1);
    let mut index = 0;
    while index < pixels {
        let base = index * 4;
        let peak = rgba[base].max(rgba[base + 1]).max(rgba[base + 2]);
        if peak > 6 {
            return true;
        }
        index += step;
    }
    false
}

fn capture_visible_window(hwnd: HWND, max_w: u32, max_h: u32) -> Result<WindowThumbnail, u32> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|error| error.code().0 as u32)?;
    let src_w = (rect.right - rect.left).max(0) as u32;
    let src_h = (rect.bottom - rect.top).max(0) as u32;
    if !valid_source_size(src_w, src_h) {
        return Err(87);
    }
    let rgba = capture_rect_rgba(hwnd, src_w, src_h)?;
    encode_thumbnail(&rgba, src_w, src_h, max_w, max_h, false)
}

fn capture_minimized_window(_hwnd: HWND, _max_w: u32, _max_h: u32) -> Result<WindowThumbnail, u32> {
    // A minimized window has no composited surface for PrintWindow; restoring
    // it (even off-screen) makes the real window flash. Callers use the DWM
    // thumbnail host for full-size minimized previews instead.
    Err(MINIMIZED_THUMB_UNSUPPORTED)
}

/// Captures `target_hwnd` with `PrintWindow(PW_RENDERFULLCONTENT)` and returns
/// a PNG scaled to fit within `max_w` × `max_h`. Safe to call from a worker
/// thread; returns the raw Win32 error code on failure.
///
/// For minimized windows this briefly restores the window off-screen without
/// activation and then restores its minimized state; the returned thumbnail
/// has `minimized == true` and should be treated as a static frozen frame.
pub fn capture_window_thumbnail(
    target_hwnd: isize,
    max_w: u32,
    max_h: u32,
) -> Result<WindowThumbnail, u32> {
    if target_hwnd == 0 || max_w == 0 || max_h == 0 {
        return Err(87);
    }
    let hwnd = HWND(target_hwnd as *mut c_void);
    if is_window_minimized(target_hwnd) {
        capture_minimized_window(hwnd, max_w, max_h)
    } else {
        capture_visible_window(hwnd, max_w, max_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_dimensions_preserves_aspect_and_bounds() {
        assert_eq!(fit_dimensions(1920, 1080, 280, 150), (267, 150));
        assert_eq!(fit_dimensions(800, 600, 280, 150), (200, 150));
        assert_eq!(fit_dimensions(120, 80, 280, 150), (120, 80));
        assert_eq!(fit_dimensions(0, 80, 280, 150), (0, 0));
    }

    #[test]
    fn bilinear_scale_averages_four_corners() {
        // 2x2 with values 0, 100, 200, 300 in red -> 1x1 average 150.
        let src = [
            0, 0, 0, 255, 100, 100, 100, 255, 200, 200, 200, 255, 255, 255, 255, 255,
        ];
        let scaled = scale_rgba_bilinear(&src, 2, 2, 1, 1);
        assert_eq!(scaled.len(), 4);
        assert_eq!(scaled[3], 255);
        assert!(scaled[0] >= 100 && scaled[0] <= 200, "scaled={scaled:?}");
        let same = scale_rgba_bilinear(&src, 2, 2, 2, 2);
        assert_eq!(same, src);
        // Truncated buffers are rejected rather than panicking.
        assert!(scale_rgba_bilinear(&src[..8], 2, 2, 1, 1).is_empty());
    }

    #[test]
    fn png_encoding_produces_valid_signature() {
        let png = encode_png(1, 1, &[10, 20, 30, 255]).expect("png");
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 13, 10, 26, 10]);
    }

    #[test]
    fn blank_detection_rejects_zero_bitmap_and_accepts_painted_pixels() {
        let mut blank = vec![0u8; 64 * 64 * 4];
        for pixel in blank.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        assert!(!rgba_has_content(&blank));
        assert!(!rgba_has_content(&[]));
        blank[(64 * 32 + 32) * 4] = 24;
        assert!(rgba_has_content(&blank));
    }

    #[test]
    fn thumbnail_flags_minimized_invariant() {
        // Encode path is shared; verify the flag only travels through the
        // minimized branch contract by checking the struct shape directly.
        let thumb = encode_thumbnail(&[1, 2, 3, 255], 1, 1, 1, 1, true).expect("thumb");
        assert!(thumb.minimized);
        let thumb = encode_thumbnail(&[1, 2, 3, 255], 1, 1, 1, 1, false).expect("thumb");
        assert!(!thumb.minimized);
    }
}
