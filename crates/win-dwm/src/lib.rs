//! Documented Desktop Window Manager (DWM) wrappers used by the shell's windows.
//!
//! Design rules:
//! - Only documented Win32 attributes live here (no undocumented composition structs).
//! - Windows 10 does not understand `DWMWA_SYSTEMBACKDROP_TYPE`; callers receive an
//!   error and are expected to fall back to an opaque window (`Backdrop::None`).
//! - This crate owns no policy about *when* to use which material; that belongs to
//!   `winui-core` so every app resolves materials the same way.

#![cfg(windows)]

use core::ffi::c_void;
use core::mem::size_of;

use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TABBEDWINDOW,
    DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::core::Result;

/// Sentinel colour used by DWM to mean "let the system decide".
pub const COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
/// Sentinel colour used by DWM to suppress drawing the border.
pub const COLOR_NONE: u32 = 0xFFFF_FFFE;

/// System backdrop materials exposed through `DWMWA_SYSTEMBACKDROP_TYPE`
/// (Windows 11 build 22621 and later).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Backdrop {
    /// `DWMSBT_NONE`: no system-drawn material.
    None = 1,
    /// `DWMSBT_MAINWINDOW`: Mica, for long-lived windows.
    Mica = 2,
    /// `DWMSBT_TRANSIENTWINDOW`: Desktop Acrylic, for transient surfaces
    /// such as flyouts, menus and the Start surface.
    Acrylic = 3,
    /// `DWMSBT_TABBEDWINDOW`: Mica Alt ("Tabbed"), for tabbed windows.
    MicaAlt = 4,
}

impl Backdrop {
    /// A short, human-readable name for diagnostics and settings UI.
    pub const fn label(self) -> &'static str {
        match self {
            Backdrop::None => "None",
            Backdrop::Mica => "Mica",
            Backdrop::Acrylic => "Desktop Acrylic",
            Backdrop::MicaAlt => "Mica Alt",
        }
    }

    /// Maps a raw `DWM_SYSTEMBACKDROP_TYPE` value read back from DWM.
    pub const fn from_raw(value: i32) -> Option<Self> {
        match value {
            1 => Some(Backdrop::None),
            2 => Some(Backdrop::Mica),
            3 => Some(Backdrop::Acrylic),
            4 => Some(Backdrop::MicaAlt),
            _ => None,
        }
    }

    fn raw(self) -> DWM_SYSTEMBACKDROP_TYPE {
        match self {
            Backdrop::None => DWMSBT_NONE,
            Backdrop::Mica => DWMSBT_MAINWINDOW,
            Backdrop::Acrylic => DWMSBT_TRANSIENTWINDOW,
            Backdrop::MicaAlt => DWMSBT_TABBEDWINDOW,
        }
    }
}

/// Window corner rounding preference (`DWMWA_WINDOW_CORNER_PREFERENCE`, Win11 22000+).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CornerPreference {
    /// Let DWM decide (default).
    Default = 0,
    /// Never round.
    DoNotRound = 1,
    /// Small radius (8 px class on Windows 11).
    Round = 2,
    /// Smaller radius used for compact flyouts.
    RoundSmall = 3,
}

unsafe fn set_attr<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: &T) -> Result<()> {
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            value as *const T as *const c_void,
            size_of::<T>() as u32,
        )
    }
}

unsafe fn get_attr<T>(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE) -> Result<T> {
    let mut value = core::mem::MaybeUninit::<T>::zeroed();
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            attribute,
            value.as_mut_ptr() as *mut c_void,
            size_of::<T>() as u32,
        )?;
        Ok(value.assume_init())
    }
}

/// Applies a system backdrop material. Returns the DWM error on Windows 10
/// (or Windows 11 before build 22621) where the attribute is not supported.
pub fn set_backdrop(hwnd: HWND, backdrop: Backdrop) -> Result<()> {
    let raw = backdrop.raw();
    unsafe { set_attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &raw) }
}

/// Reads back the system backdrop material currently applied to a window.
pub fn get_backdrop(hwnd: HWND) -> Result<Backdrop> {
    let raw: DWM_SYSTEMBACKDROP_TYPE = unsafe { get_attr(hwnd, DWMWA_SYSTEMBACKDROP_TYPE) }?;
    Ok(Backdrop::from_raw(raw.0).unwrap_or(Backdrop::None))
}

/// Switches the non-client frame (title bar, borders) between dark and light colours.
pub fn set_dark_mode(hwnd: HWND, dark: bool) -> Result<()> {
    // `DWMWA_USE_IMMERSIVE_DARK_MODE` takes a Win32 BOOL, which is a 4-byte integer.
    let value: i32 = i32::from(dark);
    unsafe { set_attr(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &value) }
}

/// Sets the corner preference for the window frame (Windows 11 22000+).
pub fn set_corner_preference(hwnd: HWND, preference: CornerPreference) -> Result<()> {
    let value = preference as i32;
    unsafe { set_attr(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &value) }
}

/// Overrides the 1 px window border colour. Use `COLOR_DEFAULT` or `COLOR_NONE`.
pub fn set_border_color(hwnd: HWND, color: Option<u32>) -> Result<()> {
    let value = COLORREF(color.unwrap_or(COLOR_DEFAULT));
    unsafe { set_attr(hwnd, DWMWA_BORDER_COLOR, &value) }
}

/// Overrides the caption (title bar) background colour. `None` restores the default.
pub fn set_caption_color(hwnd: HWND, color: Option<u32>) -> Result<()> {
    let value = COLORREF(color.unwrap_or(COLOR_DEFAULT));
    unsafe { set_attr(hwnd, DWMWA_CAPTION_COLOR, &value) }
}

/// Overrides the caption text colour. `None` restores the default.
pub fn set_text_color(hwnd: HWND, color: Option<u32>) -> Result<()> {
    let value = COLORREF(color.unwrap_or(COLOR_DEFAULT));
    unsafe { set_attr(hwnd, DWMWA_TEXT_COLOR, &value) }
}

/// Enables or disables DWM's use of the alpha channel in the window's redirection
/// bitmap (`DWMWA_REDIRECTIONBITMAP_ALPHA`, attribute 39, Windows 11 build 26100+).
///
/// When enabled the window surface must carry premultiplied alpha per pixel, which is
/// what lets a GDI/Direct2D redirection surface reveal the system backdrop underneath.
/// Not present in all SDK projections, so the numeric attribute id is used.
pub fn set_redirection_bitmap_alpha(hwnd: HWND, enabled: bool) -> Result<()> {
    let value: i32 = i32::from(enabled);
    unsafe { set_attr(hwnd, DWMWINDOWATTRIBUTE(39), &value) }
}

/// Extends the DWM frame over the whole client area so an unpainted client surface
/// shows the system backdrop behind it.
///
/// Callers must not paint an opaque background (no class brush; handle
/// `WM_ERASEBKGND` by returning non-zero) or the material stays hidden.
pub fn extend_frame_into_client_area(hwnd: HWND) -> Result<()> {
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) }
}

#[cfg(test)]
mod tests {
    use super::Backdrop;

    #[test]
    fn backdrop_round_trips_raw_values() {
        for backdrop in [
            Backdrop::None,
            Backdrop::Mica,
            Backdrop::Acrylic,
            Backdrop::MicaAlt,
        ] {
            assert_eq!(Backdrop::from_raw(backdrop as i32), Some(backdrop));
        }
        assert_eq!(Backdrop::from_raw(0), None);
        assert_eq!(Backdrop::from_raw(99), None);
    }
}
