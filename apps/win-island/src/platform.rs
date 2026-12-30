//! Win32 side effects used by the island: clipboard history, CF_HDROP export,
//! global hotkeys, screen capture and Windows media session control.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, VK_SNAPSHOT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

pub static SEARCH_HOTKEY: AtomicBool = AtomicBool::new(false);
pub static SHOT_HOTKEY: AtomicBool = AtomicBool::new(false);

const HOTKEY_SEARCH: i32 = 0x51A1;
const HOTKEY_SHOT: i32 = 0x51A2;
const HOTKEY_SEARCH_ALT: i32 = 0x51A3;

pub fn spawn_hotkey_thread() {
    std::thread::spawn(|| unsafe {
        let mods = HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0);
        let mut alt_space = RegisterHotKey(None, HOTKEY_SEARCH, mods, VK_SPACE.0 as u32).is_ok();
        let mut fallback = false;
        if !alt_space {
            // Some systems reserve Alt+Space for the window system menu.
            alt_space = RegisterHotKey(
                None,
                HOTKEY_SEARCH_ALT,
                HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_CONTROL.0 | MOD_NOREPEAT.0),
                VK_SPACE.0 as u32,
            )
            .is_ok();
            fallback = alt_space;
        }
        let ctrl_shot = RegisterHotKey(
            None,
            HOTKEY_SHOT,
            HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_NOREPEAT.0),
            VK_SNAPSHOT.0 as u32,
        )
        .is_ok();
        crate::log_line(&format!(
            "hotkeys alt+space={alt_space} fallback_ctrl_alt_space={fallback} ctrl+printscreen={ctrl_shot} thread={}",
            GetCurrentThreadId()
        ));
        if !alt_space && !ctrl_shot {
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_HOTKEY {
                match msg.wParam.0 as i32 {
                    HOTKEY_SEARCH | HOTKEY_SEARCH_ALT => {
                        SEARCH_HOTKEY.store(true, Ordering::SeqCst)
                    }
                    HOTKEY_SHOT => SHOT_HOTKEY.store(true, Ordering::SeqCst),
                    _ => {}
                }
            }
        }
    });
}

/// Current system clipboard sequence number. Changes only when clipboard
/// contents change; checking this does not open or lock the clipboard.
pub fn clipboard_sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// Whether the clipboard currently advertises plain text. This performs a
/// single non-blocking probe (it does not return text or keep the clipboard
/// open) so image/file clipboards can be skipped without repeated contention.
pub fn clipboard_has_text() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) }.is_ok()
}

pub fn read_clipboard_text() -> Option<String> {
    // Avoid opening the clipboard for screenshots/images/file copies: those do
    // not contain CF_UNICODETEXT. This also keeps WinShell out of the way when
    // other apps (remote-control clipboard sync, screenshot tools) are reading
    // image data.
    if !clipboard_has_text() {
        return None;
    }
    unsafe {
        OpenClipboard(None).ok()?;
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
            if handle.0.is_null() {
                return None;
            }
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal);
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            let wide = ptr as *const u16;
            let max_units = GlobalSize(hglobal) / std::mem::size_of::<u16>();
            while len < max_units && *wide.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(wide, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

unsafe fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        EmptyClipboard().map_err(|e| e.to_string())?;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(Some(hmem));
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(hmem);
        if let Err(err) = SetClipboardData(format, Some(HANDLE(hmem.0))) {
            let _ = GlobalFree(Some(hmem));
            return Err(err.to_string());
        }
        Ok(())
    }
}

pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    unsafe {
        OpenClipboard(None).map_err(|e| e.to_string())?;
        let result = set_clipboard_bytes(CF_UNICODETEXT, bytes);
        let _ = CloseClipboard();
        result
    }
}

/// Puts one or more files on the clipboard as CF_HDROP so they can be pasted
/// into Explorer or a chat window. The original files stay where they are.
pub fn write_clipboard_files(paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Err(win_locale::tr("没有文件").into());
    }
    let mut bytes: Vec<u8> = Vec::new();
    let header_len = 20u32;
    bytes.extend_from_slice(&header_len.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 16]); // POINT(0,0), fNC=false, fWide=true
    for path in paths {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        for unit in wide {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&[0u8, 0u8]); // final double NUL
    unsafe {
        OpenClipboard(None).map_err(|e| e.to_string())?;
        let result = set_clipboard_bytes(CF_HDROP, &bytes);
        let _ = CloseClipboard();
        result
    }
}

/// Captures the primary screen into `<dir>/screenshots/shot-<ms>.png`.
pub fn capture_screen(dir: &Path) -> Result<PathBuf, String> {
    unsafe {
        let w = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
        );
        let h = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
            windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
        );
        if w <= 0 || h <= 0 {
            return Err(win_locale::tr("无效屏幕尺寸").into());
        }
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("GetDC failed".into());
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        let old = SelectObject(mem_dc, bmp.into());
        BitBlt(
            mem_dc,
            0,
            0,
            w,
            h,
            Some(screen_dc),
            0,
            0,
            SRCCOPY | CAPTUREBLT,
        )
        .map_err(|e| e.to_string())?;
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buffer = vec![0u8; (w as usize) * (h as usize) * 4];
        GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            Some(buffer.as_mut_ptr() as *mut _),
            &mut bmi,
            DIB_RGB_COLORS,
        );
        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);

        let mut rgba = vec![0u8; buffer.len()];
        for (dst, src) in rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(buffer.as_chunks::<4>().0)
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = 255;
        }
        let shots = dir.join("screenshots");
        std::fs::create_dir_all(&shots).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let path = shots.join(format!("shot-{stamp}.png"));
        let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

/// Shows the standard multi-select file picker. Returns an empty list if the
/// user cancels or the dialog cannot be opened.
pub fn pick_files(owner: isize) -> Vec<PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    let mut buffer = vec![0u16; 8192];
    let filter: Vec<u16> = win_locale::tr("所有文件\0*.*\0\0").encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as *mut _),
        lpstrFilter: windows::core::PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_ALLOWMULTISELECT,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
    if !ok {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    while start < buffer.len() {
        let mut end = start;
        while end < buffer.len() && buffer[end] != 0 {
            end += 1;
        }
        if end == start {
            break;
        }
        parts.push(String::from_utf16_lossy(&buffer[start..end]));
        start = end + 1;
    }
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        return vec![PathBuf::from(&parts[0])];
    }
    let dir = PathBuf::from(&parts[0]);
    parts[1..].iter().map(|name| dir.join(name)).collect()
}

#[derive(Clone, Debug, Default)]
pub struct MusicSnapshot {
    pub available: bool,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub position: String,
    pub duration: String,
}

fn fmt_ms(ms: i64) -> String {
    let secs = (ms.max(0) / 1000) as u64;
    format!("{}:{:02}", secs / 60, secs % 60)
}

use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager;

pub fn music_snapshot() -> MusicSnapshot {
    let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return MusicSnapshot::default();
    };
    let Ok(manager) = op.join() else {
        return MusicSnapshot::default();
    };
    let Ok(session) = manager.GetCurrentSession() else {
        return MusicSnapshot::default();
    };
    let mut snap = MusicSnapshot {
        available: true,
        ..Default::default()
    };
    if let Ok(props) = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
    {
        snap.title = props
            .Title()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        snap.artist = props
            .Artist()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
    }
    if let Ok(info) = session.GetPlaybackInfo()
        && let Ok(status) = info.PlaybackStatus()
    {
        snap.playing = status == windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    }
    if let Ok(timeline) = session.GetTimelineProperties() {
        let pos = timeline.Position().map(|t| t.duration).unwrap_or(0) / 10_000;
        let end = timeline.EndTime().map(|t| t.duration).unwrap_or(0) / 10_000;
        snap.position = fmt_ms(pos);
        snap.duration = fmt_ms(end);
    }
    snap
}

pub fn music_toggle() -> Result<(), String> {
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.join())
        .map_err(|e| e.to_string())?;
    let session = manager.GetCurrentSession().map_err(|e| e.to_string())?;
    session
        .TryTogglePlayPauseAsync()
        .and_then(|op| op.join())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn music_next() -> Result<(), String> {
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.join())
        .map_err(|e| e.to_string())?;
    let session = manager.GetCurrentSession().map_err(|e| e.to_string())?;
    session
        .TrySkipNextAsync()
        .and_then(|op| op.join())
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn music_previous() -> Result<(), String> {
    let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
        .and_then(|op| op.join())
        .map_err(|e| e.to_string())?;
    let session = manager.GetCurrentSession().map_err(|e| e.to_string())?;
    session
        .TrySkipPreviousAsync()
        .and_then(|op| op.join())
        .map(|_| ())
        .map_err(|e| e.to_string())
}
