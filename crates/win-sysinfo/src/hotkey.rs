//! Global Ctrl+Shift+Esc host + single-instance support for `win-taskmgr`.
//!
//! WH_KEYBOARD_LL observes the sequence and brings the Task Manager window to
//! the foreground. When the per-user Task Manager takeover is active
//! (`win-taskmgr-install install` or the installer takeover), the user's
//! `App Paths\taskmgr.exe` entry and the resident shell guard route launches
//! to `win-shell.exe taskmgr`; the single instance mutex then focuses the
//! already running window instead of opening a second copy.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    RECT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    AttachThreadInput, CreateMutexW, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW,
    EnumWindows, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, KBDLLHOOKSTRUCT, RegisterClassW, SW_RESTORE, SW_SHOW,
    SetForegroundWindow, SetWindowsHookExW, ShowWindow, ShowWindowAsync, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_KEYDOWN, WM_KEYUP,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
};
use windows::core::{BOOL, PCWSTR};

const VK_ESCAPE: u32 = 0x1B;
const VK_SHIFT: u32 = 0x10;
const VK_CONTROL: u32 = 0x11;
const VK_LSHIFT: u32 = 0xA0;
const VK_RSHIFT: u32 = 0xA1;
const VK_LCONTROL: u32 = 0xA2;
const VK_RCONTROL: u32 = 0xA3;
const WM_HOTKEY_TRIGGER: u32 = 0x8003; // WM_APP + 3 (self-test / tray-like trigger)

static ACTIVE_HWND: AtomicIsize = AtomicIsize::new(0);
static TARGET_PID: AtomicU32 = AtomicU32::new(0);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);

/// Pure state machine for Ctrl+Shift+Esc so it can be unit-tested without input hooks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CtrlShiftEscState {
    ctrl_left: bool,
    ctrl_right: bool,
    shift_left: bool,
    shift_right: bool,
    esc_down: bool,
}

impl CtrlShiftEscState {
    pub const fn new() -> Self {
        Self {
            ctrl_left: false,
            ctrl_right: false,
            shift_left: false,
            shift_right: false,
            esc_down: false,
        }
    }
    pub const fn esc_is_down(&self) -> bool {
        self.esc_down
    }
    fn ctrl(&self) -> bool {
        self.ctrl_left || self.ctrl_right
    }
    fn shift(&self) -> bool {
        self.shift_left || self.shift_right
    }

    /// Feeds one keyboard event (`vk` is the low-level hook virtual-key code).
    /// Returns true on the Esc key-down that completes Ctrl+Shift+Esc.
    pub fn on_key(&mut self, vk: u32, is_up: bool) -> bool {
        match vk {
            VK_LCONTROL => self.ctrl_left = !is_up,
            VK_RCONTROL => self.ctrl_right = !is_up,
            VK_CONTROL => {
                self.ctrl_left = !is_up;
                self.ctrl_right = false;
            }
            VK_LSHIFT => self.shift_left = !is_up,
            VK_RSHIFT => self.shift_right = !is_up,
            VK_SHIFT => {
                self.shift_left = !is_up;
                self.shift_right = false;
            }
            VK_ESCAPE => {
                return if is_up {
                    self.esc_down = false;
                    false
                } else {
                    let trigger = !self.esc_down && self.ctrl() && self.shift();
                    self.esc_down = true;
                    trigger
                };
            }
            _ => {}
        }
        false
    }
}

static HOTKEY_STATE: Mutex<CtrlShiftEscState> = Mutex::new(CtrlShiftEscState {
    ctrl_left: false,
    ctrl_right: false,
    shift_left: false,
    shift_right: false,
    esc_down: false,
});

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Opt-in diagnostics (enabled by setting WIN_SHELL_HOTKEY_LOG to a file path).
fn debug_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_HOTKEY_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{message}");
    }
}

fn exe_basename(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

struct WindowQuery<'a> {
    class: &'a str,
    pid: u32,
    exe_name: Option<String>,
    title_contains: Option<&'a str>,
    found: HWND,
}

unsafe extern "system" fn enum_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut WindowQuery<'_>) };
    if !ctx.found.0.is_null() {
        return BOOL(0);
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if ctx.pid != 0 && pid != ctx.pid {
        return BOOL(1);
    }
    let mut cls = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut cls) };
    if len <= 0 {
        return BOOL(1);
    }
    let class = String::from_utf16_lossy(&cls[..len as usize]);
    if class != ctx.class {
        return BOOL(1);
    }
    if let Some(expected_title) = ctx.title_contains {
        let mut title = [0u16; 256];
        let title_len = unsafe { GetWindowTextW(hwnd, &mut title) };
        if title_len <= 0
            || !String::from_utf16_lossy(&title[..title_len as usize]).contains(expected_title)
        {
            return BOOL(1);
        }
    }
    let mut rect = RECT::default();
    let rect_ok = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
    debug_log(&format!(
        "enum_window candidate hwnd={:?} pid={} class={} rect_ok={} {}x{}",
        hwnd.0,
        pid,
        class,
        rect_ok,
        rect.right - rect.left,
        rect.bottom - rect.top
    ));
    if !rect_ok {
        return BOOL(1);
    }
    // Minimized windows report a tiny taskbar-sized rect, so accept them when
    // they are iconic; otherwise require a real top-level window size.
    let iconic = unsafe { IsIconic(hwnd).as_bool() };
    if !iconic && (rect.right - rect.left <= 200 || rect.bottom - rect.top <= 200) {
        return BOOL(1);
    }
    if let Some(expected) = &ctx.exe_name {
        let mut path_buf = [0u16; 1024];
        let mut path_len = path_buf.len() as u32;
        let ok = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            Ok(handle) => {
                let res = unsafe {
                    QueryFullProcessImageNameW(
                        handle,
                        PROCESS_NAME_WIN32,
                        windows::core::PWSTR(path_buf.as_mut_ptr()),
                        &mut path_len,
                    )
                };
                let _ = unsafe { CloseHandle(handle) };
                res.is_ok()
            }
            Err(_) => false,
        };
        if !ok {
            return BOOL(1);
        }
        let full = String::from_utf16_lossy(&path_buf[..path_len as usize]);
        if exe_basename(&full) != *expected {
            return BOOL(1);
        }
    }
    ctx.found = hwnd;
    BOOL(0)
}

fn find_taskmgr_window() -> HWND {
    let target = TARGET_PID.load(Ordering::SeqCst);
    let mut ctx = WindowQuery {
        class: "Zed::Window",
        pid: target,
        exe_name: None,
        title_contains: None,
        found: HWND::default(),
    };
    let res = unsafe { EnumWindows(Some(enum_window), LPARAM(&mut ctx as *mut _ as isize)) };
    debug_log(&format!(
        "find_taskmgr_window: target_pid={target} stopped_at_found={} found={:?}",
        res.is_err(),
        ctx.found.0
    ));
    ctx.found
}

fn find_window_for_current_exe() -> HWND {
    let exe = std::env::current_exe()
        .ok()
        .map(|p| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase()
        })
        .unwrap_or_else(|| crate::WIN_SHELL_EXE.to_string());
    let mut ctx = WindowQuery {
        class: "Zed::Window",
        pid: 0,
        exe_name: Some(exe),
        title_contains: Some(win_locale::tr("任务管理器")),
        found: HWND::default(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_window), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.found
}

fn activate_hwnd(hwnd: HWND) {
    if hwnd.0.is_null() {
        debug_log("activate_hwnd: null hwnd");
        return;
    }
    unsafe {
        // Foreground-lock workaround: attach input queues briefly so
        // SetForegroundWindow succeeds from the hook/helper thread.
        let cur_tid = GetCurrentThreadId();
        let target_tid = GetWindowThreadProcessId(hwnd, None);
        let fg_hwnd = GetForegroundWindow();
        let fg_tid = if !fg_hwnd.0.is_null() {
            GetWindowThreadProcessId(fg_hwnd, None)
        } else {
            0
        };
        let attach_fg = fg_tid != 0 && fg_tid != cur_tid;
        if attach_fg {
            let _ = AttachThreadInput(cur_tid, fg_tid, true);
        }
        let attach_target = target_tid != 0 && target_tid != cur_tid;
        if attach_target {
            let _ = AttachThreadInput(cur_tid, target_tid, true);
        }
        let iconic = IsIconic(hwnd).as_bool();
        if iconic {
            let ok = ShowWindow(hwnd, SW_RESTORE);
            debug_log(&format!(
                "activate_hwnd: ShowWindow(SW_RESTORE) hwnd={:?} ok={} iconic_now={}",
                hwnd.0,
                ok.as_bool(),
                IsIconic(hwnd).as_bool()
            ));
        }
        let ok_show = ShowWindow(hwnd, SW_SHOW);
        let _ = BringWindowToTop(hwnd);
        let ok_fg = SetForegroundWindow(hwnd);
        let focus_ok = SetFocus(Some(hwnd)).is_ok();
        if attach_target {
            let _ = AttachThreadInput(cur_tid, target_tid, false);
        }
        if attach_fg {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        debug_log(&format!(
            "activate_hwnd: hwnd={:?} iconic={} show={} fg={} focus={} iconic_after={}",
            hwnd.0,
            iconic,
            ok_show.as_bool(),
            ok_fg.as_bool(),
            focus_ok,
            IsIconic(hwnd).as_bool()
        ));
    }
}

/// Restores and foregrounds the Task Manager window owned by this process.
pub fn activate_taskmgr() {
    let mut raw = ACTIVE_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        TARGET_PID.store(std::process::id(), Ordering::SeqCst);
        let found = find_taskmgr_window();
        raw = found.0 as isize;
        if raw != 0 {
            ACTIVE_HWND.store(raw, Ordering::SeqCst);
        }
    }
    debug_log(&format!("activate_taskmgr: raw={raw}"));
    if raw != 0 {
        activate_hwnd(HWND(raw as *mut core::ffi::c_void));
    }
}

/// True when the Ctrl+Shift+Esc low-level hook was installed successfully.
pub fn hotkey_installed() -> bool {
    HOOK_INSTALLED.load(Ordering::SeqCst)
}

/// Restores and foregrounds an already-running window of the current exe name
/// (used by a second launch to emulate single-instance Task Manager).
pub fn focus_existing_instance() -> bool {
    let hwnd = find_window_for_current_exe();
    if hwnd.0.is_null() {
        false
    } else {
        activate_hwnd(hwnd);
        true
    }
}

unsafe extern "system" fn hotkey_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg = wparam.0 as u32;
        if matches!(msg, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let is_up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);
            let trigger = HOTKEY_STATE
                .lock()
                .map(|mut state| state.on_key(info.vkCode, is_up))
                .unwrap_or(false);
            if trigger {
                activate_taskmgr();
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn helper_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY_TRIGGER => {
            debug_log("helper_wndproc: WM_HOTKEY_TRIGGER");
            activate_taskmgr();
            LRESULT(0)
        }
        0x0010 => {
            // WM_CLOSE: exit the message loop (cleanup path for tests).
            unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn create_helper_window() -> Option<HWND> {
    let class = wide("WinShellRsTaskmgrHotkey");
    let title = wide("win-taskmgr hotkey host");
    let hmodule = unsafe { GetModuleHandleW(None) }.ok()?;
    let hinstance = HINSTANCE(hmodule.0);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(helper_wndproc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    unsafe { RegisterClassW(&wc) };
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .ok()
}

/// Starts the background keyboard hook + helper message window. The thread runs
/// for the lifetime of the process.
pub fn start_taskmgr_hotkey_host() -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || unsafe {
        TARGET_PID.store(std::process::id(), Ordering::SeqCst);
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hotkey_proc), None, 0) {
            Ok(hook) => {
                HOOK_INSTALLED.store(true, Ordering::SeqCst);
                debug_log("hotkey host: WH_KEYBOARD_LL installed");
                Some(hook)
            }
            Err(err) => {
                debug_log(&format!("hotkey host: WH_KEYBOARD_LL failed: {err}"));
                eprintln!("win-taskmgr: failed to install WH_KEYBOARD_LL hook: {err}");
                None
            }
        };
        let helper = create_helper_window();
        debug_log(&format!(
            "hotkey host: helper window created={}",
            helper.is_some()
        ));
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
        if let Some(hook) = hook {
            let _ = UnhookWindowsHookEx(hook);
        }
    })
}

/// Keeps the per-exe singleton mutex alive for the process lifetime.
pub struct SingletonGuard(HANDLE);

impl Drop for SingletonGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Acquires the session-wide Task Manager singleton mutex.
///
/// Only the Task Manager mode calls this (including `win-shell.exe taskmgr`);
/// other modes of the shared executable never acquire it.
pub fn try_singleton() -> Option<SingletonGuard> {
    let name = wide("Local\\win-shell-rs-taskmgr");
    let handle = match unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) } {
        Ok(handle) => handle,
        Err(_) => return Some(SingletonGuard(HANDLE::default())),
    };
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already {
        unsafe {
            let _ = CloseHandle(handle);
        }
        None
    } else {
        Some(SingletonGuard(handle))
    }
}

/// Test hook: returns whether a helper hotkey window exists in this process.
pub fn helper_window_exists() -> bool {
    let class = wide("WinShellRsTaskmgrHotkey");
    let found = unsafe {
        windows::Win32::UI::WindowsAndMessaging::FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null())
    };
    found.is_ok()
}

/// Test hook: posts the internal trigger message to our helper window.
pub fn post_internal_trigger() -> bool {
    let class = wide("WinShellRsTaskmgrHotkey");
    let hwnd = unsafe {
        windows::Win32::UI::WindowsAndMessaging::FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null())
    };
    match hwnd {
        Ok(hwnd) if !hwnd.0.is_null() => unsafe {
            windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(hwnd),
                WM_HOTKEY_TRIGGER,
                WPARAM(0),
                LPARAM(0),
            )
            .is_ok()
        },
        _ => false,
    }
}

/// Keeps the window-restore helper available for tests (unused wrappers avoided).
pub fn restore_process_window() -> bool {
    let hwnd = find_taskmgr_window();
    if hwnd.0.is_null() {
        false
    } else {
        unsafe {
            let _ = ShowWindowAsync(hwnd, SW_SHOW);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_shift_esc_triggers_once_per_press() {
        let mut state = CtrlShiftEscState::default();
        assert!(!state.on_key(VK_LCONTROL, false));
        assert!(!state.on_key(VK_LSHIFT, false));
        assert!(state.on_key(VK_ESCAPE, false));
        assert!(!state.on_key(VK_ESCAPE, false));
        assert!(!state.on_key(VK_ESCAPE, true));
        assert!(state.on_key(VK_ESCAPE, false));
        assert!(!state.on_key(VK_LSHIFT, true));
        assert!(!state.on_key(VK_ESCAPE, true));
        assert!(!state.on_key(VK_ESCAPE, false));
    }

    #[test]
    fn esc_without_both_modifiers_does_not_trigger() {
        let mut state = CtrlShiftEscState::default();
        assert!(!state.on_key(VK_LCONTROL, false));
        assert!(!state.on_key(VK_ESCAPE, false));
        assert!(!state.on_key(VK_ESCAPE, true));
        assert!(!state.on_key(VK_LCONTROL, true));
        assert!(!state.on_key(VK_SHIFT, false));
        assert!(!state.on_key(VK_ESCAPE, false));
    }

    #[test]
    fn right_hand_modifiers_also_trigger() {
        let mut state = CtrlShiftEscState::default();
        assert!(!state.on_key(VK_RCONTROL, false));
        assert!(!state.on_key(VK_RSHIFT, false));
        assert!(state.on_key(VK_ESCAPE, false));
    }
}
