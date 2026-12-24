//! Invisible top-level owner window for native system popup menus that are
//! shown on a worker thread. `TrackPopupMenuEx` enters a modal message loop
//! and must never run on the GPUI UI thread (re-entering the window procedure
//! while GPUI borrows its `App` state aborts the process). Passing a hidden
//! owner created on the worker thread keeps the menu fully isolated from the
//! GPUI window, while still giving the menu a foreground owner so clicking
//! outside dismisses it.
//!
//! Reliability notes:
//! * The owner uses a registered top-level window class instead of `STATIC`:
//!   standard controls do not reliably accept activation, so
//!   `SetForegroundWindow` could fail and the menu closed immediately or
//!   ignored repeated right-clicks.
//! * Only one native menu may be open per process. A second request cancels
//!   the previous owner first (`WM_CANCELMODE` + fallback `WM_CLOSE`) so
//!   repeated taskbar/desktop right-clicks cannot race two modal menu loops.

#![cfg(windows)]

use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IsWindow, LWA_ALPHA,
    PostMessageW, RegisterClassW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_CANCELMODE,
    WM_CLOSE, WNDCLASS_STYLES, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

static ACTIVE_OWNER: AtomicIsize = AtomicIsize::new(0);
static CLASS_NAME: OnceLock<Vec<u16>> = OnceLock::new();
static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

unsafe extern "system" fn popup_owner_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn class_name() -> &'static [u16] {
    CLASS_NAME.get_or_init(|| wide("WinShellNativeMenuOwner"))
}

fn ensure_class_registered() {
    CLASS_REGISTERED.get_or_init(|| {
        let Ok(instance) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let class = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(popup_owner_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance.into(),
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: PCWSTR(class_name().as_ptr()),
        };
        // A duplicate registration returns 0 with ERROR_CLASS_ALREADY_EXISTS,
        // which is fine: the class still exists in this process.
        let _ = unsafe { RegisterClassW(&class) };
    });
}

fn cancel_active_owner() {
    let previous = ACTIVE_OWNER.load(Ordering::Acquire);
    if previous == 0 {
        return;
    }
    let previous_hwnd = HWND(previous as *mut core::ffi::c_void);
    if unsafe { IsWindow(Some(previous_hwnd)).as_bool() } {
        let _ = unsafe { PostMessageW(Some(previous_hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0)) };
    }
    let first_deadline = Instant::now() + Duration::from_millis(70);
    while ACTIVE_OWNER.load(Ordering::Acquire) == previous && Instant::now() < first_deadline {
        std::thread::sleep(Duration::from_millis(3));
    }
    if ACTIVE_OWNER.load(Ordering::Acquire) == previous {
        if unsafe { IsWindow(Some(previous_hwnd)).as_bool() } {
            let _ = unsafe { PostMessageW(Some(previous_hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        let second_deadline = Instant::now() + Duration::from_millis(120);
        while ACTIVE_OWNER.load(Ordering::Acquire) == previous && Instant::now() < second_deadline {
            std::thread::sleep(Duration::from_millis(3));
        }
    }
    let _ = ACTIVE_OWNER.compare_exchange(previous, 0, Ordering::AcqRel, Ordering::Acquire);
}

pub(crate) struct PopupMenuOwner(HWND);

impl PopupMenuOwner {
    /// Creates a 1×1 fully transparent topmost popup at the menu anchor on the
    /// calling thread and brings it to the foreground. Returns `None` when the
    /// window cannot be created.
    pub(crate) fn create(screen_x: i32, screen_y: i32) -> Option<Self> {
        ensure_class_registered();
        cancel_active_owner();
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                PCWSTR(class_name().as_ptr()),
                w!(""),
                WS_POPUP,
                screen_x,
                screen_y,
                1,
                1,
                None,
                None,
                Some(module.into()),
                None,
            )
        }
        .ok()?;
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                screen_x,
                screen_y,
                1,
                1,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(hwnd);
        }
        ACTIVE_OWNER.store(hwnd.0 as isize, Ordering::Release);
        Some(Self(hwnd))
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.0
    }
}

impl Drop for PopupMenuOwner {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
        let _ = ACTIVE_OWNER.compare_exchange(
            self.0.0 as isize,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

unsafe extern "system" {
    fn LoadLibraryW(filename: *const u16) -> *mut core::ffi::c_void;
    fn GetProcAddress(module: *mut core::ffi::c_void, name: *const u8) -> *mut core::ffi::c_void;
}

/// Switches native Win32 popup menus in this process to the dark Fluent theme
/// (uxtheme ordinals 135 `SetPreferredAppMode`, 136 `FlushMenuThemes`,
/// 133 `AllowDarkModeForWindow`). Windows 11 22H2+ honours these ordinals;
/// on builds where they are unavailable the call is a no-op and menus simply
/// keep their default look.
pub(crate) unsafe fn enable_dark_native_menus(owner: HWND) {
    let dll: Vec<u16> = "uxtheme.dll"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let module = unsafe { LoadLibraryW(dll.as_ptr()) };
    if module.is_null() {
        return;
    }
    let ordinal = |ord: usize| -> *mut core::ffi::c_void {
        unsafe { GetProcAddress(module, ord as *const u8) }
    };
    let set_mode = ordinal(135);
    if !set_mode.is_null() {
        let f: unsafe extern "system" fn(i32) -> i32 = unsafe { std::mem::transmute(set_mode) };
        // PreferredAppMode::ForceDark = 2
        let _ = unsafe { f(2) };
    }
    let flush = ordinal(136);
    if !flush.is_null() {
        let f: unsafe extern "system" fn() = unsafe { std::mem::transmute(flush) };
        unsafe { f() };
    }
    let allow = ordinal(133);
    if !allow.is_null() {
        let f: unsafe extern "system" fn(HWND, i32) -> i32 = unsafe { std::mem::transmute(allow) };
        let _ = unsafe { f(owner, 1) };
    }
    let set_theme = unsafe { GetProcAddress(module, c"SetWindowTheme".as_ptr().cast()) };
    if !set_theme.is_null() {
        let theme: Vec<u16> = "DarkMode_Explorer"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let f: unsafe extern "system" fn(HWND, *const u16, *const u16) -> i32 =
            unsafe { std::mem::transmute(set_theme) };
        let _ = unsafe { f(owner, theme.as_ptr(), std::ptr::null()) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
