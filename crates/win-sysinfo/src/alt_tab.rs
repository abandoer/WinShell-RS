//! Alt+Tab takeover: low-level keyboard hook that swallows the system
//! switcher and reveals the shell host's self-drawn Task View overlay.
//! The overlay stays open so the user can pick a window with the mouse
//! (Escape or the taskbar button closes it).

#![cfg(windows)]

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

const VK_TAB: u32 = 0x09;
const VK_MENU: u32 = 0x12;
const VK_LMENU: u32 = 0xA4;
const VK_RMENU: u32 = 0xA5;

static ALT_DOWN: AtomicBool = AtomicBool::new(false);
static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);

fn is_alt(vk: u32) -> bool {
    matches!(vk, VK_MENU | VK_LMENU | VK_RMENU)
}

fn alt_tab_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_TASKVIEW_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

/// Applies one low-level key event to the Alt+Tab state machine. Returns
/// `true` when the event must be swallowed (hook returns 1) so the system
/// switcher does not react; also reveals the Task View overlay on Tab down.
fn handle_alt_tab_key(vk: u32, is_up: bool) -> bool {
    if is_alt(vk) {
        ALT_DOWN.store(!is_up, Ordering::SeqCst);
        return false;
    }
    if vk == VK_TAB && ALT_DOWN.load(Ordering::SeqCst) {
        if !is_up {
            let raw = TARGET_HWND.load(Ordering::SeqCst);
            if raw != 0 {
                let hwnd = windows::Win32::Foundation::HWND(raw as *mut core::ffi::c_void);
                let ok = crate::shell_windows::set_own_window_visible(raw, true).is_ok();
                let _ =
                    unsafe { windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd) };
                alt_tab_log(&format!("panel=shown via=alt-tab target={} ok={ok}", raw));
            } else {
                alt_tab_log("alt-tab target=missing");
            }
        }
        return true;
    }
    false
}

unsafe extern "system" fn alt_tab_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if matches!(msg, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
            if handle_alt_tab_key(info.vkCode, is_up) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Runs the Alt+Tab hook message loop for `target_hwnd` until the thread exits.
pub fn run_alt_tab_hook(target_hwnd: isize) {
    if std::env::var_os("WIN_SHELL_DISABLE_ALT_TAB").is_some() {
        return;
    }
    TARGET_HWND.store(target_hwnd, Ordering::SeqCst);
    ALT_DOWN.store(false, Ordering::SeqCst);
    unsafe {
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(alt_tab_proc), None, 0) {
            Ok(hook) => hook,
            Err(err) => {
                alt_tab_log(&format!("alt-tab hook=failed error=\"{err}\""));
                return;
            }
        };
        alt_tab_log("alt-tab hook=installed");
        // Hidden-desktop verification hook: synthetic OS input on an inactive
        // desktop is dropped by Windows before reaching low-level hooks, so
        // tests may ask the hook thread to replay the exact Alt→Tab sequence
        // through the same `handle_alt_tab_key` state machine.
        if let Some(ms) = std::env::var("WIN_SHELL_ALT_TAB_SELFTEST_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|ms| *ms > 0 && *ms <= 60_000)
        {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                alt_tab_log("alt-tab selftest=begin");
                let alt = handle_alt_tab_key(VK_MENU, false);
                let tab_down = handle_alt_tab_key(VK_TAB, false);
                let tab_up = handle_alt_tab_key(VK_TAB, true);
                let alt_up = handle_alt_tab_key(VK_MENU, true);
                alt_tab_log(&format!(
                    "alt-tab selftest=end swallowed=[{alt},{tab_down},{tab_up},{alt_up}]"
                ));
            });
        }
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// Convenience for the host: finds the Task View window once and runs the hook.
pub fn start_alt_tab_for_host() {
    std::thread::spawn(|| {
        for _ in 0..200 {
            let found = crate::shell_windows::find_task_view_window();
            if let Some(hwnd) = found {
                run_alt_tab_hook(hwnd);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_tab_state_machine_swallows_tab_only_while_alt_held() {
        ALT_DOWN.store(false, Ordering::SeqCst);
        // Plain Tab and no-modifier sequences pass through untouched.
        assert!(!handle_alt_tab_key(VK_TAB, false));
        assert!(!handle_alt_tab_key(0x41, false));
        // Alt down: Tab down/up are swallowed; Alt up always passes.
        assert!(!handle_alt_tab_key(VK_LMENU, false));
        assert!(handle_alt_tab_key(VK_TAB, false));
        assert!(handle_alt_tab_key(VK_TAB, true));
        assert!(!handle_alt_tab_key(VK_LMENU, true));
        // After Alt is released Tab is no longer hijacked.
        assert!(!handle_alt_tab_key(VK_TAB, false));
        // Right Alt works the same way, and SysKey events map to same path.
        assert!(!handle_alt_tab_key(VK_RMENU, false));
        assert!(handle_alt_tab_key(VK_TAB, false));
        assert!(!handle_alt_tab_key(VK_RMENU, true));
        assert!(!handle_alt_tab_key(VK_TAB, false));
        ALT_DOWN.store(false, Ordering::SeqCst);
    }
}
