//! Temporary hidden-desktop animation probe (run on an isolated desktop via
//! verification/hidden-anim-probe.ps1). Exercises normal + maximized
//! minimize/restore through window_anim and exercises title-bar minimize
//! through the WinEvent hook, reporting app-visible state to a report file.

use std::io::Write;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetDC, GetPixel, HGDIOBJ,
    PAINTSTRUCT, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow,
    GetWindowRect, IsIconic, IsZoomed, PeekMessageW,
    RegisterClassW, SetForegroundWindow, ShowWindow, TranslateMessage, WNDCLASSW, WM_PAINT,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, WS_VISIBLE, SW_MAXIMIZE, SW_MINIMIZE, SW_SHOW,
    PM_REMOVE, MSG,
};
use win_sysinfo::shell_windows::ScreenRect;

struct Reporter {
    path: String,
    lines: Vec<String>,
}

impl Reporter {
    fn new(path: String) -> Self {
        Self {
            path,
            lines: Vec::new(),
        }
    }
    fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        println!("{line}");
        let _ = std::io::stdout().flush();
        self.lines.push(line);
    }
    fn flush(&self) {
        let _ = std::fs::write(&self.path, self.lines.join("\n") + "\n");
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                // Four bright bands so blank detection and geometry are easy to verify.
                let bands = [0x003366CCu32, 0x0022AA55, 0x0033AAFF, 0x00CC7733];
                let h = (rc.bottom - rc.top).max(1);
                for (i, color) in bands.iter().enumerate() {
                    let band = RECT {
                        left: rc.left,
                        top: rc.top + h * i as i32 / 4,
                        right: rc.right,
                        bottom: rc.top + h * (i as i32 + 1) / 4,
                    };
                    let brush = CreateSolidBrush(COLORREF(*color));
                    let _ = FillRect(hdc, &band, brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn pump(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    let mut msg = MSG::default();
    while Instant::now() < deadline {
        let mut handled = false;
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                handled = true;
            }
        }
        if !handled {
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}

fn center_pixel() -> String {
    unsafe {
        let dc = GetDC(None);
        if dc.is_invalid() {
            return "nodc".into();
        }
        let px = GetPixel(dc, 1280, 700);
        ReleaseDC(None, dc);
        format!("0x{:08X}", px.0)
    }
}

fn rects(hwnd: HWND) -> String {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    format!("{},{},{},{}", r.left, r.top, r.right, r.bottom)
}

fn state(hwnd: HWND) -> String {
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
    format!("iconic={iconic} zoomed={zoomed} rect={}", rects(hwnd))
}

fn main() {
    let report_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "anim-probe-report.txt".to_string());
    let mut rep = Reporter::new(report_path);
    let button_rect = ScreenRect {
        left: 1180,
        top: 1352,
        right: 1244,
        bottom: 1392,
    };
    let hwnd = unsafe {
        let hinstance: HINSTANCE = match GetModuleHandleW(None) {
            Ok(m) => m.into(),
            Err(_) => {
                rep.log("ERR get module");
                rep.flush();
                return;
            }
        };
        let class_name: Vec<u16> = "WinShellAnimProbeClass\0".encode_utf16().collect();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let title: Vec<u16> = "WinShellAnimProbe\0".encode_utf16().collect();
        let hwnd = match CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            150,
            900,
            650,
            None,
            None,
            Some(hinstance),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                rep.log(format!("ERR create window: {e:?}"));
                rep.flush();
                return;
            }
        };
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        win_sysinfo::window_anim::install_minimize_snapshot_hook();
        hwnd
    };
    pump(400);
    rep.log(format!(
        "INITIAL {} fg_is_probe={}",
        state(hwnd),
        unsafe { GetForegroundWindow() == hwnd }
    ));

    // Phase 1: normal window via taskbar route.
    win_sysinfo::window_anim::remember_window_snapshot(hwnd.0 as isize);
    pump(30);
    let ret = win_sysinfo::window_anim::minimize_to_taskbar(hwnd.0 as isize, button_rect);
    rep.log(format!("P1 minimize_ret={ret:?} center={}", center_pixel()));
    pump(350);
    rep.log(format!("P1 after_minimize {}", state(hwnd)));
    let ret = win_sysinfo::window_anim::restore_from_taskbar(hwnd.0 as isize, button_rect);
    rep.log(format!("P1 restore_ret={ret:?} center0={}", center_pixel()));
    pump(20);
    rep.log(format!("P1 restore+20ms center={}", center_pixel()));
    pump(50);
    rep.log(format!("P1 restore+70ms center={}", center_pixel()));
    pump(300);
    rep.log(format!("P1 after_restore {}", state(hwnd)));

    // Phase 2: maximized window via taskbar route (previously capture failed
    // because raw 2576x1408 exceeded CAPTURE_MAX_W and stale snapshots played).
    unsafe {
        let _ = ShowWindow(hwnd, SW_MAXIMIZE);
    }
    pump(500);
    rep.log(format!("P2 maximized {}", state(hwnd)));
    win_sysinfo::window_anim::remember_window_snapshot(hwnd.0 as isize);
    pump(30);
    let ret = win_sysinfo::window_anim::minimize_to_taskbar(hwnd.0 as isize, button_rect);
    rep.log(format!("P2 minimize_ret={ret:?} center={}", center_pixel()));
    pump(350);
    rep.log(format!("P2 after_minimize {}", state(hwnd)));
    let ret = win_sysinfo::window_anim::restore_from_taskbar(hwnd.0 as isize, button_rect);
    rep.log(format!("P2 restore_ret={ret:?} center0={}", center_pixel()));
    pump(20);
    rep.log(format!("P2 restore+20ms center={}", center_pixel()));
    pump(50);
    rep.log(format!("P2 restore+70ms center={}", center_pixel()));
    pump(300);
    rep.log(format!("P2 after_restore {}", state(hwnd)));

    // Phase 3: maximized window minimized through WinEvent hook (like the
    // title-bar button), then restored from the taskbar. Wait >650 ms so the
    // host fresh-capture guard expires and the hook itself must capture.
    pump(800);
    unsafe {
        let _ = SetForegroundWindow(hwnd);
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
    }
    pump(350);
    rep.log(format!(
        "P3 after_native_minimize {} fg_is_probe={}",
        state(hwnd),
        unsafe { GetForegroundWindow() == hwnd }
    ));
    let ret = win_sysinfo::window_anim::restore_from_taskbar(hwnd.0 as isize, button_rect);
    rep.log(format!("P3 restore_ret={ret:?} center0={}", center_pixel()));
    pump(20);
    rep.log(format!("P3 restore+20ms center={}", center_pixel()));
    pump(50);
    rep.log(format!("P3 restore+70ms center={}", center_pixel()));
    pump(350);
    rep.log(format!("P3 after_restore {}", state(hwnd)));
    rep.flush();
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
    }
    pump(50);
}