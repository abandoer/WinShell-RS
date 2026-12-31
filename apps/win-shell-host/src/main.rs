#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Rust shell host — P4 first slice.
//!
//! Two-window preview shell that runs without replacing `explorer.exe`:
//! * a bottom-most full-screen desktop window (wallpaper + real/fixture
//!   desktop icons, selection, double-click launch);
//! * a topmost taskbar window (centered Start button, live taskbar buttons for
//!   real top-level windows, tray icons + clock/date).
//!
//! Implemented through P4 step 6: AppBar work-area reservation (with local
//! fallback when no shell desktop is present), `Shell_TrayWnd` notification
//! area protocol + tray icon hosting, notification capture + quick
//! settings/notification panel, desktop interaction (marquee selection, group
//! drag, inline rename, context menus, delete-confirm modal + recycle bin,
//! new folder, persisted icon positions), and taskbar window thumbnail
//! previews (PrintWindow capture, hover tracking, click-to-activate, bottom/top
//! dock aware).
//!
//! Deliberately not yet implemented in this slice (later P4 steps): folder
//! open routing/IFEO, shell install/watchdog/restore, and taking over
//! `explorer.exe`. Nothing here writes to the registry or system shell
//! configuration.

mod library;
mod settings_ui;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use library::{
    DesktopLayout, MAX_LAYOUT_COLS, OverflowFrameMetrics, TRAY_OVERFLOW_CELL, TRAY_OVERFLOW_COLS,
    TRAY_OVERFLOW_GAP, TRAY_OVERFLOW_PAD, TaskbarClientGeometry, TrayOverflowPlacement,
    VirtualDesktopKind, apply_tray_drag_reorder, cell_at_point, desktop_logical_geometry,
    desktop_positions_path, display_name, dpi_scale, is_virtual_desktop_path, load_desktop_entries,
    load_layout_from, load_tray_order, load_tray_visible, local_logical_rect, merge_window_order,
    nearest_free_cell, new_folder_name, place_tray_overflow, rects_intersect, save_layout_to,
    save_tray_order, save_tray_snapshot, sort_tray_icons_for_area, to_physical, tray_icon_key,
    tray_overflow_height, tray_overflow_width, virtual_desktop_kind,
};
use win_sysinfo::appbar::{DockEdge, appbar_callback_message, register_appbar};
use win_sysinfo::calendar;
use win_sysinfo::desktop_style::{
    MultiMonitorTaskbarAppMode, TaskbarButtonCombineMode, TaskbarIconSizePreference, WallpaperMode,
};
use win_sysinfo::quick_settings::{
    QuickAction, QuickSettingsState, read_quick_settings_state, state_summary,
};
use win_sysinfo::shell_windows::{
    FullscreenWindowInfo, LocalClock, MonitorInfo, ScreenRect, ShellWindow,
    TaskbarContextMenuAction, TaskbarPinnedMenuAction, TaskbarWindowMenuAction, TrayIconKind,
    TrayIconMenuAction, activate_shell_window, align_own_window_client, arrange_shell_host_windows,
    close_shell_window, end_task_for_window, enumerate_monitors, enumerate_shell_windows,
    foreground_fullscreen_window, fullscreen_window_info, is_own_window_visible, is_window_alive,
    local_clock, minimize_shell_window, move_own_window, move_own_window_position,
    own_window_metrics, own_window_rect, primary_screen_rect, primary_work_area, resize_own_window,
    set_own_window_no_activate, set_own_window_visible, shell_tray_wnd_exists,
    show_own_window_no_activate, show_own_window_no_activate_topmost, show_taskbar_context_menu,
    show_taskbar_pinned_menu, show_taskbar_window_menu, show_tray_icon_menu, toggle_shell_window,
    virtual_screen_rect,
};
use win_sysinfo::tray_icons::{
    FlashEvent, TrayClickKind, TrayError, TrayIconEntry, TrayIconServer, TrayNotification,
    clear_flash_for_exe, clear_notifications, clear_notifications_for_exe, clear_window_flash,
    double_click_time_ms, flash_snapshot, notifications_snapshot, post_tray_click,
    post_tray_mouse_move, register_tray_fallback_slot_rect, register_tray_slot_rect,
    remove_notification, tray_slot_rect,
};
use win_sysinfo::window_thumb::{capture_window_thumbnail, is_window_minimized};
use win_sysinfo::windows_notifications;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::core::PCWSTR;
use winui_core::{
    BackdropMode, MaterialCaps, MaterialPolicy, ShellTheme, SurfaceMode, ThemeConfig, svg_icon,
    themed_hex, themed_rgb, themed_rgba, truncate_chars,
};

fn taskbar_h() -> f32 {
    static TASKBAR_HEIGHT: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *TASKBAR_HEIGHT.get_or_init(win_sysinfo::desktop_style::taskbar_height_px)
}

/// Physical-pixel rectangle the taskbar client area must cover on `monitor`.
fn taskbar_physical_rect(monitor: ScreenRect, dock: DockEdge, scale: f32) -> (i32, i32, i32, i32) {
    let bar = to_physical(taskbar_h(), scale).max(1);
    match dock {
        DockEdge::Top => (monitor.left, monitor.top, monitor.width().max(1), bar),
        DockEdge::Bottom => (
            monitor.left,
            monitor.bottom - bar,
            monitor.width().max(1),
            bar,
        ),
        DockEdge::Left => (monitor.left, monitor.top, bar, monitor.height().max(1)),
        DockEdge::Right => (
            monitor.right - bar,
            monitor.top,
            bar,
            monitor.height().max(1),
        ),
    }
}
/// Native Windows 11 desktop grid metrics at 100% (96 DPI): the default
/// medium icon style uses a 75 px horizontal pitch and 96 px vertical pitch
/// (92 px cell + 4 px gap); other styles scale per `DesktopIconStyle::metrics`.
const ICON_GAP_Y: f32 = 4.0;
const PANEL_W: f32 = 380.0;
const PANEL_H: f32 = 620.0;
const QUICK_PANEL_H: f32 = 430.0;
const TOAST_W: f32 = 382.0;
const TOAST_H: f32 = 118.0;
const PREVIEW_W: f32 = 300.0;
const PREVIEW_H: f32 = 220.0;
// Keep the leave grace short so the flyout dismisses promptly (native taskbar
// previews feel near-instant); it only needs to cover the cursor travelling
// from the button into the popup just above the taskbar edge.
const PREVIEW_LEAVE_GRACE: Duration = Duration::from_millis(90);
const PREVIEW_POPUP_LEAVE_GRACE: Duration = Duration::from_millis(45);
const PREVIEW_TITLE_INTERVAL: Duration = Duration::from_millis(220);
const PREVIEW_SHOW_ANIM: Duration = Duration::from_millis(150);
const PREVIEW_MOVE_ANIM: Duration = Duration::from_millis(130);

#[derive(Clone, Copy, Debug)]
struct PreviewRectAnim {
    from: (i32, i32, i32, i32),
    to: (i32, i32, i32, i32),
    started: Instant,
    duration: Duration,
}

impl PreviewRectAnim {
    fn sample(&self, now: Instant) -> (i32, i32, i32, i32) {
        let total = self.duration.as_secs_f32().max(0.001);
        let t = (now.duration_since(self.started).as_secs_f32() / total).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let lerp = |a: i32, b: i32| -> i32 { (a as f32 + (b - a) as f32 * eased).round() as i32 };
        (
            lerp(self.from.0, self.to.0),
            lerp(self.from.1, self.to.1),
            lerp(self.from.2, self.to.2),
            lerp(self.from.3, self.to.3),
        )
    }

    fn done(&self, now: Instant) -> bool {
        now.duration_since(self.started) >= self.duration
    }
}

const THUMB_W: u32 = 280;
const THUMB_H: u32 = 150;
/// Top-left of the thumbnail well inside the 300-logical-px preview card:
/// 1px border + 10px padding, then the 22px title row and 6px gap.
const PREVIEW_THUMB_INSET_X: f32 = 11.0;
const PREVIEW_THUMB_INSET_Y: f32 = 39.0;
const PREVIEW_THUMB_RIGHT_INSET: f32 = 9.0;
const PREVIEW_COLUMN_GAP: f32 = 8.0;
const PREVIEW_ROW_GAP: f32 = 8.0;
const PREVIEW_HEADER_H: f32 = 22.0;
const PREVIEW_HEADER_GAP: f32 = 6.0;
const PREVIEW_MIN_THUMB_W: f32 = 180.0;
const PREVIEW_SCREEN_MARGIN: f32 = 24.0;
/// One card per window in the hovered taskbar group. Matches the native DWM
/// thumbnail host pool so a busy group can expand without a click-to-switch
/// list.
const MAX_PREVIEW_CARDS: usize = 8;

/// Gallery layout for the taskbar hover preview. A single window keeps the
/// original 300×220 card; multiple windows are laid out in one row when the
/// monitor is wide enough, shrinking cards to stay inside the work area and
/// wrapping onto extra rows only on very narrow logical displays.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PreviewLayout {
    cards: usize,
    columns: usize,
    rows: usize,
    thumb_w: f32,
    thumb_h: f32,
    panel_w: f32,
    panel_h: f32,
}

impl PreviewLayout {
    fn thumb_x(&self, index: usize) -> f32 {
        PREVIEW_THUMB_INSET_X + (index % self.columns) as f32 * (self.thumb_w + PREVIEW_COLUMN_GAP)
    }

    fn thumb_y(&self, index: usize) -> f32 {
        PREVIEW_THUMB_INSET_Y
            + (index / self.columns) as f32
                * (PREVIEW_HEADER_H + PREVIEW_HEADER_GAP + self.thumb_h + PREVIEW_ROW_GAP)
    }

    fn row_height(&self) -> f32 {
        PREVIEW_HEADER_H + PREVIEW_HEADER_GAP + self.thumb_h
    }
}

fn preview_layout(target: &PreviewTarget) -> PreviewLayout {
    let cards = target.siblings.len().clamp(1, MAX_PREVIEW_CARDS);
    let scale = target.scale.max(0.25);
    let screen_w = target.monitor_rect.width() as f32 / scale;
    let horizontal_overhead = PREVIEW_THUMB_INSET_X + PREVIEW_THUMB_RIGHT_INSET;
    let min_panel_w = horizontal_overhead + PREVIEW_MIN_THUMB_W;
    let avail_w = (screen_w - PREVIEW_SCREEN_MARGIN).max(min_panel_w);
    let gap = PREVIEW_COLUMN_GAP;

    let single_row_w =
        ((avail_w - horizontal_overhead - gap * (cards as f32 - 1.0)) / cards as f32).floor();
    let columns = if single_row_w >= PREVIEW_MIN_THUMB_W {
        cards
    } else {
        let fit = ((avail_w - horizontal_overhead + gap) / (PREVIEW_MIN_THUMB_W + gap)).floor();
        (fit as usize).clamp(1, cards)
    };
    let rows = cards.div_ceil(columns);
    let max_thumb_w =
        ((avail_w - horizontal_overhead - gap * (columns as f32 - 1.0)) / columns as f32).floor();
    let thumb_w = max_thumb_w.clamp(PREVIEW_MIN_THUMB_W, THUMB_W as f32);
    let thumb_h = if (thumb_w - THUMB_W as f32).abs() <= 0.5 {
        THUMB_H as f32
    } else {
        (THUMB_H as f32 * thumb_w / THUMB_W as f32)
            .round()
            .max(64.0)
    };
    let panel_w = horizontal_overhead + columns as f32 * thumb_w + (columns as f32 - 1.0) * gap;
    let row_height = PREVIEW_HEADER_H + PREVIEW_HEADER_GAP + thumb_h;
    let panel_h = PREVIEW_H - (PREVIEW_HEADER_H + PREVIEW_HEADER_GAP + THUMB_H as f32)
        + rows as f32 * row_height
        + (rows as f32 - 1.0) * PREVIEW_ROW_GAP;
    PreviewLayout {
        cards,
        columns,
        rows,
        thumb_w,
        thumb_h,
        panel_w,
        panel_h,
    }
}
/// Windows 11 dark taskbar tint over Desktop Acrylic (#1c1c1c at ~84%).
const TASKBAR_TINT_TRANSLUCENT: u32 = 0x1c1c1cd6;
/// Solid fallback when "Transparency effects" is disabled (native Win11 uses
/// the neutral #202020 taskbar surface).
const TASKBAR_TINT_SOLID: u32 = 0x202020;
/// Background helper processes (shell tools, scripts, internal re-launches)
/// must never create a visible console window when spawned from this GUI
/// subsystem shell. Windows ignores this flag for GUI-subsystem targets.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

const IC_SEARCH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="10.5" cy="10.5" r="6.5"/><path d="m15.5 15.5 4.5 4.5"/></svg>"#;
const IC_TASK_VIEW: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="11" y="4" width="9" height="9" rx="1.5" fill="currentColor"/><rect x="4" y="10" width="10" height="10" rx="1.5" fill="currentColor" fill-opacity="0.55"/></svg>"#;
const IC_BOLT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M13.5 3 6.5 13.2h4.3L9.5 21l7.4-10.6h-4.5L13.5 3Z" fill="currentColor"/></svg>"#;
const IC_CHEVRON_UP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m6 15 6-6 6 6"/></svg>"#;
const IC_CHEVRON_DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#;
const IC_WIFI: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.55a11 11 0 0 1 14 0"/><path d="M8.5 16.1a6 6 0 0 1 7 0"/><circle cx="12" cy="19.2" r="1" fill="currentColor" stroke="none"/></svg>"#;
const IC_VOLUME: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9v6h4l5 4V5L8 9H4Z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/><path d="M19 6a9 9 0 0 1 0 12"/></svg>"#;
const IC_BRIGHTNESS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>"#;
const IC_BELL: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6 8a6 6 0 0 1 12 0c0 7 3 7 3 9H3c0-2 3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/></svg>"#;
const IC_BLUETOOTH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m7 7 10 10-5 4V3l5 4L7 17"/></svg>"#;
const IC_AIRPLANE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3c.8 0 1.4.6 1.4 1.4V9l6.6 4v2l-6.6-2v4l2 1.5V20L12 18.7 8.6 20v-1.5l2-1.5v-4L4 15v-2l6.6-4V4.4C10.6 3.6 11.2 3 12 3Z"/></svg>"#;
const IC_DISPLAY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>"#;
const IC_ACCESSIBILITY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="5" r="1.6"/><path d="M5 9h14M12 9v5M12 14l-3 6M12 14l3 6"/></svg>"#;

fn action_icon(action: QuickAction) -> &'static str {
    match action {
        QuickAction::Wifi => IC_WIFI,
        QuickAction::Bluetooth => IC_BLUETOOTH,
        QuickAction::Airplane => IC_AIRPLANE,
        QuickAction::Sound => IC_VOLUME,
        QuickAction::Display => IC_DISPLAY,
        QuickAction::Accessibility => IC_ACCESSIBILITY,
    }
}

/// Windows 11 24H2+ splits the tray flyouts: network/volume/battery open
/// Quick Settings, while the clock/date/bell open the notification center
/// with the calendar underneath.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrayPanelMode {
    QuickSettings,
    Calendar,
}

impl TrayPanelMode {
    fn window_title(self) -> &'static str {
        match self {
            Self::QuickSettings => "WinShellQuickPanel",
            Self::Calendar => "WinShellCalendarPanel",
        }
    }

    fn log_key(self) -> &'static str {
        match self {
            Self::QuickSettings => "panel",
            Self::Calendar => "calendar",
        }
    }

    fn desired_height(self) -> f32 {
        match self {
            Self::QuickSettings => QUICK_PANEL_H,
            Self::Calendar => PANEL_H,
        }
    }

    fn opposite(self) -> Self {
        match self {
            Self::QuickSettings => Self::Calendar,
            Self::Calendar => Self::QuickSettings,
        }
    }
}

/// Locates the Quick Settings flyout among this process's own windows.
fn find_panel_window() -> Option<isize> {
    win_sysinfo::shell_windows::find_own_window_by_title("WinShellQuickPanel")
}

fn find_calendar_panel_window() -> Option<isize> {
    win_sysinfo::shell_windows::find_own_window_by_title("WinShellCalendarPanel")
}

fn find_tray_panel_window(mode: TrayPanelMode) -> Option<isize> {
    match mode {
        TrayPanelMode::QuickSettings => find_panel_window(),
        TrayPanelMode::Calendar => find_calendar_panel_window(),
    }
}

/// Locates the taskbar thumbnail preview popup among this process's windows.
fn find_preview_window() -> Option<isize> {
    win_sysinfo::shell_windows::find_own_window_by_title("WinShellTaskbarPreview")
}

/// Logical height of a tray flyout for a monitor's logical screen: the design
/// height, clamped so it always fits above the taskbar (important at 150%/200%
/// scaling where the logical screen is only 720/540 tall).
fn adaptive_panel_height_for(screen_logical: ScreenRect, desired: f32) -> f32 {
    let available = screen_logical.height() as f32 - taskbar_h() - 16.0;
    desired.min(available.max(420.0))
}

/// Locates the self-drawn Task View overlay among this process's own windows.
fn find_task_view_window() -> Option<isize> {
    win_sysinfo::shell_windows::find_task_view_window()
}

/// Set when an in-process control (taskbar button, card activation, Escape)
/// hides Task View so the polling task does not emit a duplicate
/// `via=external` log for the same visibility transition.
static TASKVIEW_INTERNAL_HIDE: AtomicBool = AtomicBool::new(false);

fn task_view_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_TASKVIEW_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn set_task_view_visible(visible: bool) -> Result<(), u32> {
    let hwnd = find_task_view_window().ok_or(1400u32)?;
    set_own_window_visible(hwnd, visible)
}

#[derive(Clone, Debug, PartialEq)]
struct PreviewTarget {
    hwnd: isize,
    title: String,
    exe_path: Option<PathBuf>,
    anchor_x: f32,
    monitor_rect: ScreenRect,
    /// DPI scale factor of the monitor the taskbar belongs to, used to convert
    /// logical anchor coordinates/sizes into physical HWND placement.
    scale: f32,
    /// All matching windows of the hovered taskbar group (up to 8), including
    /// the currently active `hwnd`. The preview gallery shows every entry at
    /// once in this order so no click-to-switch step is required.
    siblings: Vec<(isize, String)>,
}

#[derive(Default)]
struct PreviewShared {
    target: Option<PreviewTarget>,
    /// HWND of the taskbar window that opened the current preview. Every
    /// monitor has its own TaskbarApp window sharing this state; only that
    /// taskbar is allowed to arm the leave timer when its pointer leaves.
    owner_taskbar: isize,
    png: Option<Vec<u8>>,
    png_for: isize,
    errors: HashMap<isize, u32>,
    taskbar_hovered: bool,
    popup_hovered: bool,
    hide_deadline: Option<Instant>,
}

type PreviewState = Arc<Mutex<PreviewShared>>;

/// Keeps the last three decoded preview images alive while the thumbnail is
/// being refreshed. GPUI decodes `Image::from_bytes` asynchronously, so
/// replacing the only image in the tree with a brand-new ID leaves the card
/// blank until the next decode completes (visible as a flash every refresh).
/// The newest image draws on top; older layers underneath keep the previous
/// frame visible until it finishes decoding. Retired assets are removed from
/// GPUI's asset cache after they leave this sliding window.
#[derive(Default)]
struct PreviewImageCache {
    hwnd: isize,
    retired: Option<Arc<Image>>,
    previous: Option<Arc<Image>>,
    current: Option<Arc<Image>>,
}

#[allow(dead_code)]
impl PreviewImageCache {
    fn is_active(&self) -> bool {
        self.hwnd != 0
            || self.retired.is_some()
            || self.previous.is_some()
            || self.current.is_some()
    }

    fn clear(&mut self, cx: &mut App) {
        self.hwnd = 0;
        for image in [
            self.retired.take(),
            self.previous.take(),
            self.current.take(),
        ]
        .into_iter()
        .flatten()
        {
            image.remove_asset(cx);
        }
    }

    fn rotate(&mut self, next: Option<Arc<Image>>) -> Option<Arc<Image>> {
        let expired = self.retired.take();
        self.retired = self.previous.take();
        self.previous = self.current.take();
        self.current = next;
        expired
    }

    fn push(&mut self, hwnd: isize, png: &[u8], cx: &mut App) {
        if self.hwnd != hwnd {
            self.clear(cx);
            self.hwnd = hwnd;
        }
        let next = Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec()));
        if let Some(old) = self.rotate(Some(next)) {
            old.remove_asset(cx);
        }
    }

    fn has_current_for(&self, hwnd: isize) -> bool {
        hwnd != 0 && self.hwnd == hwnd && self.current.is_some()
    }

    /// Returns layers in painter's order: oldest fallback, previous, newest.
    fn layers(&self, hwnd: isize) -> [Option<Arc<Image>>; 3] {
        if hwnd == 0 || self.hwnd != hwnd {
            return [None, None, None];
        }
        [
            self.retired.clone(),
            self.previous.clone(),
            self.current.clone(),
        ]
    }
}

fn sanitize_log_text(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '"' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect()
}

fn preview_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_PREVIEW_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

#[allow(dead_code)]
fn preview_png_checksum(png: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in png {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Optional verification hook: when `WIN_SHELL_PREVIEW_DUMP_DIR` is set, keep
/// the latest captured preview frame on disk so tests can inspect the
/// thumbnail pixels without relying on desktop screen capture.
#[allow(dead_code)]
fn preview_dump_png(hwnd: isize, minimized: bool, png: &[u8]) {
    if let Ok(dir) = std::env::var("WIN_SHELL_PREVIEW_DUMP_DIR") {
        let _ = std::fs::create_dir_all(&dir);
        let path = std::path::Path::new(&dir).join(format!(
            "preview-{hwnd}-{}.png",
            if minimized { "minimized" } else { "live" }
        ));
        let _ = std::fs::write(path, png);
    }
}

impl PreviewShared {
    /// Clears the active preview target and returns whether anything changed.
    fn clear_target(&mut self) -> bool {
        let changed = self.target.is_some();
        self.target = None;
        self.owner_taskbar = 0;
        self.png = None;
        self.png_for = 0;
        self.errors.clear();
        self.taskbar_hovered = false;
        self.popup_hovered = false;
        self.hide_deadline = None;
        changed
    }

    /// Cursor is confirmed on a taskbar window/pinned button for this preview.
    fn mark_taskbar_hover(&mut self) {
        self.taskbar_hovered = true;
        self.popup_hovered = false;
        self.hide_deadline = None;
    }

    /// Cursor left the taskbar button/bar. Keep the preview alive for a short
    /// grace period so the user can travel from the button into the flyout.
    fn hover_leave_taskbar(&mut self, now: Instant, grace: Duration) -> bool {
        let was_hovered = self.taskbar_hovered;
        self.taskbar_hovered = false;
        if self.target.is_some() && !self.popup_hovered {
            self.hide_deadline = Some(now + grace);
        } else if self.popup_hovered {
            self.hide_deadline = None;
        }
        was_hovered
    }

    /// Cursor entered or left the preview flyout. Entering cancels any pending
    /// hide; leaving starts the shorter popup-leave grace only when the
    /// taskbar isn't hovered.
    fn hover_popup(&mut self, now: Instant, hovered: bool, grace: Duration) -> Option<bool> {
        self.target.as_ref()?;
        let before = self.popup_hovered;
        self.popup_hovered = hovered;
        if hovered {
            self.taskbar_hovered = false;
            self.hide_deadline = None;
        } else if self.taskbar_hovered {
            self.hide_deadline = None;
        } else {
            self.hide_deadline = Some(now + grace);
        }
        Some(before != self.popup_hovered)
    }

    fn should_expire(&self, now: Instant) -> bool {
        self.target.is_some()
            && !self.taskbar_hovered
            && !self.popup_hovered
            && self.hide_deadline.is_some_and(|deadline| now >= deadline)
    }

    /// True when a hide countdown is armed; the preview poll loop switches to a
    /// tight tick so the card disappears right at the deadline instead of
    /// waiting for the next casual 16 ms refresh.
    fn hide_pending(&self) -> bool {
        self.target.is_some()
            && !self.taskbar_hovered
            && !self.popup_hovered
            && self.hide_deadline.is_some()
    }
}

/// Cache key: `(path, size, recycle_state)` where `recycle_state` is 0 for
/// normal entries, 1 for an empty Recycle Bin and 2 for a non-empty one.
type IconCache = RefCell<HashMap<(PathBuf, u32, u8), Option<Arc<Image>>>>;

fn windows_start_logo(size: f32) -> AnyElement {
    // Windows 11 Start logo: four cyan-blue tiles (1px gap at 24px). Drawn as
    // real colored quads because GPUI's SVG path renderer tints shapes with
    // `text_color`, which flattened the logo to white.
    let cell = size * (10.0 / 24.0);
    let gap = size * (2.0 / 24.0);
    let radius = (size * 0.06).max(1.0);
    let tile = |color: u32| {
        div()
            .w(px(cell))
            .h(px(cell))
            .rounded(px(radius))
            .bg(rgb(color))
    };
    v_flex()
        .w(px(size))
        .h(px(size))
        .gap(px(gap))
        .flex_shrink_0()
        .child(
            h_flex()
                .w_full()
                .h(px(cell))
                .gap(px(gap))
                .child(tile(0x30dcff))
                .child(tile(0x19ceff)),
        )
        .child(
            h_flex()
                .w_full()
                .h(px(cell))
                .gap(px(gap))
                .child(tile(0x12c2ff))
                .child(tile(0x00a8ff)),
        )
        .into_any_element()
}

fn icon_for(cache: &IconCache, path: &Path, is_dir: bool, size: u32) -> Option<Arc<Image>> {
    let recycle_empty = (virtual_desktop_kind(path) == Some(VirtualDesktopKind::RecycleBin))
        .then(win_fs::recycle_bin_is_empty);
    let recycle_state = match recycle_empty {
        Some(true) => 1,
        Some(false) => 2,
        None => 0,
    };
    let key = (path.to_path_buf(), size, recycle_state);
    if let Some(cached) = cache.borrow().get(&key) {
        return cached.clone();
    }
    let png = if let Some(empty) = recycle_empty {
        // State-aware stock icon: full when items are present, empty after
        // the Recycle Bin has been emptied.
        win_fs::recycle_bin_icon_png(empty, size)
            .or_else(|_| win_fs::extract_parsing_name_icon_png(&path.to_string_lossy(), size))
            .ok()
    } else if is_virtual_desktop_path(path) {
        // Namespace items (This PC, Recycle Bin, ...) are not filesystem paths:
        // ask the Shell image factory directly for the true requested size.
        win_fs::extract_parsing_name_icon_png(&path.to_string_lossy(), size).ok()
    } else {
        win_fs::extract_icon_png(path, is_dir, size)
            .or_else(|_| win_fs::extract_icon_png(path, false, size))
            .ok()
    };
    let image = png.map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
    cache.borrow_mut().insert(key, image.clone());
    image
}

fn rgb_hex(color: [u8; 3]) -> u32 {
    ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32
}

#[derive(Clone, PartialEq, Eq)]
struct DesktopWallpaperSignature {
    path: Option<PathBuf>,
    stamp: Option<(u64, u128)>,
    color: [u8; 3],
    mode: WallpaperMode,
    /// True when the path came from the per-monitor `IDesktopWallpaper`
    /// configuration rather than the global wallpaper/registry fallback.
    per_monitor: bool,
}

struct DesktopWallpaperLoad {
    path: Option<PathBuf>,
    bytes: Option<(Vec<u8>, ImageFormat)>,
    color: [u8; 3],
    mode: WallpaperMode,
    size: Option<(u32, u32)>,
    per_monitor: bool,
}

fn wallpaper_signature(monitor_rect: Option<ScreenRect>) -> DesktopWallpaperSignature {
    let mode = win_sysinfo::desktop_style::wallpaper_mode();
    let per_monitor_path = if matches!(mode, WallpaperMode::Slideshow) {
        None
    } else {
        monitor_rect.and_then(win_sysinfo::desktop_style::monitor_wallpaper_path)
    };
    let per_monitor = per_monitor_path.is_some();
    let path = if let Some(path) = per_monitor_path {
        Some(path)
    } else if matches!(mode, WallpaperMode::Slideshow) {
        win_sysinfo::desktop_style::slideshow_wallpaper_path()
            .or_else(win_sysinfo::desktop_style::desktop_wallpaper_path)
    } else {
        win_sysinfo::desktop_style::desktop_wallpaper_path()
    };
    let stamp = path.as_ref().and_then(|path| {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        Some((meta.len(), modified))
    });
    DesktopWallpaperSignature {
        path,
        stamp,
        color: win_sysinfo::desktop_style::desktop_background_color(),
        mode,
        per_monitor,
    }
}

fn detect_wallpaper_format(bytes: &[u8], path: &Path) -> Option<ImageFormat> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(b"BM") {
        Some(ImageFormat::Bmp)
    } else if bytes.starts_with(b"GIF8") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("jpg") | Some("jpeg") => Some(ImageFormat::Jpeg),
            Some("png") => Some(ImageFormat::Png),
            Some("bmp") => Some(ImageFormat::Bmp),
            Some("gif") => Some(ImageFormat::Gif),
            Some("webp") => Some(ImageFormat::Webp),
            _ => None,
        }
    }
}

fn load_wallpaper(signature: &DesktopWallpaperSignature) -> DesktopWallpaperLoad {
    let bytes = signature.path.as_ref().and_then(|path| {
        let bytes = std::fs::read(path).ok()?;
        let format = detect_wallpaper_format(&bytes, path)?;
        Some((bytes, format))
    });
    let size = bytes
        .as_ref()
        .and_then(|(bytes, _)| win_sysinfo::desktop_style::wallpaper_image_dimensions(bytes));
    DesktopWallpaperLoad {
        path: signature.path.clone(),
        bytes,
        color: signature.color,
        mode: signature.mode,
        size,
        per_monitor: signature.per_monitor,
    }
}

fn desktop_label(name: &str, color: Rgba) -> AnyElement {
    // Windows icon title font is Microsoft YaHei UI 9pt (12px) with a 1px dark
    // drop shadow. GPUI renders grayscale AA (no ClearType), so medium weight
    // plus the shadow keeps small labels as crisp and legible as Explorer.
    div()
        .w_full()
        .text_center()
        .font(winui_core::native_ui_font())
        .text_size(px(12.))
        .line_height(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .line_clamp(2)
        .child(name.to_string())
        .into_any_element()
}

fn spawn_win_files_flag(flag: &str) -> Result<(), String> {
    let current =
        std::env::current_exe().map_err(|err| win_locale::tr_format!("无法定位当前程序：{err}"))?;
    hidden_command(&current)
        .arg("files")
        .arg(flag)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

fn spawn_mode(mode: &str) -> Result<(), String> {
    let current =
        std::env::current_exe().map_err(|err| win_locale::tr_format!("无法定位当前程序：{err}"))?;
    hidden_command(&current)
        .arg(mode)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NativeExplorerResponse {
    KillOnly,
    OpenThisPc,
    OpenRecycleBin,
    OpenFolder(PathBuf),
}

fn native_explorer_trim(raw: &str) -> String {
    raw.trim().trim_matches('"').trim().to_string()
}

fn native_explorer_target_response(raw: &str) -> NativeExplorerResponse {
    let trimmed = native_explorer_trim(raw);
    if trimmed.is_empty() {
        return NativeExplorerResponse::KillOnly;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "shell:recyclebinfolder"
        || trimmed.eq_ignore_ascii_case("::{645FF040-5081-101B-9F08-00AA002F954E}")
    {
        return NativeExplorerResponse::OpenRecycleBin;
    }
    if lower == "shell:mycomputerfolder"
        || trimmed.eq_ignore_ascii_case("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
    {
        return NativeExplorerResponse::OpenThisPc;
    }
    if lower.starts_with("shell:") || trimmed.starts_with("::") {
        return NativeExplorerResponse::KillOnly;
    }
    let path = PathBuf::from(&trimmed);
    if path.is_dir() {
        NativeExplorerResponse::OpenFolder(path)
    } else {
        NativeExplorerResponse::KillOnly
    }
}

fn native_explorer_select_response(raw: &str) -> NativeExplorerResponse {
    let trimmed = native_explorer_trim(raw);
    if trimmed.is_empty() {
        return NativeExplorerResponse::KillOnly;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("shell:") || trimmed.starts_with("::") {
        return native_explorer_target_response(&trimmed);
    }
    let path = PathBuf::from(&trimmed);
    if path.is_dir() {
        NativeExplorerResponse::OpenFolder(path)
    } else if let Some(parent) = path.parent()
        && parent.is_dir()
    {
        NativeExplorerResponse::OpenFolder(parent.to_path_buf())
    } else {
        NativeExplorerResponse::KillOnly
    }
}

/// Classifies a native `explorer.exe` command line that slipped past App Paths
/// (direct CreateProcess or DCOM factory activation). COM activations and
/// unrecognised shell namespaces are killed without opening anything; folder
/// and `/select` calls are replayed through `win-shell.exe files`.
fn native_explorer_response(args: &[String]) -> NativeExplorerResponse {
    let rest: Vec<&str> = args
        .iter()
        .skip(1)
        .map(|arg| arg.as_str())
        .filter(|arg| !arg.trim().is_empty())
        .collect();
    for arg in &rest {
        let lower = native_explorer_trim(arg).to_ascii_lowercase();
        if matches!(lower.as_str(), "-embedding" | "/embedding")
            || lower.starts_with("/factory,")
            || lower.starts_with("/activatableclassid")
        {
            return NativeExplorerResponse::KillOnly;
        }
    }
    let mut index = 0usize;
    while index < rest.len() {
        let raw = rest[index];
        let trimmed = native_explorer_trim(raw);
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "/select" {
            return rest
                .get(index + 1)
                .map(|next| native_explorer_select_response(next))
                .unwrap_or(NativeExplorerResponse::KillOnly);
        }
        if let Some(after) = lower.strip_prefix("/select,") {
            if after.trim().is_empty()
                && let Some(next) = rest.get(index + 1)
            {
                return native_explorer_select_response(next);
            }
            return native_explorer_select_response(&trimmed[8..]);
        }
        if lower.starts_with("/root,") || lower.starts_with("/e,") {
            let skip = if lower.starts_with("/root,") { 6 } else { 3 };
            let after = &trimmed[skip..];
            if !native_explorer_trim(after).is_empty() {
                return native_explorer_target_response(after);
            }
            return rest
                .get(index + 1)
                .map(|next| native_explorer_target_response(next))
                .unwrap_or(NativeExplorerResponse::KillOnly);
        }
        if lower.starts_with('/') || lower.starts_with('-') {
            index += 1;
            continue;
        }
        return native_explorer_target_response(&trimmed);
    }
    NativeExplorerResponse::KillOnly
}

fn explorer_guard_log(message: &str) {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("win-shell-rs");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("explorer-guard.log"))
        {
            let _ = writeln!(file, "{message}");
        }
    }
    quick_log(message);
}

fn neutralize_native_explorer(pid: u32) -> bool {
    let args = win_sysinfo::process_args(pid).unwrap_or_default();
    let response = native_explorer_response(&args);
    if let Err(code) = win_sysinfo::terminate_process(pid) {
        // Never replay the folder open if the native explorer could not be
        // stopped (for example a higher-integrity instance): retrying every
        // 150 ms would spawn an endless stream of file windows.
        explorer_guard_log(&format!(
            "pid={pid} response=TerminateFailed err={code} args={}",
            args.join(" ")
        ));
        return false;
    }
    explorer_guard_log(&format!(
        "pid={pid} response={response:?} args={}",
        args.join(" ")
    ));
    let extra_args: Vec<String> = match response {
        NativeExplorerResponse::KillOnly => return true,
        NativeExplorerResponse::OpenThisPc => vec!["--this-pc".to_string()],
        NativeExplorerResponse::OpenRecycleBin => vec!["--recycle-bin".to_string()],
        NativeExplorerResponse::OpenFolder(path) => {
            vec!["--path".to_string(), path.display().to_string()]
        }
    };
    if let Ok(current) = std::env::current_exe() {
        let _ = hidden_command(&current)
            .arg("files")
            .args(&extra_args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    true
}

fn normalize_guard_path(text: &str) -> String {
    text.trim()
        .trim_matches('"')
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on" | "yes"
        )
    })
}

fn shell_policy_matches_current_exe() -> bool {
    let Some(policy) = win_sysinfo::current_user_shell_policy() else {
        return false;
    };
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    normalize_guard_path(&policy) == normalize_guard_path(&current.to_string_lossy())
}

fn native_explorer_guard_armed() -> bool {
    if env_flag_enabled("WIN_SHELL_DISABLE_EXPLORER_GUARD") {
        return false;
    }
    shell_policy_matches_current_exe()
}

fn native_taskmgr_guard_armed() -> bool {
    if env_flag_enabled("WIN_SHELL_DISABLE_TASKMGR_GUARD") {
        return false;
    }
    let Some(app_path) = win_sysinfo::current_user_app_path("taskmgr.exe") else {
        return false;
    };
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = current.parent() else {
        return false;
    };
    let expected = dir.join("win-taskmgr-launcher.exe");
    normalize_guard_path(&app_path) == normalize_guard_path(&expected.to_string_lossy())
}

fn taskmgr_guard_log(message: &str) {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("win-shell-rs");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("taskmgr-guard.log"))
        {
            let _ = writeln!(file, "{message}");
        }
    }
    quick_log(message);
}

fn neutralize_native_taskmgr(pid: u32) -> bool {
    let args = win_sysinfo::process_args(pid).unwrap_or_default();
    let terminated = match win_sysinfo::terminate_process(pid) {
        Ok(()) => true,
        Err(code) => {
            taskmgr_guard_log(&format!(
                "pid={pid} response=TerminateFailed err={code} args={}",
                args.join(" ")
            ));
            false
        }
    };
    if terminated {
        taskmgr_guard_log(&format!(
            "pid={pid} response=KillAndOpenTaskmgr args={}",
            args.join(" ")
        ));
    }
    terminated
}

fn start_native_explorer_guard() {
    let taskmgr_enabled = native_taskmgr_guard_armed();
    if !native_explorer_guard_armed() && !taskmgr_enabled {
        return;
    }
    // Delay past the installer handoff so the old explorer is killed by the
    // installer rather than racing this guard during shell startup.
    let _ = std::thread::Builder::new()
        .name("native-shell-guards".to_string())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            // Avoid log/terminate/spawn storms if a higher-integrity native
            // process cannot be terminated: retry only when the PID changes.
            let mut last_unterminated_explorer_pid = 0u32;
            let mut last_unterminated_pid = 0u32;
            loop {
                // Re-check both takeovers at decision time so restoring or
                // uninstalling while this host is still alive disarms the
                // guard immediately instead of killing the user's native shell.
                if native_explorer_guard_armed() {
                    let native_explorer =
                        win_sysinfo::current_session_pids_for_system_exe("explorer.exe");
                    if last_unterminated_explorer_pid != 0
                        && !native_explorer.contains(&last_unterminated_explorer_pid)
                    {
                        last_unterminated_explorer_pid = 0;
                    }
                    for pid in native_explorer {
                        if pid == last_unterminated_explorer_pid {
                            continue;
                        }
                        if neutralize_native_explorer(pid) {
                            last_unterminated_explorer_pid = 0;
                        } else {
                            last_unterminated_explorer_pid = pid;
                        }
                    }
                }
                if taskmgr_enabled && native_taskmgr_guard_armed() {
                    let native_taskmgr =
                        win_sysinfo::current_session_pids_for_system_exe("System32\\taskmgr.exe");
                    if !native_taskmgr.is_empty() {
                        let mut killed_any = false;
                        for pid in native_taskmgr {
                            if pid == last_unterminated_pid {
                                continue;
                            }
                            if neutralize_native_taskmgr(pid) {
                                killed_any = true;
                                last_unterminated_pid = 0;
                            } else {
                                last_unterminated_pid = pid;
                            }
                        }
                        if killed_any && let Ok(current) = std::env::current_exe() {
                            let _ = hidden_command(&current)
                                .arg("taskmgr")
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .spawn();
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        });
}

/// Starts the hidden, logon-resident Start process so the first taskbar/Win
/// click reveals an already scanned and icon-warmed panel instead of painting
/// a cold window with placeholder tiles. Idempotent; a live Start tray host
/// (`WinShellRsTrayWindow`) is reused across host relayout restarts.
fn ensure_start_prewarmed(rect: ScreenRect, scale: f32) {
    if std::env::var("WIN_SHELL_START_PREWARM")
        .ok()
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "no"
            )
        })
    {
        return;
    }
    if win_sysinfo::shell_host::find_top_window_by_class("WinShellRsTrayWindow") != 0 {
        return;
    }
    let Ok(current) = std::env::current_exe() else {
        return;
    };
    let monitor = format!(
        "{},{},{},{},{:.3}",
        rect.left, rect.top, rect.right, rect.bottom, scale
    );
    let _ = std::thread::Builder::new()
        .name("winshell-start-prewarm".to_string())
        .spawn(move || {
            // Let the first shell frame and logon startup entries finish their
            // cold-boot I/O before launching the hidden Start process.
            for _ in 0..150 {
                if !STARTUP_RUNNER_ACTIVE.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            std::thread::sleep(Duration::from_millis(1200));
            if win_sysinfo::shell_host::find_top_window_by_class("WinShellRsTrayWindow") != 0 {
                return;
            }
            let _ = hidden_command(&current)
                .arg("start")
                .arg("--tray")
                .arg("--no-tray-icon")
                .arg("--hidden")
                .arg("--monitor")
                .arg(monitor)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        });
}

fn icon_element(image: Option<Arc<Image>>, name: &str, size: u32) -> AnyElement {
    let side = size as f32;
    if let Some(image) = image {
        img(image)
            .w(px(side))
            .h(px(side))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else {
        let initial = name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().collect::<String>())
            .unwrap_or_else(|| "?".to_string());
        div()
            .w(px(side))
            .h(px(side))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px((side * 0.2).max(4.0)))
            .bg(themed_rgb(0x4f8cff))
            .text_color(themed_rgb(0xffffff))
            .text_size(px(side * 0.42))
            .child(initial)
            .into_any_element()
    }
}

#[derive(Clone)]
struct HostOptions {
    dry_run_open: bool,
    dock: DockEdge,
    /// `--dock` was explicitly passed (tests / diagnostics): keep that edge
    /// instead of following the taskbar position setting at runtime.
    dock_from_cli: bool,
    reserve_work_area: bool,
    /// Explicit monitor geometry; `None` means the primary monitor.
    monitor: Option<MonitorInfo>,
    /// Only the primary desktop owns desktop icons; secondary monitors render
    /// an independent desktop surface (wallpaper + context menu) without
    /// duplicating the icon grid or its persisted layout.
    icons_enabled: bool,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            dry_run_open: false,
            dock: DockEdge::Bottom,
            dock_from_cli: false,
            reserve_work_area: false,
            monitor: None,
            icons_enabled: true,
        }
    }
}

fn appbar_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_APPBAR_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn tray_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_TRAY_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn quick_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_QUICK_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn desktop_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_DESKTOP_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

fn taskbar_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_TASKBAR_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

/// Hidden test desktops have no foreground window (`GetForegroundWindow`
/// returns null), so `--dry-run-open` can point the fullscreen classifier at a
/// known fixture HWND through this optional file. Never consulted in normal
/// shell runs without `--dry-run-open`.
fn test_fullscreen_window_override() -> Option<FullscreenWindowInfo> {
    let path = std::env::var_os("WIN_SHELL_TEST_FULLSCREEN_HWND_FILE")?;
    let raw = std::fs::read_to_string(path).ok()?;
    let hwnd = raw.trim().parse::<isize>().ok()?;
    fullscreen_window_info(hwnd)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn tray_entry_attention_active(entry: &TrayIconEntry, _now_ms: u64) -> bool {
    // Like native Windows, an attention request keeps blinking until the user
    // acknowledges it (clicks the icon/message) or activates the owning window,
    // rather than vanishing on an arbitrary timer.
    entry.attention_at_ms != 0
}

const TRAY_TOOLTIP_WINDOW_W: f32 = 304.0;
const TRAY_TOOLTIP_LINE_H: f32 = 17.0;
const TRAY_TOOLTIP_HINT_LINE_H: f32 = 15.0;
const TRAY_TOOLTIP_BLOCK_GAP: f32 = 3.0;
const TRAY_TOOLTIP_PAD_Y: f32 = 6.0;
const TRAY_TOOLTIP_PAD_X: f32 = 10.0;
const TRAY_TOOLTIP_MAX_BODY_LINES: usize = 8;
const TRAY_TOOLTIP_LEAVE_GRACE_MS: u64 = 160;
const TRAY_TOOLTIP_CARD_LEAVE_GRACE_MS: u64 = 70;
// Matches Explorer's ~500 ms tray tooltip hover delay and gives tray apps that
// open their own hover preview on `WM_MOUSEMOVE` (e.g. Weixin) time to present
// their card before our fallback tooltip appears.
const TRAY_TOOLTIP_HOVER_DELAY_MS: u64 = 500;
// A cold taskbar-label hover waits briefly like native Explorer so a normal
// move-and-click never gets a label inserted under the pointer.
const TASKBAR_LABEL_TOOLTIP_HOVER_DELAY_MS: u64 = 400;
const TASKBAR_LABEL_TOOLTIP_LIFETIME_MS: u64 = 5_000;

#[derive(Clone, Debug, PartialEq, Eq)]
struct TrayTooltipSnapshot {
    label: String,
    title: String,
    body: String,
    clickable: bool,
    notification: Option<TrayNotification>,
    extra_count: usize,
}

fn normalized_tooltip_snapshot(
    label: &str,
    title: String,
    body: String,
    notification: Option<TrayNotification>,
    extra_count: usize,
) -> TrayTooltipSnapshot {
    let label = if label.trim().is_empty() {
        win_locale::tr("托盘图标").to_string()
    } else {
        label.trim().to_string()
    };
    let mut title = title.trim().to_string();
    let mut body = body.trim().to_string();
    // Modern Windows toasts sometimes contain only a title (for example a
    // short chat line); surface it as the message body so it is still shown
    // and clickable in the tray preview.
    if body.is_empty() && !title.is_empty() && notification.is_some() {
        body = title;
        title = String::new();
    }
    if body.is_empty() || title.eq_ignore_ascii_case(&label) || title.eq_ignore_ascii_case(&body) {
        title.clear();
    }
    let clickable = !body.is_empty();
    TrayTooltipSnapshot {
        label,
        title,
        body,
        clickable,
        notification,
        extra_count,
    }
}

fn tray_tooltip_snapshot(entry: &TrayIconEntry) -> TrayTooltipSnapshot {
    let body = entry.info.trim();
    let has_body = !body.is_empty();
    normalized_tooltip_snapshot(
        &win_sysinfo::tray_icons::tray_display_title(entry),
        if has_body {
            entry.info_title.trim().to_string()
        } else {
            String::new()
        },
        if has_body {
            body.to_string()
        } else {
            String::new()
        },
        None,
        0,
    )
}

fn normalized_app_token(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn is_generic_app_label(token: &str) -> bool {
    token.is_empty()
        || matches!(
            token,
            "应用" | "app" | "application" | "notification" | "通知"
        )
}

/// Matches a captured notification to a tray icon by owner executable,
/// AppUserModelId, or the display name Windows itself resolves for both the
/// tray tooltip and the toast source. This lets balloon-only (`NIF_INFO`) apps
/// and modern WPN/Windows App SDK toasts share the same hover preview.
fn tray_notification_matches_entry(entry: &TrayIconEntry, notification: &TrayNotification) -> bool {
    if !notification.is_windows_toast {
        if !entry.owner_exe.is_empty() && !notification.owner_exe.is_empty() {
            return exe_path_eq(&entry.owner_exe, &notification.owner_exe);
        }
        let tip = normalized_app_token(&entry.tip);
        let source = normalized_app_token(&notification.source);
        return !is_generic_app_label(&tip) && tip == source;
    }
    if !entry.owner_exe.is_empty()
        && !notification.owner_exe.is_empty()
        && exe_path_eq(&entry.owner_exe, &notification.owner_exe)
    {
        return true;
    }
    let app_id = notification.app_id.trim();
    let app_id_lower = app_id.to_ascii_lowercase();
    let exe_stem = Path::new(&entry.owner_exe)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .map(normalized_app_token)
        .unwrap_or_default();
    if !app_id.is_empty()
        && !entry.owner_exe.is_empty()
        && Path::new(app_id)
            .to_str()
            .is_some_and(|path| path.eq_ignore_ascii_case(&entry.owner_exe))
    {
        return true;
    }
    if exe_stem.len() >= 3 {
        let app_id_tokens = app_id_lower
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty());
        if app_id_tokens.clone().any(|part| part == exe_stem)
            || normalized_app_token(app_id) == exe_stem
        {
            return true;
        }
    }
    let tip = normalized_app_token(&entry.tip);
    let source = normalized_app_token(&notification.source);
    if !is_generic_app_label(&tip) && !is_generic_app_label(&source) && tip == source {
        return true;
    }
    if tip.len() >= 3 {
        let last_segment = app_id
            .rsplit(['.', '!', '\\', '/'])
            .next()
            .map(normalized_app_token)
            .unwrap_or_default();
        if last_segment == tip {
            return true;
        }
    }
    false
}

/// Returns the newest matching Windows toast and how many matching toasts are
/// still active, so the hover card can show the latest message and a count.
fn latest_matching_windows_toast(
    entry: &TrayIconEntry,
    notifications: &[TrayNotification],
) -> (Option<TrayNotification>, usize) {
    let mut newest: Option<&TrayNotification> = None;
    let mut count = 0usize;
    for notification in notifications.iter().filter(|item| item.is_windows_toast) {
        if !tray_notification_matches_entry(entry, notification) {
            continue;
        }
        count += 1;
        let is_newer = newest.is_none_or(|current| {
            (notification.arrival_ms, notification.id.as_str())
                > (current.arrival_ms, current.id.as_str())
        });
        if is_newer {
            newest = Some(notification);
        }
    }
    (newest.cloned(), count)
}

fn tray_tooltip_snapshot_with_notifications(
    entry: &TrayIconEntry,
    notifications: &[TrayNotification],
) -> TrayTooltipSnapshot {
    let (toast, toast_count) = latest_matching_windows_toast(entry, notifications);
    let info_body = entry.info.trim();
    let show_balloon = !info_body.is_empty()
        && toast
            .as_ref()
            .is_none_or(|item| entry.attention_at_ms as i64 >= item.arrival_ms);
    if show_balloon {
        return tray_tooltip_snapshot(entry);
    }
    if let Some(toast) = toast {
        let label = if entry.tip.trim().is_empty() {
            toast.source.trim().to_string()
        } else {
            entry.tip.trim().to_string()
        };
        let has_body = !toast.body.trim().is_empty();
        return normalized_tooltip_snapshot(
            &label,
            if has_body {
                toast.title.trim().to_string()
            } else {
                String::new()
            },
            if has_body {
                toast.body.trim().to_string()
            } else {
                toast.title.trim().to_string()
            },
            Some(toast),
            toast_count.saturating_sub(1),
        );
    }
    tray_tooltip_snapshot(entry)
}

fn estimate_wrapped_lines(text: &str, max_width: f32, font_px: f32, max_lines: usize) -> usize {
    let cjk_width = font_px * 1.02;
    let ascii_width = font_px * 0.64;
    let space_width = font_px * 0.36;
    let mut lines = 0usize;
    for paragraph in text.split('\n') {
        let mut line_width = 0.0f32;
        let mut paragraph_lines = 1usize;
        for ch in paragraph.chars() {
            let char_width = if ch == ' ' {
                space_width
            } else if ch.is_ascii() {
                ascii_width
            } else {
                cjk_width
            };
            if line_width > 0.0 && line_width + char_width > max_width {
                paragraph_lines += 1;
                line_width = char_width;
            } else {
                line_width += char_width;
            }
        }
        lines += paragraph_lines;
    }
    lines.clamp(1, max_lines.max(1))
}

fn estimate_text_max_line_width(text: &str, font_px: f32) -> f32 {
    let mut best: f32 = 0.0;
    for line in text.split('\n') {
        let mut width = 0.0f32;
        for ch in line.chars() {
            width += if ch == ' ' {
                font_px * 0.36
            } else if ch.is_ascii() {
                font_px * 0.62
            } else {
                font_px * 1.06
            };
        }
        if width > best {
            best = width;
        }
    }
    best
}

/// Compact, content-sized tooltip width matching native Explorer:
/// plain icon tooltips hug their label (e.g. ~90 px for "WorkBuddy", never a
/// fixed 304 px bar); message preview cards size to their text within
/// 180..=304 px and keep click-to-open support.
fn tray_tooltip_width_for(snapshot: &TrayTooltipSnapshot, is_label: bool) -> f32 {
    if is_label {
        return taskbar_label_tooltip_width(&snapshot.label);
    }
    // Inner padding + 1 px borders + 6 px glyph-shaping safety margin so CJK
    // labels never wrap or clip inside the calculated client width.
    let chrome = TRAY_TOOLTIP_PAD_X * 2.0 + 2.0 + 6.0;
    if snapshot.body.trim().is_empty() {
        return (estimate_text_max_line_width(&snapshot.label, 13.0) + chrome)
            .ceil()
            .clamp(60.0, 360.0);
    }
    let natural = estimate_text_max_line_width(&snapshot.label, 12.5)
        .max(estimate_text_max_line_width(&snapshot.title, 12.0))
        .max(estimate_text_max_line_width(&snapshot.body, 12.0));
    (natural + chrome)
        .ceil()
        .clamp(180.0, TRAY_TOOLTIP_WINDOW_W)
}

/// Logical height needed by the tooltip card for its content-sized width.
fn tray_tooltip_height(snapshot: &TrayTooltipSnapshot, is_label: bool) -> f32 {
    let width = tray_tooltip_width_for(snapshot, is_label);
    let text_w = (width - TRAY_TOOLTIP_PAD_X * 2.0 - 2.0 - 4.0).max(24.0);
    let mut height = TRAY_TOOLTIP_PAD_Y * 2.0
        + estimate_wrapped_lines(&snapshot.label, text_w, 13.0, 2) as f32 * TRAY_TOOLTIP_LINE_H;
    if !snapshot.body.is_empty() {
        let show_title =
            !snapshot.title.is_empty() && !snapshot.title.eq_ignore_ascii_case(&snapshot.label);
        if show_title {
            height += TRAY_TOOLTIP_BLOCK_GAP
                + estimate_wrapped_lines(&snapshot.title, text_w, 12.0, 2) as f32
                    * TRAY_TOOLTIP_LINE_H;
        }
        height += TRAY_TOOLTIP_BLOCK_GAP
            + estimate_wrapped_lines(&snapshot.body, text_w, 12.0, TRAY_TOOLTIP_MAX_BODY_LINES)
                as f32
                * TRAY_TOOLTIP_LINE_H;
        if snapshot.clickable {
            height += TRAY_TOOLTIP_BLOCK_GAP + TRAY_TOOLTIP_HINT_LINE_H;
        }
    }
    height.ceil().max(28.0)
}

/// Compact width for the plain taskbar button label popup ("开始", "搜索",
/// pinned app names) instead of always using the 304 px tray message width.
fn taskbar_label_tooltip_width(label: &str) -> f32 {
    let text_width: f32 = label
        .chars()
        .map(|ch| {
            if ch.is_ascii() {
                13.0 * 0.64
            } else {
                13.0 * 1.12
            }
        })
        .sum();
    (text_width.ceil() + 32.0).clamp(56.0, 360.0)
}

#[derive(Clone)]
enum TrayTooltipSource {
    Tray { seed: TrayIconEntry },
    Label { label: String },
}

#[derive(Clone)]
struct TrayTooltipRequest {
    key: String,
    source: TrayTooltipSource,
    cursor_x: i32,
    cursor_y: i32,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
    hide_at: Option<Instant>,
    auto_hide_at: Option<Instant>,
    /// Set by the tooltip poller once the live snapshot is known: whether the
    /// card is an actionable message preview that must stay while hovered.
    interactive: bool,
    was_in_card: bool,
    /// Screen-space physical rect of the hovered icon cell, so the tooltip is
    /// centred above (or beside) the icon itself instead of tracking cursor drift.
    anchor_rect: Option<(i32, i32, i32, i32)>,
    /// Native tooltips wait briefly on a cold hover so sweeping the pointer
    /// across icons does not pop a tooltip per icon; warm switches are instant.
    not_before: Instant,
}

#[derive(Default)]
struct TrayTooltipShared {
    request: Option<TrayTooltipRequest>,
    /// Latest WPN/Windows App SDK toasts, published by the primary taskbar
    /// poller so the 16 ms tooltip loop never queries the SQLite store itself.
    recent_windows_toasts: Vec<TrayNotification>,
}

type TrayTooltipState = Arc<Mutex<TrayTooltipShared>>;

fn tray_tooltip_state() -> TrayTooltipState {
    static STATE: OnceLock<TrayTooltipState> = OnceLock::new();
    STATE
        .get_or_init(|| Arc::new(Mutex::new(TrayTooltipShared::default())))
        .clone()
}

fn publish_tray_tooltip_notifications(notifications: &[TrayNotification]) {
    let state = tray_tooltip_state();
    let mut shared = state.lock().unwrap_or_else(|err| err.into_inner());
    shared.recent_windows_toasts.clear();
    shared.recent_windows_toasts.extend(
        notifications
            .iter()
            .filter(|item| item.is_windows_toast)
            .cloned(),
    );
    if shared.recent_windows_toasts.len() > 100 {
        let overflow = shared.recent_windows_toasts.len() - 100;
        shared.recent_windows_toasts.drain(0..overflow);
    }
}

fn show_tooltip_request(
    key: String,
    source: TrayTooltipSource,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
    auto_hide_after: Option<Duration>,
    anchor_rect: Option<(i32, i32, i32, i32)>,
) {
    if key.is_empty() {
        return;
    }
    let cursor = cursor_point().unwrap_or((
        monitor.right - (96.0 * scale.max(0.25)) as i32,
        match dock {
            DockEdge::Top => monitor.top + (taskbar_h() * scale.max(0.25)) as i32 + 16,
            DockEdge::Bottom => monitor.bottom - (taskbar_h() * scale.max(0.25)) as i32 - 24,
            DockEdge::Left => monitor.top + 120,
            DockEdge::Right => monitor.top + 120,
        },
    ));
    // Plain taskbar labels are anchored to the taskbar strip itself rather
    // than the raw pointer position: placing them relative to a cursor inside
    // the taskbar made the label overlap the hovered button and intercept the
    // first click before the button could receive it.
    let anchor_rect = anchor_rect.or_else(|| {
        matches!(source, TrayTooltipSource::Label { .. })
            .then(|| taskbar_label_anchor_rect(cursor.0, cursor.1, monitor, scale, dock))
    });
    let state = tray_tooltip_state();
    let mut shared = state.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(request) = shared.request.as_mut()
        && request.key == key
    {
        request.source = source;
        request.monitor = monitor;
        request.scale = scale;
        request.dock = dock;
        request.hide_at = None;
        request.auto_hide_at = auto_hide_after.map(|duration| Instant::now() + duration);
        request.was_in_card = false;
        if anchor_rect.is_some() {
            request.anchor_rect = anchor_rect;
        }
        return;
    }
    // Cold hovers wait briefly so sweeping onto a button and clicking does not
    // spawn a label under the pointer; warm icon-to-icon switches stay immediate.
    let now = Instant::now();
    let not_before = if shared.request.is_some() {
        now
    } else if matches!(source, TrayTooltipSource::Label { .. }) {
        now + Duration::from_millis(TASKBAR_LABEL_TOOLTIP_HOVER_DELAY_MS)
    } else {
        now + Duration::from_millis(TRAY_TOOLTIP_HOVER_DELAY_MS)
    };
    shared.request = Some(TrayTooltipRequest {
        key,
        source,
        cursor_x: cursor.0,
        cursor_y: cursor.1,
        monitor,
        scale,
        dock,
        hide_at: None,
        auto_hide_at: auto_hide_after.map(|duration| Instant::now() + duration),
        interactive: false,
        was_in_card: false,
        anchor_rect,
        not_before,
    });
}

/// Called when the pointer enters a visible tray icon or an icon in the
/// hidden-icons flyout. The anchor is the real icon cell rect when known, so the
/// tooltip floats outside the taskbar/overflow window instead of being clipped
/// inside it by the in-window GPUI tooltip layer.
fn tray_tooltip_show(
    key: String,
    entry: TrayIconEntry,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
    anchor_rect: Option<(i32, i32, i32, i32)>,
) {
    show_tooltip_request(
        key,
        TrayTooltipSource::Tray { seed: entry },
        monitor,
        scale,
        dock,
        None,
        anchor_rect,
    );
}

/// Plain taskbar button label popup (replaces GPUI's `.tooltip`, whose
/// visibility is tied to `window.mouse_position()` and can remain stuck after
/// the pointer leaves the taskbar for another application).
fn taskbar_tooltip_show(
    key: String,
    label: String,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
) {
    show_tooltip_request(
        key,
        TrayTooltipSource::Label { label },
        monitor,
        scale,
        dock,
        Some(Duration::from_millis(TASKBAR_LABEL_TOOLTIP_LIFETIME_MS)),
        None,
    );
}

/// Starts a short grace period when the pointer leaves a control so moving
/// between adjacent icons does not flicker, while leaving another icon alone.
fn tray_tooltip_hide(key: &str) {
    let state = tray_tooltip_state();
    let mut shared = state.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(request) = shared.request.as_mut()
        && request.key == key
    {
        let grace_ms = if matches!(request.source, TrayTooltipSource::Label { .. }) {
            0
        } else {
            TRAY_TOOLTIP_LEAVE_GRACE_MS
        };
        let deadline = Instant::now() + Duration::from_millis(grace_ms);
        request.hide_at = Some(match request.hide_at {
            Some(existing) if existing <= deadline => existing,
            _ => deadline,
        });
    }
}

fn clear_taskbar_label_tooltip() {
    let state = tray_tooltip_state();
    let mut shared = state.lock().unwrap_or_else(|err| err.into_inner());
    if shared
        .request
        .as_ref()
        .is_some_and(|request| matches!(request.source, TrayTooltipSource::Label { .. }))
    {
        shared.request = None;
    }
}

fn clear_tray_tooltip() {
    let state = tray_tooltip_state();
    let mut shared = state.lock().unwrap_or_else(|err| err.into_inner());
    shared.request = None;
}

/// Forwards Explorer's `WM_MOUSEMOVE` tray callback so apps that render their
/// own hover message preview (such as WeChat) receive native hover notifications.
/// `min_interval_ms == 0` always sends immediately; positive values throttle.
fn tray_forward_hover_callback(entry: &TrayIconEntry, min_interval_ms: u64) {
    if entry.callback_message == 0 || entry.owner_hwnd == 0 {
        return;
    }
    static LAST_SENT: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let map = LAST_SENT.get_or_init(|| Mutex::new(HashMap::new()));
    let key = tray_icon_key(entry);
    let now = Instant::now();
    {
        let mut guard = map.lock().unwrap_or_else(|err| err.into_inner());
        if min_interval_ms > 0
            && guard.get(&key).is_some_and(|last| {
                now.duration_since(*last) < Duration::from_millis(min_interval_ms)
            })
        {
            return;
        }
        guard.insert(key, now);
    }
    // Deliver hover `WM_MOUSEMOVE` anchored to the icon's fixed slot center
    // rather than the transient cursor point: cursor positions at cell edges
    // or mid-travel cause app-drawn hover popups to appear away from the icon.
    let slot_center =
        tray_slot_rect(entry.owner_hwnd, entry.id).map(|(l, t, r, b)| ((l + r) / 2, (t + b) / 2));
    if let Some((x, y)) = slot_center.or_else(cursor_point) {
        let _ = post_tray_mouse_move(entry, x, y);
    }
}

/// Detects an app-owned popup (e.g. WeChat's own hover preview window) appearing
/// directly above the hovered tray icon so our generic tooltip never overlaps or
/// hides it. Native Explorer lets the app's own window be the hover surface.
fn tray_owner_preview_window_above_anchor(
    owner_hwnd: usize,
    dock: DockEdge,
    anchor: Option<(i32, i32, i32, i32)>,
) -> bool {
    if owner_hwnd == 0 {
        return false;
    }
    let Some(a) = anchor else { return false };
    unsafe {
        use windows::Win32::Foundation::{HWND, LPARAM, RECT};
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        };
        use windows::core::BOOL;
        struct Ctx {
            pid: u32,
            dock: DockEdge,
            a: (i32, i32, i32, i32),
            found: bool,
        }
        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            unsafe {
                let ctx = &mut *(lparam.0 as *mut Ctx);
                if !IsWindowVisible(hwnd).as_bool() {
                    return BOOL(1);
                }
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                if pid != ctx.pid {
                    return BOOL(1);
                }
                let mut r = RECT::default();
                if GetWindowRect(hwnd, &mut r).is_err() {
                    return BOOL(1);
                }
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                if !(70..=680).contains(&w) || !(24..=900).contains(&h) {
                    return BOOL(1);
                }
                let mut title = [0u16; 64];
                let n = GetWindowTextW(hwnd, &mut title);
                if String::from_utf16_lossy(&title[..(n.max(0) as usize)]).starts_with("WinShell") {
                    return BOOL(1);
                }
                let (ax0, ay0, ax1, ay1) = ctx.a;
                let above = match ctx.dock {
                    DockEdge::Bottom => r.bottom <= ay0 + 16 && r.bottom >= ay0 - 700,
                    DockEdge::Top => r.top >= ay1 - 16 && r.top <= ay1 + 700,
                    DockEdge::Left => r.left >= ax1 - 16 && r.left <= ax1 + 500,
                    DockEdge::Right => r.right <= ax0 + 16 && r.right >= ax0 - 500,
                };
                let near = match ctx.dock {
                    DockEdge::Bottom | DockEdge::Top => r.right >= ax0 - 200 && r.left <= ax1 + 200,
                    DockEdge::Left | DockEdge::Right => r.bottom >= ay0 - 250 && r.top <= ay1 + 250,
                };
                if above && near {
                    ctx.found = true;
                    return BOOL(0);
                }
                BOOL(1)
            }
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(HWND(owner_hwnd as *mut std::ffi::c_void), Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let mut ctx = Ctx {
            pid,
            dock,
            a,
            found: false,
        };
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut Ctx as isize));
        ctx.found
    }
}

/// Reads the icon's live record from the shared tray store and combines it
/// with the latest matching Windows toast. Returns `None` when the icon has
/// disappeared, so a stale tooltip is never left on screen.
fn live_tray_tooltip_snapshot(request: &TrayTooltipRequest) -> Option<TrayTooltipSnapshot> {
    match &request.source {
        TrayTooltipSource::Label { label } => Some(normalized_tooltip_snapshot(
            label,
            String::new(),
            String::new(),
            None,
            0,
        )),
        TrayTooltipSource::Tray { seed } => {
            let key = tray_icon_key(seed);
            let slot = SHARED_TRAY_STORE.lock().ok().and_then(|slot| slot.clone());
            let Some(store) = slot else {
                return Some(tray_tooltip_snapshot(seed));
            };
            let live = store.lock().ok().and_then(|entries| {
                entries
                    .iter()
                    .find(|entry| tray_icon_key(entry) == key)
                    .cloned()
            })?;
            let notifications = tray_tooltip_state()
                .lock()
                .map(|state| state.recent_windows_toasts.clone())
                .unwrap_or_default();
            Some(tray_tooltip_snapshot_with_notifications(
                &live,
                &notifications,
            ))
        }
    }
}

/// Returns true while a clickable tray message card sits under `point`, so the
/// hidden-icons flyout's outside-click poller does not tear the card/request
/// down on mouse-down before the card receives the click.
fn tray_tooltip_clickable_at_point(point: (i32, i32)) -> bool {
    let interactive = tray_tooltip_state()
        .lock()
        .map(|state| {
            state
                .request
                .as_ref()
                .is_some_and(|request| request.interactive)
        })
        .unwrap_or(false);
    if !interactive {
        return false;
    }
    find_tray_tooltip_window()
        .filter(|hwnd| is_own_window_visible(*hwnd))
        .and_then(win32_window_rect)
        .is_some_and(|rect| point_in_rect(point, rect))
}

#[derive(Clone)]
enum TrayTooltipAction {
    Tray {
        key: String,
        entry: TrayIconEntry,
        notification: Option<TrayNotification>,
        title: String,
        body: String,
    },
}

fn tray_tooltip_action(
    request: &TrayTooltipRequest,
    snapshot: &TrayTooltipSnapshot,
) -> Option<TrayTooltipAction> {
    if !snapshot.clickable {
        return None;
    }
    let TrayTooltipSource::Tray { seed } = &request.source else {
        return None;
    };
    Some(TrayTooltipAction::Tray {
        key: request.key.clone(),
        entry: seed.clone(),
        notification: snapshot.notification.clone(),
        title: snapshot.title.clone(),
        body: snapshot.body.clone(),
    })
}

/// Removes the matching legacy `NIF_INFO` balloon from the notification feed
/// after its hover card is clicked, mirroring a clicked Windows banner being
/// removed from the notification center.
fn remove_acknowledged_tray_notifications(entry: &TrayIconEntry, title: &str, body: &str) {
    if body.trim().is_empty() {
        return;
    }
    let source = normalized_app_token(&entry.tip);
    let target_id = notifications_snapshot()
        .into_iter()
        .filter(|item| !item.is_windows_toast)
        .rfind(|item| {
            let owner_match =
                !entry.owner_exe.is_empty() && exe_path_eq(&entry.owner_exe, &item.owner_exe);
            let source_match =
                !is_generic_app_label(&source) && normalized_app_token(&item.source) == source;
            let content_match = item.body.trim().eq_ignore_ascii_case(body.trim())
                && (title.trim().is_empty()
                    || item.title.trim().eq_ignore_ascii_case(title.trim()));
            (owner_match || source_match) && content_match
        })
        .map(|item| item.id);
    if let Some(id) = target_id {
        remove_notification(&id);
    }
}

fn place_tray_tooltip(
    cursor_x: i32,
    cursor_y: i32,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
    width: i32,
    height: i32,
) -> (i32, i32) {
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let gap = (12.0 * scale).round().max(4.0) as i32;
    let margin = (8.0 * scale).round().max(4.0) as i32;
    let min_x = monitor.left + margin;
    let max_x = (monitor.right - margin - width).max(min_x);
    let min_y = monitor.top + margin;
    let max_y = (monitor.bottom - margin - height).max(min_y);
    let (x, y) = match dock {
        DockEdge::Top => (cursor_x - width / 2, cursor_y + gap),
        DockEdge::Bottom => (cursor_x - width / 2, cursor_y - gap - height),
        DockEdge::Left => (cursor_x + gap, cursor_y - height / 2),
        DockEdge::Right => (cursor_x - gap - width, cursor_y - height / 2),
    };
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

/// Clears the last captured tray balloon payload when the user interacts with
/// the owning icon or dismisses its attention request, so a later hover never
/// replays an already-acknowledged message.
fn clear_tray_message_fields(entry: &mut TrayIconEntry) {
    entry.info_title.clear();
    entry.info.clear();
    entry.info_flags = 0;
}

fn find_tray_tooltip_window() -> Option<isize> {
    win_sysinfo::shell_windows::find_own_window_by_title("WinShellTrayTooltip")
}

fn place_tray_tooltip_with_anchor(
    cursor_x: i32,
    cursor_y: i32,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
    size: (i32, i32),
    anchor_rect: Option<(i32, i32, i32, i32)>,
) -> (i32, i32) {
    let (width, height) = size;
    let Some((l, t, r, b)) = anchor_rect else {
        return place_tray_tooltip(cursor_x, cursor_y, monitor, scale, dock, width, height);
    };
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let gap = (6.0 * scale).round().max(3.0) as i32;
    let margin = (4.0 * scale).round().max(2.0) as i32;
    let min_x = monitor.left + margin;
    let max_x = (monitor.right - margin - width).max(min_x);
    let min_y = monitor.top + margin;
    let max_y = (monitor.bottom - margin - height).max(min_y);
    let center_x = (l + r) / 2;
    let center_y = (t + b) / 2;
    let (x, y) = match dock {
        DockEdge::Top => (center_x - width / 2, b + gap),
        DockEdge::Bottom => (center_x - width / 2, t - gap - height),
        DockEdge::Left => (r + gap, center_y - height / 2),
        DockEdge::Right => (l - gap - width, center_y - height / 2),
    };
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

/// Anchors a plain taskbar label to the taskbar strip around the hovered
/// position, keeping the popup completely outside the taskbar so it never
/// covers the button the user is about to click.
fn taskbar_label_anchor_rect(
    cursor_x: i32,
    cursor_y: i32,
    monitor: ScreenRect,
    scale: f32,
    dock: DockEdge,
) -> (i32, i32, i32, i32) {
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let (left, top, width, height) = taskbar_physical_rect(monitor, dock, scale);
    let (right, bottom) = (left + width, top + height);
    let half = (20.0 * scale).round().max(8.0) as i32;
    match dock {
        DockEdge::Top | DockEdge::Bottom => {
            let min_cx = left + half;
            let max_cx = (right - half).max(min_cx);
            let cx = cursor_x.clamp(min_cx, max_cx);
            (cx - half, top, cx + half, bottom)
        }
        DockEdge::Left | DockEdge::Right => {
            let min_cy = top + half;
            let max_cy = (bottom - half).max(min_cy);
            let cy = cursor_y.clamp(min_cy, max_cy);
            (left, cy - half, right, cy + half)
        }
    }
}

/// Screen rect of a visible taskbar tray icon cell (client-anchored along the
/// taskbar thickness so the tooltip never overlaps the taskbar itself).
/// Exact screen slot rect of a visible taskbar tray icon given its index and
/// the taskbar's right-side fixed chrome width (input/wifi/volume/battery/clock/
/// bell and root right padding, in logical pixels). Horizontal slots are
/// 32 px wide with 0 gap, right-aligned before that chrome.
fn taskbar_tray_slot_rect(
    taskbar_hwnd: isize,
    scale: f32,
    dock: DockEdge,
    index: usize,
    count: usize,
    suffix_logical: f32,
) -> Option<(i32, i32, i32, i32)> {
    if count == 0 || index >= count {
        return None;
    }
    let (l, t, r, b) = win32_window_rect(taskbar_hwnd)?;
    let m = own_window_metrics(taskbar_hwnd);
    let cl = l + m.as_ref().map(|m| m.left_offset).unwrap_or(0);
    let ct = t + m.as_ref().map(|m| m.top_offset).unwrap_or(0);
    let cw = m.as_ref().map(|m| m.client_w).unwrap_or(r - l);
    let ch = m.as_ref().map(|m| m.client_h).unwrap_or(b - t);
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    if !matches!(dock, DockEdge::Bottom | DockEdge::Top) {
        return None;
    }
    let pitch = (32.0 * scale).round().max(16.0) as i32;
    let suffix = (suffix_logical * scale).round() as i32;
    let last_center = cl + cw - suffix - pitch / 2;
    let first_center = last_center - (count as i32 - 1) * pitch;
    let cx = first_center + (index as i32) * pitch;
    let half = pitch / 2;
    Some((cx - half, ct, cx + half, ct + ch))
}

fn taskbar_tray_suffix_logical(has_notifications: bool, battery_percent: Option<u8>) -> f32 {
    // root pr(16) + clock(68) + volume(32) + wifi(32) + input(32)
    let mut suffix = 16.0 + 68.0 + 32.0 + 32.0 + 32.0;
    if has_notifications {
        suffix += 32.0;
    }
    if let Some(percent) = battery_percent {
        let text: String = format!("{percent}%");
        let text_w: f32 = text
            .chars()
            .map(|c| if c == '%' { 10.5 } else { 7.0 })
            .sum();
        // px(4)*2 + icon(21) + divider(2) + 2*gap(4) + percent text
        suffix += 8.0 + 21.0 + 2.0 + 8.0 + text_w;
    }
    suffix
}

fn overflow_tray_slot_rect(index: usize, scale: f32) -> Option<(i32, i32, i32, i32)> {
    let hwnd = find_tray_overflow_window()?;
    let (l, t, _, _) = win32_window_rect(hwnd)?;
    let m = own_window_metrics(hwnd);
    let cl = l + m.as_ref().map(|m| m.left_offset).unwrap_or(0);
    let ct = t + m.as_ref().map(|m| m.top_offset).unwrap_or(0);
    // The flyout client width now adapts to the icon count (compact panel), so
    // deriving DPI scale from client_w would be wrong while a drag auto-open
    // holds one spare cell. Use the monitor DPI scale directly; the painted
    // cell pitch/inset in `TrayOverflowApp::render` use the same logical units.
    let scale = if scale.is_finite() && scale > 0.25 {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let pitch = (TRAY_OVERFLOW_CELL * scale).round().max(16.0) as i32;
    let inset = ((TRAY_OVERFLOW_PAD + 1.0) * scale).round() as i32;
    let cols = TRAY_OVERFLOW_COLS.max(1) as i32;
    let col = (index as i32) % cols;
    let row = (index as i32) / cols;
    let cell_l = cl + inset + col * pitch;
    let cell_t = ct + inset + row * pitch;
    Some((cell_l, cell_t, cell_l + pitch, cell_t + pitch))
}

/// Screen point of the chevron (`^`) slot center on the given taskbar, used to
/// keep auto-opened overflow flyouts anchored on the chevron during icon drags.
fn tray_chevron_anchor_point(taskbar_hwnd: isize, scale: f32) -> Option<(i32, i32)> {
    let (l, t, r, b) = win32_window_rect(taskbar_hwnd)?;
    let m = own_window_metrics(taskbar_hwnd);
    let cl = l + m.as_ref().map(|m| m.left_offset).unwrap_or(0);
    let ct = t + m.as_ref().map(|m| m.top_offset).unwrap_or(0);
    let cw = m.as_ref().map(|m| m.client_w).unwrap_or(r - l);
    let ch = m.as_ref().map(|m| m.client_h).unwrap_or(b - t);
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let pitch = (32.0 * scale).round().max(16.0) as i32;
    let suffix = (taskbar_tray_suffix_logical(false, None) * scale).round() as i32;
    let last_center = cl + cw - suffix - pitch / 2;
    // Estimate visible icon count from the live tray geometry if available.
    let visible_count = TRAY_TASKBAR_SLOT_GEOMETRY
        .lock()
        .ok()
        .and_then(|slot| *slot)
        .map(|g| g.count)
        .unwrap_or(0);
    Some((last_center - visible_count as i32 * pitch, ct + ch / 2))
}

fn taskbar_tray_anchor_rect(
    taskbar_hwnd: isize,
    scale: f32,
    dock: DockEdge,
    cursor: (i32, i32),
) -> Option<(i32, i32, i32, i32)> {
    let (l, t, r, b) = win32_window_rect(taskbar_hwnd)?;
    let m = own_window_metrics(taskbar_hwnd);
    let cl = l + m.as_ref().map(|m| m.left_offset).unwrap_or(0);
    let ct = t + m.as_ref().map(|m| m.top_offset).unwrap_or(0);
    let cw = m.as_ref().map(|m| m.client_w).unwrap_or(r - l);
    let ch = m.as_ref().map(|m| m.client_h).unwrap_or(b - t);
    let half = to_physical(16.0, scale.max(0.25)).max(8);
    match dock {
        DockEdge::Left => Some((cl, cursor.1 - half, cl + cw, cursor.1 + half)),
        DockEdge::Right => Some((cl, cursor.1 - half, cl + cw, cursor.1 + half)),
        DockEdge::Top => Some((cursor.0 - half, ct, cursor.0 + half, ct + ch)),
        DockEdge::Bottom => Some((cursor.0 - half, ct, cursor.0 + half, ct + ch)),
    }
}

/// Screen rect of the icon cell under the cursor inside the overflow flyout,
/// computed from its 40 px grid geometry and client origin.
fn overflow_tray_anchor_rect(scale: f32, cursor: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let hwnd = find_tray_overflow_window()?;
    let (l, t, _, _) = win32_window_rect(hwnd)?;
    let m = own_window_metrics(hwnd);
    let cl = l + m.as_ref().map(|m| m.left_offset).unwrap_or(0);
    let ct = t + m.as_ref().map(|m| m.top_offset).unwrap_or(0);
    let scale = scale.clamp(0.5, 4.0);
    let pitch = (TRAY_OVERFLOW_CELL * scale).round().max(16.0) as i32;
    let inset = ((TRAY_OVERFLOW_PAD + 1.0) * scale).round() as i32;
    let col = ((cursor.0 - cl - inset).max(0)) / pitch;
    let row = ((cursor.1 - ct - inset).max(0)) / pitch;
    let cell_l = cl + inset + col * pitch;
    let cell_t = ct + inset + row * pitch;
    Some((cell_l, cell_t, cell_l + pitch, cell_t + pitch))
}

/// Standalone topmost tooltip popup for visible and hidden tray icons. It is
/// shared by every taskbar monitor and sized/positioned by native screen
/// pixels, so it is never clipped by the 48px taskbar or 208px overflow window.
/// Arms on a fresh left-button press inside the tooltip card and fires once
/// on release, without depending on GPUI click synthesis for the
/// non-activating tooltip window. Presses that begin outside the card never
/// arm it, even if the pointer is dragged across the card while held.
#[derive(Default)]
struct TrayTooltipClickTracker {
    was_down: bool,
    pressed_inside: bool,
}

impl TrayTooltipClickTracker {
    fn update(&mut self, in_card: bool, left_down: bool) -> bool {
        let mut clicked = false;
        if in_card && self.pressed_inside && !left_down {
            self.pressed_inside = false;
            clicked = true;
        } else {
            if in_card && left_down && !self.was_down {
                self.pressed_inside = true;
            }
            if !in_card && !left_down {
                self.pressed_inside = false;
            }
        }
        self.was_down = left_down;
        clicked
    }
}

struct TrayTooltipApp {
    key: Option<String>,
    snapshot: Option<TrayTooltipSnapshot>,
    action: Option<TrayTooltipAction>,
    _poll_task: Task<()>,
}

impl TrayTooltipApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let shared = tray_tooltip_state();
        let _poll_task = cx.spawn(async move |this, cx| {
            let mut last_applied: Option<(i32, i32, i32, i32)> = None;
            let mut last_logged: Option<(String, String, String, String)> = None;
            let mut no_activate_ready = false;
            let mut card_clicks = TrayTooltipClickTracker::default();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let now = Instant::now();
                let request = {
                    let mut state = shared.lock().unwrap_or_else(|err| err.into_inner());
                    let expired_hide = state
                        .request
                        .as_ref()
                        .and_then(|request| request.hide_at)
                        .is_some_and(|deadline| now >= deadline);
                    let expired_auto = state
                        .request
                        .as_ref()
                        .and_then(|request| request.auto_hide_at)
                        .is_some_and(|deadline| now >= deadline);
                    if expired_hide || expired_auto {
                        state.request = None;
                    }
                    state.request.clone()
                };
                // While hovering a tray icon, pump `WM_MOUSEMOVE` like Explorer
                // and yield the surface when the app opens its own preview window.
                if let Some(req) = request.as_ref()
                    && let TrayTooltipSource::Tray { seed } = &req.source
                {
                    let cursor = cursor_point();
                    // Like Explorer, only pump `WM_MOUSEMOVE` while the cursor
                    // is actually inside the icon's cell rect (plus a tiny 4px
                    // edge tolerance). The previous ±56px box kept pumping
                    // after the pointer had already left the icon, letting the
                    // app pop its hover card at a stale or off-icon position.
                    let still_over_icon = cursor.is_none_or(|(cx, cy)| {
                        if let Some((l, t, r, b)) = tray_slot_rect(seed.owner_hwnd, seed.id) {
                            cx >= l - 4 && cx <= r + 4 && cy >= t - 6 && cy <= b + 6
                        } else if let Some((l, t, r, b)) = req.anchor_rect {
                            cx >= l - 4 && cx <= r + 4 && cy >= t - 6 && cy <= b + 6
                        } else {
                            (cx - req.cursor_x).abs() <= 18 && (cy - req.cursor_y).abs() <= 20
                        }
                    });
                    if still_over_icon {
                        tray_forward_hover_callback(seed, 100);
                    }
                    if tray_owner_preview_window_above_anchor(
                        seed.owner_hwnd,
                        req.dock,
                        req.anchor_rect,
                    ) {
                        if let Some(tooltip_hwnd) = find_tray_tooltip_window()
                            && is_own_window_visible(tooltip_hwnd)
                        {
                            let _ = set_own_window_visible(tooltip_hwnd, false);
                        }
                        continue;
                    }
                }
                if request.as_ref().is_some_and(|request| now < request.not_before) {
                    continue;
                }
                let live = request.as_ref().and_then(|request| {
                    live_tray_tooltip_snapshot(request).map(|snapshot| (request.clone(), snapshot))
                });
                if request.is_some() && live.is_none() {
                    let mut state = shared.lock().unwrap_or_else(|err| err.into_inner());
                    state.request = None;
                }

                let Some(tooltip_hwnd) = find_tray_tooltip_window() else {
                    continue;
                };
                if !no_activate_ready {
                    let _ = set_own_window_no_activate(tooltip_hwnd);
                    no_activate_ready = true;
                }
                let visible = is_own_window_visible(tooltip_hwnd);
                let mut desired_key: Option<String> = None;
                let mut desired_snapshot: Option<TrayTooltipSnapshot> = None;
                let mut desired_action: Option<TrayTooltipAction> = None;
                let mut desired_rect: Option<(i32, i32, i32, i32)> = None;
                let mut current_in_card = false;
                if let Some((request, snapshot)) = live {
                    let scale = if request.scale.is_finite() && request.scale > 0.25 {
                        request.scale
                    } else {
                        1.0
                    };
                    let is_label = matches!(request.source, TrayTooltipSource::Label { .. });
                    let width_logical = tray_tooltip_width_for(&snapshot, is_label);
                    let width = to_physical(width_logical, scale).max(1);
                    let height =
                        to_physical(tray_tooltip_height(&snapshot, is_label), scale).max(1);
                    let (x, y) = place_tray_tooltip_with_anchor(
                        request.cursor_x,
                        request.cursor_y,
                        request.monitor,
                        scale,
                        request.dock,
                        (width, height),
                        request.anchor_rect,
                    );
                    // Track the real pointer instead of trusting only GPUI
                    // hover callbacks: leaving the taskbar window for another
                    // application can miss `MouseExitEvent`, and a message card
                    // must stay alive while the pointer moves from the icon
                    // into the card to click it.
                    let cursor = cursor_point();
                    let point_in_tooltip = cursor.is_some_and(|point| {
                        point_in_rect(point, (x, y, x + width, y + height))
                    });
                    let in_card = snapshot.clickable && point_in_tooltip;
                    current_in_card = in_card;
                    let tolerance = if is_label {
                        to_physical(56.0, scale).max(16)
                    } else {
                        to_physical(36.0, scale).max(12)
                    };
                    let near_anchor = cursor.is_none_or(|(cx, cy)| {
                        (cx - request.cursor_x).abs() <= tolerance
                            && (cy - request.cursor_y).abs() <= tolerance
                    });
                    let mut interactive = request.interactive;
                    let mut was_in_card = request.was_in_card;
                    let mut hide_at = request.hide_at;
                    if is_label {
                        let in_taskbar = cursor.is_some_and(|point| {
                            let (l, t, w, h) =
                                taskbar_physical_rect(request.monitor, request.dock, scale);
                            point_in_rect(point, (l, t, l + w, t + h))
                        });
                        if cursor.is_some()
                            && (!in_taskbar || point_in_tooltip || !near_anchor)
                        {
                            hide_at = Some(now);
                        }
                    } else {
                        interactive = snapshot.clickable;
                        if in_card {
                            was_in_card = true;
                            hide_at = None;
                        } else if !snapshot.clickable && point_in_tooltip {
                            // A plain (non-actionable) hover tip must never
                            // remain under the pointer and swallow clicks meant
                            // for the window or popup beneath it.
                            hide_at = Some(now);
                        } else if was_in_card {
                            was_in_card = false;
                            hide_at = Some(
                                now + Duration::from_millis(TRAY_TOOLTIP_CARD_LEAVE_GRACE_MS),
                            );
                        } else if cursor.is_some()
                            && !near_anchor
                            && hide_at.is_none()
                        {
                            hide_at = Some(
                                now + Duration::from_millis(TRAY_TOOLTIP_LEAVE_GRACE_MS),
                            );
                        }
                    }
                    {
                        let mut state = shared.lock().unwrap_or_else(|err| err.into_inner());
                        if let Some(live_request) = state.request.as_mut()
                            && live_request.key == request.key
                        {
                            live_request.interactive = interactive;
                            live_request.was_in_card = was_in_card;
                            live_request.hide_at = hide_at;
                        }
                    }
                    let hide_now = hide_at.is_some_and(|deadline| now >= deadline);
                    if !hide_now {
                        desired_key = Some(request.key.clone());
                        desired_snapshot = Some(snapshot.clone());
                        desired_action = tray_tooltip_action(&request, &snapshot);
                        desired_rect = Some((x, y, width, height));
                        if !visible {
                            if move_own_window(tooltip_hwnd, x, y, width, height).is_ok() {
                                last_applied = Some((x, y, width, height));
                            }
                            if let Err(error) = show_own_window_no_activate_topmost(tooltip_hwnd) {
                                tray_log(&format!("tooltip window show_failed error={error}"));
                            }
                        } else if last_applied != desired_rect
                            && move_own_window(tooltip_hwnd, x, y, width, height).is_ok()
                        {
                            last_applied = desired_rect;
                        }
                        if !snapshot.body.is_empty() {
                            let signature = (
                                request.key.clone(),
                                snapshot.label.clone(),
                                snapshot.title.clone(),
                                snapshot.body.clone(),
                            );
                            if last_logged.as_ref() != Some(&signature) {
                                tray_log(&format!(
                                    "tooltip message shown key={} label={:?} title={:?} body={:?} clickable={} extra={}",
                                    request.key,
                                    snapshot.label,
                                    snapshot.title,
                                    snapshot.body,
                                    snapshot.clickable,
                                    snapshot.extra_count
                                ));
                                last_logged = Some(signature);
                            }
                        }
                    }
                }
                // The card is a non-activating topmost popup; physical clicks
                // are detected from the real button state while the pointer is
                // inside the card, so activation never depends on GPUI click
                // synthesis for this window.
                let click_card = card_clicks.update(current_in_card, left_button_down());
                if desired_rect.is_none() && visible {
                    let _ = set_own_window_visible(tooltip_hwnd, false);
                    last_applied = None;
                    last_logged = None;
                }
                let alive = this.update(cx, |this, cx| {
                    let changed = this.key != desired_key || this.snapshot != desired_snapshot;
                    this.action = desired_action;
                    if changed {
                        this.key = desired_key;
                        this.snapshot = desired_snapshot;
                        cx.notify();
                    }
                    if click_card {
                        this.activate_card(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            key: None,
            snapshot: None,
            action: None,
            _poll_task,
        }
    }

    fn activate_card(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.action.take() else {
            return;
        };
        clear_tray_tooltip();
        self.key = None;
        self.snapshot = None;
        let TrayTooltipAction::Tray {
            key,
            entry,
            notification,
            title,
            body,
        } = action;
        // Clicking the preview acknowledges the message or notification just
        // like clicking the tray icon / notification banner.
        clear_tray_attention_for_key(&key);
        if !entry.owner_exe.is_empty() {
            clear_flash_for_exe(&entry.owner_exe);
        }
        if entry.owner_hwnd != 0 {
            clear_window_flash(entry.owner_hwnd as isize);
        }
        hide_tray_overflow_window();
        let is_toast = notification
            .as_ref()
            .is_some_and(|item| item.is_windows_toast);
        if let Some(item) = notification
            && item.is_windows_toast
        {
            if let Some(id) = notification_wpn_id(&item) {
                windows_notifications::dismiss_windows_notification(id);
            }
            let item_id = item.id.clone();
            let fallback_entry = entry.clone();
            cx.background_spawn(async move {
                if let Err(error) = windows_notifications::activate_windows_notification(&item) {
                    tray_log(&format!(
                        "tooltip toast activate failed id={} error={error}",
                        item_id
                    ));
                    let clicked = post_tray_click(&fallback_entry, TrayClickKind::Left);
                    tray_log(&format!(
                        "tooltip toast fallback tray_click ok={clicked} key={}",
                        tray_icon_key(&fallback_entry)
                    ));
                }
            })
            .detach();
        } else {
            remove_acknowledged_tray_notifications(&entry, &title, &body);
            let clicked = post_tray_click(&entry, TrayClickKind::Left);
            tray_log(&format!(
                "tooltip message click key={} ok={clicked} body={:?}",
                key, body
            ));
        }
        tray_log(&format!(
            "tooltip card activated key={} toast={is_toast}",
            key
        ));
        cx.notify();
    }
}

impl Render for TrayTooltipApp {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let Some(snapshot) = self.snapshot.clone() else {
            return div().size_full().into_any_element();
        };
        let root = v_flex()
            .id("tray-tooltip-card")
            .size_full()
            .px(px(TRAY_TOOLTIP_PAD_X))
            .py(px(TRAY_TOOLTIP_PAD_Y))
            .gap(px(TRAY_TOOLTIP_BLOCK_GAP))
            .font(winui_core::native_ui_font())
            .bg(themed_rgb(0x2b2b2b))
            .rounded(px(4.))
            .border_1()
            .border_color(themed_rgba(0xffffff1a));
        let root = if snapshot.clickable {
            root.cursor_pointer()
                .hover(|style| style.bg(themed_rgb(0x343434)))
        } else {
            root
        };
        if snapshot.body.is_empty() {
            return root
                .child(
                    div()
                        .w_full()
                        .whitespace_normal()
                        .line_clamp(2)
                        .text_size(px(13.))
                        .line_height(px(TRAY_TOOLTIP_LINE_H))
                        .text_color(themed_rgb(0xf2f5f9))
                        .child(snapshot.label.clone()),
                )
                .into_any_element();
        }
        let show_title =
            !snapshot.title.is_empty() && !snapshot.title.eq_ignore_ascii_case(&snapshot.label);
        let mut content = root.child(
            div()
                .whitespace_normal()
                .line_clamp(2)
                .text_size(px(12.5))
                .line_height(px(TRAY_TOOLTIP_LINE_H))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(themed_rgb(0xf2f5f9))
                .child(snapshot.label.clone()),
        );
        if show_title {
            content = content.child(
                div()
                    .whitespace_normal()
                    .line_clamp(2)
                    .text_size(px(12.))
                    .line_height(px(TRAY_TOOLTIP_LINE_H))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(themed_rgb(0xffffff))
                    .child(snapshot.title.clone()),
            );
        }
        content = content.child(
            div()
                .whitespace_normal()
                .line_clamp(TRAY_TOOLTIP_MAX_BODY_LINES)
                .text_size(px(12.))
                .line_height(px(TRAY_TOOLTIP_LINE_H))
                .text_color(themed_rgba(0xffffffcc))
                .child(snapshot.body.clone()),
        );
        if snapshot.clickable {
            let hint = if snapshot.extra_count > 0 {
                win_locale::tr_format!("还有 {} 条消息 · 点击查看", snapshot.extra_count)
            } else {
                win_locale::tr("点击查看").to_string()
            };
            content = content.child(
                div()
                    .whitespace_normal()
                    .line_clamp(1)
                    .text_size(px(10.5))
                    .line_height(px(TRAY_TOOLTIP_HINT_LINE_H))
                    .text_color(themed_rgba(0xffffff99))
                    .child(hint),
            );
        }
        content.into_any_element()
    }
}

fn exe_path_eq(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && a.eq_ignore_ascii_case(b)
}

fn window_matches_flash_exe(window: &ShellWindow, exe_path: &str) -> bool {
    window
        .exe_path
        .as_deref()
        .and_then(|path| path.to_str())
        .is_some_and(|path| exe_path_eq(path, exe_path))
}

fn tray_entry_matches_flash(entry: &TrayIconEntry, flashes: &[FlashEvent]) -> bool {
    flashes.iter().any(|event| {
        exe_path_eq(&entry.owner_exe, &event.exe_path)
            || (event.hwnd > 0 && event.hwnd as usize == entry.owner_hwnd)
    })
}

fn clear_tray_attention_for_key(key: &str) {
    let Some(store) = SHARED_TRAY_STORE.lock().ok().and_then(|slot| slot.clone()) else {
        return;
    };
    if let Ok(mut entries) = store.lock() {
        for entry in entries.iter_mut() {
            if tray_icon_key(entry) == key {
                entry.attention_at_ms = 0;
                clear_tray_message_fields(entry);
            }
        }
    }
}

fn clear_tray_attention_for_windows(windows: &[ShellWindow]) {
    let Some(store) = SHARED_TRAY_STORE.lock().ok().and_then(|slot| slot.clone()) else {
        return;
    };
    if let Ok(mut entries) = store.lock() {
        for entry in entries.iter_mut() {
            let matched = windows.iter().any(|window| {
                (window.hwnd > 0 && window.hwnd as usize == entry.owner_hwnd)
                    || window_matches_flash_exe(window, &entry.owner_exe)
            });
            if matched {
                entry.attention_at_ms = 0;
            }
        }
    }
}

fn clear_flash_for_tray_entry(entry: &TrayIconEntry, flashes: &mut Vec<FlashEvent>) {
    let key = tray_icon_key(entry);
    clear_tray_attention_for_key(&key);
    if !entry.owner_exe.is_empty() {
        clear_flash_for_exe(&entry.owner_exe);
    }
    if entry.owner_hwnd != 0 {
        clear_window_flash(entry.owner_hwnd as isize);
    }
    flashes.retain(|event| {
        !(event.hwnd > 0 && event.hwnd as usize == entry.owner_hwnd)
            && !exe_path_eq(&entry.owner_exe, &event.exe_path)
    });
}

fn tray_drag_active_slot() -> &'static Mutex<Option<String>> {
    static SLOT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn tray_drag_ended_slot() -> &'static Mutex<Option<(String, Instant)>> {
    static SLOT: OnceLock<Mutex<Option<(String, Instant)>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn tray_drag_should_suppress_click(_key: &str) -> bool {
    // Suppress every tray click while a drag gesture is active, regardless of
    // which icon receives the synthetic click (the pointer may be released
    // over a neighbouring icon after reordering), and for a short tail after
    // the watcher finishes.
    let active = tray_drag_active_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .is_some();
    if active {
        return true;
    }
    let mut ended = tray_drag_ended_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if let Some((_ended_key, at)) = ended.as_ref() {
        if at.elapsed() <= Duration::from_millis(450) {
            *ended = None;
            return true;
        }
        if at.elapsed() > Duration::from_millis(450) {
            *ended = None;
        }
    }
    false
}

fn finish_tray_drag_state(key: &str) {
    *tray_drag_active_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = None;
    *tray_drag_ended_slot()
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some((key.to_string(), Instant::now()));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DesktopSortMode {
    #[default]
    Name,
    Size,
    Type,
    Date,
}

impl DesktopSortMode {
    fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Type => "type",
            Self::Date => "date",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Name => win_locale::tr("名称"),
            Self::Size => win_locale::tr("大小"),
            Self::Type => win_locale::tr("项目类型"),
            Self::Date => win_locale::tr("修改日期"),
        }
    }
}

impl DesktopSortMode {
    fn shell_sort_key(self) -> win_fs::ShellSortKey {
        match self {
            Self::Name => win_fs::ShellSortKey::Name,
            Self::Size => win_fs::ShellSortKey::Size,
            Self::Type => win_fs::ShellSortKey::Type,
            Self::Date => win_fs::ShellSortKey::Modified,
        }
    }
}

/// Desktop icon metrics selected from the native background menu's
/// "查看" submenu. Default `Medium` keeps the historical 75×92 grid / 48 px
/// icon layout so existing persisted icon cells stay aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopIconStyle {
    ExtraLarge,
    Large,
    Medium,
    Small,
}

impl DesktopIconStyle {
    fn metrics(self) -> (f32, f32, u32) {
        match self {
            Self::ExtraLarge => (104.0, 116.0, 64),
            Self::Large => (89.0, 102.0, 56),
            Self::Medium => (75.0, 92.0, 48),
            Self::Small => (62.0, 78.0, 32),
        }
    }

    fn shell_view_style(self) -> win_fs::ShellViewStyle {
        match self {
            Self::ExtraLarge => win_fs::ShellViewStyle::ExtraLarge,
            Self::Large => win_fs::ShellViewStyle::Large,
            Self::Medium => win_fs::ShellViewStyle::Medium,
            Self::Small => win_fs::ShellViewStyle::Small,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ExtraLarge => win_locale::tr("超大图标"),
            Self::Large => win_locale::tr("大图标"),
            Self::Medium => win_locale::tr("中等图标"),
            Self::Small => win_locale::tr("小图标"),
        }
    }
}

/// Sorts real desktop entries by `mode` while keeping virtual shell icons in
/// the order `load_desktop_entries()` produced (they stay at the top slots).
fn order_desktop_entries(
    entries: Vec<win_fs::FsEntry>,
    mode: DesktopSortMode,
    ascending: bool,
) -> (Vec<win_fs::FsEntry>, Vec<win_fs::FsEntry>) {
    let mut virtuals = Vec::new();
    let mut reals = Vec::new();
    for entry in entries {
        if is_virtual_desktop_path(&entry.path) {
            virtuals.push(entry);
        } else {
            reals.push(entry);
        }
    }
    reals.sort_by(|a, b| {
        let order = match mode {
            DesktopSortMode::Name => win_fs::natural_name_order(&a.name, &b.name),
            DesktopSortMode::Size => a
                .size
                .cmp(&b.size)
                .then_with(|| win_fs::natural_name_order(&a.name, &b.name)),
            DesktopSortMode::Type => win_fs::natural_name_order(&a.type_label, &b.type_label)
                .then_with(|| win_fs::natural_name_order(&a.name, &b.name)),
            DesktopSortMode::Date => a
                .modified
                .cmp(&b.modified)
                .then_with(|| win_fs::natural_name_order(&a.name, &b.name)),
        };
        if ascending { order } else { order.reverse() }
    });
    (virtuals, reals)
}

/// Explorer-style non-colliding destination name: `name - 副本.ext`,
/// `name - 副本 (2).ext`, ... in `dest_dir`.
fn unique_destination(dest_dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let direct = dest_dir.join(name);
    if !direct.exists() {
        return direct;
    }
    let name_path = Path::new(name);
    let stem = name_path
        .file_stem()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string_lossy().to_string());
    let extension = name_path
        .extension()
        .map(|value| format!(".{}", value.to_string_lossy()))
        .unwrap_or_default();
    for index in 1..=999u32 {
        let candidate = if index == 1 {
            win_locale::tr_format!("{stem} - 副本{extension}")
        } else {
            win_locale::tr_format!("{stem} - 副本 ({index}){extension}")
        };
        let path = dest_dir.join(candidate);
        if !path.exists() {
            return path;
        }
    }
    direct
}

#[derive(Clone)]
enum RecycleDialogState {
    Confirm,
    Running(Arc<win_fs::RecycleProgress>),
}

struct RenameState {
    path: PathBuf,
    input: Entity<InputState>,
}

struct MarqueeState {
    start_x: f32,
    start_y: f32,
    cur_x: f32,
    cur_y: f32,
    ctrl_base: Vec<PathBuf>,
}

struct IconDragState {
    path: PathBuf,
    paths: Vec<PathBuf>,
    start_cells: Vec<(PathBuf, (usize, usize))>,
    grab_dx: f32,
    grab_dy: f32,
    start_x: f32,
    start_y: f32,
    start_left_x: f32,
    start_left_y: f32,
    cur_x: f32,
    cur_y: f32,
    moved: bool,
}

/// Returns `(physical_screen, logical_screen_local, logical_content_local, scale)`.
/// GPUI window bounds and all element coordinates are logical pixels scaled by
/// the monitor DPI, while AppBar work areas and persisted monitor rects are in
/// physical pixels; keeping both forms here prevents high-DPI clipping.
fn current_content_rect(
    dock: DockEdge,
    monitor: Option<&MonitorInfo>,
) -> (ScreenRect, ScreenRect, ScreenRect, f32) {
    let (screen, work) = match monitor {
        Some(monitor) => (monitor.rect, monitor.work),
        None => (primary_screen_rect(), primary_work_area()),
    };
    let scale = monitor.map(|m| dpi_scale(m.dpi)).unwrap_or(1.0);
    let (logical_screen, logical_content) =
        desktop_logical_geometry(dock, screen, work, taskbar_h(), scale);
    (screen, logical_screen, logical_content, scale)
}

struct DesktopApp {
    focus_handle: FocusHandle,
    desktop_entries: Vec<win_fs::FsEntry>,
    desktop_sort: DesktopSortMode,
    desktop_sort_ascending: bool,
    desktop_view_style: DesktopIconStyle,
    selected_desktop: Vec<PathBuf>,
    last_click: Option<(PathBuf, Instant)>,
    icon_cache: IconCache,
    layout: DesktopLayout,
    layout_path: PathBuf,
    context_menu_open: bool,
    context_menu_gen: u64,
    delete_confirm: Option<Vec<PathBuf>>,
    recycle_dialog: Option<RecycleDialogState>,
    recycle_icon_empty: Option<bool>,
    renaming: Option<RenameState>,
    marquee: Option<MarqueeState>,
    icon_drag: Option<IconDragState>,
    suppress_click_until: Option<Instant>,
    status: Option<(String, Instant)>,
    dry_run_open: bool,
    dock: DockEdge,
    icons_enabled: bool,
    virtual_rect: ScreenRect,
    physical_screen: ScreenRect,
    screen_rect: ScreenRect,
    content_rect: ScreenRect,
    scale: f32,
    screen_w: f32,
    screen_h: f32,
    wallpaper: Option<Arc<Image>>,
    wallpaper_mode: WallpaperMode,
    wallpaper_per_monitor: bool,
    wallpaper_size: Option<(u32, u32)>,
    desktop_color: [u8; 3],
    _rename_sub: Option<Subscription>,
    _refresh_task: Task<()>,
}

impl DesktopApp {
    fn new(_window: &mut Window, cx: &mut Context<Self>, options: HostOptions) -> Self {
        let monitor = options.monitor.clone();
        if let Some(monitor) = monitor.as_ref()
            && let Some(hwnd) = win_sysinfo::shell_windows::find_own_window_by_title(&format!(
                "WinShellDesktop:{}:{}",
                monitor.rect.left, monitor.rect.top
            ))
            && let Err(code) = align_own_window_client(
                hwnd,
                monitor.rect.left,
                monitor.rect.top,
                monitor.rect.width(),
                monitor.rect.height(),
            )
        {
            desktop_log(&format!("align-client failed hwnd={hwnd} code={code}"));
        }
        let (physical_screen, screen, content, scale) =
            current_content_rect(options.dock, monitor.as_ref());
        let virtual_rect = virtual_screen_rect();
        let dock = options.dock;
        let icons_enabled = options.icons_enabled;
        let monitor_for_task = monitor.clone();
        let initial_signature = wallpaper_signature(monitor.as_ref().map(|m| m.rect));
        let initial_wallpaper = load_wallpaper(&initial_signature);
        let wallpaper_image = initial_wallpaper
            .bytes
            .as_ref()
            .map(|(bytes, format)| Arc::new(Image::from_bytes(*format, bytes.clone())));
        let mut last_wallpaper_signature = initial_signature.clone();
        desktop_log(&format!(
            "wallpaper-init path={} loaded={} per_monitor={} color={},{},{} mode={:?} size={:?}",
            initial_signature
                .path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "<none>".to_string()),
            wallpaper_image.is_some(),
            initial_signature.per_monitor,
            initial_signature.color[0],
            initial_signature.color[1],
            initial_signature.color[2],
            initial_wallpaper.mode,
            initial_wallpaper.size
        ));
        let _refresh_task = cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            let signature_monitor = monitor_for_task.clone();
            let signature = cx
                .background_spawn(async move {
                    wallpaper_signature(signature_monitor.as_ref().map(|m| m.rect))
                })
                .await;
            let wallpaper_change = if signature != last_wallpaper_signature {
                last_wallpaper_signature = signature.clone();
                let loaded = cx
                    .background_spawn(async move { load_wallpaper(&signature) })
                    .await;
                Some(loaded)
            } else {
                None
            };
            let (physical_screen, screen, content, scale) =
                current_content_rect(dock, monitor_for_task.as_ref());
            let virtual_rect = virtual_screen_rect();
            let recycle_empty = if icons_enabled {
                cx.background_spawn(async { win_fs::recycle_bin_is_empty() }).await
            } else {
                true
            };
            let alive = this.update(cx, |this, cx| {
                this.virtual_rect = virtual_rect;
                let mut changed = false;
                if icons_enabled && this.recycle_icon_empty != Some(recycle_empty) {
                    this.recycle_icon_empty = Some(recycle_empty);
                    // The icon cache key already includes the recycle state,
                    // but dropping old state images also keeps a stale
                    // full/empty bitmap from surviving any image-handle reuse.
                    this.icon_cache.borrow_mut().clear();
                    desktop_log(&format!("recycle-state empty={recycle_empty}"));
                    changed = true;
                }
                if let Some(loaded) = wallpaper_change {
                    let loaded_ok = loaded.bytes.is_some();
                    desktop_log(&format!(
                        "wallpaper-change path={} loaded={} bytes={} per_monitor={} color={},{},{} mode={:?} size={:?}",
                        loaded
                            .path
                            .as_ref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_else(|| "<none>".to_string()),
                        loaded_ok,
                        loaded.bytes.as_ref().map(|(bytes, _)| bytes.len()).unwrap_or(0),
                        loaded.per_monitor,
                        loaded.color[0],
                        loaded.color[1],
                        loaded.color[2],
                        loaded.mode,
                        loaded.size
                    ));
                    this.wallpaper = loaded.bytes.map(|(bytes, format)| {
                        Arc::new(Image::from_bytes(format, bytes))
                    });
                    this.wallpaper_mode = loaded.mode;
                    this.wallpaper_per_monitor = loaded.per_monitor;
                    this.wallpaper_size = loaded.size;
                    this.desktop_color = loaded.color;
                    changed = true;
                }
                if this.content_rect != content
                    || this.screen_rect != screen
                    || this.physical_screen != physical_screen
                    || (this.scale - scale).abs() > 0.001
                {
                    this.physical_screen = physical_screen;
                    this.screen_rect = screen;
                    this.content_rect = content;
                    this.scale = scale;
                    this.screen_w = screen.width().max(1) as f32;
                    this.screen_h = screen.height().max(1) as f32;
                    changed = true;
                }
                if let Some((_, at)) = &this.status
                    && at.elapsed() > Duration::from_secs(4) {
                        this.status = None;
                        changed = true;
                    }
                if changed {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        });
        let layout_path = desktop_positions_path();
        let layout = load_layout_from(&layout_path);
        desktop_log(&format!(
            "layout-loaded path={} count={}",
            layout_path.display(),
            layout.entries().count()
        ));
        Self {
            focus_handle: cx.focus_handle(),
            desktop_entries: if icons_enabled {
                load_desktop_entries()
            } else {
                Vec::new()
            },
            desktop_sort: DesktopSortMode::Name,
            desktop_sort_ascending: true,
            desktop_view_style: DesktopIconStyle::Medium,
            selected_desktop: Vec::new(),
            last_click: None,
            icon_cache: RefCell::new(HashMap::new()),
            layout,
            layout_path,
            context_menu_open: false,
            context_menu_gen: 0,
            delete_confirm: None,
            recycle_dialog: None,
            recycle_icon_empty: icons_enabled.then(win_fs::recycle_bin_is_empty),
            renaming: None,
            marquee: None,
            icon_drag: None,
            suppress_click_until: None,
            status: None,
            dry_run_open: options.dry_run_open,
            dock,
            icons_enabled,
            virtual_rect,
            physical_screen,
            screen_rect: screen,
            content_rect: content,
            scale,
            screen_w: screen.width().max(1) as f32,
            screen_h: screen.height().max(1) as f32,
            wallpaper: wallpaper_image,
            wallpaper_mode: initial_wallpaper.mode,
            wallpaper_per_monitor: initial_wallpaper.per_monitor,
            wallpaper_size: initial_wallpaper.size,
            desktop_color: initial_wallpaper.color,
            _rename_sub: None,
            _refresh_task,
        }
    }

    fn set_status(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), Instant::now()));
    }

    fn icon_metrics(&self) -> (f32, f32, u32) {
        self.desktop_view_style.metrics()
    }

    fn rows_per_col(&self) -> usize {
        let (_, cell_h, _) = self.icon_metrics();
        (((self.content_rect.height() as f32 - 8.0) / (cell_h + ICON_GAP_Y)).floor() as usize)
            .max(1)
    }

    fn icon_origin(&self) -> (f32, f32) {
        let offset_x = (self.content_rect.left - self.screen_rect.left).max(0) as f32;
        let offset_y = (self.content_rect.top - self.screen_rect.top).max(0) as f32;
        (offset_x, 4.0 + offset_y)
    }

    /// Returns (entry index, path, x, y, column, row) for every desktop icon,
    /// honoring persisted custom positions and resolving collisions.
    fn icon_layout(&self) -> Vec<(usize, PathBuf, f32, f32, usize, usize)> {
        let rows = self.rows_per_col();
        let (ox, oy) = self.icon_origin();
        let mut occupied = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(self.desktop_entries.len());
        for (index, entry) in self.desktop_entries.iter().enumerate() {
            let default_cell = (index / rows, index % rows);
            // Shell namespace icons (This PC, Recycle Bin, …) cannot be freely
            // repositioned on the Windows desktop and never persist a custom
            // cell; always resolve them from the default sorted grid.
            let preferred = if is_virtual_desktop_path(&entry.path) {
                default_cell
            } else {
                self.layout.position(&entry.name).unwrap_or(default_cell)
            };
            let cell = nearest_free_cell(preferred, &occupied, rows);
            occupied.insert(cell);
            let (cell_w, cell_h, _) = self.icon_metrics();
            let x = ox + cell.0 as f32 * cell_w;
            let y = oy + cell.1 as f32 * (cell_h + ICON_GAP_Y);
            out.push((index, entry.path.clone(), x, y, cell.0, cell.1));
        }
        out
    }

    fn icon_at_point(&self, x: f32, y: f32) -> Option<PathBuf> {
        let (cell_w, cell_h, _) = self.icon_metrics();
        self.icon_layout()
            .into_iter()
            .find_map(|(_, path, ix, iy, _, _)| {
                (x >= ix && x <= ix + cell_w && y >= iy && y <= iy + cell_h).then_some(path)
            })
    }

    fn recycle_bin_icon_bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let (cell_w, cell_h, _) = self.icon_metrics();
        self.icon_layout()
            .into_iter()
            .find_map(|(_, path, x, y, _, _)| {
                (virtual_desktop_kind(&path) == Some(VirtualDesktopKind::RecycleBin))
                    .then_some((x, y, cell_w, cell_h))
            })
    }

    fn point_in_bounds(x: f32, y: f32, bounds: (f32, f32, f32, f32)) -> bool {
        let (bx, by, bw, bh) = bounds;
        x >= bx && x <= bx + bw && y >= by && y <= by + bh
    }

    /// Moves real filesystem entries from a desktop pick-up or an external OLE
    /// drop into the Recycle Bin, then refreshes the desktop grid and the
    /// Recycle Bin icon state synchronously so the source window observes the
    /// removal as soon as the drop completes.
    fn delete_paths_to_recycle_bin(
        &mut self,
        paths: &[PathBuf],
        source: &str,
        cx: &mut Context<Self>,
    ) {
        let candidates: Vec<PathBuf> = paths
            .iter()
            .filter(|path| {
                !is_virtual_desktop_path(path) && path.exists() && !win_fs::is_recycle_payload(path)
            })
            .cloned()
            .collect();
        if candidates.is_empty() {
            desktop_log(&format!(
                "action=drop-recycle source={source} count=0 ok=true skipped=empty"
            ));
            self.set_status(win_locale::tr("没有可移到回收站的项目"));
            cx.notify();
            return;
        }
        let mut deleted = 0usize;
        let mut failed: Vec<(String, u32)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for path in &candidates {
            let label = path
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string());
            match win_fs::delete_to_recycle_bin(path) {
                Ok(()) => {
                    deleted += 1;
                    desktop_log(&format!(
                        "action=drop-recycle-item source={source} name={label} ok=true"
                    ));
                    names.push(label);
                }
                Err(code) => {
                    desktop_log(&format!(
                        "action=drop-recycle-item source={source} name={label} ok=false err={code}"
                    ));
                    failed.push((label, code));
                }
            }
        }
        if deleted > 0 {
            self.refresh_desktop();
            self.selected_desktop
                .retain(|path| !candidates.iter().any(|removed| removed == path) && path.exists());
            self.recycle_icon_empty = Some(win_fs::recycle_bin_is_empty());
            self.icon_cache.borrow_mut().clear();
        }
        let display_count = if deleted == 1 {
            names.first().cloned().unwrap_or_default()
        } else {
            win_locale::tr_format!("{deleted} 个项目")
        };
        if deleted > 0 && failed.is_empty() {
            self.set_status(win_locale::tr_format!("已将 {display_count} 移到回收站"));
            desktop_log(&format!(
                "action=drop-recycle source={source} count={deleted} failed=0 ok=true names={}",
                names.join(";")
            ));
        } else if deleted > 0 {
            let code = failed.first().map(|(_, code)| *code).unwrap_or(1);
            self.set_status(win_locale::tr_format!(
                "已移到回收站 {deleted} 个项目，{} 个失败：{}",
                failed.len(),
                win_fs::describe_error(code)
            ));
            desktop_log(&format!(
                "action=drop-recycle source={source} count={deleted} failed={} ok=false err={code}",
                failed.len()
            ));
        } else {
            let code = failed.first().map(|(_, code)| *code).unwrap_or(1);
            self.set_status(win_locale::tr_format!(
                "移到回收站失败：{}",
                win_fs::describe_error(code)
            ));
            desktop_log(&format!(
                "action=drop-recycle source={source} count=0 failed={} ok=false err={code}",
                failed.len()
            ));
        }
        cx.notify();
    }

    /// Handles files/folders dragged from another OLE source (for example a
    /// `win-files` window or Windows Explorer) onto the desktop. Dropping on
    /// the Recycle Bin icon deletes the paths; other desktop positions are
    /// ignored rather than inventing a copy target.
    fn handle_external_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = window.mouse_position();
        let px_ = pos.x.as_f32();
        let py_ = pos.y.as_f32();
        let recycle_bounds = self.recycle_bin_icon_bounds();
        let on_recycle =
            recycle_bounds.is_some_and(|bounds| Self::point_in_bounds(px_, py_, bounds));
        desktop_log(&format!(
            "action=external-drop x={px_:.1} y={py_:.1} on_recycle_bin={on_recycle} count={}",
            paths.paths().len()
        ));
        if !on_recycle {
            return;
        }
        let dropped: Vec<PathBuf> = paths.paths().to_vec();
        self.delete_paths_to_recycle_bin(&dropped, "external-ole", cx);
    }

    fn persist_layout(&mut self) {
        if let Err(err) = save_layout_to(&self.layout_path, &self.layout) {
            self.set_status(win_locale::tr_format!("无法保存桌面图标位置：{err}"));
            desktop_log(&format!("layout-save-failed error={err}"));
        }
    }

    fn refresh_desktop(&mut self) {
        if !self.icons_enabled {
            return;
        }
        let recycle_empty = win_fs::recycle_bin_is_empty();
        if self.recycle_icon_empty != Some(recycle_empty) {
            self.recycle_icon_empty = Some(recycle_empty);
            self.icon_cache.borrow_mut().clear();
            desktop_log(&format!(
                "recycle-state empty={recycle_empty} after=refresh"
            ));
        }
        self.desktop_entries = load_desktop_entries();
        self.selected_desktop
            .retain(|path| self.desktop_entries.iter().any(|entry| &entry.path == path));
        let existing: std::collections::HashSet<String> = self
            .desktop_entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        let stale: Vec<String> = self
            .layout
            .entries()
            .filter(|(name, _)| {
                !existing.contains(*name)
                    || self.desktop_entries.iter().any(|entry| {
                        is_virtual_desktop_path(&entry.path) && entry.name.as_str() == *name
                    })
            })
            .map(|(name, _)| name.to_string())
            .collect();
        if !stale.is_empty() {
            for name in stale {
                self.layout.remove(&name);
            }
            self.persist_layout();
        }
        let mode = self.desktop_sort;
        let ascending = self.desktop_sort_ascending;
        let (virtuals, reals) =
            order_desktop_entries(std::mem::take(&mut self.desktop_entries), mode, ascending);
        self.desktop_entries = virtuals;
        self.desktop_entries.extend(reals);
    }

    /// Classic desktop "排序方式" support: keeps shell namespace icons in
    /// their first column slots and re-sorts real files/folders by the chosen
    /// key. Choosing a sort mode clears custom positions for real items (as
    /// Windows auto-arrange does) so the new order is visible immediately.
    fn apply_desktop_sort(
        &mut self,
        mode: DesktopSortMode,
        clear_custom: bool,
        cx: &mut Context<Self>,
    ) {
        self.apply_desktop_sort_with_direction(mode, true, clear_custom, cx);
    }

    fn apply_desktop_sort_with_direction(
        &mut self,
        mode: DesktopSortMode,
        ascending: bool,
        clear_custom: bool,
        cx: &mut Context<Self>,
    ) {
        self.desktop_sort = mode;
        self.desktop_sort_ascending = ascending;
        let (virtuals, reals) =
            order_desktop_entries(std::mem::take(&mut self.desktop_entries), mode, ascending);
        if clear_custom {
            for entry in &reals {
                self.layout.remove(&entry.name);
            }
            self.persist_layout();
        }
        let names: Vec<String> = reals.iter().map(|entry| entry.name.clone()).collect();
        self.desktop_entries = virtuals;
        self.desktop_entries.extend(reals);
        self.selected_desktop.clear();
        desktop_log(&format!(
            "action=sort mode={} ascending={} clear_custom={} names={:?}",
            mode.id(),
            ascending,
            clear_custom,
            names
        ));
        self.set_status(win_locale::tr_format!(
            "已按{}{}排序",
            mode.label(),
            if ascending {
                win_locale::tr("递增")
            } else {
                win_locale::tr("递减")
            }
        ));
        cx.notify();
    }

    fn set_desktop_icon_style(&mut self, style: DesktopIconStyle, cx: &mut Context<Self>) {
        if self.desktop_view_style == style {
            return;
        }
        self.desktop_view_style = style;
        self.icon_drag = None;
        self.marquee = None;
        desktop_log(&format!("action=view-style style={:?}", style));
        self.set_status(win_locale::tr_format!("桌面视图：{}", style.label()));
        cx.notify();
    }

    fn desktop_icon(
        &self,
        entry: &win_fs::FsEntry,
        x: f32,
        y: f32,
        dragging: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected_desktop.iter().any(|p| p == &entry.path);
        let renaming = self.renaming.as_ref().is_some_and(|r| r.path == entry.path);
        let name = display_name(&entry.name);
        let (_, _, icon_px) = self.icon_metrics();
        let icon = icon_element(
            icon_for(&self.icon_cache, &entry.path, entry.is_dir, icon_px),
            &entry.name,
            icon_px,
        );
        let click_path = entry.path.clone();
        let click = cx.listener(
            move |this: &mut Self, event: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if this
                    .suppress_click_until
                    .is_some_and(|until| Instant::now() < until)
                {
                    return;
                }
                if this.renaming.is_some()
                    || this.delete_confirm.is_some()
                    || this.recycle_dialog.is_some()
                {
                    return;
                }
                let now = Instant::now();
                let double_click = this.last_click.as_ref().is_some_and(|(path, at)| {
                    path == &click_path && now.duration_since(*at) <= Duration::from_millis(500)
                });
                if double_click && !event.modifiers().control {
                    this.last_click = None;
                    this.context_menu_open = false;
                    this.open_desktop_entry(&click_path, cx);
                } else {
                    this.last_click = Some((click_path.clone(), now));
                    cx.notify();
                }
            },
        );
        let down_path = entry.path.clone();
        let down = cx.listener(
            move |this: &mut Self,
                  event: &MouseDownEvent,
                  _: &mut Window,
                  cx: &mut Context<Self>| {
                if this.renaming.is_some()
                    || this.delete_confirm.is_some()
                    || this.recycle_dialog.is_some()
                {
                    return;
                }
                let px_ = event.position.x.as_f32();
                let py_ = event.position.y.as_f32();
                let was_selected = this.selected_desktop.iter().any(|p| p == &down_path);
                if event.modifiers.control {
                    if was_selected {
                        this.selected_desktop.retain(|p| p != &down_path);
                    } else {
                        this.selected_desktop.push(down_path.clone());
                    }
                } else if !was_selected {
                    this.selected_desktop = vec![down_path.clone()];
                }
                if !is_virtual_desktop_path(&down_path)
                    && this.selected_desktop.iter().any(|p| p == &down_path)
                {
                    let cells: HashMap<PathBuf, (usize, usize)> = this
                        .icon_layout()
                        .into_iter()
                        .map(|(_, path, _, _, col, row)| (path, (col, row)))
                        .collect();
                    // Multi-selection drags only move real filesystem entries;
                    // shell namespace icons stay in their default grid cells.
                    let paths: Vec<PathBuf> = this
                        .selected_desktop
                        .iter()
                        .filter(|path| !is_virtual_desktop_path(path))
                        .cloned()
                        .collect();
                    let start_cells = paths
                        .iter()
                        .filter_map(|path| cells.get(path).map(|cell| (path.clone(), *cell)))
                        .collect();
                    this.icon_drag = Some(IconDragState {
                        path: down_path.clone(),
                        paths,
                        start_cells,
                        grab_dx: px_ - x,
                        grab_dy: py_ - y,
                        start_x: px_,
                        start_y: py_,
                        start_left_x: x,
                        start_left_y: y,
                        cur_x: x,
                        cur_y: y,
                        moved: false,
                    });
                } else if is_virtual_desktop_path(&down_path) {
                    // Virtual icons can be selected/opened but not dragged like
                    // Windows' default desktop icon settings.
                    this.icon_drag = None;
                }
                this.marquee = None;
                this.context_menu_open = false;
                cx.notify();
            },
        );
        let right_path = entry.path.clone();
        let right_is_dir = entry.is_dir;
        let right_down = cx.listener(
            move |this: &mut Self,
                  event: &MouseDownEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                if this.renaming.is_some()
                    || this.delete_confirm.is_some()
                    || this.recycle_dialog.is_some()
                {
                    return;
                }
                if !this.selected_desktop.iter().any(|p| p == &right_path) {
                    this.selected_desktop = vec![right_path.clone()];
                }
                let (screen_x, screen_y) = this
                    .screen_point_from_client(event.position.x.as_f32(), event.position.y.as_f32());
                let multi_paths: Option<Vec<PathBuf>> = if this.selected_desktop.len() > 1
                    && this
                        .selected_desktop
                        .iter()
                        .all(|path| !is_virtual_desktop_path(path))
                {
                    Some(this.selected_desktop.clone())
                } else {
                    None
                };
                let target = if let Some(paths) = multi_paths {
                    let all_dirs = paths.iter().all(|path| path.is_dir());
                    win_sysinfo::desktop_menu::DesktopMenuTarget::Multi { paths, all_dirs }
                } else {
                    match virtual_desktop_kind(&right_path) {
                        Some(VirtualDesktopKind::RecycleBin) => {
                            let empty = win_fs::recycle_bin_is_empty();
                            this.recycle_icon_empty = Some(empty);
                            win_sysinfo::desktop_menu::DesktopMenuTarget::RecycleBin {
                                path: right_path.clone(),
                                empty,
                            }
                        }
                        Some(VirtualDesktopKind::ThisPc) => {
                            win_sysinfo::desktop_menu::DesktopMenuTarget::ThisPc {
                                path: right_path.clone(),
                            }
                        }
                        Some(VirtualDesktopKind::Other) => {
                            win_sysinfo::desktop_menu::DesktopMenuTarget::Other {
                                path: right_path.clone(),
                            }
                        }
                        None => {
                            let pinned = win_fs::load_quick_pins()
                                .iter()
                                .any(|pin| pin == &right_path);
                            win_sysinfo::desktop_menu::DesktopMenuTarget::Entry {
                                path: right_path.clone(),
                                is_dir: right_is_dir,
                                pinned_quick: pinned,
                            }
                        }
                    }
                };
                this.marquee = None;
                this.icon_drag = None;
                desktop_log(&format!("menu=icon path={}", right_path.display()));
                this.show_native_desktop_menu(target, screen_x, screen_y, window, cx);
                cx.notify();
            },
        );
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        entry.path.hash(&mut hasher);
        entry.name.hash(&mut hasher);
        let icon_id = hasher.finish();
        let (cell_w, cell_h, _) = self.icon_metrics();
        let cell = div()
            .id(("desktop-icon", icon_id))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(cell_w))
            .h(px(cell_h))
            .flex()
            .flex_col()
            .items_center()
            .justify_start()
            .gap(px(5.))
            .p(px(4.))
            .rounded(px(5.))
            .border_1()
            .border_color(if selected {
                themed_rgba(0x7ab8ff99)
            } else {
                themed_rgba(0x00000000)
            })
            .when(selected, |d| d.bg(themed_rgba(0x5aa7ff33)))
            .when(!dragging, |d| {
                d.cursor_pointer().hover(|s| s.bg(themed_rgba(0xffffff12)))
            })
            .when(dragging, |d| d.bg(themed_rgba(0x5aa7ff44)).occlude())
            .on_click(click)
            .on_mouse_down(MouseButton::Left, down)
            .on_mouse_down(MouseButton::Right, right_down)
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.handle_pointer_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_pointer_action(cx);
                }),
            )
            .child(icon);
        let label: AnyElement = if renaming {
            if let Some(rename) = self.renaming.as_ref() {
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div().relative().w_full().h(px(24.)).child(
                            div()
                                .absolute()
                                .left(px(-28.))
                                .top(px(0.))
                                .w(px(132.))
                                .h(px(24.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .bg(themed_rgb(0x1c2129))
                                .border_1()
                                .border_color(themed_rgba(0x7ab8ffcc))
                                .child(
                                    Input::new(&rename.input)
                                        .small()
                                        .appearance(false)
                                        .bordered(false)
                                        .focus_bordered(false)
                                        .w_full()
                                        .aria_label(win_locale::tr("重命名")),
                                ),
                        ),
                    )
                    .into_any_element()
            } else {
                div().into_any_element()
            }
        } else {
            div()
                .relative()
                .w_full()
                .h(px(30.))
                .child(
                    div()
                        .absolute()
                        .left(px(1.))
                        .top(px(1.))
                        .w_full()
                        .child(desktop_label(&name, themed_rgba(0x000000d9))),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .child(desktop_label(&name, themed_rgb(0xffffff))),
                )
                .into_any_element()
        };
        cell.child(label).into_any_element()
    }

    fn open_desktop_entry(&mut self, path: &Path, cx: &mut Context<Self>) {
        let entry = self
            .desktop_entries
            .iter()
            .find(|entry| entry.path == path)
            .cloned();
        let label = entry
            .as_ref()
            .map(|entry| display_name(&entry.name))
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        if self.dry_run_open {
            self.set_status(win_locale::tr_format!("已打开（演练）：{label}"));
            desktop_log(&format!("action=open label={label} dry_run=true"));
            cx.notify();
            return;
        }
        desktop_log(&format!("action=open label={label} dry_run=false"));
        self.set_status(win_locale::tr_format!("正在打开：{label}"));
        cx.notify();
        let launch_path = path.to_path_buf();
        let virtual_kind = virtual_desktop_kind(path);
        cx.spawn(async move |this, cx| {
            // Fast WinShell-owned destinations launch directly; everything
            // else goes through ShellExecuteExW on a detached OS thread so a
            // slow UWP handler can never occupy the GPUI background executor.
            match virtual_kind {
                Some(VirtualDesktopKind::ThisPc) => {
                    let _ = spawn_win_files_flag("--this-pc");
                }
                Some(VirtualDesktopKind::RecycleBin) => {
                    let _ = spawn_win_files_flag("--recycle-bin");
                }
                Some(VirtualDesktopKind::Other) | None => {
                    let log_label = label.clone();
                    std::thread::spawn(move || {
                        if let Err(code) = win_sysinfo::open_path(&launch_path) {
                            desktop_log(&format!(
                                "action=open label={log_label} ok=false err={code}"
                            ));
                        }
                    });
                }
            }
            cx.background_spawn(async move {
                std::thread::sleep(Duration::from_millis(200));
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.set_status(win_locale::tr_format!("已发起打开：{label}"));
                cx.notify();
            });
        })
        .detach();
    }

    fn show_desktop_properties(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        let label = self
            .desktop_entries
            .iter()
            .find(|entry| entry.path == path)
            .map(|entry| display_name(&entry.name))
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        desktop_log(&format!(
            "action=properties label={label} path={}",
            path.display()
        ));
        self.set_status(win_locale::tr_format!("正在打开属性：{label}"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let kind = virtual_desktop_kind(&path);
            let result = cx
                .background_spawn(async move {
                    if matches!(kind, Some(VirtualDesktopKind::RecycleBin)) {
                        // ShellExecuteEx "properties" is a no-op for the Recycle
                        // Bin parsing name on some builds; SHObjectProperties is
                        // the documented Shell API and shows the real sheet.
                        win_sysinfo::show_shell_object_properties(&target.to_string_lossy())
                    } else {
                        win_sysinfo::show_properties(&target)
                    }
                })
                .await;
            let message = match result {
                Ok(()) => win_locale::tr_format!("已打开属性：{label}"),
                Err(code) => win_locale::tr_format!("属性打开失败（错误 {code}）：{label}"),
            };
            desktop_log(&format!(
                "action=properties-done label={label} ok={}",
                result.is_ok()
            ));
            let _ = this.update(cx, |this, cx| {
                this.set_status(message);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_recycle_confirm_window(&self, cx: &mut Context<Self>) {
        let (dialog_w, dialog_h) = (420.0_f32, 228.0_f32);
        let (left, top, width, height) =
            win_sysinfo::shell_windows::centered_window_bounds_logical(dialog_w, dialog_h);
        let bounds = Bounds {
            origin: point(px(left), px(top)),
            size: size(px(width), px(height)),
        };
        let desktop = cx.entity().downgrade();
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_background: WindowBackgroundAppearance::Opaque,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                is_movable: false,
                titlebar: None,
                focus: true,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                window.set_window_title("WinShellRecycleConfirm");
                cx.new(|cx| RecycleConfirmApp::new(desktop.clone(), window, cx))
            },
        )
        .detach_and_log_err(cx);
    }

    fn empty_recycle_bin(&mut self, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        if self.recycle_dialog.is_some() {
            // The topmost themed confirmation or the empty operation is
            // already in progress; ignore duplicate invocations so we never
            // stack dialogs on top of each other.
            return;
        }
        let empty = win_fs::recycle_bin_is_empty();
        self.recycle_icon_empty = Some(empty);
        if empty {
            self.set_status(win_locale::tr("回收站已为空"));
            desktop_log("action=empty-recycle-bin skipped reason=empty");
            cx.notify();
            return;
        }
        self.recycle_dialog = Some(RecycleDialogState::Confirm);
        desktop_log("action=empty-recycle-bin confirm-shown themed=popup");
        self.open_recycle_confirm_window(cx);
        cx.notify();
    }

    fn cancel_empty_recycle_bin(&mut self, cx: &mut Context<Self>) {
        if matches!(self.recycle_dialog, Some(RecycleDialogState::Confirm)) {
            self.recycle_dialog = None;
            desktop_log("action=empty-recycle-bin canceled");
            cx.notify();
        }
    }

    fn begin_empty_recycle_bin(
        &mut self,
        progress: Arc<win_fs::RecycleProgress>,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.recycle_dialog, Some(RecycleDialogState::Confirm)) {
            return;
        }
        self.recycle_dialog = Some(RecycleDialogState::Running(progress));
        desktop_log("action=empty-recycle-bin started");
        cx.notify();
    }

    fn finish_empty_recycle_bin(&mut self, message: String, cx: &mut Context<Self>) {
        self.recycle_dialog = None;
        self.icon_cache.borrow_mut().clear();
        let empty = win_fs::recycle_bin_is_empty();
        self.recycle_icon_empty = Some(empty);
        desktop_log(&format!(
            "recycle-state empty={empty} after=empty-recycle-bin"
        ));
        self.refresh_desktop();
        self.set_status(message);
        cx.notify();
    }

    fn begin_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self
            .desktop_entries
            .iter()
            .find(|e| e.path == path)
            .cloned()
        else {
            return;
        };
        if is_virtual_desktop_path(&entry.path) {
            self.set_status(win_locale::tr("系统图标不支持重命名"));
            cx.notify();
            return;
        }
        self.context_menu_open = false;
        self.marquee = None;
        self.icon_drag = None;
        self.last_click = None;
        let input = cx.new(|cx| InputState::new(window, cx));
        let initial = entry.name.clone();
        input.update(cx, |state, cx| {
            state.set_value(initial.clone(), window, cx);
        });
        let sub = cx.subscribe(&input, |this, _input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.commit_rename(cx);
            }
        });
        self._rename_sub = Some(sub);
        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.renaming = Some(RenameState {
            path: entry.path,
            input,
        });
        desktop_log(&format!("action=rename-start name={}", entry.name));
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.renaming.take() else {
            return;
        };
        self._rename_sub = None;
        let new_name = state.input.read(cx).value().trim().to_string();
        let old_name = state
            .path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if new_name.is_empty() || new_name == old_name {
            cx.notify();
            return;
        }
        match win_fs::rename_entry(&state.path, &new_name) {
            Ok(new_path) => {
                let final_name = new_path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or(new_name);
                self.layout.rename(&old_name, final_name.clone());
                self.persist_layout();
                self.desktop_entries = load_desktop_entries();
                self.selected_desktop = vec![new_path];
                self.set_status(win_locale::tr_format!("已重命名为：{final_name}"));
                desktop_log(&format!(
                    "action=rename old={old_name} new={final_name} ok=true"
                ));
            }
            Err(code) => {
                self.set_status(win_locale::tr_format!(
                    "重命名失败（错误 {code}）：{new_name}"
                ));
                desktop_log(&format!(
                    "action=rename old={old_name} new={new_name} ok=false err={code}"
                ));
            }
        }
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            self._rename_sub = None;
            desktop_log("action=rename-cancel");
            cx.notify();
        }
    }

    fn rename_input_contains(&self, x: f32, y: f32) -> bool {
        let Some(rename) = self.renaming.as_ref() else {
            return false;
        };
        self.icon_layout()
            .into_iter()
            .any(|(_, path, ix, iy, _, _)| {
                path == rename.path
                    && x >= ix - 24.0
                    && x <= ix + 108.0
                    && y >= iy + 55.0
                    && y <= iy + 85.0
            })
    }

    fn request_delete(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.request_delete_many(vec![path], cx);
    }

    fn request_delete_many(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| !is_virtual_desktop_path(path))
            .collect();
        if paths.is_empty() {
            self.set_status(win_locale::tr("系统图标不支持删除"));
            cx.notify();
            return;
        }
        desktop_log(&format!(
            "action=delete-confirm count={} first={}",
            paths.len(),
            paths[0].display()
        ));
        self.delete_confirm = Some(paths);
        cx.notify();
    }

    fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(paths) = self.delete_confirm.take() else {
            return;
        };
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| !is_virtual_desktop_path(path))
            .collect();
        if paths.is_empty() {
            self.set_status(win_locale::tr("系统图标不支持删除"));
            cx.notify();
            return;
        }
        let first_name = paths[0]
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let count = paths.len();
        self.set_status(if count == 1 {
            win_locale::tr_format!("正在移到回收站：{first_name}")
        } else {
            win_locale::tr_format!("正在将 {count} 个项目移到回收站…")
        });
        cx.notify();
        let targets = paths.clone();
        let log_name = first_name.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let mut failures = Vec::new();
                    for target in &targets {
                        if let Err(code) = win_fs::delete_to_recycle_bin(target) {
                            failures.push((target.clone(), code));
                        }
                    }
                    failures
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let display = display_name(&log_name);
                if result.is_empty() {
                    for target in &paths {
                        if let Some(name) = target.file_name() {
                            this.layout.remove(name.to_string_lossy().as_ref());
                        }
                    }
                    this.persist_layout();
                    this.desktop_entries = load_desktop_entries();
                    this.selected_desktop
                        .retain(|selected| !paths.iter().any(|path| path == selected));
                    this.set_status(if count == 1 {
                        win_locale::tr_format!("已移到回收站：{display}")
                    } else {
                        win_locale::tr_format!("已将 {count} 个项目移到回收站")
                    });
                    desktop_log(&format!(
                        "action=delete count={count} name={log_name} ok=true"
                    ));
                } else {
                    let code = result[0].1;
                    this.set_status(if count == 1 {
                        win_locale::tr_format!("删除失败（错误 {code}）：{display}")
                    } else {
                        win_locale::tr_format!("有 {} 个项目删除失败（错误 {code}）", result.len())
                    });
                    this.refresh_desktop();
                    desktop_log(&format!(
                        "action=delete count={count} name={log_name} ok=false failed={} err={code}",
                        result.len()
                    ));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_new_folder(&mut self, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        let dirs = library::desktop_dirs();
        let Some(dir) = dirs
            .iter()
            .find(|dir| dir.is_dir())
            .cloned()
            .or_else(|| dirs.into_iter().next())
        else {
            self.set_status(win_locale::tr("无法定位桌面目录"));
            cx.notify();
            return;
        };
        let existing: Vec<String> = self
            .desktop_entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        let name = new_folder_name(&existing);
        match win_fs::create_folder(&dir, &name) {
            Ok(path) => {
                self.refresh_desktop();
                self.selected_desktop = vec![path];
                self.set_status(win_locale::tr_format!("已新建文件夹：{name}"));
                desktop_log(&format!("action=new-folder name={name} ok=true"));
            }
            Err(code) => {
                self.set_status(win_locale::tr_format!("新建文件夹失败（错误 {code}）"));
                desktop_log(&format!(
                    "action=new-folder name={name} ok=false err={code}"
                ));
            }
        }
        cx.notify();
    }

    fn create_new_text_document(&mut self, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        let dirs = library::desktop_dirs();
        let Some(dir) = dirs
            .iter()
            .find(|dir| dir.is_dir())
            .cloned()
            .or_else(|| dirs.into_iter().next())
        else {
            self.set_status(win_locale::tr("无法定位桌面目录"));
            cx.notify();
            return;
        };
        match win_fs::create_text_document(&dir) {
            Ok(path) => {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.refresh_desktop();
                self.selected_desktop = vec![path];
                self.set_status(win_locale::tr_format!("已新建文本文档：{name}"));
                desktop_log(&format!("action=new-text-document name={name} ok=true"));
            }
            Err(code) => {
                self.set_status(win_locale::tr_format!("新建文本文档失败（错误 {code}）"));
                desktop_log(&format!("action=new-text-document ok=false err={code}"));
            }
        }
        cx.notify();
    }

    fn create_new_shortcut(&mut self, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        let dirs = library::desktop_dirs();
        let Some(dir) = dirs
            .iter()
            .find(|dir| dir.is_dir())
            .cloned()
            .or_else(|| dirs.into_iter().next())
        else {
            self.set_status(win_locale::tr("无法定位桌面目录"));
            cx.notify();
            return;
        };
        if self.dry_run_open {
            self.set_status(win_locale::tr("已打开（演练）：新建快捷方式"));
            desktop_log(&format!(
                "action=new-shortcut dry_run=true dir={}",
                dir.display()
            ));
            cx.notify();
            return;
        }
        desktop_log(&format!(
            "action=new-shortcut dry_run=false dir={}",
            dir.display()
        ));
        self.set_status(win_locale::tr("正在打开新建快捷方式向导…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    hidden_command("rundll32.exe")
                        .arg("appwiz.cpl,NewLinkHere")
                        .arg(&dir)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map(|_| ())
                        .map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
                })
                .await;
            let message = match result {
                Ok(()) => win_locale::tr("已打开新建快捷方式向导").to_string(),
                Err(code) => win_locale::tr_format!("新建快捷方式向导打开失败（错误 {code}）"),
            };
            let _ = this.update(cx, |this, cx| {
                this.set_status(message);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_quick_access_pin(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        let mut pins = win_fs::load_quick_pins();
        let already = pins.iter().any(|pin| pin == &path);
        if already {
            pins.retain(|pin| pin != &path);
        } else {
            pins.push(path.clone());
        }
        match win_fs::save_quick_pins(&pins) {
            Ok(()) => {
                let label = path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.to_string_lossy().to_string());
                if already {
                    self.set_status(win_locale::tr_format!("已从快速访问取消固定：{label}"));
                    desktop_log(&format!(
                        "action=unpin-quick-access name={label} ok=true pins={}",
                        pins.len()
                    ));
                } else {
                    self.set_status(win_locale::tr_format!("已固定到快速访问：{label}"));
                    desktop_log(&format!(
                        "action=pin-quick-access name={label} ok=true pins={}",
                        pins.len()
                    ));
                }
            }
            Err(code) => {
                self.set_status(win_locale::tr_format!("更新快速访问失败（错误 {code}）"));
                desktop_log(&format!("action=pin-quick-access ok=false err={code}"));
            }
        }
        cx.notify();
    }

    fn open_uri(&mut self, uri: &'static str, label: &'static str, cx: &mut Context<Self>) {
        self.context_menu_open = false;
        if self.dry_run_open {
            self.set_status(win_locale::tr_format!("已打开（演练）：{label}（{uri}）"));
            desktop_log(&format!(
                "action=settings label={label} dry_run=true uri={uri}"
            ));
            cx.notify();
            return;
        }
        self.set_status(win_locale::tr_format!("正在打开：{label}"));
        desktop_log(&format!(
            "action=settings label={label} dry_run=false uri={uri}"
        ));
        cx.notify();
        // `ms-settings:` is served by WinShell Settings (never ShellExecuteEx
        // UWP activation, which blocks ~45 s and times out without Explorer).
        // open_settings_uri only spawns the settings process and returns at
        // once, so no GPUI background executor thread is tied up.
        let result = win_sysinfo::settings_launcher::open_settings_uri(uri);
        let message = match result {
            Ok(()) => win_locale::tr_format!("已打开：{label}"),
            Err(code) => win_locale::tr_format!("打开失败（错误 {code}）：{label}"),
        };
        self.set_status(message);
        desktop_log(&format!(
            "action=settings label={label} result={result:?} uri={uri}"
        ));
        cx.notify();
    }

    fn finish_pointer_action(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.icon_drag.take() {
            if drag.moved {
                let pointer_x = drag.cur_x + drag.grab_dx;
                let pointer_y = drag.cur_y + drag.grab_dy;
                let dropped_on_recycle = self
                    .recycle_bin_icon_bounds()
                    .is_some_and(|bounds| Self::point_in_bounds(pointer_x, pointer_y, bounds));
                if dropped_on_recycle {
                    let paths: Vec<PathBuf> = drag
                        .paths
                        .iter()
                        .filter(|path| !is_virtual_desktop_path(path))
                        .cloned()
                        .collect();
                    self.suppress_click_until = Some(Instant::now() + Duration::from_millis(250));
                    desktop_log(&format!(
                        "action=drop-recycle-target source=desktop-icon count={} x={pointer_x:.1} y={pointer_y:.1}",
                        paths.len()
                    ));
                    self.delete_paths_to_recycle_bin(&paths, "desktop-icon", cx);
                    cx.notify();
                    return;
                }
                let rows = self.rows_per_col();
                let (cell_w, cell_h, _) = self.icon_metrics();
                let (ox, oy) = self.icon_origin();
                let target =
                    cell_at_point(drag.cur_x, drag.cur_y, ox, oy, cell_w, cell_h, 4.0, rows);
                let primary_start = drag
                    .start_cells
                    .iter()
                    .find(|(path, _)| path == &drag.path)
                    .map(|(_, cell)| *cell)
                    .unwrap_or(target);
                let dcol = target.0 as isize - primary_start.0 as isize;
                let drow = target.1 as isize - primary_start.1 as isize;
                let dragged: HashSet<&PathBuf> = drag.paths.iter().collect();
                let mut occupied = HashSet::new();
                for (_, path, _, _, col, row) in self.icon_layout() {
                    if !dragged.contains(&path) {
                        occupied.insert((col, row));
                    }
                }
                let mut moved_names = Vec::new();
                for (path, (col, row)) in &drag.start_cells {
                    if is_virtual_desktop_path(path) {
                        continue;
                    }
                    let desired_col =
                        ((*col as isize + dcol).max(0) as usize).min(MAX_LAYOUT_COLS - 1);
                    let desired_row = ((*row as isize + drow).max(0) as usize).min(500);
                    let cell = nearest_free_cell((desired_col, desired_row), &occupied, rows);
                    occupied.insert(cell);
                    if let Some(entry) = self
                        .desktop_entries
                        .iter()
                        .find(|entry| &entry.path == path)
                    {
                        let name = entry.name.clone();
                        self.layout.set(name.clone(), cell);
                        moved_names.push(name.clone());
                        desktop_log(&format!(
                            "action=move name={name} col={} row={}",
                            cell.0, cell.1
                        ));
                    }
                }
                if !moved_names.is_empty() {
                    self.persist_layout();
                    let label = if moved_names.len() == 1 {
                        display_name(&moved_names[0])
                    } else {
                        win_locale::tr_format!("{} 个项目", moved_names.len())
                    };
                    self.set_status(win_locale::tr_format!("已移动：{label}"));
                }
                self.suppress_click_until = Some(Instant::now() + Duration::from_millis(250));
            }
            cx.notify();
            return;
        }
        if let Some(marquee) = self.marquee.take() {
            let dx = (marquee.cur_x - marquee.start_x).abs();
            let dy = (marquee.cur_y - marquee.start_y).abs();
            if dx < 4.0 && dy < 4.0 {
                self.selected_desktop = marquee.ctrl_base;
                cx.notify();
                return;
            }
            let left = marquee.start_x.min(marquee.cur_x);
            let top = marquee.start_y.min(marquee.cur_y);
            let (cell_w, cell_h, _) = self.icon_metrics();
            let mut selected = marquee.ctrl_base;
            for (_, path, x, y, _, _) in self.icon_layout() {
                if rects_intersect(x, y, cell_w, cell_h, left, top, dx, dy)
                    && !selected.contains(&path)
                {
                    selected.push(path);
                }
            }
            let names: Vec<String> = selected
                .iter()
                .map(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
                .collect();
            desktop_log(&format!(
                "selection=marquee count={} names={}",
                selected.len(),
                names.join(";")
            ));
            self.selected_desktop = selected;
            cx.notify();
        }
    }

    fn handle_root_left_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.delete_confirm.is_some() || self.recycle_dialog.is_some() {
            return;
        }
        let px_ = event.position.x.as_f32();
        let py_ = event.position.y.as_f32();
        if self.renaming.is_some() {
            if self.rename_input_contains(px_, py_) {
                return;
            }
            self.commit_rename(cx);
            return;
        }
        if self.icon_at_point(px_, py_).is_some() {
            self.context_menu_open = false;
            cx.notify();
            return;
        }
        if self.context_menu_open {
            self.context_menu_open = false;
            cx.notify();
            return;
        }
        let ctrl = event.modifiers.control;
        let base = if ctrl {
            self.selected_desktop.clone()
        } else {
            Vec::new()
        };
        if !ctrl {
            self.selected_desktop.clear();
        }
        self.last_click = None;
        self.marquee = Some(MarqueeState {
            start_x: px_,
            start_y: py_,
            cur_x: px_,
            cur_y: py_,
            ctrl_base: base,
        });
        cx.notify();
    }

    fn screen_point_from_client(&self, x: f32, y: f32) -> (i32, i32) {
        (
            self.physical_screen.left + (x * self.scale).round() as i32,
            self.physical_screen.top + (y * self.scale).round() as i32,
        )
    }

    fn desktop_sort_choice(&self) -> win_sysinfo::desktop_menu::DesktopSortChoice {
        use win_sysinfo::desktop_menu::DesktopSortChoice as Choice;
        match self.desktop_sort {
            DesktopSortMode::Name => Choice::Name,
            DesktopSortMode::Size => Choice::Size,
            DesktopSortMode::Type => Choice::Type,
            DesktopSortMode::Date => Choice::Date,
        }
    }

    fn show_native_desktop_menu(
        &mut self,
        target: win_sysinfo::desktop_menu::DesktopMenuTarget,
        screen_x: i32,
        screen_y: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu_open = true;
        self.context_menu_gen = self.context_menu_gen.wrapping_add(1);
        let generation = self.context_menu_gen;
        let sort_choice = self.desktop_sort_choice();
        // Use the real Windows Shell context menu by default on every build:
        // desktop background gets the full desktop menu, while entries (real
        // or namespace items like Recycle Bin/This PC) and multi-selections use
        // the complete Shell item menu with registered extensions and "打开方式".
        let native_paths: Option<Vec<PathBuf>> = match &target {
            win_sysinfo::desktop_menu::DesktopMenuTarget::Background => None,
            win_sysinfo::desktop_menu::DesktopMenuTarget::Entry { path, .. }
            | win_sysinfo::desktop_menu::DesktopMenuTarget::RecycleBin { path, .. }
            | win_sysinfo::desktop_menu::DesktopMenuTarget::ThisPc { path }
            | win_sysinfo::desktop_menu::DesktopMenuTarget::Other { path } => {
                Some(vec![path.clone()])
            }
            win_sysinfo::desktop_menu::DesktopMenuTarget::Multi { paths, .. } => {
                Some(paths.clone())
            }
        };
        let target_for_task = target.clone();
        let menu_state = self.desktop_background_menu_state();
        let task = cx.spawn_in(window, async move |this, cx| {
            let (custom_action, shell_action, native_shown) = cx
                .background_spawn(async move {
                    let native_result: Result<Option<win_fs::ShellBackgroundAction>, u32> =
                        match &native_paths {
                            Some(paths) => {
                                win_fs::show_shell_context_menu(paths, screen_x, screen_y)
                                    .map(|_| None)
                            }
                            None => win_fs::run_shell_background_context_menu_with_state(
                                screen_x, screen_y, menu_state,
                            ),
                        };
                    match native_result {
                        Ok(action) => (None, action, true),
                        Err(code) => {
                            desktop_log(&format!(
                                "native desktop menu failed err={code}, using custom fallback"
                            ));
                            (
                                win_sysinfo::desktop_menu::show_desktop_menu(
                                    screen_x,
                                    screen_y,
                                    &target_for_task,
                                    sort_choice,
                                ),
                                None,
                                false,
                            )
                        }
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.context_menu_gen != generation {
                    return;
                }
                this.context_menu_open = false;
                if native_shown {
                    if let Some(action) = shell_action {
                        this.apply_shell_background_action(action, cx);
                    } else {
                        // Native verbs may have created, renamed or deleted items.
                        this.refresh_desktop();
                    }
                } else if let Some(action) = custom_action {
                    this.apply_desktop_menu_action(action, screen_x, screen_y, window, cx);
                }
                cx.notify();
            });
        });
        task.detach();
    }

    fn desktop_background_menu_state(&self) -> win_fs::ShellBackgroundMenuState {
        win_fs::ShellBackgroundMenuState {
            view: Some(self.desktop_view_style.shell_view_style()),
            sort_key: self.desktop_sort.shell_sort_key(),
            sort_ascending: self.desktop_sort_ascending,
            auto_arrange: true,
            align_to_grid: true,
            // The desktop shell keeps its own deletion history; until it is
            // wired to the background undo command, keep the private Shell
            // view's no-op "撤消 删除" disabled instead of clickable.
            can_undo_delete: false,
            undo_label: None,
        }
    }

    fn apply_shell_background_action(
        &mut self,
        action: win_fs::ShellBackgroundAction,
        cx: &mut Context<Self>,
    ) {
        use win_fs::ShellBackgroundAction as Action;
        use win_fs::ShellSortKey as Key;
        match action {
            Action::Refresh => {
                self.refresh_desktop();
                self.set_status(win_locale::tr("已刷新桌面"));
                desktop_log("action=refresh ok=true");
            }
            Action::Paste => self.paste_into_desktop(cx),
            Action::UndoDelete => {
                self.set_status(win_locale::tr("桌面没有可撤销的删除操作"));
            }
            Action::Properties | Action::CustomizeFolder | Action::ShareWith => {
                // Folder-route-only host actions; the desktop background menu
                // does not reroute these raw entries.
                self.set_status(win_locale::tr("桌面背景不支持此操作"));
            }
            Action::DisplaySettings => {
                self.open_uri("ms-settings:display", win_locale::tr("显示设置"), cx);
            }
            Action::Personalize => {
                self.open_uri("ms-settings:personalization", win_locale::tr("个性化"), cx);
            }
            Action::View(style) => {
                let style = match style {
                    win_fs::ShellViewStyle::ExtraLarge => DesktopIconStyle::ExtraLarge,
                    win_fs::ShellViewStyle::Large => DesktopIconStyle::Large,
                    win_fs::ShellViewStyle::Medium => DesktopIconStyle::Medium,
                    win_fs::ShellViewStyle::Small => DesktopIconStyle::Small,
                    // List/details/tiles are pruned from the desktop menu;
                    // map unexpected selections to the default medium grid.
                    _ => DesktopIconStyle::Medium,
                };
                self.set_desktop_icon_style(style, cx);
            }
            Action::AutoArrange | Action::AlignToGrid => {
                let align_only = matches!(action, Action::AlignToGrid);
                let mode = self.desktop_sort;
                let ascending = self.desktop_sort_ascending;
                self.apply_desktop_sort_with_direction(mode, ascending, true, cx);
                self.set_status(if align_only {
                    win_locale::tr("已将图标对齐到网格")
                } else {
                    win_locale::tr("已自动排列图标")
                });
            }
            Action::Sort { key, ascending } => {
                let mode = match key {
                    Some(Key::Name) => DesktopSortMode::Name,
                    Some(Key::Size) => DesktopSortMode::Size,
                    Some(Key::Type) => DesktopSortMode::Type,
                    Some(Key::Modified) => DesktopSortMode::Date,
                    None => self.desktop_sort,
                };
                let ascending = match (key, ascending) {
                    (Some(_), Some(value)) | (None, Some(value)) => value,
                    (Some(_), None) => true,
                    (None, None) => self.desktop_sort_ascending,
                };
                self.apply_desktop_sort_with_direction(mode, ascending, true, cx);
            }
        }
        cx.notify();
    }

    /// Host-side Paste for the desktop background menu. The Explorer view menu
    /// is built for a private `IShellView`, so WinShell copies/moves the
    /// clipboard's `CF_HDROP` entries into the user's Desktop itself.
    fn paste_into_desktop(&mut self, cx: &mut Context<Self>) {
        let Ok(Some((paths, cut))) = win_fs::read_file_clipboard() else {
            self.set_status(win_locale::tr("剪贴板中没有可粘贴的文件"));
            cx.notify();
            return;
        };
        let Some(dest) = library::desktop_dirs()
            .into_iter()
            .rev()
            .find(|dir| dir.is_dir())
        else {
            self.set_status(win_locale::tr("找不到桌面文件夹"));
            cx.notify();
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let mut done = 0usize;
                    for src in &paths {
                        let Some(name) = src.file_name() else {
                            continue;
                        };
                        let target = unique_destination(&dest, name);
                        let exact = target == dest.join(name);
                        if cut && exact {
                            win_fs::move_entry(src, &dest)?;
                        } else {
                            win_fs::copy_entry_to(src, &target)?;
                            if cut {
                                win_fs::delete_path_permanently(src)?;
                            }
                        }
                        done += 1;
                    }
                    if cut && done == paths.len() {
                        let _ = win_fs::clear_file_clipboard();
                    }
                    Ok::<usize, u32>(done)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(count) => {
                        this.refresh_desktop();
                        this.set_status(win_locale::tr_format!("已粘贴 {count} 个项目"));
                    }
                    Err(code) => {
                        this.refresh_desktop();
                        this.set_status(win_locale::tr_format!(
                            "粘贴失败：{}",
                            win_fs::describe_error(code)
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the real Shell `IContextMenu` for a background or multi-selection
    /// ("显示更多选项" on Windows 11, or the full menu directly on Windows 10).
    fn show_shell_desktop_menu(
        &mut self,
        paths: Option<Vec<PathBuf>>,
        screen_x: i32,
        screen_y: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu_open = true;
        self.context_menu_gen = self.context_menu_gen.wrapping_add(1);
        let generation = self.context_menu_gen;
        let path_count = paths.as_ref().map(|paths| paths.len()).unwrap_or(0);
        let menu_state = self.desktop_background_menu_state();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result: Result<Option<win_fs::ShellBackgroundAction>, u32> = cx
                .background_spawn(async move {
                    match paths {
                        Some(paths) => win_fs::show_shell_context_menu(&paths, screen_x, screen_y)
                            .map(|_| None),
                        None => win_fs::run_shell_background_context_menu_with_state(
                            screen_x, screen_y, menu_state,
                        ),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, _window, cx| {
                if this.context_menu_gen != generation {
                    return;
                }
                this.context_menu_open = false;
                match result {
                    Ok(Some(action)) => {
                        this.apply_shell_background_action(action, cx);
                    }
                    Ok(None) => {
                        desktop_log(&format!("show-shell menu paths={path_count} ok=true"));
                        if path_count == 0 {
                            this.refresh_desktop();
                        }
                    }
                    Err(code) => {
                        desktop_log(&format!(
                            "show-shell menu paths={path_count} ok=false err={code}"
                        ));
                        this.set_status(win_locale::tr_format!(
                            "无法打开系统右键菜单（错误 {code}）"
                        ));
                    }
                }
                cx.notify();
            });
        });
        task.detach();
    }

    fn apply_desktop_menu_action(
        &mut self,
        action: win_sysinfo::desktop_menu::DesktopMenuAction,
        screen_x: i32,
        screen_y: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use win_sysinfo::desktop_menu::{DesktopMenuAction as Action, DesktopSortChoice as Choice};
        match action {
            Action::Open(path) => self.open_desktop_entry(&path, cx),
            Action::ManageThisPc => {
                self.open_uri("compmgmt.msc", win_locale::tr("计算机管理"), cx);
            }
            Action::EmptyRecycleBin => self.empty_recycle_bin(cx),
            Action::Rename(path) => self.begin_rename(path, window, cx),
            Action::Delete(path) => self.request_delete(path, cx),
            Action::ToggleQuickAccess(path) => self.toggle_quick_access_pin(path, cx),
            Action::Properties(path) => self.show_desktop_properties(path, cx),
            Action::OpenMany(paths) => {
                let count = paths.len();
                for path in &paths {
                    if let Some(entry) = self
                        .desktop_entries
                        .iter()
                        .find(|entry| &entry.path == path)
                        .cloned()
                    {
                        let launch = entry.path.clone();
                        let label = display_name(&entry.name);
                        desktop_log(&format!("action=open-many label={label}"));
                        std::thread::spawn(move || {
                            let _ = win_sysinfo::open_path(&launch);
                        });
                    }
                }
                self.selected_desktop = paths;
                self.set_status(win_locale::tr_format!("已打开 {count} 个项目"));
            }
            Action::DeleteMany(paths) => self.request_delete_many(paths, cx),
            Action::PropertiesMany(paths) => {
                if paths.len() == 1 {
                    self.show_desktop_properties(paths[0].clone(), cx);
                } else {
                    let count = paths.len();
                    cx.spawn(async move |this, cx| {
                        let result = cx
                            .background_spawn(async move { win_fs::show_multi_properties(&paths) })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if let Err(code) = result {
                                this.set_status(win_locale::tr_format!(
                                    "无法打开 {count} 个项目的属性（错误 {code}）"
                                ));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            Action::ShowShellMenu(paths) => {
                self.show_shell_desktop_menu(Some(paths), screen_x, screen_y, window, cx);
            }
            Action::ShowShellBackgroundMenu => {
                self.show_shell_desktop_menu(None, screen_x, screen_y, window, cx);
            }
            Action::Refresh => {
                self.refresh_desktop();
                self.set_status(win_locale::tr("已刷新桌面"));
                desktop_log("action=refresh ok=true");
            }
            Action::NewFolder => self.create_new_folder(cx),
            Action::NewTextDocument => self.create_new_text_document(cx),
            Action::NewShortcut => self.create_new_shortcut(cx),
            Action::DisplaySettings => {
                self.open_uri("ms-settings:display", win_locale::tr("显示设置"), cx);
            }
            Action::Personalize => {
                self.open_uri("ms-settings:personalization", win_locale::tr("个性化"), cx);
            }
            Action::Sort(choice) => {
                let mode = match choice {
                    Choice::Name => DesktopSortMode::Name,
                    Choice::Size => DesktopSortMode::Size,
                    Choice::Type => DesktopSortMode::Type,
                    Choice::Date => DesktopSortMode::Date,
                };
                self.apply_desktop_sort(mode, true, cx);
            }
        }
    }

    fn handle_root_right_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delete_confirm.is_some() || self.renaming.is_some() || self.recycle_dialog.is_some()
        {
            return;
        }
        let px_ = event.position.x.as_f32();
        let py_ = event.position.y.as_f32();
        if self.icon_at_point(px_, py_).is_some() {
            return;
        }
        let (screen_x, screen_y) = self.screen_point_from_client(px_, py_);
        self.selected_desktop.clear();
        self.marquee = None;
        self.icon_drag = None;
        desktop_log("menu=background");
        self.show_native_desktop_menu(
            win_sysinfo::desktop_menu::DesktopMenuTarget::Background,
            screen_x,
            screen_y,
            window,
            cx,
        );
        cx.notify();
    }

    fn handle_pointer_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let px_ = event.position.x.as_f32();
        let py_ = event.position.y.as_f32();
        let mut changed = false;
        if let Some(drag) = &mut self.icon_drag {
            let dx = px_ - drag.start_x;
            let dy = py_ - drag.start_y;
            if !drag.moved && dx * dx + dy * dy > 16.0 {
                drag.moved = true;
            }
            if drag.moved {
                drag.cur_x = px_ - drag.grab_dx;
                drag.cur_y = py_ - drag.grab_dy;
                changed = true;
            }
        }
        if let Some(marquee) = &mut self.marquee {
            marquee.cur_x = px_;
            marquee.cur_y = py_;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn render_delete_confirm(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let paths = self.delete_confirm.as_ref()?.clone();
        let count = paths.len();
        let name = paths
            .first()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        let display = if count > 1 {
            win_locale::tr_format!("{} 等 {count} 个项目", display_name(&name))
        } else {
            format!("“{}”", display_name(&name))
        };
        let cancel = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.delete_confirm = None;
                cx.notify();
            },
        );
        let confirm = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.confirm_delete(cx);
            },
        );
        Some(
            div()
                .id("desktop-delete-overlay")
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(themed_rgba(0x00000099))
                .occlude()
                .child(
                    v_flex()
                        .w(px(360.))
                        .p(px(18.))
                        .gap(px(14.))
                        .rounded(px(10.))
                        .bg(themed_rgb(0x252c36))
                        .border_1()
                        .border_color(themed_rgba(0xffffff26))
                        .child(
                            div()
                                .text_size(px(14.))
                                .text_color(themed_rgb(0xffffff))
                                .child(win_locale::tr("删除文件")),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(themed_rgba(0xffffffcc))
                                .child(win_locale::tr_format!("确定要将{display}移到回收站吗？")),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    h_flex()
                                        .id("delete-cancel")
                                        .px(px(14.))
                                        .h(px(32.))
                                        .items_center()
                                        .rounded(px(6.))
                                        .bg(themed_rgba(0xffffff14))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(themed_rgba(0xffffff24)))
                                        .on_click(cancel)
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(themed_rgb(0xffffff))
                                                .child(win_locale::tr("取消")),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .id("delete-confirm")
                                        .px(px(14.))
                                        .h(px(32.))
                                        .items_center()
                                        .rounded(px(6.))
                                        .bg(themed_rgb(0xc64040))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(themed_rgb(0xd95252)))
                                        .on_click(confirm)
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(themed_rgb(0xffffff))
                                                .child(win_locale::tr("删除")),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// Topmost themed confirmation/progress window for emptying the Recycle Bin.
///
/// The desktop host window deliberately sits at the bottom of the Z-order, so
/// rendering confirmation in it would hide the prompt behind normal apps.
/// Windows 11's MessageBoxW ignores WinShell's explicit light/dark theme, so
/// this dedicated `WindowKind::PopUp` (WS_EX_TOPMOST) uses the active
/// `ShellPalette` directly and owns the progress phase as well.
struct RecycleConfirmApp {
    focus_handle: FocusHandle,
    desktop: WeakEntity<DesktopApp>,
    state: RecycleDialogState,
    empty: bool,
}

impl RecycleConfirmApp {
    fn new(desktop: WeakEntity<DesktopApp>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        Self {
            focus_handle,
            desktop,
            state: RecycleDialogState::Confirm,
            empty: win_fs::recycle_bin_is_empty(),
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.state, RecycleDialogState::Confirm) {
            let _ = self
                .desktop
                .update(cx, |desktop, cx| desktop.cancel_empty_recycle_bin(cx));
            window.remove_window();
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, RecycleDialogState::Confirm) || self.empty {
            return;
        }
        if win_fs::recycle_bin_is_empty() {
            self.empty = true;
            let _ = self.desktop.update(cx, |desktop, cx| {
                desktop.set_status(win_locale::tr("回收站已为空"));
                cx.notify();
            });
            cx.notify();
            return;
        }
        let progress = Arc::new(win_fs::RecycleProgress::new());
        progress.begin(0);
        self.state = RecycleDialogState::Running(progress.clone());
        let _ = self.desktop.update(cx, |desktop, cx| {
            desktop.begin_empty_recycle_bin(progress.clone(), cx)
        });
        cx.notify();
        let desktop = self.desktop.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let worker_progress = progress.clone();
            let worker = cx.background_spawn(async move {
                // Direct `$I`/`$R` parallel delete (same engine as win-files);
                // works from a worker thread and honors WIN_SHELL_RECYCLE_ROOT
                // for isolated fixtures.
                win_fs::empty_recycle_bin_with_progress(&worker_progress)
            });
            loop {
                let _ = this.update(cx, |_this, cx| cx.notify());
                if progress.finished.load(Ordering::Acquire) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            let result = worker.await;
            let message = match result {
                Ok(()) => win_locale::tr("已清空回收站").to_string(),
                Err(code) => win_locale::tr_format!("清空回收站失败（错误 {code}）"),
            };
            desktop_log(&format!(
                "action=empty-recycle-bin done ok={} total={} done={} failed={}",
                result.is_ok(),
                progress.total.load(Ordering::Acquire),
                progress.done.load(Ordering::Acquire),
                progress.failed.load(Ordering::Acquire)
            ));
            let _ = desktop.update(cx, |desktop, cx| {
                desktop.finish_empty_recycle_bin(message, cx);
            });
            let _ = window_handle.update(cx, |_, window, _| {
                window.remove_window();
            });
        })
        .detach();
    }

    fn palette_colors(&self) -> (Rgba, Rgba, Rgba, Rgba, Rgba) {
        let p = winui_core::active_palette();
        let (surface, border, button, button_hover) = match p.variant {
            winui_core::ThemeVariant::Dark => (
                rgb(0x2b2b2b),
                rgba(0xffffff1f),
                rgba(0xffffff14),
                rgba(0xffffff24),
            ),
            winui_core::ThemeVariant::Light => (
                rgb(0xffffff),
                rgba(0x00000024),
                rgba(0x0000000f),
                rgba(0x0000001c),
            ),
            winui_core::ThemeVariant::HighContrast => (p.card, p.border, p.card_strong, p.border),
        };
        (surface, border, rgb(p.text), button, button_hover)
    }
}

impl Render for RecycleConfirmApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (surface, border, text_color, button_bg, button_hover) = self.palette_colors();
        let p = winui_core::active_palette();
        let muted = rgb(p.text_muted);
        let disabled_bg = match p.variant {
            winui_core::ThemeVariant::Dark => rgba(0xffffff0d),
            winui_core::ThemeVariant::Light => rgba(0x00000008),
            winui_core::ThemeVariant::HighContrast => p.card,
        };
        let state = self.state.clone();
        let body = match state {
            RecycleDialogState::Confirm => v_flex()
                .w_full()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_color)
                        .child(win_locale::tr("清空回收站")),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(text_color)
                        .child(win_locale::tr("确定要永久删除回收站中的所有项目吗？")),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(win_locale::tr("此操作无法撤销。")),
                )
                .into_any_element(),
            RecycleDialogState::Running(ref progress) => {
                let total = progress.total.load(Ordering::Relaxed);
                let done = progress.done.load(Ordering::Relaxed);
                let text = if total == 0 {
                    win_locale::tr("正在扫描回收站…").to_string()
                } else {
                    win_locale::tr_format!("正在清空回收站… 已完成 {done} / {total}")
                };
                let pct = if total == 0 {
                    0.0_f32
                } else {
                    (done as f32 / total as f32).clamp(0.0, 1.0)
                };
                v_flex()
                    .w_full()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text_color)
                            .child(win_locale::tr("清空回收站")),
                    )
                    .child(div().text_size(px(13.)).text_color(text_color).child(text))
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded(px(3.))
                            .overflow_hidden()
                            .bg(button_bg)
                            .child(
                                div()
                                    .h_full()
                                    .w(px(372.0 * pct))
                                    .rounded(px(3.))
                                    .bg(rgb(p.accent)),
                            ),
                    )
                    .into_any_element()
            }
        };
        let buttons = if matches!(state, RecycleDialogState::Confirm) {
            let empty = self.empty;
            let cancel = cx.listener(
                |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.cancel(window, cx);
                },
            );
            let confirm = cx.listener(
                |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.confirm(window, cx);
                },
            );
            Some(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("recycle-cancel")
                            .h(px(32.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .bg(button_bg)
                            .cursor_pointer()
                            .hover(|s| s.bg(button_hover))
                            .on_click(cancel)
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(text_color)
                                    .child(win_locale::tr("取消")),
                            ),
                    )
                    .child(
                        div()
                            .id("recycle-confirm")
                            .h(px(32.))
                            .px(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .when(empty, |d| {
                                d.bg(disabled_bg).child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(muted)
                                        .child(win_locale::tr("清空回收站")),
                                )
                            })
                            .when(!empty, |d| {
                                d.bg(rgb(0xc42b1c))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(rgb(0xd13424)))
                                    .on_click(confirm)
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(rgb(0xffffff))
                                            .child(win_locale::tr("清空回收站")),
                                    )
                            }),
                    ),
            )
        } else {
            None
        };
        v_flex()
            .size_full()
            .p(px(24.))
            .justify_between()
            .bg(surface)
            .border_1()
            .border_color(border)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(body)
            .when_some(buttons, |root, buttons| root.child(buttons))
    }
}
impl Render for DesktopApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.icon_layout();
        let dragging: Option<HashMap<PathBuf, (f32, f32)>> = self
            .icon_drag
            .as_ref()
            .filter(|drag| drag.moved)
            .map(|drag| {
                let dx = drag.cur_x - drag.start_left_x;
                let dy = drag.cur_y - drag.start_left_y;
                drag.paths
                    .iter()
                    .map(|path| (path.clone(), (dx, dy)))
                    .collect()
            });
        let mut icons: Vec<AnyElement> = Vec::new();
        let mut dragged_icons: Vec<AnyElement> = Vec::new();
        for (_, path, x, y, _, _) in &layout {
            let Some(entry) = self
                .desktop_entries
                .iter()
                .find(|entry| &entry.path == path)
            else {
                continue;
            };
            if let Some(map) = &dragging
                && let Some((dx, dy)) = map.get(path)
            {
                dragged_icons.push(self.desktop_icon(entry, *x + *dx, *y + *dy, true, cx));
                continue;
            }
            icons.push(self.desktop_icon(entry, *x, *y, false, cx));
        }

        let mut root = div()
            .id("desktop-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(rgb_hex(self.desktop_color)))
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.handle_root_left_down(event, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.handle_root_right_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.handle_pointer_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_pointer_action(cx);
                }),
            )
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.handle_external_drop(paths, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.delete_confirm.take().is_some() {
                    cx.notify();
                } else if this.renaming.is_some() {
                    this.cancel_rename(cx);
                } else if this.context_menu_open
                    || this.icon_drag.take().is_some()
                    || this.marquee.take().is_some()
                {
                    cx.notify();
                }
                cx.stop_propagation();
            }));
        if let Some(wallpaper) = self.wallpaper.clone() {
            let full_screen_image = |fit: ObjectFit| {
                img(wallpaper.clone())
                    .absolute()
                    .left(px(0.))
                    .top(px(0.))
                    .w(px(self.screen_w))
                    .h(px(self.screen_h))
                    .object_fit(fit)
            };
            match self.wallpaper_mode {
                // Fill is the Windows 11 default: each monitor crops the image
                // independently. Span covers the whole virtual desktop and is
                // offset inside each monitor window by that monitor's origin.
                WallpaperMode::Fill | WallpaperMode::Slideshow => {
                    root = root.child(full_screen_image(ObjectFit::Cover));
                }
                WallpaperMode::Span => {
                    if self.wallpaper_per_monitor {
                        // Each display has its own image; there is nothing to
                        // span across the virtual desktop.
                        root = root.child(full_screen_image(ObjectFit::Cover));
                    } else {
                        let virtual_w = (self.virtual_rect.width() as f32 / self.scale).max(1.0);
                        let virtual_h = (self.virtual_rect.height() as f32 / self.scale).max(1.0);
                        let left = ((self.virtual_rect.left - self.physical_screen.left) as f32
                            / self.scale)
                            .round();
                        let top = ((self.virtual_rect.top - self.physical_screen.top) as f32
                            / self.scale)
                            .round();
                        root = root.child(
                            img(wallpaper.clone())
                                .absolute()
                                .left(px(left))
                                .top(px(top))
                                .w(px(virtual_w))
                                .h(px(virtual_h))
                                .object_fit(ObjectFit::Cover),
                        );
                    }
                }
                WallpaperMode::Fit => {
                    root = root.child(full_screen_image(ObjectFit::Contain));
                }
                WallpaperMode::Stretch => {
                    root = root.child(full_screen_image(ObjectFit::Fill));
                }
                WallpaperMode::Center | WallpaperMode::Tile => {
                    let (image_w, image_h) = self
                        .wallpaper_size
                        .map(|(w, h)| (w as f32, h as f32))
                        .filter(|(w, h)| *w >= 1.0 && *h >= 1.0)
                        .unwrap_or((self.screen_w, self.screen_h));
                    if self.wallpaper_mode == WallpaperMode::Center {
                        // Native pixel size, centred; cropping is symmetric
                        // when the wallpaper is larger than the display.
                        let left = (self.screen_w - image_w) / 2.0;
                        let top = (self.screen_h - image_h) / 2.0;
                        root = root.child(
                            img(wallpaper)
                                .absolute()
                                .left(px(left))
                                .top(px(top))
                                .w(px(image_w))
                                .h(px(image_h))
                                .object_fit(ObjectFit::Fill),
                        );
                    } else {
                        let cols = (self.screen_w / image_w).ceil().max(1.0) as usize;
                        let rows = (self.screen_h / image_h).ceil().max(1.0) as usize;
                        // Guard against pathological tiny images producing a
                        // giant element tree; real wallpapers are far below
                        // this cap.
                        if cols.saturating_mul(rows) <= 1024 {
                            for row in 0..rows {
                                for col in 0..cols {
                                    root = root.child(
                                        img(wallpaper.clone())
                                            .absolute()
                                            .left(px(col as f32 * image_w))
                                            .top(px(row as f32 * image_h))
                                            .w(px(image_w))
                                            .h(px(image_h))
                                            .object_fit(ObjectFit::Fill),
                                    );
                                }
                            }
                        } else {
                            root = root.child(full_screen_image(ObjectFit::Cover));
                        }
                    }
                }
            }
        }

        if layout.is_empty() && self.icons_enabled {
            root = root.child(
                div()
                    .absolute()
                    .left(px(24.))
                    .top(px(20.))
                    .text_size(px(12.))
                    .text_color(themed_rgba(0xffffff88))
                    .child(win_locale::tr("桌面上没有可见项目")),
            );
        } else if !layout.is_empty() {
            for icon in icons {
                root = root.child(icon);
            }
        }

        if let Some(marquee) = &self.marquee {
            let left = marquee.start_x.min(marquee.cur_x);
            let top = marquee.start_y.min(marquee.cur_y);
            let width = (marquee.cur_x - marquee.start_x).abs();
            let height = (marquee.cur_y - marquee.start_y).abs();
            if width > 0.5 || height > 0.5 {
                root = root.child(
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .h(px(height))
                        .bg(themed_rgba(0x5aa7ff33))
                        .border_1()
                        .border_color(themed_rgba(0x8ec5ffcc)),
                );
            }
        }

        if !dragged_icons.is_empty() {
            for icon in dragged_icons {
                root = root.child(icon);
            }
        }

        if let Some((message, at)) = &self.status
            && at.elapsed() <= Duration::from_secs(4)
        {
            let toast_bottom = match self.dock {
                DockEdge::Top => 12.0,
                _ => taskbar_h() + 12.0,
            };
            root = root.child(
                div()
                    .absolute()
                    .left(px(16.))
                    .bottom(px(toast_bottom))
                    .px(px(12.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .bg(themed_rgba(0x000000cc))
                    .border_1()
                    .border_color(themed_rgba(0xffffff26))
                    .text_size(px(12.))
                    .text_color(themed_rgb(0xf3f6fa))
                    .occlude()
                    .child(message.clone()),
            );
        }

        if let Some(confirm) = self.render_delete_confirm(cx) {
            root = root.child(confirm);
        }

        root
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PinnedTaskbarApp {
    label: String,
    shortcut: PathBuf,
    target_exe_name: Option<String>,
    shortcut_arguments: String,
    is_explorer: bool,
    icon_path: PathBuf,
}

impl PinnedTaskbarApp {
    fn from_shortcut(shortcut: PathBuf) -> Self {
        let label = shortcut
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default();
        let (target, shortcut_arguments) =
            win_sysinfo::desktop_style::resolve_shortcut_details(&shortcut)
                .map(|(target, arguments)| (Some(target), arguments))
                .unwrap_or((None, String::new()));
        let target_exe_name = target
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(|name| name.to_ascii_lowercase());
        let is_explorer = target_exe_name.as_deref() == Some("explorer.exe")
            || label.eq_ignore_ascii_case("file explorer")
            || label == "文件资源管理器";
        let icon_path = if is_explorer {
            let explorer = std::env::var_os("WINDIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("C:\\Windows"))
                .join("explorer.exe");
            if explorer.is_file() {
                explorer
            } else {
                target.unwrap_or_else(|| shortcut.clone())
            }
        } else {
            target.unwrap_or_else(|| shortcut.clone())
        };
        Self {
            label,
            shortcut,
            target_exe_name,
            shortcut_arguments,
            is_explorer,
            icon_path,
        }
    }

    fn window_is_win_files(window: &ShellWindow) -> bool {
        let Some(name) = window
            .exe_path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
        else {
            return false;
        };
        name.eq_ignore_ascii_case("win-files.exe")
            || (name.eq_ignore_ascii_case("win-shell.exe")
                && (window.title.contains(win_locale::tr("文件资源管理器"))
                    || window.title.contains("文件资源管理器")))
    }

    fn window_matches_pinned_app(&self, window: &ShellWindow) -> bool {
        if self.is_explorer {
            return Self::window_is_win_files(window);
        }
        self.target_exe_name.as_deref().is_some_and(|exe_name| {
            let name_matches = window
                .exe_path
                .as_ref()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case(exe_name));
            if !name_matches {
                return false;
            }
            if exe_name.eq_ignore_ascii_case("win-shell.exe") {
                return win_sysinfo::shell_windows::shell_mode_from_shortcut_arguments(
                    &self.shortcut_arguments,
                )
                .is_some_and(|mode| {
                    win_sysinfo::shell_windows::shell_window_mode(window) == Some(mode)
                });
            }
            true
        })
    }

    /// Representative window for a pinned app: foreground first, then any
    /// remaining window (Windows 11's default "combine taskbar buttons").
    fn matching_window<'a>(&self, windows: &'a [ShellWindow]) -> Option<&'a ShellWindow> {
        let mut fallback = None;
        for window in windows {
            if !self.window_matches_pinned_app(window) {
                continue;
            }
            if window.foreground && !window.minimized {
                return Some(window);
            }
            if fallback.is_none() {
                fallback = Some(window);
            }
        }
        fallback
    }

    /// All matching windows of this pinned app, foreground first. Used by the
    /// hover preview card to list same-app windows (up to 8).
    fn matching_windows<'a>(&self, windows: &'a [ShellWindow]) -> Vec<&'a ShellWindow> {
        let mut matched: Vec<&ShellWindow> = windows
            .iter()
            .filter(|window| self.window_matches_pinned_app(window))
            .collect();
        matched.sort_by_key(|window| !(window.foreground && !window.minimized));
        matched.truncate(4);
        matched
    }

    fn is_running(&self, windows: &[ShellWindow]) -> bool {
        self.matching_window(windows).is_some()
    }

    fn is_active(&self, windows: &[ShellWindow]) -> bool {
        self.matching_window(windows)
            .is_some_and(|window| window.foreground && !window.minimized)
    }
}

#[derive(Clone, Debug)]
struct PinDragState {
    shortcut: PathBuf,
    start_x: f32,
    start_y: f32,
}

fn apply_saved_pinned_order(apps: &mut Vec<PinnedTaskbarApp>) {
    let names = win_sysinfo::desktop_style::taskbar_pin_order_names();
    if names.is_empty() {
        return;
    }
    let mut ordered: Vec<PinnedTaskbarApp> = Vec::with_capacity(apps.len());
    for name in &names {
        if let Some(index) = apps.iter().position(|app| {
            app.shortcut
                .file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case(name))
        }) {
            ordered.push(apps.remove(index));
        }
    }
    ordered.append(apps);
    *apps = ordered;
}

fn save_pinned_order(apps: &[PinnedTaskbarApp]) -> bool {
    let names: Vec<String> = apps
        .iter()
        .filter_map(|app| {
            app.shortcut
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
        })
        .collect();
    win_sysinfo::desktop_style::save_taskbar_pin_order_names(&names)
}

/// Shared notification-area store published by the primary taskbar's
/// `TrayIconServer` so secondary monitors can render the same third-party
/// tray icons (Windows mirrors the notification area onto every taskbar).
static SHARED_TRAY_STORE: Mutex<Option<Arc<Mutex<Vec<TrayIconEntry>>>>> = Mutex::new(None);

fn find_tray_overflow_window() -> Option<isize> {
    win_sysinfo::shell_windows::find_own_window_by_title("WinShellTrayOverflow")
}

/// Taskbar window whose chevron (or drag gesture) opened the overflow flyout.
/// Multi-monitor sessions have one taskbar per screen but a single overflow
/// window, so relayout after icon changes must anchor to the taskbar that
/// actually opened it rather than the first taskbar found by enumeration.
static TRAY_OVERFLOW_ANCHOR: AtomicIsize = AtomicIsize::new(0);
/// Screen-space center X of the tray chevron for the currently opened flyout.
/// Native Windows 11 centers the hidden-icons flyout on the chevron button;
/// `0` falls back to right-aligning inside the taskbar corner.
static TRAY_OVERFLOW_CENTER_X: AtomicIsize = AtomicIsize::new(0);
/// Screen-space center Y of the tray chevron for vertical taskbar docks.
static TRAY_OVERFLOW_CENTER_Y: AtomicIsize = AtomicIsize::new(0);
/// Generation token that invalidates any previous outside-click watcher when
/// the overflow flyout is hidden or reopened.
static TRAY_OVERFLOW_WATCH_GEN: AtomicU64 = AtomicU64::new(0);
/// Physical screen rect of the taskbar chevron that opened the current
/// overflow flyout; clicks inside it belong to the toggle button.
static TRAY_OVERFLOW_TRIGGER_RECT: Mutex<Option<(i32, i32, i32, i32)>> = Mutex::new(None);
/// Per-monitor screen rects of the taskbar chevron (`^`) slot, refreshed on render.
static TRAY_CHEVRON_RECTS: Mutex<Vec<(i32, i32, i32, i32)>> = Mutex::new(Vec::new());

fn chevron_rect_near(point: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let rects = TRAY_CHEVRON_RECTS.lock().ok()?;
    if rects.is_empty() {
        return None;
    }
    if let Some(hit) = rects
        .iter()
        .copied()
        .find(|&(l, t, r, b)| point.0 >= l && point.0 < r && point.1 >= t && point.1 < b)
    {
        return Some(hit);
    }
    rects.iter().copied().min_by_key(|&(l, t, r, b)| {
        let dx = (l + r) / 2 - point.0;
        let dy = (t + b) / 2 - point.1;
        (dx * dx + dy * dy) as u64
    })
}

/// Last primary-taskbar geometry of visible tray icon centers, used when a
/// hidden-overflow icon is dragged back onto the taskbar so it lands at the
/// drop position instead of always appending at the far right.
#[derive(Clone, Copy, Debug)]
struct TrayTaskbarSlotGeometry {
    vertical: bool,
    first_center: i32,
    pitch: i32,
    count: usize,
    monitor: ScreenRect,
}

static TRAY_TASKBAR_SLOT_GEOMETRY: Mutex<Option<TrayTaskbarSlotGeometry>> = Mutex::new(None);

fn tray_taskbar_drop_index(drop: (i32, i32), expected_count: usize) -> Option<usize> {
    let geometry = (*TRAY_TASKBAR_SLOT_GEOMETRY
        .lock()
        .unwrap_or_else(|err| err.into_inner()))?;
    if geometry.count == 0
        || geometry.count != expected_count
        || geometry.pitch <= 0
        || drop.0 < geometry.monitor.left
        || drop.0 >= geometry.monitor.right
        || drop.1 < geometry.monitor.top
        || drop.1 >= geometry.monitor.bottom
    {
        return None;
    }
    let axis = if geometry.vertical { drop.1 } else { drop.0 };
    let raw = (axis - geometry.first_center) as f32 / geometry.pitch as f32;
    let index = if raw <= 0.0 {
        0
    } else {
        (raw + 0.5).floor() as usize
    };
    Some(index.min(geometry.count))
}

fn set_tray_overflow_anchor(taskbar_hwnd: isize) {
    if taskbar_hwnd != 0 {
        TRAY_OVERFLOW_ANCHOR.store(taskbar_hwnd, Ordering::SeqCst);
    }
}

fn tray_overflow_anchor_taskbar() -> Option<isize> {
    let anchored = TRAY_OVERFLOW_ANCHOR.load(Ordering::SeqCst);
    if anchored != 0 && win_sysinfo::shell_windows::is_window_alive(anchored) {
        return Some(anchored);
    }
    win_sysinfo::shell_windows::enumerate_own_windows()
        .into_iter()
        .find(|window| {
            ((44..=52).contains(&window.height) && window.width >= 400)
                || ((44..=52).contains(&window.width) && window.height >= 400)
        })
        .map(|window| window.hwnd)
}

fn current_tray_icons_for_prefs() -> Vec<TrayIconEntry> {
    SHARED_TRAY_STORE
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .and_then(|store| {
            store.lock().ok().map(|mut icons| {
                win_sysinfo::tray_icons::prune_stale_icons(&mut icons);
                icons
                    .iter()
                    .filter(|entry| !library::is_internal_shell_tray_entry(entry))
                    .cloned()
                    .collect()
            })
        })
        .unwrap_or_default()
}

fn set_tray_visible(prefs: &Arc<Mutex<HashSet<String>>>, key: &str, visible: bool) -> bool {
    let (changed, saved) = library::set_tray_icon_visibility(key, visible);
    // Immediately update the shared effective-visible set so the taskbar and the
    // overflow flyout both react on their next tick without waiting for file reloads.
    let effective = library::compute_effective_tray_visible(
        &current_tray_icons_for_prefs(),
        &load_tray_visible(),
        &library::load_tray_hidden(),
    );
    if let Ok(mut set) = prefs.lock() {
        *set = effective;
    }
    tray_log(&format!(
        "overflow preference key={key} visible={visible} changed={changed} saved={saved}"
    ));
    changed || saved
}

fn win32_window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    if hwnd == 0 {
        return None;
    }
    let mut rect = windows::Win32::Foundation::RECT::default();
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowRect(
            windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void),
            &mut rect,
        )
        .ok()?;
    }
    Some((rect.left, rect.top, rect.right, rect.bottom))
}

/// Visible client rectangle of a window in screen coordinates. Used for the
/// taskbar strip reported to `SHAppBarMessage(ABM_GETTASKBARPOS)`: the outer
/// Win32 window rect includes invisible DWM resize borders (e.g. -3..1923 on a
/// 1920-wide screen), while Explorer reports the visible 0..1920 strip.
fn win32_client_rect_on_screen(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    if hwnd == 0 {
        return None;
    }
    let hwnd = windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void);
    let mut client = windows::Win32::Foundation::RECT::default();
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client).ok()?;
    }
    let width = client.right - client.left;
    let height = client.bottom - client.top;
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut origin = windows::Win32::Foundation::POINT { x: 0, y: 0 };
    let mut corner = windows::Win32::Foundation::POINT {
        x: width,
        y: height,
    };
    unsafe {
        if !windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        if !windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut corner).as_bool() {
            return None;
        }
    }
    Some((origin.x, origin.y, corner.x, corner.y))
}

fn taskbar_window_title_label(window: &ShellWindow) -> String {
    let title = window.title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    window
        .exe_path
        .as_deref()
        .and_then(|path| path.file_stem())
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(win_locale::tr("应用"))
        .to_string()
}

fn cursor_point() -> Option<(i32, i32)> {
    let mut point = windows::Win32::Foundation::POINT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point).ok()? };
    Some((point.x, point.y))
}

/// Whether the real pointer is currently over `hwnd`'s physical window rect.
/// `Window::is_window_hovered()` can stay false after a topmost flyout briefly
/// animates over the cursor without a synthetic WM_MOUSEMOVE when it moves
/// away again; checking the actual cursor position avoids arming the preview
/// hide timer while the user is still resting on the taskbar button.
fn cursor_over_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let Some((left, top, right, bottom)) = win32_window_rect(hwnd) else {
        return false;
    };
    cursor_point().is_some_and(|(x, y)| x >= left && x < right && y >= top && y < bottom)
}

/// Cursor position used by the taskbar auto-hide hover policy. In production
/// this is the real pointer. On a non-input hidden desktop `GetCursorPos`
/// cannot observe a synthetic pointer, so `--dry-run-open` tests may point
/// `WIN_SHELL_TEST_CURSOR_FILE` at a small `"x,y"` text file (the same
/// test-only seam pattern as `WIN_SHELL_TEST_FULLSCREEN_HWND_FILE`).
fn taskbar_pointer_for_autohide(dry_run_open: bool) -> Option<(i32, i32)> {
    if dry_run_open
        && let Ok(path) = std::env::var("WIN_SHELL_TEST_CURSOR_FILE")
        && let Ok(text) = std::fs::read_to_string(path)
        && let Some((x, y)) = text.trim().split_once(',')
        && let (Ok(x), Ok(y)) = (x.trim().parse::<i32>(), y.trim().parse::<i32>())
    {
        return Some((x, y));
    }
    cursor_point()
}

/// Physical screen rectangle (40px logical square) centered on a clicked
/// taskbar button, used as the endpoint of minimize/restore animations.
fn live_foreground_hwnd() -> isize {
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize }
}

fn taskbar_button_screen_rect(
    taskbar_hwnd: isize,
    client_x: f32,
    client_y: f32,
    scale: f32,
) -> Option<ScreenRect> {
    if taskbar_hwnd == 0 || !client_x.is_finite() || !client_y.is_finite() {
        return None;
    }
    let scale = if scale.is_finite() && scale > 0.25 {
        scale
    } else {
        1.0
    };
    let mut point = windows::Win32::Foundation::POINT {
        x: (client_x * scale).round() as i32,
        y: (client_y * scale).round() as i32,
    };
    let hwnd = windows::Win32::Foundation::HWND(taskbar_hwnd as *mut std::ffi::c_void);
    if !unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut point) }.as_bool() {
        return None;
    }
    let half = (20.0 * scale).round().max(1.0) as i32;
    Some(ScreenRect {
        left: point.x - half,
        top: point.y - half,
        right: point.x + half,
        bottom: point.y + half,
    })
}

fn left_button_down() -> bool {
    unsafe {
        (windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(1) as u16) & 0x8000 != 0
    }
}

fn mouse_button_state(vk: i32) -> bool {
    unsafe {
        (windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) as u16) & 0x8000 != 0
    }
}

fn any_mouse_button_down() -> bool {
    // Left, right, middle, XBUTTON1 and XBUTTON2.
    [1, 2, 4, 5, 6].into_iter().any(mouse_button_state)
}

fn any_taskbar_contains(point: (i32, i32)) -> bool {
    win_sysinfo::shell_windows::enumerate_own_windows()
        .into_iter()
        .filter(|window| {
            ((44..=52).contains(&window.height) && window.width >= 400)
                || ((44..=52).contains(&window.width) && window.height >= 400)
        })
        .filter_map(|window| win32_window_rect(window.hwnd))
        .any(|rect| point_in_rect(point, rect))
}

fn point_in_rect(point: (i32, i32), rect: (i32, i32, i32, i32)) -> bool {
    point.0 >= rect.0 && point.0 < rect.2 && point.1 >= rect.1 && point.1 < rect.3
}

/// Returns whether a fresh mouse-button press at `point` is outside both the
/// open hidden-icons flyout and the chevron button that toggles it.
fn tray_overflow_should_hide(
    point: (i32, i32),
    popup_rect: Option<(i32, i32, i32, i32)>,
    trigger_rect: (i32, i32, i32, i32),
) -> bool {
    let in_popup = popup_rect.is_some_and(|rect| point_in_rect(point, rect));
    !in_popup && !point_in_rect(point, trigger_rect)
}

/// Places the overflow flyout flush against the taskbar edge (above for bottom
/// dock, below for top dock), centred on the chevron and sized for `count`
/// hidden icons. Physical-pixel math derived from the taskbar window client
/// rect so multi-monitor / mixed-DPI works.
fn position_tray_overflow_window(taskbar_hwnd: isize, count: usize) {
    let Some(overflow_hwnd) = find_tray_overflow_window() else {
        return;
    };
    let Some((left, top, _, _)) = win32_window_rect(taskbar_hwnd).or(Some((0, 0, 1920, 1080)))
    else {
        return;
    };
    let Some(taskbar_metrics) = own_window_metrics(taskbar_hwnd) else {
        return;
    };
    let Some(overflow_metrics) = own_window_metrics(overflow_hwnd) else {
        return;
    };
    let dock = win_sysinfo::desktop_style::taskbar_dock_edge();
    let placement: TrayOverflowPlacement = place_tray_overflow(
        TaskbarClientGeometry {
            left: left + taskbar_metrics.left_offset,
            top: top + taskbar_metrics.top_offset,
            width: taskbar_metrics.client_w,
            height: taskbar_metrics.client_h,
        },
        count,
        TRAY_OVERFLOW_CENTER_X.load(Ordering::SeqCst) as i32,
        TRAY_OVERFLOW_CENTER_Y.load(Ordering::SeqCst) as i32,
        dock,
        taskbar_h(),
        OverflowFrameMetrics {
            frame_w: overflow_metrics.frame_w,
            frame_h: overflow_metrics.frame_h,
            left_offset: overflow_metrics.left_offset,
            top_offset: overflow_metrics.top_offset,
        },
    );
    // The flyout client size adapts to the icon count. Never resize while
    // visible: Win32 SetWindowPos resize before the next GPUI frame exposes an
    // unpainted white strip. `show_tray_overflow_at` calls this while the
    // window is still hidden (right before the first show), and a drag
    // auto-open reserves one spare cell for the dragged icon so the drop never
    // requires a visible resize.
    let needs_resize = overflow_metrics.client_w != placement.client_w
        || overflow_metrics.client_h != placement.client_h;
    if needs_resize {
        if is_own_window_visible(overflow_hwnd) {
            // Content changed while the flyout is already visible (e.g. drag
            // out or an external icon change). Never resize/shift the visible
            // frame with stale pixel geometry; keep its current anchored
            // position and let the next hidden pre-show resize adapt it.
            return;
        }
        let _ = resize_own_window(overflow_hwnd, placement.outer_w, placement.outer_h);
    }
    // Do not clamp to zero: secondary monitors left of / above the primary
    // have negative virtual-desktop coordinates.
    let _ = move_own_window_position(overflow_hwnd, placement.x, placement.y);
}

fn hide_tray_overflow_window() {
    TRAY_OVERFLOW_WATCH_GEN.fetch_add(1, Ordering::SeqCst);
    clear_tray_tooltip();
    *TRAY_OVERFLOW_TRIGGER_RECT
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = None;
    if let Some(hwnd) = find_tray_overflow_window()
        && is_own_window_visible(hwnd)
    {
        let _ = win_sysinfo::shell_windows::set_own_window_visible(hwnd, false);
    }
}

/// Shows the hidden-icons flyout centered on `(center_x, center_y)` without
/// needing a GPUI context. Used both by the chevron click handler and by a
/// taskbar tray-icon drag that leaves the taskbar, so an icon can be dropped
/// back into overflow (Windows 11 auto-opens the flyout while dragging).
fn show_tray_overflow_at(
    taskbar_hwnd: isize,
    hidden_count: usize,
    center_x: i32,
    center_y: i32,
    half_w: i32,
    half_h: i32,
    via: &str,
) -> bool {
    let Some(hwnd) = find_tray_overflow_window() else {
        return false;
    };
    if hidden_count == 0 || taskbar_hwnd == 0 {
        return false;
    }
    set_tray_overflow_anchor(taskbar_hwnd);
    TRAY_OVERFLOW_CENTER_X.store(center_x as isize, Ordering::SeqCst);
    TRAY_OVERFLOW_CENTER_Y.store(center_y as isize, Ordering::SeqCst);
    position_tray_overflow_window(taskbar_hwnd, hidden_count);
    let trigger_rect = if via == "chevron" {
        chevron_rect_near((center_x, center_y)).unwrap_or((
            center_x - half_w.max(1),
            center_y - half_h.max(1),
            center_x + half_w.max(1),
            center_y + half_h.max(1),
        ))
    } else {
        (
            center_x - half_w.max(1),
            center_y - half_h.max(1),
            center_x + half_w.max(1),
            center_y + half_h.max(1),
        )
    };
    *TRAY_OVERFLOW_TRIGGER_RECT
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some(trigger_rect);
    let generation = TRAY_OVERFLOW_WATCH_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = win_sysinfo::shell_windows::set_own_window_visible(hwnd, true);
    spawn_tray_overflow_outside_watch(hwnd, trigger_rect, generation);
    tray_log(&format!("overflow shown via={via} hidden={hidden_count}"));
    true
}

/// Starts a lightweight poller that hides the hidden-icons flyout as soon as
/// the user presses any mouse button outside both the flyout itself and the
/// chevron that opened it. The popup is non-activating (so clicking the
/// taskbar does not steal focus from the foreground application), therefore it
/// never receives deactivation/focus-lost events; polling `GetAsyncKeyState`
/// reproduces native Windows 11 dismiss-on-outside-click without swallowing the
/// click, which still reaches whatever window is under the cursor.
fn spawn_tray_overflow_outside_watch(
    hwnd: isize,
    trigger_rect: (i32, i32, i32, i32),
    generation: u64,
) {
    let _ = std::thread::Builder::new()
        .name("tray-overflow-outside".to_string())
        .spawn(move || {
            // If a button is already held when the flyout appears (e.g. the
            // chevron was pressed, or a synthetic click), ignore that press
            // and only react to a fresh button-down transition.
            let mut was_down = any_mouse_button_down();
            loop {
                std::thread::sleep(Duration::from_millis(15));
                if TRAY_OVERFLOW_WATCH_GEN.load(Ordering::SeqCst) != generation
                    || !is_own_window_visible(hwnd)
                {
                    break;
                }
                let down = any_mouse_button_down();
                if down
                    && !was_down
                    && let Some(point) = cursor_point()
                    && !tray_tooltip_clickable_at_point(point)
                    && tray_overflow_should_hide(point, win32_window_rect(hwnd), trigger_rect)
                {
                    TRAY_OVERFLOW_WATCH_GEN.fetch_add(1, Ordering::SeqCst);
                    let _ = win_sysinfo::shell_windows::set_own_window_visible(hwnd, false);
                    TRAY_OVERFLOW_CENTER_X.store(0, Ordering::SeqCst);
                    TRAY_OVERFLOW_CENTER_Y.store(0, Ordering::SeqCst);
                    *TRAY_OVERFLOW_TRIGGER_RECT
                        .lock()
                        .unwrap_or_else(|err| err.into_inner()) = None;
                    tray_log(&format!(
                        "overflow hidden via=outside-click point={},{}",
                        point.0, point.1
                    ));
                    break;
                }
                was_down = down;
            }
        });
}

/// Computes the overflow-grid insertion index for a drop inside the visible
/// overflow flyout, based on its live client geometry.
fn tray_overflow_drop_index(
    overflow_hwnd: isize,
    drop: (i32, i32),
    key_count: usize,
    scale: f32,
) -> usize {
    let Some(rect) = win32_window_rect(overflow_hwnd) else {
        return key_count;
    };
    let metrics = own_window_metrics(overflow_hwnd);
    // Use the monitor DPI scale rather than dividing by the client size: while
    // dragging from the taskbar the flyout is pre-sized for `key_count + 1`
    // icons, so the client dimensions do not match the current icon count.
    let scale = if scale.is_finite() && scale > 0.25 {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    };
    let inset = TRAY_OVERFLOW_PAD + 1.0;
    let left = rect.0 + metrics.as_ref().map(|m| m.left_offset).unwrap_or(0);
    let top = rect.1 + metrics.as_ref().map(|m| m.top_offset).unwrap_or(0);
    let x = (drop.0 - left) as f32 / scale - inset;
    let y = (drop.1 - top) as f32 / scale - inset;
    let pitch = TRAY_OVERFLOW_CELL + TRAY_OVERFLOW_GAP;
    let cols = TRAY_OVERFLOW_COLS.max(1);
    let col = (x / pitch).floor().clamp(0.0, (cols - 1) as f32) as usize;
    let row = (y / pitch).floor().max(0.0) as usize;
    (row * cols + col).min(key_count)
}

/// Inputs captured on pointer-down for one tray-icon drag gesture.
struct TrayDragContext {
    key: String,
    from_overflow: bool,
    start_index: usize,
    visible_keys: Vec<String>,
    hidden_keys: Vec<String>,
    taskbar_hwnd: isize,
    monitor_scale: f32,
    prefs: Arc<Mutex<HashSet<String>>>,
    order_prefs: Arc<Mutex<Vec<String>>>,
}

/// Watches a left-button press on a tray icon. Releases without movement are
/// ordinary clicks (handled by GPUI); once the pointer moves past the drag
/// threshold the icon reorders within its area (taskbar tray or overflow grid)
/// or moves to the other area, persisting both order and visibility. Dragging
/// a taskbar tray icon off the taskbar auto-opens the hidden-icons flyout so
/// the icon can be dropped back into overflow; the chevron still toggles it
/// for ordinary clicks.
fn spawn_tray_icon_drag_watch(ctx: TrayDragContext) {
    let TrayDragContext {
        key,
        from_overflow,
        start_index,
        visible_keys,
        hidden_keys,
        taskbar_hwnd,
        monitor_scale,
        prefs,
        order_prefs,
    } = ctx;
    std::thread::spawn(move || {
        let Some(start) = cursor_point() else {
            return;
        };
        let mut dragging = false;
        let mut drag_overflow_shown = false;
        loop {
            std::thread::sleep(Duration::from_millis(12));
            let down = left_button_down();
            let Some(now) = cursor_point() else {
                if dragging {
                    finish_tray_drag_state(&key);
                }
                return;
            };
            if !dragging {
                let dx = now.0 - start.0;
                let dy = now.1 - start.1;
                if dx * dx + dy * dy >= 8 * 8 {
                    dragging = true;
                    *tray_drag_active_slot()
                        .lock()
                        .unwrap_or_else(|err| err.into_inner()) = Some(key.clone());
                    tray_log(&format!(
                        "tray drag-start key={key} from_overflow={from_overflow}"
                    ));
                }
            }
            // Dragging a taskbar tray icon off the taskbar auto-opens the
            // hidden-icons flyout (as Explorer does when hovering the
            // chevron), so the icon can be dropped back into overflow.
            if dragging
                && !from_overflow
                && !drag_overflow_shown
                && !find_tray_overflow_window().is_some_and(is_own_window_visible)
            {
                let on_taskbar_now = win32_window_rect(taskbar_hwnd)
                    .is_some_and(|rect| point_in_rect(now, rect))
                    || any_taskbar_contains(now);
                if !on_taskbar_now && taskbar_hwnd != 0 {
                    let scale = monitor_scale.clamp(0.5, 4.0);
                    let half = (24.0 * scale).round().max(1.0) as i32;
                    // Anchor the flyout on the chevron slot (like clicking `^`)
                    // rather than the mid-air cursor position, which otherwise
                    // makes the panel jump horizontally away from the tray.
                    let anchor = tray_chevron_anchor_point(taskbar_hwnd, scale)
                        .unwrap_or((now.0, now.1 - half));
                    if show_tray_overflow_at(
                        taskbar_hwnd,
                        // Reserve one extra cell for the icon being dragged so
                        // dropping it into overflow fits without resizing the
                        // visible flyout (which would flash an unpainted strip).
                        hidden_keys.len() + 1,
                        anchor.0,
                        anchor.1,
                        half,
                        half,
                        "drag",
                    ) {
                        drag_overflow_shown = true;
                        tray_log(&format!(
                            "tray drag-overflow-open key={key} point=({},{})",
                            now.0, now.1
                        ));
                    }
                }
            }
            if !down {
                break;
            }
        }
        if !dragging {
            return;
        }
        let drop = cursor_point().unwrap_or(start);
        let taskbar_rect = win32_window_rect(taskbar_hwnd);
        let on_taskbar = taskbar_rect.is_some_and(|rect| point_in_rect(drop, rect))
            || any_taskbar_contains(drop);
        let overflow_hwnd = find_tray_overflow_window();
        let overflow_visible = overflow_hwnd.is_some_and(is_own_window_visible);
        let overflow_rect = overflow_hwnd.and_then(win32_window_rect);
        let on_overflow =
            overflow_visible && overflow_rect.is_some_and(|rect| point_in_rect(drop, rect));

        let scale = monitor_scale.clamp(0.5, 4.0);
        let taskbar_pitch = 36.0 * scale;
        let overflow_pitch = (TRAY_OVERFLOW_CELL + TRAY_OVERFLOW_GAP) * scale;
        let cols = TRAY_OVERFLOW_COLS.max(1) as isize;
        let reorder_hidden = || -> Option<(bool, usize)> {
            if hidden_keys.is_empty() {
                return None;
            }
            let start_col = start_index as isize % cols;
            let start_row = start_index as isize / cols;
            let col_delta = ((drop.0 - start.0) as f32 / overflow_pitch).round() as isize;
            let row_delta = ((drop.1 - start.1) as f32 / overflow_pitch).round() as isize;
            let max_index = hidden_keys.len().saturating_sub(1) as isize;
            let max_row = max_index / cols;
            let target_row = (start_row + row_delta).clamp(0, max_row);
            let target_col = (start_col + col_delta).clamp(0, cols - 1);
            Some((
                false,
                (target_row * cols + target_col).min(max_index) as usize,
            ))
        };
        let outcome: Option<(bool, usize)> = if from_overflow {
            if on_taskbar {
                Some((
                    true,
                    tray_taskbar_drop_index(drop, visible_keys.len()).unwrap_or(visible_keys.len()),
                ))
            } else if on_overflow {
                reorder_hidden()
            } else {
                None
            }
        } else if on_overflow {
            Some((
                false,
                tray_overflow_drop_index(
                    overflow_hwnd.unwrap_or(0),
                    drop,
                    hidden_keys.len(),
                    monitor_scale,
                ),
            ))
        } else if on_taskbar && !visible_keys.is_empty() {
            let delta = ((drop.0 - start.0) as f32 / taskbar_pitch).round() as isize;
            let max_index = visible_keys.len().saturating_sub(1) as isize;
            Some((
                true,
                (start_index as isize + delta).clamp(0, max_index) as usize,
            ))
        } else {
            None
        };

        let Some((target_visible, target_index)) = outcome else {
            if drag_overflow_shown {
                hide_tray_overflow_window();
            }
            finish_tray_drag_state(&key);
            tray_log(&format!(
                "tray drag-cancel key={key} from_overflow={from_overflow} drop=({},{})",
                drop.0, drop.1
            ));
            return;
        };
        let current_visible = !from_overflow;
        let visibility_changed = if target_visible != current_visible {
            set_tray_visible(&prefs, &key, target_visible)
        } else {
            false
        };
        let (order_changed, order_saved) = {
            let mut order = order_prefs.lock().unwrap_or_else(|err| err.into_inner());
            let changed = apply_tray_drag_reorder(
                &mut order,
                &visible_keys,
                &hidden_keys,
                &key,
                target_visible,
                target_index,
            );
            let saved = if changed {
                save_tray_order(&order)
            } else {
                false
            };
            (changed, saved)
        };
        // A successful drop keeps the hidden-icons flyout open (it shows the icon
        // that just moved into overflow, and remains available for overflow
        // reordering); only a cancelled drag closes a flyout auto-opened by
        // the drag itself.
        finish_tray_drag_state(&key);
        tray_log(&format!(
            "tray drag-end key={key} from_overflow={from_overflow} target_visible={target_visible} from_index={start_index} to_index={target_index} visibility_changed={visibility_changed} order_changed={order_changed} order_saved={order_saved} drop=({},{})",
            drop.0, drop.1
        ));
    });
}

type TrayImageEntry = (Vec<u8>, Arc<Image>);

struct TaskbarApp {
    focus_handle: FocusHandle,
    windows: Vec<ShellWindow>,
    icon_cache: IconCache,
    clock: LocalClock,
    status: Option<(String, Instant)>,
    start_pressed_at: Option<Instant>,
    translucent: bool,
    accent: [u8; 3],
    pinned_apps: Vec<PinnedTaskbarApp>,
    pin_drag: Option<PinDragState>,
    show_seconds: bool,
    taskbar_align_left: bool,
    show_search_button: bool,
    show_task_view_button: bool,
    show_flashing: bool,
    show_desktop_on_click: bool,
    /// Whether this taskbar belongs to the primary display.
    is_primary: bool,
    /// Windows 11 26H2 taskbar size ("默认" 48px / "小" 40px).
    taskbar_small: bool,
    /// Whether secondary displays also show a WinShell taskbar.
    show_on_all_monitors: bool,
    /// Whether captured app notifications render as taskbar button badges.
    show_badges: bool,
    icon_size_preference: TaskbarIconSizePreference,
    /// Resolved `WhenFull` decision for the current button count.
    small_icons_effective: bool,
    /// Windows 11 "合并任务栏按钮并隐藏标签" preference (`TaskbarGlomLevel` /
    /// `MMTaskbarGlomLevel`, selected according to `is_primary`).
    taskbar_combine_mode: TaskbarButtonCombineMode,
    /// Windows 11 "在多个显示器上显示我的任务栏应用" (`MMTaskbarMode`).
    multi_monitor_app_mode: MultiMonitorTaskbarAppMode,
    /// Last `(mode, separate_buttons, window_count)` layout written to the
    /// taskbar log.
    combine_layout_logged: Option<(TaskbarButtonCombineMode, bool, usize)>,
    input_label: String,
    battery: Option<(u8, bool)>,
    monitor_rect: ScreenRect,
    monitor_scale: f32,
    dock: DockEdge,
    _tray_server: Option<TrayIconServer>,
    tray_icons: Vec<TrayIconEntry>,
    tray_notifications: Vec<TrayNotification>,
    tray_images: RefCell<HashMap<(usize, u32), TrayImageEntry>>,
    /// Shared user preference: tray icon keys explicitly pinned to the taskbar.
    /// Everything else lives in the overflow flyout (Windows 11 default).
    tray_visible: Arc<Mutex<HashSet<String>>>,
    /// Last snapshot of `tray_visible` used for change detection.
    tray_visible_snapshot: HashSet<String>,
    /// Shared persisted order of tray icon keys across taskbar and overflow.
    tray_order: Arc<Mutex<Vec<String>>>,
    /// Last snapshot of `tray_order` used for change detection.
    tray_order_snapshot: Vec<String>,
    /// Windows currently requesting attention via `HSHELL_FLASH`.
    flash_events: Vec<FlashEvent>,
    /// Alternating phase of taskbar/tray attention blinking (500 ms on, 500 ms off).
    flash_phase_on: bool,
    /// Tick timestamp when the current attention blink started; 0 while idle.
    flash_blink_epoch_ms: u64,
    /// Last non-own application window observed in the foreground. Kept while
    /// our taskbar/popups hold focus so clicking the active app's button still
    /// minimizes it even if `GetForegroundWindow()` returned our own window.
    active_window: Option<isize>,
    /// HWND of this monitor's taskbar window (needed for drag geometry).
    taskbar_hwnd: Option<isize>,
    /// Taskbar is temporarily hidden behind a foreground fullscreen app.
    fullscreen_hidden: bool,
    /// Secondary-display taskbar is hidden because "在所有显示器上显示任务栏"
    /// is off.
    secondary_hidden: bool,
    /// User preference: keep the taskbar hidden until the pointer reaches the
    /// bottom edge of its monitor (`HKCU\Software\WinShell-RS\Taskbar\AutoHide`).
    /// Native Windows 11 only permits this while docked at the bottom.
    auto_hide: bool,
    /// Whether the taskbar is currently slid out while auto-hide is active.
    auto_hide_revealed: bool,
    /// Taskbar is hidden by the auto-hide policy (kept as an explicit state
    /// flag alongside fullscreen and secondary-monitor suppression).
    auto_hide_hidden: bool,
    /// Preview opens without mutating the real shell (hidden desktop tests).
    dry_run_open: bool,
    preview: PreviewState,
    /// Whether the hidden-icons flyout is currently visible; drives the
    /// chevron glyph (up when collapsed, down when expanded).
    tray_overflow_open: bool,
    _refresh_task: Task<()>,
    _overflow_state_task: Task<()>,
}

impl TaskbarApp {
    #[allow(clippy::too_many_arguments)] // GPUI view constructor: initial shell monitor/geometry inputs.
    fn new(
        _window: &mut Window,
        cx: &mut Context<Self>,
        preview: PreviewState,
        translucent: bool,
        monitor_rect: ScreenRect,
        is_primary: bool,
        dock: DockEdge,
        monitor_scale: f32,
        tray_visible: Arc<Mutex<HashSet<String>>>,
        tray_order: Arc<Mutex<Vec<String>>>,
        dry_run_open: bool,
    ) -> Self {
        let windows = enumerate_shell_windows();
        let active_window = windows
            .iter()
            .find(|window| window.foreground && !window.minimized)
            .map(|window| window.hwnd);
        let tray_visible_explicit = tray_visible
            .lock()
            .map(|set| set.clone())
            .unwrap_or_default();
        let tray_visible_snapshot = library::compute_effective_tray_visible(
            &current_tray_icons_for_prefs(),
            &tray_visible_explicit,
            &library::load_tray_hidden(),
        );
        let tray_order_snapshot = tray_order
            .lock()
            .map(|order| order.clone())
            .unwrap_or_default();
        let taskbar_hwnd = win_sysinfo::shell_windows::find_own_window_by_title(&format!(
            "WinShellTaskbar:{}:{}",
            monitor_rect.left, monitor_rect.top
        ));
        if let Some(hwnd) = taskbar_hwnd {
            // GPUI centres the invisible popup frame vertically, while the
            // Win11 borderless popup keeps the full frame below the client.
            // Re-align after creation so the bar covers the monitor's edge
            // pixels instead of leaving a one-pixel desktop strip exposed.
            let (left, top, width, height) =
                taskbar_physical_rect(monitor_rect, dock, monitor_scale);
            match align_own_window_client(hwnd, left, top, width, height) {
                Ok(()) => taskbar_log(&format!(
                    "align-client hwnd={hwnd} rect={left},{top},{width}x{height}"
                )),
                Err(code) => taskbar_log(&format!(
                    "align-client failed hwnd={hwnd} code={code} rect={left},{top},{width}x{height}"
                )),
            }
            // Native taskbar clicks never make the taskbar itself the
            // foreground window. Without WS_EX_NOACTIVATE our host window
            // steals foreground on mouse-down, racing the SetForegroundWindow
            // call for the clicked app (first click appears to do nothing,
            // second click then minimizes the delayed restore). Auxiliary
            // flyouts and native menus still activate independently.
            match set_own_window_no_activate(hwnd) {
                Ok(()) => taskbar_log(&format!("taskbar-noactivate hwnd={hwnd}")),
                Err(code) => taskbar_log(&format!(
                    "taskbar-noactivate failed hwnd={hwnd} code={code}"
                )),
            }
        }
        let clock = local_clock();
        let accent_rgb = winui_core::active_palette().accent;
        let accent = [
            ((accent_rgb >> 16) & 0xff) as u8,
            ((accent_rgb >> 8) & 0xff) as u8,
            (accent_rgb & 0xff) as u8,
        ];
        let show_seconds = win_sysinfo::desktop_style::show_seconds_in_system_clock();
        let taskbar_align_left = win_sysinfo::desktop_style::taskbar_aligned_left();
        let show_search_button = win_sysinfo::desktop_style::taskbar_search_visible();
        let show_task_view_button = win_sysinfo::desktop_style::taskbar_task_view_visible();
        let input_label = win_sysinfo::desktop_style::input_indicator_label();
        let battery = win_sysinfo::desktop_style::system_battery();
        let mut pinned_apps: Vec<PinnedTaskbarApp> =
            win_sysinfo::desktop_style::pinned_taskbar_shortcuts()
                .into_iter()
                .map(PinnedTaskbarApp::from_shortcut)
                .collect();
        apply_saved_pinned_order(&mut pinned_apps);
        let multi_monitor_app_mode = win_sysinfo::desktop_style::multi_monitor_taskbar_app_mode();
        taskbar_log(&format!(
            "multi-monitor mode={} primary={is_primary} show_all={}",
            multi_monitor_app_mode.label(),
            win_sysinfo::desktop_style::taskbar_show_on_all_monitors()
        ));
        taskbar_log(&format!(
            "style translucent={} accent={:02x}{:02x}{:02x} seconds={} align={} search={} taskview={} input=\"{}\" battery={:?} pinned={:?}",
            translucent,
            accent[0],
            accent[1],
            accent[2],
            show_seconds,
            if taskbar_align_left { "left" } else { "center" },
            show_search_button,
            show_task_view_button,
            input_label,
            battery,
            pinned_apps
                .iter()
                .map(|app| app.label.as_str())
                .collect::<Vec<_>>()
        ));
        let tray_server = if !is_primary {
            None
        } else {
            match TrayIconServer::start() {
                Ok(server) => {
                    tray_log(&format!("server=started hwnd={:#x}", server.hwnd()));
                    Some(server)
                }
                Err(TrayError::AlreadyExists) => {
                    tray_log("server=skipped reason=shell_traywnd_exists");
                    None
                }
                Err(err) => {
                    tray_log(&format!("server=failed error={err}"));
                    None
                }
            }
        };
        let tray_store = tray_server.as_ref().map(|server| server.store());
        if is_primary && let Some(store) = &tray_store {
            match SHARED_TRAY_STORE.lock() {
                Ok(mut shared) => *shared = Some(store.clone()),
                Err(poisoned) => *poisoned.into_inner() = Some(store.clone()),
            }
        }
        // Explorer normally runs the user's logon startup entries (Run keys,
        // Startup folders, packaged startup tasks) when it owns the shell. When
        // WinShell replaces Explorer, the host owns that responsibility; the
        // runner is started in `run()` and waits for `Shell_TrayWnd` so it can
        // reach startup apps before the first frame's heavy initialization.
        let mut pinned_signature = win_sysinfo::desktop_style::pinned_taskbar_signature();
        let _refresh_task = cx.spawn(async move |this, cx| {
            let mut ticks: u64 = 0;
            let mut tray_store = tray_store;
            let mut tray_retry_error: Option<String> = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                ticks = ticks.wrapping_add(1);
                // Check the pinned shortcut folder roughly once per second:
                // adding/removing/retargeting a pinned `.lnk` appears on the
                // taskbar without restarting the host. Shortcut resolution is
                // COM work, so it only runs when the cheap signature changes.
                let pinned_update = if ticks.is_multiple_of(4) {
                    let previous = pinned_signature.clone();
                    let (signature, apps) = cx
                        .background_spawn(async move {
                            let signature =
                                win_sysinfo::desktop_style::pinned_taskbar_signature();
                            if signature == previous {
                                return (signature, None);
                            }
                            let mut apps = win_sysinfo::desktop_style::pinned_taskbar_shortcuts()
                                .into_iter()
                                .map(PinnedTaskbarApp::from_shortcut)
                                .collect::<Vec<_>>();
                            apply_saved_pinned_order(&mut apps);
                            (signature, Some(apps))
                        })
                        .await;
                    pinned_signature = signature;
                    apps
                } else {
                    None
                };
                let monitor_rect_for_fullscreen = monitor_rect;
                let dry_run_for_fullscreen = dry_run_open;
                let (windows, foreground_fullscreen) = cx
                    .background_spawn(async move {
                        let detected = if dry_run_for_fullscreen {
                            test_fullscreen_window_override().or_else(foreground_fullscreen_window)
                        } else {
                            foreground_fullscreen_window()
                        };
                        (enumerate_shell_windows(), detected)
                    })
                    .await;
                let fullscreen_on_monitor: Option<FullscreenWindowInfo> = foreground_fullscreen
                    .filter(|info| info.monitor == monitor_rect_for_fullscreen);
                // When the host is launched while Explorer is still the active
                // shell (installer takeover), `Shell_TrayWnd` already exists so
                // `TrayIconServer::start()` skips. Retry once per second after
                // Explorer exits so the host owns `Shell_TrayWnd` and receives
                // re-registered notification icons.
                let mut new_tray_server: Option<TrayIconServer> = None;
                if is_primary && tray_store.is_none() && ticks.is_multiple_of(4) {
                    match TrayIconServer::start() {
                        Ok(server) => {
                            tray_log(&format!("server=started hwnd={:#x} (retry)", server.hwnd()));
                            let store = server.store();
                            match SHARED_TRAY_STORE.lock() {
                                Ok(mut shared) => *shared = Some(store.clone()),
                                Err(poisoned) => *poisoned.into_inner() = Some(store.clone()),
                            }
                            tray_store = Some(store);
                            new_tray_server = Some(server);
                            tray_retry_error = None;
                        }
                        Err(TrayError::AlreadyExists) => {}
                        Err(err) => {
                            let text = err.to_string();
                            if tray_retry_error.as_deref() != Some(text.as_str()) {
                                tray_log(&format!("server=failed error={text} (retry)"));
                                tray_retry_error = Some(text);
                            }
                        }
                    }
                }
                if tray_store.is_none() {
                    tray_store = match SHARED_TRAY_STORE.lock() {
                        Ok(shared) => shared.clone(),
                        Err(poisoned) => poisoned.into_inner().clone(),
                    };
                }
                let tray_icons = match &tray_store {
                    Some(store) => {
                        let store = store.clone();
                        cx.background_spawn(async move {
                            let icons = store
                                .lock()
                                .map(|mut icons| {
                                    win_sysinfo::tray_icons::prune_stale_icons(&mut icons);
                                    icons
                                        .iter()
                                        .filter(|entry| {
                                            !library::is_internal_shell_tray_entry(entry)
                                        })
                                        .cloned()
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            if is_primary {
                                let snapshot = icons
                                    .iter()
                                    .map(|entry| library::TrayIconSnapshotEntry {
                                        key: tray_icon_key(entry),
                                        title: win_sysinfo::tray_icons::tray_display_title(entry),
                                        owner: entry.owner_exe.clone(),
                                    })
                                    .collect::<Vec<_>>();
                                let _ = save_tray_snapshot(&snapshot);
                            }
                            icons
                        })
                        .await
                    }
                    None => Vec::new(),
                };
                let (tray_notifications, flash_events) = cx
                    .background_spawn(async move {
                        (
                            all_notifications_snapshot(),
                            flash_snapshot(),
                        )
                    })
                    .await;
                let (explicit_visible_now, explicit_hidden_now, tray_order_now) =
                    cx.background_spawn(async move {
                        (
                            load_tray_visible(),
                            library::load_tray_hidden(),
                            load_tray_order(),
                        )
                    })
                    .await;
                let (
                    clock,
                    show_seconds,
                    taskbar_align_left,
                    show_search_button,
                    show_task_view_button,
                    show_flashing,
                    show_desktop_on_click,
                    show_badges,
                    show_on_all_monitors,
                    auto_hide,
                    icon_size_preference,
                    taskbar_combine_mode,
                    multi_monitor_app_mode,
                    input_label,
                    battery,
                ) = cx
                    .background_spawn(async move {
                        (
                            local_clock(),
                            win_sysinfo::desktop_style::show_seconds_in_system_clock(),
                            win_sysinfo::desktop_style::taskbar_aligned_left(),
                            win_sysinfo::desktop_style::taskbar_search_visible(),
                            win_sysinfo::desktop_style::taskbar_task_view_visible(),
                            win_sysinfo::desktop_style::taskbar_flashing_enabled(),
                            win_sysinfo::desktop_style::taskbar_show_desktop_on_click(),
                            win_sysinfo::desktop_style::taskbar_badges_enabled(),
                            win_sysinfo::desktop_style::taskbar_show_on_all_monitors(),
                            win_sysinfo::desktop_style::taskbar_auto_hide_enabled(),
                            win_sysinfo::desktop_style::taskbar_icon_size_preference(),
                            win_sysinfo::desktop_style::taskbar_button_combine_mode(is_primary),
                            win_sysinfo::desktop_style::multi_monitor_taskbar_app_mode(),
                            win_sysinfo::desktop_style::input_indicator_label(),
                            win_sysinfo::desktop_style::system_battery(),
                        )
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let mut changed = false;
                    if let Some(server) = new_tray_server.take() {
                        this._tray_server = Some(server);
                        changed = true;
                    }
                    let merged = merge_window_order(&this.windows, windows);
                    if this.windows != merged {
                        this.windows = merged;
                        changed = true;
                    }
                    // Remember the most recent real foreground app window; our
                    // taskbar may briefly hold foreground while click handling
                    // runs, and clearing the cache on minimize keeps the next
                    // click on that button restoring the window instead.
                    if let Some(foreground) = this
                        .windows
                        .iter()
                        .find(|window| window.foreground && !window.minimized)
                    {
                        let hwnd = foreground.hwnd;
                        if this.active_window != Some(hwnd) {
                            this.active_window = Some(hwnd);
                            changed = true;
                        }
                    } else if let Some(active) = this.active_window
                        && !this.windows.iter().any(|window| window.hwnd == active && !window.minimized)
                    {
                        this.active_window = None;
                    }
                    let tray_visible_now = library::compute_effective_tray_visible(
                        &tray_icons,
                        &explicit_visible_now,
                        &explicit_hidden_now,
                    );
                    if this.tray_visible_snapshot != tray_visible_now {
                        if let Ok(mut prefs) = this.tray_visible.lock() {
                            *prefs = tray_visible_now.clone();
                        }
                        this.tray_visible_snapshot = tray_visible_now;
                        changed = true;
                    }
                    if this.tray_order_snapshot != tray_order_now {
                        if let Ok(mut prefs) = this.tray_order.lock() {
                            *prefs = tray_order_now.clone();
                        }
                        this.tray_order_snapshot = tray_order_now;
                        changed = true;
                    }
                    let mut flash_events = flash_events;
                    if let Some(foreground) = this
                        .windows
                        .iter()
                        .find(|window| window.foreground && !window.minimized)
                        .cloned()
                    {
                        clear_tray_attention_for_windows(std::slice::from_ref(&foreground));
                        for entry in &mut this.tray_icons {
                            if (foreground.hwnd > 0
                                && foreground.hwnd as usize == entry.owner_hwnd)
                                || window_matches_flash_exe(&foreground, &entry.owner_exe)
                            {
                                entry.attention_at_ms = 0;
                            }
                        }
                        if !flash_events.is_empty() {
                            for event in &flash_events {
                                if event.hwnd == foreground.hwnd
                                    || window_matches_flash_exe(&foreground, &event.exe_path)
                                {
                                    clear_window_flash(event.hwnd);
                                }
                            }
                            if let Some(exe) = foreground
                                .exe_path
                                .as_deref()
                                .and_then(|path| path.to_str())
                            {
                                clear_flash_for_exe(exe);
                            }
                            flash_events.retain(|event| {
                                event.hwnd != foreground.hwnd
                                    && !window_matches_flash_exe(&foreground, &event.exe_path)
                            });
                        }
                    }
                    if this.flash_events != flash_events {
                        if flash_events.is_empty() {
                            taskbar_log("flash clear");
                        } else {
                            taskbar_log(&format!(
                                "flash active={:?}",
                                flash_events
                                    .iter()
                                    .map(|event| (event.hwnd, event.exe_path.as_str(), event.title.as_str()))
                                    .collect::<Vec<_>>()
                            ));
                        }
                        this.flash_events = flash_events;
                        changed = true;
                    }
                    if this.show_seconds != show_seconds {
                        this.show_seconds = show_seconds;
                        changed = true;
                    }
                    if this.taskbar_align_left != taskbar_align_left {
                        this.taskbar_align_left = taskbar_align_left;
                        changed = true;
                    }
                    if this.show_search_button != show_search_button {
                        this.show_search_button = show_search_button;
                        changed = true;
                    }
                    if this.show_task_view_button != show_task_view_button {
                        this.show_task_view_button = show_task_view_button;
                        changed = true;
                    }
                    if this.show_flashing != show_flashing {
                        this.show_flashing = show_flashing;
                        changed = true;
                    }
                    if this.show_desktop_on_click != show_desktop_on_click {
                        this.show_desktop_on_click = show_desktop_on_click;
                        changed = true;
                    }
                    if this.show_badges != show_badges {
                        this.show_badges = show_badges;
                        taskbar_log(&format!("badges visible={show_badges}"));
                        changed = true;
                    }
                    if this.show_on_all_monitors != show_on_all_monitors {
                        this.show_on_all_monitors = show_on_all_monitors;
                        taskbar_log(&format!(
                            "multi-monitor taskbar preferred={show_on_all_monitors} primary={}",
                            this.is_primary
                        ));
                        changed = true;
                    }
                    if this.icon_size_preference != icon_size_preference {
                        this.icon_size_preference = icon_size_preference;
                        taskbar_log(&format!(
                            "small-icons preference={}",
                            icon_size_preference.label()
                        ));
                        changed = true;
                    }
                    if this.auto_hide != auto_hide {
                        this.auto_hide = auto_hide;
                        if !auto_hide {
                            this.auto_hide_revealed = false;
                        }
                        taskbar_log(&format!(
                            "autohide preference={auto_hide} dock={}",
                            this.dock.label()
                        ));
                        changed = true;
                    }
                    if this.taskbar_combine_mode != taskbar_combine_mode {
                        this.taskbar_combine_mode = taskbar_combine_mode;
                        this.combine_layout_logged = None;
                        taskbar_log(&format!(
                            "combine preference={} primary={}",
                            taskbar_combine_mode.label(),
                            this.is_primary
                        ));
                        changed = true;
                    }
                    if this.multi_monitor_app_mode != multi_monitor_app_mode {
                        this.multi_monitor_app_mode = multi_monitor_app_mode;
                        taskbar_log(&format!(
                            "multi-monitor apps={} primary={}",
                            multi_monitor_app_mode.label(),
                            this.is_primary
                        ));
                        changed = true;
                    }
                    let auto_hide_active = this.auto_hide
                        && win_sysinfo::desktop_style::taskbar_auto_hide_available(this.dock);
                    let should_hide_for_fullscreen = fullscreen_on_monitor.is_some();
                    let old_fullscreen_hidden = this.fullscreen_hidden;
                    let old_secondary_hidden = this.secondary_hidden;
                    let old_auto_hide_hidden = this.auto_hide_hidden;
                    let was_window_hidden =
                        old_fullscreen_hidden || old_secondary_hidden || old_auto_hide_hidden;
                    let want_secondary_hidden = !this.is_primary && !this.show_on_all_monitors;
                    let want_fullscreen_hidden = should_hide_for_fullscreen;
                    let mut want_auto_hide_hidden = false;
                    if auto_hide_active && !want_fullscreen_hidden {
                        let bar_phys = to_physical(this.taskbar_thickness(), this.monitor_scale).max(1);
                        let monitor = this.monitor_rect;
                        let cursor = taskbar_pointer_for_autohide(this.dry_run_open);
                        let cursor_on_edge = cursor.is_some_and(|(x, y)| {
                            x >= monitor.left
                                && x < monitor.right
                                && y >= monitor.bottom - 2
                                && y < monitor.bottom
                        });
                        let cursor_in_taskbar = cursor.is_some_and(|(x, y)| {
                            x >= monitor.left
                                && x < monitor.right
                                && y >= monitor.bottom - bar_phys
                                && y < monitor.bottom
                        });
                        let owned_popup_open = this.tray_overflow_open
                            || this
                                .preview
                                .lock()
                                .map(|state| state.target.is_some())
                                .unwrap_or(false)
                            || find_tray_panel_window(TrayPanelMode::QuickSettings)
                                .is_some_and(is_own_window_visible)
                            || find_tray_panel_window(TrayPanelMode::Calendar)
                                .is_some_and(is_own_window_visible)
                            || find_task_view_window().is_some_and(is_own_window_visible)
                            || win_sysinfo::shell_windows::top_level_window_visible_with_title(win_locale::tr("开始"));
                        if cursor_on_edge || cursor_in_taskbar {
                            if !this.auto_hide_revealed {
                                taskbar_log(&format!(
                                    "autohide reveal cursor={} monitor={},{},{},{}",
                                    cursor
                                        .map(|(x, y)| format!("{x},{y}"))
                                        .unwrap_or_else(|| "none".to_string()),
                                    monitor.left,
                                    monitor.top,
                                    monitor.right,
                                    monitor.bottom
                                ));
                            }
                            this.auto_hide_revealed = true;
                        } else if this.auto_hide_revealed && !owned_popup_open {
                            taskbar_log(&format!(
                                "autohide conceal cursor={} monitor={},{},{},{}",
                                cursor
                                    .map(|(x, y)| format!("{x},{y}"))
                                    .unwrap_or_else(|| "none".to_string()),
                                monitor.left,
                                monitor.top,
                                monitor.right,
                                monitor.bottom
                            ));
                            this.auto_hide_revealed = false;
                        }
                        want_auto_hide_hidden = !this.auto_hide_revealed;
                    } else if auto_hide_active {
                        this.auto_hide_revealed = false;
                        want_auto_hide_hidden = true;
                    } else {
                        this.auto_hide_revealed = false;
                    }
                    let want_window_hidden =
                        want_fullscreen_hidden || want_secondary_hidden || want_auto_hide_hidden;
                    if want_window_hidden && !was_window_hidden {
                        if let Some(taskbar_hwnd) = this.ensure_taskbar_hwnd() {
                            match set_own_window_visible(taskbar_hwnd, false) {
                                Ok(()) => {
                                    this.fullscreen_hidden = want_fullscreen_hidden;
                                    this.secondary_hidden = want_secondary_hidden;
                                    this.auto_hide_hidden = want_auto_hide_hidden;
                                    this.hide_preview_now("taskbar-hidden");
                                    hide_tray_overflow_window();
                                    this.tray_overflow_open = false;
                                    if let Some(info) = fullscreen_on_monitor.as_ref() {
                                        taskbar_log(&format!(
                                            "fullscreen hidden hwnd={} pid={} class=\"{}\" title=\"{}\" monitor={},{},{},{}",
                                            info.hwnd,
                                            info.pid,
                                            sanitize_log_text(&info.class_name),
                                            sanitize_log_text(&info.title),
                                            info.monitor.left,
                                            info.monitor.top,
                                            info.monitor.right,
                                            info.monitor.bottom
                                        ));
                                    } else if want_secondary_hidden {
                                        taskbar_log(&format!(
                                            "secondary hidden monitor={},{},{},{} reason=show-on-all-monitors-off",
                                            this.monitor_rect.left,
                                            this.monitor_rect.top,
                                            this.monitor_rect.right,
                                            this.monitor_rect.bottom
                                        ));
                                    } else {
                                        taskbar_log(&format!(
                                            "autohide hidden monitor={},{},{},{}",
                                            this.monitor_rect.left,
                                            this.monitor_rect.top,
                                            this.monitor_rect.right,
                                            this.monitor_rect.bottom
                                        ));
                                    }
                                    changed = true;
                                }
                                Err(code) => {
                                    taskbar_log(&format!("taskbar hide failed error={code}"));
                                }
                            }
                        }
                    } else if !want_window_hidden && was_window_hidden {
                        if let Some(taskbar_hwnd) = this.ensure_taskbar_hwnd() {
                            match show_own_window_no_activate_topmost(taskbar_hwnd) {
                                Ok(()) => {
                                    this.fullscreen_hidden = false;
                                    this.secondary_hidden = false;
                                    this.auto_hide_hidden = false;
                                    if old_fullscreen_hidden && !want_fullscreen_hidden {
                                        taskbar_log("fullscreen restored");
                                    } else if old_secondary_hidden && !want_secondary_hidden {
                                        taskbar_log(&format!(
                                            "secondary restored monitor={},{},{},{}",
                                            this.monitor_rect.left,
                                            this.monitor_rect.top,
                                            this.monitor_rect.right,
                                            this.monitor_rect.bottom
                                        ));
                                    } else if old_auto_hide_hidden && !want_auto_hide_hidden {
                                        taskbar_log(&format!(
                                            "autohide restored monitor={},{},{},{}",
                                            this.monitor_rect.left,
                                            this.monitor_rect.top,
                                            this.monitor_rect.right,
                                            this.monitor_rect.bottom
                                        ));
                                    }
                                    changed = true;
                                }
                                Err(code) => {
                                    taskbar_log(&format!("taskbar restore failed error={code}"));
                                }
                            }
                        }
                    } else if was_window_hidden {
                        // Keep reason flags current while the window stays hidden
                        // (e.g. fullscreen begins/ends while a secondary taskbar is
                        // already hidden by the multi-monitor policy).
                        if this.fullscreen_hidden && !want_fullscreen_hidden {
                            taskbar_log("fullscreen restored");
                        }
                        this.fullscreen_hidden = want_fullscreen_hidden;
                        this.secondary_hidden = want_secondary_hidden;
                        this.auto_hide_hidden = want_auto_hide_hidden;
                    } else {
                        this.fullscreen_hidden = false;
                        this.secondary_hidden = false;
                        this.auto_hide_hidden = false;
                    }
                    if this.input_label != input_label {
                        this.input_label = input_label;
                        changed = true;
                    }
                    if this.battery != battery {
                        this.battery = battery;
                        changed = true;
                    }
                    if let Some(apps) = pinned_update
                        && this.pinned_apps != apps {
                            taskbar_log(&format!(
                                "pinned-refresh apps={:?}",
                                apps.iter().map(|app| app.label.as_str()).collect::<Vec<_>>()
                            ));
                            this.pinned_apps = apps;
                            changed = true;
                        }
                    let button_count = this.visible_taskbar_button_count();
                    let bar_length_logical = if this.is_vertical() {
                        this.monitor_rect.height() as f32
                    } else {
                        this.monitor_rect.width() as f32
                    } / this.monitor_scale.max(0.1);
                    let available = (bar_length_logical
                        - win_sysinfo::desktop_style::TASKBAR_CENTER_RESERVED_LOGICAL)
                        .max(0.0);
                    let small_icons_now = win_sysinfo::desktop_style::taskbar_use_small_icons(
                        this.icon_size_preference,
                        button_count,
                        available,
                    );
                    if this.small_icons_effective != small_icons_now {
                        this.small_icons_effective = small_icons_now;
                        taskbar_log(&format!(
                            "small-icons effective={small_icons_now} preference={} buttons={button_count} available={available:.0}",
                            this.icon_size_preference.label()
                        ));
                        changed = true;
                    }
                    this.clear_preview_if_gone(&this.windows);
                    if this.tray_icons != tray_icons {
                        // Drop cached PNGs for icons that disappeared so the
                        // cache does not grow across long-running sessions.
                        this.tray_images.borrow_mut().retain(|(owner, id), _| {
                            tray_icons
                                .iter()
                                .any(|entry| entry.owner_hwnd == *owner && entry.id == *id)
                        });
                        this.tray_icons = tray_icons;
                        changed = true;
                    }
                    if this.tray_notifications != tray_notifications {
                        this.tray_notifications = tray_notifications;
                        publish_tray_tooltip_notifications(&this.tray_notifications);
                        changed = true;
                    }
                    if this.clock != clock {
                        this.clock = clock;
                        changed = true;
                    }
                    let now_ms = unix_ms();
                    let any_attention = this
                        .tray_icons
                        .iter()
                        .any(|entry| tray_entry_attention_active(entry, now_ms))
                        || this
                            .tray_icons
                            .iter()
                            .any(|entry| tray_entry_matches_flash(entry, &this.flash_events));
                    let phase_on = if this.show_flashing
                        && (!this.flash_events.is_empty() || any_attention)
                    {
                        if this.flash_blink_epoch_ms == 0 {
                            this.flash_blink_epoch_ms = now_ms;
                        }
                        let elapsed = now_ms.saturating_sub(this.flash_blink_epoch_ms);
                        (elapsed / 500).is_multiple_of(2)
                    } else {
                        this.flash_blink_epoch_ms = 0;
                        false
                    };
                    if this.flash_phase_on != phase_on {
                        this.flash_phase_on = phase_on;
                        changed = true;
                    }
                    if let Some((_, at)) = &this.status
                        && at.elapsed() > Duration::from_secs(4) {
                            this.status = None;
                            changed = true;
                        }
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        // Track the overflow flyout's actual native visibility so the chevron
        // flips down immediately after opening and returns up after any close
        // path (outside click, empty-icons hide, Esc, toggle, etc.).
        let initial_overflow_open = find_tray_overflow_window().is_some_and(is_own_window_visible);
        let _overflow_state_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let open = cx
                    .background_spawn(async {
                        find_tray_overflow_window().is_some_and(is_own_window_visible)
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    if this.tray_overflow_open != open {
                        this.tray_overflow_open = open;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        Self {
            focus_handle: cx.focus_handle(),
            windows,
            icon_cache: RefCell::new(HashMap::new()),
            clock,
            status: None,
            start_pressed_at: None,
            translucent,
            accent,
            pinned_apps,
            pin_drag: None,
            show_seconds,
            taskbar_align_left,
            show_search_button,
            show_task_view_button,
            show_flashing: win_sysinfo::desktop_style::taskbar_flashing_enabled(),
            show_desktop_on_click: win_sysinfo::desktop_style::taskbar_show_desktop_on_click(),
            is_primary,
            taskbar_small: win_sysinfo::desktop_style::taskbar_size_small(),
            show_on_all_monitors: win_sysinfo::desktop_style::taskbar_show_on_all_monitors(),
            show_badges: win_sysinfo::desktop_style::taskbar_badges_enabled(),
            icon_size_preference: win_sysinfo::desktop_style::taskbar_icon_size_preference(),
            small_icons_effective: false,
            taskbar_combine_mode: win_sysinfo::desktop_style::taskbar_button_combine_mode(
                is_primary,
            ),
            multi_monitor_app_mode,
            combine_layout_logged: None,
            input_label,
            battery,
            monitor_rect,
            monitor_scale,
            dock,
            _tray_server: tray_server,
            tray_icons: Vec::new(),
            tray_notifications: Vec::new(),
            tray_images: RefCell::new(HashMap::new()),
            tray_visible,
            tray_visible_snapshot,
            tray_order,
            tray_order_snapshot,
            flash_events: Vec::new(),
            flash_phase_on: false,
            flash_blink_epoch_ms: 0,
            active_window,
            taskbar_hwnd,
            fullscreen_hidden: false,
            secondary_hidden: false,
            auto_hide: win_sysinfo::desktop_style::taskbar_auto_hide_enabled(),
            auto_hide_revealed: false,
            auto_hide_hidden: false,
            dry_run_open,
            preview,
            tray_overflow_open: initial_overflow_open,
            _refresh_task,
            _overflow_state_task,
        }
    }

    fn is_vertical(&self) -> bool {
        !self.dock.is_horizontal()
    }

    fn tray_taskbar_slot_geometry(&self, count: usize) -> TrayTaskbarSlotGeometry {
        let scale = self.monitor_scale.clamp(0.5, 4.0);
        let vertical = self.is_vertical();
        let suffix = if vertical {
            190.0
        } else {
            taskbar_tray_suffix_logical(
                !self.tray_notifications.is_empty(),
                self.battery.map(|(percent, _)| percent),
            ) + 16.0
        };
        let pitch_logical = if vertical { 40.0 } else { 32.0 };
        let edge = if vertical {
            self.monitor_rect.bottom as f32
        } else {
            self.monitor_rect.right as f32
        };
        let last_center = edge - suffix * scale;
        let pitch = (pitch_logical * scale).round().max(1.0) as i32;
        let first_center = if count == 0 {
            0
        } else {
            (last_center - (count - 1) as f32 * pitch_logical * scale).round() as i32
        };
        TrayTaskbarSlotGeometry {
            vertical,
            first_center,
            pitch,
            count,
            monitor: self.monitor_rect,
        }
    }

    fn ensure_taskbar_hwnd(&mut self) -> Option<isize> {
        if let Some(hwnd) = self.taskbar_hwnd
            && is_window_alive(hwnd)
        {
            return Some(hwnd);
        }
        let found = win_sysinfo::shell_windows::find_own_window_by_title(&format!(
            "WinShellTaskbar:{}:{}",
            self.monitor_rect.left, self.monitor_rect.top
        ));
        self.taskbar_hwnd = found;
        found
    }

    /// Outer hit/layout footprint for one taskbar button: 40x48 on a horizontal
    /// bar, transposed to 48x40 on a vertical (left/right) bar. Small taskbar
    /// size shrinks the thickness to 40px and the button long side to 36px.
    fn taskbar_thickness(&self) -> f32 {
        if self.taskbar_small {
            40.0
        } else {
            taskbar_h()
        }
    }

    fn taskbar_button_outer_size(&self) -> (f32, f32) {
        let thickness = self.taskbar_thickness();
        let long = (thickness - 8.0).max(32.0);
        if self.is_vertical() {
            (thickness, long)
        } else {
            (long, thickness)
        }
    }

    fn taskbar_button_inner_size(&self) -> f32 {
        if self.taskbar_small { 36.0 } else { 40.0 }
    }

    fn taskbar_icon_px(&self) -> u32 {
        let base = if self.taskbar_small { 20u32 } else { 24u32 };
        if self.small_icons_effective {
            base.saturating_sub(4).max(14)
        } else {
            base
        }
    }

    /// Resolves whether the current combine preference renders separate
    /// labelled window buttons and, for "never combine" on a tightly packed
    /// taskbar, the horizontal shrink factor applied to their desired widths.
    fn taskbar_combine_layout(&self) -> (bool, f32) {
        let vertical = self.is_vertical();
        let (outer_w, outer_h) = self.taskbar_button_outer_size();
        let icon_span = if vertical { outer_h } else { outer_w };
        let gap = 4.0;
        let mut fixed_width = icon_span + gap;
        if self.show_search_button {
            fixed_width += icon_span + gap;
        }
        if self.show_task_view_button {
            fixed_width += icon_span + gap;
        }
        let mut windows_width = 0.0;
        for app in &self.pinned_apps {
            let matching = app.matching_windows(&self.windows);
            if matching.is_empty() {
                fixed_width += icon_span + gap;
            } else {
                for window in matching {
                    windows_width += if vertical {
                        icon_span + gap
                    } else {
                        win_sysinfo::desktop_style::taskbar_labelled_button_width(
                            &taskbar_window_title_label(window),
                        ) + gap
                    };
                }
            }
        }
        for window in &self.windows {
            if self
                .pinned_apps
                .iter()
                .any(|app| app.window_matches_pinned_app(window))
            {
                continue;
            }
            windows_width += if vertical {
                icon_span + gap
            } else {
                win_sysinfo::desktop_style::taskbar_labelled_button_width(
                    &taskbar_window_title_label(window),
                ) + gap
            };
        }
        let bar_length_logical = if vertical {
            self.monitor_rect.height() as f32
        } else {
            self.monitor_rect.width() as f32
        } / self.monitor_scale.max(0.1);
        let available = (bar_length_logical
            - win_sysinfo::desktop_style::TASKBAR_CENTER_RESERVED_LOGICAL)
            .max(0.0);
        let total = fixed_width + windows_width;
        let separate = win_sysinfo::desktop_style::taskbar_use_separate_buttons(
            self.taskbar_combine_mode,
            total,
            available,
        );
        if !separate {
            return (false, 1.0);
        }
        let scale = if !vertical
            && self.taskbar_combine_mode == TaskbarButtonCombineMode::Never
            && total > available
            && windows_width > 0.0
        {
            let room = (available - fixed_width).max(0.0);
            (room / windows_width).clamp(0.55, 1.0)
        } else {
            1.0
        };
        (true, scale)
    }

    fn notification_badge_count_for_exe(&self, exe_path: Option<&Path>) -> u32 {
        if !self.show_badges || self.tray_notifications.is_empty() {
            return 0;
        }
        let Some(name) = exe_path
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
        else {
            return 0;
        };
        self.tray_notifications
            .iter()
            .filter(|item| {
                Path::new(&item.owner_exe)
                    .file_name()
                    .and_then(|owner| owner.to_str())
                    .is_some_and(|owner| owner.eq_ignore_ascii_case(name))
            })
            .count()
            .min(99) as u32
    }

    fn window_group_badge_count(&self, windows: &[ShellWindow]) -> u32 {
        windows
            .first()
            .map(|window| self.notification_badge_count_for_exe(window.exe_path.as_deref()))
            .unwrap_or(0)
    }

    fn pinned_badge_count(&self, app: &PinnedTaskbarApp) -> u32 {
        if !self.show_badges || self.tray_notifications.is_empty() {
            return 0;
        }
        let matching = app.matching_windows(&self.windows);
        if let Some(count) = matching
            .first()
            .map(|window| self.notification_badge_count_for_exe(window.exe_path.as_deref()))
            && count > 0
        {
            return count;
        }
        let Some(target) = app.target_exe_name.as_deref() else {
            return 0;
        };
        self.tray_notifications
            .iter()
            .filter(|item| {
                Path::new(&item.owner_exe)
                    .file_name()
                    .and_then(|owner| owner.to_str())
                    .is_some_and(|owner| owner.eq_ignore_ascii_case(target))
            })
            .count()
            .min(99) as u32
    }

    fn badge_bubble(count: u32) -> AnyElement {
        if count == 0 {
            return div().into_any_element();
        }
        div()
            .absolute()
            .top(px(2.0))
            .right(px(1.0))
            .min_w(px(14.0))
            .h(px(14.0))
            .px(px(3.0))
            .rounded(px(7.0))
            .bg(rgb(0xc42b1c))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(9.0))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0xffffff))
            .child(if count > 99 {
                "99+".to_string()
            } else {
                count.to_string()
            })
            .into_any_element()
    }

    fn hidden_tray_count(&self) -> usize {
        self.tray_icons
            .iter()
            .filter(|entry| !self.tray_visible_snapshot.contains(&tray_icon_key(entry)))
            .count()
    }

    fn ordered_tray_keys(&self, want_visible: bool) -> Vec<String> {
        sort_tray_icons_for_area(
            self.tray_icons.clone(),
            &self.tray_visible_snapshot,
            &self.tray_order_snapshot,
            want_visible,
        )
        .iter()
        .map(tray_icon_key)
        .collect()
    }

    fn tray_entry_flashing(&self, entry: &TrayIconEntry) -> bool {
        // Only `NIF_INFO` balloons use our local orange reminder; apps that flash
        // by swapping `hIcon` (WeChat) blink the icon itself without a color box.
        self.show_flashing && !entry.icon_blank && tray_entry_attention_active(entry, unix_ms())
    }

    fn window_is_flashing(&self, window: &ShellWindow) -> bool {
        self.show_flashing
            && self.flash_events.iter().any(|event| {
                event.hwnd == window.hwnd || window_matches_flash_exe(window, &event.exe_path)
            })
    }

    fn pinned_is_flashing(&self, app: &PinnedTaskbarApp) -> bool {
        if app
            .matching_windows(&self.windows)
            .iter()
            .any(|window| self.window_is_flashing(window))
        {
            return true;
        }
        let target = app.target_exe_name.as_deref();
        self.flash_events.iter().any(|event| {
            target.is_some_and(|name| {
                Path::new(&event.exe_path)
                    .file_name()
                    .and_then(|file| file.to_str())
                    .is_some_and(|file| file.eq_ignore_ascii_case(name))
            })
        })
    }

    fn window_group_is_flashing(&self, windows: &[ShellWindow]) -> bool {
        windows.iter().any(|window| self.window_is_flashing(window))
    }

    fn dismiss_flashes_for_windows(&mut self, windows: &[ShellWindow]) {
        for entry in &mut self.tray_icons {
            if windows.iter().any(|window| {
                (window.hwnd > 0 && window.hwnd as usize == entry.owner_hwnd)
                    || window_matches_flash_exe(window, &entry.owner_exe)
            }) {
                entry.attention_at_ms = 0;
            }
        }
        clear_tray_attention_for_windows(windows);
        for window in windows {
            if let Some(exe) = window.exe_path.as_deref().and_then(|path| path.to_str()) {
                clear_notifications_for_exe(exe);
                self.tray_notifications
                    .retain(|item| !item.owner_exe.eq_ignore_ascii_case(exe));
            }
        }
        if self.flash_events.is_empty() {
            return;
        }
        for event in &self.flash_events {
            let matched = windows.iter().any(|window| {
                window.hwnd == event.hwnd || window_matches_flash_exe(window, &event.exe_path)
            });
            if matched {
                clear_window_flash(event.hwnd);
            }
        }
        for window in windows {
            if let Some(exe) = window.exe_path.as_deref().and_then(|path| path.to_str()) {
                clear_flash_for_exe(exe);
            }
        }
        self.flash_events.retain(|event| {
            !windows.iter().any(|window| {
                window.hwnd == event.hwnd || window_matches_flash_exe(window, &event.exe_path)
            })
        });
    }

    fn dismiss_tray_attention(&mut self, entry: &TrayIconEntry) {
        clear_flash_for_tray_entry(entry, &mut self.flash_events);
        let key = tray_icon_key(entry);
        for item in &mut self.tray_icons {
            if tray_icon_key(item) == key {
                item.attention_at_ms = 0;
                clear_tray_message_fields(item);
            }
        }
    }

    fn taskbar_hwnd(&self) -> Option<isize> {
        self.taskbar_hwnd
    }

    /// Windows 11 chevron: shows the hidden tray icons (NOT Quick Settings).
    fn toggle_tray_overflow(&mut self, cx: &mut Context<Self>) {
        let Some(hwnd) = find_tray_overflow_window() else {
            return;
        };
        let visible = is_own_window_visible(hwnd);
        if visible {
            hide_tray_overflow_window();
            self.tray_overflow_open = false;
            tray_log("overflow hidden via=chevron");
            cx.notify();
            return;
        }
        let hidden = self.hidden_tray_count();
        if hidden == 0 {
            tray_log("overflow skipped reason=no-hidden-icons");
            return;
        }
        let mut shown = false;
        if let Some(taskbar_hwnd) = self.taskbar_hwnd() {
            // Center the flyout on the actual chevron slot rect (not the raw
            // cursor X, which may be at either edge of the button).
            let cursor = cursor_point().unwrap_or((0, 0));
            let (center_x, center_y) = chevron_rect_near(cursor)
                .map(|(l, t, r, b)| ((l + r) / 2, (t + b) / 2))
                .unwrap_or(cursor);
            let scale = if self.monitor_scale.is_finite() && self.monitor_scale > 0.25 {
                self.monitor_scale
            } else {
                1.0
            };
            let half_w = (16.0 * scale).round().max(1.0) as i32;
            let half_h = (20.0 * scale).round().max(1.0) as i32;
            shown = show_tray_overflow_at(
                taskbar_hwnd,
                hidden,
                center_x,
                center_y,
                half_w,
                half_h,
                "chevron",
            );
        }
        if shown {
            self.tray_overflow_open = true;
            cx.notify();
        }
    }

    /// Handles a taskbar button click. Uses the tracked last-active window so
    /// a second click minimizes it even when our taskbar window took foreground.
    fn toggle_taskbar_window(
        &mut self,
        hwnd: isize,
        label: &str,
        button_rect: Option<ScreenRect>,
        cx: &mut Context<Self>,
    ) {
        // UAC 后台提权的过渡对话框：点任务栏按钮必须用 SwitchToThisWindow
        // 唤醒 consent 去安全桌面弹提示，不能按普通窗口的激活/最小化切换。
        if win_sysinfo::shell_windows::is_uac_interim_window(hwnd) {
            win_sysinfo::shell_windows::raise_uac_interim_window(hwnd);
            return;
        }
        // Refresh live window flags before deciding. A click can arrive right
        // after a restore/activate; using the last rendered snapshot (up to a
        // tick old) misclassified the window and immediately minimized it.
        self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
        let live_window = self
            .windows
            .iter()
            .find(|window| window.hwnd == hwnd)
            .cloned();
        let clicked_windows: Vec<ShellWindow> = live_window.iter().cloned().collect();
        self.dismiss_flashes_for_windows(&clicked_windows);
        let minimized = live_window.as_ref().is_some_and(|window| window.minimized);
        let foreground = live_foreground_hwnd();
        let taskbar_holds_foreground = foreground != 0 && Some(foreground) == self.taskbar_hwnd;
        let cached_active = self.active_window == Some(hwnd) && !minimized;
        // A window toggles to minimized only when it really owns foreground,
        // or when our own taskbar took foreground during the click and the
        // cached last-app foreground points at this window. If a foreign
        // window or our desktop owns foreground, the click must activate.
        let active = !minimized
            && (foreground == hwnd
                || ((taskbar_holds_foreground || foreground == 0) && cached_active));
        let result = if active {
            match button_rect {
                Some(rect) => win_sysinfo::window_anim::minimize_to_taskbar(hwnd, rect)
                    .or_else(|_| minimize_shell_window(hwnd)),
                None => minimize_shell_window(hwnd),
            }
        } else if minimized {
            match button_rect {
                Some(rect) => win_sysinfo::window_anim::restore_from_taskbar(hwnd, rect)
                    .or_else(|_| toggle_shell_window(hwnd)),
                None => toggle_shell_window(hwnd),
            }
        } else {
            activate_shell_window(hwnd)
        };
        match result {
            Ok(()) => {
                self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
                if active {
                    self.active_window = None;
                    taskbar_log(&format!("taskbar-click action=minimize hwnd={hwnd}"));
                } else {
                    let foreground_after = live_foreground_hwnd();
                    if foreground_after == hwnd || foreground_after == 0 {
                        self.active_window = Some(hwnd);
                    } else if Some(foreground_after) == self.taskbar_hwnd {
                        // Foreground did not visibly move to the app (e.g. the
                        // handoff was denied). Keep the cache off this hwnd so
                        // the next click retries activation rather than
                        // minimizing a window that never came to front.
                        if self.active_window == Some(hwnd) {
                            self.active_window = None;
                        }
                    } else if let Some(other) = self
                        .windows
                        .iter()
                        .find(|window| window.hwnd == foreground_after && !window.minimized)
                        .map(|window| window.hwnd)
                    {
                        self.active_window = Some(other);
                    } else {
                        self.active_window = None;
                    }
                    taskbar_log(&format!(
                        "taskbar-click action={} hwnd={hwnd} minimized={} fg_before={foreground} fg_after={foreground_after} cached={cached_active}",
                        if minimized { "restore" } else { "activate" },
                        minimized
                    ));
                }
                cx.notify();
            }
            Err(code) => {
                self.set_status(win_locale::tr_format!(
                    "无法切换窗口（错误 {code}）：{label}"
                ));
                cx.notify();
            }
        }
    }

    fn show_preview(&mut self, window: &ShellWindow, anchor_x: f32) {
        self.show_preview_group(std::slice::from_ref(window), anchor_x);
    }

    fn taskbar_label_hover(
        &self,
        key: &str,
        label: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        let key = key.to_string();
        let monitor = self.monitor_rect;
        let scale = self.monitor_scale;
        let dock = self.dock;
        cx.listener(
            move |_this: &mut Self, hovered: &bool, _: &mut Window, _: &mut Context<Self>| {
                if *hovered {
                    taskbar_tooltip_show(key.clone(), label.clone(), monitor, scale, dock);
                } else {
                    tray_tooltip_hide(&key);
                }
            },
        )
    }

    fn show_preview_group(&mut self, windows: &[ShellWindow], anchor_x: f32) {
        clear_taskbar_label_tooltip();
        let group: Vec<&ShellWindow> = windows
            .iter()
            .filter(|window| is_window_alive(window.hwnd))
            .take(MAX_PREVIEW_CARDS)
            .collect();
        let Some(first) = group.first().copied() else {
            self.hide_preview_now("window_gone");
            return;
        };
        let siblings: Vec<(isize, String)> = group
            .iter()
            .map(|window| (window.hwnd, window.title.clone()))
            .collect();
        let owner_taskbar = self.ensure_taskbar_hwnd().unwrap_or(0);
        let mut state = self.preview.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(existing) = state.target.as_mut()
            && let Some(active) = group.iter().find(|window| window.hwnd == existing.hwnd)
        {
            existing.anchor_x = anchor_x;
            existing.monitor_rect = self.monitor_rect;
            existing.scale = self.monitor_scale;
            existing.title = active.title.clone();
            existing.exe_path = active.exe_path.clone();
            existing.siblings = siblings;
            state.owner_taskbar = owner_taskbar;
            state.mark_taskbar_hover();
            return;
        }
        let target = PreviewTarget {
            hwnd: first.hwnd,
            title: first.title.clone(),
            exe_path: first.exe_path.clone(),
            anchor_x,
            monitor_rect: self.monitor_rect,
            scale: self.monitor_scale,
            siblings,
        };
        let line = format!(
            "hover hwnd={} title=\"{}\" siblings={} anchor={anchor_x:.0}",
            target.hwnd,
            sanitize_log_text(&target.title),
            target.siblings.len()
        );
        *state = PreviewShared {
            target: Some(target),
            owner_taskbar,
            png_for: first.hwnd,
            taskbar_hovered: true,
            ..Default::default()
        };
        drop(state);
        preview_log(&line);
    }

    fn schedule_hide_preview(&self, reason: &str) {
        let now = Instant::now();
        let was_hovered = {
            let mut state = self.preview.lock().unwrap_or_else(|err| err.into_inner());
            state.hover_leave_taskbar(now, PREVIEW_LEAVE_GRACE)
        };
        if was_hovered && reason != "blank" {
            preview_log(&format!("hover_leave reason={reason}"));
        }
    }

    fn hide_preview_now(&self, reason: &str) {
        let changed = {
            let mut state = self.preview.lock().unwrap_or_else(|err| err.into_inner());
            state.clear_target()
        };
        if changed {
            preview_log(&format!("hover_end reason={reason}"));
        }
    }

    fn clear_preview_if_gone(&self, windows: &[ShellWindow]) {
        let mut state = self.preview.lock().unwrap_or_else(|err| err.into_inner());
        let gone = state.target.as_ref().is_some_and(|target| {
            let group: Vec<isize> = if target.siblings.is_empty() {
                vec![target.hwnd]
            } else {
                target.siblings.iter().map(|(hwnd, _)| *hwnd).collect()
            };
            !group
                .iter()
                .any(|hwnd| windows.iter().any(|window| window.hwnd == *hwnd))
        });
        if gone {
            state.clear_target();
            drop(state);
            preview_log("hover_end reason=window_gone");
        }
    }

    fn toggle_quick_panel(&mut self, cx: &mut Context<Self>) {
        self.toggle_tray_panel(TrayPanelMode::QuickSettings, cx);
    }

    fn toggle_calendar_panel(&mut self, cx: &mut Context<Self>) {
        self.toggle_tray_panel(TrayPanelMode::Calendar, cx);
    }

    fn toggle_tray_panel(&mut self, mode: TrayPanelMode, cx: &mut Context<Self>) {
        let Some(hwnd) = find_tray_panel_window(mode) else {
            self.set_status(match mode {
                TrayPanelMode::QuickSettings => win_locale::tr("快速设置面板尚未就绪"),
                TrayPanelMode::Calendar => win_locale::tr("通知与日历面板尚未就绪"),
            });
            cx.notify();
            return;
        };
        // Windows 11 opens the flyout anchored to the taskbar of the monitor
        // whose tray button was clicked. Move the flyout there before showing
        // it instead of always using the primary screen.
        let scale = self.monitor_scale.max(0.25);
        let logical_monitor = local_logical_rect(self.monitor_rect, ScreenRect::default(), scale);
        let panel_h_logical = adaptive_panel_height_for(logical_monitor, mode.desired_height());
        let panel_w_phys = to_physical(PANEL_W, scale);
        let panel_h_phys = to_physical(panel_h_logical, scale);
        let gap_phys = to_physical(8.0, scale);
        let margin_phys = to_physical(12.0, scale);
        let bar_phys = to_physical(taskbar_h(), scale);
        let panel_left = match self.dock {
            DockEdge::Left => self.monitor_rect.left + bar_phys + gap_phys,
            DockEdge::Right => (self.monitor_rect.right - bar_phys - gap_phys - panel_w_phys)
                .max(self.monitor_rect.left),
            _ => (self.monitor_rect.right - panel_w_phys - margin_phys).max(self.monitor_rect.left),
        };
        let panel_top = match self.dock {
            DockEdge::Top => self.monitor_rect.top + bar_phys + gap_phys,
            DockEdge::Bottom => (self.monitor_rect.bottom - bar_phys - panel_h_phys - gap_phys)
                .max(self.monitor_rect.top),
            DockEdge::Left | DockEdge::Right => {
                (self.monitor_rect.bottom - panel_h_phys - margin_phys).max(self.monitor_rect.top)
            }
        };
        // Measure the live popup frame so relocation stays exact at any DPI
        // (GPUI centres the native frame padding around the client rect).
        let Some(metrics) = own_window_metrics(hwnd) else {
            self.set_status(match mode {
                TrayPanelMode::QuickSettings => win_locale::tr("无法读取快速设置窗口边框"),
                TrayPanelMode::Calendar => win_locale::tr("无法读取通知与日历窗口边框"),
            });
            cx.notify();
            return;
        };
        let outer_w = panel_w_phys + metrics.frame_w;
        let outer_h = panel_h_phys + metrics.frame_h;
        let frame_changed = metrics.client_w != panel_w_phys || metrics.client_h != panel_h_phys;
        let target_x = panel_left - metrics.left_offset;
        let target_y = panel_top - metrics.top_offset;
        let tolerance = to_physical(8.0, scale).max(8);
        let visible = is_own_window_visible(hwnd);
        let on_target = own_window_rect(hwnd).is_some_and(|rect| {
            (rect.left - target_x).abs() <= tolerance
                && (rect.top - target_y).abs() <= tolerance
                && (rect.width() - outer_w).abs() <= tolerance
                && (rect.height() - outer_h).abs() <= tolerance
        });
        let log_key = mode.log_key();
        if visible && on_target {
            match set_own_window_visible(hwnd, false) {
                Ok(()) => {
                    self.set_status(match mode {
                        TrayPanelMode::QuickSettings => win_locale::tr("已关闭快速设置"),
                        TrayPanelMode::Calendar => win_locale::tr("已关闭通知与日历"),
                    });
                    quick_log(&format!("{log_key}=hidden via=taskbar"));
                }
                Err(code) => self.set_status(match mode {
                    TrayPanelMode::QuickSettings => {
                        win_locale::tr_format!("无法关闭快速设置面板（错误 {code}）")
                    }
                    TrayPanelMode::Calendar => {
                        win_locale::tr_format!("无法关闭通知与日历面板（错误 {code}）")
                    }
                }),
            }
        } else {
            // Only one tray flyout may be open at a time, matching Windows 11.
            if let Some(other) = find_tray_panel_window(mode.opposite())
                && is_own_window_visible(other)
            {
                let _ = set_own_window_visible(other, false);
                quick_log(&format!(
                    "{}=hidden via=other-panel",
                    mode.opposite().log_key()
                ));
            }
            let moved = if frame_changed {
                resize_own_window(hwnd, outer_w, outer_h)
                    .and_then(|_| move_own_window_position(hwnd, target_x, target_y))
            } else {
                move_own_window_position(hwnd, target_x, target_y)
            };
            let shown = if visible {
                Ok(())
            } else {
                set_own_window_visible(hwnd, true)
            };
            match (moved, shown) {
                (Ok(()), Ok(())) => {
                    if visible {
                        self.set_status(match mode {
                            TrayPanelMode::QuickSettings => win_locale::tr("已移动快速设置"),
                            TrayPanelMode::Calendar => win_locale::tr("已移动通知与日历"),
                        });
                        quick_log(&format!(
                            "{log_key}=moved via=taskbar monitor={},{},{},{}",
                            self.monitor_rect.left,
                            self.monitor_rect.top,
                            self.monitor_rect.width(),
                            self.monitor_rect.height()
                        ));
                    } else {
                        self.set_status(match mode {
                            TrayPanelMode::QuickSettings => win_locale::tr("已打开快速设置"),
                            TrayPanelMode::Calendar => win_locale::tr("已打开通知与日历"),
                        });
                        quick_log(&format!(
                            "{log_key}=shown via=taskbar monitor={},{},{},{}",
                            self.monitor_rect.left,
                            self.monitor_rect.top,
                            self.monitor_rect.width(),
                            self.monitor_rect.height()
                        ));
                    }
                }
                (Err(code), _) => {
                    self.set_status(match mode {
                        TrayPanelMode::QuickSettings => {
                            win_locale::tr_format!("无法定位快速设置面板（错误 {code}）")
                        }
                        TrayPanelMode::Calendar => {
                            win_locale::tr_format!("无法定位通知与日历面板（错误 {code}）")
                        }
                    });
                }
                (_, Err(code)) => {
                    self.set_status(match mode {
                        TrayPanelMode::QuickSettings => {
                            win_locale::tr_format!("无法打开快速设置面板（错误 {code}）")
                        }
                        TrayPanelMode::Calendar => {
                            win_locale::tr_format!("无法打开通知与日历面板（错误 {code}）")
                        }
                    });
                }
            }
        }
        cx.notify();
    }

    fn set_status(&mut self, message: impl Into<String>) {
        let message = message.into();
        // The taskbar no longer paints a transient status strip (Windows 11
        // has none); keep the message in the diagnostic log instead.
        taskbar_log(&format!("status: {}", sanitize_log_text(&message)));
        self.status = Some((message, Instant::now()));
    }

    fn start_button_click(&mut self, cx: &mut Context<Self>) {
        let scale = if self.monitor_scale.is_finite() && self.monitor_scale > 0.25 {
            self.monitor_scale
        } else {
            1.0
        };
        if win_sysinfo::shell_host::toggle_existing_start_on_monitor(
            self.monitor_rect,
            scale,
            self.dock,
        ) {
            taskbar_log(&format!(
                "start-click existing monitor={},{},{},{}",
                self.monitor_rect.left,
                self.monitor_rect.top,
                self.monitor_rect.width(),
                self.monitor_rect.height()
            ));
            self.set_status(win_locale::tr("已切换开始菜单"));
            cx.notify();
            return;
        }
        let now = Instant::now();
        if self
            .start_pressed_at
            .is_some_and(|at| now.duration_since(at) < Duration::from_millis(1500))
        {
            return;
        }
        let Ok(current) = std::env::current_exe() else {
            self.set_status(win_locale::tr("无法定位 shell 可执行文件"));
            cx.notify();
            return;
        };
        self.start_pressed_at = Some(now);
        let monitor_arg = format!(
            "{},{},{},{},{}",
            self.monitor_rect.left,
            self.monitor_rect.top,
            self.monitor_rect.right,
            self.monitor_rect.bottom,
            scale
        );
        taskbar_log(&format!("start-click spawn monitor={monitor_arg}"));
        match hidden_command(&current)
            .arg("start")
            .arg("--tray")
            .arg("--no-tray-icon")
            .arg("--monitor")
            .arg(&monitor_arg)
            .spawn()
        {
            Ok(_) => self.set_status(win_locale::tr("正在打开开始菜单")),
            Err(err) => self.set_status(win_locale::tr_format!("无法启动开始菜单：{err}")),
        }
        cx.notify();
    }

    /// Right-click on Start opens the Windows 11 Win+X menu (Installed apps,
    /// Terminal, Settings, File Explorer, Search, Run, Power, Desktop, Lock
    /// and the classic administrative tools).
    fn start_button_right_click(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.taskbar_hwnd() else {
            self.set_status(win_locale::tr("无法定位任务栏窗口"));
            cx.notify();
            return;
        };
        let scale = if self.monitor_scale.is_finite() && self.monitor_scale > 0.25 {
            self.monitor_scale
        } else {
            1.0
        };
        let taskbar_top = own_window_rect(owner)
            .map(|rect| rect.top)
            .unwrap_or(self.monitor_rect.bottom - to_physical(self.taskbar_thickness(), scale));
        let cursor_x = cursor_point()
            .map(|(x, _)| x)
            .unwrap_or(self.monitor_rect.left + (self.monitor_rect.width() / 2));
        let min_x = self.monitor_rect.left + to_physical(8.0, scale);
        let max_x = (self.monitor_rect.right - to_physical(260.0, scale)).max(min_x);
        let anchor_x = cursor_x.clamp(min_x, max_x);
        let anchor_y = taskbar_top - to_physical(8.0, scale);
        taskbar_log(&format!(
            "start-context-menu open anchor={anchor_x},{anchor_y} owner={owner}"
        ));
        // Show the native Win+X popup on a background thread. TrackPopupMenuEx
        // is a modal message pump; running it inside this GPUI mouse-down
        // callback can re-enter the taskbar window procedure while GPUI holds
        // its App borrow and abort the host process (desktop goes black).
        cx.spawn(async move |this, cx| {
            let action = cx
                .background_spawn(async move {
                    win_sysinfo::winx_menu::show_win_x_menu(anchor_x, anchor_y)
                })
                .await;
            taskbar_log(&format!("start-context-menu selected={action:?}"));
            let _ = this.update(cx, |this, cx| {
                if let Some(action) = action {
                    this.run_winx_action(action, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_winx_action(
        &mut self,
        action: win_sysinfo::winx_menu::WinXAction,
        cx: &mut Context<Self>,
    ) {
        use win_sysinfo::winx_menu::WinXAction as A;
        let result: Result<(), String> = match action {
            A::InstalledApps => win_sysinfo::settings_launcher::spawn_settings_app("apps")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::Settings => win_sysinfo::settings_launcher::spawn_settings_app("home")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::SystemAbout => win_sysinfo::settings_launcher::spawn_settings_app("about")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::FileExplorer => spawn_win_files_flag("--this-pc"),
            A::TaskManager => spawn_mode("taskmgr"),
            A::Search => {
                self.search_button_click(cx);
                Ok(())
            }
            A::Desktop => win_sysinfo::shell_host::toggle_show_desktop()
                .map(|_| ())
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::Terminal => win_sysinfo::launch_new_task("wt.exe")
                .or_else(|_| win_sysinfo::launch_new_task("powershell.exe"))
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::TerminalAdmin => {
                // UAC consent can block for an unbounded time; detach it so
                // the Win+X handler never stalls taskbar/UI input.
                std::thread::spawn(|| {
                    let _ = win_sysinfo::open_path_as_admin(Path::new("wt.exe"))
                        .or_else(|_| win_sysinfo::open_path_as_admin(Path::new("powershell.exe")));
                });
                Ok(())
            }
            // Do not launch `explorer.exe shell:::{...}` here: while WinShell
            // has taken over, IFEO redirects explorer.exe to the WinShell
            // launcher, so the Run dialog would never open. Use the same
            // shell32 RunDialog entry point as the Win+R hotkey.
            A::Run => win_sysinfo::launch_background_task("rundll32.exe shell32.dll,#61")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::Lock => {
                win_sysinfo::launch_background_task("rundll32.exe user32.dll,LockWorkStation")
                    .map_err(|code| win_locale::tr_format!("错误 {code}"))
            }
            A::SignOut => win_sysinfo::launch_background_task("shutdown.exe /l")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::Sleep => win_sysinfo::launch_background_task(
                "rundll32.exe powrprof.dll,SetSuspendState 0,1,0",
            )
            .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::Shutdown => win_sysinfo::launch_background_task("shutdown.exe /s /t 0")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::Restart => win_sysinfo::launch_background_task("shutdown.exe /r /t 0")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::DeviceManager => win_sysinfo::launch_background_task("devmgmt.msc")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::NetworkConnections => win_sysinfo::launch_background_task("ncpa.cpl")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::DiskManagement => win_sysinfo::launch_background_task("diskmgmt.msc")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::ComputerManagement => win_sysinfo::launch_background_task("compmgmt.msc")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
            A::PowerOptions => win_sysinfo::launch_background_task("powercfg.cpl")
                .map_err(|code| win_locale::tr_format!("错误 {code}")),
        };
        match result {
            Ok(()) => taskbar_log(&format!("winx action={action:?} ok=true")),
            Err(err) => {
                taskbar_log(&format!("winx action={action:?} ok=false err=\"{err}\""));
                self.set_status(win_locale::tr_format!("无法执行开始菜单选项：{err}"));
            }
        }
    }

    /// Taskbar Search button: reveal the running Start menu on its search
    /// page, or launch `win-start --tray --search` when it is not running.
    fn search_button_click(&mut self, cx: &mut Context<Self>) {
        let scale = if self.monitor_scale.is_finite() && self.monitor_scale > 0.25 {
            self.monitor_scale
        } else {
            1.0
        };
        if win_sysinfo::shell_host::request_existing_start_search_on_monitor(
            self.monitor_rect,
            scale,
            self.dock,
        ) {
            taskbar_log("search-click target=existing");
            cx.notify();
            return;
        }
        let now = Instant::now();
        if self
            .start_pressed_at
            .is_some_and(|at| now.duration_since(at) < Duration::from_millis(1500))
        {
            return;
        }
        let Ok(current) = std::env::current_exe() else {
            self.set_status(win_locale::tr("无法定位 shell 可执行文件"));
            cx.notify();
            return;
        };
        self.start_pressed_at = Some(now);
        let monitor_arg = format!(
            "{},{},{},{},{}",
            self.monitor_rect.left,
            self.monitor_rect.top,
            self.monitor_rect.right,
            self.monitor_rect.bottom,
            scale
        );
        taskbar_log(&format!(
            "search-click target=spawn exe=\"{}\" monitor={monitor_arg}",
            current.display()
        ));
        match hidden_command(&current)
            .arg("start")
            .arg("--tray")
            .arg("--no-tray-icon")
            .arg("--search")
            .arg("--monitor")
            .arg(&monitor_arg)
            .spawn()
        {
            Ok(_) => self.set_status(win_locale::tr("正在打开搜索")),
            Err(err) => self.set_status(win_locale::tr_format!("无法启动搜索：{err}")),
        }
        cx.notify();
    }

    fn taskbar_menu_anchor(&self, relative_x: f32, relative_y: f32) -> Option<(i32, i32)> {
        let owner_title = format!(
            "WinShellTaskbar:{}:{}",
            self.monitor_rect.left, self.monitor_rect.top
        );
        let owner = win_sysinfo::shell_windows::find_own_window_by_title(&owner_title)?;
        let window_rect = own_window_rect(owner)?;
        Some((
            window_rect.left + relative_x.round() as i32,
            window_rect.top + relative_y.round() as i32,
        ))
    }

    fn show_pinned_menu(
        &mut self,
        app: &PinnedTaskbarApp,
        relative_x: f32,
        relative_y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some((screen_x, screen_y)) = self.taskbar_menu_anchor(relative_x, relative_y) else {
            self.set_status(win_locale::tr("无法定位任务栏窗口"));
            cx.notify();
            return;
        };
        let matching: Vec<ShellWindow> = self
            .windows
            .iter()
            .filter(|window| app.window_matches_pinned_app(window))
            .cloned()
            .collect();
        let titles: Vec<String> = matching.iter().map(|window| window.title.clone()).collect();
        taskbar_log(&format!(
            "pinned-menu open label=\"{}\" windows={} titles={:?} anchor={screen_x},{screen_y}",
            sanitize_log_text(&app.label),
            titles.len(),
            titles
        ));
        self.hide_preview_now("context_menu");
        // Show the native popup on a background thread (its own modal loop
        // must not re-enter the GPUI taskbar window procedure; doing so while
        // GPUI borrows its App state aborts the host and blanks the desktop).
        let app = app.clone();
        cx.spawn(async move |this, cx| {
            let menu_titles = titles.clone();
            let action = cx
                .background_spawn(async move {
                    show_taskbar_pinned_menu(screen_x, screen_y, &menu_titles)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_pinned_menu_action(&app, action, &matching, cx);
            });
        })
        .detach();
    }

    fn apply_pinned_menu_action(
        &mut self,
        app: &PinnedTaskbarApp,
        action: Option<TaskbarPinnedMenuAction>,
        matching: &[ShellWindow],
        cx: &mut Context<Self>,
    ) {
        match action {
            Some(TaskbarPinnedMenuAction::ActivateWindow(index)) => {
                if let Some(window) = matching.get(index) {
                    let hwnd = window.hwnd;
                    let title = sanitize_log_text(&window.title);
                    match activate_shell_window(hwnd) {
                        Ok(()) => {
                            taskbar_log(&format!(
                                "pinned-menu activate index={index} hwnd={hwnd} title=\"{title}\""
                            ));
                        }
                        Err(code) => {
                            taskbar_log(&format!(
                                "pinned-menu activate error={code} index={index} hwnd={hwnd}"
                            ));
                            self.set_status(win_locale::tr_format!(
                                "无法切换到窗口（错误 {code}）"
                            ));
                        }
                    }
                }
            }
            Some(TaskbarPinnedMenuAction::NewWindow) => {
                taskbar_log(&format!("pinned-menu new-window label=\"{}\"", app.label));
                if app.is_explorer {
                    if let Err(err) = spawn_win_files_flag("--this-pc") {
                        self.set_status(win_locale::tr_format!("无法打开新窗口：{err}"));
                    }
                } else {
                    self.launch_pinned_shortcut(app.label.clone(), app.shortcut.clone(), cx);
                }
            }
            Some(TaskbarPinnedMenuAction::Unpin) => {
                match win_sysinfo::desktop_style::unpin_taskbar_shortcut(&app.shortcut) {
                    Ok(()) => {
                        taskbar_log(&format!(
                            "pinned-menu unpin ok=true label=\"{}\" shortcut=\"{}\"",
                            app.label,
                            app.shortcut.display()
                        ));
                        self.pinned_apps
                            .retain(|item| item.shortcut != app.shortcut);
                        self.set_status(win_locale::tr_format!(
                            "已从任务栏取消固定：{}",
                            app.label
                        ));
                    }
                    Err(code) => {
                        taskbar_log(&format!(
                            "pinned-menu unpin ok=false label=\"{}\" err={code}",
                            app.label
                        ));
                        self.set_status(win_locale::tr_format!("取消固定失败（错误 {code}）"));
                    }
                }
            }
            Some(TaskbarPinnedMenuAction::CloseWindow) => {
                let mut closed = 0usize;
                for window in matching {
                    match close_shell_window(window.hwnd) {
                        Ok(()) => closed += 1,
                        Err(code) => {
                            taskbar_log(&format!(
                                "pinned-menu close error={code} hwnd={} title=\"{}\"",
                                window.hwnd,
                                sanitize_log_text(&window.title)
                            ));
                        }
                    }
                }
                taskbar_log(&format!(
                    "pinned-menu close-all attempted={} ok={} label=\"{}\"",
                    matching.len(),
                    closed,
                    sanitize_log_text(&app.label)
                ));
                self.hide_preview_now("close_all");
            }
            None => {
                taskbar_log(&format!(
                    "pinned-menu closed cancelled=true label=\"{}\"",
                    app.label
                ));
            }
        }
        self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
        cx.notify();
    }

    fn show_taskbar_menu_at(&mut self, relative_x: f32, relative_y: f32, cx: &mut Context<Self>) {
        let Some((screen_x, screen_y)) = self.taskbar_menu_anchor(relative_x, relative_y) else {
            self.set_status(win_locale::tr("无法定位任务栏窗口"));
            cx.notify();
            return;
        };
        taskbar_log(&format!("taskbar-menu open anchor={screen_x},{screen_y}"));
        self.hide_preview_now("context_menu");
        // Native popup menus run a modal loop; build them on a background
        // thread so they can never re-enter the GPUI taskbar window procedure.
        cx.spawn(async move |this, cx| {
            let action = cx
                .background_spawn(async move { show_taskbar_context_menu(screen_x, screen_y) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_taskbar_menu_action(action, cx);
            });
        })
        .detach();
    }

    fn apply_taskbar_menu_action(
        &mut self,
        action: Option<TaskbarContextMenuAction>,
        cx: &mut Context<Self>,
    ) {
        match action {
            Some(TaskbarContextMenuAction::TaskManager) => {
                if self.dry_run_open {
                    taskbar_log("taskbar-menu action=taskmanager ok=true dry_run=true");
                    self.set_status(win_locale::tr("已打开任务管理器（演练）"));
                } else {
                    let result = spawn_mode("taskmgr").or_else(|sibling_err| {
                        win_sysinfo::launch_new_task("taskmgr.exe").map_err(|code| {
                            win_locale::tr_format!("{sibling_err}；系统任务管理器错误 {code}")
                        })
                    });
                    match result {
                        Ok(()) => taskbar_log("taskbar-menu action=taskmanager ok=true"),
                        Err(err) => {
                            let err = sanitize_log_text(&err);
                            taskbar_log(&format!(
                                "taskbar-menu action=taskmanager ok=false err=\"{err}\""
                            ));
                            self.set_status(win_locale::tr_format!("无法打开任务管理器：{err}"));
                        }
                    }
                }
            }
            Some(TaskbarContextMenuAction::TaskbarSettings) => {
                if self.dry_run_open {
                    taskbar_log("taskbar-menu action=taskbar-settings ok=true dry_run=true");
                    self.set_status(win_locale::tr("已打开任务栏设置（演练）"));
                } else {
                    taskbar_log("taskbar-menu action=taskbar-settings ok=opening");
                    match win_sysinfo::settings_launcher::open_settings_uri("ms-settings:taskbar") {
                        Ok(()) => taskbar_log("taskbar-menu action=taskbar-settings ok=true"),
                        Err(code) => {
                            taskbar_log(&format!(
                                "taskbar-menu action=taskbar-settings ok=false err={code}"
                            ));
                            self.set_status(win_locale::tr_format!(
                                "无法打开任务栏设置（错误 {code}）"
                            ));
                        }
                    }
                }
            }
            None => {
                taskbar_log("taskbar-menu cancelled=true");
            }
        }
        cx.notify();
    }

    /// Opens the Win11-style right-click menu for a tray system icon on a
    /// background thread. The native `TrackPopupMenuEx` loop must never run on
    /// the GPUI thread.
    fn show_tray_menu_at(
        &mut self,
        kind: TrayIconKind,
        relative_x: f32,
        relative_y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some((screen_x, screen_y)) = self.taskbar_menu_anchor(relative_x, relative_y) else {
            self.set_status(win_locale::tr("无法定位任务栏窗口"));
            cx.notify();
            return;
        };
        self.hide_preview_now("tray_menu");
        cx.spawn(async move |this, cx| {
            let action = cx
                .background_spawn(async move { show_tray_icon_menu(kind, screen_x, screen_y) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_tray_menu_action(action, cx);
            });
        })
        .detach();
    }

    fn apply_tray_menu_action(
        &mut self,
        action: Option<TrayIconMenuAction>,
        cx: &mut Context<Self>,
    ) {
        let Some(action) = action else {
            taskbar_log("tray-menu cancelled=true");
            return;
        };
        let (page, label) = match action {
            TrayIconMenuAction::NetworkSettings => {
                ("network", win_locale::tr("网络和 Internet 设置"))
            }
            TrayIconMenuAction::SoundSettings => ("sound", win_locale::tr("声音设置")),
            TrayIconMenuAction::PowerSettings => ("system", win_locale::tr("电源和电池")),
            TrayIconMenuAction::DateTimeSettings => ("timelanguage", win_locale::tr("日期和时间")),
            TrayIconMenuAction::TaskbarSettings => ("taskbar", win_locale::tr("任务栏设置")),
        };
        if self.dry_run_open {
            taskbar_log(&format!("tray-menu page={page} ok=true dry_run=true"));
            self.set_status(win_locale::tr_format!("已打开{label}（演练）"));
        } else {
            match win_sysinfo::settings_launcher::spawn_settings_app(page) {
                Ok(()) => taskbar_log(&format!("tray-menu page={page} ok=true")),
                Err(code) => {
                    taskbar_log(&format!("tray-menu page={page} ok=false err={code}"));
                    self.set_status(win_locale::tr_format!("无法打开{label}（错误 {code}）"));
                }
            }
        }
        cx.notify();
    }

    fn reload_pinned_apps(&mut self) {
        let mut apps: Vec<PinnedTaskbarApp> =
            win_sysinfo::desktop_style::pinned_taskbar_shortcuts()
                .into_iter()
                .map(PinnedTaskbarApp::from_shortcut)
                .collect();
        apply_saved_pinned_order(&mut apps);
        self.pinned_apps = apps;
    }

    fn show_window_group_menu(
        &mut self,
        windows: Vec<ShellWindow>,
        relative_x: f32,
        relative_y: f32,
        cx: &mut Context<Self>,
    ) {
        let Some((screen_x, screen_y)) = self.taskbar_menu_anchor(relative_x, relative_y) else {
            self.set_status(win_locale::tr("无法定位任务栏窗口"));
            cx.notify();
            return;
        };
        if windows.is_empty() {
            return;
        }
        let titles: Vec<String> = windows.iter().map(|window| window.title.clone()).collect();
        taskbar_log(&format!(
            "window-menu open windows={} titles={:?} anchor={screen_x},{screen_y}",
            titles.len(),
            titles
        ));
        self.hide_preview_now("context_menu");
        cx.spawn(async move |this, cx| {
            let menu_titles = titles.clone();
            let action = cx
                .background_spawn(async move {
                    show_taskbar_window_menu(screen_x, screen_y, &menu_titles)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_window_group_menu_action(&windows, action, cx);
            });
        })
        .detach();
    }

    fn apply_window_group_menu_action(
        &mut self,
        windows: &[ShellWindow],
        action: Option<TaskbarWindowMenuAction>,
        cx: &mut Context<Self>,
    ) {
        match action {
            Some(TaskbarWindowMenuAction::ActivateWindow(index)) => {
                if let Some(window) = windows.get(index) {
                    let hwnd = window.hwnd;
                    let title = sanitize_log_text(&window.title);
                    match activate_shell_window(hwnd) {
                        Ok(()) => taskbar_log(&format!(
                            "window-menu activate index={index} hwnd={hwnd} title=\"{title}\""
                        )),
                        Err(code) => {
                            taskbar_log(&format!(
                                "window-menu activate error={code} index={index} hwnd={hwnd}"
                            ));
                            self.set_status(win_locale::tr_format!(
                                "无法切换到窗口（错误 {code}）"
                            ));
                        }
                    }
                }
            }
            Some(TaskbarWindowMenuAction::PinToTaskbar) => {
                let exe = windows.iter().find_map(|window| window.exe_path.clone());
                let primary = windows.first();
                let is_shell_exe = exe
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.eq_ignore_ascii_case("win-shell.exe"));
                let shell_mode = is_shell_exe
                    .then(|| primary.and_then(win_sysinfo::shell_windows::shell_window_mode))
                    .flatten();
                let arguments = shell_mode
                    .and_then(win_sysinfo::shell_windows::shell_mode_shortcut_arguments)
                    .unwrap_or("");
                let display_stem = match shell_mode {
                    Some("files") => Some(win_locale::tr("WinShell 文件资源管理器")),
                    Some("taskmgr") => Some(win_locale::tr("WinShell 任务管理器")),
                    Some("settings") => Some(win_locale::tr("WinShell 设置")),
                    Some("island") => Some(win_locale::tr("WinShell 灵动岛")),
                    _ => None,
                };
                let pin_result = match exe {
                    Some(_) if is_shell_exe && shell_mode.is_none() => {
                        self.set_status(win_locale::tr("无法固定：未识别的 WinShell 窗口模式"));
                        None
                    }
                    Some(exe) => Some((
                        exe.clone(),
                        win_sysinfo::desktop_style::pin_taskbar_shortcut(
                            &exe,
                            arguments,
                            display_stem,
                        ),
                    )),
                    None => {
                        self.set_status(win_locale::tr("无法固定：未找到应用的可执行文件路径"));
                        None
                    }
                };
                if let Some((exe, result)) = pin_result {
                    match result {
                        Ok(shortcut) => {
                            taskbar_log(&format!(
                                "window-menu pin ok=true exe=\"{}\" args=\"{}\" shortcut=\"{}\"",
                                exe.display(),
                                arguments,
                                shortcut.display()
                            ));
                            self.reload_pinned_apps();
                            let label = primary
                                .map(|window| window.title.clone())
                                .unwrap_or_default();
                            self.set_status(win_locale::tr_format!("已固定到任务栏：{label}"));
                        }
                        Err(code) => {
                            taskbar_log(&format!(
                                "window-menu pin ok=false exe=\"{}\" err={code}",
                                exe.display()
                            ));
                            self.set_status(win_locale::tr_format!(
                                "固定到任务栏失败（错误 {code}）"
                            ));
                        }
                    }
                }
            }
            Some(TaskbarWindowMenuAction::CloseWindow) => {
                let mut closed = 0usize;
                for window in windows {
                    match close_shell_window(window.hwnd) {
                        Ok(()) => closed += 1,
                        Err(code) => {
                            taskbar_log(&format!(
                                "window-menu close error={code} hwnd={} title=\"{}\"",
                                window.hwnd,
                                sanitize_log_text(&window.title)
                            ));
                        }
                    }
                }
                taskbar_log(&format!(
                    "window-menu close attempted={} ok={}",
                    windows.len(),
                    closed
                ));
                self.hide_preview_now("close_window");
            }
            None => {
                taskbar_log("window-menu closed cancelled=true");
            }
        }
        self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
        cx.notify();
    }

    /// Toggles a taskbar button that may represent several windows of the
    /// same app (Windows 11 default "combine taskbar buttons"): clicking an
    /// active group minimizes all its windows; otherwise the next window is
    /// restored/activated. Single-window groups keep the exact per-hwnd
    /// restore/minimize animation anchor behaviour.
    fn toggle_window_group(
        &mut self,
        windows: &[ShellWindow],
        label: &str,
        button_rect: Option<ScreenRect>,
        cx: &mut Context<Self>,
    ) {
        let Some(first) = windows.first() else {
            return;
        };
        if windows.len() == 1 {
            let hwnd = first.hwnd;
            self.toggle_taskbar_window(hwnd, label, button_rect, cx);
            return;
        }
        // Refresh the group from live enumeration: the slice captured when the
        // button was rendered may still describe windows as minimized or
        // foreground from before a pending action completed.
        let member_hwnds: Vec<isize> = windows.iter().map(|window| window.hwnd).collect();
        self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
        let current: Vec<ShellWindow> = member_hwnds
            .iter()
            .filter_map(|hwnd| {
                self.windows
                    .iter()
                    .find(|window| window.hwnd == *hwnd)
                    .cloned()
            })
            .collect();
        let current = if current.is_empty() {
            windows.to_vec()
        } else {
            current
        };
        self.dismiss_flashes_for_windows(&current);
        let foreground = live_foreground_hwnd();
        let taskbar_holds_foreground = foreground != 0 && Some(foreground) == self.taskbar_hwnd;
        let foreground_member = current
            .iter()
            .find(|window| window.hwnd == foreground && !window.minimized)
            .map(|window| window.hwnd);
        let cached_member = if taskbar_holds_foreground || foreground == 0 {
            current
                .iter()
                .find(|window| self.active_window == Some(window.hwnd) && !window.minimized)
                .map(|window| window.hwnd)
        } else {
            None
        };
        if let Some(animated_hwnd) = foreground_member.or(cached_member) {
            let mut minimized = 0usize;
            for window in &current {
                if window.minimized {
                    continue;
                }
                let result = if window.hwnd == animated_hwnd {
                    match button_rect {
                        Some(rect) => {
                            win_sysinfo::window_anim::minimize_to_taskbar(window.hwnd, rect)
                                .or_else(|_| minimize_shell_window(window.hwnd))
                        }
                        None => minimize_shell_window(window.hwnd),
                    }
                } else {
                    minimize_shell_window(window.hwnd)
                };
                if result.is_ok() {
                    minimized += 1;
                }
            }
            self.active_window = None;
            taskbar_log(&format!(
                "group-minimize label=\"{}\" windows={} minimized={} animated={animated_hwnd}",
                sanitize_log_text(label),
                current.len(),
                minimized
            ));
            self.hide_preview_now("click_group");
        } else {
            let fallback = current.first().cloned().unwrap_or_else(|| first.clone());
            let target = current
                .iter()
                .find(|window| !window.minimized)
                .unwrap_or(&fallback);
            let target_hwnd = target.hwnd;
            let target_label = target.title.clone();
            self.toggle_taskbar_window(target_hwnd, &target_label, button_rect, cx);
        }
        self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
        cx.notify();
    }

    fn pinned_app_click(
        &mut self,
        app: &PinnedTaskbarApp,
        button_rect: Option<ScreenRect>,
        cx: &mut Context<Self>,
    ) {
        taskbar_log(&format!(
            "pinned-click label=\"{}\" shortcut=\"{}\" explorer={}",
            sanitize_log_text(&app.label),
            app.shortcut.display(),
            app.is_explorer
        ));
        self.hide_preview_now("click");
        let matching_windows: Vec<ShellWindow> = self
            .windows
            .iter()
            .filter(|window| app.window_matches_pinned_app(window))
            .cloned()
            .collect();
        if !matching_windows.is_empty() {
            let label = app.label.clone();
            self.toggle_window_group(&matching_windows, &label, button_rect, cx);
            return;
        }
        if app.is_explorer {
            match spawn_win_files_flag("--this-pc") {
                Ok(()) => {
                    self.windows = merge_window_order(&self.windows, enumerate_shell_windows());
                }
                Err(err) => {
                    self.set_status(win_locale::tr_format!("无法打开文件资源管理器：{err}"))
                }
            }
            cx.notify();
            return;
        }
        // ShellExecuteExW can pump messages while resolving a shortcut or
        // DDE-based handler (browsers, document apps). Launch it on the
        // background executor so the taskbar UI/GPUI event dispatch is never
        // re-entered synchronously from a click handler.
        self.launch_pinned_shortcut(app.label.clone(), app.shortcut.clone(), cx);
        cx.notify();
    }

    fn launch_pinned_shortcut(&mut self, label: String, shortcut: PathBuf, cx: &mut Context<Self>) {
        self.set_status(win_locale::tr_format!("正在打开：{label}"));
        taskbar_log(&format!(
            "pinned-launch label=\"{}\" shortcut=\"{}\"",
            sanitize_log_text(&label),
            shortcut.display()
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Never wait on ShellExecuteExW on the GPUI executor: a missing
            // UWP broker blocks activation for ~45 seconds. Detach the launch
            // to an OS thread and refresh taskbar windows shortly after.
            let shortcut_for_task = shortcut.clone();
            let thread_label = label.clone();
            std::thread::spawn(move || {
                if let Err(code) = win_sysinfo::open_path(&shortcut_for_task) {
                    taskbar_log(&format!(
                        "pinned-launch failed label=\"{}\" shortcut=\"{}\" err={code}",
                        sanitize_log_text(&thread_label),
                        shortcut_for_task.display()
                    ));
                }
            });
            cx.background_spawn(async move {
                std::thread::sleep(Duration::from_millis(250));
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                taskbar_log(&format!(
                    "pinned-launch dispatched label=\"{}\" shortcut=\"{}\"",
                    sanitize_log_text(&label),
                    shortcut.display()
                ));
                this.windows = merge_window_order(&this.windows, enumerate_shell_windows());
                cx.notify();
            });
        })
        .detach();
    }

    /// Completes a taskbar pinned-button drag (right = move later in the row,
    /// left = move earlier; pitch is 40px button + 4px gap = 44px). The new
    /// order is persisted to our own shell config (never the Taskband
    /// registry blob) and re-applied whenever the pinned folder changes.
    fn finish_pin_drag(&mut self, end_x: f32, end_y: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.pin_drag.take() else {
            return;
        };
        let delta = if self.dock.is_horizontal() {
            end_x - drag.start_x
        } else {
            end_y - drag.start_y
        };
        let steps = (delta / 44.0).round() as isize;
        if steps == 0 {
            return;
        }
        let Some(from) = self
            .pinned_apps
            .iter()
            .position(|app| app.shortcut == drag.shortcut)
        else {
            return;
        };
        let last = self.pinned_apps.len().saturating_sub(1) as isize;
        let to = (from as isize + steps).clamp(0, last) as usize;
        if to == from {
            return;
        }
        let moved = self.pinned_apps.remove(from);
        self.pinned_apps.insert(to, moved);
        let saved = save_pinned_order(&self.pinned_apps);
        taskbar_log(&format!(
            "pinned-reorder from={from} to={to} order={:?} saved={saved}",
            self.pinned_apps
                .iter()
                .map(|app| app.label.as_str())
                .collect::<Vec<_>>()
        ));
        cx.notify();
    }

    fn visible_taskbar_button_count(&self) -> usize {
        let placement = win_sysinfo::desktop_style::taskbar_app_placement(
            self.multi_monitor_app_mode,
            self.is_primary,
        );
        let monitor_filter = placement
            .show_local_windows_only
            .then_some(self.monitor_rect);
        let mut count = if placement.show_pinned {
            self.pinned_apps.len()
        } else {
            0
        };
        if let Some(monitor) = monitor_filter {
            count += self
                .pinned_apps
                .iter()
                .filter(|app| {
                    app.matching_windows(&self.windows)
                        .iter()
                        .any(|window| window.monitor == monitor)
                })
                .count();
        }
        count + self.unpinned_window_groups(monitor_filter).len()
    }

    fn unpinned_window_groups(&self, monitor_filter: Option<ScreenRect>) -> Vec<Vec<ShellWindow>> {
        let mut groups: Vec<(String, Vec<ShellWindow>)> = Vec::new();
        for window in &self.windows {
            if monitor_filter.is_some_and(|monitor| window.monitor != monitor) {
                continue;
            }
            if self
                .pinned_apps
                .iter()
                .any(|app| app.window_matches_pinned_app(window))
            {
                continue;
            }
            let key = win_sysinfo::shell_windows::taskbar_group_key(window);
            if let Some((_, members)) = groups.iter_mut().find(|(existing, _)| *existing == key) {
                members.push(window.clone());
            } else {
                groups.push((key, vec![window.clone()]));
            }
        }
        groups.into_iter().map(|(_, members)| members).collect()
    }

    fn window_group_button(
        &self,
        windows: &[ShellWindow],
        label_width: Option<f32>,
        pinned_app: Option<&PinnedTaskbarApp>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(primary) = windows.first() else {
            return div().into_any_element();
        };
        let hwnd = primary.hwnd;
        let active = windows
            .iter()
            .any(|window| window.foreground && !window.minimized);
        let icon_px = self.taskbar_icon_px();
        let inner_px = self.taskbar_button_inner_size();
        let badge = Self::badge_bubble(self.window_group_badge_count(windows));
        let icon_path = pinned_app
            .map(|app| app.icon_path.clone())
            .or_else(|| primary.exe_path.clone());
        let icon = icon_element(
            icon_path
                .as_deref()
                .and_then(|path| icon_for(&self.icon_cache, path, false, icon_px)),
            &primary.title,
            icon_px,
        );
        let label = if windows.len() == 1 {
            taskbar_window_title_label(primary)
        } else {
            let stem = pinned_app
                .map(|app| app.label.as_str())
                .or_else(|| {
                    primary
                        .exe_path
                        .as_deref()
                        .and_then(|path| path.file_stem())
                        .and_then(|stem| stem.to_str())
                })
                .unwrap_or(win_locale::tr("应用"));
            win_locale::tr_format!("{stem} - {} 个窗口", windows.len())
        };
        let click_windows = windows.to_vec();
        let click_label = label.clone();
        let click = cx.listener(
            move |this: &mut Self, event: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.hide_preview_now("click");
                let button_rect = this.taskbar_hwnd().and_then(|taskbar| {
                    taskbar_button_screen_rect(
                        taskbar,
                        event.position().x.as_f32(),
                        event.position().y.as_f32(),
                        this.monitor_scale,
                    )
                });
                this.toggle_window_group(&click_windows, &click_label, button_rect, cx);
            },
        );
        let menu_windows = windows.to_vec();
        let menu_pinned = pinned_app.cloned();
        let right_down = cx.listener(
            move |this: &mut Self,
                  event: &MouseDownEvent,
                  _: &mut Window,
                  cx: &mut Context<Self>| {
                if event.button == MouseButton::Right {
                    cx.stop_propagation();
                    if let Some(app) = menu_pinned.as_ref() {
                        this.show_pinned_menu(
                            app,
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                            cx,
                        );
                    } else {
                        this.show_window_group_menu(
                            menu_windows.clone(),
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                            cx,
                        );
                    }
                }
            },
        );
        let hover_windows = windows.to_vec();
        let hover_move = cx.listener(
            move |this: &mut Self,
                  event: &MouseMoveEvent,
                  _: &mut Window,
                  cx: &mut Context<Self>| {
                if hover_windows.len() == 1 {
                    this.show_preview(&hover_windows[0], event.position.x.as_f32());
                } else {
                    this.show_preview_group(&hover_windows, event.position.x.as_f32());
                }
                cx.stop_propagation();
            },
        );
        let hover_exit = cx.listener(
            |this: &mut Self, _: &MouseExitEvent, _: &mut Window, _: &mut Context<Self>| {
                this.schedule_hide_preview("leave_button");
            },
        );
        let accent = rgb(rgb_hex(self.accent));
        let flash_on = self.window_group_is_flashing(windows) && self.flash_phase_on;
        let underline = if flash_on {
            themed_rgb(0xffb24a)
        } else if active {
            accent
        } else {
            themed_rgba(0xffffff66)
        };
        let vertical = self.is_vertical();
        let labelled = label_width.is_some() && !vertical;
        let (base_outer_w, outer_h) = self.taskbar_button_outer_size();
        let outer_w = label_width.filter(|_| !vertical).unwrap_or(base_outer_w);
        let indicator = if vertical {
            div()
                .absolute()
                .top(px(0.))
                .bottom(px(0.))
                .when(self.dock == DockEdge::Left, |d| d.left(px(0.)))
                .when(self.dock == DockEdge::Right, |d| d.right(px(0.)))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(3.))
                        .h(px(if active || flash_on { 16. } else { 8. }))
                        .rounded(px(1.5))
                        .bg(underline),
                )
        } else {
            div()
                .absolute()
                .when(self.dock == DockEdge::Top, |d| d.top(px(0.)))
                .when(self.dock != DockEdge::Top, |d| d.bottom(px(0.)))
                .left(px(0.))
                .right(px(0.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .h(px(3.))
                        .w(px(if active || flash_on { 16. } else { 8. }))
                        .rounded(px(1.5))
                        .bg(underline),
                )
        };
        let mut button_inner = h_flex()
            .id(("taskbar-window", hwnd as u64))
            .h(px(inner_px))
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(active, |d| d.bg(themed_rgba(0xffffff14)))
            .when(flash_on, |d| d.bg(themed_rgba(0xff8a00cc)))
            .hover(|s| s.bg(themed_rgba(0xffffff14)))
            .on_click(click)
            .on_mouse_down(MouseButton::Right, right_down)
            .on_mouse_move(hover_move)
            .on_mouse_exit(hover_exit);
        if labelled {
            button_inner = button_inner
                .w(px((outer_w - 4.0).max(inner_px)))
                .justify_start()
                .px(px(8.0))
                .gap(px(6.0))
                .child(icon)
                .child(
                    div()
                        .min_w(px(0.))
                        .flex_1()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(rgb(themed_hex(0xf2f5f9)))
                        .child(label.clone()),
                );
        } else {
            button_inner = button_inner.w(px(inner_px)).justify_center().child(icon);
        }
        div()
            .relative()
            .w(px(outer_w))
            .h(px(outer_h))
            .flex()
            .items_center()
            .justify_center()
            .child(button_inner)
            .child(badge)
            .child(indicator)
            .into_any_element()
    }

    fn pinned_button(&self, app: &PinnedTaskbarApp, cx: &mut Context<Self>) -> AnyElement {
        let icon_path = app.icon_path.clone();
        let icon_px = self.taskbar_icon_px();
        let inner_px = self.taskbar_button_inner_size();
        let badge = Self::badge_bubble(self.pinned_badge_count(app));
        let icon = icon_element(
            icon_for(&self.icon_cache, &icon_path, false, icon_px),
            &app.label,
            icon_px,
        );
        let running = app.is_running(&self.windows);
        let active = app.is_active(&self.windows);
        let app_for_click = app.clone();
        let click = cx.listener(
            move |this: &mut Self, event: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                clear_taskbar_label_tooltip();
                this.pin_drag = None;
                let button_rect = this.taskbar_hwnd().and_then(|taskbar| {
                    taskbar_button_screen_rect(
                        taskbar,
                        event.position().x.as_f32(),
                        event.position().y.as_f32(),
                        this.monitor_scale,
                    )
                });
                this.pinned_app_click(&app_for_click, button_rect, cx);
            },
        );
        let app_for_drag = app.clone();
        let left_down = cx.listener(
            move |this: &mut Self,
                  event: &MouseDownEvent,
                  _: &mut Window,
                  _: &mut Context<Self>| {
                if event.button == MouseButton::Left {
                    this.pin_drag = Some(PinDragState {
                        shortcut: app_for_drag.shortcut.clone(),
                        start_x: event.position.x.as_f32(),
                        start_y: event.position.y.as_f32(),
                    });
                }
            },
        );
        let app_for_menu = app.clone();
        let right_down = cx.listener(
            move |this: &mut Self,
                  event: &MouseDownEvent,
                  _: &mut Window,
                  cx: &mut Context<Self>| {
                if event.button == MouseButton::Right {
                    cx.stop_propagation();
                    clear_taskbar_label_tooltip();
                    this.show_pinned_menu(
                        &app_for_menu,
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        cx,
                    );
                }
            },
        );
        let hover_windows: Vec<ShellWindow> = app
            .matching_windows(&self.windows)
            .into_iter()
            .cloned()
            .collect();
        let hover_move = cx.listener(
            move |this: &mut Self,
                  event: &MouseMoveEvent,
                  _: &mut Window,
                  cx: &mut Context<Self>| {
                if this.pin_drag.is_some() {
                    return;
                }
                if !hover_windows.is_empty() {
                    this.show_preview_group(&hover_windows, event.position.x.as_f32());
                    cx.stop_propagation();
                }
            },
        );
        let pinned_has_preview = !app.matching_windows(&self.windows).is_empty();
        let label_key = format!("taskbar-label:pinned:{}", app.label);
        let label_hover_key = label_key.clone();
        let label_hover_text = app.label.clone();
        let label_hover_monitor = self.monitor_rect;
        let label_hover_scale = self.monitor_scale;
        let label_hover_dock = self.dock;
        let label_hover = cx.listener(
            move |_this: &mut Self, hovered: &bool, _: &mut Window, _: &mut Context<Self>| {
                // Buttons with live windows show the preview card, which
                // already displays the title; only pinned non-running icons
                // need the plain label popup.
                if pinned_has_preview {
                    return;
                }
                if *hovered {
                    taskbar_tooltip_show(
                        label_hover_key.clone(),
                        label_hover_text.clone(),
                        label_hover_monitor,
                        label_hover_scale,
                        label_hover_dock,
                    );
                } else {
                    tray_tooltip_hide(&label_hover_key);
                }
            },
        );
        let label_leave_key = label_key.clone();
        let hover_exit = cx.listener(
            move |this: &mut Self, _: &MouseExitEvent, _: &mut Window, _: &mut Context<Self>| {
                tray_tooltip_hide(&label_leave_key);
                this.schedule_hide_preview("leave_button");
            },
        );
        let accent = rgb(rgb_hex(self.accent));
        let id = format!("taskbar-pinned-{}", app.label);
        let flash_on = self.pinned_is_flashing(app) && self.flash_phase_on;
        let underline = if flash_on {
            themed_rgb(0xffb24a)
        } else if active {
            accent
        } else {
            themed_rgba(0xffffff66)
        };
        let (outer_w, outer_h) = self.taskbar_button_outer_size();
        let vertical = self.is_vertical();
        let mut pinned = div()
            .relative()
            .w(px(outer_w))
            .h(px(outer_h))
            .flex()
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .id(id)
                    .w(px(inner_px))
                    .h(px(inner_px))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .when(active, |d| d.bg(themed_rgba(0xffffff14)))
                    .when(flash_on, |d| d.bg(themed_rgba(0xff8a00cc)))
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(click)
                    .on_mouse_down(MouseButton::Left, left_down)
                    .on_mouse_down(MouseButton::Right, right_down)
                    .on_mouse_move(hover_move)
                    .on_mouse_exit(hover_exit)
                    .on_hover(label_hover)
                    .child(icon),
            )
            .child(badge);
        if vertical {
            if running {
                pinned = pinned.child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .bottom(px(0.))
                        .when(self.dock == DockEdge::Left, |d| d.left(px(0.)))
                        .when(self.dock == DockEdge::Right, |d| d.right(px(0.)))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .w(px(3.))
                                .h(px(if active || flash_on { 16. } else { 8. }))
                                .rounded(px(1.5))
                                .bg(underline),
                        ),
                );
            }
        } else if running {
            pinned = pinned.child(
                div()
                    .absolute()
                    .when(self.dock == DockEdge::Top, |d| d.top(px(0.)))
                    .when(self.dock != DockEdge::Top, |d| d.bottom(px(0.)))
                    .left(px(0.))
                    .right(px(0.))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .h(px(3.))
                            .w(px(if active || flash_on { 16. } else { 8. }))
                            .rounded(px(1.5))
                            .bg(underline),
                    ),
            );
        }
        pinned.into_any_element()
    }

    fn search_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                clear_taskbar_label_tooltip();
                this.search_button_click(cx);
            },
        );
        let search_hover = self.taskbar_label_hover(
            "taskbar-label:search",
            win_locale::tr("搜索").to_string(),
            cx,
        );
        let (outer_w, outer_h) = self.taskbar_button_outer_size();
        div()
            .w(px(outer_w))
            .h(px(outer_h))
            .flex()
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .id("search-button")
                    .w(px(40.))
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(click)
                    .on_hover(search_hover)
                    .child(svg_icon(IC_SEARCH, 22., themed_hex(0xf2f5f9))),
            )
            .into_any_element()
    }

    fn task_view_button(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                clear_taskbar_label_tooltip();
                taskbar_log("taskview-click");
                if let Some(hwnd) = find_task_view_window() {
                    // Anchor the Task View overlay to the monitor whose
                    // taskbar button was clicked (Windows creates it on that
                    // display's monitor). Re-centre and resize only when it
                    // is not already on the target screen.
                    let scale = this.monitor_scale.max(0.25);
                    let logical_monitor =
                        local_logical_rect(this.monitor_rect, ScreenRect::default(), scale);
                    let (view_w, view_h) =
                        win_sysinfo::shell_windows::task_view_size(logical_monitor);
                    let (view_w_phys, view_h_phys) =
                        (to_physical(view_w, scale), to_physical(view_h, scale));
                    let view_left = (this.monitor_rect.left
                        + (this.monitor_rect.width() - view_w_phys).max(0) / 2)
                        .max(this.monitor_rect.left);
                    let view_top = (this.monitor_rect.top
                        + (this.monitor_rect.height() - view_h_phys).max(0) / 2)
                        .max(this.monitor_rect.top);
                    let tolerance = to_physical(8.0, scale).max(8);
                    let Some(metrics) = own_window_metrics(hwnd) else {
                        this.set_status(win_locale::tr("无法读取任务视图窗口边框"));
                        cx.notify();
                        return;
                    };
                    let target_x = view_left - metrics.left_offset;
                    let target_y = view_top - metrics.top_offset;
                    let outer_w = view_w_phys + metrics.frame_w;
                    let outer_h = view_h_phys + metrics.frame_h;
                    let visible = is_own_window_visible(hwnd);
                    let on_target = own_window_rect(hwnd).is_some_and(|rect| {
                        (rect.left - target_x).abs() <= tolerance
                            && (rect.top - target_y).abs() <= tolerance
                            && (rect.width() - outer_w).abs() <= tolerance
                            && (rect.height() - outer_h).abs() <= tolerance
                    });
                    if visible && on_target {
                        // Mark the internal hide *before* hiding so the polling
                        // task can never observe the hidden window while the
                        // flag is still false and misreport it as external.
                        TASKVIEW_INTERNAL_HIDE.store(true, Ordering::SeqCst);
                        match set_own_window_visible(hwnd, false) {
                            Ok(()) => {
                                taskbar_log("taskview-overlay visible=false");
                                task_view_log("panel=hidden via=taskbar");
                                this.set_status(win_locale::tr("已关闭任务视图"));
                            }
                            Err(code) => {
                                TASKVIEW_INTERNAL_HIDE.store(false, Ordering::SeqCst);
                                this.set_status(win_locale::tr_format!(
                                    "无法关闭任务视图（错误 {code}）"
                                ));
                            }
                        }
                    } else {
                        let moved = move_own_window(hwnd, target_x, target_y, outer_w, outer_h);
                        let shown = if visible {
                            Ok(())
                        } else {
                            // Clear any stale internal-hide marker before the
                            // window becomes visible so the poller treats this
                            // show as an internal transition.
                            TASKVIEW_INTERNAL_HIDE.store(false, Ordering::SeqCst);
                            set_own_window_visible(hwnd, true)
                        };
                        match (moved, shown) {
                            (Ok(()), Ok(())) => {
                                TASKVIEW_INTERNAL_HIDE.store(false, Ordering::SeqCst);
                                taskbar_log("taskview-overlay visible=true");
                                task_view_log(&format!(
                                    "panel={} via=taskbar monitor={},{},{},{}",
                                    if visible { "moved" } else { "shown" },
                                    this.monitor_rect.left,
                                    this.monitor_rect.top,
                                    this.monitor_rect.width(),
                                    this.monitor_rect.height()
                                ));
                                this.set_status(win_locale::tr("已打开任务视图"));
                            }
                            (Err(code), _) => {
                                this.set_status(win_locale::tr_format!(
                                    "无法定位任务视图（错误 {code}）"
                                ));
                            }
                            (_, Err(code)) => {
                                this.set_status(win_locale::tr_format!(
                                    "无法打开任务视图（错误 {code}）"
                                ));
                            }
                        }
                    }
                } else {
                    // Fallback when the host overlay window is unavailable.
                    match win_sysinfo::open_task_view() {
                        Ok(()) => this.set_status(win_locale::tr("已打开任务视图")),
                        Err(code) => this
                            .set_status(win_locale::tr_format!("无法打开任务视图（错误 {code}）")),
                    }
                }
                cx.notify();
            },
        );
        let (outer_w, outer_h) = self.taskbar_button_outer_size();
        let task_view_hover = self.taskbar_label_hover(
            "taskbar-label:taskview",
            win_locale::tr("任务视图").to_string(),
            cx,
        );
        div()
            .w(px(outer_w))
            .h(px(outer_h))
            .flex()
            .items_center()
            .justify_center()
            .child(
                h_flex()
                    .id("task-view-button")
                    .w(px(40.))
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(click)
                    .on_hover(task_view_hover)
                    .child(svg_icon(IC_TASK_VIEW, 22., themed_hex(0xf2f5f9))),
            )
            .into_any_element()
    }

    fn tray_icon_button(
        &self,
        entry: &TrayIconEntry,
        slot_index: usize,
        slot_count: usize,
        suffix_logical: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = entry.png.as_ref().map(|png| {
            let key = (entry.owner_hwnd, entry.id);
            let mut cache = self.tray_images.borrow_mut();
            if let Some((cached_png, image)) = cache.get(&key)
                && cached_png == png
            {
                return image.clone();
            }
            let image = Arc::new(Image::from_bytes(ImageFormat::Png, png.clone()));
            cache.insert(key, (png.clone(), image.clone()));
            image
        });
        let tip = entry.tip.clone();
        let owner = entry.owner_hwnd;
        let id = entry.id;
        let key = tray_icon_key(entry);
        let key_for_click = key.clone();
        let entry_for_click = entry.clone();
        let click = cx.listener(
            move |this: &mut Self, event: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if tray_drag_should_suppress_click(&key_for_click) {
                    return;
                }
                clear_tray_tooltip();
                hide_tray_overflow_window();
                this.dismiss_tray_attention(&entry_for_click);
                cx.notify();
                // GPUI reports the running count of rapid clicks (1, 2, 3, ...)
                // while Windows' CS_DBLCLKS semantics alternate: odd clicks are
                // button-down clicks, even clicks are double-clicks. Mapping
                // odd counts to Left keeps a third rapid click a normal click,
                // matching Explorer's tray icon sequence.
                let kind = if event.click_count().is_multiple_of(2) {
                    TrayClickKind::DoubleClick
                } else {
                    TrayClickKind::Left
                };
                if !post_tray_click(&entry_for_click, kind) {
                    let label = if tip.is_empty() {
                        win_locale::tr("未命名托盘图标")
                    } else {
                        &tip
                    };
                    this.set_status(win_locale::tr_format!("托盘图标无法回调：{label}"));
                    cx.notify();
                }
            },
        );
        let tip_for_right = entry.tip.clone();
        let entry_for_right = entry.clone();
        let right_click = cx.listener(
            move |this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                clear_tray_tooltip();
                hide_tray_overflow_window();
                this.dismiss_tray_attention(&entry_for_right);
                cx.notify();
                if !post_tray_click(&entry_for_right, TrayClickKind::Right) {
                    let label = if tip_for_right.is_empty() {
                        win_locale::tr("未命名托盘图标")
                    } else {
                        &tip_for_right
                    };
                    this.set_status(win_locale::tr_format!("托盘图标无法右键回调：{label}"));
                    cx.notify();
                }
            },
        );
        let prefs = self.tray_visible.clone();
        let order_prefs = self.tray_order.clone();
        let taskbar_hwnd = self.taskbar_hwnd().unwrap_or(0);
        let monitor_scale = self.monitor_scale;
        let visible_keys = self.ordered_tray_keys(true);
        let hidden_keys = self.ordered_tray_keys(false);
        let start_index = visible_keys
            .iter()
            .position(|existing| existing == &key)
            .unwrap_or(0);
        let key_for_drag = key.clone();
        let drag_down = cx.listener(
            move |_this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                // Stop the root taskbar mousedown handler from closing an open
                // overflow flyout before a drag can drop into it; ordinary
                // clicks close it in the click handler instead.
                cx.stop_propagation();
                spawn_tray_icon_drag_watch(TrayDragContext {
                    key: key_for_drag.clone(),
                    from_overflow: false,
                    start_index,
                    visible_keys: visible_keys.clone(),
                    hidden_keys: hidden_keys.clone(),
                    taskbar_hwnd,
                    monitor_scale,
                    prefs: prefs.clone(),
                    order_prefs: order_prefs.clone(),
                });
            },
        );
        let flash_on = self.tray_entry_flashing(entry) && self.flash_phase_on;
        let move_entry = entry.clone();
        let hover_key = key.clone();
        let hover_entry = entry.clone();
        let hover_monitor = self.monitor_rect;
        let hover_scale = self.monitor_scale;
        let hover_dock = self.dock;
        let hover = cx.listener(
            move |_this: &mut Self, hovered: &bool, _: &mut Window, _: &mut Context<Self>| {
                if *hovered {
                    let slot_rect = taskbar_tray_slot_rect(
                        taskbar_hwnd,
                        hover_scale,
                        hover_dock,
                        slot_index,
                        slot_count,
                        suffix_logical,
                    );
                    if let Some(rect) = slot_rect {
                        register_tray_slot_rect(hover_entry.owner_hwnd, hover_entry.id, rect);
                    }
                    tray_forward_hover_callback(&hover_entry, 0);
                    let anchor = slot_rect.or_else(|| {
                        cursor_point().and_then(|point| {
                            taskbar_tray_anchor_rect(taskbar_hwnd, hover_scale, hover_dock, point)
                        })
                    });
                    tray_tooltip_show(
                        hover_key.clone(),
                        hover_entry.clone(),
                        hover_monitor,
                        hover_scale,
                        hover_dock,
                        anchor,
                    );
                } else {
                    tray_tooltip_hide(&hover_key);
                }
            },
        );
        h_flex()
            .id(("tray-icon", ((owner as u64) << 32) ^ id as u64))
            .w(px(32.))
            .h(px(40.))
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff1f)))
            .when(flash_on, |d| d.bg(themed_rgba(0xf08a2ecc)))
            .on_hover(hover)
            .on_mouse_move(move |_: &MouseMoveEvent, _: &mut Window, _: &mut App| {
                if let Some(rect) = taskbar_tray_slot_rect(
                    taskbar_hwnd,
                    hover_scale,
                    hover_dock,
                    slot_index,
                    slot_count,
                    suffix_logical,
                ) {
                    register_tray_slot_rect(move_entry.owner_hwnd, move_entry.id, rect);
                }
                tray_forward_hover_callback(&move_entry, 60);
            })
            .on_click(click)
            .on_mouse_down(MouseButton::Left, drag_down)
            .on_mouse_down(MouseButton::Right, right_click)
            .child(if entry.icon_blank {
                div().w(px(16.)).h(px(16.)).into_any_element()
            } else {
                icon_element(
                    image,
                    if entry.tip.is_empty() {
                        win_locale::tr("托")
                    } else {
                        &entry.tip
                    },
                    16,
                )
            })
            .into_any_element()
    }

    fn render_status_text(&self) -> AnyElement {
        // Windows 11's taskbar has no left-hand status strip. The left
        // `flex_1` spacer is still required so the centred button group stays
        // symmetric; diagnostics live in the taskbar log only.
        div().flex_1().into_any_element()
    }
}

impl Render for TaskbarApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI updates its window-level hover flag on WM_MOUSELEAVE without
        // synthesizing a per-hitbox MouseExitEvent when the pointer leaves the
        // window entirely, so start the hide grace timer here.
        let own_taskbar = self.ensure_taskbar_hwnd();
        if !window.is_window_hovered() && !own_taskbar.is_some_and(cursor_over_window) {
            clear_taskbar_label_tooltip();
            let button_hovered = {
                let state = self.preview.lock().unwrap_or_else(|err| err.into_inner());
                let owns_preview = own_taskbar
                    .is_some_and(|bar| state.owner_taskbar == 0 || state.owner_taskbar == bar);
                owns_preview && state.target.is_some() && state.taskbar_hovered
            };
            if button_hovered {
                self.schedule_hide_preview("leave_taskbar");
            }
        }
        let start_right_click = cx.listener(
            |this: &mut Self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                if event.button == MouseButton::Right {
                    cx.stop_propagation();
                    clear_taskbar_label_tooltip();
                    this.start_button_right_click(cx);
                }
            },
        );
        let start_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                clear_taskbar_label_tooltip();
                this.start_button_click(cx);
            },
        );
        let start_hover = self.taskbar_label_hover(
            "taskbar-label:start",
            win_locale::tr("开始").to_string(),
            cx,
        );
        let vertical = self.is_vertical();
        let (start_outer_w, start_outer_h) = self.taskbar_button_outer_size();
        let mut center = if vertical {
            v_flex().items_center().gap(px(4.))
        } else {
            h_flex().items_center().gap(px(4.))
        };
        center = center.child(
            div()
                .w(px(start_outer_w))
                .h(px(start_outer_h))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    h_flex()
                        .id("start-button")
                        .w(px(40.))
                        .h(px(40.))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff14)))
                        .on_click(start_click)
                        .on_mouse_down(MouseButton::Right, start_right_click)
                        .on_hover(start_hover)
                        .child(windows_start_logo(24.)),
                ),
        );
        if self.show_search_button {
            center = center.child(self.search_button(cx));
        }
        if self.show_task_view_button {
            center = center.child(self.task_view_button(cx));
        }
        let placement = win_sysinfo::desktop_style::taskbar_app_placement(
            self.multi_monitor_app_mode,
            self.is_primary,
        );
        let local_filter = placement
            .show_local_windows_only
            .then_some(self.monitor_rect);
        let window_visible_here =
            |window: &ShellWindow| local_filter.is_none_or(|monitor| window.monitor == monitor);
        let (separate_buttons, label_scale) = self.taskbar_combine_layout();
        let layout_key = (
            self.taskbar_combine_mode,
            separate_buttons,
            self.windows.len(),
        );
        if self.combine_layout_logged != Some(layout_key) {
            self.combine_layout_logged = Some(layout_key);
            taskbar_log(&format!(
                "combine layout mode={} separate={separate_buttons} vertical={vertical} scale={label_scale:.2} windows={}",
                self.taskbar_combine_mode.label(),
                layout_key.2
            ));
        }
        let label_width_for = |window: &ShellWindow| -> f32 {
            (win_sysinfo::desktop_style::taskbar_labelled_button_width(
                &taskbar_window_title_label(window),
            ) * label_scale)
                .clamp(
                    88.0,
                    win_sysinfo::desktop_style::TASKBAR_LABELLED_BUTTON_MAX_LOGICAL,
                )
        };
        for app in &self.pinned_apps {
            if separate_buttons {
                let matching: Vec<&ShellWindow> = app
                    .matching_windows(&self.windows)
                    .into_iter()
                    .filter(|window| window_visible_here(window))
                    .collect();
                if matching.is_empty() {
                    if placement.show_pinned {
                        center = center.child(self.pinned_button(app, cx));
                    }
                } else {
                    for window in matching {
                        center = center.child(self.window_group_button(
                            std::slice::from_ref(window),
                            Some(label_width_for(window)),
                            Some(app),
                            cx,
                        ));
                    }
                }
            } else if placement.show_pinned {
                center = center.child(self.pinned_button(app, cx));
            } else {
                let matching: Vec<ShellWindow> = app
                    .matching_windows(&self.windows)
                    .into_iter()
                    .filter(|window| window_visible_here(window))
                    .cloned()
                    .collect();
                if !matching.is_empty() {
                    center = center.child(self.window_group_button(
                        &matching,
                        Some(label_width_for(&matching[0])),
                        Some(app),
                        cx,
                    ));
                }
            }
        }
        if separate_buttons {
            for window in &self.windows {
                if !window_visible_here(window) {
                    continue;
                }
                if self
                    .pinned_apps
                    .iter()
                    .any(|app| app.window_matches_pinned_app(window))
                {
                    continue;
                }
                center = center.child(self.window_group_button(
                    std::slice::from_ref(window),
                    Some(label_width_for(window)),
                    None,
                    cx,
                ));
            }
        } else {
            for group in &self.unpinned_window_groups(local_filter) {
                center = center.child(self.window_group_button(group, None, None, cx));
            }
        }

        let time_text = if self.show_seconds {
            format!(
                "{:02}:{:02}:{:02}",
                self.clock.hour, self.clock.minute, self.clock.second
            )
        } else {
            format!("{:02}:{:02}", self.clock.hour, self.clock.minute)
        };
        let date_text = if vertical {
            format!("{}/{}", self.clock.month, self.clock.day)
        } else {
            format!(
                "{}/{}/{}",
                self.clock.year, self.clock.month, self.clock.day
            )
        };
        let visible_tray = self.tray_visible_snapshot.clone();
        let visible_entries = sort_tray_icons_for_area(
            self.tray_icons.clone(),
            &visible_tray,
            &self.tray_order_snapshot,
            true,
        );
        let hidden_tray = self.tray_icons.len().saturating_sub(visible_entries.len());
        if self.is_primary {
            let geometry = self.tray_taskbar_slot_geometry(visible_entries.len());
            if let Ok(mut slot) = TRAY_TASKBAR_SLOT_GEOMETRY.lock() {
                *slot = Some(geometry);
            }
        }
        let mut tray = if vertical {
            v_flex().items_center().gap(px(0.))
        } else {
            h_flex().items_center().gap(px(0.))
        };
        // Windows 11 chevron: only present when hidden tray icons exist, and
        // it opens the hidden-icons flyout (not Quick Settings). Native tray
        // hit targets are 32x40 px with a 4 px gap (36 px pitch).
        if hidden_tray > 0 {
            let chevron_icon = if self.tray_overflow_open {
                IC_CHEVRON_DOWN
            } else {
                IC_CHEVRON_UP
            };
            let overflow_hover = self.taskbar_label_hover(
                "taskbar-label:overflow",
                win_locale::tr("显示隐藏的图标").to_string(),
                cx,
            );
            tray = tray.child(
                h_flex()
                    .id("tray-overflow")
                    .w(px(32.))
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(
                            |_this: &mut Self,
                             _: &MouseDownEvent,
                             _: &mut Window,
                             cx: &mut Context<Self>| {
                                cx.stop_propagation()
                            },
                        ),
                    )
                    .on_click(cx.listener(
                        |this: &mut Self,
                         _: &ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            clear_taskbar_label_tooltip();
                            this.toggle_tray_overflow(cx);
                        },
                    ))
                    .on_hover(overflow_hover)
                    .child(svg_icon(chevron_icon, 16., themed_hex(0xf2f5f9))),
            );
        }
        let visible_slot_count = visible_entries.len();
        let tray_suffix_logical = taskbar_tray_suffix_logical(
            !self.tray_notifications.is_empty(),
            self.battery.map(|(percent, _)| percent),
        );
        // Publish the real primary taskbar geometry so the tray `Shell_TrayWnd`
        // protocol window can answer SHAppBarMessage(ABM_GETTASKBARPOS) and
        // Shell_NotifyIconGetRect with the live taskbar edge/rect (WeChat bubble
        // placement + Tailscale/walk `isTaskbarPresent()` registration).
        if self.is_primary
            && let Some(tb_hwnd) = self.taskbar_hwnd()
            && tb_hwnd != 0
            && let Some((l, t, r, b)) = win32_client_rect_on_screen(tb_hwnd)
        {
            let edge = match self.dock {
                DockEdge::Left => 0,
                DockEdge::Top => 1,
                DockEdge::Right => 2,
                DockEdge::Bottom => 3,
            };
            win_sysinfo::tray_icons::register_tray_taskbar_geometry(edge, l, t, r, b);
        }
        // Proactively publish slot rects for every visible tray icon on each
        // render (not only on hover). Icons currently inside the closed overflow
        // flyout and unknown getrect queries resolve to the stable chevron/tray
        // anchor slot instead of chasing the cursor or the top-left corner.
        if let Some(tb_hwnd) = self.taskbar_hwnd()
            && tb_hwnd != 0
            && !vertical
        {
            for (slot_index, entry) in visible_entries.iter().enumerate() {
                if let Some(rect) = taskbar_tray_slot_rect(
                    tb_hwnd,
                    self.monitor_scale,
                    self.dock,
                    slot_index,
                    visible_slot_count,
                    tray_suffix_logical,
                ) {
                    register_tray_slot_rect(entry.owner_hwnd, entry.id, rect);
                }
            }
            if let Some(first_slot) = taskbar_tray_slot_rect(
                tb_hwnd,
                self.monitor_scale,
                self.dock,
                0,
                visible_slot_count.max(1),
                tray_suffix_logical,
            ) {
                let pitch = (32.0 * self.monitor_scale).round().max(16.0) as i32;
                let shift = if hidden_tray > 0 || visible_slot_count == 0 {
                    pitch
                } else {
                    0
                };
                let chevron_rect = (
                    first_slot.0 - shift,
                    first_slot.1,
                    first_slot.2 - shift,
                    first_slot.3,
                );
                if let Ok(mut rects) = TRAY_CHEVRON_RECTS.lock()
                    && !rects.contains(&chevron_rect)
                {
                    if rects.len() >= 16 {
                        rects.remove(0);
                    }
                    rects.push(chevron_rect);
                }
                register_tray_fallback_slot_rect(chevron_rect);
                let flyout_open = find_tray_overflow_window().is_some_and(is_own_window_visible);
                if !flyout_open {
                    for hidden_entry in self.tray_icons.iter() {
                        if !self
                            .tray_visible_snapshot
                            .contains(&tray_icon_key(hidden_entry))
                        {
                            register_tray_slot_rect(
                                hidden_entry.owner_hwnd,
                                hidden_entry.id,
                                chevron_rect,
                            );
                        }
                    }
                }
            }
        }
        for (slot_index, entry) in visible_entries.iter().enumerate() {
            tray = tray.child(self.tray_icon_button(
                entry,
                slot_index,
                visible_slot_count,
                tray_suffix_logical,
                cx,
            ));
        }
        tray = tray
            .child(
                div()
                    .id("tray-input")
                    .w(px(32.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(themed_rgb(0xf2f5f9))
                    .child(self.input_label.clone()),
            )
            .child(
                h_flex()
                    .id("tray-wifi")
                    .w(px(32.))
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        |this: &mut Self,
                         _: &ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            this.toggle_quick_panel(cx);
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(
                            |this: &mut Self,
                             event: &MouseDownEvent,
                             _: &mut Window,
                             cx: &mut Context<Self>| {
                                cx.stop_propagation();
                                this.show_tray_menu_at(
                                    TrayIconKind::Network,
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                    cx,
                                );
                            },
                        ),
                    )
                    .child(svg_icon(IC_WIFI, 16., themed_hex(0xf2f5f9))),
            )
            .child(
                h_flex()
                    .id("tray-volume")
                    .w(px(32.))
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        |this: &mut Self,
                         _: &ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            this.toggle_quick_panel(cx);
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(
                            |this: &mut Self,
                             event: &MouseDownEvent,
                             _: &mut Window,
                             cx: &mut Context<Self>| {
                                cx.stop_propagation();
                                this.show_tray_menu_at(
                                    TrayIconKind::Volume,
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                    cx,
                                );
                            },
                        ),
                    )
                    .child(svg_icon(IC_VOLUME, 16., themed_hex(0xf2f5f9))),
            );
        if let Some((percent, charging)) = self.battery {
            let fill = (15.0 * (percent.min(100) as f32 / 100.0)).max(1.0);
            tray = tray.child(
                h_flex()
                    .id("tray-battery")
                    .h(px(40.))
                    .px(px(if vertical { 0. } else { 4. }))
                    .when(vertical, |d| d.w(px(32.)).justify_center())
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        |this: &mut Self,
                         _: &ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            this.toggle_quick_panel(cx);
                        },
                    ))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(
                            |this: &mut Self,
                             event: &MouseDownEvent,
                             _: &mut Window,
                             cx: &mut Context<Self>| {
                                cx.stop_propagation();
                                this.show_tray_menu_at(
                                    TrayIconKind::Battery,
                                    event.position.x.as_f32(),
                                    event.position.y.as_f32(),
                                    cx,
                                );
                            },
                        ),
                    )
                    .items_center()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .w(px(21.))
                            .h(px(14.))
                            .items_center()
                            .child(
                                div()
                                    .relative()
                                    .w(px(19.))
                                    .h(px(12.))
                                    .rounded(px(2.))
                                    .border_1()
                                    .border_color(themed_rgb(0xf2f5f9))
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(1.))
                                            .top(px(1.))
                                            .h(px(8.))
                                            .w(px(fill))
                                            .rounded(px(1.))
                                            .bg(themed_rgb(0x6ccb5f)),
                                    )
                                    .when(charging, |d| {
                                        d.child(
                                            h_flex()
                                                .absolute()
                                                .left(px(0.))
                                                .top(px(0.))
                                                .w(px(19.))
                                                .h(px(10.))
                                                .items_center()
                                                .justify_center()
                                                .child(svg_icon(
                                                    IC_BOLT,
                                                    10.,
                                                    themed_hex(0xffffff),
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(2.))
                                    .h(px(5.))
                                    .rounded(px(1.))
                                    .bg(themed_rgb(0xf2f5f9)),
                            ),
                    )
                    .when(!vertical, |d| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .text_color(themed_rgb(0xffffff))
                                .child(format!("{percent}%")),
                        )
                    }),
            );
        }
        tray = tray.child(
            h_flex()
                .id("tray-clock")
                .w(px(if vertical { 48. } else { 68. }))
                .h(px(40.))
                .items_center()
                .when(vertical, |d| d.justify_center())
                .when(!vertical, |d| d.justify_end())
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(themed_rgba(0xffffff14)))
                .on_click(cx.listener(
                    |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                        this.toggle_calendar_panel(cx);
                    },
                ))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(
                        |this: &mut Self,
                         event: &MouseDownEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            cx.stop_propagation();
                            this.show_tray_menu_at(
                                TrayIconKind::Clock,
                                event.position.x.as_f32(),
                                event.position.y.as_f32(),
                                cx,
                            );
                        },
                    ),
                )
                .child(
                    v_flex()
                        .w_full()
                        .when(vertical, |d| d.items_center())
                        .when(!vertical, |d| d.items_end())
                        .gap(px(0.))
                        .child(
                            div()
                                .text_size(px(if vertical { 10.5 } else { 12. }))
                                .line_height(px(16.))
                                .text_color(themed_rgb(0xffffff))
                                .child(time_text),
                        )
                        .child(
                            div()
                                .text_size(px(if vertical { 11.0 } else { 12. }))
                                .line_height(px(16.))
                                .text_color(themed_rgb(0xffffff))
                                .child(date_text),
                        ),
                ),
        );
        // The native baseline on this machine shows no bell when the action
        // center has no notifications; reveal it only when something arrived.
        if !self.tray_notifications.is_empty() {
            tray = tray.child(
                h_flex()
                    .id("tray-bell")
                    .relative()
                    .w(px(32.))
                    .h(px(40.))
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        |this: &mut Self,
                         _: &ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            this.toggle_calendar_panel(cx);
                        },
                    ))
                    .child(svg_icon(IC_BELL, 16., themed_hex(0xf2f5f9)))
                    .child(
                        div()
                            .absolute()
                            .top(px(7.))
                            .right(px(0.))
                            .w(px(6.))
                            .h(px(6.))
                            .rounded_full()
                            .bg(themed_rgb(0xff5a5a)),
                    ),
            );
        }

        let surface = if self.translucent {
            themed_rgba(TASKBAR_TINT_TRANSLUCENT)
        } else {
            themed_rgb(TASKBAR_TINT_SOLID)
        };
        let taskbar_right_click = cx.listener(
            |this: &mut Self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                if event.button == MouseButton::Right {
                    cx.stop_propagation();
                    this.show_taskbar_menu_at(
                        event.position.x.as_f32(),
                        event.position.y.as_f32(),
                        cx,
                    );
                }
            },
        );
        div()
            .id("taskbar-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(surface)
            .when(self.dock == DockEdge::Bottom, |d| d.border_t_1())
            .when(self.dock == DockEdge::Top, |d| d.border_b_1())
            .when(self.dock == DockEdge::Left, |d| d.border_r_1())
            .when(self.dock == DockEdge::Right, |d| d.border_l_1())
            .border_color(themed_rgba(0xffffff14))
            .track_focus(&self.focus_handle)
            .on_mouse_down(MouseButton::Right, taskbar_right_click)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(
                    |_this: &mut Self,
                     _: &MouseDownEvent,
                     _: &mut Window,
                     _: &mut Context<Self>| {
                        // Any click on the taskbar itself dismisses the tray
                        // overflow flyout (the chevron stops propagation so it
                        // can toggle it).
                        hide_tray_overflow_window();
                    },
                ),
            )
            .on_mouse_move(cx.listener(
                |this: &mut Self, _: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>| {
                    // Moving across blank taskbar space must not kill the
                    // preview instantly: keep the 400 ms travel grace so the
                    // pointer can reach the flyout above the taskbar.
                    this.schedule_hide_preview("blank");
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Self,
                     event: &MouseUpEvent,
                     _: &mut Window,
                     cx: &mut Context<Self>| {
                        this.finish_pin_drag(
                            event.position.x.as_f32(),
                            event.position.y.as_f32(),
                            cx,
                        );
                    },
                ),
            )
            .on_mouse_exit(cx.listener(
                |this: &mut Self, _: &MouseExitEvent, _: &mut Window, _: &mut Context<Self>| {
                    this.schedule_hide_preview("leave_taskbar");
                },
            ))
            .child({
                let left_spacer = self.render_status_text();
                if vertical {
                    let mut column = v_flex().size_full().pt(px(4.)).pb(px(10.)).items_center();
                    if !self.taskbar_align_left {
                        column = column.child(div().flex_1());
                    }
                    column.child(center).child(div().flex_1()).child(tray)
                } else {
                    let mut row = h_flex().size_full().pl(px(4.)).pr(px(16.)).items_center();
                    if !self.taskbar_align_left {
                        row = row.child(left_spacer);
                    }
                    row.child(center)
                        .child(div().flex_1().flex().justify_end().child(tray))
                }
            })
            // Win11 keeps a thin "Show desktop" strip at the outer taskbar
            // corner; it does not consume layout space from the tray.
            .child(
                div()
                    .id("show-desktop-strip")
                    .absolute()
                    .when(vertical, |d| {
                        d.bottom(px(0.)).left(px(0.)).w_full().h(px(6.))
                    })
                    .when(!vertical, |d| {
                        d.top(px(0.)).right(px(0.)).w(px(6.)).h_full()
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff1f)))
                    .on_click(cx.listener(
                        |this: &mut Self, _: &ClickEvent, _: &mut Window, _: &mut Context<Self>| {
                            if this.show_desktop_on_click {
                                std::thread::spawn(|| {
                                    let _ = win_sysinfo::shell_host::toggle_show_desktop();
                                });
                            }
                        },
                    )),
            )
    }
}

fn set_popup_hover(shared: &PreviewState, hovered: bool) {
    let mut state = shared.lock().unwrap_or_else(|err| err.into_inner());
    let changed = state.hover_popup(Instant::now(), hovered, PREVIEW_POPUP_LEAVE_GRACE);
    if let Some(changed) = changed
        && changed
    {
        preview_log(&format!("popup_hover={hovered}"));
    }
}

struct PreviewThumbSlot {
    hwnd: isize,
    host: isize,
    thumb: Option<win_sysinfo::dwm_thumb::DwmPreviewThumb>,
    attempted: Option<Instant>,
    error: Option<u32>,
    last_bounds: Option<(i32, i32, i32, i32)>,
    last_dest: Option<(i32, i32, i32, i32)>,
    shown: bool,
    snapshot_saved: bool,
}

struct TaskPreviewApp {
    shared: PreviewState,
    icon_cache: IconCache,
    target: Option<PreviewTarget>,
    png: Option<Vec<u8>>,
    png_for: isize,
    image_cache: PreviewImageCache,
    errors: HashMap<isize, u32>,
    dock: DockEdge,
    _poll_task: Task<()>,
}

/// Physical taskbar-button rectangle for the currently previewed app, used
/// when clicking a preview card to restore a minimized window with the same
/// taskbar-anchored expand animation as clicking its taskbar button.
fn preview_target_button_rect(target: &PreviewTarget, dock: DockEdge) -> ScreenRect {
    let scale = target.scale.max(0.25);
    let half = (20.0 * scale).round().max(4.0) as i32;
    let bar = (taskbar_h() * scale).round().max(1.0) as i32;
    let along = (target.anchor_x * scale).round() as i32;
    match dock {
        DockEdge::Bottom => {
            let cx = target.monitor_rect.left + along;
            ScreenRect {
                left: cx - half,
                right: cx + half,
                top: target.monitor_rect.bottom - bar,
                bottom: target.monitor_rect.bottom,
            }
        }
        DockEdge::Top => {
            let cx = target.monitor_rect.left + along;
            ScreenRect {
                left: cx - half,
                right: cx + half,
                top: target.monitor_rect.top,
                bottom: target.monitor_rect.top + bar,
            }
        }
        DockEdge::Left => {
            let cy = target.monitor_rect.top + along;
            ScreenRect {
                left: target.monitor_rect.left,
                right: target.monitor_rect.left + bar,
                top: cy - half,
                bottom: cy + half,
            }
        }
        DockEdge::Right => {
            let cy = target.monitor_rect.top + along;
            ScreenRect {
                left: target.monitor_rect.right - bar,
                right: target.monitor_rect.right,
                top: cy - half,
                bottom: cy + half,
            }
        }
    }
}

impl TaskPreviewApp {
    fn new(
        _window: &mut Window,
        cx: &mut Context<Self>,
        shared: PreviewState,
        dock: DockEdge,
    ) -> Self {
        let poll_shared = shared.clone();
        let _poll_task = cx.spawn(async move |this, cx| {
            let mut last_applied: Option<(i32, i32, i32, i32)> = None;
            let mut last_title_sync = Instant::now() - PREVIEW_TITLE_INTERVAL;
            let mut anim: Option<PreviewRectAnim> = None;
            let mut no_activate_ready = false;
            let mut thumb_slots: Vec<PreviewThumbSlot> = Vec::new();
            let mut thumbs_visible = false;
            loop {
                let poll_delay = {
                    let state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    if state.hide_pending() {
                        Duration::from_millis(4)
                    } else {
                        Duration::from_millis(16)
                    }
                };
                cx.background_executor().timer(poll_delay).await;
                let now = Instant::now();
                let expired = {
                    let mut state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    let expired = state.should_expire(now);
                    if expired {
                        state.clear_target();
                    }
                    expired
                };
                if expired {
                    preview_log("hover_end reason=leave");
                }

                // Keep every gallery card title synchronized with its live
                // window caption and prune windows that disappeared while the
                // preview stayed open.
                if now.duration_since(last_title_sync) >= PREVIEW_TITLE_INTERVAL {
                    last_title_sync = now;
                    let mut state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    if let Some(current) = state.target.as_mut() {
                        current.siblings.retain(|(hwnd, _)| is_window_alive(*hwnd));
                        if !current.siblings.iter().any(|(hwnd, _)| *hwnd == current.hwnd)
                            && let Some((hwnd, title)) = current.siblings.first().cloned()
                        {
                            current.hwnd = hwnd;
                            current.title = title;
                        }
                        if let Some(title) =
                            win_sysinfo::shell_windows::live_window_title(current.hwnd)
                        {
                            current.title = title.clone();
                            if let Some(active) = current
                                .siblings
                                .iter_mut()
                                .find(|(hwnd, _)| *hwnd == current.hwnd)
                            {
                                active.1 = title;
                            }
                        }
                        for (sibling, sibling_title) in current.siblings.iter_mut() {
                            if let Some(title) =
                                win_sysinfo::shell_windows::live_window_title(*sibling)
                            {
                                *sibling_title = title;
                            }
                        }
                        if current.siblings.is_empty() {
                            state.clear_target();
                        }
                    }
                }

                let target = {
                    let state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    state.target.clone()
                };
                let Some(preview_hwnd) = find_preview_window() else {
                    continue;
                };
                if !no_activate_ready {
                    match set_own_window_no_activate(preview_hwnd) {
                        Ok(()) => {
                            no_activate_ready = true;
                            preview_log("no_activate=ready");
                        }
                        Err(error) => {
                            preview_log(&format!("no_activate=failed error={error}"));
                        }
                    }
                }
                let visible = is_own_window_visible(preview_hwnd);
                let mut desired_visible = false;
                if let Some(current) = &target {
                    let layout = preview_layout(current);
                    let screen = current.monitor_rect;
                    let scale = current.scale.max(0.25);
                    let preview_w_phys = to_physical(layout.panel_w, scale).max(1);
                    let card_h_phys = to_physical(layout.panel_h, scale).max(1);
                    let bar_phys = to_physical(taskbar_h(), scale).max(1);
                    let gap_phys = to_physical(6.0, scale).max(1);
                    let max_x = (screen.right - preview_w_phys).max(screen.left);
                    let anchor_phys = current.anchor_x * scale;
                    let x = match dock {
                        DockEdge::Left => screen.left + bar_phys + gap_phys,
                        DockEdge::Right => {
                            (screen.right - bar_phys - gap_phys - preview_w_phys).max(screen.left)
                        }
                        _ => ((screen.left as f32 + anchor_phys - preview_w_phys as f32 / 2.0)
                            .round() as i32)
                            .clamp(screen.left, max_x),
                    };
                    let y = match dock {
                        DockEdge::Top => screen.top + bar_phys + gap_phys,
                        DockEdge::Bottom => (screen.bottom - bar_phys - card_h_phys - gap_phys)
                            .max(screen.top),
                        DockEdge::Left | DockEdge::Right => {
                            (screen.bottom - card_h_phys - gap_phys).max(screen.top)
                        }
                    };
                    let to = (x, y, preview_w_phys, card_h_phys);
                    if !visible {
                        // Open animation: start slightly smaller and closer to
                        // the taskbar edge, then ease out to the final gallery.
                        let factor = 0.86f32;
                        let from_w = ((preview_w_phys as f32) * factor).round().max(1.0) as i32;
                        let from_h = ((card_h_phys as f32) * factor).round().max(1.0) as i32;
                        let extra_x = (preview_w_phys - from_w) / 2;
                        let extra_y = (card_h_phys - from_h) / 2;
                        let (bias_x, bias_y) = match dock {
                            DockEdge::Bottom => (0, extra_y),
                            DockEdge::Top => (0, -extra_y),
                            DockEdge::Left => (-extra_x, 0),
                            DockEdge::Right => (extra_x, 0),
                        };
                        let from = (
                            x + extra_x + bias_x,
                            y + extra_y + bias_y,
                            from_w,
                            from_h,
                        );
                        // Always place the flyout before showing it so it
                        // never flashes at GPUI's default centered bounds.
                        if move_own_window(
                            preview_hwnd,
                            from.0,
                            from.1,
                            from.2,
                            from.3,
                        )
                        .is_ok()
                        {
                            last_applied = Some(from);
                        }
                        match show_own_window_no_activate(preview_hwnd) {
                            Ok(()) => {
                                anim = Some(PreviewRectAnim {
                                    from,
                                    to,
                                    started: Instant::now(),
                                    duration: PREVIEW_SHOW_ANIM,
                                });
                                preview_log(&format!(
                                    "shown target={} x={x} y={y} title=\"{}\" windows={}",
                                    current.hwnd,
                                    sanitize_log_text(&current.title),
                                    layout.cards
                                ));
                            }
                            Err(error) => {
                                preview_log(&format!("show_failed error={error}"));
                            }
                        }
                    } else if anim.is_none() && last_applied != Some(to) {
                        let from = last_applied.unwrap_or(to);
                        if from != to {
                            anim = Some(PreviewRectAnim {
                                from,
                                to,
                                started: now,
                                duration: PREVIEW_MOVE_ANIM,
                            });
                        }
                    } else if let Some(active) = anim.as_mut()
                        && active.to != to
                    {
                        let current_rect = active.sample(now);
                        *active = PreviewRectAnim {
                            from: current_rect,
                            to,
                            started: now,
                            duration: PREVIEW_MOVE_ANIM,
                        };
                    }
                    if visible
                        && let Some(active) = anim
                    {
                        let rect = active.sample(now);
                        if last_applied != Some(rect) {
                            let _ = move_own_window(
                                preview_hwnd,
                                rect.0,
                                rect.1,
                                rect.2,
                                rect.3,
                            );
                            last_applied = Some(rect);
                        }
                        if active.done(now) {
                            if last_applied != Some(to) {
                                let _ = move_own_window(
                                    preview_hwnd,
                                    to.0,
                                    to.1,
                                    to.2,
                                    to.3,
                                );
                                last_applied = Some(to);
                            }
                            anim = None;
                            preview_log(&format!(
                                "move target={} x={x} y={y} windows={}",
                                current.hwnd, layout.cards
                            ));
                        }
                    }
                    desired_visible = true;
                }
                if !desired_visible && visible {
                    let _ = set_own_window_visible(preview_hwnd, false);
                    preview_log("hidden");
                    last_applied = None;
                    anim = None;
                }

                // Register and show one live DWM thumbnail per card in the
                // gallery simultaneously. Each card gets its own pooled
                // click-through native host so all same-app windows render
                // side by side without requiring a click to switch targets.
                let desired_list: Vec<isize> = target
                    .as_ref()
                    .map(|current| {
                        let source: Vec<isize> = if current.siblings.is_empty() {
                            vec![current.hwnd]
                        } else {
                            current.siblings.iter().map(|(hwnd, _)| *hwnd).collect()
                        };
                        source
                            .into_iter()
                            .filter(|hwnd| is_window_alive(*hwnd))
                            .take(MAX_PREVIEW_CARDS)
                            .collect()
                    })
                    .unwrap_or_default();
                let show_thumbs = desired_visible && target.is_some() && !desired_list.is_empty();
                if !show_thumbs {
                    let had_slots = !thumb_slots.is_empty();
                    let was_visible = thumbs_visible;
                    thumb_slots.clear();
                    if was_visible {
                        win_sysinfo::dwm_thumb::hide_preview_thumb_host();
                        thumbs_visible = false;
                    }
                    if had_slots {
                        preview_log("dwm_thumb unregister");
                    }
                    if was_visible {
                        preview_log("dwm_thumb hide");
                    }
                    let mut state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    if !state.errors.is_empty() {
                        state.errors.clear();
                    }
                } else if let Some(current) = &target {
                    let layout = preview_layout(current);
                    let scale = current.scale.max(0.25);
                    let same_group = thumb_slots.len() == desired_list.len()
                        && thumb_slots
                            .iter()
                            .zip(desired_list.iter())
                            .all(|(slot, hwnd)| slot.hwnd == *hwnd);
                    if !same_group {
                        if !thumb_slots.is_empty() || thumbs_visible {
                            win_sysinfo::dwm_thumb::hide_preview_thumb_host();
                            thumbs_visible = false;
                            preview_log("dwm_thumb reset");
                        }
                        thumb_slots.clear();
                        thumb_slots.extend(desired_list.iter().map(|&hwnd| PreviewThumbSlot {
                            hwnd,
                            host: 0,
                            thumb: None,
                            attempted: None,
                            error: None,
                            last_bounds: None,
                            last_dest: None,
                            shown: false,
                            snapshot_saved: false,
                        }));
                    }
                    let mut slot_errors: HashMap<isize, u32> = HashMap::new();
                    for (index, slot) in thumb_slots.iter_mut().enumerate() {
                        if slot.thumb.is_none() {
                            let retry = slot.attempted.is_none_or(|at| {
                                now.duration_since(at) >= Duration::from_millis(500)
                            });
                            if retry {
                                slot.attempted = Some(now);
                                match win_sysinfo::dwm_thumb::ensure_preview_thumb_host_for(
                                    preview_hwnd, index,
                                ) {
                                    Ok(host) => {
                                        slot.host = host;
                                        match win_sysinfo::dwm_thumb::DwmPreviewThumb::register(
                                            host, slot.hwnd,
                                        ) {
                                            Ok(registered) => {
                                                let source_size = registered.source_size();
                                                preview_log(&format!(
                                                    "dwm_thumb register hwnd={} host={} size={} iconic={} visible={}",
                                                    slot.hwnd,
                                                    host,
                                                    source_size
                                                        .map(|(w, h)| format!("{w}x{h}"))
                                                        .unwrap_or_else(|error| format!("err:{error}")),
                                                    is_window_minimized(slot.hwnd),
                                                    is_own_window_visible(preview_hwnd),
                                                ));
                                                if !is_window_minimized(slot.hwnd)
                                                    && !slot.snapshot_saved
                                                {
                                                    win_sysinfo::window_anim::remember_window_snapshot(
                                                        slot.hwnd,
                                                    );
                                                    slot.snapshot_saved = true;
                                                }
                                                slot.thumb = Some(registered);
                                                slot.error = None;
                                            }
                                            Err(error) => {
                                                preview_log(&format!(
                                                    "dwm_thumb register_failed hwnd={} error={error}",
                                                    slot.hwnd
                                                ));
                                                win_sysinfo::dwm_thumb::hide_thumb_host(host);
                                                slot.shown = false;
                                                slot.last_bounds = None;
                                                slot.last_dest = None;
                                                slot.error = Some(error);
                                            }
                                        }
                                    }
                                    Err(error) => {
                                        preview_log(&format!(
                                            "dwm_thumb host_failed hwnd={} error={error}",
                                            slot.hwnd
                                        ));
                                        slot.error = Some(error);
                                    }
                                }
                            }
                        }
                        if let Some(error) = slot.error {
                            slot_errors.insert(slot.hwnd, error);
                        }
                    }
                    if let Some(client) =
                        win_sysinfo::dwm_thumb::client_screen_rect(preview_hwnd)
                    {
                        for (index, slot) in thumb_slots.iter_mut().enumerate() {
                            let PreviewThumbSlot {
                                hwnd,
                                host,
                                thumb,
                                last_bounds,
                                last_dest,
                                shown,
                                ..
                            } = slot;
                            let Some(thumb) = thumb.as_ref() else {
                                continue;
                            };
                            let full_left =
                                client.left + to_physical(layout.thumb_x(index), scale);
                            let full_top =
                                client.top + to_physical(layout.thumb_y(index), scale);
                            let full_right =
                                full_left + to_physical(layout.thumb_w, scale).max(1);
                            let full_bottom =
                                full_top + to_physical(layout.thumb_h, scale).max(1);
                            // Clip each helper to the preview window client area
                            // so opening/moving animations never leave a
                            // thumbnail dangling outside the gallery.
                            let left = full_left.max(client.left);
                            let top = full_top.max(client.top);
                            let right = full_right.min(client.right);
                            let bottom = full_bottom.min(client.bottom);
                            if left < right && top < bottom {
                                let bounds = (left, top, right - left, bottom - top);
                                if *last_bounds != Some(bounds) {
                                    match win_sysinfo::dwm_thumb::position_thumb_host(
                                        *host, bounds.0, bounds.1, bounds.2, bounds.3,
                                    ) {
                                        Ok(()) => *last_bounds = Some(bounds),
                                        Err(error) => {
                                            preview_log(&format!(
                                                "dwm_thumb position_failed hwnd={} error={error} bounds={bounds:?}",
                                                *hwnd
                                            ));
                                        }
                                    }
                                }
                                let dest = windows::Win32::Foundation::RECT {
                                    left: full_left - left,
                                    top: full_top - top,
                                    right: full_right - left,
                                    bottom: full_bottom - top,
                                };
                                let dest_key = (dest.left, dest.top, dest.right, dest.bottom);
                                if *last_dest != Some(dest_key) || !*shown {
                                    if let Err(error) = thumb.show(dest, 255) {
                                        preview_log(&format!(
                                            "dwm_thumb update_failed hwnd={} error={error}",
                                            *hwnd
                                        ));
                                    } else {
                                        *last_dest = Some(dest_key);
                                    }
                                }
                                if !*shown && *last_dest == Some(dest_key) {
                                    *shown = true;
                                    preview_log(&format!(
                                        "dwm_thumb shown hwnd={} bounds={bounds:?} dest=({},{},{},{})",
                                        *hwnd, dest.left, dest.top, dest.right, dest.bottom
                                    ));
                                }
                                if *shown {
                                    thumbs_visible = true;
                                }
                            } else {
                                win_sysinfo::dwm_thumb::hide_thumb_host(*host);
                                *shown = false;
                                *last_bounds = None;
                                *last_dest = None;
                            }
                        }
                    }
                    let mut state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    if state.errors != slot_errors {
                        state.errors = slot_errors;
                    }
                }

                let (snap_target, snap_errors) = {
                    let state = poll_shared.lock().unwrap_or_else(|err| err.into_inner());
                    (state.target.clone(), state.errors.clone())
                };
                let alive = this.update(cx, |this, cx| {
                    let mut changed = false;
                    if this.target != snap_target {
                        this.target = snap_target;
                        changed = true;
                    }
                    if this.errors != snap_errors {
                        this.errors = snap_errors;
                        changed = true;
                    }
                    // The DWM thumbnails overlay the wells; keep the GPUI
                    // bitmap path empty so no stale PNG flashes underneath.
                    if this.png.is_some() {
                        this.png = None;
                        changed = true;
                    }
                    if this.png_for != 0 {
                        this.png_for = 0;
                        changed = true;
                    }
                    if this.image_cache.is_active() {
                        this.image_cache.clear(cx);
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    if thumbs_visible {
                        win_sysinfo::dwm_thumb::hide_preview_thumb_host();
                    }
                    break;
                }
            }
        });
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            let _ = cx
                .background_spawn(async move {
                    if let Some(hwnd) = find_preview_window()
                        && is_own_window_visible(hwnd)
                        && set_own_window_visible(hwnd, false).is_ok()
                    {
                        preview_log("window=hidden via=initial");
                    }
                })
                .await;
        })
        .detach();
        Self {
            shared,
            icon_cache: RefCell::new(HashMap::new()),
            target: None,
            png: None,
            png_for: 0,
            image_cache: PreviewImageCache::default(),
            errors: HashMap::new(),
            dock,
            _poll_task,
        }
    }

    fn current_target(&self) -> Option<PreviewTarget> {
        self.target.clone().or_else(|| {
            let state = self.shared.lock().unwrap_or_else(|err| err.into_inner());
            state.target.clone()
        })
    }

    fn title_for_hwnd(target: &PreviewTarget, hwnd: isize) -> String {
        target
            .siblings
            .iter()
            .find(|(sibling, _)| *sibling == hwnd)
            .map(|(_, title)| title.clone())
            .unwrap_or_else(|| target.title.clone())
    }

    fn dismiss_preview(&mut self, reason: &str, cx: &mut Context<Self>) {
        {
            let mut state = self.shared.lock().unwrap_or_else(|err| err.into_inner());
            state.clear_target();
        }
        self.target = None;
        self.png = None;
        self.errors.clear();
        self.png_for = 0;
        self.image_cache.clear(cx);
        win_sysinfo::dwm_thumb::hide_preview_thumb_host();
        if let Some(hwnd) = find_preview_window()
            && is_own_window_visible(hwnd)
            && set_own_window_visible(hwnd, false).is_ok()
        {
            preview_log(&format!("hidden reason={reason}"));
        }
        cx.notify();
    }

    fn activate_window(&mut self, hwnd: isize, cx: &mut Context<Self>) {
        let Some(target) = self.current_target() else {
            return;
        };
        let title = Self::title_for_hwnd(&target, hwnd);
        let button_rect = preview_target_button_rect(&target, self.dock);
        let was_minimized = is_window_minimized(hwnd);
        win_sysinfo::dwm_thumb::hide_preview_thumb_host();
        let activated = if was_minimized {
            win_sysinfo::window_anim::restore_from_taskbar(hwnd, button_rect)
                .or_else(|_| toggle_shell_window(hwnd))
                .is_ok()
        } else {
            activate_shell_window(hwnd).is_ok()
        };
        preview_log(&format!(
            "action=activate hwnd={} title=\"{}\" ok={activated} anchored={was_minimized}",
            hwnd,
            sanitize_log_text(&title)
        ));
        self.dismiss_preview("click", cx);
    }

    /// Top-right close button on a preview card: posts WM_CLOSE to that card's
    /// window (native taskbar preview behavior) and dismisses the preview.
    fn close_window(&mut self, hwnd: isize, cx: &mut Context<Self>) {
        let Some(target) = self.current_target() else {
            return;
        };
        let title = Self::title_for_hwnd(&target, hwnd);
        let closed = close_shell_window(hwnd).is_ok();
        preview_log(&format!(
            "action=close hwnd={} title=\"{}\" ok={closed}",
            hwnd,
            sanitize_log_text(&title)
        ));
        self.dismiss_preview("close", cx);
    }

    /// "结束应用" on a preview card: terminates the process that owns the
    /// card's window, falling back to a normal window close for protected
    /// system/UWP frame-host processes or when termination is denied.
    fn end_app_window(&mut self, hwnd: isize, cx: &mut Context<Self>) {
        let Some(target) = self.current_target() else {
            return;
        };
        let title = Self::title_for_hwnd(&target, hwnd);
        match end_task_for_window(hwnd) {
            Ok(image) => {
                preview_log(&format!(
                    "action=end_task hwnd={} title=\"{}\" ok=true image=\"{}\"",
                    hwnd,
                    sanitize_log_text(&title),
                    sanitize_log_text(&image)
                ));
            }
            Err(error) => {
                preview_log(&format!(
                    "action=end_task hwnd={} title=\"{}\" ok=false error=\"{}\"",
                    hwnd,
                    sanitize_log_text(&title),
                    sanitize_log_text(&error)
                ));
                let closed = close_shell_window(hwnd).is_ok();
                preview_log(&format!(
                    "action=close_fallback hwnd={} title=\"{}\" ok={closed}",
                    hwnd,
                    sanitize_log_text(&title)
                ));
            }
        }
        self.dismiss_preview("end_task", cx);
    }
}

impl Render for TaskPreviewApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !window.is_window_hovered() {
            let popup_hovered = {
                let state = self.shared.lock().unwrap_or_else(|err| err.into_inner());
                state.target.is_some() && state.popup_hovered
            };
            if popup_hovered {
                set_popup_hover(&self.shared, false);
            }
        }
        let shared_in = self.shared.clone();
        let hover_in = cx.listener(
            move |_this: &mut Self, _: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>| {
                set_popup_hover(&shared_in, true);
            },
        );
        let shared_out = self.shared.clone();
        let hover_out = cx.listener(
            move |_this: &mut Self, _: &MouseExitEvent, _: &mut Window, _: &mut Context<Self>| {
                set_popup_hover(&shared_out, false);
            },
        );
        let target = self.target.clone();
        let cards: Vec<(isize, String)> = target
            .as_ref()
            .map(|target| {
                if target.siblings.is_empty() {
                    vec![(target.hwnd, target.title.clone())]
                } else {
                    target.siblings.clone()
                }
            })
            .unwrap_or_default();
        let layout = target
            .as_ref()
            .map(preview_layout)
            .unwrap_or(PreviewLayout {
                cards: 1,
                columns: 1,
                rows: 1,
                thumb_w: THUMB_W as f32,
                thumb_h: THUMB_H as f32,
                panel_w: PREVIEW_W,
                panel_h: PREVIEW_H,
            });
        let icon = target
            .as_ref()
            .and_then(|target| target.exe_path.as_deref())
            .and_then(|path| icon_for(&self.icon_cache, path, false, 16));

        let mut rows = v_flex().w_full().flex_none().gap(px(PREVIEW_ROW_GAP));
        for row_index in 0..layout.rows {
            let mut row = h_flex()
                .w_full()
                .flex_none()
                .items_start()
                .gap(px(PREVIEW_COLUMN_GAP));
            let mut has_card = false;
            for column_index in 0..layout.columns {
                let index = row_index * layout.columns + column_index;
                let Some((hwnd, title)) = cards.get(index).cloned() else {
                    continue;
                };
                has_card = true;
                let activate_click = cx.listener(
                    move |this: &mut Self,
                          _: &ClickEvent,
                          _: &mut Window,
                          cx: &mut Context<Self>| {
                        this.activate_window(hwnd, cx);
                    },
                );
                let close_click = cx.listener(
                    move |this: &mut Self,
                          _: &ClickEvent,
                          _: &mut Window,
                          cx: &mut Context<Self>| {
                        cx.stop_propagation();
                        this.close_window(hwnd, cx);
                    },
                );
                let end_click = cx.listener(
                    move |this: &mut Self,
                          _: &ClickEvent,
                          _: &mut Window,
                          cx: &mut Context<Self>| {
                        cx.stop_propagation();
                        this.end_app_window(hwnd, cx);
                    },
                );
                let thumb_error = self.errors.contains_key(&hwnd);
                let thumb: AnyElement = if thumb_error {
                    div()
                        .text_size(px(12.))
                        .text_color(themed_rgba(0xffffff99))
                        .child(win_locale::tr("无法生成窗口预览"))
                        .into_any_element()
                } else {
                    div().size_full().into_any_element()
                };
                let card = v_flex()
                    .id(format!("preview-card-{hwnd}"))
                    .w(px(layout.thumb_w))
                    .h(px(layout.row_height()))
                    .flex_none()
                    .gap(px(PREVIEW_HEADER_GAP))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff0a)))
                    .on_click(activate_click)
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(PREVIEW_HEADER_H))
                            .items_center()
                            .gap(px(6.))
                            .child(icon_element(icon.clone(), &title, 16))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(themed_rgb(0xf4f7fb))
                                    .child(truncate_chars(&title, 20)),
                            )
                            .child(
                                div()
                                    .id(format!("task-preview-end-app-{hwnd}"))
                                    .h(px(20.))
                                    .px(px(7.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(themed_rgba(0xffffff1f))
                                    .bg(themed_rgba(0xffffff12))
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(themed_rgba(0xe81123cc))
                                            .border_color(themed_rgba(0xff9a9acc))
                                    })
                                    .on_click(end_click)
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(themed_rgba(0xffffffe6))
                                            .child(win_locale::tr("结束应用")),
                                    ),
                            )
                            .child(
                                div()
                                    .id(format!("task-preview-close-{hwnd}"))
                                    .w(px(22.))
                                    .h(px(22.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(themed_rgba(0xe81123cc)))
                                    .on_click(close_click)
                                    .child(
                                        div()
                                            .text_size(px(15.))
                                            .text_color(themed_rgba(0xffffffe6))
                                            .child("×"),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .id(format!("task-preview-thumb-{hwnd}"))
                            .w(px(layout.thumb_w))
                            .h(px(layout.thumb_h))
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .rounded(px(4.))
                            .bg(themed_rgba(0x0d1016))
                            .child(thumb),
                    );
                row = row.child(card);
            }
            if has_card {
                rows = rows.child(row);
            }
        }

        let footer = if cards.len() > 1 {
            win_locale::tr("全部窗口已展开 · 单击任意预览切换 · 右上角关闭窗口 / 结束应用")
        } else {
            win_locale::tr("单击切换 · 右上角 × 关闭窗口，也可结束应用")
        };
        div()
            .id("task-preview-card")
            .size_full()
            .rounded(px(8.))
            .bg(themed_rgba(0x1f2633fa))
            .border_1()
            .border_color(themed_rgba(0xffffff2b))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .on_mouse_move(hover_in)
            .on_mouse_exit(hover_out)
            .child(rows)
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .text_color(themed_rgba(0xffffff88))
                    .child(footer),
            )
    }
}

struct TaskViewApp {
    focus_handle: FocusHandle,
    windows: Vec<ShellWindow>,
    icon_cache: IconCache,
    thumbs: HashMap<isize, Arc<Image>>,
    status: Option<String>,
    visible_cached: bool,
    _poll_task: Task<()>,
}

impl TaskViewApp {
    fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _poll_task = cx.spawn(async move |this, cx| {
            let mut last_visible = false;
            let mut last_hwnds: Vec<isize> = Vec::new();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let visible = find_task_view_window().is_some_and(is_own_window_visible);
                let mut windows = Vec::new();
                let mut captures: Vec<(isize, Vec<u8>)> = Vec::new();
                if visible {
                    windows = cx
                        .background_spawn(async move { enumerate_shell_windows() })
                        .await;
                    let hwnds: Vec<isize> = windows.iter().map(|window| window.hwnd).collect();
                    if !last_visible || hwnds != last_hwnds {
                        let to_capture = windows.clone();
                        let raw = cx
                            .background_spawn(async move {
                                let mut output = Vec::new();
                                for window in to_capture.into_iter().take(24) {
                                    if let Ok(thumb) =
                                        capture_window_thumbnail(window.hwnd, 420, 236)
                                    {
                                        output.push((window.hwnd, thumb.png));
                                    }
                                }
                                output
                            })
                            .await;
                        captures = raw;
                        last_hwnds = hwnds;
                    }
                } else {
                    last_hwnds.clear();
                }
                let became_visible = visible && !last_visible;
                let became_hidden = !visible && last_visible;
                last_visible = visible;
                let alive = this.update(cx, |this, cx| {
                    let mut changed = false;
                    if became_visible {
                        TASKVIEW_INTERNAL_HIDE.store(false, Ordering::SeqCst);
                        this.visible_cached = true;
                        this.status = None;
                        this.windows = windows;
                        this.thumbs.clear();
                        for (hwnd, png) in captures {
                            this.thumbs
                                .insert(hwnd, Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                        }
                        task_view_log(&format!(
                            "panel=shown windows={} thumbs={}",
                            this.windows.len(),
                            this.thumbs.len()
                        ));
                        changed = true;
                    } else if visible {
                        if !windows.is_empty() && this.windows != windows {
                            this.windows = windows;
                            changed = true;
                        }
                        let mut added = false;
                        for (hwnd, png) in captures {
                            this.thumbs
                                .insert(hwnd, Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                            added = true;
                        }
                        if added {
                            task_view_log(&format!(
                                "thumbs-updated windows={} thumbs={}",
                                this.windows.len(),
                                this.thumbs.len()
                            ));
                            changed = true;
                        }
                    } else if became_hidden {
                        let internal_hide = TASKVIEW_INTERNAL_HIDE.swap(false, Ordering::SeqCst);
                        let was_cached = this.visible_cached;
                        this.visible_cached = false;
                        this.thumbs.clear();
                        this.windows.clear();
                        if was_cached && !internal_hide {
                            task_view_log("panel=hidden via=external");
                        }
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        // Start hidden; GPUI creates windows visible by default.
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            let _ = cx
                .background_spawn(async move {
                    let hidden = find_task_view_window()
                        .is_some_and(|hwnd| set_own_window_visible(hwnd, false).is_ok());
                    if hidden {
                        task_view_log("panel=hidden via=initial");
                    }
                    hidden
                })
                .await;
        })
        .detach();
        Self {
            focus_handle: cx.focus_handle(),
            windows: Vec::new(),
            icon_cache: RefCell::new(HashMap::new()),
            thumbs: HashMap::new(),
            status: None,
            visible_cached: false,
            _poll_task,
        }
    }

    fn hide(&mut self, reason: &str) {
        // Publish the marker before the Win32 hide (not after) so the polling
        // task's visibility snapshot can never race ahead of the flag and log
        // a spurious `panel=hidden via=external`.
        TASKVIEW_INTERNAL_HIDE.store(true, Ordering::SeqCst);
        if set_task_view_visible(false).is_err() {
            TASKVIEW_INTERNAL_HIDE.store(false, Ordering::SeqCst);
        }
        self.visible_cached = false;
        self.windows.clear();
        self.thumbs.clear();
        self.status = None;
        task_view_log(&format!("panel=hidden via={reason}"));
    }

    fn card(&self, window: &ShellWindow, cx: &mut Context<Self>) -> AnyElement {
        let hwnd = window.hwnd;
        let title = if window.title.trim().is_empty() {
            win_locale::tr("未命名窗口").to_string()
        } else {
            window.title.clone()
        };
        let log_title = sanitize_log_text(&title);
        let icon = icon_element(
            window
                .exe_path
                .as_deref()
                .and_then(|path| icon_for(&self.icon_cache, path, false, 20)),
            &title,
            20,
        );
        let thumb: AnyElement = if let Some(image) = self.thumbs.get(&hwnd) {
            img(image.clone())
                .w(px(336.))
                .h(px(190.))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            div()
                .text_size(px(12.))
                .text_color(themed_rgba(0xffffff88))
                .child(if window.minimized {
                    win_locale::tr("窗口已最小化")
                } else {
                    win_locale::tr("正在生成窗口预览…")
                })
                .into_any_element()
        };
        let click = cx.listener(
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                task_view_log(&format!("activate hwnd={} title=\"{}\"", hwnd, log_title));
                match activate_shell_window(hwnd) {
                    Ok(()) => {
                        this.hide("activate");
                    }
                    Err(code) => {
                        this.status = Some(win_locale::tr_format!("无法切换到窗口（错误 {code}）"));
                        task_view_log(&format!("activate error={code}"));
                    }
                }
                cx.notify();
            },
        );
        v_flex()
            .id(format!("taskview-card-{hwnd}"))
            .w(px(360.))
            .h(px(252.))
            .p(px(12.))
            .gap(px(8.))
            .rounded(px(10.))
            .bg(themed_rgb(0x242b36))
            .border_1()
            .border_color(themed_rgba(0xffffff26))
            .cursor_pointer()
            .hover(|s| {
                s.bg(themed_rgb(0x303a48))
                    .border_color(themed_rgb(0x4cc2ff))
            })
            .on_click(click)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
                            .text_color(themed_rgb(0xf2f5f9))
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(themed_rgba(0xffffff88))
                            .child(win_locale::tr("单击切换")),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .h(px(190.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(themed_rgb(0x0c1016))
                    .overflow_hidden()
                    .child(thumb),
            )
            .into_any_element()
    }
}

impl Render for TaskViewApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut grid = v_flex().w_full().gap(px(18.));
        if self.windows.is_empty() {
            grid = grid.child(
                h_flex()
                    .w_full()
                    .h(px(280.))
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(16.))
                            .text_color(themed_rgba(0xffffff99))
                            .child(win_locale::tr("没有打开的窗口")),
                    ),
            );
        } else {
            let cards: Vec<&ShellWindow> = self.windows.iter().collect();
            for row in cards.chunks(6) {
                let mut line = h_flex().w_full().gap(px(18.)).items_start();
                for window in row {
                    line = line.child(self.card(window, cx));
                }
                grid = grid.child(line);
            }
        }
        let close_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                this.hide("close");
                cx.notify();
            },
        );
        let header = h_flex()
            .w_full()
            .h(px(32.))
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(20.))
                    .text_color(themed_rgb(0xf2f5f9))
                    .child(win_locale::tr("任务视图")),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(themed_rgba(0xffffff88))
                    .child(win_locale::tr_format!(
                        "{} 个打开的窗口 · 单击卡片切换",
                        self.windows.len()
                    )),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("taskview-close")
                    .w(px(30.))
                    .h(px(30.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                    .on_click(close_click)
                    .child(
                        div()
                            .text_size(px(18.))
                            .text_color(themed_rgba(0xffffffcc))
                            .child("×"),
                    ),
            );
        v_flex()
            .id("taskview-root")
            .relative()
            .size_full()
            .p(px(32.))
            .gap(px(18.))
            .rounded(px(12.))
            .bg(themed_rgba(0x10141bf5))
            .border_1()
            .border_color(themed_rgba(0xffffff24))
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_click(cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.hide("backdrop");
                    cx.notify();
                },
            ))
            .on_key_down(cx.listener(
                |this: &mut Self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                    if event.keystroke.key == "escape" {
                        this.hide("escape");
                        cx.notify();
                        cx.stop_propagation();
                    }
                },
            ))
            .child(header)
            .child(grid)
            .when_some(self.status.clone(), |d, message| {
                d.child(
                    div()
                        .absolute()
                        .left(px(32.))
                        .right(px(32.))
                        .bottom(px(20.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(themed_rgba(0x000000d9))
                        .text_size(px(12.))
                        .text_color(themed_rgb(0xf3f6fa))
                        .occlude()
                        .child(message),
                )
            })
    }
}

struct TrayOverflowApp {
    focus_handle: FocusHandle,
    icons: Vec<TrayIconEntry>,
    visible: Arc<Mutex<HashSet<String>>>,
    order: Arc<Mutex<Vec<String>>>,
    monitor_rect: ScreenRect,
    monitor_scale: f32,
    dock: DockEdge,
    flash_events: Vec<FlashEvent>,
    flash_phase_on: bool,
    flash_blink_epoch_ms: u64,
    tray_images: RefCell<HashMap<(usize, u32), TrayImageEntry>>,
    status: Option<String>,
    click_generation: u64,
    _refresh_task: Task<()>,
}

fn snapshot_hidden_tray_icons(
    prefs: &Arc<Mutex<HashSet<String>>>,
    order: &Arc<Mutex<Vec<String>>>,
) -> Vec<TrayIconEntry> {
    let visible = prefs.lock().map(|set| set.clone()).unwrap_or_default();
    let order = order.lock().map(|order| order.clone()).unwrap_or_default();
    let icons = SHARED_TRAY_STORE
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .and_then(|store| {
            store.lock().ok().map(|mut icons| {
                win_sysinfo::tray_icons::prune_stale_icons(&mut icons);
                icons.clone()
            })
        })
        .unwrap_or_default();
    let effective =
        library::compute_effective_tray_visible(&icons, &visible, &library::load_tray_hidden());
    sort_tray_icons_for_area(icons, &effective, &order, false)
}

fn snapshot_visible_tray_keys(
    prefs: &Arc<Mutex<HashSet<String>>>,
    order: &Arc<Mutex<Vec<String>>>,
) -> Vec<String> {
    let visible = prefs.lock().map(|set| set.clone()).unwrap_or_default();
    let order = order.lock().map(|order| order.clone()).unwrap_or_default();
    let icons = SHARED_TRAY_STORE
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .and_then(|store| {
            store.lock().ok().map(|mut icons| {
                win_sysinfo::tray_icons::prune_stale_icons(&mut icons);
                icons.clone()
            })
        })
        .unwrap_or_default();
    let effective =
        library::compute_effective_tray_visible(&icons, &visible, &library::load_tray_hidden());
    sort_tray_icons_for_area(icons, &effective, &order, true)
        .iter()
        .map(tray_icon_key)
        .collect()
}

impl TrayOverflowApp {
    fn new(
        cx: &mut Context<Self>,
        visible: Arc<Mutex<HashSet<String>>>,
        order: Arc<Mutex<Vec<String>>>,
        monitor_rect: ScreenRect,
        monitor_scale: f32,
        dock: DockEdge,
    ) -> Self {
        let icons = snapshot_hidden_tray_icons(&visible, &order);
        let poll_visible = visible.clone();
        let poll_order = order.clone();
        let _refresh_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let poll_visible = poll_visible.clone();
                let poll_order = poll_order.clone();
                let (hidden, flash_events) = cx
                    .background_spawn(async move {
                        (
                            snapshot_hidden_tray_icons(&poll_visible, &poll_order),
                            flash_snapshot(),
                        )
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let mut changed = false;
                    let content_changed = this.icons != hidden;
                    if content_changed {
                        this.tray_images.borrow_mut().retain(|(owner, id), _| {
                            hidden
                                .iter()
                                .any(|entry| entry.owner_hwnd == *owner && entry.id == *id)
                        });
                        this.icons = hidden;
                        changed = true;
                    }
                    if this.flash_events != flash_events {
                        this.flash_events = flash_events;
                        changed = true;
                    }
                    let now_ms = unix_ms();
                    let any_flash = this.icons.iter().any(|entry| {
                        tray_entry_attention_active(entry, now_ms)
                            || tray_entry_matches_flash(entry, &this.flash_events)
                    });
                    let phase_on = if any_flash {
                        if this.flash_blink_epoch_ms == 0 {
                            this.flash_blink_epoch_ms = now_ms;
                        }
                        let elapsed = now_ms.saturating_sub(this.flash_blink_epoch_ms);
                        (elapsed / 500).is_multiple_of(2)
                    } else {
                        this.flash_blink_epoch_ms = 0;
                        false
                    };
                    if this.flash_phase_on != phase_on {
                        this.flash_phase_on = phase_on;
                        changed = true;
                    }
                    if content_changed
                        && let Some(hwnd) = find_tray_overflow_window()
                        && is_own_window_visible(hwnd)
                    {
                        if this.icons.is_empty() {
                            hide_tray_overflow_window();
                            tray_log("overflow hidden reason=empty");
                        } else {
                            if let Some(taskbar_hwnd) = tray_overflow_anchor_taskbar() {
                                position_tray_overflow_window(taskbar_hwnd, this.icons.len());
                            }
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            let _ = cx
                .background_spawn(async move {
                    if find_tray_overflow_window().is_some() {
                        hide_tray_overflow_window();
                    }
                })
                .await;
        })
        .detach();
        Self {
            focus_handle: cx.focus_handle(),
            icons,
            visible,
            order,
            monitor_rect,
            monitor_scale,
            dock,
            flash_events: Vec::new(),
            flash_phase_on: false,
            flash_blink_epoch_ms: 0,
            tray_images: RefCell::new(HashMap::new()),
            status: None,
            click_generation: 0,
            _refresh_task,
        }
    }

    fn icon_button(
        &self,
        entry: &TrayIconEntry,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = entry.png.as_ref().map(|png| {
            let key = (entry.owner_hwnd, entry.id);
            let mut cache = self.tray_images.borrow_mut();
            if let Some((cached_png, image)) = cache.get(&key)
                && cached_png == png
            {
                return image.clone();
            }
            let image = Arc::new(Image::from_bytes(ImageFormat::Png, png.clone()));
            cache.insert(key, (png.clone(), image.clone()));
            image
        });
        let owner = entry.owner_hwnd;
        let id = entry.id;
        let tip = entry.tip.clone();
        let key = tray_icon_key(entry);
        let key_for_click = key.clone();
        let entry_for_click = entry.clone();
        let click = cx.listener(
            move |this: &mut Self, event: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if tray_drag_should_suppress_click(&key_for_click) {
                    return;
                }
                clear_tray_tooltip();
                clear_flash_for_tray_entry(&entry_for_click, &mut this.flash_events);
                let clicked_key = tray_icon_key(&entry_for_click);
                for item in &mut this.icons {
                    if tray_icon_key(item) == clicked_key {
                        item.attention_at_ms = 0;
                        clear_tray_message_fields(item);
                    }
                }
                this.flash_phase_on = false;
                cx.notify();
                let double = event.click_count().is_multiple_of(2);
                let kind = if double {
                    TrayClickKind::DoubleClick
                } else {
                    TrayClickKind::Left
                };
                if !post_tray_click(&entry_for_click, kind) {
                    this.status = Some(win_locale::tr("托盘图标无法回调").to_string());
                    cx.notify();
                    return;
                }
                this.click_generation = this.click_generation.wrapping_add(1);
                let generation = this.click_generation;
                if double {
                    hide_tray_overflow_window();
                    return;
                }
                // Native Explorer keeps the overflow flyout alive through the
                // double-click interval so the second click can reach the
                // icon; hide it shortly after a lone click instead of
                // swallowing the second click of a double click. Use the same
                // system interval GPUI uses for click_count, plus a small
                // margin for the post-hide animation/scheduling.
                let hide_delay = double_click_time_ms().saturating_add(60);
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(hide_delay))
                        .await;
                    let _ = this.update(cx, |this, _cx| {
                        if this.click_generation == generation {
                            hide_tray_overflow_window();
                        }
                    });
                })
                .detach();
            },
        );
        let entry_for_right = entry.clone();
        let right_click = cx.listener(
            move |this: &mut Self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                clear_tray_tooltip();
                clear_flash_for_tray_entry(&entry_for_right, &mut this.flash_events);
                let clicked_key = tray_icon_key(&entry_for_right);
                for item in &mut this.icons {
                    if tray_icon_key(item) == clicked_key {
                        item.attention_at_ms = 0;
                        clear_tray_message_fields(item);
                    }
                }
                if !post_tray_click(&entry_for_right, TrayClickKind::Right) {
                    this.status = Some(win_locale::tr("托盘图标无法右键回调").to_string());
                    cx.notify();
                    return;
                }
                this.click_generation = this.click_generation.wrapping_add(1);
                hide_tray_overflow_window();
            },
        );
        let prefs = self.visible.clone();
        let order_prefs = self.order.clone();
        let visible_keys = snapshot_visible_tray_keys(&self.visible, &self.order);
        let hidden_keys: Vec<String> = self.icons.iter().map(tray_icon_key).collect();
        let key_for_drag = key.clone();
        let drag_scale = self.monitor_scale;
        let drag_down = cx.listener(
            move |_this: &mut Self, _: &MouseDownEvent, _: &mut Window, _: &mut Context<Self>| {
                spawn_tray_icon_drag_watch(TrayDragContext {
                    key: key_for_drag.clone(),
                    from_overflow: true,
                    start_index: index,
                    visible_keys: visible_keys.clone(),
                    hidden_keys: hidden_keys.clone(),
                    taskbar_hwnd: 0,
                    monitor_scale: drag_scale,
                    prefs: prefs.clone(),
                    order_prefs: order_prefs.clone(),
                });
            },
        );
        let hover_key = key.clone();
        let hover_entry = entry.clone();
        let hover_monitor = self.monitor_rect;
        let hover_scale = self.monitor_scale;
        let hover_dock = self.dock;
        let hover = cx.listener(
            move |_this: &mut Self, hovered: &bool, _: &mut Window, _: &mut Context<Self>| {
                if *hovered {
                    let slot_rect = overflow_tray_slot_rect(index, hover_scale);
                    if let Some(rect) = slot_rect {
                        register_tray_slot_rect(hover_entry.owner_hwnd, hover_entry.id, rect);
                    }
                    tray_forward_hover_callback(&hover_entry, 0);
                    let anchor = slot_rect.or_else(|| {
                        cursor_point()
                            .and_then(|point| overflow_tray_anchor_rect(hover_scale, point))
                    });
                    tray_tooltip_show(
                        hover_key.clone(),
                        hover_entry.clone(),
                        hover_monitor,
                        hover_scale,
                        hover_dock,
                        anchor,
                    );
                } else {
                    tray_tooltip_hide(&hover_key);
                }
            },
        );
        let flash_on = !entry.icon_blank
            && tray_entry_attention_active(entry, unix_ms())
            && self.flash_phase_on;
        let move_entry = entry.clone();
        h_flex()
            .id(("tray-overflow-icon", ((owner as u64) << 32) ^ id as u64))
            .w(px(TRAY_OVERFLOW_CELL))
            .h(px(TRAY_OVERFLOW_CELL))
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff22)))
            .when(flash_on, |d| d.bg(themed_rgba(0xf08a2ecc)))
            .on_hover(hover)
            .on_mouse_move(move |_: &MouseMoveEvent, _: &mut Window, _: &mut App| {
                tray_forward_hover_callback(&move_entry, 60);
            })
            .on_click(click)
            .on_mouse_down(MouseButton::Left, drag_down)
            .on_mouse_down(MouseButton::Right, right_click)
            .child(if entry.icon_blank {
                div().w(px(16.)).h(px(16.)).into_any_element()
            } else {
                icon_element(
                    image,
                    if tip.is_empty() {
                        win_locale::tr("托")
                    } else {
                        &tip
                    },
                    16,
                )
            })
            .into_any_element()
    }
}

impl Render for TrayOverflowApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Proactively publish slot rects for every icon currently inside the
        // visible overflow flyout so `Shell_NotifyIconGetRect` never has to fall
        // back to cursor coordinates before the user hovers an icon.
        let flyout_visible = find_tray_overflow_window().is_some_and(is_own_window_visible);
        if flyout_visible {
            for (index, entry) in self.icons.iter().enumerate() {
                if let Some(rect) = overflow_tray_slot_rect(index, self.monitor_scale) {
                    register_tray_slot_rect(entry.owner_hwnd, entry.id, rect);
                }
            }
        }
        let mut grid = v_flex().gap(px(TRAY_OVERFLOW_GAP)).items_start();
        let cols = TRAY_OVERFLOW_COLS.max(1);
        for (row_index, chunk) in self.icons.chunks(cols).enumerate() {
            let mut row = h_flex().gap(px(TRAY_OVERFLOW_GAP));
            for (col_index, entry) in chunk.iter().enumerate() {
                row = row.child(self.icon_button(entry, row_index * cols + col_index, cx));
            }
            grid = grid.child(row);
        }
        let body: AnyElement = if self.icons.is_empty() {
            div()
                .px(px(4.))
                .py(px(6.))
                .text_size(px(12.))
                .text_color(themed_rgb(0xc9ced6))
                .child(win_locale::tr("没有隐藏的图标"))
                .into_any_element()
        } else {
            // The flyout frame is sized to this compact grid before showing
            // (while hidden), so the content fills it without clipping or an
            // oversized empty 5x4 body.
            grid.into_any_element()
        };
        div()
            .id("tray-overflow-root")
            .size_full()
            .flex()
            .flex_col()
            .p(px(TRAY_OVERFLOW_PAD))
            .bg(themed_rgb(0x222a32))
            .rounded(px(8.))
            .border_1()
            .border_color(themed_rgba(0xffffff1a))
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(
                |_this: &mut Self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                    if event.keystroke.key == "escape" {
                        hide_tray_overflow_window();
                        cx.stop_propagation();
                    }
                },
            ))
            .when_some(self.status.clone(), |d, message| {
                d.child(
                    div()
                        .mt(px(4.))
                        .text_size(px(11.))
                        .text_color(themed_rgb(0xff8a80))
                        .child(message),
                )
            })
            .child(body)
    }
}

/// Merges legacy `Shell_NotifyIcon` balloons with toasts read from the Windows
/// Push Notification Platform database, ordered oldest first so the panel and
/// bell behave like the native notification center.
fn all_notifications_snapshot() -> Vec<TrayNotification> {
    let mut list = notifications_snapshot();
    if let Ok(mut native) = windows_notifications::windows_notifications_snapshot() {
        list.append(&mut native);
    }
    list.sort_by(|a, b| {
        a.arrival_ms
            .cmp(&b.arrival_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    list
}

fn notification_icon_png(app_id: &str) -> Option<Vec<u8>> {
    let id = app_id.trim();
    if id.is_empty() {
        return None;
    }
    if let Ok(bytes) = win_fs::extract_apps_folder_icon_png(id, 48) {
        return Some(bytes);
    }
    if id.to_ascii_lowercase().starts_with("windows.defender") {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        for name in ["SecurityHealthSystray.exe", "SecurityHealthUI.exe"] {
            let path = PathBuf::from(&root).join("System32").join(name);
            if path.exists()
                && let Ok(bytes) = win_fs::extract_icon_png(&path, false, 48)
            {
                return Some(bytes);
            }
        }
    }
    None
}

fn cached_notification_icon(
    cache: &RefCell<HashMap<String, Option<Arc<Image>>>>,
    app_id: &str,
) -> Option<Arc<Image>> {
    let key = app_id.trim().to_string();
    if key.is_empty() {
        return None;
    }
    if let Some(existing) = cache.borrow().get(&key) {
        return existing.clone();
    }
    let image =
        notification_icon_png(&key).map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    cache.borrow_mut().insert(key, image.clone());
    image
}

fn notification_monogram(source: &str, size: f32) -> AnyElement {
    const COLORS: [u32; 6] = [0x2d6cdf, 0x3a8f5c, 0x9a5cd0, 0xc76b2b, 0x2b8a9b, 0xb54a5a];
    let initial = source
        .trim()
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_else(|| "N".to_string());
    let hash = source
        .bytes()
        .fold(0usize, |acc, byte| acc.wrapping_add(byte as usize));
    let color = COLORS[hash % COLORS.len()];
    div()
        .w(px(size))
        .h(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(themed_rgb(color))
        .text_size(px(size * 0.44))
        .text_color(themed_rgb(0xffffff))
        .child(initial)
        .into_any_element()
}

struct QuickPanelApp {
    mode: TrayPanelMode,
    focus_handle: FocusHandle,
    state: QuickSettingsState,
    audio: Option<win_sysinfo::audio::AudioState>,
    volume_dragging: bool,
    volume_last_sent: Option<u8>,
    brightness: Option<win_sysinfo::brightness::BrightnessState>,
    brightness_dragging: bool,
    brightness_last_sent: Option<u8>,
    calendar_year: i32,
    calendar_month: u32,
    calendar_today: (i32, u32, u32),
    calendar_selected: Option<(i32, u32, u32)>,
    radios: Vec<win_sysinfo::radio::RadioInfo>,
    show_devices: bool,
    notifications: Vec<TrayNotification>,
    notification_icons: RefCell<HashMap<String, Option<Arc<Image>>>>,
    notification_scroll: ScrollHandle,
    dnd: bool,
    status: Option<(String, Instant)>,
    dry_run_open: bool,
    was_active: bool,
    visible_cached: bool,
    _activation_sub: Option<Subscription>,
    _refresh_task: Task<()>,
}

impl QuickPanelApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        dry_run_open: bool,
        mode: TrayPanelMode,
    ) -> Self {
        let state = read_quick_settings_state();
        let audio = win_sysinfo::audio::default_render_state();
        let brightness = win_sysinfo::brightness::default_brightness_state();
        let today = calendar::today();
        if let Some(b) = brightness {
            quick_log(&format!(
                "brightness=state percent={} min={} current={} max={}",
                b.percent, b.min, b.current, b.max
            ));
        }
        let notifications = all_notifications_snapshot();
        let dnd = windows_notifications::dnd_enabled();
        let _refresh_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let state = cx
                    .background_spawn(async move { read_quick_settings_state() })
                    .await;
                let audio = cx
                    .background_spawn(async move { win_sysinfo::audio::default_render_state() })
                    .await;
                let brightness = cx
                    .background_spawn(
                        async move { win_sysinfo::brightness::default_brightness_state() },
                    )
                    .await;
                let notifications = cx
                    .background_spawn(async move { all_notifications_snapshot() })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let mut changed = false;
                    if this.state != state {
                        this.state = state;
                        changed = true;
                    }
                    if !this.dry_run_open && !this.volume_dragging && this.audio != audio {
                        this.audio = audio;
                        changed = true;
                    }
                    if !this.dry_run_open
                        && !this.brightness_dragging
                        && this.brightness != brightness
                    {
                        this.brightness = brightness;
                        changed = true;
                    }
                    if this.notifications != notifications {
                        this.notifications = notifications;
                        changed = true;
                    }
                    if let Some((_, at)) = &this.status
                        && at.elapsed() > Duration::from_secs(4)
                    {
                        this.status = None;
                        changed = true;
                    }
                    let visible =
                        find_tray_panel_window(this.mode).is_some_and(is_own_window_visible);
                    if visible != this.visible_cached {
                        this.visible_cached = visible;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        // The flyout starts hidden; GPUI creates windows visible, so hide it
        // right after the first frame has been scheduled.
        cx.spawn(async move |_this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;
            let _ = cx
                .background_spawn(async move {
                    let hidden =
                        win_sysinfo::shell_windows::find_own_window_by_title(mode.window_title())
                            .is_some_and(|hwnd| set_own_window_visible(hwnd, false).is_ok());
                    if hidden {
                        quick_log(&format!("{}=hidden via=initial", mode.log_key()));
                    }
                    hidden
                })
                .await;
        })
        .detach();
        let mut app = Self {
            mode,
            focus_handle: cx.focus_handle(),
            state,
            audio,
            volume_dragging: false,
            volume_last_sent: None,
            brightness,
            brightness_dragging: false,
            brightness_last_sent: None,
            calendar_year: today.0,
            calendar_month: today.1,
            calendar_today: today,
            calendar_selected: Some(today),
            radios: win_sysinfo::radio::radios().unwrap_or_default(),
            show_devices: false,
            notifications,
            notification_icons: RefCell::new(HashMap::new()),
            notification_scroll: ScrollHandle::new(),
            dnd,
            status: None,
            dry_run_open,
            was_active: false,
            visible_cached: false,
            _activation_sub: None,
            _refresh_task,
        };
        let sub = cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            if this.was_active && !active {
                this.hide_panel();
                cx.notify();
            }
            this.was_active = active;
        });
        app._activation_sub = Some(sub);
        app
    }

    fn set_status(&mut self, message: impl Into<String>) {
        self.status = Some((message.into(), Instant::now()));
    }

    fn toggle_devices_view(&mut self, cx: &mut Context<Self>) {
        self.show_devices = !self.show_devices;
        if self.show_devices {
            self.radios = win_sysinfo::radio::radios().unwrap_or_default();
        }
        quick_log(&format!(
            "devices=toggle shown={} count={}",
            self.show_devices,
            self.radios.len()
        ));
        cx.notify();
    }

    fn toggle_radio_kind(&mut self, kind: win_sysinfo::radio::RadioKindId, cx: &mut Context<Self>) {
        let Some(current) = self.radios.iter().find(|radio| radio.kind == kind) else {
            quick_log(&format!(
                "radio=toggle kind={} error=not_found",
                kind.label()
            ));
            self.set_status(win_locale::tr_format!("未找到{}设备", kind.label()));
            cx.notify();
            return;
        };
        let target = !current.on;
        if self.dry_run_open {
            for radio in self.radios.iter_mut().filter(|radio| radio.kind == kind) {
                radio.on = target;
                radio.state_label = if target {
                    win_locale::tr("已开启")
                } else {
                    win_locale::tr("已关闭")
                };
            }
            quick_log(&format!(
                "radio=toggle kind={} on={} dry_run=true",
                kind.label(),
                target
            ));
            self.set_status(win_locale::tr_format!(
                "{}已{}（演练）",
                kind.label(),
                if target {
                    win_locale::tr("开启")
                } else {
                    win_locale::tr("关闭")
                }
            ));
            cx.notify();
            return;
        }
        match win_sysinfo::radio::set_radio_enabled(kind, target) {
            Ok(on) => {
                self.radios = win_sysinfo::radio::radios().unwrap_or_default();
                quick_log(&format!("radio=toggle kind={} on={on}", kind.label()));
                self.set_status(win_locale::tr_format!(
                    "{}已{}",
                    kind.label(),
                    if on {
                        win_locale::tr("开启")
                    } else {
                        win_locale::tr("关闭")
                    }
                ));
            }
            Err(err) => {
                // A multi-radio kind may have been partially switched before
                // the OS denied a later device; re-read so the panel reflects
                // the real state instead of the pre-click snapshot.
                self.radios = win_sysinfo::radio::radios().unwrap_or_default();
                quick_log(&format!(
                    "radio=toggle kind={} error=\"{}\"",
                    kind.label(),
                    sanitize_log_text(&err)
                ));
                self.set_status(win_locale::tr_format!("切换{}失败：{err}", kind.label()));
            }
        }
        cx.notify();
    }

    fn devices_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut view = v_flex()
            .id("quick-devices")
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .gap(px(6.))
            .overflow_hidden();
        if self.radios.is_empty() {
            view = view.child(
                h_flex()
                    .w_full()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(themed_rgba(0xffffff77))
                            .child(win_locale::tr("未发现无线设备")),
                    ),
            );
            return view.into_any_element();
        }
        for (index, radio) in self.radios.iter().enumerate() {
            let kind = radio.kind;
            let click = cx.listener(
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.toggle_radio_kind(kind, cx);
                },
            );
            let state_color = if radio.on {
                themed_rgb(0x60cdff)
            } else {
                themed_rgba(0xffffff77)
            };
            view = view.child(
                h_flex()
                    .id(format!("quick-radio-{index}"))
                    .w_full()
                    .h(px(42.))
                    .px(px(10.))
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .bg(themed_rgba(0xffffff0d))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                    .on_click(click)
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(themed_rgb(0xffffff))
                                    .child(radio.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(themed_rgba(0xffffff77))
                                    .child(radio.kind.label()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(state_color)
                            .child(radio.state_label),
                    ),
            );
        }
        view.into_any_element()
    }

    fn shift_calendar_month(&mut self, delta: i32, cx: &mut Context<Self>) {
        let (year, month) = if delta < 0 {
            calendar::prev_month(self.calendar_year, self.calendar_month)
        } else {
            calendar::next_month(self.calendar_year, self.calendar_month)
        };
        self.calendar_year = year;
        self.calendar_month = month;
        self.calendar_selected = None;
        quick_log(&format!("calendar=month year={year} month={month}"));
        cx.notify();
    }

    fn reset_calendar_today(&mut self, cx: &mut Context<Self>) {
        let (year, month, day) = self.calendar_today;
        self.calendar_year = year;
        self.calendar_month = month;
        self.calendar_selected = Some((year, month, day));
        quick_log(&format!(
            "calendar=today date={year:04}-{month:02}-{day:02}"
        ));
        cx.notify();
    }

    fn select_calendar_day(&mut self, year: i32, month: u32, day: u32, cx: &mut Context<Self>) {
        self.calendar_selected = Some((year, month, day));
        quick_log(&format!(
            "calendar=select date={year:04}-{month:02}-{day:02}"
        ));
        cx.notify();
    }

    fn calendar_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let data = calendar::month(self.calendar_year, self.calendar_month);
        let (year, month) = (data.year, data.month);
        let prev_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.shift_calendar_month(-1, cx);
            },
        );
        let next_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.shift_calendar_month(1, cx);
            },
        );
        let today_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.reset_calendar_today(cx);
            },
        );
        let prev_button = h_flex()
            .id("quick-calendar-prev")
            .w(px(24.))
            .h(px(24.))
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff1a)))
            .on_click(prev_click)
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(themed_rgba(0xffffffcc))
                    .child("‹"),
            );
        let next_button = h_flex()
            .id("quick-calendar-next")
            .w(px(24.))
            .h(px(24.))
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff1a)))
            .on_click(next_click)
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(themed_rgba(0xffffffcc))
                    .child("›"),
            );
        let mut cal = v_flex()
            .id("quick-calendar")
            .w_full()
            .flex_shrink_0()
            .gap(px(4.))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(prev_button)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(themed_rgb(0xffffff))
                                    .child(win_locale::tr_format!("{year}年{month}月")),
                            )
                            .child(
                                h_flex()
                                    .id("quick-calendar-today")
                                    .px(px(8.))
                                    .h(px(22.))
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                                    .on_click(today_click)
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(themed_rgb(0x60cdff))
                                            .child(win_locale::tr("今天")),
                                    ),
                            ),
                    )
                    .child(next_button),
            );
        let mut weekdays = h_flex().w_full();
        for name in calendar::WEEKDAYS_ZH {
            weekdays = weekdays.child(
                div()
                    .flex_1()
                    .text_center()
                    .text_size(px(10.))
                    .text_color(themed_rgba(0xffffff77))
                    .child(win_locale::tr(name)),
            );
        }
        cal = cal.child(weekdays);
        for chunk in data.cells.chunks(7) {
            let mut row = h_flex().w_full().h(px(25.));
            for (col, cell) in chunk.iter().enumerate() {
                if let Some(day) = *cell {
                    let selected = self.calendar_selected == Some((year, month, day));
                    let is_today = self.calendar_today == (year, month, day);
                    let day_click = cx.listener(
                        move |this: &mut Self,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            this.select_calendar_day(year, month, day, cx);
                        },
                    );
                    let text_color = if selected {
                        themed_rgb(0xffffff)
                    } else if is_today {
                        themed_rgb(0x60cdff)
                    } else {
                        themed_rgba(0xffffffdd)
                    };
                    let mut cell_div = div()
                        .id(format!("quick-cal-day-{year}-{month}-{day}-{col}"))
                        .flex_1()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .on_click(day_click)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(text_color)
                                .child(day.to_string()),
                        );
                    if selected {
                        cell_div = cell_div.bg(themed_rgb(0x2d6cdf));
                    } else {
                        cell_div = cell_div.hover(|s| s.bg(themed_rgba(0xffffff14)));
                        if is_today {
                            cell_div = cell_div.border_1().border_color(themed_rgb(0x60cdff));
                        }
                    }
                    row = row.child(cell_div);
                } else {
                    row = row.child(div().flex_1().h_full());
                }
            }
            cal = cal.child(row);
        }
        cal.into_any_element()
    }

    fn hide_panel(&mut self) {
        let was_visible = find_tray_panel_window(self.mode).is_some_and(is_own_window_visible);
        if let Some(hwnd) = find_tray_panel_window(self.mode) {
            let _ = set_own_window_visible(hwnd, false);
        }
        if was_visible {
            quick_log(&format!("{}=hidden via=panel", self.mode.log_key()));
        }
        self.status = None;
        self.was_active = false;
        self.visible_cached = false;
    }

    fn open_action(&mut self, action: QuickAction, cx: &mut Context<Self>) {
        if self.dry_run_open {
            quick_log(&format!(
                "action={} dry_run=true uri={}",
                action.id(),
                action.settings_uri()
            ));
            self.set_status(win_locale::tr_format!(
                "已打开（演练）：{}（{}）",
                action.label(),
                action.settings_uri()
            ));
            cx.notify();
            return;
        }
        quick_log(&format!(
            "action={} launched=true uri={}",
            action.id(),
            action.settings_uri()
        ));
        self.set_status(win_locale::tr_format!("正在打开{}设置…", action.label()));
        cx.notify();
        let uri = action.settings_uri();
        // Settings URI activation is fire-and-forget via the built-in
        // WinShell Settings process; never run the blocking UWP activation on
        // the GPUI background executor.
        let result = if uri.starts_with("ms-settings:") {
            win_sysinfo::settings_launcher::open_settings_uri(uri)
        } else {
            let owned = uri.to_string();
            std::thread::spawn(move || {
                if let Err(code) = win_sysinfo::open_path(Path::new(&owned)) {
                    quick_log(&format!("open_path uri={owned} failed={code}"));
                }
            });
            Ok(())
        };
        let message = match result {
            Ok(()) => win_locale::tr_format!("已打开{}设置", action.label()),
            Err(code) => win_locale::tr_format!("打开失败（错误 {code}）：{}", action.label()),
        };
        self.set_status(message);
        cx.notify();
    }

    fn activate_quick_action(&mut self, action: QuickAction, cx: &mut Context<Self>) {
        if matches!(action, QuickAction::Wifi | QuickAction::Bluetooth) {
            let kind = if action == QuickAction::Wifi {
                win_sysinfo::radio::RadioKindId::Wifi
            } else {
                win_sysinfo::radio::RadioKindId::Bluetooth
            };
            if self.radios.iter().any(|radio| radio.kind == kind) {
                self.toggle_radio_kind(kind, cx);
            } else {
                quick_log(&format!(
                    "radio=toggle kind={} error=not_found",
                    kind.label()
                ));
                self.open_action(action, cx);
            }
            return;
        }
        if action != QuickAction::Sound {
            self.open_action(action, cx);
            return;
        }
        let Some(current) = self.audio else {
            quick_log("sound=toggle unavailable=true");
            self.set_status(win_locale::tr("未找到默认音频输出设备"));
            cx.notify();
            return;
        };
        let target_muted = !current.muted;
        if self.dry_run_open {
            let next = win_sysinfo::audio::AudioState {
                muted: target_muted,
                ..current
            };
            self.audio = Some(next);
            quick_log(&format!(
                "sound=toggle dry_run=true muted={} volume={}",
                next.muted, next.volume_percent
            ));
            cx.notify();
            return;
        }
        match win_sysinfo::audio::set_default_render_muted(target_muted) {
            Ok(state) => {
                self.audio = Some(state);
                quick_log(&format!(
                    "sound=toggle muted={} volume={}",
                    state.muted, state.volume_percent
                ));
            }
            Err(err) => {
                quick_log(&format!("sound=toggle error={err}"));
                self.set_status(win_locale::tr_format!("切换静音失败：{err}"));
            }
        }
        cx.notify();
    }

    fn volume_from_x(x: f32) -> u8 {
        const TRACK_LEFT: f32 = 42.0;
        const TRACK_WIDTH: f32 = 280.0;
        (((x - TRACK_LEFT) / TRACK_WIDTH).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    fn set_volume_from_x(&mut self, x: f32, cx: &mut Context<Self>) {
        let percent = Self::volume_from_x(x);
        if self.volume_last_sent == Some(percent) {
            return;
        }
        self.volume_last_sent = Some(percent);
        self.apply_volume(percent, cx);
    }

    fn apply_volume(&mut self, percent: u8, cx: &mut Context<Self>) {
        let percent = percent.min(100);
        if self.dry_run_open {
            let next = win_sysinfo::audio::AudioState {
                volume_percent: percent,
                muted: false,
            };
            self.audio = Some(next);
            quick_log(&format!(
                "volume=set dry_run=true percent={} muted=false",
                next.volume_percent
            ));
            cx.notify();
            return;
        }
        let result = win_sysinfo::audio::set_default_render_volume(percent).and_then(|state| {
            if state.muted {
                win_sysinfo::audio::set_default_render_muted(false)
            } else {
                Ok(state)
            }
        });
        match result {
            Ok(state) => {
                self.audio = Some(state);
                quick_log(&format!(
                    "volume=set percent={} muted={}",
                    state.volume_percent, state.muted
                ));
            }
            Err(err) => {
                quick_log(&format!("volume=set error={err}"));
                self.set_status(win_locale::tr_format!("调整音量失败：{err}"));
            }
        }
        cx.notify();
    }

    fn volume_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let percent = self.audio.map(|audio| audio.volume_percent).unwrap_or(0);
        let muted = self.audio.map(|audio| audio.muted).unwrap_or(false);
        let track_width = 280.0f32;
        let fill_width = (percent as f32 / 100.0 * track_width).clamp(0.0, track_width);
        let thumb_left = (fill_width - 6.0).clamp(0.0, track_width - 12.0);
        let accent = if muted {
            winui_core::themed_rgb(0x8a93a0)
        } else {
            rgb(winui_core::active_palette().accent)
        };
        let down = cx.listener(
            |this: &mut Self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                if event.button == MouseButton::Left {
                    this.volume_dragging = true;
                    this.volume_last_sent = None;
                    this.set_volume_from_x(event.position.x.into(), cx);
                }
            },
        );
        h_flex()
            .id("quick-volume-row")
            .w_full()
            .h(px(22.))
            .items_center()
            .gap(px(10.))
            .child(svg_icon(
                IC_VOLUME,
                16.,
                if muted {
                    themed_hex(0x8a93a0)
                } else {
                    themed_hex(0xf2f6fc)
                },
            ))
            .child(
                div()
                    .id("quick-volume-track")
                    .relative()
                    .w(px(track_width))
                    .h(px(20.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, down)
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(8.))
                            .w(px(track_width))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(themed_rgba(0xffffff33)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(8.))
                            .w(px(fill_width))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(accent),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(thumb_left))
                            .top(px(4.))
                            .w(px(12.))
                            .h(px(12.))
                            .rounded_full()
                            .bg(if muted {
                                themed_rgb(0x8a93a0)
                            } else {
                                themed_rgb(0xffffff)
                            }),
                    ),
            )
            .child(
                div()
                    .w(px(32.))
                    .text_size(px(11.))
                    .text_color(themed_rgba(0xffffffcc))
                    .child(format!("{percent}%")),
            )
            .into_any_element()
    }

    fn brightness_from_x(x: f32) -> u8 {
        const TRACK_LEFT: f32 = 42.0;
        const TRACK_WIDTH: f32 = 280.0;
        (((x - TRACK_LEFT) / TRACK_WIDTH).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    fn set_brightness_from_x(&mut self, x: f32, cx: &mut Context<Self>) {
        let percent = Self::brightness_from_x(x);
        if self.brightness_last_sent == Some(percent) {
            return;
        }
        self.brightness_last_sent = Some(percent);
        self.apply_brightness(percent, cx);
    }

    fn apply_brightness(&mut self, percent: u8, cx: &mut Context<Self>) {
        let percent = percent.min(100);
        if self.dry_run_open {
            let before = self
                .brightness
                .unwrap_or(win_sysinfo::brightness::BrightnessState {
                    percent,
                    min: 0,
                    current: percent as u32,
                    max: 100,
                });
            let next = win_sysinfo::brightness::BrightnessState {
                percent,
                current: before.min
                    + ((percent as f64 / 100.0) * (before.max - before.min) as f64).round() as u32,
                ..before
            };
            self.brightness = Some(next);
            quick_log(&format!("brightness=set dry_run=true percent={percent}"));
            cx.notify();
            return;
        }
        match win_sysinfo::brightness::set_default_brightness_percent(percent) {
            Ok(state) => {
                self.brightness = Some(state);
                quick_log(&format!(
                    "brightness=set percent={} min={} current={} max={}",
                    state.percent, state.min, state.current, state.max
                ));
            }
            Err(err) => {
                quick_log(&format!("brightness=set error={err} percent={percent}"));
                self.set_status(win_locale::tr_format!("调整亮度失败：{err}"));
            }
        }
        cx.notify();
    }

    fn brightness_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(active) = self.brightness else {
            return div().into_any_element();
        };
        let percent = active.percent;
        let track_width = 280.0f32;
        let fill_width = (percent as f32 / 100.0 * track_width).clamp(0.0, track_width);
        let thumb_left = (fill_width - 6.0).clamp(0.0, track_width - 12.0);
        let down = cx.listener(
            |this: &mut Self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                if event.button == MouseButton::Left {
                    this.brightness_dragging = true;
                    this.brightness_last_sent = None;
                    this.set_brightness_from_x(event.position.x.into(), cx);
                }
            },
        );
        h_flex()
            .id("quick-brightness-row")
            .w_full()
            .h(px(22.))
            .items_center()
            .gap(px(10.))
            .child(svg_icon(IC_BRIGHTNESS, 16., themed_hex(0xf2f6fc)))
            .child(
                div()
                    .id("quick-brightness-track")
                    .relative()
                    .w(px(track_width))
                    .h(px(20.))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, down)
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(8.))
                            .w(px(track_width))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(themed_rgba(0xffffff33)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(8.))
                            .w(px(fill_width))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(themed_rgb(0x4cc2ff)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(thumb_left))
                            .top(px(4.))
                            .w(px(12.))
                            .h(px(12.))
                            .rounded_full()
                            .bg(themed_rgb(0xffffff)),
                    ),
            )
            .child(
                div()
                    .w(px(32.))
                    .text_size(px(11.))
                    .text_color(themed_rgba(0xffffffcc))
                    .child(format!("{percent}%")),
            )
            .into_any_element()
    }

    fn quick_tile(&self, action: QuickAction, cx: &mut Context<Self>) -> AnyElement {
        let click = cx.listener(
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.activate_quick_action(action, cx);
            },
        );
        let tile_id = match action {
            QuickAction::Wifi => "quick-action-wifi",
            QuickAction::Bluetooth => "quick-action-bluetooth",
            QuickAction::Airplane => "quick-action-airplane",
            QuickAction::Sound => "quick-action-sound",
            QuickAction::Display => "quick-action-display",
            QuickAction::Accessibility => "quick-action-accessibility",
        };
        let radio_on = match action {
            QuickAction::Wifi => self
                .radios
                .iter()
                .find(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Wifi),
            QuickAction::Bluetooth => self
                .radios
                .iter()
                .find(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Bluetooth),
            _ => None,
        };
        let description = match action {
            QuickAction::Sound => match self.audio {
                Some(audio) if audio.muted => {
                    win_locale::tr_format!("已静音 · {}%", audio.volume_percent)
                }
                Some(audio) => win_locale::tr_format!("音量 {}%", audio.volume_percent),
                None => win_locale::tr("未找到输出设备").to_string(),
            },
            QuickAction::Wifi | QuickAction::Bluetooth => match radio_on {
                Some(radio) => radio.state_label.to_string(),
                None => action.description().to_string(),
            },
            _ => action.description().to_string(),
        };
        let tile_bg = if (action == QuickAction::Sound
            && self.audio.is_some_and(|audio| !audio.muted))
            || radio_on.is_some_and(|radio| radio.on)
        {
            themed_rgb(0x274f72)
        } else {
            themed_rgb(0x2e3540)
        };
        h_flex()
            .id(tile_id)
            .w(px(168.))
            .h(px(86.))
            .p(px(12.))
            .flex_col()
            .justify_between()
            .rounded(px(8.))
            .bg(tile_bg)
            .border_1()
            .border_color(themed_rgba(0xffffff14))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgb(0x3a4352)))
            .on_click(click)
            .child(svg_icon(action_icon(action), 22., themed_hex(0xf2f6fc)))
            .child(
                v_flex()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(themed_rgb(0xffffff))
                            .child(action.label()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(themed_rgba(0xffffff99))
                            .child(description),
                    ),
            )
            .into_any_element()
    }

    fn notification_item_clicked(
        &mut self,
        notification: TrayNotification,
        activate: bool,
        cx: &mut Context<Self>,
    ) {
        if notification.is_windows_toast
            && let Some(id) = notification
                .id
                .strip_prefix("win:")
                .and_then(|value| value.parse::<i64>().ok())
        {
            windows_notifications::dismiss_windows_notification(id);
            if activate {
                let item = notification.clone();
                cx.background_spawn(async move {
                    if let Err(error) = windows_notifications::activate_windows_notification(&item)
                    {
                        quick_log(&format!(
                            "notification activate failed id={} error={error}",
                            item.id
                        ));
                    }
                })
                .detach();
            }
        }
        remove_notification(&notification.id);
        self.notifications.retain(|item| item.id != notification.id);
        self.set_status(if activate {
            win_locale::tr("已打开通知")
        } else {
            win_locale::tr("已清除通知")
        });
        quick_log(&format!(
            "notification={} id={} native={}",
            if activate { "activated" } else { "dismissed" },
            notification.id,
            notification.is_windows_toast
        ));
        cx.notify();
    }

    fn notification_row(
        &self,
        notification: &TrayNotification,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let icon: AnyElement =
            match cached_notification_icon(&self.notification_icons, &notification.app_id) {
                Some(image) => img(image)
                    .w(px(28.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .rounded(px(4.))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => notification_monogram(&notification.source, 28.),
            };
        let body = notification.body.clone();
        let has_body = !body.trim().is_empty();
        let mut row = h_flex()
            .id(format!("notif-row-{}", notification.id))
            .w_full()
            .flex_shrink_0()
            .items_start()
            .gap(px(8.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(6.))
            .bg(themed_rgba(0xffffff0d));
        if notification.is_windows_toast {
            let clicked_item = notification.clone();
            row = row
                .cursor_pointer()
                .hover(|style| style.bg(themed_rgba(0xffffff1a)))
                .on_click(cx.listener(
                    move |this: &mut Self,
                          _: &ClickEvent,
                          _: &mut Window,
                          cx: &mut Context<Self>| {
                        this.notification_item_clicked(clicked_item.clone(), true, cx);
                    },
                ));
        }
        let close_item = notification.clone();
        row.child(icon)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(themed_rgba(0xffffff99))
                                    .child(notification.source.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.))
                                    .text_color(themed_rgba(0xffffff88))
                                    .child(notification.time_label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(themed_rgb(0xffffff))
                            .child(notification.title.clone()),
                    )
                    .when(has_body, |layout| {
                        layout.child(
                            div()
                                .line_clamp(2)
                                .text_size(px(11.))
                                .text_color(themed_rgba(0xffffffcc))
                                .child(body),
                        )
                    }),
            )
            .child(
                h_flex()
                    .id(format!("notif-close-{}", notification.id))
                    .w(px(20.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(themed_rgba(0xffffff26)))
                    .on_click(cx.listener(
                        move |this: &mut Self,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            cx.stop_propagation();
                            this.notification_item_clicked(close_item.clone(), false, cx);
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(themed_rgba(0xffffffaa))
                            .child("×"),
                    ),
            )
            .into_any_element()
    }
}

impl Render for QuickPanelApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut grid = v_flex().w_full().gap(px(8.));
        for row in QuickAction::ALL.chunks(2) {
            let mut line = h_flex().w_full().gap(px(8.));
            for action in row {
                line = line.child(self.quick_tile(*action, cx));
            }
            grid = grid.child(line);
        }

        let close_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.hide_panel();
                cx.notify();
            },
        );
        let devices_header_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.toggle_devices_view(cx);
            },
        );
        let devices_header_label = if self.show_devices {
            win_locale::tr("返回")
        } else {
            win_locale::tr("设备")
        };
        let (header_title, header_subtitle) = match self.mode {
            TrayPanelMode::QuickSettings => (
                win_locale::t("快速设置", "Quick settings"),
                win_locale::t("系统状态", "System status"),
            ),
            TrayPanelMode::Calendar => (
                win_locale::t("通知与日历", "Notifications & calendar"),
                win_locale::t("勿扰与日历", "Do not disturb & calendar"),
            ),
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(themed_rgb(0xffffff))
                            .child(header_title),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(themed_rgba(0xffffff88))
                            .child(header_subtitle),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.))
                    .when(self.mode == TrayPanelMode::QuickSettings, |d| {
                        d.child(
                            h_flex()
                                .id("quick-devices-toggle")
                                .px(px(8.))
                                .h(px(22.))
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                                .on_click(devices_header_click)
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(themed_rgb(0x60cdff))
                                        .child(devices_header_label),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .id("quick-close")
                            .w(px(24.))
                            .h(px(24.))
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                            .on_click(close_click)
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .text_color(themed_rgba(0xffffffcc))
                                    .child("×"),
                            ),
                    ),
            );

        let summary =
            h_flex()
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .bg(themed_rgba(0xffffff0d))
                .items_center()
                .gap(px(8.))
                .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(
                    if self.state.internet_connected {
                        themed_rgb(0x5bd67d)
                    } else {
                        themed_rgb(0x8a93a0)
                    },
                ))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(themed_rgba(0xffffffcc))
                        .child(state_summary(&self.state)),
                );

        let has_notifications = !self.notifications.is_empty();
        let clear_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                clear_notifications();
                match windows_notifications::clear_windows_notifications() {
                    Ok(count) => quick_log(&format!("notifications=cleared native={count}")),
                    Err(error) => quick_log(&format!("notifications=clear-native-failed {error}")),
                }
                this.notifications.clear();
                this.set_status(win_locale::tr("已清除全部通知"));
                cx.notify();
            },
        );
        let mut notification_header = h_flex().w_full().items_center().justify_between().child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(themed_rgb(0xffffff))
                        .child(win_locale::t("通知", "Notifications")),
                )
                .when(has_notifications, |d| {
                    d.child(
                        h_flex()
                            .px(px(6.))
                            .h(px(16.))
                            .items_center()
                            .rounded(px(8.))
                            .bg(themed_rgba(0xffffff1a))
                            .justify_center()
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(themed_rgba(0xffffffcc))
                                    .child(format!("{}", self.notifications.len())),
                            ),
                    )
                }),
        );
        let dnd_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.dnd = !this.dnd;
                let persisted = windows_notifications::set_dnd_enabled(this.dnd);
                this.set_status(if this.dnd {
                    win_locale::tr("勿扰模式已开启")
                } else {
                    win_locale::tr("勿扰模式已关闭")
                });
                quick_log(&format!(
                    "dnd={} persisted={persisted}",
                    if this.dnd { "on" } else { "off" }
                ));
                cx.notify();
            },
        );
        let dnd_button = h_flex()
            .id("quick-dnd")
            .px(px(8.))
            .h(px(24.))
            .items_center()
            .gap(px(4.))
            .rounded(px(5.))
            .when(self.dnd, |d| d.bg(themed_rgb(0x274f72)))
            .when(!self.dnd, |d| d.hover(|s| s.bg(themed_rgba(0xffffff1a))))
            .cursor_pointer()
            .on_click(dnd_click)
            .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(if self.dnd {
                themed_rgb(0x60cdff)
            } else {
                themed_rgba(0xffffff44)
            }))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(themed_rgba(0xffffffdd))
                    .child(win_locale::t("勿扰", "Do not disturb")),
            );
        let mut notification_right = h_flex().items_center().gap(px(6.)).child(dnd_button);
        if has_notifications {
            notification_right = notification_right.child(
                h_flex()
                    .id("quick-clear")
                    .px(px(8.))
                    .h(px(24.))
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                    .on_click(clear_click)
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(themed_rgba(0xffffffcc))
                            .child(win_locale::t("清除全部", "Clear all")),
                    ),
            );
        }
        notification_header = notification_header.child(notification_right);

        let notification_list: AnyElement = if has_notifications {
            let mut list = v_flex()
                .id("notification-list")
                .w_full()
                .flex_1()
                .min_h(px(0.))
                .max_h(px(248.))
                .gap(px(6.))
                .overflow_y_scroll()
                .track_scroll(&self.notification_scroll);
            for notification in self.notifications.iter().rev() {
                list = list.child(self.notification_row(notification, cx));
            }
            list.into_any_element()
        } else {
            h_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(themed_rgba(0xffffff77))
                        .child(win_locale::t("暂无通知", "No notifications")),
                )
                .into_any_element()
        };

        let status_text = self
            .status
            .as_ref()
            .filter(|(_, at)| at.elapsed() <= Duration::from_secs(4))
            .map(|(message, _)| message.clone());

        let brightness_row = self.brightness.map(|_| self.brightness_row(cx));
        let mut root = v_flex()
            .id(if self.mode == TrayPanelMode::Calendar {
                "calendar-root"
            } else {
                "quick-root"
            })
            .relative()
            .size_full()
            .p(px(16.))
            .gap(px(10.))
            .rounded(px(10.))
            .bg(themed_rgb(0x20252e))
            .border_1()
            .border_color(themed_rgba(0xffffff24))
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_mouse_move(cx.listener(
                |this: &mut Self,
                 event: &MouseMoveEvent,
                 _: &mut Window,
                 cx: &mut Context<Self>| {
                    if this.volume_dragging {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.set_volume_from_x(event.position.x.into(), cx);
                        } else {
                            // The button was released outside the window.
                            this.volume_dragging = false;
                        }
                    }
                    if this.brightness_dragging {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.set_brightness_from_x(event.position.x.into(), cx);
                        } else {
                            this.brightness_dragging = false;
                        }
                    }
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(
                    |this: &mut Self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>| {
                        this.volume_dragging = false;
                        this.brightness_dragging = false;
                    },
                ),
            )
            .on_key_down(cx.listener(
                |this: &mut Self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                    if event.keystroke.key == "escape" {
                        this.hide_panel();
                        cx.notify();
                        cx.stop_propagation();
                    }
                },
            ))
            .child(header);
        if self.mode == TrayPanelMode::Calendar {
            root = root
                .child(notification_header)
                .child(notification_list)
                .child(self.calendar_view(cx));
        } else if self.show_devices {
            root = root.child(self.devices_view(cx));
        } else {
            root = root
                .child(grid)
                .when_some(brightness_row, |d, row| d.child(row))
                .child(self.volume_row(cx))
                .child(summary);
        }
        root.when_some(status_text, |d, message| {
            d.child(
                div()
                    .absolute()
                    .left(px(16.))
                    .right(px(16.))
                    .bottom(px(12.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(themed_rgba(0x000000d9))
                    .border_1()
                    .border_color(themed_rgba(0xffffff26))
                    .text_size(px(11.))
                    .text_color(themed_rgb(0xf3f6fa))
                    .occlude()
                    .child(message),
            )
        })
    }
}

struct ActiveToast {
    notification: TrayNotification,
    deadline: Option<Instant>,
    generation: u64,
}

/// Transient bottom-right toast card (native Windows notification banner
/// equivalent). Polls the WPN store for newly arrived toasts, queues them one
/// at a time, suppresses banners during fullscreen apps / Do Not Disturb, and
/// dismisses or activates via the documented toast XML activation data.
struct ToastBannerApp {
    active: Option<ActiveToast>,
    queue: VecDeque<TrayNotification>,
    seen_ids: HashSet<i64>,
    baseline_ready: bool,
    visible_cached: bool,
    generation: u64,
    slide_started: Option<Instant>,
    monitor_rect: ScreenRect,
    monitor_scale: f32,
    dock: DockEdge,
    icon_cache: RefCell<HashMap<String, Option<Arc<Image>>>>,
    _refresh_task: Task<()>,
}

fn notification_wpn_id(notification: &TrayNotification) -> Option<i64> {
    notification
        .id
        .strip_prefix("win:")
        .and_then(|value| value.parse::<i64>().ok())
}

fn toast_log(message: &str) {
    if let Ok(path) = std::env::var("WIN_SHELL_NOTIFICATION_LOG")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    {
        let _ = writeln!(file, "[banner] {message}");
    }
}

impl ToastBannerApp {
    fn new(
        cx: &mut Context<Self>,
        monitor_rect: ScreenRect,
        monitor_scale: f32,
        dock: DockEdge,
    ) -> Self {
        let _refresh_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let (snapshot, fullscreen) = cx
                    .background_spawn(async move {
                        (
                            windows_notifications::windows_notifications_snapshot(),
                            foreground_fullscreen_window().is_some(),
                        )
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.apply_snapshot(snapshot, fullscreen, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            active: None,
            queue: VecDeque::new(),
            seen_ids: HashSet::new(),
            baseline_ready: false,
            visible_cached: false,
            generation: 0,
            slide_started: None,
            monitor_rect,
            monitor_scale,
            dock,
            icon_cache: RefCell::new(HashMap::new()),
            _refresh_task,
        }
    }

    fn apply_snapshot(
        &mut self,
        snapshot: Result<Vec<TrayNotification>, String>,
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(list) = snapshot else {
            return;
        };
        let first_snapshot = !self.baseline_ready;
        let dnd = windows_notifications::dnd_enabled();
        let system_disabled = !windows_notifications::system_notifications_enabled();
        let current_ids: HashSet<i64> = list.iter().filter_map(notification_wpn_id).collect();
        let mut fresh = Vec::new();
        for notification in list {
            let Some(id) = notification_wpn_id(&notification) else {
                continue;
            };
            if self.seen_ids.insert(id) && !first_snapshot {
                fresh.push(notification);
            }
        }
        self.baseline_ready = true;
        if let Some(max_id) = current_ids.iter().max().copied()
            && self.seen_ids.len() > 2000
        {
            self.seen_ids
                .retain(|id| *id >= max_id.saturating_sub(1500));
        }

        let mut changed = false;
        let suppress = fullscreen || dnd || system_disabled;
        if suppress {
            if self.active.take().is_some() {
                changed = true;
            }
            self.slide_started = None;
            if !self.queue.is_empty() {
                self.queue.clear();
                changed = true;
            }
        } else {
            if let Some(active) = self.active.as_ref() {
                let vanished = notification_wpn_id(&active.notification)
                    .is_none_or(|id| !current_ids.contains(&id));
                let expired = active
                    .deadline
                    .is_some_and(|deadline| Instant::now() >= deadline);
                if vanished || expired {
                    self.active = None;
                    self.slide_started = None;
                    changed = true;
                }
            }
            self.queue.retain(|notification| {
                notification_wpn_id(notification).is_some_and(|id| current_ids.contains(&id))
            });
            if !first_snapshot {
                for notification in fresh {
                    if notification.allow_banner {
                        self.queue.push_back(notification);
                    }
                }
            }
            while self.queue.len() > 6 {
                self.queue.pop_front();
            }
            if self.active.is_none()
                && let Some(notification) = self.queue.pop_front()
            {
                self.generation += 1;
                let deadline = if notification.banner_timeout_ms > 0 {
                    Some(
                        Instant::now()
                            + Duration::from_millis(notification.banner_timeout_ms as u64),
                    )
                } else {
                    None
                };
                toast_log(&format!(
                    "show id={} source={} title={:?} timeout_ms={}",
                    notification.id,
                    notification.source,
                    notification.title,
                    notification.banner_timeout_ms
                ));
                self.active = Some(ActiveToast {
                    notification,
                    deadline,
                    generation: self.generation,
                });
                self.slide_started = None;
                changed = true;
            }
        }
        self.sync_visibility(self.active.is_some());
        if changed {
            cx.notify();
        }
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.generation == self.generation)
            && self.slide_started.is_none()
            && self.visible_cached
        {
            self.start_slide_animation(cx);
        }
    }

    /// Drives the toast slide/fade with explicit timer ticks. GPUI's built-in
    /// animation frames pause for windows that were created hidden and then
    /// surfaced via Win32 `ShowWindow`, so the first frame would otherwise
    /// stay frozen mid-slide (leaving the close button clipped).
    fn start_slide_animation(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation;
        self.slide_started = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            for _ in 0..18 {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.generation == generation && this.active.is_some() {
                        cx.notify();
                        true
                    } else {
                        false
                    }
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn sync_visibility(&mut self, visible: bool) {
        if self.visible_cached == visible {
            return;
        }
        let Some(hwnd) =
            win_sysinfo::shell_windows::find_own_window_by_title("WinShellToastBanner")
        else {
            return;
        };
        if !visible {
            match set_own_window_visible(hwnd, false) {
                Ok(()) => {
                    self.visible_cached = false;
                    toast_log(&format!("visible=false hwnd={hwnd}"));
                }
                Err(error) => toast_log(&format!("visible=false failed hwnd={hwnd} error={error}")),
            }
            return;
        }
        // GPUI defers a show:false window's initial placement until its
        // `activate()` path runs. WinShell shows toasts without stealing focus
        // via Win32, so Size/Move the popup explicitly against its live frame
        // metrics first (same pattern as the quick/calendar flyouts).
        let Some(metrics) = own_window_metrics(hwnd) else {
            toast_log("visible=true failed: own_window_metrics unavailable");
            return;
        };
        let scale = self.monitor_scale.max(0.25);
        let toast_w_phys = to_physical(TOAST_W, scale);
        let toast_h_phys = to_physical(TOAST_H, scale);
        let gap_phys = to_physical(12.0, scale);
        let bar_phys = to_physical(taskbar_h(), scale);
        let monitor = self.monitor_rect;
        let left = match self.dock {
            DockEdge::Left => monitor.left + bar_phys + gap_phys,
            DockEdge::Right => {
                (monitor.right - bar_phys - gap_phys - toast_w_phys).max(monitor.left)
            }
            _ => (monitor.right - toast_w_phys - gap_phys).max(monitor.left),
        };
        let top = match self.dock {
            DockEdge::Top => monitor.top + bar_phys + gap_phys,
            DockEdge::Bottom => {
                (monitor.bottom - bar_phys - toast_h_phys - gap_phys).max(monitor.top)
            }
            DockEdge::Left | DockEdge::Right => {
                (monitor.bottom - toast_h_phys - gap_phys).max(monitor.top)
            }
        };
        let outer_w = toast_w_phys + metrics.frame_w;
        let outer_h = toast_h_phys + metrics.frame_h;
        let target_x = left - metrics.left_offset;
        let target_y = top - metrics.top_offset;
        let size_changed = metrics.client_w != toast_w_phys || metrics.client_h != toast_h_phys;
        let positioned = if size_changed {
            resize_own_window(hwnd, outer_w, outer_h)
                .and_then(|_| move_own_window_position(hwnd, target_x, target_y))
        } else {
            move_own_window_position(hwnd, target_x, target_y)
        };
        if let Err(error) = positioned {
            toast_log(&format!(
                "position failed hwnd={hwnd} error={error} target={target_x},{target_y} size={outer_w}x{outer_h}"
            ));
        }
        match show_own_window_no_activate_topmost(hwnd) {
            Ok(()) => {
                self.visible_cached = true;
                toast_log(&format!(
                    "visible=true hwnd={hwnd} rect={target_x},{target_y} outer={outer_w}x{outer_h} client={}x{}",
                    toast_w_phys, toast_h_phys
                ));
            }
            Err(error) => toast_log(&format!("visible=true failed hwnd={hwnd} error={error}")),
        }
    }

    fn dismiss_active(&mut self, activate: bool, cx: &mut Context<Self>) {
        let Some(active) = self.active.take() else {
            return;
        };
        let notification = active.notification;
        if let Some(id) = notification_wpn_id(&notification) {
            windows_notifications::dismiss_windows_notification(id);
        }
        if activate {
            let item = notification.clone();
            cx.background_spawn(async move {
                if let Err(error) = windows_notifications::activate_windows_notification(&item) {
                    toast_log(&format!("activate failed id={} error={error}", item.id));
                }
            })
            .detach();
        }
        toast_log(&format!(
            "dismiss id={} activate={activate}",
            notification.id
        ));
        self.queue.retain(|item| item.id != notification.id);
        self.slide_started = None;
        self.sync_visibility(false);
        cx.notify();
    }
}

impl Render for ToastBannerApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(active) = self.active.as_ref() else {
            return div().size_full().into_any_element();
        };
        let notification = &active.notification;
        let icon: AnyElement =
            match cached_notification_icon(&self.icon_cache, &notification.app_id) {
                Some(image) => img(image)
                    .w(px(40.))
                    .h(px(40.))
                    .flex_shrink_0()
                    .rounded(px(5.))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => notification_monogram(&notification.source, 40.),
            };
        let has_body = !notification.body.trim().is_empty();
        let generation = active.generation;
        let card = h_flex()
            .id(format!("toast-card-{generation}"))
            .size_full()
            .items_start()
            .gap(px(12.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(10.))
            .bg(themed_rgb(0x20252e))
            .border_1()
            .border_color(themed_rgba(0xffffff24))
            .cursor_pointer()
            .hover(|style| style.bg(themed_rgb(0x262c36)))
            .on_click(cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.dismiss_active(true, cx);
                },
            ))
            .child(icon)
            .child(
                v_flex()
                    .w(px(260.))
                    .flex_none()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(themed_rgba(0xffffffd0))
                                    .child(notification.source.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.5))
                                    .text_color(themed_rgba(0xffffff88))
                                    .child(notification.time_label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .text_color(themed_rgb(0xffffff))
                            .child(notification.title.clone()),
                    )
                    .when(has_body, |layout| {
                        layout.child(
                            div()
                                .line_clamp(2)
                                .text_size(px(12.))
                                .text_color(themed_rgba(0xffffffe0))
                                .child(notification.body.clone()),
                        )
                    }),
            )
            .child(
                h_flex()
                    .id(format!("toast-close-{generation}"))
                    .w(px(22.))
                    .h(px(22.))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(themed_rgba(0xffffff26)))
                    .on_click(cx.listener(
                        move |this: &mut Self,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            cx.stop_propagation();
                            this.dismiss_active(false, cx);
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(themed_rgba(0xffffffbb))
                            .child("×"),
                    ),
            );
        let slide = self
            .slide_started
            .map(|started| (started.elapsed().as_secs_f32() / 0.22).clamp(0.0, 1.0))
            .unwrap_or(1.0);
        let eased = 1.0 - (1.0 - slide).powi(3);
        card.opacity(0.25 + 0.75 * eased)
            .relative()
            .left(px((1.0 - eased) * 28.0))
            .into_any_element()
    }
}

fn parse_args() -> Result<HostOptions, String> {
    let mut options = HostOptions {
        dock: win_sysinfo::desktop_style::taskbar_dock_edge(),
        ..HostOptions::default()
    };
    let args: Vec<String> = win_sysinfo::app_args().into_iter().skip(1).collect();
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--dry-run-open" => options.dry_run_open = true,
            "--reserve-work-area" => options.reserve_work_area = true,
            "--dock" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(
                        win_locale::tr("--dock 需要参数：bottom / top / left / right").to_string(),
                    );
                };
                match DockEdge::parse(value) {
                    Some(edge) => {
                        options.dock = edge;
                        options.dock_from_cli = true;
                    }
                    None => {
                        return Err(win_locale::tr_format!(
                            "未知停靠位置：{value}（可选 bottom / top / left / right）"
                        ));
                    }
                }
            }
            "--help" | "-h" => {
                println!(
                    "{}",
                    win_locale::tr_format!("win-shell.exe host — 桌面与任务栏外壳")
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "用法: win-shell.exe [host] [--dock bottom|top|left|right] [--reserve-work-area]"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --dock bottom|top|left|right  覆盖任务栏停靠边缘（默认读取任务栏位置设置）"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --reserve-work-area  通过 SHAppBarMessage 预留工作区（无 Shell 桌面自动降级）"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "说明: 未接管 Shell 时以独立窗口运行桌面与任务栏，不修改系统设置。"
                    )
                );
                return Ok(HostOptions::default());
            }
            other => {
                return Err(win_locale::tr_format!(
                    "未知参数：{other}（使用 --help 查看用法）"
                ));
            }
        }
        index += 1;
    }
    Ok(options)
}

/// True when a production shell backup exists either in the legacy
/// `%LOCALAPPDATA%\win-shell-rs\shell-backup.txt` location (pre-ProgramData
/// installs) or in the ACL-protected `%ProgramData%\WinShell-RS\backups\<scope>\shell-backup.txt`
/// store used by current installers. The ProgramData backup is the durable
/// state after the installer migrates and removes the legacy copy, so the
/// watchdog must recognise both layouts.
fn production_shell_backup_present(local: Option<&Path>, program_data: Option<&Path>) -> bool {
    let Some(local) = local else {
        return false;
    };
    let state_dir = local.join("win-shell-rs");
    if state_dir.join("shell-backup.txt").is_file() {
        return true;
    }
    let Some(program_data) = program_data else {
        return false;
    };
    // Only this user's own scope counts: another account's leftover backup would
    // otherwise arm production restore for a machine state this user never set.
    win_shell_setup::protected_shell_backup_path_for_state_dir(&state_dir, program_data).is_file()
}

/// Starts the crash watchdog automatically when the shell is installed in
/// production (presence of `shell-backup.txt`), or when explicitly requested
/// with `WIN_SHELL_AUTO_WATCHDOG=1`. Dry-run/hidden-desktop sessions never
/// auto-spawn unless forced, and a host relaunched by the watchdog sets
/// `WIN_SHELL_NO_WATCHDOG=1` so a second watchdog is never created.
fn spawn_auto_watchdog(dry_run_open: bool) {
    let force = std::env::var("WIN_SHELL_AUTO_WATCHDOG").as_deref() == Ok("1");
    if std::env::var("WIN_SHELL_NO_WATCHDOG").as_deref() == Ok("1") {
        return;
    }
    if dry_run_open && !force {
        return;
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let program_data = std::env::var_os("ProgramData").map(PathBuf::from);
    let installed = production_shell_backup_present(local.as_deref(), program_data.as_deref());
    if !installed && !force {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let watchdog = dir.join("win-shell-watchdog.exe");
    if !watchdog.is_file() {
        return;
    }
    let log_path = std::env::var_os("WIN_SHELL_AUTO_WATCHDOG_LOG")
        .map(PathBuf::from)
        .or_else(|| {
            local
                .as_ref()
                .map(|base| base.join("win-shell-rs").join("watchdog.log"))
        });
    let mut command = hidden_command(&watchdog);
    command
        .arg("--pid")
        .arg(std::process::id().to_string())
        .arg("--exe-dir")
        .arg(dir)
        .arg("--host-exe")
        .arg(&exe)
        .arg("--max-restarts")
        .arg("3")
        .arg("--window-sec")
        .arg("30");
    if installed {
        // Still requires an elevated token inside win-shell-install; without
        // one the restore attempt fails closed and only logs the failure.
        command.arg("--confirm-production-restore");
    }
    if let Some(log) = &log_path {
        if let Some(parent) = log.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        command.arg("--log").arg(log);
    }
    match command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => {
            if let Ok(mut slot) = WATCHDOG_CHILD.lock() {
                *slot = Some(child);
            }
        }
        Err(_) => {
            // Fail-open: the host still runs even if the watchdog binary is
            // missing or blocked; display relayout handoff handles the absence
            // of a live watchdog explicitly.
        }
    }
}

static WATCHDOG_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);

fn watchdog_is_running() -> bool {
    if let Ok(mut slot) = WATCHDOG_CHILD.lock()
        && let Some(child) = slot.as_mut()
    {
        return matches!(child.try_wait(), Ok(None));
    }
    false
}

fn terminate_auto_watchdog() {
    if let Ok(mut slot) = WATCHDOG_CHILD.lock()
        && let Some(mut child) = slot.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Set on the replacement host spawned for a display-topology relayout so it
/// waits for the previous host to release `Local\\WinShellRS.Host` instead of
/// treating itself as a duplicate launch and exiting.
const RELAYOUT_HANDOFF_ENV: &str = "WIN_SHELL_RELAYOUT_HANDOFF";

fn startup_apps_log(message: &str) {
    let path = std::env::var_os("WIN_SHELL_STARTUP_LOG")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(|base| PathBuf::from(base).join("win-shell-rs").join("startup.log"))
        });
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{} {}", unix_ms(), message.replace(['\r', '\n'], " "));
    }
}

/// True only for the host instance started by Windows at logon as the user's
/// configured Shell (or explicitly forced by an automated test).
///
/// Watchdog restarts (`parent = win-shell-watchdog.exe`), installer takeover
/// starts (`parent = installer/powershell`), display-relayout handoffs and
/// hidden-desktop probes must never re-run startup entries: Explorer does not
/// re-run them on a shell restart either. A relayout replacement of the logon
/// shell child still carries the one-shot marker so it can run the batch only
/// if the old child exited before `startup-session.txt` was written.
fn login_startup_allowed(
    no_startup: bool,
    force: bool,
    dry_run_open: bool,
    shell_child: bool,
    relayout_handoff: bool,
    parent: Option<&str>,
) -> bool {
    if no_startup {
        return false;
    }
    if force {
        return true;
    }
    if dry_run_open {
        return false;
    }
    if shell_child {
        return true;
    }
    if relayout_handoff {
        return false;
    }
    match parent {
        // userinit.exe runs the configured shell (policy or Winlogon\Shell);
        // winlogon.exe is accepted for a shell launched straight from the
        // Winlogon Shell slot.
        Some(name) => {
            name.eq_ignore_ascii_case("userinit.exe") || name.eq_ignore_ascii_case("winlogon.exe")
        }
        // userinit.exe frequently exits immediately after CreateProcess(shell),
        // so the parent PID is already gone by the time Rust reaches main().
        None => true,
    }
}

fn should_launch_login_startup_apps(dry_run_open: bool, relayout_handoff: bool) -> bool {
    login_startup_allowed(
        std::env::var("WIN_SHELL_NO_STARTUP_APPS").as_deref() == Ok("1"),
        std::env::var("WIN_SHELL_FORCE_STARTUP_APPS").as_deref() == Ok("1"),
        dry_run_open,
        std::env::var("WIN_SHELL_SHELL_CHILD").as_deref() == Ok("1"),
        relayout_handoff,
        win_sysinfo::parent_process_name().as_deref(),
    )
}

fn spawn_login_startup_runner(filter: Option<String>) {
    STARTUP_RUNNER_ACTIVE.store(true, Ordering::SeqCst);
    std::thread::spawn(move || {
        let started = Instant::now();
        startup_apps_log("runner-start");
        // Wait until the taskbar notification server has created Shell_TrayWnd
        // (or Explorer's tray exists during a takeover) so tray apps can call
        // Shell_NotifyIcon(NIM_ADD) normally. Polling starts immediately
        // instead of waiting for the full first frame to finish.
        // Cold logon on Windows can take >2 s before the taskbar creates
        // `Shell_TrayWnd`; allow headroom while keeping a bounded fallback if
        // the taskbar never comes up.
        let deadline = Instant::now() + Duration::from_millis(8000);
        while !shell_tray_wnd_exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(40));
        }
        let tray_ready = shell_tray_wnd_exists();
        startup_apps_log(&format!(
            "begin filter={:?} tray_ready={} waited_ms={}",
            filter.as_deref().unwrap_or("*"),
            tray_ready,
            started.elapsed().as_millis()
        ));
        // Record the session before launching anything: a Winlogon shell
        // restart in the same logon must not replay entries already started.
        if filter.is_none() {
            write_startup_session_marker();
        }
        let records = win_sysinfo::launch_login_startup_apps(filter.as_deref());
        for record in &records {
            let status = if record.skipped_disabled {
                "skipped-disabled".to_string()
            } else if record.ok {
                "launched".to_string()
            } else {
                format!("failed err={:?}", record.error)
            };
            startup_apps_log(&format!(
                "entry run_once={} name=\"{}\" location=\"{}\" status={}",
                record.run_once,
                sanitize_log_text(&record.name),
                record.location,
                status
            ));
        }
        startup_apps_log(&format!("done entries={}", records.len()));
        STARTUP_RUNNER_ACTIVE.store(false, Ordering::SeqCst);
    });
}

/// True while the logon startup batch (Run keys / startup folder) is still
/// launching cold-boot programs; the hidden Start prewarm waits for it.
static STARTUP_RUNNER_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Marker recording the logon whose startup entries were already launched.
/// Winlogon restarts the shell (event 1002) after a host exit — a
/// display-relayout handoff or crash — and the replacement host is parented by
/// `userinit.exe` again, so process identity alone cannot tell a replayed
/// logon from the first one. Contents: `<boot epoch ms> <logon LUID>`; a
/// reboot, or a real logoff/logon (new LUID), never matches.
fn startup_session_marker_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        PathBuf::from(base)
            .join("win-shell-rs")
            .join("startup-session.txt")
    })
}

fn current_boot_epoch_ms() -> u64 {
    let uptime = unsafe { GetTickCount64() };
    unix_ms().saturating_sub(uptime)
}

fn startup_already_ran_this_logon() -> bool {
    let Some(path) = startup_session_marker_path() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return false;
    };
    let Some(current_logon) = win_sysinfo::current_logon_id() else {
        return false;
    };
    startup_marker_matches(&text, current_boot_epoch_ms(), current_logon)
}

/// `true` when `text` was written by the same boot (within 5 s clock tolerance)
/// and the same logon LUID.
fn startup_marker_matches(text: &str, boot_epoch_ms: u64, logon_id: u64) -> bool {
    let mut parts = text.split_whitespace();
    let (Some(boot), Some(logon)) = (parts.next(), parts.next()) else {
        return false;
    };
    let (Ok(boot), Ok(logon)) = (boot.parse::<u64>(), logon.parse::<u64>()) else {
        return false;
    };
    boot.abs_diff(boot_epoch_ms) <= 5000 && logon == logon_id
}

fn write_startup_session_marker() {
    let Some(path) = startup_session_marker_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let logon = win_sysinfo::current_logon_id().unwrap_or(u64::MAX);
    let _ = std::fs::write(&path, format!("{} {logon}\n", current_boot_epoch_ms()));
}

fn startup_filter_env() -> Option<String> {
    std::env::var("WIN_SHELL_STARTUP_ONLY")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn monitor_topology_signature(monitors: &[MonitorInfo]) -> String {
    let mut entries: Vec<String> = monitors
        .iter()
        .map(|m| {
            format!(
                "{}:{}:{}:{},{},{},{}:{}",
                m.device,
                m.display_id,
                u8::from(m.primary),
                m.rect.left,
                m.rect.top,
                m.rect.right,
                m.rect.bottom,
                m.dpi
            )
        })
        .collect();
    entries.sort();
    entries.join("|")
}

fn relayout_log(message: &str) {
    desktop_log(&format!("relayout {message}"));
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let path = PathBuf::from(local)
        .join("win-shell-rs")
        .join("relayout.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{} {message}", unix_ms());
    }
}

fn request_relayout_handoff(had_watchdog: bool, login_shell_child: bool) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let mut command = hidden_command(&exe);
    command.args(std::env::args_os().skip(1));
    command.current_dir(dir);
    command.env(RELAYOUT_HANDOFF_ENV, "1");
    if login_shell_child {
        // Preserve the logon batch role for the replacement; it still checks
        // startup-session.txt before launching anything.
        command.env("WIN_SHELL_SHELL_CHILD", "1");
        command.env_remove("WIN_SHELL_NO_STARTUP_APPS");
    } else {
        command.env("WIN_SHELL_NO_STARTUP_APPS", "1");
        command.env_remove("WIN_SHELL_SHELL_CHILD");
    }
    if had_watchdog {
        // The old host terminates its watchdog before exiting; the replacement
        // spawns a fresh watchdog bound to its own PID.
        command.env_remove("WIN_SHELL_NO_WATCHDOG");
    } else {
        command.env("WIN_SHELL_NO_WATCHDOG", "1");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// Polls the active monitor topology and replaces this host process when it
/// changes. Windows switches display configurations without restarting the
/// shell: a laptop panel or virtual display adapter can attach/activate after
/// logon (for example a remote-desktop virtual display), leaving the windows
/// created for the old topology off-screen. Rebuilding every GPUI window,
/// AppBar reservation and auxiliary panel against the new topology is the
/// same work as a cold start, so hand the shell to a fresh host process and
/// exit this one only after the replacement is launched.
fn start_display_relayout_watcher(
    monitors: &[MonitorInfo],
    dock: DockEdge,
    dock_from_cli: bool,
    reserve_work_area: bool,
    login_shell_child: bool,
) {
    let auto_hide_baseline =
        reserve_work_area && win_sysinfo::desktop_style::taskbar_auto_hide_enabled();
    let baseline = format!(
        "{}|size={}|autohide={}",
        monitor_topology_signature(monitors),
        u8::from(win_sysinfo::desktop_style::taskbar_size_small()),
        u8::from(auto_hide_baseline)
    );
    std::thread::spawn(move || {
        let mut pending: Option<(String, Instant)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(700));
            let current_sig = monitor_topology_signature(&enumerate_monitors());
            let registry_dock = win_sysinfo::desktop_style::taskbar_dock_edge();
            let size_small = win_sysinfo::desktop_style::taskbar_size_small();
            let auto_hide =
                reserve_work_area && win_sysinfo::desktop_style::taskbar_auto_hide_enabled();
            let mut signature = format!(
                "{current_sig}|size={}|autohide={}",
                u8::from(size_small),
                u8::from(auto_hide)
            );
            if !dock_from_cli && registry_dock != dock {
                signature.push_str(&format!("|dock={}", registry_dock.label()));
            }
            if signature == baseline {
                pending = None;
                continue;
            }
            match pending.as_mut() {
                Some((pending_sig, since)) if *pending_sig == signature => {
                    if since.elapsed() >= Duration::from_millis(1500) {
                        let had_watchdog = watchdog_is_running();
                        if request_relayout_handoff(had_watchdog, login_shell_child) {
                            relayout_log(&format!(
                                "display-topology-dock-size-or-autohide-changed old=[{baseline}] new=[{current_sig}] old_dock={} new_dock={} taskbar_small={size_small} autohide={auto_hide} action=handoff watchdog={had_watchdog}",
                                dock.label(),
                                registry_dock.label()
                            ));
                            if had_watchdog {
                                terminate_auto_watchdog();
                            }
                            std::process::exit(0);
                        }
                        // Spawn failed: keep running on the old topology and
                        // retry after the next settle window.
                        pending = None;
                    }
                }
                _ => pending = Some((signature, Instant::now())),
            }
        }
    });
}

fn host_instance_mutex_name() -> String {
    std::env::var("WIN_SHELL_HOST_MUTEX")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Local\\WinShellRS.Host".to_string())
}

fn host_instance_mutex_wide() -> Vec<u16> {
    host_instance_mutex_name()
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

fn host_instance_exists() -> bool {
    let name = host_instance_mutex_wide();
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) } {
        Ok(handle) => {
            let _ = unsafe { CloseHandle(handle) };
            true
        }
        Err(_) => false,
    }
}

fn acquire_host_instance() -> bool {
    // Session-local namespace: one WinShell host per interactive desktop
    // session. When Windows' AutoRestartShell (or IFEO redirection) launches a
    // second copy after takeover, it exits immediately instead of creating a
    // duplicate desktop/taskbar window set. Hidden-desktop verification can
    // opt into an isolated mutex name so it can run beside the live shell.
    let name = host_instance_mutex_wide();
    let handle = match unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) } {
        Ok(handle) => handle,
        Err(_) => return true,
    };
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        let _ = unsafe { CloseHandle(handle) };
        return false;
    }
    // Keep the mutex handle open for the lifetime of this process; the OS
    // releases it automatically when the host exits.
    let _ = HOST_INSTANCE_MUTEX.set(handle.0 as usize);
    true
}

static HOST_INSTANCE_MUTEX: OnceLock<usize> = OnceLock::new();

fn supervisor_log(message: &str) {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let path = PathBuf::from(local)
        .join("win-shell-rs")
        .join("supervisor.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{} {message}", unix_ms());
    }
}

/// Decides whether a no-argument host launch is the Windows logon shell that
/// should stay resident for the whole logon session. Keeping the shell slot in
/// a lightweight supervisor means display-relayout handoffs replace only the
/// UI child process; the process Winlogon watches never exits (no event 1002,
/// no userinit restart / post-unlock black screen).
fn supervisor_launch_decision(
    first_arg: Option<&str>,
    parent: Option<&str>,
    policy_matches: bool,
    isolated_mutex: bool,
) -> bool {
    if first_arg.is_some() || !policy_matches || isolated_mutex {
        return false;
    }
    match parent {
        Some(name) => {
            name.eq_ignore_ascii_case("userinit.exe") || name.eq_ignore_ascii_case("winlogon.exe")
        }
        // userinit.exe often exits right after creating the shell; only
        // no-argument launches whose HKCU Shell policy points at this exe reach
        // here, keeping manual host starts with a live parent direct.
        None => true,
    }
}

pub fn should_run_shell_supervisor(first_arg: Option<&str>) -> bool {
    if std::env::var(RELAYOUT_HANDOFF_ENV).as_deref() == Ok("1") {
        return false;
    }
    let isolated_mutex = std::env::var("WIN_SHELL_HOST_MUTEX")
        .ok()
        .is_some_and(|value| !value.trim().is_empty());
    let parent = win_sysinfo::parent_process_name();
    supervisor_launch_decision(
        first_arg,
        parent.as_deref(),
        shell_policy_matches_current_exe(),
        isolated_mutex,
    )
}

fn spawn_supervised_host(exe: &Path, dir: &Path) -> std::io::Result<std::process::Child> {
    let mut command = hidden_command(exe);
    command.arg("host");
    command.current_dir(dir);
    command.env("WIN_SHELL_SHELL_CHILD", "1");
    command.env_remove(RELAYOUT_HANDOFF_ENV);
    command.env_remove("WIN_SHELL_NO_STARTUP_APPS");
    command.env_remove("WIN_SHELL_NO_WATCHDOG");
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Runs as the process Windows starts from the per-user Shell policy. It owns
/// no UI and only keeps the Winlogon shell slot alive while spawning the UI
/// host child (and replacing it if it exits without a pending handoff).
pub fn run_shell_supervisor() {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let dir = dir.to_path_buf();
    supervisor_log(&format!(
        "supervisor-start pid={} parent={:?}",
        std::process::id(),
        win_sysinfo::parent_process_name()
    ));
    loop {
        if unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) } != 0 {
            supervisor_log("session-ending");
            return;
        }
        if host_instance_exists() {
            std::thread::sleep(Duration::from_millis(300));
            continue;
        }
        match spawn_supervised_host(&exe, &dir) {
            Ok(mut child) => {
                let pid = child.id();
                supervisor_log(&format!("host-spawned pid={pid}"));
                match child.wait() {
                    Ok(status) => supervisor_log(&format!("host-exited pid={pid} status={status}")),
                    Err(err) => {
                        supervisor_log(&format!("host-wait-failed pid={pid} error={err}"));
                    }
                }
                // A relayout handoff or watchdog restart may already be
                // claiming the host mutex; give it time before respawning.
                std::thread::sleep(Duration::from_millis(700));
            }
            Err(err) => {
                supervisor_log(&format!("host-spawn-failed error={err}"));
                std::thread::sleep(Duration::from_millis(700));
            }
        }
    }
}

/// Decides whether a second `win-shell-host.exe` should stay resident as the
/// shell placeholder monitored by Winlogon instead of exiting immediately.
///
/// Winlogon launches the configured Shell from `userinit.exe`, which normally
/// exits right after `CreateProcess`; by the time the Rust process reaches
/// `main` its parent PID is frequently already gone. Treating a missing parent
/// as a userinit hand-off closes that race while keeping manual duplicates
/// (explorer.exe / terminal / launcher parent still alive) exiting at once.
fn should_wait_as_shell_placeholder(parent_name: Option<&str>) -> bool {
    // Only an explicit Windows shell hand-off keeps a duplicate resident: both
    // userinit.exe (reads policy / Winlogon\Shell) and winlogon.exe (starts the
    // shell from the Winlogon Shell slot) are accepted, matching
    // should_launch_login_startup_apps. A missing parent means the launching
    // process (launcher, terminal, IFEO COM activation) already exited; staying
    // resident there left hidden placeholder hosts behind on every
    // explorer.exe redirection.
    match parent_name {
        Some(name) => {
            name.eq_ignore_ascii_case("userinit.exe") || name.eq_ignore_ascii_case("winlogon.exe")
        }
        None => false,
    }
}

pub fn run() {
    if let Some(page) = settings_ui::settings_page_from_args() {
        settings_ui::run(page);
        return;
    }
    if win_sysinfo::app_args()
        .iter()
        .any(|arg| arg == "--help" || arg == "-h")
    {
        let _ = parse_args();
        return;
    }
    let relayout_handoff = std::env::var(RELAYOUT_HANDOFF_ENV).as_deref() == Ok("1");
    let mut placeholder_handoff = false;
    if !acquire_host_instance() {
        // A replacement host spawned for display-topology relayout starts
        // before the previous host has fully exited; wait for its mutex
        // instead of exiting as a duplicate.
        if relayout_handoff {
            let mut acquired = false;
            for _ in 0..400 {
                std::thread::sleep(Duration::from_millis(50));
                if acquire_host_instance() {
                    acquired = true;
                    break;
                }
            }
            if !acquired {
                return;
            }
        } else {
            // Brief grace for the normal hand-off race where the previous host
            // has already exited but its named mutex is being torn down.
            let mut acquired = false;
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(50));
                if acquire_host_instance() {
                    acquired = true;
                    break;
                }
            }
            if !acquired {
                // Windows launches the configured Shell process from userinit.exe
                // and treats that process as the shell: if it exits immediately,
                // Winlogon restarts userinit in a loop (event 1002), which shows
                // up as a black desktop/taskbar for minutes after takeover or
                // shell restart. When a second host is launched as the shell
                // while another instance is still alive, stay resident as the
                // shell placeholder and take over only if the active host
                // exits. Manual launches keep their parent alive and still exit
                // immediately.
                let parent = win_sysinfo::parent_process_name();
                if !should_wait_as_shell_placeholder(parent.as_deref()) {
                    return;
                }
                // This process only exists to keep Winlogon's shell slot alive
                // until the active host exits; it must not replay logon
                // startup entries when it eventually takes over.
                placeholder_handoff = true;
                loop {
                    std::thread::sleep(Duration::from_millis(400));
                    if acquire_host_instance() {
                        break;
                    }
                }
            }
        }
    }
    if relayout_handoff {
        // Do not leak the one-shot handoff marker into applications launched
        // by this host.
        unsafe { std::env::remove_var(RELAYOUT_HANDOFF_ENV) };
    }
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let dry_run_open = options.dry_run_open;
    let launch_login_startup =
        should_launch_login_startup_apps(dry_run_open, relayout_handoff || placeholder_handoff);
    if std::env::var("WIN_SHELL_SHELL_CHILD").as_deref() == Ok("1") {
        // One-shot marker: consume before any thread/process can inherit it.
        unsafe { std::env::remove_var("WIN_SHELL_SHELL_CHILD") };
    }
    if !dry_run_open {
        start_native_explorer_guard();
    }
    let dock = options.dock;
    let dock_from_cli = options.dock_from_cli;
    if launch_login_startup {
        let filter = startup_filter_env();
        if filter.is_none() && startup_already_ran_this_logon() {
            startup_apps_log("skip already-ran-this-logon");
        } else {
            spawn_login_startup_runner(filter);
        }
    }
    // Snapshot windows when Windows itself starts a minimize (title-bar button,
    // system menu) so taskbar restores still animate from the clicked button.
    win_sysinfo::window_anim::install_minimize_snapshot_hook();
    let reserve_work_area = options.reserve_work_area;
    let taskbar_translucent = win_sysinfo::desktop_style::enable_transparency();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // Let the DWM Desktop Acrylic backdrop show through the taskbar
            // when transparency effects are on; otherwise stay opaque.
            let initial_policy = MaterialPolicy {
                caps: MaterialCaps::detect(),
                mode: if taskbar_translucent {
                    SurfaceMode::Translucent
                } else {
                    SurfaceMode::Solid
                },
                backdrop: if taskbar_translucent {
                    BackdropMode::Acrylic
                } else {
                    BackdropMode::None
                },
            };
            // Shell chrome (taskbar, quick settings, calendar, recycle dialog)
            // follows Windows mode (`SystemUsesLightTheme`), not app mode, so
            // Windows 10's dark taskbar + light apps split renders correctly.
            let theme = ShellTheme::from_policy(initial_policy, ThemeConfig::detect_system());
            winui_core::apply_theme_with(cx, &theme);
            let taskbar_translucent =
                taskbar_translucent && theme.policy.mode == SurfaceMode::Translucent;

            let monitors = enumerate_monitors();
            start_display_relayout_watcher(
                &monitors,
                dock,
                dock_from_cli,
                reserve_work_area,
                launch_login_startup,
            );
            let primary_monitor = monitors.iter().find(|monitor| monitor.primary).cloned();
            let screen = primary_monitor
                .as_ref()
                .map(|monitor| monitor.rect)
                .unwrap_or_else(primary_screen_rect);
            let screen_scale = primary_monitor
                .as_ref()
                .map(|monitor| dpi_scale(monitor.dpi))
                .unwrap_or(1.0);
            let zero_rect = ScreenRect::default();
            let screen_logical = local_logical_rect(screen, zero_rect, screen_scale);
            desktop_log(&format!(
                "monitors count={} primary={},{},{},{} scale={:.2}",
                monitors.len(),
                screen.left,
                screen.top,
                screen.right,
                screen.bottom,
                screen_scale
            ));
            let preview_state: PreviewState = Arc::new(Mutex::new(PreviewShared::default()));

            let tray_visible_prefs: Arc<Mutex<HashSet<String>>> =
                Arc::new(Mutex::new(load_tray_visible()));
            let tray_order_prefs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(load_tray_order()));
            for monitor in monitors {
                let monitor_rect = monitor.rect;
                let is_primary = monitor.primary;
                let monitor_scale = dpi_scale(monitor.dpi);
                let logical = local_logical_rect(monitor_rect, zero_rect, monitor_scale);
                let m = monitor.clone();
                let desktop_bounds = Bounds {
                    origin: point(px(logical.left as f32), px(logical.top as f32)),
                    size: size(
                        px(logical.width().max(1) as f32),
                        px(logical.height().max(1) as f32),
                    ),
                };
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(desktop_bounds)),
                        display_id: (monitor.display_id != 0)
                            .then(|| DisplayId::new(monitor.display_id)),
                        window_background: WindowBackgroundAppearance::Opaque,
                        kind: WindowKind::PopUp,
                        is_resizable: false,
                        is_minimizable: false,
                        is_movable: false,
                        titlebar: None,
                        focus: false,
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        window.set_window_title(&format!(
                            "WinShellDesktop:{}:{}",
                            monitor_rect.left, monitor_rect.top
                        ));
                        cx.new(|cx| {
                            DesktopApp::new(
                                window,
                                cx,
                                HostOptions {
                                    dry_run_open,
                                    dock,
                                    dock_from_cli,
                                    reserve_work_area: reserve_work_area && is_primary,
                                    monitor: Some(m.clone()),
                                    icons_enabled: is_primary,
                                },
                            )
                        })
                    },
                )
                .detach_and_log_err(cx);

                let (taskbar_left, taskbar_top, taskbar_width, taskbar_height) =
                    if dock.is_horizontal() {
                        let top = match dock {
                            DockEdge::Top => logical.top as f32,
                            _ => logical.bottom as f32 - taskbar_h(),
                        };
                        (
                            logical.left as f32,
                            top,
                            logical.width().max(1) as f32,
                            taskbar_h(),
                        )
                    } else {
                        let left = match dock {
                            DockEdge::Right => logical.right as f32 - taskbar_h(),
                            _ => logical.left as f32,
                        };
                        (
                            left,
                            logical.top as f32,
                            taskbar_h(),
                            logical.height().max(1) as f32,
                        )
                    };
                let taskbar_bounds = Bounds {
                    origin: point(px(taskbar_left), px(taskbar_top)),
                    size: size(px(taskbar_width), px(taskbar_height)),
                };
                let preview_for_taskbar = preview_state.clone();
                let taskbar_tray_prefs = tray_visible_prefs.clone();
                let taskbar_tray_order = tray_order_prefs.clone();
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(taskbar_bounds)),
                        display_id: (monitor.display_id != 0)
                            .then(|| DisplayId::new(monitor.display_id)),
                        window_background: if taskbar_translucent {
                            WindowBackgroundAppearance::Blurred
                        } else {
                            WindowBackgroundAppearance::Opaque
                        },
                        kind: WindowKind::PopUp,
                        is_resizable: false,
                        is_minimizable: false,
                        is_movable: false,
                        titlebar: None,
                        focus: false,
                        ..Default::default()
                    },
                    cx,
                    move |window, cx| {
                        window.set_window_title(&format!(
                            "WinShellTaskbar:{}:{}",
                            monitor_rect.left, monitor_rect.top
                        ));
                        cx.new(|cx| {
                            TaskbarApp::new(
                                window,
                                cx,
                                preview_for_taskbar,
                                taskbar_translucent,
                                monitor_rect,
                                is_primary,
                                dock,
                                monitor_scale,
                                taskbar_tray_prefs.clone(),
                                taskbar_tray_order.clone(),
                                dry_run_open,
                            )
                        })
                    },
                )
                .detach_and_log_err(cx);
            }
            let preview_for_window = preview_state.clone();

            let preview_left = screen_logical.left as f32
                + ((screen_logical.width() as f32 - PREVIEW_W) / 2.0).max(0.0);
            let preview_top = match dock {
                DockEdge::Top => screen_logical.top as f32 + taskbar_h() + 6.0,
                DockEdge::Bottom => screen_logical.bottom as f32 - taskbar_h() - PREVIEW_H - 6.0,
                DockEdge::Left | DockEdge::Right => screen_logical.bottom as f32 - PREVIEW_H - 6.0,
            };
            let preview_bounds = Bounds {
                origin: point(px(preview_left), px(preview_top)),
                size: size(px(PREVIEW_W), px(PREVIEW_H)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(preview_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellTaskbarPreview");
                    cx.new(|cx| TaskPreviewApp::new(window, cx, preview_for_window.clone(), dock))
                },
            )
            .detach_and_log_err(cx);

            let panel_left = match dock {
                DockEdge::Left => screen_logical.left as f32 + taskbar_h() + 8.0,
                DockEdge::Right => (screen_logical.right as f32 - taskbar_h() - 8.0 - PANEL_W)
                    .max(screen_logical.left as f32),
                _ => (screen_logical.right as f32 - PANEL_W - 12.0).max(screen_logical.left as f32),
            };
            let panel_h = adaptive_panel_height_for(
                screen_logical,
                TrayPanelMode::QuickSettings.desired_height(),
            );
            let panel_top = match dock {
                DockEdge::Top => screen_logical.top as f32 + taskbar_h() + 8.0,
                DockEdge::Bottom => (screen_logical.bottom as f32 - taskbar_h() - panel_h - 8.0)
                    .max(screen_logical.top as f32),
                DockEdge::Left | DockEdge::Right => {
                    (screen_logical.bottom as f32 - panel_h - 12.0).max(screen_logical.top as f32)
                }
            };
            let panel_bounds = Bounds {
                origin: point(px(panel_left), px(panel_top)),
                size: size(px(PANEL_W), px(panel_h)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(panel_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellQuickPanel");
                    cx.new(|cx| {
                        QuickPanelApp::new(window, cx, dry_run_open, TrayPanelMode::QuickSettings)
                    })
                },
            )
            .detach_and_log_err(cx);

            let calendar_h =
                adaptive_panel_height_for(screen_logical, TrayPanelMode::Calendar.desired_height());
            let calendar_top = match dock {
                DockEdge::Top => screen_logical.top as f32 + taskbar_h() + 8.0,
                DockEdge::Bottom => (screen_logical.bottom as f32 - taskbar_h() - calendar_h - 8.0)
                    .max(screen_logical.top as f32),
                DockEdge::Left | DockEdge::Right => {
                    (screen_logical.bottom as f32 - calendar_h - 12.0)
                        .max(screen_logical.top as f32)
                }
            };
            let calendar_bounds = Bounds {
                origin: point(px(panel_left), px(calendar_top)),
                size: size(px(PANEL_W), px(calendar_h)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(calendar_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellCalendarPanel");
                    cx.new(|cx| {
                        QuickPanelApp::new(window, cx, dry_run_open, TrayPanelMode::Calendar)
                    })
                },
            )
            .detach_and_log_err(cx);

            let toast_left = match dock {
                DockEdge::Left => screen_logical.left as f32 + taskbar_h() + 12.0,
                DockEdge::Right => screen_logical.right as f32 - taskbar_h() - TOAST_W - 12.0,
                _ => screen_logical.right as f32 - TOAST_W - 12.0,
            }
            .max(screen_logical.left as f32);
            let toast_top = match dock {
                DockEdge::Top => screen_logical.top as f32 + taskbar_h() + 12.0,
                DockEdge::Bottom => screen_logical.bottom as f32 - taskbar_h() - TOAST_H - 12.0,
                DockEdge::Left | DockEdge::Right => screen_logical.bottom as f32 - TOAST_H - 12.0,
            }
            .max(screen_logical.top as f32);
            let toast_bounds = Bounds {
                origin: point(px(toast_left), px(toast_top)),
                size: size(px(TOAST_W), px(TOAST_H)),
            };
            let toast_monitor_rect = screen;
            let toast_scale = screen_scale;
            let toast_dock = dock;
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(toast_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellToastBanner");
                    cx.new(move |cx| {
                        ToastBannerApp::new(cx, toast_monitor_rect, toast_scale, toast_dock)
                    })
                },
            )
            .detach_and_log_err(cx);

            // Start at the smallest compact cell (1 icon -> 74x74 logical px);
            // the first `show_tray_overflow_at` resizes it while still hidden
            // to the real hidden-icon count before showing.
            let overflow_w = tray_overflow_width(1);
            let overflow_h = tray_overflow_height(1);
            let overflow_left = match dock {
                DockEdge::Left => screen_logical.left as f32 + taskbar_h(),
                DockEdge::Right => (screen_logical.right as f32 - taskbar_h() - overflow_w)
                    .max(screen_logical.left as f32),
                _ => (screen_logical.right as f32 - overflow_w - 12.0)
                    .max(screen_logical.left as f32),
            };
            let overflow_top = match dock {
                DockEdge::Top => screen_logical.top as f32 + taskbar_h(),
                DockEdge::Bottom => (screen_logical.bottom as f32 - taskbar_h() - overflow_h)
                    .max(screen_logical.top as f32),
                DockEdge::Left | DockEdge::Right => {
                    (screen_logical.bottom as f32 - overflow_h - 12.0)
                        .max(screen_logical.top as f32)
                }
            };
            let overflow_bounds = Bounds {
                origin: point(px(overflow_left), px(overflow_top)),
                size: size(px(overflow_w), px(overflow_h)),
            };
            let overflow_prefs = tray_visible_prefs.clone();
            let overflow_order = tray_order_prefs.clone();
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(overflow_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellTrayOverflow");
                    cx.new(|cx| {
                        TrayOverflowApp::new(
                            cx,
                            overflow_prefs.clone(),
                            overflow_order.clone(),
                            screen,
                            screen_scale,
                            dock,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);

            let tooltip_bounds = Bounds {
                origin: point(px(overflow_left), px(overflow_top)),
                size: size(px(TRAY_TOOLTIP_WINDOW_W), px(64.)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(tooltip_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellTrayTooltip");
                    cx.new(TrayTooltipApp::new)
                },
            )
            .detach_and_log_err(cx);

            let (task_view_w, task_view_h) =
                win_sysinfo::shell_windows::task_view_size(screen_logical);
            let task_view_left = screen_logical.left as f32
                + ((screen_logical.width() as f32 - task_view_w) / 2.0).max(0.0);
            let task_view_top = screen_logical.top as f32
                + ((screen_logical.height() as f32 - task_view_h) / 2.0).max(0.0);
            let task_view_bounds = Bounds {
                origin: point(px(task_view_left), px(task_view_top)),
                size: size(px(task_view_w), px(task_view_h)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(task_view_bounds)),
                    window_background: WindowBackgroundAppearance::Opaque,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    is_movable: false,
                    titlebar: None,
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("WinShellTaskView");
                    cx.new(|cx| TaskViewApp::new(window, cx))
                },
            )
            .detach_and_log_err(cx);
            win_sysinfo::alt_tab::start_alt_tab_for_host();
            if !dry_run_open {
                ensure_start_prewarmed(screen, screen_scale);
            }
            // Spawn the crash watchdog once the first frame is underway: doing
            // it before window creation made a cold logon pay for another
            // process launch before the desktop could paint.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1200));
                spawn_auto_watchdog(dry_run_open);
            });

            let bar_thickness = to_physical(taskbar_h(), screen_scale).max(1);
            let auto_hide_active =
                dock == DockEdge::Bottom && win_sysinfo::desktop_style::taskbar_auto_hide_enabled();
            std::thread::spawn(move || {
                let mut host_windows = None;
                // Creating every monitor's GPUI window plus the initial shader
                // warm-up can take several seconds on a cold start; keep
                // retrying long enough that a late secondary-monitor window
                // still gets its desktop pinned below the taskbar/app windows.
                for _ in 0..600 {
                    if let Some(found) = arrange_shell_host_windows() {
                        host_windows = Some(found);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                if !reserve_work_area || auto_hide_active {
                    return;
                }
                let Some(host_windows) = host_windows else {
                    appbar_log("register_failed error=host windows not found");
                    return;
                };
                let callback = appbar_callback_message();
                match register_appbar(host_windows.taskbar, dock, bar_thickness, callback) {
                    Ok((reservation, rect)) => {
                        appbar_log(&format!(
                            "registered hwnd={} edge={} thickness={} rect={},{},{},{}",
                            host_windows.taskbar,
                            dock.label(),
                            bar_thickness,
                            rect.left,
                            rect.top,
                            rect.right,
                            rect.bottom
                        ));
                        loop {
                            std::thread::sleep(Duration::from_millis(1000));
                            if !is_window_alive(host_windows.taskbar) {
                                break;
                            }
                        }
                        drop(reservation);
                        appbar_log("removed");
                    }
                    Err(err) => {
                        appbar_log(&format!(
                            "register_failed hwnd={} edge={} error={err}",
                            host_windows.taskbar,
                            dock.label()
                        ));
                    }
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::{
        DockEdge, MAX_PREVIEW_CARDS, NativeExplorerResponse, PREVIEW_COLUMN_GAP, PREVIEW_H,
        PREVIEW_LEAVE_GRACE, PREVIEW_MIN_THUMB_W, PREVIEW_POPUP_LEAVE_GRACE, PREVIEW_ROW_GAP,
        PREVIEW_SCREEN_MARGIN, PREVIEW_W, PreviewImageCache, PreviewShared, PreviewTarget,
        ScreenRect, THUMB_H, THUMB_W, TrayTooltipClickTracker, clear_tray_message_fields,
        estimate_wrapped_lines, login_startup_allowed, monitor_topology_signature,
        native_explorer_response, place_tray_tooltip, place_tray_tooltip_with_anchor,
        preview_layout, production_shell_backup_present, should_wait_as_shell_placeholder,
        startup_marker_matches, supervisor_launch_decision, taskbar_h, taskbar_label_anchor_rect,
        taskbar_label_tooltip_width, taskbar_physical_rect, to_physical,
        tray_entry_attention_active, tray_notification_matches_entry, tray_overflow_should_hide,
        tray_tooltip_height, tray_tooltip_snapshot, tray_tooltip_snapshot_with_notifications,
        tray_tooltip_width_for,
    };
    use gpui_kit::{Image, ImageFormat};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use win_sysinfo::shell_windows::MonitorInfo;
    use win_sysinfo::tray_icons::{TrayIconEntry, TrayNotification};

    fn monitor(
        device: &str,
        display_id: u64,
        primary: bool,
        rect: (i32, i32, i32, i32),
        work: (i32, i32, i32, i32),
        dpi: u32,
    ) -> MonitorInfo {
        MonitorInfo {
            rect: ScreenRect {
                left: rect.0,
                top: rect.1,
                right: rect.2,
                bottom: rect.3,
            },
            work: ScreenRect {
                left: work.0,
                top: work.1,
                right: work.2,
                bottom: work.3,
            },
            primary,
            dpi,
            device: device.to_string(),
            display_id,
        }
    }

    #[test]
    fn production_backup_detection_recognizes_legacy_and_protected_layouts() {
        let root = std::env::temp_dir().join(format!(
            "winshell-host-backup-detect-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let local = root.join("local");
        let program_data = root.join("program-data");
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&program_data).unwrap();

        assert!(!production_shell_backup_present(
            Some(&local),
            Some(&program_data)
        ));

        let legacy_dir = local.join("win-shell-rs");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let legacy = legacy_dir.join("shell-backup.txt");
        std::fs::write(&legacy, b"legacy").unwrap();
        assert!(production_shell_backup_present(
            Some(&local),
            Some(&program_data)
        ));
        std::fs::remove_file(&legacy).unwrap();
        assert!(!production_shell_backup_present(
            Some(&local),
            Some(&program_data)
        ));

        let backups = program_data.join("WinShell-RS").join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        // A file directly under `backups` is not a valid scope directory.
        let stray = backups.join("shell-backup.txt");
        std::fs::write(&stray, b"stray").unwrap();
        assert!(!production_shell_backup_present(
            Some(&local),
            Some(&program_data)
        ));
        std::fs::remove_file(&stray).unwrap();

        let scope_path =
            win_shell_setup::protected_shell_backup_path_for_state_dir(&legacy_dir, &program_data);
        let scope = scope_path.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&scope).unwrap();
        // Another account's scope directory must not arm this user's watchdog.
        let other = backups.join("0123456789abcdef");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("shell-backup.txt"), b"other-user").unwrap();
        if scope != other {
            assert!(!production_shell_backup_present(
                Some(&local),
                Some(&program_data)
            ));
        }
        std::fs::write(&scope_path, b"protected").unwrap();
        assert!(production_shell_backup_present(
            Some(&local),
            Some(&program_data)
        ));
        assert!(!production_shell_backup_present(None, Some(&program_data)));
        assert!(!production_shell_backup_present(Some(&local), None));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn taskbar_physical_rect_flushes_to_each_monitor_edge_including_high_dpi() {
        let monitor = ScreenRect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let bar = to_physical(taskbar_h(), 1.0).max(1);
        assert_eq!(
            taskbar_physical_rect(monitor, DockEdge::Top, 1.0),
            (0, 0, 2560, bar)
        );
        assert_eq!(
            taskbar_physical_rect(monitor, DockEdge::Bottom, 1.0),
            (0, 1440 - bar, 2560, bar)
        );
        assert_eq!(
            taskbar_physical_rect(monitor, DockEdge::Left, 1.0),
            (0, 0, bar, 1440)
        );
        assert_eq!(
            taskbar_physical_rect(monitor, DockEdge::Right, 1.0),
            (2560 - bar, 0, bar, 1440)
        );

        let secondary = ScreenRect {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let bar_150 = to_physical(taskbar_h(), 1.5).max(1);
        assert_eq!(
            taskbar_physical_rect(secondary, DockEdge::Bottom, 1.5),
            (-1920, 1080 - bar_150, 1920, bar_150)
        );
    }

    #[test]
    fn tray_overflow_hides_only_for_clicks_outside_popup_and_chevron() {
        let popup = (1000, 700, 1200, 860);
        let chevron = (1836, 1020, 1868, 1060);
        assert!(!tray_overflow_should_hide(
            (1100, 760),
            Some(popup),
            chevron
        ));
        assert!(!tray_overflow_should_hide(
            (1850, 1040),
            Some(popup),
            chevron
        ));
        assert!(tray_overflow_should_hide((500, 400), Some(popup), chevron));
        assert!(tray_overflow_should_hide((1200, 760), Some(popup), chevron));
        assert!(tray_overflow_should_hide((1000, 700), None, chevron));
    }

    #[test]
    fn topology_signature_tracks_resolution_dpi_and_monitor_set() {
        let base = vec![monitor(
            "\\\\.\\DISPLAY1",
            11,
            true,
            (0, 0, 2560, 1600),
            (0, 0, 2560, 1600),
            96,
        )];
        let signature = monitor_topology_signature(&base);

        // Same topology, work area changes only (for example our own AppBar
        // reserving space) must NOT trigger a relayout handoff.
        let mut work_changed = base.clone();
        work_changed[0].work = ScreenRect {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1552,
        };
        assert_eq!(monitor_topology_signature(&work_changed), signature);

        // A resolution switch (the remote virtual display replacing the
        // laptop panel) must change the signature.
        let mut resolution_changed = base.clone();
        resolution_changed[0].rect = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert_ne!(monitor_topology_signature(&resolution_changed), signature);

        // A DPI change must change the signature as well.
        let mut dpi_changed = base.clone();
        dpi_changed[0].dpi = 144;
        assert_ne!(monitor_topology_signature(&dpi_changed), signature);

        // A second attached monitor must change the signature.
        let mut dual = base.clone();
        dual.push(monitor(
            "\\\\.\\DISPLAY2",
            12,
            false,
            (2560, 0, 4480, 1080),
            (2560, 0, 4480, 1080),
            96,
        ));
        assert_ne!(monitor_topology_signature(&dual), signature);

        // Enumeration order must not affect the signature.
        let mut reversed = dual.clone();
        reversed.reverse();
        assert_eq!(
            monitor_topology_signature(&reversed),
            monitor_topology_signature(&dual)
        );
    }

    fn preview_target(siblings: usize) -> PreviewTarget {
        PreviewTarget {
            hwnd: 42,
            title: "Demo".to_string(),
            exe_path: None,
            anchor_x: 300.0,
            monitor_rect: ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            scale: 1.0,
            siblings: (0..siblings)
                .map(|i| (42 + i as isize, "Demo".to_string()))
                .collect(),
        }
    }

    #[test]
    fn second_host_only_waits_for_explicit_userinit_handoff() {
        // A vanished parent means a launcher / IFEO / COM activation already
        // exited: the duplicate must exit, not linger as a placeholder host.
        assert!(!should_wait_as_shell_placeholder(None));
        assert!(should_wait_as_shell_placeholder(Some("userinit.exe")));
        assert!(should_wait_as_shell_placeholder(Some("USERINIT.EXE")));
        assert!(should_wait_as_shell_placeholder(Some("winlogon.exe")));
        assert!(should_wait_as_shell_placeholder(Some("WINLOGON.EXE")));
        assert!(!should_wait_as_shell_placeholder(Some("explorer.exe")));
        assert!(!should_wait_as_shell_placeholder(Some("pwsh.exe")));
        assert!(!should_wait_as_shell_placeholder(Some(
            "win-shell-launcher.exe"
        )));
        assert!(!should_wait_as_shell_placeholder(Some(
            "win-shell-watchdog.exe"
        )));
    }

    #[test]
    fn only_policy_noarg_logon_launch_becomes_shell_supervisor() {
        assert!(supervisor_launch_decision(
            None,
            Some("userinit.exe"),
            true,
            false
        ));
        assert!(supervisor_launch_decision(
            None,
            Some("winlogon.exe"),
            true,
            false
        ));
        // userinit may exit before the shell reads its parent name.
        assert!(supervisor_launch_decision(None, None, true, false));
        // Explicit `host` launches (supervisor child, launcher, installer,
        // watchdog) and manual no-arg launches never become a second supervisor.
        assert!(!supervisor_launch_decision(
            Some("host"),
            Some("userinit.exe"),
            true,
            false
        ));
        assert!(!supervisor_launch_decision(
            None,
            Some("explorer.exe"),
            true,
            false
        ));
        assert!(!supervisor_launch_decision(
            None,
            Some("win-shell-watchdog.exe"),
            true,
            false
        ));
        // Policy mismatch (manual/dev copy) or isolated hidden-desktop mutex.
        assert!(!supervisor_launch_decision(
            None,
            Some("userinit.exe"),
            false,
            false
        ));
        assert!(!supervisor_launch_decision(
            None,
            Some("userinit.exe"),
            true,
            true
        ));
    }

    #[test]
    fn login_startup_batch_role_and_relayout_handoff_rules() {
        // Supervisor child and its relayout replacement may run the batch;
        // the replacement still dedupes via startup-session.txt.
        assert!(login_startup_allowed(
            false,
            false,
            false,
            true,
            false,
            Some("win-shell.exe")
        ));
        assert!(login_startup_allowed(
            false,
            false,
            false,
            true,
            true,
            Some("win-shell.exe")
        ));
        // Plain relayout, watchdog/installer parents and hidden probes never
        // replay startup entries.
        assert!(!login_startup_allowed(
            false,
            false,
            false,
            false,
            true,
            Some("userinit.exe")
        ));
        assert!(!login_startup_allowed(
            false,
            false,
            false,
            false,
            false,
            Some("win-shell-watchdog.exe")
        ));
        assert!(!login_startup_allowed(
            false,
            false,
            true,
            true,
            false,
            Some("userinit.exe")
        ));
        assert!(!login_startup_allowed(
            true,
            true,
            false,
            true,
            false,
            Some("userinit.exe")
        ));
        // Normal logon launch without supervisor (fallback).
        assert!(login_startup_allowed(
            false,
            false,
            false,
            false,
            false,
            Some("userinit.exe")
        ));
    }

    #[test]
    fn startup_marker_matches_only_same_boot_and_logon() {
        // Same boot (epoch within tolerance) + same logon LUID: already ran.
        assert!(startup_marker_matches(
            "1700000000000 12345\n",
            1_700_000_003_000,
            12345
        ));
        // Another logon in the same boot (new LUID): must run again.
        assert!(!startup_marker_matches(
            "1700000000000 12345\n",
            1_700_000_000_000,
            12346
        ));
        // A reboot (earlier boot epoch): must run again.
        assert!(!startup_marker_matches(
            "1700000000000 12345\n",
            1_699_999_000_000,
            12345
        ));
        // Garbage / empty markers never match.
        assert!(!startup_marker_matches("", 1_700_000_000_000, 12345));
        assert!(!startup_marker_matches("garbage", 1_700_000_000_000, 12345));
        assert!(!startup_marker_matches(
            "1700000000000",
            1_700_000_000_000,
            12345
        ));
    }

    #[test]
    fn preview_leave_grace_is_short_enough_to_feel_responsive() {
        // Hiding waits for leave grace plus one tight 4 ms poll tick; keep both
        // well below the previous 150 ms / 90 ms (and original 400 / 250 ms).
        assert!(PREVIEW_LEAVE_GRACE <= Duration::from_millis(100));
        assert!(PREVIEW_POPUP_LEAVE_GRACE <= Duration::from_millis(50));
        assert!(PREVIEW_LEAVE_GRACE > PREVIEW_POPUP_LEAVE_GRACE);
        // Still long enough for a normal cursor move across the taskbar gap.
        assert!(PREVIEW_LEAVE_GRACE >= Duration::from_millis(80));
    }

    #[test]
    fn taskbar_leave_uses_travel_grace_before_hiding_preview() {
        let now = Instant::now();
        let mut state = PreviewShared {
            target: Some(preview_target(1)),
            taskbar_hovered: true,
            ..Default::default()
        };
        assert!(state.hover_leave_taskbar(now, PREVIEW_LEAVE_GRACE));
        assert!(!state.taskbar_hovered);
        assert!(!state.should_expire(now + PREVIEW_LEAVE_GRACE - Duration::from_millis(1)));
        assert!(state.should_expire(now + PREVIEW_LEAVE_GRACE));
    }

    #[test]
    fn moving_up_into_popup_keeps_preview_alive_then_expires_after_popup_leave() {
        let now = Instant::now();
        let mut state = PreviewShared {
            target: Some(preview_target(1)),
            taskbar_hovered: true,
            ..Default::default()
        };
        state.hover_leave_taskbar(now, PREVIEW_LEAVE_GRACE);
        let entered_at = now + Duration::from_millis(60);
        assert_eq!(
            state.hover_popup(entered_at, true, PREVIEW_POPUP_LEAVE_GRACE),
            Some(true)
        );
        assert!(state.popup_hovered);
        assert!(!state.taskbar_hovered);
        assert!(state.hide_deadline.is_none());
        // Even past the original 400 ms taskbar grace, the preview stays.
        assert!(!state.should_expire(now + PREVIEW_LEAVE_GRACE + Duration::from_secs(5)));

        assert_eq!(
            state.hover_popup(entered_at, false, PREVIEW_POPUP_LEAVE_GRACE),
            Some(true)
        );
        assert!(!state.popup_hovered);
        assert!(
            !state.should_expire(entered_at + PREVIEW_POPUP_LEAVE_GRACE - Duration::from_millis(1))
        );
        assert!(state.should_expire(entered_at + PREVIEW_POPUP_LEAVE_GRACE));
    }

    #[test]
    fn stray_taskbar_leave_while_in_popup_does_not_schedule_hide() {
        let now = Instant::now();
        let mut state = PreviewShared {
            target: Some(preview_target(1)),
            taskbar_hovered: true,
            ..Default::default()
        };
        state.hover_popup(now, true, PREVIEW_POPUP_LEAVE_GRACE);
        assert!(!state.hover_leave_taskbar(now + Duration::from_millis(50), PREVIEW_LEAVE_GRACE));
        assert!(state.popup_hovered);
        assert!(state.hide_deadline.is_none());
        assert!(!state.should_expire(now + Duration::from_secs(10)));
    }

    #[test]
    fn returning_to_taskbar_button_cancels_pending_popup_leave() {
        let now = Instant::now();
        let mut state = PreviewShared {
            target: Some(preview_target(1)),
            taskbar_hovered: true,
            ..Default::default()
        };
        state.hover_popup(now, true, PREVIEW_POPUP_LEAVE_GRACE);
        state.hover_popup(
            now + Duration::from_millis(30),
            false,
            PREVIEW_POPUP_LEAVE_GRACE,
        );
        assert!(state.hide_deadline.is_some());
        state.mark_taskbar_hover();
        assert!(state.taskbar_hovered);
        assert!(!state.popup_hovered);
        assert!(state.hide_deadline.is_none());
        assert!(!state.should_expire(now + Duration::from_secs(10)));
    }

    #[test]
    fn preview_layout_keeps_single_card_geometry() {
        let layout = preview_layout(&preview_target(1));
        assert_eq!(layout.cards, 1);
        assert_eq!(layout.columns, 1);
        assert_eq!(layout.rows, 1);
        assert_eq!(layout.panel_w, PREVIEW_W);
        assert_eq!(layout.panel_h, PREVIEW_H);
        assert_eq!(layout.thumb_w, THUMB_W as f32);
        assert_eq!(layout.thumb_h, THUMB_H as f32);
        assert_eq!(layout.thumb_x(0), 11.0);
        assert_eq!(layout.thumb_y(0), 39.0);
    }

    #[test]
    fn preview_layout_shows_all_siblings_in_one_row_on_wide_monitor() {
        let layout = preview_layout(&preview_target(4));
        assert_eq!(layout.cards, 4);
        assert_eq!(layout.columns, 4);
        assert_eq!(layout.rows, 1);
        assert_eq!(layout.thumb_w, THUMB_W as f32);
        assert_eq!(layout.thumb_h, THUMB_H as f32);
        assert_eq!(layout.panel_h, PREVIEW_H);
        assert_eq!(
            layout.panel_w,
            PREVIEW_W + 3.0 * (THUMB_W as f32 + PREVIEW_COLUMN_GAP)
        );
        assert_eq!(
            layout.thumb_x(1) - layout.thumb_x(0),
            THUMB_W as f32 + PREVIEW_COLUMN_GAP
        );
        assert_eq!(layout.thumb_y(0), layout.thumb_y(3));
    }

    #[test]
    fn preview_layout_expands_busy_groups_up_to_cards_cap() {
        let layout = preview_layout(&preview_target(MAX_PREVIEW_CARDS));
        assert_eq!(layout.cards, MAX_PREVIEW_CARDS);
        assert_eq!(layout.columns, MAX_PREVIEW_CARDS);
        assert_eq!(layout.rows, 1);
        assert!(layout.thumb_w < THUMB_W as f32);
        assert!(layout.thumb_w >= PREVIEW_MIN_THUMB_W);
        assert!(layout.thumb_h < THUMB_H as f32);
        assert!(layout.panel_w <= 1920.0 - PREVIEW_SCREEN_MARGIN + 0.01);
        assert!(layout.thumb_x(MAX_PREVIEW_CARDS - 1) > layout.thumb_x(0));
        assert_eq!(layout.thumb_y(0), layout.thumb_y(MAX_PREVIEW_CARDS - 1));

        let clamped = preview_layout(&preview_target(MAX_PREVIEW_CARDS + 3));
        assert_eq!(clamped.cards, MAX_PREVIEW_CARDS);
        assert_eq!(clamped, layout);
    }

    #[test]
    fn preview_layout_fits_narrow_monitors_by_shrinking_then_wrapping() {
        let mut narrow = preview_target(4);
        narrow.monitor_rect = ScreenRect {
            left: 0,
            top: 0,
            right: 911,
            bottom: 768,
        };
        let layout = preview_layout(&narrow);
        assert_eq!(layout.columns, 4);
        assert_eq!(layout.rows, 1);
        assert!(layout.thumb_w < THUMB_W as f32);
        assert!(layout.thumb_w >= PREVIEW_MIN_THUMB_W);
        assert!(layout.panel_w <= 911.0 - PREVIEW_SCREEN_MARGIN + 0.01);

        let mut tiny = preview_target(4);
        tiny.monitor_rect = ScreenRect {
            left: 0,
            top: 0,
            right: 700,
            bottom: 768,
        };
        let wrapped = preview_layout(&tiny);
        assert_eq!(wrapped.columns, 3);
        assert_eq!(wrapped.rows, 2);
        assert!(wrapped.thumb_w >= PREVIEW_MIN_THUMB_W);
        assert!(wrapped.panel_w <= 700.0 - PREVIEW_SCREEN_MARGIN + 0.01);
        assert_eq!(
            wrapped.thumb_y(3) - wrapped.thumb_y(0),
            wrapped.row_height() + PREVIEW_ROW_GAP
        );
    }

    #[test]
    fn preview_image_cache_keeps_three_generations_while_refreshing() {
        let image = |byte: u8| Arc::new(Image::from_bytes(ImageFormat::Png, vec![byte; 8]));
        let mut cache = PreviewImageCache {
            hwnd: 42,
            ..Default::default()
        };
        let first = image(1);
        assert!(cache.rotate(Some(first.clone())).is_none());
        let second = image(2);
        assert!(cache.rotate(Some(second.clone())).is_none());
        let third = image(3);
        assert!(cache.rotate(Some(third.clone())).is_none());
        let layers = cache.layers(42);
        assert!(layers.iter().all(Option::is_some));
        assert!(Arc::ptr_eq(layers[0].as_ref().unwrap(), &first));
        assert!(Arc::ptr_eq(layers[1].as_ref().unwrap(), &second));
        assert!(Arc::ptr_eq(layers[2].as_ref().unwrap(), &third));

        // The next refresh retires the oldest generation only after two newer
        // frames are already stacked underneath/above it, so at least two
        // decoded layers always remain during GPUI's async decode window.
        let fourth = image(4);
        let expired = cache.rotate(Some(fourth.clone())).expect("retired layer");
        assert!(Arc::ptr_eq(&expired, &first));
        let layers = cache.layers(42);
        assert!(Arc::ptr_eq(layers[0].as_ref().unwrap(), &second));
        assert!(Arc::ptr_eq(layers[1].as_ref().unwrap(), &third));
        assert!(Arc::ptr_eq(layers[2].as_ref().unwrap(), &fourth));
        assert!(cache.layers(7).iter().all(Option::is_none));
    }

    fn tray_entry_with_message(tip: &str, info_title: &str, info: &str) -> TrayIconEntry {
        TrayIconEntry {
            owner_hwnd: 0x1234,
            id: 7,
            callback_message: 0x8001,
            tip: tip.to_string(),
            png: None,
            icon_blank: false,
            hidden: true,
            state: 0,
            version: 4,
            guid: None,
            info_title: info_title.to_string(),
            info: info.to_string(),
            info_flags: 1,
            owner_exe: r"C:\Tools\demo.exe".to_string(),
            attention_at_ms: 42,
        }
    }

    #[test]
    fn tray_tooltip_snapshot_includes_latest_balloon_message() {
        let entry = tray_entry_with_message("  微信  ", "  张三  ", "  今晚开会吗？  ");
        let snapshot = tray_tooltip_snapshot(&entry);
        assert_eq!(snapshot.label, "微信");
        assert_eq!(snapshot.title, "张三");
        assert_eq!(snapshot.body, "今晚开会吗？");
        assert!(snapshot.clickable);
        assert_eq!(snapshot.extra_count, 0);
    }

    fn windows_toast(
        id: &str,
        source: &str,
        app_id: &str,
        title: &str,
        body: &str,
        arrival_ms: i64,
    ) -> TrayNotification {
        TrayNotification {
            id: format!("win:{id}"),
            title: title.to_string(),
            body: body.to_string(),
            source: source.to_string(),
            time_label: "12:30".to_string(),
            owner_exe: String::new(),
            app_id: app_id.to_string(),
            launch: String::new(),
            activation_type: "foreground".to_string(),
            actions: Vec::new(),
            arrival_ms,
            allow_banner: true,
            banner_timeout_ms: 6000,
            is_windows_toast: true,
        }
    }

    #[test]
    fn tray_tooltip_snapshot_shows_latest_matching_windows_toast() {
        let mut entry = tray_entry_with_message("微信", "", "");
        entry.owner_exe = r"C:\Program Files\WeChat\WeChat.exe".to_string();
        let first = windows_toast("1", "微信", "Tencent.WeChat", "张三", "第一条消息", 100);
        let second = windows_toast("2", "微信", "Tencent.WeChat", "李四", "第二条消息", 300);
        let snapshot = tray_tooltip_snapshot_with_notifications(&entry, &[first, second]);
        assert_eq!(snapshot.label, "微信");
        assert_eq!(snapshot.title, "李四");
        assert_eq!(snapshot.body, "第二条消息");
        assert!(snapshot.clickable);
        assert_eq!(snapshot.extra_count, 1);
        assert_eq!(
            snapshot.notification.as_ref().map(|item| item.id.as_str()),
            Some("win:2")
        );
    }

    #[test]
    fn tray_tooltip_snapshot_handles_title_only_toast_and_duplicate_title() {
        let entry = tray_entry_with_message("WorkBuddy", "", "");
        let title_only = windows_toast("3", "WorkBuddy", "WorkBuddy", "任务已完成", "", 100);
        let snapshot = tray_tooltip_snapshot_with_notifications(&entry, &[title_only]);
        assert_eq!(snapshot.label, "WorkBuddy");
        assert_eq!(snapshot.title, "");
        assert_eq!(snapshot.body, "任务已完成");
        assert!(snapshot.clickable);

        let duplicate_title = windows_toast("4", "微信", "WeChat", "微信", "新消息", 100);
        let duplicate = tray_tooltip_snapshot_with_notifications(
            &tray_entry_with_message("微信", "", ""),
            &[duplicate_title],
        );
        assert_eq!(duplicate.title, "");
        assert_eq!(duplicate.body, "新消息");
    }

    #[test]
    fn tray_tooltip_snapshot_keeps_newer_balloon_over_older_toast() {
        let mut entry = tray_entry_with_message("微信", "张三", "托盘气泡消息");
        entry.attention_at_ms = 500;
        let toast = windows_toast("5", "微信", "WeChat", "李四", "较早的通知", 200);
        let snapshot = tray_tooltip_snapshot_with_notifications(&entry, &[toast]);
        assert_eq!(snapshot.title, "张三");
        assert_eq!(snapshot.body, "托盘气泡消息");
        assert!(snapshot.notification.is_none());
    }

    #[test]
    fn tray_tooltip_matches_windows_toast_by_app_id_or_source() {
        let entry = tray_entry_with_message("企业微信", "", "");
        let exe_entry = TrayIconEntry {
            owner_exe: r"C:\Program Files\WXWork\WXWork.exe".to_string(),
            ..entry.clone()
        };
        let by_app_id = windows_toast("6", "某应用", "WXWork", "标题", "正文", 100);
        assert!(tray_notification_matches_entry(&exe_entry, &by_app_id));
        let unrelated = windows_toast("7", "其他应用", "OtherApp", "标题", "正文", 100);
        assert!(!tray_notification_matches_entry(&exe_entry, &unrelated));
        let by_source = windows_toast("8", "企业微信", "Vendor.Unrelated", "标题", "正文", 100);
        assert!(tray_notification_matches_entry(&entry, &by_source));
    }

    #[test]
    fn taskbar_label_tooltip_width_is_compact_and_bounded() {
        let start = taskbar_label_tooltip_width("开始");
        assert!((48.0..=80.0).contains(&start));
        let long = taskbar_label_tooltip_width(&"很长的应用名称".repeat(20));
        assert_eq!(long, 360.0);
    }

    #[test]
    fn tray_tooltip_snapshot_without_message_keeps_plain_label() {
        let entry = tray_entry_with_message("  ", "", "   ");
        let snapshot = tray_tooltip_snapshot(&entry);
        assert_eq!(snapshot.label, "托盘图标");
        assert!(snapshot.title.is_empty());
        assert!(snapshot.body.is_empty());
        assert!(!snapshot.clickable);
    }

    #[test]
    fn tray_tooltip_snapshot_allows_untitled_message() {
        let entry = tray_entry_with_message("同步盘", "", "同步完成");
        let snapshot = tray_tooltip_snapshot(&entry);
        assert_eq!(snapshot.title, "");
        assert_eq!(snapshot.body, "同步完成");
    }

    #[test]
    fn clearing_tray_message_keeps_identity_and_attention() {
        let mut entry = tray_entry_with_message("微信", "张三", "你好");
        clear_tray_message_fields(&mut entry);
        assert!(entry.info_title.is_empty());
        assert!(entry.info.is_empty());
        assert_eq!(entry.info_flags, 0);
        assert_eq!(entry.tip, "微信");
        assert_eq!(entry.owner_hwnd, 0x1234);
        assert_eq!(entry.id, 7);
        assert_eq!(entry.attention_at_ms, 42);
    }

    #[test]
    fn tooltip_height_expands_for_message_payload_and_is_bounded() {
        let plain = tray_tooltip_snapshot(&tray_entry_with_message("微信", "", ""));
        let message = tray_tooltip_snapshot(&tray_entry_with_message(
            "微信",
            "张三",
            "今晚八点开会，请确认会议材料已上传。",
        ));
        let huge = tray_tooltip_snapshot(&tray_entry_with_message(
            "微信",
            "张三",
            &"很长的消息内容".repeat(80),
        ));
        assert!(tray_tooltip_height(&message, false) > tray_tooltip_height(&plain, false));
        assert!(tray_tooltip_height(&huge, false) > tray_tooltip_height(&message, false));
        assert!(tray_tooltip_height(&huge, false) <= 230.0);
        let wechat = tray_tooltip_snapshot(&tray_entry_with_message("微信", "", ""));
        assert!(tray_tooltip_width_for(&wechat, false) - 22.0 >= 36.0);
        assert_eq!(tray_tooltip_height(&wechat, false), 29.0);
    }

    #[test]
    fn tray_tooltip_width_is_compact_and_content_driven() {
        let plain = tray_tooltip_snapshot(&tray_entry_with_message("WorkBuddy", "", ""));
        let plain_w = tray_tooltip_width_for(&plain, false);
        assert!((80.0..=110.0).contains(&plain_w), "plain_w={plain_w}");
        let short_msg = tray_tooltip_snapshot(&tray_entry_with_message("同步盘", "", "完成"));
        let short_w = tray_tooltip_width_for(&short_msg, false);
        assert!((180.0..240.0).contains(&short_w), "short_w={short_w}");
        let long_msg = tray_tooltip_snapshot(&tray_entry_with_message(
            "微信",
            "张三",
            "今晚八点开会，请提前确认会议材料已经上传到共享目录",
        ));
        let long_w = tray_tooltip_width_for(&long_msg, false);
        assert!(long_w <= 304.0 && long_w > short_w);
        let huge_msg = tray_tooltip_snapshot(&tray_entry_with_message(
            "微信",
            "张三",
            &"很长的消息内容".repeat(80),
        ));
        assert_eq!(tray_tooltip_width_for(&huge_msg, false), 304.0);
        let mut attention_entry = tray_entry_with_message("微信", "", "");
        attention_entry.attention_at_ms = 10;
        assert!(tray_entry_attention_active(&attention_entry, u64::MAX));
        attention_entry.attention_at_ms = 0;
        assert!(!tray_entry_attention_active(&attention_entry, 0));
    }

    #[test]
    fn tooltip_anchor_rect_places_card_above_icon_cell_without_overlap() {
        let monitor = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // Taskbar top is 1032: tooltip bottom must sit above 1032 (gap 6).
        let (x, y) = place_tray_tooltip_with_anchor(
            1700,
            1056,
            monitor,
            1.0,
            DockEdge::Bottom,
            (90, 30),
            Some((1660, 1036, 1692, 1076)),
        );
        assert_eq!(x + 45, 1676);
        assert_eq!(y + 30, 1036 - 6);
        assert!(y + 30 < 1032);
    }

    #[test]
    fn taskbar_label_tooltip_is_placed_outside_taskbar_on_every_dock() {
        let monitor = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        for scale in [1.0f32, 1.5] {
            let bar = to_physical(taskbar_h(), scale).max(1);
            let gap = (6.0 * scale).round().max(3.0) as i32;
            let size = ((80.0 * scale) as i32, (28.0 * scale) as i32);
            let cases = [
                (DockEdge::Bottom, 960, 1080 - bar / 2),
                (DockEdge::Top, 960, bar / 2),
                (DockEdge::Left, bar / 2, 540),
                (DockEdge::Right, 1920 - bar / 2, 540),
            ];
            for (dock, cursor_x, cursor_y) in cases {
                let anchor = taskbar_label_anchor_rect(cursor_x, cursor_y, monitor, scale, dock);
                let (x, y) = place_tray_tooltip_with_anchor(
                    cursor_x,
                    cursor_y,
                    monitor,
                    scale,
                    dock,
                    size,
                    Some(anchor),
                );
                match dock {
                    DockEdge::Bottom => {
                        assert!(
                            y + size.1 <= monitor.bottom - bar - gap,
                            "dock=bottom scale={scale} y={y}"
                        );
                        assert_eq!(x + size.0 / 2, cursor_x);
                    }
                    DockEdge::Top => {
                        assert!(y >= monitor.top + bar + gap, "dock=top scale={scale} y={y}");
                        assert_eq!(x + size.0 / 2, cursor_x);
                    }
                    DockEdge::Left => {
                        assert!(
                            x >= monitor.left + bar + gap,
                            "dock=left scale={scale} x={x}"
                        );
                        assert_eq!(y + size.1 / 2, cursor_y);
                    }
                    DockEdge::Right => {
                        assert!(
                            x + size.0 <= monitor.right - bar - gap,
                            "dock=right scale={scale} x={x}"
                        );
                        assert_eq!(y + size.1 / 2, cursor_y);
                    }
                }
            }
        }
    }

    #[test]
    fn wrapped_line_estimate_counts_explicit_newlines() {
        assert_eq!(estimate_wrapped_lines("一行\n两行", 288.0, 12.0, 8), 2);
        assert_eq!(estimate_wrapped_lines("", 288.0, 12.0, 8), 1);
    }

    #[test]
    fn tooltip_placement_follows_taskbar_dock_and_clamps_to_monitor() {
        let monitor = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let (x, y) = place_tray_tooltip(1800, 1000, monitor, 1.0, DockEdge::Bottom, 304, 80);
        assert_eq!((x, y), (1608, 908));
        let (x, y) = place_tray_tooltip(1600, 20, monitor, 1.0, DockEdge::Top, 304, 80);
        assert_eq!((x, y), (1448, 32));
        let (x, y) = place_tray_tooltip(30, 500, monitor, 1.0, DockEdge::Left, 304, 80);
        assert_eq!((x, y), (42, 460));
        let (x, y) = place_tray_tooltip(1890, 500, monitor, 1.0, DockEdge::Right, 304, 80);
        assert_eq!((x, y), (1574, 460));
        let (x, y) = place_tray_tooltip(20, 20, monitor, 1.0, DockEdge::Top, 304, 80);
        assert_eq!((x, y), (8, 32));
    }

    #[test]
    fn tray_tooltip_click_tracker_fires_once_on_release_inside_card() {
        let mut tracker = TrayTooltipClickTracker::default();
        assert!(!tracker.update(true, false));
        assert!(!tracker.update(true, true));
        assert!(!tracker.update(true, true));
        assert!(tracker.update(true, false));
        assert!(!tracker.update(true, false));
    }

    #[test]
    fn tray_tooltip_click_tracker_ignores_drag_in_and_release_outside() {
        let mut tracker = TrayTooltipClickTracker::default();
        assert!(!tracker.update(false, true));
        // Dragging into the card while the button is already held must not arm it.
        assert!(!tracker.update(true, true));
        assert!(!tracker.update(true, false));
        // Releasing outside after a press inside must not activate either.
        assert!(!tracker.update(true, true));
        assert!(!tracker.update(false, true));
        assert!(!tracker.update(false, false));
        // A fresh press and release inside still works afterwards.
        assert!(!tracker.update(true, true));
        assert!(tracker.update(true, false));
    }

    #[test]
    fn native_explorer_guard_classifies_com_and_folder_routes() {
        let s =
            |items: &[&str]| -> Vec<String> { items.iter().map(|item| item.to_string()).collect() };
        assert_eq!(
            native_explorer_response(&s(&[
                r"C:\Windows\explorer.exe",
                "/factory,{682159d9-c321-47ca-b3f1-30e36b2ec8b9}",
                "-Embedding",
            ])),
            NativeExplorerResponse::KillOnly
        );
        assert_eq!(
            native_explorer_response(&s(&[r"C:\Windows\explorer.exe", "-Embedding",])),
            NativeExplorerResponse::KillOnly
        );
        assert_eq!(
            native_explorer_response(&s(&[r"C:\Windows\explorer.exe"])),
            NativeExplorerResponse::KillOnly
        );
        assert_eq!(
            native_explorer_response(&s(&[r"C:\Windows\explorer.exe", "shell:Downloads",])),
            NativeExplorerResponse::KillOnly
        );
        assert_eq!(
            native_explorer_response(&s(&[r"C:\Windows\explorer.exe", "shell:MyComputerFolder",])),
            NativeExplorerResponse::OpenThisPc
        );
        assert_eq!(
            native_explorer_response(&s(&[
                r"C:\Windows\explorer.exe",
                "::{645FF040-5081-101B-9F08-00AA002F954E}",
            ])),
            NativeExplorerResponse::OpenRecycleBin
        );
        let dir = std::env::temp_dir();
        let dir_text = dir.display().to_string();
        assert_eq!(
            native_explorer_response(&s(&[r"C:\Windows\explorer.exe", &dir_text])),
            NativeExplorerResponse::OpenFolder(dir.clone())
        );
        let select = format!("/select,{}", dir.join("fixture.txt").display());
        assert_eq!(
            native_explorer_response(&s(&[r"C:\Windows\explorer.exe", &select])),
            NativeExplorerResponse::OpenFolder(dir)
        );
    }
}
