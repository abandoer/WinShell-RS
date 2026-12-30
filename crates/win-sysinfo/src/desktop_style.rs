//! Desktop personalization facts read from the current user's Windows
//! settings (wallpaper, background colour, transparency/accent and pinned
//! taskbar shortcuts). Uses documented registry / Shell APIs only.

#![cfg(windows)]

use std::ffi::OsString;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::WPARAM;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_MULTI_SZ, REG_OPTION_NON_VOLATILE,
    RRF_RT_REG_DWORD, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegGetValueW, RegSetValueExW,
};
use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper, IShellLinkW};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SPI_GETDESKWALLPAPER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendMessageTimeoutW, SystemParametersInfoW,
    WM_IME_CONTROL,
};
use windows::core::{GUID, Interface, PCWSTR, PWSTR};

use crate::appbar::DockEdge;
use crate::shell_windows::ScreenRect;

/// `IMC_GETCONVERSIONMODE` from imm.h / msctfime.h.
const IMC_GETCONVERSIONMODE: u32 = 0x0001;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn utf16_z_to_string(units: &[u16]) -> String {
    let len = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    OsString::from_wide(&units[..len])
        .to_string_lossy()
        .into_owned()
}

fn reg_string(subkey: &str, name: &str) -> Option<String> {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut buf = vec![0u16; 4096];
    let mut size = (buf.len() * size_of::<u16>()) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc.0 != 0 {
        return None;
    }
    let text = utf16_z_to_string(&buf);
    (!text.trim().is_empty()).then_some(text)
}

fn reg_dword(subkey: &str, name: &str) -> Option<u32> {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(name_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (rc.0 == 0).then_some(value)
}

/// Windows desktop background placement modes (`Control Panel\Desktop`
/// `WallpaperStyle` + `TileWallpaper`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperMode {
    /// Windows 10/11 default (`10`): scale and crop to fill the screen.
    Fill,
    /// `6`: scale to fit inside the screen (letterboxed).
    Fit,
    /// `2`: stretch to screen bounds ignoring aspect ratio.
    Stretch,
    /// `0` with tiling off: draw at native pixel size, centred.
    Center,
    /// `TileWallpaper=1`: repeat at native pixel size from the top-left.
    Tile,
    /// `22`: span the virtual desktop; equivalent to Fill on one monitor.
    Span,
    /// Windows desktop background slideshow (theme `[Slideshow]` or test env).
    Slideshow,
}

/// Maps `WallpaperStyle` / `TileWallpaper` registry strings to a mode.
/// Unknown or missing values follow Windows 11's Fill default.
pub fn parse_wallpaper_mode(style: Option<&str>, tile: Option<&str>) -> WallpaperMode {
    let tiled = tile.map(str::trim).is_some_and(|value| value == "1");
    if tiled {
        return WallpaperMode::Tile;
    }
    match style
        .map(str::trim)
        .and_then(|value| value.parse::<u32>().ok())
    {
        Some(6) => WallpaperMode::Fit,
        Some(2) => WallpaperMode::Stretch,
        Some(0) => WallpaperMode::Center,
        Some(22) => WallpaperMode::Span,
        _ => WallpaperMode::Fill,
    }
}

/// Current desktop wallpaper placement mode from the user's registry.
/// `WIN_SHELL_WALLPAPER_MODE=fill|fit|stretch|center|tile|span|slideshow`
/// overrides it for isolated rendering tests without touching personalization.
pub fn wallpaper_mode() -> WallpaperMode {
    if let Ok(raw) = std::env::var("WIN_SHELL_WALLPAPER_MODE") {
        let mode = match raw.trim().to_ascii_lowercase().as_str() {
            "fill" => Some(WallpaperMode::Fill),
            "fit" => Some(WallpaperMode::Fit),
            "stretch" => Some(WallpaperMode::Stretch),
            "center" => Some(WallpaperMode::Center),
            "tile" => Some(WallpaperMode::Tile),
            "span" => Some(WallpaperMode::Span),
            "slideshow" | "slideshow_fit" => Some(WallpaperMode::Slideshow),
            _ => None,
        };
        if let Some(mode) = mode {
            return mode;
        }
    }
    // A theme file carrying `[Slideshow]` with `ImagesRootPath` switches the
    // desktop to slideshow even though WallpaperStyle still holds Fill (10).
    if theme_slideshow_settings().is_some() {
        return WallpaperMode::Slideshow;
    }
    let style = reg_string("Control Panel\\Desktop", "WallpaperStyle");
    let tile = reg_string("Control Panel\\Desktop", "TileWallpaper");
    parse_wallpaper_mode(style.as_deref(), tile.as_deref())
}

/// Parsed `[Slideshow]` settings from a `.theme` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideshowSettings {
    pub root: PathBuf,
    pub interval_ms: u64,
    pub shuffle: bool,
}

/// Parses `ImagesRootPath` / `Interval` / `Shuffle` from theme text (UTF-8 or
/// already-decoded UTF-16). Returns `None` unless `ImagesRootPath` is present.
pub fn parse_theme_slideshow(text: &str) -> Option<SlideshowSettings> {
    let mut root: Option<PathBuf> = None;
    let mut interval_ms = 30_000u64;
    let mut shuffle = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"');
        match key.as_str() {
            "imagesrootpath" if !value.is_empty() => root = Some(PathBuf::from(value)),
            "interval" => {
                if let Ok(ms) = value.parse::<u64>() {
                    interval_ms = ms.clamp(1_000, 86_400_000);
                }
            }
            "shuffle" => shuffle = value == "1" || value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    root.map(|root| SlideshowSettings {
        root,
        interval_ms,
        shuffle,
    })
}

fn decode_theme_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Reads the active Windows theme's `[Slideshow]` settings, if any.
pub fn theme_slideshow_settings() -> Option<SlideshowSettings> {
    if let Ok(dir) = std::env::var("WIN_SHELL_WALLPAPER_SLIDESHOW_DIR") {
        let dir = PathBuf::from(dir.trim());
        if !dir.as_os_str().is_empty() {
            let interval_ms = std::env::var("WIN_SHELL_WALLPAPER_SLIDESHOW_INTERVAL_MS")
                .ok()
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(2_000)
                .clamp(500, 86_400_000);
            let shuffle = std::env::var("WIN_SHELL_WALLPAPER_SLIDESHOW_SHUFFLE")
                .ok()
                .is_some_and(|value| {
                    matches!(
                        value.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes"
                    )
                });
            return Some(SlideshowSettings {
                root: dir,
                interval_ms,
                shuffle,
            });
        }
    }
    let theme_path = reg_string(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\CurrentTheme",
        "Path",
    )?;
    let bytes = std::fs::read(theme_path.trim_matches('"')).ok()?;
    parse_theme_slideshow(&decode_theme_text(&bytes))
}

/// Lists supported slideshow images from a directory or single file.
pub fn slideshow_images(settings: &SlideshowSettings) -> Vec<PathBuf> {
    if settings.root.is_file() {
        return vec![settings.root.clone()];
    }
    let Ok(entries) = std::fs::read_dir(&settings.root) else {
        return Vec::new();
    };
    let mut images: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.to_ascii_lowercase())
                    .is_some_and(|ext| {
                        matches!(
                            ext.as_str(),
                            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp"
                        )
                    })
        })
        .collect();
    images.sort_by(|a, b| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .cmp(
                &b.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase(),
            )
    });
    images
}

/// Deterministic slideshow index for a timestamp and interval.
pub fn slideshow_index_at(count: usize, interval_ms: u64, now_ms: u64) -> usize {
    if count == 0 {
        return 0;
    }
    let interval = interval_ms.max(1);
    ((now_ms / interval) as usize) % count
}

fn shuffle_order_base(count: usize, cycle: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    if count <= 1 {
        return order;
    }
    let mut state = cycle
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(0xD1B5_4A32_D192_ED03)
        ^ 0x94D0_49BB_1331_11EB;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for i in (1..count).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
    order
}

fn shuffle_order(count: usize, cycle: u64) -> Vec<usize> {
    let mut order = shuffle_order_base(count, cycle);
    if count > 1 && cycle > 0 {
        let previous_base = shuffle_order_base(count, cycle - 1);
        let previous_adjusted = if cycle > 1 {
            let before_previous = shuffle_order_base(count, cycle - 2);
            previous_base[0] == before_previous[count - 1]
        } else {
            false
        };
        let previous_last = if previous_adjusted {
            previous_base[1]
        } else {
            previous_base[count - 1]
        };
        if order[0] == previous_last {
            order.swap(0, 1);
        }
    }
    order
}

/// Slideshow index honoring the `Shuffle` flag: ordered mode cycles through
/// sorted filenames; shuffle mode uses a deterministic per-cycle permutation
/// and avoids showing the same image twice across a cycle boundary.
pub fn slideshow_index_for(settings: &SlideshowSettings, count: usize, now_ms: u64) -> usize {
    if count == 0 {
        return 0;
    }
    if !settings.shuffle {
        return slideshow_index_at(count, settings.interval_ms, now_ms);
    }
    let interval = settings.interval_ms.max(1);
    let tick = now_ms / interval;
    let cycle = tick / count as u64;
    let step = (tick % count as u64) as usize;
    shuffle_order(count, cycle)[step]
}

/// Currently displayed slideshow image for the active settings. Returns `None`
/// when not in slideshow mode or when no supported images are available.
pub fn slideshow_wallpaper_path() -> Option<PathBuf> {
    if !matches!(wallpaper_mode(), WallpaperMode::Slideshow) {
        return None;
    }
    let settings = theme_slideshow_settings()?;
    let images = slideshow_images(&settings);
    if images.is_empty() {
        return None;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let index = slideshow_index_for(&settings, images.len(), now_ms);
    Some(images[index].clone())
}

/// Natural pixel dimensions of a wallpaper payload for Center/Tile layout.
/// Supports JPEG, PNG, BMP, GIF and WebP headers without decoding pixels.
pub fn wallpaper_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8-byte signature, then IHDR length/type (8) + width/height (BE).
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (width > 0 && height > 0).then_some((width, height));
    }
    // GIF: logical screen width/height little-endian at bytes 6..10.
    if bytes.len() >= 10 && bytes.starts_with(b"GIF8") {
        let width = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
        let height = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
        return (width > 0 && height > 0).then_some((width, height));
    }
    // BMP: BITMAPINFOHEADER width/height at bytes 18..26 (height may be negative).
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?).unsigned_abs();
        let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?).unsigned_abs();
        return (width > 0 && height > 0).then_some((width, height));
    }
    // JPEG: walk marker segments until a Start-Of-Frame marker.
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        let mut index = 2usize;
        while index + 3 < bytes.len() {
            if bytes[index] != 0xFF {
                index += 1;
                continue;
            }
            let mut marker = bytes[index + 1];
            while marker == 0xFF && index + 2 < bytes.len() {
                index += 1;
                marker = bytes[index + 1];
            }
            index += 2;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if matches!(marker, 0xD0..=0xD8 | 0x01) {
                continue;
            }
            if index + 2 > bytes.len() {
                break;
            }
            let length = u16::from_be_bytes(bytes[index..index + 2].try_into().ok()?) as usize;
            if length < 2 || index + length > bytes.len() {
                break;
            }
            let is_sof = matches!(
                marker,
                0xC0 | 0xC1
                    | 0xC2
                    | 0xC3
                    | 0xC5
                    | 0xC6
                    | 0xC7
                    | 0xC9
                    | 0xCA
                    | 0xCB
                    | 0xCD
                    | 0xCE
                    | 0xCF
            );
            if is_sof && length >= 7 {
                let height =
                    u16::from_be_bytes(bytes[index + 3..index + 5].try_into().ok()?) as u32;
                let width = u16::from_be_bytes(bytes[index + 5..index + 7].try_into().ok()?) as u32;
                return (width > 0 && height > 0).then_some((width, height));
            }
            index += length;
        }
        return None;
    }
    // WebP: RIFF container with VP8X / VP8 / VP8L payload header.
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" => {
                let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
                let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
                return (width > 0 && height > 0).then_some((width, height));
            }
            b"VP8 " => {
                if bytes.len() >= 30 && bytes[23..26] == [0x9D, 0x01, 0x2A] {
                    let width = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
                    let height = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
                    return (width > 0 && height > 0).then_some((width, height));
                }
            }
            b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2F => {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let width = (bits & 0x3FFF) + 1;
                let height = ((bits >> 14) & 0x3FFF) + 1;
                return Some((width, height));
            }
            _ => {}
        }
    }
    None
}

/// Active wallpaper path reported by `SPI_GETDESKWALLPAPER`, with the
/// `HKCU\Control Panel\Desktop\WallPaper` value as fallback.
pub fn desktop_wallpaper_path() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("WIN_SHELL_WALLPAPER_PATH") {
        let trimmed = raw.to_string_lossy().trim().to_string();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let mut buf = vec![0u16; 2048];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if ok.is_ok() {
        let text = utf16_z_to_string(&buf);
        if !text.trim().is_empty() {
            return Some(PathBuf::from(text));
        }
    }
    reg_string("Control Panel\\Desktop", "WallPaper").map(PathBuf::from)
}

/// Reads the per-monitor wallpaper configured through `IDesktopWallpaper`
/// (Settings → Personalization → Background, one image per display). Returns
/// `None` when the monitor has no dedicated image, so callers can fall back to
/// the global wallpaper. `WIN_SHELL_WALLPAPER_PATH` always overrides this for
/// deterministic tests.
/// Picks the wallpaper configured for the monitor whose physical rectangle
/// equals `target`. Exact rectangle matching mirrors Windows' monitor-device
/// identity here; empty paths are ignored so the caller can fall back to the
/// global wallpaper instead of rendering nothing.
fn pick_monitor_wallpaper(target: ScreenRect, entries: &[(ScreenRect, String)]) -> Option<PathBuf> {
    entries
        .iter()
        .find(|(rect, path)| {
            *rect == target && rect.width() > 0 && rect.height() > 0 && !path.trim().is_empty()
        })
        .map(|(_, path)| PathBuf::from(path))
}

pub fn monitor_wallpaper_path(target: ScreenRect) -> Option<PathBuf> {
    if std::env::var_os("WIN_SHELL_WALLPAPER_PATH").is_some() {
        return None;
    }
    fn take_pwstr(ptr: PWSTR) -> String {
        if ptr.0.is_null() {
            return String::new();
        }
        let text = unsafe {
            let mut len = 0usize;
            while len < 32_768 && *ptr.0.add(len) != 0 {
                len += 1;
            }
            let units = std::slice::from_raw_parts(ptr.0, len);
            OsString::from_wide(units).to_string_lossy().into_owned()
        };
        unsafe { CoTaskMemFree(Some(ptr.0 as *const core::ffi::c_void)) };
        text
    }
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> Option<PathBuf> {
        unsafe {
            let wallpaper_api: IDesktopWallpaper =
                CoCreateInstance(&DesktopWallpaper, None, CLSCTX_INPROC_SERVER).ok()?;
            let count = wallpaper_api.GetMonitorDevicePathCount().ok()?;
            let mut entries: Vec<(ScreenRect, String)> = Vec::new();
            for index in 0..count {
                let Ok(id_ptr) = wallpaper_api.GetMonitorDevicePathAt(index) else {
                    continue;
                };
                let id = take_pwstr(id_ptr);
                if id.is_empty() {
                    continue;
                }
                let id_wide = wide(&id);
                let Ok(rect) = wallpaper_api.GetMonitorRECT(PCWSTR(id_wide.as_ptr())) else {
                    continue;
                };
                let Ok(path_ptr) = wallpaper_api.GetWallpaper(PCWSTR(id_wide.as_ptr())) else {
                    continue;
                };
                entries.push((
                    ScreenRect {
                        left: rect.left,
                        top: rect.top,
                        right: rect.right,
                        bottom: rect.bottom,
                    },
                    take_pwstr(path_ptr),
                ));
            }
            pick_monitor_wallpaper(target, &entries)
        }
    })();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

/// Parses the `HKCU\Control Panel\Colors\Background` value (`"R G B"`).
pub fn parse_background_color(text: &str) -> Option<[u8; 3]> {
    let mut parts = text.split_whitespace();
    let r = parts.next()?.parse::<u16>().ok()?;
    let g = parts.next()?.parse::<u16>().ok()?;
    let b = parts.next()?.parse::<u16>().ok()?;
    Some([r.min(255) as u8, g.min(255) as u8, b.min(255) as u8])
}

/// Desktop solid background colour used when no wallpaper is configured.
pub fn desktop_background_color() -> [u8; 3] {
    reg_string("Control Panel\\Colors", "Background")
        .as_deref()
        .and_then(parse_background_color)
        .unwrap_or([0, 0, 0])
}

/// Whether Windows Storage Sense automatic cleanup is enabled
/// (`StorageSense\Parameters\StoragePolicy\01`).
pub fn storage_sense_enabled() -> bool {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\StorageSense\\Parameters\\StoragePolicy",
        "01",
    )
    .unwrap_or(0)
        != 0
}

/// Days Windows Storage Sense waits before cleaning temporary files
/// (`StoragePolicy\256`, default 30).
pub fn storage_cleanup_days() -> u32 {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\StorageSense\\Parameters\\StoragePolicy",
        "256",
    )
    .unwrap_or(30)
}

/// Days Windows Storage Sense keeps items in the Recycle Bin
/// (`StoragePolicy\128`, default 30).
pub fn storage_recycle_days() -> u32 {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\StorageSense\\Parameters\\StoragePolicy",
        "128",
    )
    .unwrap_or(30)
}

/// Cycles through the choices Windows exposes for Storage Sense cleanup
/// schedules: 1, 7, 14, 30, 60, 90 days.
pub fn next_storage_days(current: u32) -> u32 {
    const CHOICES: [u32; 6] = [1, 7, 14, 30, 60, 90];
    match CHOICES.iter().position(|choice| *choice == current) {
        Some(index) => CHOICES[(index + 1) % CHOICES.len()],
        None => CHOICES[0],
    }
}

/// Whether Windows "Transparency effects" is enabled (defaults to on).
pub fn enable_transparency() -> bool {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "EnableTransparency",
    )
    .unwrap_or(1)
        != 0
}

/// Whether the user enabled "Show accent colour on Start and taskbar".
pub fn color_prevalence() -> bool {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "ColorPrevalence",
    )
    .unwrap_or(0)
        != 0
}

/// Encodes an RGB colour as Windows' `AccentColor` DWORD (`0xFFBBGGRR`).
pub fn encode_accent_color(rgb: [u8; 3]) -> u32 {
    0xFF00_0000 | ((rgb[2] as u32) << 16) | ((rgb[1] as u32) << 8) | rgb[0] as u32
}

/// Parses Windows' `AccentColor` DWORD (stored as `0xAABBGGRR`) into RGB.
pub fn parse_accent_color(value: u32) -> [u8; 3] {
    [
        (value & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
    ]
}

/// User accent colour (RGB). Falls back to Windows 11's default `#0078D4`.
pub fn system_accent_rgb() -> [u8; 3] {
    reg_dword("Software\\Microsoft\\Windows\\DWM", "AccentColor")
        .map(parse_accent_color)
        .unwrap_or([0x00, 0x78, 0xD4])
}

/// Brightens dark accent colours just enough to stay readable on the dark
/// taskbar (e.g. `#0078D4` → `#007DDC`).
pub fn lighten_taskbar_accent(rgb: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b) as f32;
    let scale = if max < 220.0 {
        (220.0 / max.max(1.0)).min(1.5)
    } else {
        1.0
    };
    [
        ((r as f32 * scale).round() as u32).min(255) as u8,
        ((g as f32 * scale).round() as u32).min(255) as u8,
        ((b as f32 * scale).round() as u32).min(255) as u8,
    ]
}

/// Taskbar accent indicator colour derived from the current user accent.
pub fn taskbar_accent_rgb() -> [u8; 3] {
    lighten_taskbar_accent(system_accent_rgb())
}

/// Resolves a `.lnk` shortcut to its existing on-disk target. Shortcut icons
/// are extracted from the target executable to avoid the shortcut-arrow overlay.
pub fn resolve_shortcut_target(path: &Path) -> Option<PathBuf> {
    resolve_shortcut_details(path).map(|(target, _)| target)
}

/// Resolves a `.lnk` shortcut to its existing executable target and command
/// arguments. The single-exe layout stores its GUI mode in these arguments.
pub fn resolve_shortcut_details(path: &Path) -> Option<(PathBuf, String)> {
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        return None;
    }
    const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> Option<(PathBuf, String)> {
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let wide_path: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            persist.Load(PCWSTR(wide_path.as_ptr()), STGM_READ).ok()?;
            let mut buf = vec![0u16; 4096];
            link.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            let target = utf16_z_to_string(&buf);
            let target = (!target.is_empty()).then(|| PathBuf::from(target))?;
            if !target.exists() {
                return None;
            }
            let mut args_buf = vec![0u16; 4096];
            let arguments = link
                .GetArguments(&mut args_buf)
                .map(|_| utf16_z_to_string(&args_buf))
                .unwrap_or_default();
            Some((target, arguments))
        }
    })();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

/// Whether the tray clock shows seconds (`Advanced\ShowSecondsInSystemClock`).
pub fn show_seconds_in_system_clock() -> bool {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "ShowSecondsInSystemClock",
    )
    .unwrap_or(0)
        != 0
}

fn parse_taskbar_aligned_left(raw: Option<u32>, windows_build: u32) -> bool {
    match raw {
        Some(value) => value == 0,
        // Windows 10 has no TaskbarAl value and defaults to left-aligned;
        // Windows 11 (build 22000+) defaults to centered.
        None => windows_build > 0 && windows_build < 22000,
    }
}

fn parse_taskbar_button_visible(raw: Option<u32>) -> bool {
    raw != Some(0)
}

/// Taskbar icon alignment (`Advanced\TaskbarAl`; 0 = left, 1 = center).
pub fn taskbar_aligned_left() -> bool {
    parse_taskbar_aligned_left(
        reg_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarAl",
        ),
        crate::windows_build_number(),
    )
}

/// Whether the taskbar search button is shown. WinShell stores its own
/// override because the Windows `Search` key is restricted for some tokens;
/// when no override exists, fall back to the native `SearchboxTaskbarMode`
/// (0 = hidden, 1 = search icon, 2 = search box).
pub fn taskbar_search_visible() -> bool {
    parse_taskbar_button_visible(
        reg_dword("Software\\WinShell-RS\\Taskbar", "SearchVisible").or_else(|| {
            reg_dword(
                "Software\\Microsoft\\Windows\\CurrentVersion\\Search",
                "SearchboxTaskbarMode",
            )
        }),
    )
}

/// Whether the taskbar Task View button is shown (`Advanced\ShowTaskViewButton`).
pub fn taskbar_task_view_visible() -> bool {
    parse_taskbar_button_visible(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "ShowTaskViewButton",
    ))
}

/// WinShell's taskbar dock edge. Stored in WinShell's own `Taskbar\Position`
/// value so settings can be applied without rewriting Explorer's binary
/// `StuckRects3` blob; missing or unknown values fall back to the Windows 11
/// default bottom edge.
pub fn taskbar_dock_edge() -> DockEdge {
    parse_taskbar_position(reg_string("Software\\WinShell-RS\\Taskbar", "Position").as_deref())
}

fn parse_taskbar_position(raw: Option<&str>) -> DockEdge {
    match raw.map(str::trim) {
        Some(text) if text.eq_ignore_ascii_case("top") => DockEdge::Top,
        Some(text) if text.eq_ignore_ascii_case("left") => DockEdge::Left,
        Some(text) if text.eq_ignore_ascii_case("right") => DockEdge::Right,
        Some(text) if text.eq_ignore_ascii_case("bottom") => DockEdge::Bottom,
        _ => DockEdge::Bottom,
    }
}

pub fn taskbar_position_registry_value(edge: DockEdge) -> &'static str {
    match edge {
        DockEdge::Bottom => "bottom",
        DockEdge::Top => "top",
        DockEdge::Left => "left",
        DockEdge::Right => "right",
    }
}

pub fn taskbar_position_label(edge: DockEdge) -> &'static str {
    match edge {
        DockEdge::Bottom => win_locale::tr("底部"),
        DockEdge::Top => win_locale::tr("顶部"),
        DockEdge::Left => win_locale::tr("左侧"),
        DockEdge::Right => win_locale::tr("右侧"),
    }
}

/// Whether taskbar buttons flash/highlight for `HSHELL_FLASH` and tray
/// attention (`Advanced\TaskbarFlashing`; defaults to on).
pub fn taskbar_flashing_enabled() -> bool {
    parse_taskbar_button_visible(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "TaskbarFlashing",
    ))
}

/// Whether clicking the show-desktop strip at the taskbar corner minimizes or
/// restores the desktop (`Advanced\TaskbarSd`; defaults to on).
pub fn taskbar_show_desktop_on_click() -> bool {
    parse_taskbar_button_visible(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "TaskbarSd",
    ))
}

/// Windows 11 26H2 "任务栏大小" preference (`Advanced\TaskbarSize`; 0 =
/// default, 1 = small). Small uses a 40px bar instead of the 48px default.
pub fn taskbar_size_small() -> bool {
    reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "TaskbarSize",
    ) == Some(1)
}

pub fn taskbar_size_registry_value(small: bool) -> u32 {
    u32::from(small)
}

pub fn taskbar_size_label(small: bool) -> &'static str {
    if small { win_locale::tr("小") } else { win_locale::tr("默认") }
}

/// WinShell taskbar bar thickness in logical pixels for the current
/// `TaskbarSize` preference.
pub fn taskbar_height_px() -> f32 {
    if taskbar_size_small() { 40.0 } else { 48.0 }
}

/// Windows 11 26H2 "显示更小的应用图标" preference
/// (`Advanced\IconSizePreference`; 0 = always small, 1 = never, 2 = when the
/// taskbar is full, which is also the default when the value is absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarIconSizePreference {
    AlwaysSmall,
    Never,
    WhenFull,
}

impl TaskbarIconSizePreference {
    pub fn label(self) -> &'static str {
        match self {
            Self::AlwaysSmall => win_locale::tr("始终"),
            Self::Never => win_locale::tr("从不"),
            Self::WhenFull => win_locale::tr("任务栏已满时"),
        }
    }

    pub fn registry_value(self) -> u32 {
        match self {
            Self::AlwaysSmall => 0,
            Self::Never => 1,
            Self::WhenFull => 2,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::WhenFull => Self::AlwaysSmall,
            Self::AlwaysSmall => Self::Never,
            Self::Never => Self::WhenFull,
        }
    }
}

pub fn parse_taskbar_icon_size_preference(raw: Option<u32>) -> TaskbarIconSizePreference {
    match raw {
        Some(0) => TaskbarIconSizePreference::AlwaysSmall,
        Some(1) => TaskbarIconSizePreference::Never,
        _ => TaskbarIconSizePreference::WhenFull,
    }
}

pub fn taskbar_icon_size_preference() -> TaskbarIconSizePreference {
    parse_taskbar_icon_size_preference(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "IconSizePreference",
    ))
}

/// Whether the taskbar buttons should shrink for the current layout. `WhenFull`
/// compares the unshrunk button footprint against the usable center span.
pub fn taskbar_use_small_icons(
    preference: TaskbarIconSizePreference,
    button_count: usize,
    available_logical_width: f32,
) -> bool {
    match preference {
        TaskbarIconSizePreference::AlwaysSmall => true,
        TaskbarIconSizePreference::Never => false,
        TaskbarIconSizePreference::WhenFull => {
            button_count > 0
                && (button_count as f32 * TASKBAR_BUTTON_OUTER_NORMAL) > available_logical_width
        }
    }
}

/// Normal horizontal footprint of one taskbar button, kept in sync with
/// `win-shell-host` (`40x48`).
pub const TASKBAR_BUTTON_OUTER_NORMAL: f32 = 40.0;

/// Logical pixels reserved on both sides of the taskbar center for Start,
/// Search, Task View and the system tray; used by the `WhenFull` heuristic.
pub const TASKBAR_CENTER_RESERVED_LOGICAL: f32 = 360.0;

/// Whether badges should be drawn on taskbar buttons
/// (`Advanced\TaskbarBadges`; defaults to on like native Windows 11).
pub fn taskbar_badges_enabled() -> bool {
    parse_taskbar_button_visible(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "TaskbarBadges",
    ))
}

/// Whether taskbars are shown on secondary displays too
/// (`Advanced\MMTaskbarEnabled`; defaults to on).
pub fn taskbar_show_on_all_monitors() -> bool {
    parse_taskbar_button_visible(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "MMTaskbarEnabled",
    ))
}

/// Windows 11 "在多个显示器上显示我的任务栏应用" preference
/// (`Advanced\MMTaskbarMode`; 0 = all taskbars, 1 = main taskbar and the
/// taskbar where the window is open, 2 = only the taskbar where the window is
/// open). Mirrors Explorer's multi-monitor app-button placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MultiMonitorTaskbarAppMode {
    AllTaskbars,
    MainAndWindowTaskbar,
    WindowTaskbarOnly,
}

impl MultiMonitorTaskbarAppMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::AllTaskbars => win_locale::tr("所有任务栏"),
            Self::MainAndWindowTaskbar => win_locale::tr("主任务栏和窗口所在的任务栏"),
            Self::WindowTaskbarOnly => win_locale::tr("仅窗口所在的任务栏"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::AllTaskbars => win_locale::tr("每个任务栏都显示全部固定应用和已打开窗口"),
            Self::MainAndWindowTaskbar => {
                win_locale::tr("主任务栏显示全部应用，其他任务栏仅显示该屏幕已打开的窗口")
            }
            Self::WindowTaskbarOnly => win_locale::tr("所有任务栏都只显示在该屏幕打开的窗口"),
        }
    }

    pub fn registry_value(self) -> u32 {
        match self {
            Self::AllTaskbars => 0,
            Self::MainAndWindowTaskbar => 1,
            Self::WindowTaskbarOnly => 2,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::AllTaskbars => Self::MainAndWindowTaskbar,
            Self::MainAndWindowTaskbar => Self::WindowTaskbarOnly,
            Self::WindowTaskbarOnly => Self::AllTaskbars,
        }
    }
}

pub fn parse_multi_monitor_taskbar_app_mode(raw: Option<u32>) -> MultiMonitorTaskbarAppMode {
    match raw {
        Some(1) => MultiMonitorTaskbarAppMode::MainAndWindowTaskbar,
        Some(2) => MultiMonitorTaskbarAppMode::WindowTaskbarOnly,
        _ => MultiMonitorTaskbarAppMode::AllTaskbars,
    }
}

pub fn multi_monitor_taskbar_app_mode() -> MultiMonitorTaskbarAppMode {
    parse_multi_monitor_taskbar_app_mode(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        "MMTaskbarMode",
    ))
}

/// Whether one taskbar shows pinned apps (without an open window) and whether
/// it mirrors every open window or only windows located on its own monitor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskbarAppPlacement {
    pub show_pinned: bool,
    pub show_local_windows_only: bool,
}

pub fn taskbar_app_placement(
    mode: MultiMonitorTaskbarAppMode,
    is_primary: bool,
) -> TaskbarAppPlacement {
    match (mode, is_primary) {
        (MultiMonitorTaskbarAppMode::AllTaskbars, _) => TaskbarAppPlacement {
            show_pinned: true,
            show_local_windows_only: false,
        },
        (MultiMonitorTaskbarAppMode::MainAndWindowTaskbar, true) => TaskbarAppPlacement {
            show_pinned: true,
            show_local_windows_only: false,
        },
        (MultiMonitorTaskbarAppMode::MainAndWindowTaskbar, false)
        | (MultiMonitorTaskbarAppMode::WindowTaskbarOnly, _) => TaskbarAppPlacement {
            show_pinned: false,
            show_local_windows_only: true,
        },
    }
}

/// Persistent WinShell auto-hide preference
/// (`HKCU\Software\WinShell-RS\Taskbar\AutoHide`). Deliberately avoids
/// Explorer's binary `StuckRects3` blob; native Windows 11 only allows
/// auto-hide while the taskbar is docked at the bottom.
pub fn taskbar_auto_hide_enabled() -> bool {
    reg_dword("Software\\WinShell-RS\\Taskbar", "AutoHide") == Some(1)
}

pub fn taskbar_auto_hide_registry_value(enabled: bool) -> u32 {
    u32::from(enabled)
}

pub fn taskbar_auto_hide_available(dock: crate::appbar::DockEdge) -> bool {
    dock == crate::appbar::DockEdge::Bottom
}

/// Windows 11 "合并任务栏按钮并隐藏标签" preference
/// (`Advanced\TaskbarGlomLevel` for the primary taskbar,
/// `Advanced\MMTaskbarGlomLevel` for secondary taskbars; 0 = always combine,
/// 1 = combine when the taskbar is full, 2 = never combine).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskbarButtonCombineMode {
    Always,
    WhenFull,
    Never,
}

impl TaskbarButtonCombineMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Always => win_locale::tr("始终"),
            Self::WhenFull => win_locale::tr("任务栏已满时"),
            Self::Never => win_locale::tr("从不"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Always => win_locale::tr("始终合并同一应用的窗口并隐藏标签"),
            Self::WhenFull => win_locale::tr("任务栏有足够空间时显示窗口标签，已满时合并"),
            Self::Never => win_locale::tr("每个窗口显示独立的带标签按钮"),
        }
    }

    pub fn registry_value(self) -> u32 {
        match self {
            Self::Always => 0,
            Self::WhenFull => 1,
            Self::Never => 2,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Always => Self::WhenFull,
            Self::WhenFull => Self::Never,
            Self::Never => Self::Always,
        }
    }
}

pub fn parse_taskbar_button_combine_mode(raw: Option<u32>) -> TaskbarButtonCombineMode {
    match raw {
        Some(1) => TaskbarButtonCombineMode::WhenFull,
        Some(2) => TaskbarButtonCombineMode::Never,
        _ => TaskbarButtonCombineMode::Always,
    }
}

pub fn taskbar_button_combine_registry_name(primary: bool) -> &'static str {
    if primary {
        "TaskbarGlomLevel"
    } else {
        "MMTaskbarGlomLevel"
    }
}

pub fn taskbar_button_combine_mode(primary: bool) -> TaskbarButtonCombineMode {
    parse_taskbar_button_combine_mode(reg_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
        taskbar_button_combine_registry_name(primary),
    ))
}

/// Logical width of one labelled taskbar button (icon + window title), used
/// by "never combine" and the "when taskbar is full" fit check.
pub const TASKBAR_LABELLED_BUTTON_MIN_LOGICAL: f32 = 120.0;
pub const TASKBAR_LABELLED_BUTTON_MAX_LOGICAL: f32 = 180.0;

pub fn taskbar_labelled_button_width(title: &str) -> f32 {
    let units: f32 = title
        .chars()
        .take(64)
        .map(|ch| if ch.is_ascii() { 0.55 } else { 1.0 })
        .sum();
    (72.0 + units * 7.0).clamp(
        TASKBAR_LABELLED_BUTTON_MIN_LOGICAL,
        TASKBAR_LABELLED_BUTTON_MAX_LOGICAL,
    )
}

/// Decides whether separate labelled buttons are rendered for the current
/// combine preference. `Always` uses the existing material-style combined
/// icon buttons; `WhenFull` expands to separate buttons only while they fit
/// inside the usable center span.
pub fn taskbar_use_separate_buttons(
    mode: TaskbarButtonCombineMode,
    separate_total_logical_width: f32,
    available_logical_width: f32,
) -> bool {
    match mode {
        TaskbarButtonCombineMode::Always => false,
        TaskbarButtonCombineMode::Never => true,
        TaskbarButtonCombineMode::WhenFull => {
            separate_total_logical_width > 0.0
                && separate_total_logical_width <= available_logical_width
        }
    }
}

/// Battery percentage and charging flag when the system has a battery.
pub fn system_battery() -> Option<(u8, bool)> {
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return None;
    }
    // BatteryFlag 128 means "no system battery"; 255 unknown.
    if status.BatteryFlag == 128 || status.BatteryFlag == 255 || status.BatteryLifePercent > 100 {
        return None;
    }
    let charging = status.BatteryFlag & 8 != 0 || status.ACLineStatus == 1;
    Some((status.BatteryLifePercent, charging))
}

/// Taskbar input indicator ("中"/"英"/…) based on the foreground thread's
/// keyboard layout and, for Chinese IMEs, its conversion mode.
pub fn input_indicator_label() -> String {
    let foreground = unsafe { GetForegroundWindow() };
    let thread_id = if foreground.0.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(foreground, None) }
    };
    let hkl = unsafe { GetKeyboardLayout(thread_id) };
    let lang = (hkl.0 as u32) & 0x3FF;
    let mut label = match lang {
        0x04 => "中",
        0x09 => "英",
        0x11 => "日",
        0x12 => "한",
        0x07 => "DE",
        0x0A => "ES",
        0x0C => "FR",
        _ => "EN",
    }
    .to_string();
    if lang == 0x04 && !foreground.0.is_null() {
        let ime = unsafe { ImmGetDefaultIMEWnd(foreground) };
        if !ime.0.is_null() {
            let mut mode: usize = 0;
            let ok = unsafe {
                SendMessageTimeoutW(
                    ime,
                    WM_IME_CONTROL,
                    WPARAM(IMC_GETCONVERSIONMODE as usize),
                    windows::Win32::Foundation::LPARAM(0),
                    SMTO_ABORTIFHUNG,
                    100,
                    Some(&mut mode),
                )
            };
            // IME_CMODE_NATIVE (0x0001) is cleared in English conversion mode.
            if ok.0 != 0 && mode as u32 & 0x0001 == 0 {
                label = "英".to_string();
            }
        }
    }
    label
}

/// Pinned taskbar shortcuts in Explorer's `User Pinned\TaskBar` folder.
/// Directory holding the user's taskbar-pinned `.lnk` shortcuts.
/// `WIN_SHELL_PINNED_DIR` overrides it for isolated tests so fixture pins can
/// be added/removed without touching the real user's taskbar.
fn pinned_taskbar_dir() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os("WIN_SHELL_PINNED_DIR") {
        let trimmed = raw.to_string_lossy().trim().to_string();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Internet Explorer")
            .join("Quick Launch")
            .join("User Pinned")
            .join("TaskBar"),
    )
}

pub fn pinned_taskbar_shortcuts() -> Vec<PathBuf> {
    let Some(dir) = pinned_taskbar_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        })
        .collect();
    paths.sort_by(|left, right| {
        let left_name = left.file_stem().map(|s| s.to_string_lossy().to_lowercase());
        let right_name = right
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase());
        left_name.cmp(&right_name)
    });
    paths
}

/// Location of our own taskbar pin order file (we never rewrite Explorer's
/// binary `Taskband\Favorites` registry blob). `WIN_SHELL_PIN_ORDER_FILE`
/// overrides it for isolated tests.
pub fn taskbar_pin_order_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("WIN_SHELL_PIN_ORDER_FILE") {
        let path = PathBuf::from(path);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("win-shell-rs").join("taskbar-pin-order.txt"))
}

const TASKBAND_PIN_ORDER_KEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband";
const TASKBAND_PIN_ORDER_VALUE: &str = "WinShellPinOrder";

/// Decodes a REG_MULTI_SZ buffer (NUL-separated strings terminated by an
/// extra NUL) into non-empty names. Splitting across every unit is required
/// because each entry has its own terminator.
fn decode_multi_sz(units: &[u16]) -> Vec<String> {
    let mut names = Vec::new();
    for segment in units.split(|unit| *unit == 0) {
        if segment.is_empty() {
            continue;
        }
        let name = OsString::from_wide(segment).to_string_lossy().into_owned();
        if !name.is_empty() {
            names.push(name);
        }
    }
    names
}

fn registry_pin_order_names() -> Vec<String> {
    let subkey = wide(TASKBAND_PIN_ORDER_KEY);
    let value = wide(TASKBAND_PIN_ORDER_VALUE);
    let mut size = 0u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_MULTI_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if rc.0 != 0 || !(4..=262144).contains(&size) {
        return Vec::new();
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let mut actual = size;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_MULTI_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut actual),
        )
    };
    if rc.0 != 0 {
        return Vec::new();
    }
    // REG_MULTI_SZ is a sequence of NUL-terminated strings followed by a
    // terminating NUL; splitting on every NUL across the whole returned byte
    // count is required (stopping at the first NUL would drop every entry
    // after the first string).
    let unit_count = (actual as usize).div_ceil(2).min(buffer.len());
    decode_multi_sz(&buffer[..unit_count])
}

fn write_registry_pin_order(names: &[String]) -> bool {
    let subkey = wide(TASKBAND_PIN_ORDER_KEY);
    let value = wide(TASKBAND_PIN_ORDER_VALUE);
    let mut hkey = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if rc.0 != 0 {
        return false;
    }
    let mut units: Vec<u16> = Vec::new();
    for name in names {
        if name.is_empty() {
            continue;
        }
        units.extend(name.encode_utf16());
        units.push(0);
    }
    units.push(0);
    let mut bytes = Vec::with_capacity(units.len() * 2);
    for unit in units {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let rc = unsafe {
        RegSetValueExW(
            hkey,
            PCWSTR(value.as_ptr()),
            Some(0),
            REG_MULTI_SZ,
            Some(bytes.as_slice()),
        )
    };
    let _ = unsafe { RegCloseKey(hkey) };
    rc.0 == 0
}

/// Persists pin order to both the per-user config file and the Taskband
/// registry value (`HKCU\...\Explorer\Taskband\WinShellPinOrder`, REG_MULTI_SZ)
/// without touching Explorer's binary `Favorites` blob.
pub fn save_taskbar_pin_order_names(names: &[String]) -> bool {
    let registry_ok = write_registry_pin_order(names);
    let Some(path) = taskbar_pin_order_path() else {
        return registry_ok;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let contents = names.join("\n");
    let file_ok = std::fs::write(path, contents).is_ok();
    file_ok || registry_ok
}

/// Saved pin file names (one per line, trimmed, blanks skipped). Falls back
/// to the Taskband registry value when the local config file is absent/empty.
pub fn taskbar_pin_order_names() -> Vec<String> {
    let mut from_file = Vec::new();
    if let Some(path) = taskbar_pin_order_path()
        && let Ok(text) = std::fs::read_to_string(path)
    {
        from_file = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
    }
    if !from_file.is_empty() {
        return from_file;
    }
    registry_pin_order_names()
}

fn reorder_paths_by_names(paths: &mut Vec<PathBuf>, names: &[String]) {
    let mut ordered = Vec::with_capacity(paths.len());
    for name in names {
        if let Some(index) = paths.iter().position(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case(name))
        }) {
            ordered.push(paths.remove(index));
        }
    }
    ordered.append(paths);
    *paths = ordered;
}

/// Applies the user's dragged taskbar pin order on top of the alphabetical
/// folder listing; unknown/removed pins are ignored and new pins go last.
pub fn apply_taskbar_pin_order(paths: &mut Vec<PathBuf>) {
    let names = taskbar_pin_order_names();
    if names.is_empty() {
        return;
    }
    reorder_paths_by_names(paths, &names);
}

/// Pinned shortcuts in the same visual order as the taskbar and Win+1..9.
pub fn ordered_pinned_taskbar_shortcuts() -> Vec<PathBuf> {
    let mut paths = pinned_taskbar_shortcuts();
    apply_taskbar_pin_order(&mut paths);
    paths
}

/// Removes one pinned taskbar shortcut. Safety: only `.lnk` files whose parent
/// directory canonicalizes to the configured pinned directory are accepted, so
/// a malformed path can never delete unrelated user files.
pub fn unpin_taskbar_shortcut(shortcut: &Path) -> Result<(), u32> {
    let dir = pinned_taskbar_dir().ok_or(2u32)?;
    unpin_taskbar_shortcut_in(shortcut, &dir)
}

/// Safety-checked form of [`unpin_taskbar_shortcut`] with an explicit pinned
/// directory so the containment rule can be unit-tested without env vars.
pub fn unpin_taskbar_shortcut_in(shortcut: &Path, pinned_dir: &Path) -> Result<(), u32> {
    if !shortcut
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        return Err(87);
    }
    let dir_canon =
        std::fs::canonicalize(pinned_dir).map_err(|err| err.raw_os_error().unwrap_or(2) as u32)?;
    // The file name must be a plain single component; canonicalizing the
    // parent directory resolves `..` and symlinks before containment check.
    let file_name = shortcut.file_name().ok_or(123u32)?;
    let parent = shortcut.parent().ok_or(123u32)?;
    let parent_canon =
        std::fs::canonicalize(parent).map_err(|err| err.raw_os_error().unwrap_or(2) as u32)?;
    if dir_canon != parent_canon {
        return Err(5);
    }
    let candidate = parent_canon.join(file_name);
    if !candidate.is_file() {
        return Err(2);
    }
    std::fs::remove_file(&candidate).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
}

/// Pins an executable to the taskbar by creating a `.lnk` in the user's
/// `User Pinned\TaskBar` folder, matching what Explorer does for
/// “固定到任务栏”. If an existing pinned shortcut already targets the same
/// executable it is reused instead of creating a duplicate.
pub fn pin_taskbar_executable(exe: &Path) -> Result<PathBuf, u32> {
    pin_taskbar_shortcut(exe, "", None)
}

/// Pins a shortcut with command-line arguments and an optional display stem.
/// Used by the single `win-shell.exe` to pin individual GUI modes (`files`,
/// `taskmgr`, `host --settings`, `island`) without launching the default host
/// mode by mistake.
pub fn pin_taskbar_shortcut(
    exe: &Path,
    arguments: &str,
    display_stem: Option<&str>,
) -> Result<PathBuf, u32> {
    let dir = pinned_taskbar_dir().ok_or(2u32)?;
    pin_taskbar_shortcut_in(exe, arguments, display_stem, &dir)
}

fn sanitize_shortcut_stem(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            ch if ch.is_control() => '_',
            ch => ch,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        win_locale::tr("应用").to_string()
    } else {
        trimmed.to_string()
    }
}

fn same_executable_target(left: &Path, right: &Path) -> bool {
    let canon = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let left = canon(left);
    let right = canon(right);
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

/// Writes one `.lnk` via the Shell COM interfaces. Kept as a standalone helper
/// so the COM initialization/uninitialization stays balanced on every path.
fn write_pinned_shortcut(
    exe: &Path,
    work_dir: &Path,
    arguments: &str,
    description: &str,
    candidate: &Path,
) -> Result<(), u32> {
    const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> Result<(), u32> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER)
                .map_err(|err| err.code().0 as u32)?;
            let exe_wide = wide(&exe.to_string_lossy());
            link.SetPath(PCWSTR(exe_wide.as_ptr()))
                .map_err(|err| err.code().0 as u32)?;
            if !arguments.is_empty() {
                let args_wide = wide(arguments);
                link.SetArguments(PCWSTR(args_wide.as_ptr()))
                    .map_err(|err| err.code().0 as u32)?;
            }
            if !work_dir.as_os_str().is_empty() {
                let work_wide = wide(&work_dir.to_string_lossy());
                let _ = link.SetWorkingDirectory(PCWSTR(work_wide.as_ptr()));
            }
            let desc_wide = wide(description);
            let _ = link.SetDescription(PCWSTR(desc_wide.as_ptr()));
            let _ = link.SetIconLocation(PCWSTR(exe_wide.as_ptr()), 0);
            let persist: IPersistFile = link.cast().map_err(|err| err.code().0 as u32)?;
            let lnk_wide = wide(&candidate.to_string_lossy());
            persist
                .Save(PCWSTR(lnk_wide.as_ptr()), true)
                .map_err(|err| err.code().0 as u32)
        }
    })();
    if init.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

fn same_pinned_shortcut(candidate: &Path, exe: &Path, arguments: &str) -> bool {
    resolve_shortcut_details(candidate).is_some_and(|(target, existing_args)| {
        same_executable_target(&target, exe)
            && existing_args.trim().eq_ignore_ascii_case(arguments.trim())
    })
}

/// Creates a taskbar-pinned `.lnk` for `exe` inside `pinned_dir`. Split out so
/// fixture-directory behaviour can be unit-tested without touching the real
/// user's taskbar.
pub fn pin_taskbar_executable_in(exe: &Path, pinned_dir: &Path) -> Result<PathBuf, u32> {
    pin_taskbar_shortcut_in(exe, "", None, pinned_dir)
}

pub fn pin_taskbar_shortcut_in(
    exe: &Path,
    arguments: &str,
    display_stem: Option<&str>,
    pinned_dir: &Path,
) -> Result<PathBuf, u32> {
    if !exe.is_file() {
        return Err(2);
    }
    std::fs::create_dir_all(pinned_dir).map_err(|err| err.raw_os_error().unwrap_or(1) as u32)?;
    // Reuse an existing shortcut that already points at this executable and
    // command line.
    if let Ok(entries) = std::fs::read_dir(pinned_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if same_pinned_shortcut(&path, exe, arguments) {
                return Ok(path);
            }
        }
    }
    let raw_stem = display_stem
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            exe.file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(win_locale::tr("应用"))
                .to_string()
        });
    let stem = sanitize_shortcut_stem(&raw_stem);
    let mut candidate = pinned_dir.join(format!("{stem}.lnk"));
    if candidate.exists() {
        let mut found = None;
        for index in 2..1000u32 {
            let alt = pinned_dir.join(format!("{stem} ({index}).lnk"));
            if !alt.exists() {
                found = Some(alt);
                break;
            }
        }
        candidate = found.ok_or(183u32)?;
    }
    let work_dir = exe.parent().unwrap_or_else(|| Path::new(""));
    let description = format!("{raw_stem} {}", arguments.trim());
    let created = write_pinned_shortcut(
        exe,
        work_dir,
        arguments,
        description.trim(),
        &candidate,
    );
    match created {
        Ok(()) => Ok(candidate),
        Err(code) => {
            let _ = std::fs::remove_file(&candidate);
            Err(code)
        }
    }
}

/// Cheap change detector for the taskbar pinned folder: sorted `(path, len,
/// mtime millis)` triples. The taskbar polls this at a low frequency and only
/// re-resolves shortcuts (COM) when the signature actually changes.
pub fn pinned_taskbar_signature() -> Vec<(PathBuf, u64, u64)> {
    let Some(dir) = pinned_taskbar_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, u64, u64)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            if !path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let modified = meta
                .modified()
                .ok()
                .and_then(|ts| ts.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            Some((path, meta.len(), modified))
        })
        .collect();
    out.sort_by(|left, right| left.0.cmp(&right.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_background_color_triplets() {
        assert_eq!(parse_background_color("0 0 0"), Some([0, 0, 0]));
        assert_eq!(parse_background_color("18 52 86"), Some([18, 52, 86]));
        assert_eq!(parse_background_color("300 2 3"), Some([255, 2, 3]));
        assert_eq!(parse_background_color("0 0"), None);
        assert_eq!(parse_background_color("x 0 0"), None);
    }

    #[test]
    fn wallpaper_mode_parses_registry_values() {
        assert_eq!(
            parse_wallpaper_mode(Some("10"), Some("0")),
            WallpaperMode::Fill
        );
        assert_eq!(
            parse_wallpaper_mode(Some("6"), Some("0")),
            WallpaperMode::Fit
        );
        assert_eq!(
            parse_wallpaper_mode(Some("2"), Some("0")),
            WallpaperMode::Stretch
        );
        assert_eq!(
            parse_wallpaper_mode(Some("0"), Some("0")),
            WallpaperMode::Center
        );
        assert_eq!(
            parse_wallpaper_mode(Some("22"), Some("0")),
            WallpaperMode::Span
        );
        assert_eq!(
            parse_wallpaper_mode(Some("10"), Some("1")),
            WallpaperMode::Tile
        );
        assert_eq!(parse_wallpaper_mode(None, None), WallpaperMode::Fill);
        assert_eq!(
            parse_wallpaper_mode(Some("bogus"), Some("0")),
            WallpaperMode::Fill
        );
    }

    #[test]
    fn wallpaper_dimensions_parse_supported_headers() {
        let mut png = vec![0u8; 24];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[16..20].copy_from_slice(&3840u32.to_be_bytes());
        png[20..24].copy_from_slice(&2160u32.to_be_bytes());
        assert_eq!(wallpaper_image_dimensions(&png), Some((3840, 2160)));

        let mut gif = vec![0u8; 10];
        gif[..6].copy_from_slice(b"GIF89a");
        gif[6..8].copy_from_slice(&640u16.to_le_bytes());
        gif[8..10].copy_from_slice(&480u16.to_le_bytes());
        assert_eq!(wallpaper_image_dimensions(&gif), Some((640, 480)));

        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&1024i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-768i32).to_le_bytes());
        assert_eq!(wallpaper_image_dimensions(&bmp), Some((1024, 768)));

        let mut jpeg = vec![0u8; 22];
        jpeg[..2].copy_from_slice(&[0xFF, 0xD8]);
        jpeg[2..4].copy_from_slice(&[0xFF, 0xE0]);
        jpeg[4..6].copy_from_slice(&4u16.to_be_bytes());
        jpeg[8..10].copy_from_slice(&[0xFF, 0xC0]);
        // SOF0: FF C0, length(2)=11, precision(1), height(2), width(2)
        jpeg[10..12].copy_from_slice(&11u16.to_be_bytes());
        jpeg[13..15].copy_from_slice(&1080u16.to_be_bytes());
        jpeg[15..17].copy_from_slice(&1920u16.to_be_bytes());
        assert_eq!(wallpaper_image_dimensions(&jpeg), Some((1920, 1080)));

        let mut webp = vec![0u8; 30];
        webp[..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        webp[12..16].copy_from_slice(b"VP8X");
        let w = 2559u32;
        let h = 1439u32;
        webp[24..27].copy_from_slice(&w.to_le_bytes()[..3]);
        webp[27..30].copy_from_slice(&h.to_le_bytes()[..3]);
        assert_eq!(wallpaper_image_dimensions(&webp), Some((2560, 1440)));
        assert_eq!(wallpaper_image_dimensions(b"not an image"), None);
    }

    #[test]
    fn theme_slideshow_parsing_and_index_rotation() {
        let theme = "; comment\n[Slideshow]\nImagesRootPath=C:\\Pictures\\Wallpapers\nInterval=5000\nShuffle=1\n";
        let settings = parse_theme_slideshow(theme).expect("slideshow settings");
        assert_eq!(settings.root, PathBuf::from("C:\\Pictures\\Wallpapers"));
        assert_eq!(settings.interval_ms, 5000);
        assert!(settings.shuffle);
        assert!(parse_theme_slideshow("[Slideshow]\nInterval=5000\n").is_none());
        let clamped = parse_theme_slideshow("[Slideshow]\nImagesRootPath=C:\\P\nInterval=10\n")
            .expect("clamped settings");
        assert_eq!(clamped.interval_ms, 1000);
        assert_eq!(slideshow_index_at(3, 1000, 0), 0);
        assert_eq!(slideshow_index_at(3, 1000, 999), 0);
        assert_eq!(slideshow_index_at(3, 1000, 1000), 1);
        assert_eq!(slideshow_index_at(3, 1000, 3500), 0);
        assert_eq!(slideshow_index_at(0, 1000, 9000), 0);
    }

    #[test]
    fn slideshow_shuffle_covers_all_images_and_avoids_boundary_repeat() {
        let settings = SlideshowSettings {
            root: PathBuf::new(),
            interval_ms: 1000,
            shuffle: true,
        };
        for cycle in 0..8u64 {
            let mut seen: Vec<usize> = (0..5)
                .map(|step| {
                    let now = (cycle * 5 + step) * 1000;
                    slideshow_index_for(&settings, 5, now)
                })
                .collect();
            seen.sort_unstable();
            assert_eq!(seen, vec![0, 1, 2, 3, 4]);
            if cycle > 0 {
                let last_prev = slideshow_index_for(&settings, 5, (cycle * 5 - 1) * 1000);
                let first_now = slideshow_index_for(&settings, 5, cycle * 5 * 1000);
                assert_ne!(last_prev, first_now);
            }
        }
        let ordered = SlideshowSettings {
            root: PathBuf::new(),
            interval_ms: 1000,
            shuffle: false,
        };
        assert_eq!(slideshow_index_for(&ordered, 4, 3000), 3);
        assert_eq!(slideshow_index_for(&ordered, 4, 4000), 0);
        assert_eq!(slideshow_index_for(&settings, 0, 5000), 0);
    }

    #[test]
    fn pin_order_reorders_known_names_and_appends_new() {
        let mut paths = vec![
            PathBuf::from(r"C:\pins\A Slot.lnk"),
            PathBuf::from(r"C:\pins\B Slot.lnk"),
            PathBuf::from(r"C:\pins\C Slot.lnk"),
        ];
        reorder_paths_by_names(
            &mut paths,
            &[
                "c slot.lnk".to_string(),
                "missing.lnk".to_string(),
                "A Slot.lnk".to_string(),
            ],
        );
        let names: Vec<String> = paths
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(names, vec!["C Slot.lnk", "A Slot.lnk", "B Slot.lnk"]);
    }

    #[test]
    fn decode_multi_sz_reads_every_entry_until_double_nul() {
        let mut units: Vec<u16> = Vec::new();
        for name in ["B Slot.lnk", "C Slot.lnk", "记事本.lnk"] {
            units.extend(name.encode_utf16());
            units.push(0);
        }
        units.push(0);
        assert_eq!(
            decode_multi_sz(&units),
            vec!["B Slot.lnk", "C Slot.lnk", "记事本.lnk"]
        );
        assert!(decode_multi_sz(&[0, 0]).is_empty());
        assert!(decode_multi_sz(&[]).is_empty());
    }

    #[test]
    fn unpin_only_removes_lnk_inside_pinned_dir() {
        let root =
            std::env::temp_dir().join(format!("win-shell-unpin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let pinned = root.join("pinned");
        let outside = root.join("outside");
        std::fs::create_dir_all(&pinned).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let inside_lnk = pinned.join("App.lnk");
        let outside_lnk = outside.join("Other.lnk");
        let inside_txt = pinned.join("notes.txt");
        std::fs::write(&inside_lnk, b"x").unwrap();
        std::fs::write(&outside_lnk, b"x").unwrap();
        std::fs::write(&inside_txt, b"x").unwrap();

        assert_eq!(unpin_taskbar_shortcut_in(&outside_lnk, &pinned), Err(5));
        assert!(outside_lnk.exists());
        assert_eq!(unpin_taskbar_shortcut_in(&inside_txt, &pinned), Err(87));
        assert!(inside_txt.exists());
        assert_eq!(unpin_taskbar_shortcut_in(&inside_lnk, &pinned), Ok(()));
        assert!(!inside_lnk.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pin_creates_lnk_and_reuses_existing_for_same_target() {
        let root = std::env::temp_dir().join(format!("win-shell-pin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let pinned = root.join("pinned");
        std::fs::create_dir_all(&root).unwrap();
        let current = std::env::current_exe().unwrap();
        let exe_a = root.join("Alpha.exe");
        let exe_b = root.join("Beta.exe");
        std::fs::copy(&current, &exe_a).unwrap();
        std::fs::copy(&current, &exe_b).unwrap();

        let first = pin_taskbar_executable_in(&exe_a, &pinned).unwrap();
        assert_eq!(first.file_name().unwrap(), "Alpha.lnk");
        assert!(first.is_file());
        let resolved = resolve_shortcut_target(&first).unwrap();
        assert!(same_executable_target(&resolved, &exe_a));

        // Same target again returns the existing shortcut without duplicates.
        assert_eq!(pin_taskbar_executable_in(&exe_a, &pinned).unwrap(), first);
        let count = std::fs::read_dir(&pinned)
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "lnk"))
            .count();
        assert_eq!(count, 1);

        // A same-named executable with a different target gets a unique name.
        let other_dir = root.join("other");
        std::fs::create_dir_all(&other_dir).unwrap();
        let exe_a2 = other_dir.join("Alpha.exe");
        std::fs::copy(&current, &exe_a2).unwrap();
        let second = pin_taskbar_executable_in(&exe_a2, &pinned).unwrap();
        assert_eq!(second.file_name().unwrap(), "Alpha (2).lnk");
        assert!(second.is_file());
        assert_ne!(second, first);

        assert_eq!(
            pin_taskbar_executable_in(&root.join("missing.exe"), &pinned),
            Err(2)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pin_with_arguments_creates_distinct_reusable_shortcuts() {
        let root = std::env::temp_dir().join(format!(
            "win-shell-pin-args-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let pinned = root.join("pinned");
        std::fs::create_dir_all(&root).unwrap();
        let current = std::env::current_exe().unwrap();
        let exe = root.join("win-shell.exe");
        std::fs::copy(&current, &exe).unwrap();

        let plain = pin_taskbar_shortcut_in(&exe, "", None, &pinned).unwrap();
        let taskmgr =
            pin_taskbar_shortcut_in(&exe, "taskmgr", Some("WinShell 任务管理器"), &pinned)
                .unwrap();
        let settings =
            pin_taskbar_shortcut_in(&exe, "host --settings", Some("WinShell 设置"), &pinned)
                .unwrap();
        assert_eq!(plain.file_name().unwrap(), "win-shell.lnk");
        assert_eq!(taskmgr.file_name().unwrap(), "WinShell 任务管理器.lnk");
        assert_eq!(settings.file_name().unwrap(), "WinShell 设置.lnk");
        assert_eq!(
            pin_taskbar_shortcut_in(&exe, "taskmgr", Some("WinShell 任务管理器"), &pinned).unwrap(),
            taskmgr
        );
        let (target, arguments) = resolve_shortcut_details(&taskmgr).unwrap();
        assert!(same_executable_target(&target, &exe));
        assert_eq!(arguments, "taskmgr");
        let (_, settings_args) = resolve_shortcut_details(&settings).unwrap();
        assert_eq!(settings_args, "host --settings");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn accent_color_is_abgr_and_lightened_for_taskbar() {
        assert_eq!(parse_accent_color(0xFFD47800), [0, 120, 212]);
        assert_eq!(encode_accent_color([0, 120, 212]), 0xFFD47800);
        assert_eq!(
            parse_accent_color(encode_accent_color([202, 80, 16])),
            [202, 80, 16]
        );
        assert_eq!(next_storage_days(1), 7);
        assert_eq!(next_storage_days(7), 14);
        assert_eq!(next_storage_days(30), 60);
        assert_eq!(next_storage_days(90), 1);
        assert_eq!(next_storage_days(999), 1);
        assert_eq!(lighten_taskbar_accent([0, 120, 212]), [0, 125, 220]);
        assert_eq!(lighten_taskbar_accent([255, 179, 0]), [255, 179, 0]);
        assert_eq!(parse_accent_color(0xFF0000FF), [255, 0, 0]);
    }

    #[test]
    fn monitor_wallpaper_selection_matches_exact_rect_and_ignores_empty_paths() {
        let primary = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let secondary = ScreenRect {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let entries = vec![
            (secondary, r"C:\walls\secondary.png".to_string()),
            (primary, r"C:\walls\primary.png".to_string()),
        ];
        assert_eq!(
            pick_monitor_wallpaper(primary, &entries),
            Some(PathBuf::from(r"C:\walls\primary.png"))
        );
        assert_eq!(
            pick_monitor_wallpaper(secondary, &entries),
            Some(PathBuf::from(r"C:\walls\secondary.png"))
        );
        // Off-by-one geometry and unknown monitors must not borrow a neighbour's image.
        let shifted = ScreenRect {
            left: 1,
            top: 0,
            right: 1921,
            bottom: 1080,
        };
        assert_eq!(pick_monitor_wallpaper(shifted, &entries), None);
        let empty = vec![
            (primary, "   ".to_string()),
            (secondary, r"C:\walls\secondary.png".to_string()),
        ];
        assert_eq!(pick_monitor_wallpaper(primary, &empty), None);
        assert_eq!(
            pick_monitor_wallpaper(secondary, &empty),
            Some(PathBuf::from(r"C:\walls\secondary.png"))
        );
        let degenerate = ScreenRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let degenerate_entries = vec![(degenerate, r"C:\walls\zero.png".to_string())];
        assert_eq!(
            pick_monitor_wallpaper(degenerate, &degenerate_entries),
            None
        );
    }

    #[test]
    fn taskbar_settings_defaults_follow_windows_11() {
        assert!(parse_taskbar_aligned_left(Some(0), 22000));
        assert!(!parse_taskbar_aligned_left(Some(1), 22000));
        assert!(!parse_taskbar_aligned_left(None, 22000));
        assert!(!parse_taskbar_aligned_left(None, 0));
        // Windows 10 / Server 2022 default to left-aligned taskbar and Start.
        assert!(parse_taskbar_aligned_left(None, 19045));
        assert!(parse_taskbar_aligned_left(None, 20348));
        assert!(!parse_taskbar_button_visible(Some(0)));
        assert!(parse_taskbar_button_visible(Some(1)));
        assert!(parse_taskbar_button_visible(None));
    }

    #[test]
    fn taskbar_position_and_behavior_parsers_follow_windows_11() {
        assert_eq!(parse_taskbar_position(None), DockEdge::Bottom);
        assert_eq!(parse_taskbar_position(Some(" unknown ")), DockEdge::Bottom);
        assert_eq!(parse_taskbar_position(Some("bottom")), DockEdge::Bottom);
        assert_eq!(parse_taskbar_position(Some("TOP")), DockEdge::Top);
        assert_eq!(parse_taskbar_position(Some("left")), DockEdge::Left);
        assert_eq!(parse_taskbar_position(Some("Right")), DockEdge::Right);
        for (edge, text) in [
            (DockEdge::Bottom, "bottom"),
            (DockEdge::Top, "top"),
            (DockEdge::Left, "left"),
            (DockEdge::Right, "right"),
        ] {
            assert_eq!(taskbar_position_registry_value(edge), text);
            assert_eq!(parse_taskbar_position(Some(text)), edge);
        }
        assert_eq!(taskbar_position_label(DockEdge::Left), "左侧");
    }

    #[test]
    fn taskbar_size_icon_size_badge_and_multimon_parsers_follow_windows_11() {
        assert_eq!(taskbar_size_registry_value(false), 0);
        assert_eq!(taskbar_size_registry_value(true), 1);
        assert_eq!(taskbar_size_label(false), "默认");
        assert_eq!(taskbar_size_label(true), "小");
        assert!(parse_taskbar_button_visible(None));
        assert!(!parse_taskbar_button_visible(Some(0)));

        assert_eq!(
            parse_taskbar_icon_size_preference(Some(0)),
            TaskbarIconSizePreference::AlwaysSmall
        );
        assert_eq!(
            parse_taskbar_icon_size_preference(Some(1)),
            TaskbarIconSizePreference::Never
        );
        assert_eq!(
            parse_taskbar_icon_size_preference(Some(2)),
            TaskbarIconSizePreference::WhenFull
        );
        assert_eq!(
            parse_taskbar_icon_size_preference(None),
            TaskbarIconSizePreference::WhenFull
        );
        assert_eq!(TaskbarIconSizePreference::AlwaysSmall.label(), "始终");
        assert_eq!(TaskbarIconSizePreference::Never.label(), "从不");
        assert_eq!(TaskbarIconSizePreference::WhenFull.label(), "任务栏已满时");
        assert_eq!(
            TaskbarIconSizePreference::WhenFull.next(),
            TaskbarIconSizePreference::AlwaysSmall
        );
        assert_eq!(
            TaskbarIconSizePreference::AlwaysSmall.next(),
            TaskbarIconSizePreference::Never
        );
        assert_eq!(
            TaskbarIconSizePreference::Never.next(),
            TaskbarIconSizePreference::WhenFull
        );

        assert!(taskbar_use_small_icons(
            TaskbarIconSizePreference::AlwaysSmall,
            2,
            500.0
        ));
        assert!(!taskbar_use_small_icons(
            TaskbarIconSizePreference::Never,
            100,
            500.0
        ));
        assert!(!taskbar_use_small_icons(
            TaskbarIconSizePreference::WhenFull,
            10,
            500.0
        ));
        assert!(taskbar_use_small_icons(
            TaskbarIconSizePreference::WhenFull,
            14,
            500.0
        ));
        assert!(!taskbar_use_small_icons(
            TaskbarIconSizePreference::WhenFull,
            0,
            0.0
        ));

        assert_eq!(taskbar_auto_hide_registry_value(false), 0);
        assert_eq!(taskbar_auto_hide_registry_value(true), 1);
        assert!(taskbar_auto_hide_available(crate::appbar::DockEdge::Bottom));
        assert!(!taskbar_auto_hide_available(crate::appbar::DockEdge::Top));
        assert!(!taskbar_auto_hide_available(crate::appbar::DockEdge::Left));
        assert!(!taskbar_auto_hide_available(crate::appbar::DockEdge::Right));

        assert_eq!(
            parse_taskbar_button_combine_mode(None),
            TaskbarButtonCombineMode::Always
        );
        assert_eq!(
            parse_taskbar_button_combine_mode(Some(0)),
            TaskbarButtonCombineMode::Always
        );
        assert_eq!(
            parse_taskbar_button_combine_mode(Some(1)),
            TaskbarButtonCombineMode::WhenFull
        );
        assert_eq!(
            parse_taskbar_button_combine_mode(Some(2)),
            TaskbarButtonCombineMode::Never
        );
        assert_eq!(TaskbarButtonCombineMode::Always.label(), "始终");
        assert_eq!(TaskbarButtonCombineMode::WhenFull.label(), "任务栏已满时");
        assert_eq!(TaskbarButtonCombineMode::Never.label(), "从不");
        assert_eq!(TaskbarButtonCombineMode::Always.registry_value(), 0);
        assert_eq!(TaskbarButtonCombineMode::WhenFull.registry_value(), 1);
        assert_eq!(TaskbarButtonCombineMode::Never.registry_value(), 2);
        assert_eq!(
            TaskbarButtonCombineMode::Always.next(),
            TaskbarButtonCombineMode::WhenFull
        );
        assert_eq!(
            TaskbarButtonCombineMode::WhenFull.next(),
            TaskbarButtonCombineMode::Never
        );
        assert_eq!(
            TaskbarButtonCombineMode::Never.next(),
            TaskbarButtonCombineMode::Always
        );
        assert_eq!(
            taskbar_button_combine_registry_name(true),
            "TaskbarGlomLevel"
        );
        assert_eq!(
            taskbar_button_combine_registry_name(false),
            "MMTaskbarGlomLevel"
        );
        assert!(taskbar_labelled_button_width("设置") >= TASKBAR_LABELLED_BUTTON_MIN_LOGICAL);
        assert!(
            taskbar_labelled_button_width(&"很长的窗口标题".repeat(20))
                <= TASKBAR_LABELLED_BUTTON_MAX_LOGICAL
        );
        assert!(taskbar_use_separate_buttons(
            TaskbarButtonCombineMode::Never,
            10_000.0,
            500.0
        ));
        assert!(!taskbar_use_separate_buttons(
            TaskbarButtonCombineMode::Always,
            100.0,
            500.0
        ));
        assert!(taskbar_use_separate_buttons(
            TaskbarButtonCombineMode::WhenFull,
            400.0,
            500.0
        ));
        assert!(!taskbar_use_separate_buttons(
            TaskbarButtonCombineMode::WhenFull,
            600.0,
            500.0
        ));
    }

    #[test]
    fn multi_monitor_taskbar_app_mode_parses_cycles_and_places_buttons() {
        assert_eq!(
            parse_multi_monitor_taskbar_app_mode(None),
            MultiMonitorTaskbarAppMode::AllTaskbars
        );
        assert_eq!(
            parse_multi_monitor_taskbar_app_mode(Some(1)),
            MultiMonitorTaskbarAppMode::MainAndWindowTaskbar
        );
        assert_eq!(
            parse_multi_monitor_taskbar_app_mode(Some(2)),
            MultiMonitorTaskbarAppMode::WindowTaskbarOnly
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::AllTaskbars.label(),
            "所有任务栏"
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::MainAndWindowTaskbar.label(),
            "主任务栏和窗口所在的任务栏"
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::WindowTaskbarOnly.label(),
            "仅窗口所在的任务栏"
        );
        assert_eq!(MultiMonitorTaskbarAppMode::AllTaskbars.registry_value(), 0);
        assert_eq!(
            MultiMonitorTaskbarAppMode::MainAndWindowTaskbar.registry_value(),
            1
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::WindowTaskbarOnly.registry_value(),
            2
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::AllTaskbars.next(),
            MultiMonitorTaskbarAppMode::MainAndWindowTaskbar
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::MainAndWindowTaskbar.next(),
            MultiMonitorTaskbarAppMode::WindowTaskbarOnly
        );
        assert_eq!(
            MultiMonitorTaskbarAppMode::WindowTaskbarOnly.next(),
            MultiMonitorTaskbarAppMode::AllTaskbars
        );
        assert_eq!(
            taskbar_app_placement(MultiMonitorTaskbarAppMode::AllTaskbars, false),
            TaskbarAppPlacement {
                show_pinned: true,
                show_local_windows_only: false
            }
        );
        assert_eq!(
            taskbar_app_placement(MultiMonitorTaskbarAppMode::MainAndWindowTaskbar, true),
            TaskbarAppPlacement {
                show_pinned: true,
                show_local_windows_only: false
            }
        );
        assert_eq!(
            taskbar_app_placement(MultiMonitorTaskbarAppMode::MainAndWindowTaskbar, false),
            TaskbarAppPlacement {
                show_pinned: false,
                show_local_windows_only: true
            }
        );
        assert_eq!(
            taskbar_app_placement(MultiMonitorTaskbarAppMode::WindowTaskbarOnly, true),
            TaskbarAppPlacement {
                show_pinned: false,
                show_local_windows_only: true
            }
        );
    }
}
