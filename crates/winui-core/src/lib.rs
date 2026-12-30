//! Shared Fluent 2 shell theme + DWM material policy.
//!
//! Every shell surface (Task Manager, File Explorer, Start menu, taskbar) needs the
//! same two answers before it paints its first frame:
//!
//! 1. Can this session actually show DWM Mica? (Windows 11 build, DWM composition,
//!    "Transparency effects" setting, high contrast, remote session, and virtual /
//!    indirect display adapters — DWM downgrades Mica to a flat colour on those.)
//! 2. Which Fluent tokens and RGBA overlays should be used for that decision?
//!
//! `MaterialCaps` gathers the facts using documented Win32 APIs only; `MaterialPolicy`
//! turns them into a `SurfaceMode` (plus the reasons for any fallback) so the UI can
//! either show Mica-backed translucency or solid surfaces with readable contrast.
//!
//! An explicit `WIN_SHELL_SURFACE=solid|translucent` environment variable overrides the
//! decision for debugging and for physical-vs-virtual display comparisons.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;

use gpui_kit::component::{Icon, Sizable as _, Theme, ThemeMode};
use gpui_kit::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE, DwmIsCompositionEnabled,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
    COLOR_WINDOWFRAME, COLOR_WINDOWTEXT, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW,
    EnumDisplayDevicesW, GetSysColor,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetSystemMetrics, GetWindowThreadProcessId, SM_REMOTESESSION,
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{BOOL, PCWSTR};

/// Renders a monochrome Fluent SVG path as a GPUI icon.
pub fn svg_icon(svg: &'static str, size: f32, color: u32) -> Icon {
    Icon::default()
        .data(svg.as_bytes())
        .with_size(px(size))
        .text_color(rgb(color))
}

/// Clips text to `max_chars` characters, appending an ellipsis when truncated.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// GPUI font that follows Windows' active UI font plus installed language
/// fonts (Microsoft YaHei UI, Yu Gothic UI, Malgun Gothic, ...), never bundling
/// fonts of its own.
pub fn native_ui_font() -> gpui_kit::Font {
    gpui_kit::Font {
        family: ".SystemUIFont".into(),
        fallbacks: Some(gpui_kit::FontFallbacks::from_fonts(
            win_locale::ui_font_fallbacks(),
        )),
        ..Default::default()
    }
}

/// Re-applies the non-client frame (native title bar / caption buttons) dark or
/// light mode for every top-level GPUI window owned by this process.
///
/// GPUI picks `DWMWA_USE_IMMERSIVE_DARK_MODE` from the *Windows* app theme when
/// a window is created, so when the shell follows an explicit override (for
/// example `WIN_SHELL_THEME=light` while Windows itself is dark) native caption
/// buttons and the title bar would otherwise keep the wrong colours.
pub fn apply_native_titlebar_theme(dark: bool) {
    struct Ctx {
        pid: u32,
        value: i32,
    }
    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &*(lparam.0 as *const Ctx) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != ctx.pid {
            return BOOL(1);
        }
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut class) };
        if len <= 0 {
            return BOOL(1);
        }
        if String::from_utf16_lossy(&class[..len as usize]) != "Zed::Window" {
            return BOOL(1);
        }
        let ptr = &ctx.value as *const i32 as *const c_void;
        let size = size_of::<i32>() as u32;
        let result =
            unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, ptr, size) };
        if result.is_err() {
            // Windows 10 1809–1909 used attribute 19 before it was renamed.
            let legacy = DWMWINDOWATTRIBUTE(19);
            let _ = unsafe { DwmSetWindowAttribute(hwnd, legacy, ptr, size) };
        }
        BOOL(1)
    }
    let ctx = Ctx {
        pid: unsafe { GetCurrentProcessId() },
        value: i32::from(dark),
    };
    let _ = unsafe {
        EnumWindows(
            Some(callback),
            LPARAM(&ctx as *const Ctx as *const c_void as isize),
        )
    };
}

/// Preferred DWM backdrop for a shell window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackdropMode {
    /// Opaque window; the client area paints its own background.
    None,
    /// `DWMSBT_MAINWINDOW` (regular Mica).
    Mica,
    /// `DWMSBT_TABBEDWINDOW` (Mica Alt, used by Explorer tabs / Start search field).
    MicaAlt,
    /// Desktop Acrylic (`DWMSBT_TRANSIENTWINDOW` / `ACCENT_ENABLE_ACRYLICBLURBEHIND`
    /// via `WindowBackgroundAppearance::Blurred`), used by the Start menu and flyouts.
    Acrylic,
}

/// How window surfaces (Root background + DataTable rows/cards) should paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceMode {
    /// Transparent root + low-alpha white overlays so the DWM Mica backdrop shows through.
    Translucent,
    /// Opaque dark Fluent surfaces, used when Mica is unavailable or visually downgraded.
    Solid,
}

/// Facts that determine whether DWM Mica can be rendered faithfully in this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MaterialCaps {
    /// Windows build number (`CurrentBuildNumber`), 0 when it could not be read.
    pub windows_build: u32,
    /// `DwmIsCompositionEnabled()`.
    pub composition_enabled: bool,
    /// User setting "Transparency effects" (`EnableTransparency`).
    pub transparency_enabled: bool,
    /// Whether a high-contrast theme is active.
    pub high_contrast: bool,
    /// Running inside a Remote Desktop session.
    pub remote_session: bool,
    /// An active display adapter looks like a virtual / indirect / mirrored display,
    /// where DWM downgrades Mica to a solid colour.
    pub virtual_display: bool,
}

impl MaterialCaps {
    /// Reads the current session's material capabilities.
    pub fn detect() -> Self {
        Self {
            windows_build: read_windows_build().unwrap_or(0),
            composition_enabled: dwm_composition_enabled(),
            transparency_enabled: read_transparency_enabled().unwrap_or(true),
            high_contrast: high_contrast_enabled(),
            remote_session: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
            virtual_display: active_virtual_display_detected(),
        }
    }

    /// True when DWM Mica can be expected to render with wallpaper tinting.
    pub fn mica_supported(&self) -> bool {
        self.fallback_reasons().is_empty()
    }

    /// Human-readable reasons why Mica is not used, in a stable order. Empty means
    /// Mica is fully supported on this session.
    pub fn fallback_reasons(&self) -> Vec<&'static str> {
        let mut reasons = Vec::new();
        if self.windows_build < 22000 {
            reasons.push(win_locale::tr("系统版本低于 Windows 11，不支持 Mica"));
        }
        if !self.composition_enabled {
            reasons.push(win_locale::tr("DWM 桌面合成未启用"));
        }
        if !self.transparency_enabled {
            reasons.push(win_locale::tr("系统“透明效果”已关闭"));
        }
        if self.high_contrast {
            reasons.push(win_locale::tr("高对比度模式已开启"));
        }
        if self.remote_session {
            reasons.push(win_locale::tr("当前为远程桌面会话"));
        }
        if self.virtual_display {
            reasons.push(win_locale::tr(
                "当前显示器为虚拟/镜像/间接显示适配器，DWM 将 Mica 降级为纯色",
            ));
        }
        reasons
    }
}

/// Resolved material decision for the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialPolicy {
    pub caps: MaterialCaps,
    pub mode: SurfaceMode,
    pub backdrop: BackdropMode,
}

impl MaterialPolicy {
    /// Maps capabilities to a surface mode and backdrop.
    pub fn from_caps(caps: &MaterialCaps) -> Self {
        if caps.mica_supported() {
            Self {
                caps: *caps,
                mode: SurfaceMode::Translucent,
                backdrop: BackdropMode::Mica,
            }
        } else {
            Self {
                caps: *caps,
                mode: SurfaceMode::Solid,
                backdrop: BackdropMode::None,
            }
        }
    }

    /// Detects capabilities and applies the optional `WIN_SHELL_SURFACE` override.
    pub fn detect() -> Self {
        let mut policy = Self::from_caps(&MaterialCaps::detect());
        match std::env::var("WIN_SHELL_SURFACE")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "solid" | "opaque" => {
                policy.mode = SurfaceMode::Solid;
                policy.backdrop = BackdropMode::None;
            }
            "translucent" | "mica" => {
                policy.mode = SurfaceMode::Translucent;
                policy.backdrop = BackdropMode::Mica;
            }
            _ => {}
        }
        policy
    }

    /// Re-targets the backdrop family for windows that use a different Mica flavour
    /// (e.g. File Explorer tabs use Mica Alt, Start menu uses Desktop Acrylic).
    /// Has no effect when translucency is unavailable.
    pub fn with_preferred_backdrop(mut self, backdrop: BackdropMode) -> Self {
        if self.mode == SurfaceMode::Translucent {
            self.backdrop = match backdrop {
                BackdropMode::MicaAlt => BackdropMode::MicaAlt,
                BackdropMode::Acrylic => BackdropMode::Acrylic,
                _ => BackdropMode::Mica,
            };
        }
        self
    }

    /// Convenience: detect capabilities + env override, then apply a preferred backdrop.
    pub fn detect_for(preferred: BackdropMode) -> Self {
        Self::detect().with_preferred_backdrop(preferred)
    }

    pub fn is_translucent(&self) -> bool {
        self.mode == SurfaceMode::Translucent
    }

    /// Window background appearance passed to `WindowOptions` / `open_window`.
    pub fn window_background(&self) -> WindowBackgroundAppearance {
        match self.backdrop {
            BackdropMode::None => WindowBackgroundAppearance::Opaque,
            BackdropMode::Mica => WindowBackgroundAppearance::MicaBackdrop,
            BackdropMode::MicaAlt => WindowBackgroundAppearance::MicaAltBackdrop,
            BackdropMode::Acrylic => WindowBackgroundAppearance::Blurred,
        }
    }
}

/// Active Windows visual theme variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeVariant {
    Dark,
    Light,
    HighContrast,
}

/// System colors used to build the high-contrast palette (0xRRGGBB).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemColors {
    pub window: u32,
    pub text: u32,
    pub highlight: u32,
    pub highlight_text: u32,
    pub button_face: u32,
    pub gray_text: u32,
    pub window_frame: u32,
}

impl SystemColors {
    /// Deterministic high-contrast preset (Windows High Contrast Black style),
    /// used for `WIN_SHELL_THEME=highcontrast` preview and unit tests.
    pub const HIGH_CONTRAST_PRESET: Self = Self {
        window: 0x000000,
        text: 0xffffff,
        highlight: 0xffff00,
        highlight_text: 0x000000,
        button_face: 0x000000,
        gray_text: 0xf0f0f0,
        window_frame: 0xffffff,
    };

    /// Reads the current Windows system colors (COLOR_WINDOW, COLOR_WINDOWTEXT, …).
    pub fn detect() -> Self {
        fn sys(index: windows::Win32::Graphics::Gdi::SYS_COLOR_INDEX) -> u32 {
            let color = unsafe { GetSysColor(index) };
            let r = color & 0xff;
            let g = (color >> 8) & 0xff;
            let b = (color >> 16) & 0xff;
            (r << 16) | (g << 8) | b
        }
        Self {
            window: sys(COLOR_WINDOW),
            text: sys(COLOR_WINDOWTEXT),
            highlight: sys(COLOR_HIGHLIGHT),
            highlight_text: sys(COLOR_HIGHLIGHTTEXT),
            button_face: sys(COLOR_BTNFACE),
            gray_text: sys(COLOR_GRAYTEXT),
            window_frame: sys(COLOR_WINDOWFRAME),
        }
    }
}

/// Which Windows personalization flag a surface follows.
///
/// Windows keeps two independent light/dark toggles: **Windows mode**
/// (`SystemUsesLightTheme`) drives the taskbar, Start menu, action center and
/// other shell chrome, while **app mode** (`AppsUseLightTheme`) drives File
/// Explorer, Task Manager and Settings. Windows 10 commonly runs a dark
/// taskbar with light apps, so shell surfaces must not share the app setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeScope {
    /// Application chrome (File Explorer, Task Manager, Settings).
    Apps,
    /// Windows shell surfaces (taskbar, Start, quick settings, calendar).
    System,
}

/// Resolved theme inputs read from Windows personalization / accessibility settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeConfig {
    pub variant: ThemeVariant,
    /// User accent color (`0xRRGGBB`), default Windows 11 blue `#0078D4`.
    pub accent_rgb: u32,
    pub hc_colors: SystemColors,
}

impl ThemeConfig {
    /// App-scope theme (`AppsUseLightTheme`); used by app windows.
    pub fn detect() -> Self {
        Self::detect_for_scope(ThemeScope::Apps)
    }

    /// Shell-scope theme (`SystemUsesLightTheme`); used by taskbar, Start and
    /// shell flyouts. Falls back to the app flag when the system value is
    /// missing (older builds / stripped registries).
    pub fn detect_system() -> Self {
        Self::detect_for_scope(ThemeScope::System)
    }

    pub fn detect_for_scope(scope: ThemeScope) -> Self {
        let real_hc = high_contrast_enabled();
        let real_hc_colors = real_hc.then(SystemColors::detect);
        let mut hc_colors = real_hc_colors.unwrap_or(SystemColors::HIGH_CONTRAST_PRESET);
        let registry_light = match scope {
            ThemeScope::Apps => read_apps_use_light_theme(),
            ThemeScope::System => read_system_uses_light_theme().or_else(read_apps_use_light_theme),
        };
        let env_theme = std::env::var("WIN_SHELL_THEME").ok();
        let variant = resolve_theme_variant(real_hc, registry_light, env_theme.as_deref());
        if variant == ThemeVariant::HighContrast && !real_hc {
            hc_colors = SystemColors::HIGH_CONTRAST_PRESET;
        }
        let accent_rgb = std::env::var("WIN_SHELL_ACCENT")
            .ok()
            .and_then(|s| parse_rgb_hex(&s))
            .or_else(read_accent_rgb)
            .unwrap_or(0x0078d4);
        Self {
            variant,
            accent_rgb,
            hc_colors,
        }
    }
}

/// Resolves high contrast > explicit env override > registry flag.
fn resolve_theme_variant(
    real_hc: bool,
    registry_light: Option<bool>,
    env_override: Option<&str>,
) -> ThemeVariant {
    let mut variant = if real_hc {
        ThemeVariant::HighContrast
    } else if registry_light.unwrap_or(false) {
        ThemeVariant::Light
    } else {
        ThemeVariant::Dark
    };
    if let Some(raw) = env_override {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => variant = ThemeVariant::Light,
            "dark" => variant = ThemeVariant::Dark,
            "highcontrast" | "high-contrast" | "hc" => variant = ThemeVariant::HighContrast,
            _ => {}
        }
    }
    variant
}

/// Complete resolved shell theme: variant, material policy and palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellTheme {
    pub variant: ThemeVariant,
    pub policy: MaterialPolicy,
    pub palette: ShellPalette,
}

impl ShellTheme {
    pub fn detect() -> Self {
        Self::from_policy(MaterialPolicy::detect(), ThemeConfig::detect())
    }

    pub fn detect_for(backdrop: BackdropMode) -> Self {
        Self::from_policy(MaterialPolicy::detect_for(backdrop), ThemeConfig::detect())
    }

    /// Shell-scope theme: follows `SystemUsesLightTheme` for taskbar, Start
    /// menu and shell flyouts so a dark Windows mode with light app mode (the
    /// Windows 10 default) keeps shell chrome dark while apps stay light.
    pub fn detect_system() -> Self {
        Self::from_policy(MaterialPolicy::detect(), ThemeConfig::detect_system())
    }

    pub fn detect_system_for(backdrop: BackdropMode) -> Self {
        Self::from_policy(
            MaterialPolicy::detect_for(backdrop),
            ThemeConfig::detect_system(),
        )
    }

    pub fn from_policy(mut policy: MaterialPolicy, config: ThemeConfig) -> Self {
        if config.variant == ThemeVariant::HighContrast {
            policy.mode = SurfaceMode::Solid;
            policy.backdrop = BackdropMode::None;
        }
        let palette = ShellPalette::for_variant(
            config.variant,
            policy.mode,
            config.accent_rgb,
            &config.hc_colors,
        );
        Self {
            variant: config.variant,
            policy,
            palette,
        }
    }

    pub fn is_light(&self) -> bool {
        self.variant == ThemeVariant::Light
    }

    pub fn is_high_contrast(&self) -> bool {
        self.variant == ThemeVariant::HighContrast
    }
}

/// Resolved RGBA palette for shell surfaces under a given [`SurfaceMode`] and theme variant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShellPalette {
    pub variant: ThemeVariant,
    pub mode: SurfaceMode,
    /// Accessible accent for foreground/borders/fills, 0xRRGGBB.
    pub accent: u32,
    /// Text/icon color placed on top of a solid accent fill, 0xRRGGBB.
    pub on_accent: u32,
    /// Primary text, 0xRRGGBB.
    pub text: u32,
    /// Muted secondary text, 0xRRGGBB.
    pub text_muted: u32,
    /// Warning / protected badge text, 0xRRGGBB.
    pub warning: u32,
    /// Card surface (summary cards, panels).
    pub card: Rgba,
    /// Selected / hover-strong surface (sidebar selected item, buttons).
    pub card_strong: Rgba,
    /// Subtle border around cards and panels.
    pub border: Rgba,
    /// Sidebar background.
    pub sidebar: Rgba,
    /// Content surface behind the main page.
    pub surface: Rgba,
}

impl ShellPalette {
    /// Backward-compatible dark palette for a surface mode (default Windows accent).
    pub fn for_mode(mode: SurfaceMode) -> Self {
        Self::for_variant(
            ThemeVariant::Dark,
            mode,
            0x0078d4,
            &SystemColors::HIGH_CONTRAST_PRESET,
        )
    }

    pub fn for_variant(
        variant: ThemeVariant,
        mode: SurfaceMode,
        accent_rgb: u32,
        hc: &SystemColors,
    ) -> Self {
        match variant {
            ThemeVariant::Dark => {
                let accent = accessible_accent_dark(accent_rgb);
                let (text, text_muted, warning) = (0xf3f3f3, 0xa9a9a9, 0xe0b15c);
                match mode {
                    SurfaceMode::Translucent => Self {
                        variant,
                        mode,
                        accent,
                        on_accent: 0x000000,
                        text,
                        text_muted,
                        warning,
                        card: rgba(0xffffff0d),
                        card_strong: rgba(0xffffff1a),
                        border: rgba(0xffffff1f),
                        sidebar: rgba(0xffffff0a),
                        surface: rgba(0xffffff08),
                    },
                    SurfaceMode::Solid => Self {
                        variant,
                        mode,
                        accent,
                        on_accent: 0x000000,
                        text,
                        text_muted,
                        warning,
                        card: rgb(0x2b2b2b),
                        card_strong: rgb(0x3a3a3a),
                        border: rgb(0x424242),
                        sidebar: rgb(0x242424),
                        surface: rgb(0x202020),
                    },
                }
            }
            ThemeVariant::Light => {
                let accent = accessible_accent_light(accent_rgb);
                let (text, text_muted, warning) = (0x1a1a1a, 0x5c5c5c, 0x8a5200);
                match mode {
                    SurfaceMode::Translucent => Self {
                        variant,
                        mode,
                        accent,
                        on_accent: 0xffffff,
                        text,
                        text_muted,
                        warning,
                        card: rgba(0xffffffb3),
                        card_strong: rgba(0x00000014),
                        border: rgba(0x00000024),
                        sidebar: rgba(0xffffff4d),
                        surface: rgba(0xffffff66),
                    },
                    SurfaceMode::Solid => Self {
                        variant,
                        mode,
                        accent,
                        on_accent: 0xffffff,
                        text,
                        text_muted,
                        warning,
                        card: rgb(0xffffff),
                        card_strong: rgb(0xe6e6e6),
                        border: rgb(0xd4d4d4),
                        sidebar: rgb(0xf3f3f3),
                        surface: rgb(0xf9f9f9),
                    },
                }
            }
            ThemeVariant::HighContrast => {
                let bg = hc.window;
                let fg = hc.text;
                let accent = ensure_contrast(hc.highlight, bg, 4.5);
                let muted = ensure_contrast(hc.gray_text, bg, 4.5);
                let warning = ensure_contrast(hc.highlight, bg, 4.5);
                let card = mix_rgb(bg, fg, 0.10);
                let card_strong = mix_rgb(bg, fg, 0.24);
                Self {
                    variant,
                    mode: SurfaceMode::Solid,
                    accent,
                    on_accent: hc.highlight_text,
                    text: ensure_contrast(fg, bg, 7.0),
                    text_muted: muted,
                    warning,
                    card: rgb(card),
                    card_strong: rgb(card_strong),
                    border: rgb(ensure_contrast(hc.window_frame, bg, 4.5)),
                    sidebar: rgb(card),
                    surface: rgb(bg),
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Theme-aware legacy color mapping
// ---------------------------------------------------------------------------
//
// Most painting code predates light/high-contrast support and uses literal dark
// Fluent colors. `themed_rgb` / `themed_rgba` remap those literals against the
// palette installed by `apply_theme_with` on the UI thread, so every surface —
// including the large custom-painted shell host — follows the active theme and
// the user's accent color. The dark theme returns literals unchanged (except
// blue accent literals, which follow the user accent).

thread_local! {
    static ACTIVE_PALETTE: RefCell<ShellPalette> =
        RefCell::new(ShellPalette::for_mode(SurfaceMode::Solid));
}

pub fn set_active_palette(palette: ShellPalette) {
    ACTIVE_PALETTE.with(|cell| *cell.borrow_mut() = palette);
}

pub fn active_palette() -> ShellPalette {
    ACTIVE_PALETTE.with(|cell| *cell.borrow())
}

/// Remaps a legacy `rgb(0xRRGGBB)` literal to the active theme palette.
pub fn themed_rgb(hex: u32) -> Rgba {
    map_legacy_color(hex, false, active_palette())
}

/// Same as [`themed_rgb`] but returns a packed `0xRRGGBB` value, for APIs that
/// take a raw hex colour (for example SVG icon tint helpers).
pub fn themed_hex(hex: u32) -> u32 {
    rgb_of_rgba(themed_rgb(hex))
}

/// Remaps a legacy `rgba(0xRRGGBBAA)` literal to the active theme palette.
pub fn themed_rgba(hex: u32) -> Rgba {
    map_legacy_color(hex, true, active_palette())
}

fn rgba_rgb(rgb: u32, alpha: f32) -> Rgba {
    Rgba {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
}

fn rgb_of_rgba(c: Rgba) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    (r << 16) | (g << 8) | b
}

fn linear_luminance(rgb: u32) -> f32 {
    fn lin(v: u32) -> f32 {
        let c = v as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    let r = (rgb >> 16) & 0xff;
    let g = (rgb >> 8) & 0xff;
    let b = rgb & 0xff;
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

fn contrast_ratio(a: u32, b: u32) -> f32 {
    let la = linear_luminance(a);
    let lb = linear_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn mix_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let ca = ((a >> shift) & 0xff) as f32;
        let cb = ((b >> shift) & 0xff) as f32;
        (ca + (cb - ca) * t).round() as u32
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

fn ensure_contrast(fg: u32, bg: u32, target: f32) -> u32 {
    if contrast_ratio(fg, bg) >= target {
        return fg;
    }
    let toward = if linear_luminance(bg) < 0.5 {
        0xffffff
    } else {
        0x000000
    };
    for step in 1..=20 {
        let candidate = mix_rgb(fg, toward, step as f32 / 20.0);
        if contrast_ratio(candidate, bg) >= target {
            return candidate;
        }
    }
    toward
}

fn accessible_accent_dark(rgb: u32) -> u32 {
    if rgb == 0x0078d4 {
        // Preserve the established Win11 dark accent (#60CDFF) for the default.
        return 0x60cdff;
    }
    ensure_contrast(rgb, 0x202020, 4.5)
}

fn accessible_accent_light(rgb: u32) -> u32 {
    if rgb == 0x0078d4 {
        return 0x005fb8;
    }
    ensure_contrast(rgb, 0xffffff, 4.5)
}

fn is_accent_like(r: u8, g: u8, b: u8) -> bool {
    let max = r.max(g).max(b);
    max >= 0x60 && b >= 0x60 && b as i32 - r as i32 >= 30 && g as i32 + 8 >= r as i32
}

/// Pure color mapper (also used by tests without touching the UI thread).
pub fn map_legacy_color(hex: u32, has_alpha: bool, p: ShellPalette) -> Rgba {
    let (r8, g8, b8, a8) = if has_alpha {
        (
            ((hex >> 24) & 0xff) as u8,
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
        )
    } else {
        (
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
            0xff,
        )
    };
    if a8 == 0 {
        return rgba(0x00000000);
    }
    let alpha = a8 as f32 / 255.0;
    let rgb_hex = ((r8 as u32) << 16) | ((g8 as u32) << 8) | b8 as u32;

    if is_accent_like(r8, g8, b8) {
        return rgba_rgb(p.accent, alpha);
    }
    if p.variant == ThemeVariant::Dark {
        return if has_alpha { rgba(hex) } else { rgb(hex) };
    }

    let max = r8.max(g8).max(b8);
    let min = r8.min(g8).min(b8);
    let chroma = max - min;
    let lum = linear_luminance(rgb_hex);
    let neutral = chroma <= 0x1a || (lum < 0.30 && chroma <= 0x30);

    if p.variant == ThemeVariant::HighContrast {
        if neutral {
            if lum >= 0.65 {
                if alpha < 0.5 {
                    if alpha <= 0.105 {
                        return rgba_rgb(rgb_of_rgba(p.card_strong), 1.0);
                    }
                    return rgba_rgb(rgb_of_rgba(p.border), 1.0);
                }
                return if alpha >= 0.95 {
                    rgba_rgb(p.text, 1.0)
                } else {
                    rgba_rgb(p.text, alpha.max(0.78))
                };
            }
            if lum <= 0.35 {
                if alpha < 0.9 {
                    return rgba_rgb(rgb_of_rgba(p.card), 1.0);
                }
                if lum <= 0.08 {
                    return rgba_rgb(rgb_of_rgba(p.surface), 1.0);
                }
                return rgba_rgb(rgb_of_rgba(p.card), 1.0);
            }
            if alpha < 0.5 {
                return rgba_rgb(rgb_of_rgba(p.border), 1.0);
            }
            return rgba_rgb(p.text_muted, alpha);
        }
        let adjusted = ensure_contrast(rgb_hex, rgb_of_rgba(p.surface), 4.5);
        return rgba_rgb(adjusted, alpha);
    }

    // Light theme
    if neutral {
        if lum >= 0.70 {
            if alpha >= 0.55 {
                if lum >= 0.93 {
                    return rgba_rgb(p.text, alpha);
                }
                return rgba_rgb(p.text_muted, alpha);
            }
            // White translucent overlays become dark overlays on light surfaces.
            return rgba_rgb(0x000000, (alpha * 0.85).clamp(0.04, 1.0));
        }
        if lum <= 0.30 {
            if chroma <= 4 && lum > 0.14 {
                return rgba_rgb(rgb_of_rgba(p.border), alpha.max(0.9));
            }
            if alpha < 0.99 {
                return rgba_rgb(rgb_of_rgba(p.card), 1.0);
            }
            if lum <= 0.125 {
                return rgba_rgb(rgb_of_rgba(p.surface), 1.0);
            }
            return rgba_rgb(rgb_of_rgba(p.card), 1.0);
        }
        if alpha < 0.5 {
            return rgba_rgb(0x000000, (alpha * 0.75).clamp(0.04, 0.75));
        }
        return rgba_rgb(p.text_muted, alpha);
    }

    // Colored status/badge colors: keep hue, enforce readable contrast on light.
    let adjusted = ensure_contrast(rgb_hex, 0xffffff, 3.0);
    rgba_rgb(adjusted, alpha)
}

fn rgba_to_hsla(c: Rgba) -> Hsla {
    let (r, g, b) = (c.r, c.g, c.b);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < 1e-6 {
        return hsla(0.0, 0.0, l, c.a);
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let h = if (max - r).abs() < 1e-6 {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if (max - g).abs() < 1e-6 {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    hsla(h, s, l, c.a)
}

fn hsla_from_rgb(rgb: u32, alpha: f32) -> Hsla {
    rgba_to_hsla(rgba_rgb(rgb, alpha))
}

/// Installs Fluent tokens for the resolved theme and records it for legacy color mapping.
pub fn apply_theme_with(cx: &mut App, theme: &ShellTheme) {
    set_active_palette(theme.palette);
    let palette = theme.palette;
    let gpui_mode = if theme.variant == ThemeVariant::Light {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    Theme::change(gpui_mode, None, cx);
    let tokens = &mut Theme::global_mut(cx).tokens;
    match (theme.variant, theme.policy.mode) {
        (ThemeVariant::HighContrast, _) => {
            let bg = rgb_of_rgba(palette.surface);
            let text = palette.text;
            let mid = mix_rgb(bg, text, 0.22);
            tokens.background = hsla_from_rgb(bg, 1.0).into();
            tokens.table = hsla_from_rgb(bg, 1.0).into();
            tokens.table_even = hsla_from_rgb(mid, 1.0).into();
            tokens.table_head = hsla_from_rgb(bg, 1.0).into();
            tokens.table_hover = hsla_from_rgb(rgb_of_rgba(palette.card_strong), 1.0).into();
            tokens.table_active = hsla_from_rgb(rgb_of_rgba(palette.card_strong), 1.0).into();
        }
        (ThemeVariant::Light, SurfaceMode::Translucent) => {
            tokens.background = hsla(0.0, 0.0, 0.0, 0.0).into();
            tokens.table = hsla(0.0, 0.0, 1.0, 0.35).into();
            tokens.table_even = hsla(0.0, 0.0, 1.0, 0.45).into();
            tokens.table_head = hsla(0.0, 0.0, 1.0, 0.0).into();
            tokens.table_hover = hsla(0.0, 0.0, 1.0, 0.58).into();
            tokens.table_active = hsla(0.0, 0.0, 1.0, 0.70).into();
        }
        (ThemeVariant::Light, SurfaceMode::Solid) => {
            tokens.background = hsla_from_rgb(rgb_of_rgba(palette.surface), 1.0).into();
            tokens.table = hsla_from_rgb(0xffffff, 1.0).into();
            tokens.table_even = hsla_from_rgb(0xf7f7f7, 1.0).into();
            tokens.table_head = hsla_from_rgb(rgb_of_rgba(palette.surface), 1.0).into();
            tokens.table_hover = hsla_from_rgb(0xececec, 1.0).into();
            tokens.table_active = hsla_from_rgb(0xe2e2e2, 1.0).into();
        }
        (_, SurfaceMode::Translucent) => {
            tokens.background = hsla(0.0, 0.0, 0.0, 0.0).into();
            tokens.table = hsla(0.0, 0.0, 1.0, 0.02).into();
            tokens.table_even = hsla(0.0, 0.0, 1.0, 0.045).into();
            tokens.table_head = hsla(0.0, 0.0, 1.0, 0.0).into();
            tokens.table_hover = hsla(0.0, 0.0, 1.0, 0.09).into();
            tokens.table_active = hsla(0.0, 0.0, 1.0, 0.13).into();
        }
        (_, SurfaceMode::Solid) => {
            tokens.background = hsla(0.0, 0.0, 0.125, 1.0).into();
            tokens.table = hsla(0.0, 0.0, 0.145, 1.0).into();
            tokens.table_even = hsla(0.0, 0.0, 0.165, 1.0).into();
            tokens.table_head = hsla(0.0, 0.0, 0.125, 1.0).into();
            tokens.table_hover = hsla(0.0, 0.0, 0.22, 1.0).into();
            tokens.table_active = hsla(0.0, 0.0, 0.27, 1.0).into();
        }
    }
}

/// Installs the dark Fluent theme for a surface mode (legacy entry point).
pub fn apply_theme(cx: &mut App, mode: SurfaceMode) {
    let palette = ShellPalette::for_mode(mode);
    set_active_palette(palette);
    let mut policy = MaterialPolicy::from_caps(&MaterialCaps::default());
    policy.mode = mode;
    policy.backdrop = if mode == SurfaceMode::Translucent {
        BackdropMode::Mica
    } else {
        BackdropMode::None
    };
    let theme = ShellTheme {
        variant: ThemeVariant::Dark,
        policy,
        palette,
    };
    apply_theme_with(cx, &theme);
}

// ---------------------------------------------------------------------------
// Win32 capability probes (documented APIs only)
// ---------------------------------------------------------------------------

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_z_to_string(wide: &[u16]) -> String {
    let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len])
}

unsafe fn reg_dword(hkey: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let subkey_w = wide(subkey);
    let value_w = wide(value);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let rc = unsafe {
        RegGetValueW(
            hkey,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut _ as *mut c_void),
            Some(&mut size),
        )
    };
    (rc == ERROR_SUCCESS).then_some(data)
}

unsafe fn reg_string(hkey: HKEY, subkey: &str, value: &str) -> Option<String> {
    let subkey_w = wide(subkey);
    let value_w = wide(value);
    let mut size = 0u32;
    let rc = unsafe {
        RegGetValueW(
            hkey,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || size == 0 {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let rc = unsafe {
        RegGetValueW(
            hkey,
            PCWSTR(subkey_w.as_ptr()),
            PCWSTR(value_w.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    Some(wide_z_to_string(&buf))
}

fn read_windows_build() -> Option<u32> {
    let raw = unsafe {
        reg_string(
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
            "CurrentBuildNumber",
        )
    }?;
    raw.trim().parse::<u32>().ok()
}

fn read_transparency_enabled() -> Option<bool> {
    let value = unsafe {
        reg_dword(
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "EnableTransparency",
        )
    }?;
    Some(value != 0)
}

fn read_apps_use_light_theme() -> Option<bool> {
    let value = unsafe {
        reg_dword(
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "AppsUseLightTheme",
        )
    }?;
    Some(value != 0)
}

/// Windows-mode light flag. Kept separate from `AppsUseLightTheme` because
/// Windows 10/11 allow dark taskbar + light apps (and vice versa).
fn read_system_uses_light_theme() -> Option<bool> {
    let value = unsafe {
        reg_dword(
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "SystemUsesLightTheme",
        )
    }?;
    Some(value != 0)
}

fn parse_rgb_hex(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("0x"))
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if stripped.len() != 6 || !stripped.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(stripped, 16)
        .ok()
        .map(|v| v & 0xff_ffff)
}

/// Reads the Windows accent color (stored as ABGR in `HKCU\...\DWM\AccentColor`).
fn read_accent_rgb() -> Option<u32> {
    let raw = unsafe {
        reg_dword(
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\DWM",
            "AccentColor",
        )
    }?;
    let r = raw & 0xff;
    let g = (raw >> 8) & 0xff;
    let b = (raw >> 16) & 0xff;
    Some((r << 16) | (g << 8) | b)
}

fn dwm_composition_enabled() -> bool {
    unsafe { DwmIsCompositionEnabled() }
        .map(|enabled| enabled.as_bool())
        .unwrap_or(false)
}

fn high_contrast_enabled() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size_of::<HIGHCONTRASTW>() as u32,
            Some(&mut hc as *mut _ as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && (hc.dwFlags.0 & HCF_HIGHCONTRASTON.0) != 0
}

/// True when any active display adapter is a virtual / indirect / mirrored / remote
/// adapter. DWM renders Mica as a flat colour in such sessions (observed on
/// GameViewer Virtual Display Adapter and native Win11 apps alike).
fn active_virtual_display_detected() -> bool {
    const KEYWORDS: [&str; 8] = [
        "virtual",
        "indirect",
        "mirror",
        "remote",
        "gameviewer",
        "parsec",
        "spacedesk",
        "idd",
    ];
    let mut index = 0u32;
    loop {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        let ok = unsafe { EnumDisplayDevicesW(None, index, &mut device, 0) }.as_bool();
        if !ok {
            break;
        }
        index += 1;
        if index > 64 {
            break;
        }
        let active = (device.StateFlags.0 & DISPLAY_DEVICE_ACTIVE.0) != 0;
        if !active {
            continue;
        }
        let name = wide_z_to_string(&device.DeviceString).to_ascii_lowercase();
        if KEYWORDS.iter().any(|keyword| name.contains(keyword)) {
            return true;
        }
        if let Some(desc) = display_monitor_description(&device.DeviceName) {
            let desc = desc.to_ascii_lowercase();
            if KEYWORDS.iter().any(|keyword| desc.contains(keyword)) {
                return true;
            }
        }
    }
    false
}

fn display_monitor_description(adapter_name: &[u16]) -> Option<String> {
    let mut monitor = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    let ok =
        unsafe { EnumDisplayDevicesW(PCWSTR(adapter_name.as_ptr()), 0, &mut monitor, 0) }.as_bool();
    ok.then(|| wide_z_to_string(&monitor.DeviceString))
}

#[cfg(test)]
mod tests {
    use super::{
        BackdropMode, MaterialCaps, MaterialPolicy, ShellPalette, ShellTheme, SurfaceMode,
        SystemColors, ThemeConfig, ThemeScope, ThemeVariant, active_virtual_display_detected,
        contrast_ratio, dwm_composition_enabled, map_legacy_color, parse_rgb_hex,
        read_transparency_enabled, read_windows_build, resolve_theme_variant, rgb_of_rgba,
    };

    fn win11_caps() -> MaterialCaps {
        MaterialCaps {
            windows_build: 26300,
            composition_enabled: true,
            transparency_enabled: true,
            high_contrast: false,
            remote_session: false,
            virtual_display: false,
        }
    }

    #[test]
    fn win11_healthy_session_uses_mica_translucency() {
        let caps = win11_caps();
        assert!(caps.mica_supported());
        let policy = MaterialPolicy::from_caps(&caps);
        assert_eq!(policy.mode, SurfaceMode::Translucent);
        assert_eq!(policy.backdrop, BackdropMode::Mica);
        assert!(policy.is_translucent());
    }

    #[test]
    fn every_fallback_condition_forces_solid_surfaces() {
        let cases: Vec<(&str, MaterialCaps)> = vec![
            (
                "win10",
                MaterialCaps {
                    windows_build: 19045,
                    ..win11_caps()
                },
            ),
            (
                "no composition",
                MaterialCaps {
                    composition_enabled: false,
                    ..win11_caps()
                },
            ),
            (
                "transparency off",
                MaterialCaps {
                    transparency_enabled: false,
                    ..win11_caps()
                },
            ),
            (
                "high contrast",
                MaterialCaps {
                    high_contrast: true,
                    ..win11_caps()
                },
            ),
            (
                "remote session",
                MaterialCaps {
                    remote_session: true,
                    ..win11_caps()
                },
            ),
            (
                "virtual display",
                MaterialCaps {
                    virtual_display: true,
                    ..win11_caps()
                },
            ),
        ];
        for (name, caps) in cases {
            let policy = MaterialPolicy::from_caps(&caps);
            assert_eq!(policy.mode, SurfaceMode::Solid, "{name}");
            assert_eq!(policy.backdrop, BackdropMode::None, "{name}");
            assert!(!caps.fallback_reasons().is_empty(), "{name}");
        }
    }

    #[test]
    fn fallback_reasons_are_all_reported() {
        let caps = MaterialCaps {
            windows_build: 19045,
            composition_enabled: false,
            transparency_enabled: false,
            high_contrast: true,
            remote_session: true,
            virtual_display: true,
        };
        assert_eq!(caps.fallback_reasons().len(), 6);
    }

    #[test]
    fn theme_scope_separates_windows_mode_from_app_mode() {
        // Windows 10 default: dark Windows mode + light apps.
        assert_eq!(
            resolve_theme_variant(false, Some(false), None),
            ThemeVariant::Dark
        );
        assert_eq!(
            resolve_theme_variant(false, Some(true), None),
            ThemeVariant::Light
        );
        assert_eq!(resolve_theme_variant(false, None, None), ThemeVariant::Dark);
        // High contrast wins over registry, explicit env overrides everything.
        assert_eq!(
            resolve_theme_variant(true, Some(true), None),
            ThemeVariant::HighContrast
        );
        assert_eq!(
            resolve_theme_variant(true, Some(false), Some("light")),
            ThemeVariant::Light
        );
        assert_eq!(
            resolve_theme_variant(false, Some(true), Some(" DARK ")),
            ThemeVariant::Dark
        );
        assert_eq!(
            resolve_theme_variant(false, Some(true), Some("high-contrast")),
            ThemeVariant::HighContrast
        );
        assert_eq!(
            resolve_theme_variant(false, Some(true), Some("unknown")),
            ThemeVariant::Light
        );
        // Scope enum is distinct for apps vs shell chrome.
        assert_ne!(ThemeScope::Apps, ThemeScope::System);
        // Shell-scope config shares accent/high-contrast inputs with app scope.
        let apps = ThemeConfig::detect_for_scope(ThemeScope::Apps);
        let system = ThemeConfig::detect_for_scope(ThemeScope::System);
        assert_eq!(apps.accent_rgb, system.accent_rgb);
        assert_eq!(apps.hc_colors, system.hc_colors);
    }

    #[test]
    fn probes_return_plausible_values_on_this_machine() {
        // These read real machine state, so assert only invariants that must hold.
        let build = read_windows_build().unwrap_or(0);
        assert!(build == 0 || build >= 7600, "unexpected build {build}");
        assert!(dwm_composition_enabled());
        assert!(read_transparency_enabled().is_some());
        let _ = active_virtual_display_detected();
    }

    #[test]
    fn acrylic_backdrop_maps_to_blurred_and_falls_back_when_solid() {
        let healthy =
            MaterialPolicy::from_caps(&win11_caps()).with_preferred_backdrop(BackdropMode::Acrylic);
        assert_eq!(healthy.mode, SurfaceMode::Translucent);
        assert_eq!(healthy.backdrop, BackdropMode::Acrylic);
        assert_eq!(
            healthy.window_background(),
            gpui_kit::WindowBackgroundAppearance::Blurred
        );

        let fallback_caps = MaterialCaps {
            virtual_display: true,
            ..win11_caps()
        };
        let fallback = MaterialPolicy::from_caps(&fallback_caps)
            .with_preferred_backdrop(BackdropMode::Acrylic);
        assert_eq!(fallback.mode, SurfaceMode::Solid);
        assert_eq!(fallback.backdrop, BackdropMode::None);
        assert_eq!(
            fallback.window_background(),
            gpui_kit::WindowBackgroundAppearance::Opaque
        );
    }

    #[test]
    fn palette_differs_between_modes() {
        let translucent = ShellPalette::for_mode(SurfaceMode::Translucent);
        let solid = ShellPalette::for_mode(SurfaceMode::Solid);
        assert_ne!(translucent.card, solid.card);
        assert_eq!(translucent.accent, solid.accent);
        assert_eq!(solid.card.a, 1.0);
        assert!(translucent.card.a < 0.2);
    }

    #[test]
    fn light_palette_has_dark_text_and_distinct_surfaces() {
        let translucent = ShellPalette::for_variant(
            ThemeVariant::Light,
            SurfaceMode::Translucent,
            0x0078d4,
            &SystemColors::HIGH_CONTRAST_PRESET,
        );
        let solid = ShellPalette::for_variant(
            ThemeVariant::Light,
            SurfaceMode::Solid,
            0x0078d4,
            &SystemColors::HIGH_CONTRAST_PRESET,
        );
        assert_eq!(translucent.variant, ThemeVariant::Light);
        assert!(super::linear_luminance(translucent.text) < 0.1);
        assert!(super::linear_luminance(rgb_of_rgba(solid.surface)) > 0.75);
        assert_eq!(translucent.accent, 0x005fb8);
        assert_eq!(solid.on_accent, 0xffffff);
        assert!(contrast_ratio(translucent.accent, 0xffffff) >= 4.5);
    }

    #[test]
    fn high_contrast_theme_forces_solid_and_uses_system_colors() {
        let mut config = ThemeConfig {
            variant: ThemeVariant::HighContrast,
            accent_rgb: 0x0078d4,
            hc_colors: SystemColors::HIGH_CONTRAST_PRESET,
        };
        let theme = ShellTheme::from_policy(MaterialPolicy::from_caps(&win11_caps()), config);
        assert_eq!(theme.variant, ThemeVariant::HighContrast);
        assert_eq!(theme.policy.mode, SurfaceMode::Solid);
        assert_eq!(theme.policy.backdrop, BackdropMode::None);
        let p = theme.palette;
        assert_eq!(rgb_of_rgba(p.surface), 0x000000);
        assert_eq!(p.text, 0xffffff);
        assert_eq!(p.accent, 0xffff00);
        assert_eq!(p.on_accent, 0x000000);
        assert!(contrast_ratio(p.text, 0x000000) >= 20.9);
        // High Contrast White system colors must produce a readable light scheme.
        config.hc_colors = SystemColors {
            window: 0xffffff,
            text: 0x000000,
            highlight: 0x0000ff,
            highlight_text: 0xffffff,
            button_face: 0xffffff,
            gray_text: 0x333333,
            window_frame: 0x000000,
        };
        let white = ShellTheme::from_policy(MaterialPolicy::from_caps(&win11_caps()), config);
        assert_eq!(rgb_of_rgba(white.palette.surface), 0xffffff);
        assert!(contrast_ratio(white.palette.text, 0xffffff) >= 7.0);
        assert!(contrast_ratio(rgb_of_rgba(white.palette.border), 0xffffff) >= 4.5);
    }

    #[test]
    fn custom_accent_is_adjusted_for_contrast_and_propagates_to_literals() {
        let red = ShellPalette::for_variant(
            ThemeVariant::Dark,
            SurfaceMode::Solid,
            0xff0000,
            &SystemColors::HIGH_CONTRAST_PRESET,
        );
        assert_ne!(red.accent, 0x60cdff);
        assert!(contrast_ratio(red.accent, 0x202020) >= 4.5);
        let mapped = map_legacy_color(0x4cc2ff, false, red);
        assert_eq!(rgb_of_rgba(mapped), red.accent);

        let yellow = ShellPalette::for_variant(
            ThemeVariant::Light,
            SurfaceMode::Solid,
            0xffff00,
            &SystemColors::HIGH_CONTRAST_PRESET,
        );
        assert!(contrast_ratio(yellow.accent, 0xffffff) >= 4.5);
        let mapped = map_legacy_color(0x60cdff, false, yellow);
        assert_eq!(rgb_of_rgba(mapped), yellow.accent);
        // Default dark accent remains the established #60CDFF.
        assert_eq!(ShellPalette::for_mode(SurfaceMode::Solid).accent, 0x60cdff);
    }

    #[test]
    fn legacy_colors_remap_for_light_and_high_contrast() {
        let light = ShellPalette::for_variant(
            ThemeVariant::Light,
            SurfaceMode::Solid,
            0x0078d4,
            &SystemColors::HIGH_CONTRAST_PRESET,
        );
        let white_text = map_legacy_color(0xffffff, false, light);
        assert_eq!(rgb_of_rgba(white_text), light.text);
        let dark_panel = map_legacy_color(0x262b30f8, true, light);
        assert_eq!(rgb_of_rgba(dark_panel), rgb_of_rgba(light.card));
        assert_eq!(dark_panel.a, 1.0);
        let white_overlay = map_legacy_color(0xffffff14, true, light);
        assert!(white_overlay.r < 0.1 && white_overlay.a < 0.2);

        let hc = ShellPalette::for_variant(
            ThemeVariant::HighContrast,
            SurfaceMode::Solid,
            0x0078d4,
            &SystemColors::HIGH_CONTRAST_PRESET,
        );
        assert_eq!(rgb_of_rgba(map_legacy_color(0xffffff, false, hc)), 0xffffff);
        assert_eq!(rgb_of_rgba(map_legacy_color(0x1f2326, false, hc)), 0x000000);
        assert_eq!(rgb_of_rgba(map_legacy_color(0x4cc2ff, false, hc)), 0xffff00);

        // Dark theme without custom accent must preserve legacy literals verbatim.
        let dark = ShellPalette::for_mode(SurfaceMode::Solid);
        assert_eq!(
            rgb_of_rgba(map_legacy_color(0x262b30ff, true, dark)),
            0x262b30
        );
        assert_eq!(
            rgb_of_rgba(map_legacy_color(0xffffff14, true, dark)),
            0xffffff
        );
    }

    #[test]
    fn rgb_hex_parser_accepts_common_forms() {
        assert_eq!(parse_rgb_hex("#FF8800"), Some(0xff8800));
        assert_eq!(parse_rgb_hex("0x00ff00"), Some(0x00ff00));
        assert_eq!(parse_rgb_hex("123456"), Some(0x123456));
        assert_eq!(parse_rgb_hex("#12345"), None);
        assert_eq!(parse_rgb_hex("zzzzzz"), None);
    }
}
