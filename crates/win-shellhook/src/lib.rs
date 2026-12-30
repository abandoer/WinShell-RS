//! Native `WH_SHELL` attention bridge.
//!
//! When Explorer is replaced by WinShell, `RegisterShellHookWindow` no longer
//! receives `HSHELL_FLASH`: Explorer is the component that normally relays
//! those notifications. The OS still broadcasts `WH_SHELL` events to hook
//! procedures, and `FlashWindowEx` / `FlashWindow` produces an
//! `HSHELL_REDRAW` callback whose `lParam` (`fNewFlash`) is non-zero while the
//! window is requesting attention.
//!
//! This tiny DLL turns that callback into the same `SHELLHOOK` message the host
//! already understands (`wParam = HSHELL_FLASH`, `lParam = window handle`),
//! posting it to WinShell's hidden `Shell_TrayWnd` protocol window
//! (`WinShellRsTrayProtocol`). It intentionally contains no UI and no
//! allocations so it is safe to load into arbitrary application processes.

#![cfg_attr(target_pointer_width = "32", no_std)]
#![allow(non_snake_case)]

#[cfg(target_pointer_width = "32")]
use core::ffi::c_void;
#[cfg(target_pointer_width = "32")]
use core::panic::PanicInfo;
#[cfg(target_pointer_width = "32")]
use core::sync::atomic::{AtomicU32, Ordering};
#[cfg(not(target_pointer_width = "32"))]
use std::ffi::c_void;
#[cfg(not(target_pointer_width = "32"))]
use std::sync::atomic::{AtomicU32, Ordering};

type Hwnd = isize;

const HSHELL_REDRAW: i32 = 6;
const HSHELL_FLASH: usize = 0x8006;

const fn wide<const N: usize>(input: &str) -> [u16; N] {
    let bytes = input.as_bytes();
    let mut out = [0u16; N];
    let mut index = 0;
    while index < bytes.len() && index < N {
        out[index] = bytes[index] as u16;
        index += 1;
    }
    out
}

const SHELLHOOK: [u16; 10] = wide("SHELLHOOK");
const TRAY_CLASS: [u16; 14] = wide("Shell_TrayWnd");
const TRAY_TITLE: [u16; 23] = wide("WinShellRsTrayProtocol");

static SHELLHOOK_MESSAGE: AtomicU32 = AtomicU32::new(0);

#[link(name = "user32")]
unsafe extern "system" {
    fn CallNextHookEx(hhook: *mut c_void, code: i32, wparam: usize, lparam: isize) -> isize;
    fn FindWindowW(class_name: *const u16, window_name: *const u16) -> Hwnd;
    fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
}

#[cfg(target_pointer_width = "32")]
#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    loop {}
}

/// `WH_SHELL` hook procedure installed by `win-shell-host.exe` or its 32-bit helper.
///
/// `FlashWindowEx` / `FlashWindow` emits `HSHELL_REDRAW` with a non-zero
/// `lParam` (`fNewFlash`). Other redraw notifications (title/label changes)
/// carry `lParam == 0`. Only the attention signal is forwarded to WinShell's
/// tray protocol window; every callback is passed on to the next hook.
#[unsafe(no_mangle)]
pub extern "system" fn wh_shell_proc(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == HSHELL_REDRAW && lparam != 0 && wparam != 0 {
        let mut message = SHELLHOOK_MESSAGE.load(Ordering::Relaxed);
        if message == 0 {
            message = unsafe { RegisterWindowMessageW(SHELLHOOK.as_ptr()) };
            if message != 0 {
                SHELLHOOK_MESSAGE.store(message, Ordering::Relaxed);
            }
        }
        if message != 0 {
            let sink = unsafe { FindWindowW(TRAY_CLASS.as_ptr(), TRAY_TITLE.as_ptr()) };
            if sink != 0 {
                unsafe {
                    PostMessageW(sink, message, HSHELL_FLASH, wparam as isize);
                }
            }
        }
    }
    unsafe { CallNextHookEx(core::ptr::null_mut(), code, wparam, lparam) }
}
