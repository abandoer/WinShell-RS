//! AppBar work-area reservation (P4a): documented `SHAppBarMessage` wrapper
//! used by the shell-host taskbar when it runs as a real shell component.
//!
//! Pure rectangle helpers (`desired_dock_rect`, `adjust_queried_rect`) are
//! unit-tested without a running shell; `register()` gracefully returns
//! `AppBarError::Unavailable` on desktops without a shell/explorer (such as
//! the isolated test desktop).

#![cfg(windows)]

use std::fmt;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    ABM_SETSTATE, ABM_WINDOWPOSCHANGED, ABS_ALWAYSONTOP, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
use windows::core::PCWSTR;

use crate::shell_windows::{ScreenRect, primary_screen_rect};

/// Screen edge a taskbar/appbar docks to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockEdge {
    Left,
    Top,
    Right,
    Bottom,
}

impl DockEdge {
    pub fn abe(self) -> u32 {
        match self {
            DockEdge::Left => ABE_LEFT,
            DockEdge::Top => ABE_TOP,
            DockEdge::Right => ABE_RIGHT,
            DockEdge::Bottom => ABE_BOTTOM,
        }
    }

    pub fn is_horizontal(self) -> bool {
        matches!(self, DockEdge::Top | DockEdge::Bottom)
    }

    pub fn label(self) -> &'static str {
        match self {
            DockEdge::Left => "left",
            DockEdge::Top => "top",
            DockEdge::Right => "right",
            DockEdge::Bottom => "bottom",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bottom" | "下" | "底部" => Some(DockEdge::Bottom),
            "top" | "上" | "顶部" => Some(DockEdge::Top),
            "left" | "left-edge" | "左" | "左侧" => Some(DockEdge::Left),
            "right" | "right-edge" | "右" | "右侧" => Some(DockEdge::Right),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppBarError {
    /// `ABM_NEW` returned FALSE — no shell AppBar service on this desktop.
    Unavailable,
    /// `ABM_SETPOS` returned FALSE after registration.
    SetPosFailed,
}

impl fmt::Display for AppBarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppBarError::Unavailable => write!(
                f,
                "{}",
                win_locale::tr_format!("AppBar 服务不可用（当前桌面可能没有 Shell）")
            ),
            AppBarError::SetPosFailed => {
                write!(f, "{}", win_locale::tr_format!("AppBar 工作区设置失败"))
            }
        }
    }
}

impl std::error::Error for AppBarError {}

/// Message id used for AppBar notifications to the taskbar window
/// (`ABN_POSCHANGED`, `ABN_STATECHANGE`, ...).
pub fn appbar_callback_message() -> u32 {
    let name: Vec<u16> = "WinShellRsAppBarCallback\0".encode_utf16().collect();
    unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
}

/// Rectangle a bar of `thickness` would occupy on `edge` of `screen` before
/// consulting other AppBars.
pub fn desired_dock_rect(screen: ScreenRect, edge: DockEdge, thickness: i32) -> ScreenRect {
    let t = thickness.max(1);
    match edge {
        DockEdge::Bottom => ScreenRect {
            left: screen.left,
            top: (screen.bottom - t).max(screen.top),
            right: screen.right,
            bottom: screen.bottom,
        },
        DockEdge::Top => ScreenRect {
            left: screen.left,
            top: screen.top,
            right: screen.right,
            bottom: (screen.top + t).min(screen.bottom),
        },
        DockEdge::Left => ScreenRect {
            left: screen.left,
            top: screen.top,
            right: (screen.left + t).min(screen.right),
            bottom: screen.bottom,
        },
        DockEdge::Right => ScreenRect {
            left: (screen.right - t).max(screen.left),
            top: screen.top,
            right: screen.right,
            bottom: screen.bottom,
        },
    }
}

/// After `ABM_QUERYPOS` shrinks the requested rectangle to avoid existing
/// AppBars, re-assert the bar's own thickness on the docked edge while
/// keeping the queried position along the edge.
pub fn adjust_queried_rect(
    queried: ScreenRect,
    edge: DockEdge,
    thickness: i32,
    screen: ScreenRect,
) -> ScreenRect {
    let mut rc = ScreenRect {
        left: queried.left.max(screen.left),
        top: queried.top.max(screen.top),
        right: queried.right.min(screen.right),
        bottom: queried.bottom.min(screen.bottom),
    };
    if rc.width() <= 0 || rc.height() <= 0 {
        return desired_dock_rect(screen, edge, thickness);
    }
    let t = thickness.max(1);
    match edge {
        DockEdge::Bottom => {
            rc.bottom = rc.bottom.clamp(screen.top + t, screen.bottom);
            rc.top = (rc.bottom - t).max(screen.top);
        }
        DockEdge::Top => {
            rc.top = rc.top.clamp(screen.top, screen.bottom - t);
            rc.bottom = (rc.top + t).min(screen.bottom);
        }
        DockEdge::Left => {
            rc.left = rc.left.clamp(screen.left, screen.right - t);
            rc.right = (rc.left + t).min(screen.right);
        }
        DockEdge::Right => {
            rc.right = rc.right.clamp(screen.left + t, screen.right);
            rc.left = (rc.right - t).max(screen.left);
        }
    }
    rc
}

fn rect_to_win(rc: ScreenRect) -> RECT {
    RECT {
        left: rc.left,
        top: rc.top,
        right: rc.right,
        bottom: rc.bottom,
    }
}

fn rect_from_win(rc: RECT) -> ScreenRect {
    ScreenRect {
        left: rc.left,
        top: rc.top,
        right: rc.right,
        bottom: rc.bottom,
    }
}

/// Registered AppBar reservation. Dropping it sends `ABM_REMOVE`.
pub struct AppBarReservation {
    data: APPBARDATA,
    edge: DockEdge,
    thickness: i32,
    active: bool,
}

impl AppBarReservation {
    pub fn edge(&self) -> DockEdge {
        self.edge
    }

    pub fn thickness(&self) -> i32 {
        self.thickness
    }

    /// Toggles the shell auto-hide state flag via `ABM_SETSTATE`.
    pub fn set_auto_hide(&self, auto_hide: bool) -> bool {
        if !self.active {
            return false;
        }
        let mut data = self.data;
        // ABS_AUTOHIDE is combined with ABS_ALWAYSONTOP, matching the shell's
        // normal two-state AppBar flags (see AppBarSetState).
        data.lParam = LPARAM(if auto_hide {
            (ABS_AUTOHIDE | ABS_ALWAYSONTOP) as isize
        } else {
            ABS_ALWAYSONTOP as isize
        });
        unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) != 0 }
    }

    /// Notifies the shell that this AppBar moved/resized (`ABM_WINDOWPOSCHANGED`).
    pub fn notify_window_pos_changed(&self) -> bool {
        if !self.active {
            return false;
        }
        let mut data = self.data;
        data.lParam = LPARAM(0);
        unsafe { SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut data) != 0 }
    }
}

impl Drop for AppBarReservation {
    fn drop(&mut self) {
        if self.active {
            let mut data = self.data;
            let _ = unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
            self.active = false;
        }
    }
}

/// Registers a taskbar window as an AppBar on `edge` of the primary screen:
/// `ABM_NEW` → `ABM_QUERYPOS` → edge re-assert → `ABM_SETPOS`.
pub fn register_appbar(
    hwnd: isize,
    edge: DockEdge,
    thickness: i32,
    callback_message: u32,
) -> Result<(AppBarReservation, ScreenRect), AppBarError> {
    if hwnd == 0 {
        return Err(AppBarError::Unavailable);
    }
    let handle = HWND(hwnd as *mut core::ffi::c_void);
    let screen = primary_screen_rect();
    let desired = desired_dock_rect(screen, edge, thickness);
    let mut data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: handle,
        uCallbackMessage: callback_message,
        uEdge: edge.abe(),
        rc: rect_to_win(desired),
        lParam: LPARAM(0),
    };
    let registered = unsafe { SHAppBarMessage(ABM_NEW, &mut data) };
    if registered == 0 {
        return Err(AppBarError::Unavailable);
    }

    data.rc = rect_to_win(desired);
    let queried = if unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) } != 0 {
        adjust_queried_rect(rect_from_win(data.rc), edge, thickness, screen)
    } else {
        desired
    };
    data.rc = rect_to_win(queried);
    let positioned = unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) };
    if positioned == 0 {
        let mut remove_data = data;
        remove_data.lParam = LPARAM(0);
        let _ = unsafe { SHAppBarMessage(ABM_REMOVE, &mut remove_data) };
        return Err(AppBarError::SetPosFailed);
    }

    let reservation = AppBarReservation {
        data,
        edge,
        thickness: thickness.max(1),
        active: true,
    };
    Ok((reservation, queried))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> ScreenRect {
        ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    }

    #[test]
    fn desired_rects_for_all_edges() {
        let s = screen();
        assert_eq!(
            desired_dock_rect(s, DockEdge::Bottom, 48),
            ScreenRect {
                left: 0,
                top: 1032,
                right: 1920,
                bottom: 1080
            }
        );
        assert_eq!(
            desired_dock_rect(s, DockEdge::Top, 48),
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 48
            }
        );
        assert_eq!(
            desired_dock_rect(s, DockEdge::Left, 64),
            ScreenRect {
                left: 0,
                top: 0,
                right: 64,
                bottom: 1080
            }
        );
        assert_eq!(
            desired_dock_rect(s, DockEdge::Right, 64),
            ScreenRect {
                left: 1856,
                top: 0,
                right: 1920,
                bottom: 1080
            }
        );
        assert_eq!(DockEdge::Bottom.abe(), ABE_BOTTOM);
        assert_eq!(DockEdge::Top.abe(), ABE_TOP);
        assert_eq!(DockEdge::parse("TOP"), Some(DockEdge::Top));
        assert_eq!(DockEdge::parse("底部"), Some(DockEdge::Bottom));
        assert!(DockEdge::parse("diagonal").is_none());
    }

    #[test]
    fn queried_rect_reasserts_edge_thickness_after_collision() {
        let s = screen();
        // Existing bottom taskbar shrank the queried rect to y=0..1032;
        // our new bottom bar should sit just above it (984..1032).
        let queried = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        assert_eq!(
            adjust_queried_rect(queried, DockEdge::Bottom, 48, s),
            ScreenRect {
                left: 0,
                top: 984,
                right: 1920,
                bottom: 1032
            }
        );
        // Existing top bar occupies 0..48; our top bar sits below it (48..96).
        let queried_top = ScreenRect {
            left: 0,
            top: 48,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(
            adjust_queried_rect(queried_top, DockEdge::Top, 48, s),
            ScreenRect {
                left: 0,
                top: 48,
                right: 1920,
                bottom: 96
            }
        );
        // Left/right edges analogous.
        let queried_left = ScreenRect {
            left: 64,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(
            adjust_queried_rect(queried_left, DockEdge::Left, 64, s).right,
            128
        );
        let queried_right = ScreenRect {
            left: 0,
            top: 0,
            right: 1856,
            bottom: 1080,
        };
        assert_eq!(
            adjust_queried_rect(queried_right, DockEdge::Right, 64, s).left,
            1792
        );
    }

    #[test]
    fn invalid_queried_rect_falls_back_to_desired() {
        let s = screen();
        let empty = ScreenRect {
            left: 0,
            top: 500,
            right: 0,
            bottom: 500,
        };
        assert_eq!(
            adjust_queried_rect(empty, DockEdge::Bottom, 48, s),
            desired_dock_rect(s, DockEdge::Bottom, 48)
        );
    }

    #[test]
    fn thickness_is_clamped_to_screen() {
        let s = screen();
        let r = desired_dock_rect(s, DockEdge::Bottom, 99999);
        assert_eq!(r.top, 0);
        assert_eq!(r.height(), 1080);
        let r = desired_dock_rect(s, DockEdge::Left, -5);
        assert_eq!(r.width(), 1);
    }

    #[test]
    fn screen_offset_origin_is_respected() {
        let s = ScreenRect {
            left: 100,
            top: 50,
            right: 2020,
            bottom: 1130,
        };
        let r = desired_dock_rect(s, DockEdge::Bottom, 48);
        assert_eq!(r.left, 100);
        assert_eq!(r.right, 2020);
        assert_eq!(r.top, 1082);
        assert_eq!(r.bottom, 1130);
    }

    #[test]
    fn callback_message_is_registerable() {
        // RegisterWindowMessageW succeeds for any unique string on Windows.
        assert_ne!(appbar_callback_message(), 0);
    }
}
