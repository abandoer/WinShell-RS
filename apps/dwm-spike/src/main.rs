//! Phase 0 spike: one GDI window that switches between the documented Windows 11
//! system backdrops (Mica Alt / Mica / Desktop Acrylic / None) using `win-dwm`.
//!
//! Keys: 1 Mica Alt, 2 Mica, 3 Acrylic, 4 None, D toggle dark title bar, Esc quit.

#![cfg(windows)]

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_GUI_FONT,
    DEFAULT_QUALITY, DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint,
    GetStockObject, HBRUSH, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW,
    IDC_ARROW, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SW_SHOW, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT,
    WM_SIZE, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use win_dwm::{Backdrop, CornerPreference};

static BACKDROP: AtomicI32 = AtomicI32::new(Backdrop::MicaAlt as i32);
static DARK: AtomicBool = AtomicBool::new(true);
static LAST_ERROR: AtomicI32 = AtomicI32::new(0);

fn apply_current(hwnd: HWND) {
    let backdrop =
        Backdrop::from_raw(BACKDROP.load(Ordering::Relaxed)).unwrap_or(Backdrop::MicaAlt);
    match win_dwm::set_backdrop(hwnd, backdrop) {
        Ok(()) => {
            LAST_ERROR.store(0, Ordering::Relaxed);
            println!("[dwm-spike] backdrop -> {}", backdrop.label());
        }
        Err(err) => {
            let code = err.code().0;
            LAST_ERROR.store(code, Ordering::Relaxed);
            eprintln!(
                "[dwm-spike] set_backdrop({}) failed: HRESULT 0x{:08X}",
                backdrop.label(),
                code as u32
            );
        }
    }

    let dark = DARK.load(Ordering::Relaxed);
    let _ = win_dwm::set_dark_mode(hwnd, dark);
    let _ = win_dwm::set_corner_preference(hwnd, CornerPreference::Round);
    let _ = win_dwm::set_border_color(hwnd, Some(if dark { 0x0033_3333 } else { 0x00CC_CCCC }));
    let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
}

unsafe fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };

    let dark = DARK.load(Ordering::Relaxed);
    let _ = unsafe { SetBkMode(hdc, TRANSPARENT) };
    let _ = unsafe {
        SetTextColor(
            hdc,
            if dark {
                COLORREF(0x00FF_FF00) // yellow for the alpha experiment
            } else {
                COLORREF(0x001A_1A1A)
            },
        )
    };

    let font: HFONT = unsafe {
        CreateFontW(
            -22,
            0,
            0,
            0,
            420,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            0,
            w!("Segoe UI Variable Text"),
        )
    };
    let old = if font.0.is_null() {
        unsafe { SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT)) }
    } else {
        unsafe { SelectObject(hdc, font.into()) }
    };

    let backdrop =
        Backdrop::from_raw(BACKDROP.load(Ordering::Relaxed)).unwrap_or(Backdrop::MicaAlt);
    let err = LAST_ERROR.load(Ordering::Relaxed);
    let status = if err == 0 {
        "DWM 已接受该材质".to_string()
    } else {
        format!("DWM 拒绝（HRESULT 0x{:08X}）→ 应回退纯色", err as u32)
    };

    let text = format!(
        "win-shell-rs · DWM 材质验证窗口\n\n\
         当前背景：{}  ({})\n\
         标题栏：{}\n\
         状态：{}\n\n\
         [1] Mica Alt（DWMSBT_TABBEDWINDOW，文件管理器标签页窗口）\n\
         [2] Mica（DWMSBT_MAINWINDOW，任务管理器主窗口）\n\
         [3] Desktop Acrylic（DWMSBT_TRANSIENTWINDOW，开始菜单 / 菜单浮层）\n\
         [4] None（无材质，Win10 或关闭透明效果时的回退）\n\
         [D] 切换深浅标题栏\n\
         [Esc] 退出",
        backdrop.label(),
        backdrop as i32,
        if dark { "深色" } else { "浅色" },
        status,
    );
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT {
        left: 36,
        top: 32,
        right: 0,
        bottom: 0,
    };
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc) };
    rc.left = 36;
    rc.top = 32;
    rc.right = (rc.right - 32).max(200);
    rc.bottom = (rc.bottom - 24).max(100);
    let drawn = unsafe {
        DrawTextW(
            hdc,
            &mut wide,
            &mut rc,
            DT_LEFT | DT_NOPREFIX | DT_WORDBREAK,
        )
    };
    {
        use std::sync::atomic::AtomicU32;
        static PAINTS: AtomicU32 = AtomicU32::new(0);
        let n = PAINTS.fetch_add(1, Ordering::Relaxed);
        if n < 4 {
            println!(
                "[dwm-spike] paint #{n}: DrawTextW={drawn} error={}",
                unsafe { windows::Win32::Foundation::GetLastError().0 }
            );
        }
    }

    if !font.0.is_null() {
        unsafe {
            SelectObject(hdc, old);
            let _ = DeleteObject(font.into());
        }
    } else {
        unsafe {
            SelectObject(hdc, old);
        }
    }
    let _ = unsafe { EndPaint(hwnd, &ps) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_CREATE => {
            // Experiment: build 26300 supports DWMWA_REDIRECTIONBITMAP_ALPHA (39):
            // ask DWM to honour alpha in this window's redirection bitmap.
            let alpha = win_dwm::set_redirection_bitmap_alpha(hwnd, true);
            println!("[dwm-spike] redirection bitmap alpha: {alpha:?}");
            apply_current(hwnd);
            LRESULT(0)
        }
        WM_PAINT => {
            unsafe { paint(hwnd) };
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match wparam.0 as u32 {
                0x31 => BACKDROP.store(Backdrop::MicaAlt as i32, Ordering::Relaxed), // '1'
                0x32 => BACKDROP.store(Backdrop::Mica as i32, Ordering::Relaxed),    // '2'
                0x33 => BACKDROP.store(Backdrop::Acrylic as i32, Ordering::Relaxed), // '3'
                0x34 => BACKDROP.store(Backdrop::None as i32, Ordering::Relaxed),    // '4'
                0x44 => {
                    // 'D'
                    DARK.fetch_xor(true, Ordering::Relaxed);
                }
                0x1B => unsafe { PostQuitMessage(0) }, // Esc
                _ => {}
            }
            apply_current(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn main() -> windows::core::Result<()> {
    unsafe {
        let hmodule = GetModuleHandleW(None)?;
        let hinstance = HINSTANCE(hmodule.0);
        let cursor = LoadCursorW(None, IDC_ARROW)?;

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("WinShellDwmSpike"),
            hIconSm: Default::default(),
        };
        if RegisterClassExW(&wc) == 0 {
            eprintln!("[dwm-spike] RegisterClassExW failed");
            return Ok(());
        }

        let title = w!("win-shell-rs · DWM 材质验证（1-4 切换，D 深浅，Esc 退出）");
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("WinShellDwmSpike"),
            title,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            140,
            120,
            1000,
            640,
            None,
            None,
            Some(hinstance),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOW);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
