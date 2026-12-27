//! DWM-backed taskbar preview thumbnails.
//!
//! `PrintWindow` cannot capture a minimized window's composited pixels, and
//! temporarily restoring a minimized window (even off-screen) makes the real
//! window flash at its original position. Windows' own taskbar previews use
//! DWM thumbnails, which keep the last composed frame of a minimized window at
//! its full size and update live for visible windows. This module hosts such a
//! thumbnail in a small click-through native popup window owned by the GPUI
//! preview card. The popup is deliberately not `WS_EX_LAYERED`, since DWM does
//! not render thumbnails into layered destination windows.

#![cfg(windows)]

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, EndPaint, FillRect, GetMonitorInfoW, HBRUSH, HDC,
    HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GWLP_HWNDPARENT, GetClientRect, GetWindowLongPtrW,
    HTTRANSPARENT, IsWindow, IsWindowVisible, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WINDOW_EX_STYLE, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR};

use crate::shell_windows::ScreenRect;

/// Window title of the native thumbnail host (used by verification tools).
pub const PREVIEW_THUMB_TITLE: &str = "WinShellTaskbarPreviewThumb";
const PREVIEW_THUMB_CLASS: &str = "WinShellDwmThumbHost";
const THUMB_BG_RGB: u32 = 0x0d1016;
const MAX_PREVIEW_THUMB_SLOTS: usize = 8;

fn host_slots() -> &'static Mutex<Vec<isize>> {
    static HOSTS: OnceLock<Mutex<Vec<isize>>> = OnceLock::new();
    HOSTS.get_or_init(|| Mutex::new(Vec::new()))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn hwnd_from(raw: isize) -> HWND {
    HWND(raw as *mut c_void)
}

fn colorref_from_rgb(rgb: u32) -> COLORREF {
    // COLORREF is 0x00BBGGRR while theme constants are 0xRRGGBB.
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF_00) | ((rgb >> 16) & 0xFF))
}

fn fill_background(hdc: HDC, rect: &RECT) {
    if hdc.is_invalid() || rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    unsafe {
        let brush: HBRUSH = CreateSolidBrush(colorref_from_rgb(THUMB_BG_RGB));
        if !brush.is_invalid() {
            let _ = FillRect(hdc, rect, brush);
            let _ = windows::Win32::Graphics::Gdi::DeleteObject(
                windows::Win32::Graphics::Gdi::HGDIOBJ(brush.0),
            );
        }
    }
}

unsafe extern "system" fn thumb_host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_ERASEBKGND => {
            let mut rc = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
                fill_background(HDC(wparam.0 as *mut c_void), &rc);
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                let mut rc = RECT::default();
                if unsafe { GetClientRect(hwnd, &mut rc) }.is_ok() {
                    fill_background(hdc, &rc);
                }
                let _ = unsafe { EndPaint(hwnd, &ps) };
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn class_name_ptr() -> PCWSTR {
    static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
    let name = CLASS.get_or_init(|| {
        let name = wide(PREVIEW_THUMB_CLASS);
        if let Ok(module) = unsafe { GetModuleHandleW(None) } {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(thumb_host_wndproc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: PCWSTR(name.as_ptr()),
                ..Default::default()
            };
            unsafe {
                // ERROR_CLASS_ALREADY_EXISTS is harmless: the class is process-wide.
                let _ = RegisterClassExW(&wc);
            }
        }
        name
    });
    PCWSTR(name.as_ptr())
}

fn title_ptr() -> PCWSTR {
    static TITLE: OnceLock<Vec<u16>> = OnceLock::new();
    PCWSTR(TITLE.get_or_init(|| wide(PREVIEW_THUMB_TITLE)).as_ptr())
}

/// Returns the client area of `hwnd` in physical screen pixels.
pub fn client_screen_rect(hwnd: isize) -> Option<ScreenRect> {
    if hwnd == 0 {
        return None;
    }
    let handle = hwnd_from(hwnd);
    let mut rc = RECT::default();
    if unsafe { GetClientRect(handle, &mut rc) }.is_err()
        || rc.right <= rc.left
        || rc.bottom <= rc.top
    {
        return None;
    }
    let mut origin = windows::Win32::Foundation::POINT::default();
    if !unsafe { ClientToScreen(handle, &mut origin) }.as_bool() {
        return None;
    }
    Some(ScreenRect {
        left: origin.x,
        top: origin.y,
        right: origin.x + (rc.right - rc.left),
        bottom: origin.y + (rc.bottom - rc.top),
    })
}

fn ensure_live_host(owner_hwnd: isize, slot: usize) -> Result<isize, u32> {
    if slot >= MAX_PREVIEW_THUMB_SLOTS {
        return Err(87);
    }
    let mut slots = host_slots().lock().unwrap_or_else(|err| err.into_inner());
    if slots.len() <= slot {
        slots.resize(slot + 1, 0);
    }
    let existing = slots[slot];
    if existing != 0 && unsafe { IsWindow(Some(hwnd_from(existing))).as_bool() } {
        if owner_hwnd != 0 {
            let current_owner = unsafe { GetWindowLongPtrW(hwnd_from(existing), GWLP_HWNDPARENT) };
            if current_owner != owner_hwnd {
                unsafe {
                    SetWindowLongPtrW(hwnd_from(existing), GWLP_HWNDPARENT, owner_hwnd);
                }
            }
        }
        return Ok(existing);
    }
    let hinstance = unsafe { GetModuleHandleW(None) }.map_err(|error| error.code().0 as u32)?;
    let ex_style = WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0);
    let owner = if owner_hwnd != 0 {
        Some(hwnd_from(owner_hwnd))
    } else {
        None
    };
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name_ptr(),
            title_ptr(),
            WS_POPUP,
            0,
            0,
            2,
            2,
            owner,
            None,
            Some(HINSTANCE(hinstance.0)),
            None,
        )
    }
    .map_err(|error| error.code().0 as u32)?;
    slots[slot] = hwnd.0 as isize;
    Ok(slots[slot])
}

/// Returns the slot-0 native thumbnail host owned by `owner_hwnd` (the GPUI
/// preview card), kept for single-window preview callers.
pub fn ensure_preview_thumb_host(owner_hwnd: isize) -> Result<isize, u32> {
    ensure_preview_thumb_host_for(owner_hwnd, 0)
}

/// Returns the native thumbnail host for `slot`. One host window per preview
/// card allows all same-app windows to show live DWM thumbnails side by side.
/// Hosts are pooled and kept hidden until positioned into a preview card.
pub fn ensure_preview_thumb_host_for(owner_hwnd: isize, slot: usize) -> Result<isize, u32> {
    if owner_hwnd == 0 || slot >= MAX_PREVIEW_THUMB_SLOTS {
        return Err(87);
    }
    ensure_live_host(owner_hwnd, slot)
}

/// Shows and positions the native thumbnail host at physical screen bounds.
pub fn position_thumb_host(
    host_hwnd: isize,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<(), u32> {
    if host_hwnd == 0 || width <= 0 || height <= 0 {
        return Err(87);
    }
    unsafe {
        SetWindowPos(
            hwnd_from(host_hwnd),
            Some(windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST),
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        )
    }
    .map_err(|error| error.code().0 as u32)
}

/// Hides the native thumbnail host without destroying it so the next hover
/// reuses the same window (no taskbar flicker or re-registration cost).
pub fn hide_thumb_host(host_hwnd: isize) {
    if host_hwnd == 0 {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd_from(host_hwnd), SW_HIDE);
    }
}

/// Hides every pooled preview thumbnail host (all preview slots).
pub fn hide_preview_thumb_host() {
    let slots = host_slots().lock().unwrap_or_else(|err| err.into_inner());
    for &hwnd in slots.iter() {
        if hwnd != 0 && unsafe { IsWindow(Some(hwnd_from(hwnd))).as_bool() } {
            unsafe {
                let _ = ShowWindow(hwnd_from(hwnd), SW_HIDE);
            }
        }
    }
}

/// Whether the process thumbnail host is currently visible.
pub fn preview_thumb_host_visible(host_hwnd: isize) -> bool {
    host_hwnd != 0 && unsafe { IsWindowVisible(hwnd_from(host_hwnd)).as_bool() }
}

/// A DWM thumbnail registration from a source window into the native host.
///
/// Dropping the value hides and unregisters the thumbnail. The registration is
/// process-scoped, matching the same main thread that owns the host window.
pub struct DwmPreviewThumb {
    id: isize,
    source: isize,
    dest: isize,
}

// DWM thumbnail handles are plain process-scoped identifiers; the value is
// only touched from the foreground poll loop that owns the host window.
unsafe impl Send for DwmPreviewThumb {}

impl DwmPreviewThumb {
    pub fn register(dest_hwnd: isize, source_hwnd: isize) -> Result<Self, u32> {
        if dest_hwnd == 0 || source_hwnd == 0 {
            return Err(87);
        }
        let id = unsafe { DwmRegisterThumbnail(hwnd_from(dest_hwnd), hwnd_from(source_hwnd)) }
            .map_err(|error| error.code().0 as u32)?;
        Ok(Self {
            id,
            source: source_hwnd,
            dest: dest_hwnd,
        })
    }

    pub fn source_hwnd(&self) -> isize {
        self.source
    }

    pub fn dest_hwnd(&self) -> isize {
        self.dest
    }

    /// Reports the DWM thumbnail's source dimensions. For a minimized window
    /// this stays at the full window size rather than the 6×28 icon rect,
    /// which is direct evidence the thumbnail has the full page.
    pub fn source_size(&self) -> Result<(i32, i32), u32> {
        let size = unsafe { DwmQueryThumbnailSourceSize(self.id) }
            .map_err(|error| error.code().0 as u32)?;
        Ok((size.cx, size.cy))
    }

    /// Updates the destination rectangle (coordinates relative to the host
    /// window's client area), visibility, opacity, and source crop.
    pub fn show(&self, dest: RECT, opacity: u8) -> Result<(), u32> {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_OPACITY
                | windows::Win32::Graphics::Dwm::DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: dest,
            rcSource: RECT::default(),
            opacity,
            fVisible: BOOL(1),
            fSourceClientAreaOnly: BOOL(0),
        };
        unsafe { DwmUpdateThumbnailProperties(self.id, &props) }
            .map_err(|error| error.code().0 as u32)
    }

    pub fn hide(&self) {
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: windows::Win32::Graphics::Dwm::DWM_TNP_VISIBLE,
            rcDestination: RECT::default(),
            rcSource: RECT::default(),
            opacity: 0,
            fVisible: BOOL(0),
            fSourceClientAreaOnly: BOOL(0),
        };
        let _ = unsafe { DwmUpdateThumbnailProperties(self.id, &props) };
    }
}

impl Drop for DwmPreviewThumb {
    fn drop(&mut self) {
        let _ = unsafe {
            DwmUpdateThumbnailProperties(
                self.id,
                &DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: windows::Win32::Graphics::Dwm::DWM_TNP_VISIBLE,
                    rcDestination: RECT::default(),
                    rcSource: RECT::default(),
                    opacity: 0,
                    fVisible: BOOL(0),
                    fSourceClientAreaOnly: BOOL(0),
                },
            )
        };
        let _ = unsafe { DwmUnregisterThumbnail(self.id) };
    }
}

/// Returns the monitor work area for `hwnd` in physical pixels (used to
/// sanity-check thumbnail placement when cards straddle display edges).
pub fn monitor_work_rect(hwnd: isize) -> Option<ScreenRect> {
    if hwnd == 0 {
        return None;
    }
    let monitor: HMONITOR = unsafe { MonitorFromWindow(hwnd_from(hwnd), MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    Some(ScreenRect {
        left: info.rcWork.left,
        top: info.rcWork.top,
        right: info.rcWork.right,
        bottom: info.rcWork.bottom,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colorref_swaps_red_and_blue_channels() {
        let value = colorref_from_rgb(0x0d1016);
        // COLORREF 0x00BBGGRR: red first, green middle, blue high.
        assert_eq!(value.0 & 0xFF, 0x0d);
        assert_eq!((value.0 >> 8) & 0xFF, 0x10);
        assert_eq!((value.0 >> 16) & 0xFF, 0x16);
    }

    #[test]
    fn title_wide_is_nul_terminated() {
        let raw = wide(PREVIEW_THUMB_TITLE);
        assert_eq!(raw.last().copied(), Some(0));
        assert_eq!(raw.len(), PREVIEW_THUMB_TITLE.len() + 1);
    }
}
