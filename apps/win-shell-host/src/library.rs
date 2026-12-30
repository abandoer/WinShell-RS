//! Desktop icon data for the P4 shell host preview.
//!
//! Reads the public + per-user Desktop folders (or `WIN_SHELL_DESKTOP_DIRS`
//! fixture folders) through the existing `win-fs` enumerator so hidden/system
//! files stay filtered like Explorer's default desktop view.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use win_sysinfo::appbar::DockEdge;
use win_sysinfo::shell_windows::ScreenRect;

/// Computes the usable desktop rectangle for `dock`, starting from the system
/// work area and always keeping our own taskbar strip free even when AppBar
/// reservation is unavailable (e.g. isolated preview desktop without Shell).
pub fn desktop_content_rect(
    screen: ScreenRect,
    work: ScreenRect,
    dock: DockEdge,
    bar_thickness: i32,
) -> ScreenRect {
    let bar = bar_thickness.max(1);
    let mut left = work.left.max(screen.left);
    let mut top = work.top.max(screen.top);
    let mut right = work.right.min(screen.right);
    let mut bottom = work.bottom.min(screen.bottom);
    if right <= left || bottom <= top {
        left = screen.left;
        top = screen.top;
        right = screen.right;
        bottom = screen.bottom;
    }
    match dock {
        DockEdge::Bottom => bottom = (bottom.min(screen.bottom - bar)).max(top),
        DockEdge::Top => top = top.max(screen.top + bar).min(bottom),
        DockEdge::Left => left = left.max(screen.left + bar).min(right),
        DockEdge::Right => right = right.min(screen.right - bar).max(left),
    }
    if right <= left || bottom <= top {
        // Degenerate work area: fall back to the screen minus the bar strip.
        match dock {
            DockEdge::Bottom => ScreenRect {
                left: screen.left,
                top: screen.top,
                right: screen.right,
                bottom: (screen.bottom - bar).max(screen.top),
            },
            DockEdge::Top => ScreenRect {
                left: screen.left,
                top: (screen.top + bar).min(screen.bottom),
                right: screen.right,
                bottom: screen.bottom,
            },
            DockEdge::Left => ScreenRect {
                left: screen.left,
                top: screen.top,
                right: (screen.left + bar).min(screen.right),
                bottom: screen.bottom,
            },
            DockEdge::Right => ScreenRect {
                left: (screen.right - bar).max(screen.left),
                top: screen.top,
                right: screen.right,
                bottom: screen.bottom,
            },
        }
    } else {
        ScreenRect {
            left,
            top,
            right,
            bottom,
        }
    }
}

/// Converts a monitor DPI to GPUI's logical-pixel scale factor. `dpi == 0`
/// (unknown monitor) falls back to 96 DPI (100%).
pub fn dpi_scale(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        (dpi as f32 / 96.0).max(0.25)
    }
}

/// Converts a physical-pixel length to logical pixels for `scale`.
pub fn to_logical(physical: i32, scale: f32) -> i32 {
    (physical as f32 / scale.max(0.25)).round() as i32
}

/// Converts a logical-pixel length to physical pixels for `scale`.
pub fn to_physical(logical: f32, scale: f32) -> i32 {
    (logical * scale.max(0.25)).round() as i32
}

/// Converts a physical rectangle into the local logical coordinate space of a
/// monitor whose physical origin is `origin`. Window-local positions are
/// measured from that origin, matching GPUI's per-window logical pixels.
pub fn local_logical_rect(rect: ScreenRect, origin: ScreenRect, scale: f32) -> ScreenRect {
    let scale = scale.max(0.25);
    ScreenRect {
        left: ((rect.left - origin.left) as f32 / scale).round() as i32,
        top: ((rect.top - origin.top) as f32 / scale).round() as i32,
        right: ((rect.right - origin.left) as f32 / scale).round() as i32,
        bottom: ((rect.bottom - origin.top) as f32 / scale).round() as i32,
    }
}

/// Computes the logical local desktop screen and content rectangles for a
/// monitor at `scale`. The taskbar strip is reserved at its physical scaled
/// thickness so the desktop window and taskbar geometry agree at any DPI.
pub fn desktop_logical_geometry(
    dock: DockEdge,
    screen: ScreenRect,
    work: ScreenRect,
    bar_logical: f32,
    scale: f32,
) -> (ScreenRect, ScreenRect) {
    let scale = scale.max(0.25);
    let bar_physical = to_physical(bar_logical, scale).max(1);
    let content_physical = desktop_content_rect(screen, work, dock, bar_physical);
    let logical_screen = ScreenRect {
        left: 0,
        top: 0,
        right: to_logical(screen.width().max(1), scale).max(1),
        bottom: to_logical(screen.height().max(1), scale).max(1),
    };
    let logical_content = local_logical_rect(content_physical, screen, scale);
    (logical_screen, logical_content)
}

/// Shell namespace CLSIDs exposed as Windows desktop icons.
pub const CLSID_THIS_PC: &str = "{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
pub const CLSID_RECYCLE_BIN: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";
pub const CLSID_CONTROL_PANEL: &str = "{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}";
pub const CLSID_USER_FILES: &str = "{59031A47-3F72-44A7-89C5-5595FE6B30EE}";
pub const CLSID_NETWORK: &str = "{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";

/// Which built-in `win-files` page a virtual desktop icon should open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VirtualDesktopKind {
    ThisPc,
    RecycleBin,
    Other,
}

struct VirtualDesktopItem {
    clsid: &'static str,
    fallback_name: &'static str,
    default_hidden: bool,
}

const VIRTUAL_DESKTOP_ITEMS: &[VirtualDesktopItem] = &[
    VirtualDesktopItem {
        clsid: CLSID_THIS_PC,
        fallback_name: "此电脑",
        default_hidden: false,
    },
    VirtualDesktopItem {
        clsid: CLSID_RECYCLE_BIN,
        fallback_name: "回收站",
        default_hidden: false,
    },
    VirtualDesktopItem {
        clsid: CLSID_CONTROL_PANEL,
        fallback_name: "控制面板",
        default_hidden: true,
    },
    VirtualDesktopItem {
        clsid: CLSID_USER_FILES,
        fallback_name: "用户文件夹",
        default_hidden: true,
    },
    VirtualDesktopItem {
        clsid: CLSID_NETWORK,
        fallback_name: "网络",
        default_hidden: true,
    },
];

/// Parsing name (`::{CLSID}`) stored in the virtual entry's `path`.
pub fn virtual_desktop_parsing_name(clsid: &str) -> String {
    format!("::{clsid}")
}

/// True for Shell namespace virtual desktop entries (`::{CLSID}`) rather
/// than filesystem paths under `%USERPROFILE%\Desktop`.
pub fn is_virtual_desktop_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.starts_with("::{") && text.ends_with('}')
}

/// Maps a virtual desktop path to the matching `win-files` page.
pub fn virtual_desktop_kind(path: &Path) -> Option<VirtualDesktopKind> {
    if !is_virtual_desktop_path(path) {
        return None;
    }
    let text = path.to_string_lossy().to_ascii_uppercase();
    if text == format!("::{CLSID_THIS_PC}") {
        Some(VirtualDesktopKind::ThisPc)
    } else if text == format!("::{CLSID_RECYCLE_BIN}") {
        Some(VirtualDesktopKind::RecycleBin)
    } else {
        Some(VirtualDesktopKind::Other)
    }
}

fn virtual_desktop_entries_with<F>(hidden_lookup: F) -> Vec<win_fs::FsEntry>
where
    F: Fn(&str) -> Option<u32>,
{
    let mut entries = Vec::new();
    for item in VIRTUAL_DESKTOP_ITEMS {
        let hidden = match hidden_lookup(item.clsid) {
            Some(1) => true,
            Some(0) => false,
            _ => item.default_hidden,
        };
        if hidden {
            continue;
        }
        let parsing = virtual_desktop_parsing_name(item.clsid);
        let fallback = if item.clsid == CLSID_USER_FILES {
            std::env::var("USERNAME")
                .unwrap_or_else(|_| win_locale::tr(item.fallback_name).to_string())
        } else {
            win_locale::tr(item.fallback_name).to_string()
        };
        let name = win_fs::shell_item_display_name(&parsing).unwrap_or(fallback);
        entries.push(win_fs::FsEntry {
            name,
            display_name: None,
            path: PathBuf::from(parsing),
            is_dir: true,
            is_hidden: false,
            is_system: false,
            size: 0,
            modified: None,
            type_label: win_locale::tr("系统文件夹").to_string(),
            origin: None,
        });
    }
    entries
}

/// Built-in Shell namespace entries visible on the desktop, honoring
/// `HideDesktopIcons\NewStartPanel` with Windows 11 defaults (This PC and
/// Recycle Bin shown, Control Panel / user folder / Network hidden until
/// explicitly enabled in Desktop Icon Settings).
pub fn virtual_desktop_entries() -> Vec<win_fs::FsEntry> {
    virtual_desktop_entries_with(win_sysinfo::shell_windows::desktop_icon_hidden)
}

/// Directories merged into the desktop icon layer, public desktop first.
pub fn desktop_dirs() -> Vec<PathBuf> {
    if let Some(raw) = std::env::var_os("WIN_SHELL_DESKTOP_DIRS") {
        let mut dirs = Vec::new();
        for part in raw.to_string_lossy().split(';') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                dirs.push(PathBuf::from(trimmed));
            }
        }
        return dirs;
    }
    let mut dirs = Vec::new();
    if let Some(public) = std::env::var_os("PUBLIC") {
        dirs.push(PathBuf::from(public).join("Desktop"));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Desktop"));
    }
    dirs
}

/// Display label used on the desktop grid: `.lnk` and `.url` extensions are
/// hidden like Explorer's default "hide known file extensions" setting.
pub fn display_name(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    for suffix in [".lnk", ".url"] {
        if lower.ends_with(suffix) && file_name.len() > suffix.len() {
            return file_name[..file_name.len() - suffix.len()].to_string();
        }
    }
    file_name.to_string()
}

/// Loads and merges desktop entries from `dirs`, de-duplicating by
/// case-insensitive name (first directory wins, matching user-first override
/// semantics only when configured first) and sorting by name.
pub fn load_entries_from(dirs: &[PathBuf]) -> Vec<win_fs::FsEntry> {
    let mut entries = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }
        let Ok(list) = win_fs::list_directory(dir, false) else {
            continue;
        };
        for entry in list {
            if seen.insert(entry.name.to_ascii_lowercase()) {
                entries.push(entry);
            }
        }
    }
    win_fs::sort_entries(&mut entries, win_fs::SortKey::Name, true);
    entries
}

/// Merges a fresh taskbar enumeration with the previous button order so that
/// minimizing/Z-order changes never shuffle existing taskbar buttons. Closed
/// windows are dropped and newly seen windows are appended in enumeration
/// (Z) order.
pub fn merge_window_order(
    previous: &[win_sysinfo::shell_windows::ShellWindow],
    latest: Vec<win_sysinfo::shell_windows::ShellWindow>,
) -> Vec<win_sysinfo::shell_windows::ShellWindow> {
    use std::collections::HashMap;
    let latest_order: Vec<isize> = latest.iter().map(|window| window.hwnd).collect();
    let mut by_hwnd: HashMap<isize, win_sysinfo::shell_windows::ShellWindow> = latest
        .into_iter()
        .map(|window| (window.hwnd, window))
        .collect();
    let mut merged = Vec::with_capacity(by_hwnd.len());
    for old in previous {
        if let Some(updated) = by_hwnd.remove(&old.hwnd) {
            merged.push(updated);
        }
    }
    for hwnd in latest_order {
        if let Some(window) = by_hwnd.remove(&hwnd) {
            merged.push(window);
        }
    }
    merged
}

// ---------------------------------------------------------------------------
// Desktop icon layout (custom positions after drags, persisted as TSV)
// ---------------------------------------------------------------------------

/// Upper bound on custom layout columns so a corrupt position file cannot
/// push icons arbitrarily far off-screen.
pub const MAX_LAYOUT_COLS: usize = 48;

/// Per-file desktop icon grid positions (file name -> (column, row)).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopLayout {
    positions: BTreeMap<String, (usize, usize)>,
}

impl DesktopLayout {
    pub fn position(&self, name: &str) -> Option<(usize, usize)> {
        self.positions.get(name).copied()
    }

    pub fn set(&mut self, name: impl Into<String>, cell: (usize, usize)) {
        self.positions.insert(
            name.into(),
            (cell.0.min(MAX_LAYOUT_COLS - 1), cell.1.min(500)),
        );
    }

    pub fn remove(&mut self, name: &str) {
        self.positions.remove(name);
    }

    pub fn rename(&mut self, old: &str, new: impl Into<String>) {
        if let Some(cell) = self.positions.remove(old) {
            self.set(new, cell);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, (usize, usize))> {
        self.positions
            .iter()
            .map(|(name, cell)| (name.as_str(), *cell))
    }
}

/// Custom position file path (`WIN_SHELL_DESKTOP_POS_FILE` overrides for
/// isolated tests; default under `%LOCALAPPDATA%\win-shell`).
pub fn desktop_positions_path() -> PathBuf {
    if let Some(raw) = std::env::var_os("WIN_SHELL_DESKTOP_POS_FILE") {
        return PathBuf::from(raw);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local)
            .join("win-shell")
            .join("desktop-positions.tsv");
    }
    std::env::temp_dir().join("win-shell-desktop-positions.tsv")
}

fn sanitize_layout_name(name: &str) -> String {
    name.chars()
        .map(|ch| match ch {
            '\t' | '\n' | '\r' => ' ',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Loads the position file, ignoring malformed lines/values.
pub fn load_layout_from(path: &Path) -> DesktopLayout {
    let mut layout = DesktopLayout::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return layout;
    };
    for line in text.lines() {
        let Some((cell, name)) = line.split_once('\t') else {
            continue;
        };
        let Some((col, row)) = cell.split_once(',') else {
            continue;
        };
        let (Ok(col), Ok(row)) = (col.trim().parse::<usize>(), row.trim().parse::<usize>()) else {
            continue;
        };
        let name = sanitize_layout_name(name);
        if !name.is_empty() && col < MAX_LAYOUT_COLS && row <= 500 {
            layout.positions.insert(name, (col, row));
        }
    }
    layout
}

/// Saves positions to a TSV file atomically (temp file + rename), creating the
/// parent directory when needed.
pub fn save_layout_to(path: &Path, layout: &DesktopLayout) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut text = String::new();
    for (name, (col, row)) in layout.entries() {
        let clean = sanitize_layout_name(name);
        if clean.is_empty() {
            continue;
        }
        text.push_str(&format!("{col},{row}\t{clean}\n"));
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, text).map_err(|err| err.to_string())?;
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&temp, path).map_err(|err| err.to_string())
}

/// Finds the cell closest to `preferred` not contained in `occupied`, scanning
/// columns then rows deterministically.
pub fn nearest_free_cell(
    preferred: (usize, usize),
    occupied: &HashSet<(usize, usize)>,
    rows: usize,
) -> (usize, usize) {
    let rows = rows.max(1);
    let preferred = (preferred.0.min(MAX_LAYOUT_COLS - 1), preferred.1);
    if !occupied.contains(&preferred) {
        return preferred;
    }
    let mut best: Option<(usize, usize)> = None;
    let mut best_dist = usize::MAX;
    for col in 0..MAX_LAYOUT_COLS {
        for row in 0..rows {
            if occupied.contains(&(col, row)) {
                continue;
            }
            let dc = col.abs_diff(preferred.0);
            let dr = row.abs_diff(preferred.1);
            let dist = dc.saturating_mul(dc).saturating_add(dr.saturating_mul(dr));
            if dist < best_dist {
                best_dist = dist;
                best = Some((col, row));
            }
        }
    }
    best.unwrap_or((preferred.0, preferred.1.min(rows - 1)))
}

/// Converts a dragged icon's top-left position back to the nearest grid cell.
#[allow(clippy::too_many_arguments)]
pub fn cell_at_point(
    top_left_x: f32,
    top_left_y: f32,
    origin_x: f32,
    origin_y: f32,
    cell_w: f32,
    cell_h: f32,
    gap: f32,
    rows: usize,
) -> (usize, usize) {
    let step_x = (cell_w + gap).max(1.0);
    let step_y = (cell_h + gap).max(1.0);
    let rows = rows.max(1);
    let col = ((top_left_x - origin_x) / step_x)
        .round()
        .clamp(0.0, (MAX_LAYOUT_COLS - 1) as f32) as usize;
    let row = ((top_left_y - origin_y) / step_y)
        .round()
        .clamp(0.0, (rows - 1) as f32) as usize;
    (col, row)
}

/// Axis-aligned rectangle intersection used by rubber-band selection.
#[allow(clippy::too_many_arguments)]
pub fn rects_intersect(
    ax: f32,
    ay: f32,
    aw: f32,
    ah: f32,
    bx: f32,
    by: f32,
    bw: f32,
    bh: f32,
) -> bool {
    ax < bx + bw && ax + aw > bx && ay < by + bh && ay + ah > by
}

/// Returns a non-conflicting "新建文件夹" / "新建文件夹 (2)" style name.
pub fn new_folder_name(existing: &[String]) -> String {
    let lower: HashSet<String> = existing
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let first = win_locale::tr("新建文件夹");
    if !lower.contains(&first.to_ascii_lowercase()) {
        return first.to_string();
    }
    for index in 2..=9999 {
        let candidate = win_locale::tr_format!("新建文件夹 ({index})");
        if !lower.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    win_locale::tr_format!("新建文件夹 ({})", std::process::id())
}

pub fn load_desktop_entries() -> Vec<win_fs::FsEntry> {
    let mut entries = Vec::new();
    let fixture_dirs = std::env::var_os("WIN_SHELL_DESKTOP_DIRS").is_some();
    let force_virtual =
        std::env::var_os("WIN_SHELL_DESKTOP_VIRTUAL_ITEMS").is_some_and(|v| v != "0");
    if !fixture_dirs || force_virtual {
        entries.extend(virtual_desktop_entries());
    }
    entries.extend(load_entries_from(&desktop_dirs()));
    entries
}

/// Returns true when `path` lives directly inside `dir`.
#[allow(dead_code)]
pub fn is_direct_child(dir: &Path, path: &Path) -> bool {
    path.parent().is_some_and(|parent| parent == dir)
}

/// Logical geometry of the tray overflow flyout (icons hidden by default).
/// Measured on native Windows 11 26H2 (build 26300) at 100% DPI:
/// - 40x40 icon cells packed with zero gap (16x16 icons centred inside);
/// - 16 px inner padding plus a 1 px border on each side (17 px visual inset);
/// - 1 icon -> 74x74 px, 5 icons (one row of 5) -> 234x74 px,
///   9 icons (5+4 on two rows) -> 234x114 px;
/// - flyout client edge sits flush against the taskbar edge (0 px gap).
///
/// The frame adapts to the hidden-icon count (up to `TRAY_OVERFLOW_COLS`
/// columns) so opening the flyout with a few icons yields a compact panel
/// instead of an oversized 5x4 grid. Resizing happens only while the window is
/// hidden (right before the first show), and a drag auto-open reserves one
/// extra cell for the dragged icon, so the visible flyout never resizes and
/// never exposes an unpainted white strip.
pub const TRAY_OVERFLOW_COLS: usize = 5;
pub const TRAY_OVERFLOW_CELL: f32 = 40.0;
pub const TRAY_OVERFLOW_GAP: f32 = 0.0;
pub const TRAY_OVERFLOW_PAD: f32 = 16.0;
const TRAY_OVERFLOW_BORDER: f32 = 1.0;

pub fn tray_overflow_columns(count: usize) -> usize {
    count.clamp(1, TRAY_OVERFLOW_COLS)
}

pub fn tray_overflow_rows(count: usize) -> usize {
    count.div_ceil(TRAY_OVERFLOW_COLS).max(1)
}

pub fn tray_overflow_width(count: usize) -> f32 {
    let cols = tray_overflow_columns(count) as f32;
    (TRAY_OVERFLOW_PAD + TRAY_OVERFLOW_BORDER) * 2.0 + cols * TRAY_OVERFLOW_CELL
}

pub fn tray_overflow_height(rows: usize) -> f32 {
    let rows = rows.max(1) as f32;
    (TRAY_OVERFLOW_PAD + TRAY_OVERFLOW_BORDER) * 2.0
        + rows * TRAY_OVERFLOW_CELL
        + (rows - 1.0) * TRAY_OVERFLOW_GAP
}

/// Physical-pixel client area of the taskbar that owns the overflow flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskbarClientGeometry {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Invisible popup border measured with [`win_sysinfo::shell_windows::own_window_metrics`].
/// GPUI centres the native frame around the logical client area, so placement
/// must offset the outer window by half the frame width/height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverflowFrameMetrics {
    pub frame_w: i32,
    pub frame_h: i32,
    pub left_offset: i32,
    pub top_offset: i32,
}

/// Outer window rectangle and client size for the tray overflow flyout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrayOverflowPlacement {
    pub x: i32,
    pub y: i32,
    pub client_w: i32,
    pub client_h: i32,
    pub outer_w: i32,
    pub outer_h: i32,
}

/// Computes the overflow flyout geometry from the taskbar's **client** rect
/// and the hidden-icon count (`count` determines both column count and width).
/// The flyout hugs the taskbar edge with a 0 px gap like native Explorer and is
/// horizontally centred on the chevron (`anchor_x`).
pub fn place_tray_overflow(
    taskbar: TaskbarClientGeometry,
    count: usize,
    anchor_x: i32,
    anchor_y: i32,
    dock: DockEdge,
    bar_logical: f32,
    frame: OverflowFrameMetrics,
) -> TrayOverflowPlacement {
    let thickness = if dock.is_horizontal() {
        taskbar.height
    } else {
        taskbar.width
    };
    let scale = (thickness as f32 / bar_logical.max(1.0)).clamp(0.5, 4.0);
    let rows = tray_overflow_rows(count);
    let client_w = (tray_overflow_width(count) * scale).round() as i32;
    let client_h = (tray_overflow_height(rows) * scale).round() as i32;
    let outer_w = client_w + frame.frame_w;
    let outer_h = client_h + frame.frame_h;
    let margin = (12.0 * scale).round() as i32;
    let gap = 0;
    let right = taskbar.left + taskbar.width;
    let bottom = taskbar.top + taskbar.height;
    let min_x = taskbar.left + margin - frame.left_offset;
    let max_x = (right - margin - client_w - frame.left_offset).max(min_x);
    let min_y = taskbar.top + margin - frame.top_offset;
    let max_y = (bottom - margin - client_h - frame.top_offset).max(min_y);
    let x = match dock {
        DockEdge::Left => taskbar.left + taskbar.width + gap - frame.left_offset,
        DockEdge::Right => taskbar.left - gap - client_w - frame.left_offset,
        _ if anchor_x != 0 => (anchor_x - client_w / 2 - frame.left_offset).clamp(min_x, max_x),
        _ => right - margin - client_w - frame.left_offset,
    };
    let y = match dock {
        DockEdge::Top => taskbar.top + taskbar.height + gap - frame.top_offset,
        DockEdge::Bottom => taskbar.top - gap - client_h - frame.top_offset,
        _ if anchor_y != 0 => (anchor_y - client_h / 2 - frame.top_offset).clamp(min_y, max_y),
        _ => bottom - margin - client_h - frame.top_offset,
    };
    TrayOverflowPlacement {
        x,
        y,
        client_w,
        client_h,
        outer_w,
        outer_h,
    }
}

pub fn tray_visible_path() -> PathBuf {
    if let Some(path) = std::env::var_os("WIN_SHELL_TRAY_VISIBLE_FILE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("win-shell-rs").join("tray-visible.txt")
}

pub fn parse_tray_visible(text: &str) -> HashSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

pub fn serialize_tray_visible(keys: &HashSet<String>) -> String {
    let mut sorted: Vec<&String> = keys.iter().collect();
    sorted.sort();
    let mut out = String::new();
    for key in sorted {
        out.push_str(key);
        out.push('\n');
    }
    out
}

pub fn load_tray_visible() -> HashSet<String> {
    std::fs::read_to_string(tray_visible_path())
        .map(|text| parse_tray_visible(&text))
        .unwrap_or_default()
}

fn write_tray_key_file(path: &std::path::Path, keys: &HashSet<String>) -> bool {
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let content = serialize_tray_visible(keys);
    let temp = path.with_extension("txt.tmp");
    if std::fs::write(&temp, &content).is_err() {
        return false;
    }
    if std::fs::rename(&temp, path).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&temp);
    std::fs::write(path, content).is_ok()
}

pub fn save_tray_visible(keys: &HashSet<String>) -> bool {
    write_tray_key_file(&tray_visible_path(), keys)
}

/// Explicit hide list (icons the user deliberately moved into overflow).
/// Needed because `tray-visible.txt` is only an explicit opt-in list while
/// Windows 11 promotes icons whose native `IsPromoted` value is unset.
pub fn tray_hidden_path() -> PathBuf {
    if let Some(path) = std::env::var_os("WIN_SHELL_TRAY_HIDDEN_FILE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    tray_visible_path().with_file_name("tray-hidden.txt")
}

pub fn load_tray_hidden() -> HashSet<String> {
    std::fs::read_to_string(tray_hidden_path())
        .map(|text| parse_tray_visible(&text))
        .unwrap_or_default()
}

pub fn save_tray_hidden(keys: &HashSet<String>) -> bool {
    write_tray_key_file(&tray_hidden_path(), keys)
}

fn guid_bytes_from_key_hex(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn tray_parts_from_key_and_owner(key: &str, owner: &str) -> (Option<[u8; 16]>, String, u32) {
    if let Some(hex) = key.strip_prefix("guid:") {
        let guid = guid_bytes_from_key_hex(hex.trim());
        return (guid, owner.to_string(), 0);
    }
    let id = key
        .rsplit_once('|')
        .and_then(|(_, tail)| tail.trim().parse::<u32>().ok())
        .unwrap_or(0);
    (None, owner.to_string(), id)
}

/// Effective visibility for a live tray entry:
/// 1. explicit WinShell hidden override (`tray-hidden.txt`) wins;
/// 2. explicit WinShell visible override (`tray-visible.txt`) next;
/// 3. native `NotifyIconSettings` `IsPromoted` (`1` promotes to the main taskbar;
///    `0` or unset tucks into the `^` overflow flyout, matching native Win11).
pub fn effective_tray_icon_visible(
    entry: &win_sysinfo::tray_icons::TrayIconEntry,
    explicit_visible: &HashSet<String>,
    explicit_hidden: &HashSet<String>,
) -> bool {
    let key = tray_icon_key(entry);
    if explicit_hidden.contains(&key) {
        return false;
    }
    if explicit_visible.contains(&key) {
        return true;
    }
    win_sysinfo::tray_icons::tray_native_promoted(entry.guid, &entry.owner_exe, entry.id)
        .unwrap_or(false)
}

pub fn compute_effective_tray_visible(
    icons: &[win_sysinfo::tray_icons::TrayIconEntry],
    explicit_visible: &HashSet<String>,
    explicit_hidden: &HashSet<String>,
) -> HashSet<String> {
    icons
        .iter()
        .filter(|entry| effective_tray_icon_visible(entry, explicit_visible, explicit_hidden))
        .map(tray_icon_key)
        .collect()
}

/// Same effective-visibility rule for settings-page snapshot rows read from
/// `tray-icons.tsv` (`key`, `owner`).
pub fn snapshot_entry_effective_visible(
    entry: &TrayIconSnapshotEntry,
    explicit_visible: &HashSet<String>,
    explicit_hidden: &HashSet<String>,
) -> bool {
    if explicit_hidden.contains(&entry.key) {
        return false;
    }
    if explicit_visible.contains(&entry.key) {
        return true;
    }
    let (guid, owner, id) = tray_parts_from_key_and_owner(&entry.key, &entry.owner);
    win_sysinfo::tray_icons::tray_native_promoted(guid, &owner, id).unwrap_or(false)
}

/// Persists an explicit user visibility choice (drag between areas or settings
/// toggle): updates `tray-visible.txt` + `tray-hidden.txt` and mirrors the
/// native `IsPromoted` value when a matching registry record exists.
pub fn set_tray_icon_visibility(key: &str, visible: bool) -> (bool, bool) {
    let mut explicit_visible = load_tray_visible();
    let mut explicit_hidden = load_tray_hidden();
    let changed = if visible {
        let a = explicit_visible.insert(key.to_string());
        let b = explicit_hidden.remove(key);
        a || b
    } else {
        let a = explicit_visible.remove(key);
        let b = explicit_hidden.insert(key.to_string());
        a || b
    };
    if changed {
        let saved = save_tray_visible(&explicit_visible) & save_tray_hidden(&explicit_hidden);
        if !saved {
            return (changed, false);
        }
    } else if !tray_hidden_path().exists() {
        let _ = save_tray_hidden(&explicit_hidden);
    }
    let snapshot = load_tray_snapshot();
    let owner = snapshot
        .iter()
        .find(|row| row.key == key)
        .map(|row| row.owner.as_str())
        .unwrap_or("");
    let (guid, owner_exe, id) = tray_parts_from_key_and_owner(key, owner);
    let _ = win_sysinfo::tray_icons::set_tray_native_promoted(guid, &owner_exe, id, visible);
    (changed, true)
}

pub fn tray_order_path() -> PathBuf {
    if let Some(path) = std::env::var_os("WIN_SHELL_TRAY_ORDER_FILE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    tray_visible_path().with_file_name("tray-order.txt")
}

pub fn parse_tray_order(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || out.iter().any(|key| key == line) {
            continue;
        }
        out.push(line.to_string());
    }
    out
}

pub fn serialize_tray_order(keys: &[String]) -> String {
    let mut out = String::new();
    for key in keys {
        out.push_str(key);
        out.push('\n');
    }
    out
}

pub fn load_tray_order() -> Vec<String> {
    std::fs::read_to_string(tray_order_path())
        .map(|text| parse_tray_order(&text))
        .unwrap_or_default()
}

pub fn save_tray_order(keys: &[String]) -> bool {
    let path = tray_order_path();
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let content = serialize_tray_order(keys);
    let temp = path.with_extension("txt.tmp");
    if std::fs::write(&temp, &content).is_err() {
        return false;
    }
    if std::fs::rename(&temp, &path).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&temp);
    std::fs::write(&path, content).is_ok()
}

/// Readable snapshot of currently registered notification-area icons. The
/// host owns the live `Shell_NotifyIcon` registrations; the Settings process
/// reads this snapshot so "Other system tray icons" can list and toggle the
/// same persisted visibility keys that drive the taskbar and overflow flyout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayIconSnapshotEntry {
    pub key: String,
    pub title: String,
    pub owner: String,
}

pub fn tray_snapshot_path() -> PathBuf {
    if let Some(path) = std::env::var_os("WIN_SHELL_TRAY_SNAPSHOT_FILE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    tray_visible_path().with_file_name("tray-icons.tsv")
}

fn tray_snapshot_field(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\t' | '\r' | '\n' => ' ',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn serialize_tray_snapshot(entries: &[TrayIconSnapshotEntry]) -> String {
    let mut out = String::new();
    for entry in entries {
        out.push_str(&tray_snapshot_field(&entry.key));
        out.push('\t');
        out.push_str(&tray_snapshot_field(&entry.title));
        out.push('\t');
        out.push_str(&tray_snapshot_field(&entry.owner));
        out.push('\n');
    }
    out
}

pub fn parse_tray_snapshot(text: &str) -> Vec<TrayIconSnapshotEntry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, '\t');
        let key = fields.next().unwrap_or("").trim();
        if key.is_empty() {
            continue;
        }
        let title = fields.next().unwrap_or("").trim();
        let owner = fields.next().unwrap_or("").trim();
        if out
            .iter()
            .any(|entry: &TrayIconSnapshotEntry| entry.key == key)
        {
            continue;
        }
        out.push(TrayIconSnapshotEntry {
            key: key.to_string(),
            title: title.to_string(),
            owner: owner.to_string(),
        });
    }
    out
}

pub fn load_tray_snapshot() -> Vec<TrayIconSnapshotEntry> {
    std::fs::read_to_string(tray_snapshot_path())
        .map(|text| parse_tray_snapshot(&text))
        .unwrap_or_default()
}

/// Writes only when the rendered snapshot differs from the existing file so a
/// one-second host refresh does not churn the disk.
pub fn save_tray_snapshot(entries: &[TrayIconSnapshotEntry]) -> bool {
    let path = tray_snapshot_path();
    let content = serialize_tray_snapshot(entries);
    if std::fs::read_to_string(&path).ok().as_deref() == Some(content.as_str()) {
        return true;
    }
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let temp = path.with_extension("tsv.tmp");
    if std::fs::write(&temp, &content).is_err() {
        return false;
    }
    if std::fs::rename(&temp, &path).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&temp);
    std::fs::write(&path, content).is_ok()
}

/// Returns true for notification-area icons registered by WinShell's own
/// background components (for example `win-start`, the Start menu host). Those
/// are part of the shell implementation, not user-facing background apps, so
/// they must never appear in the taskbar tray or hidden-icons flyout.
pub fn is_internal_shell_tray_entry(entry: &win_sysinfo::tray_icons::TrayIconEntry) -> bool {
    let exe = Path::new(entry.owner_exe.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        exe.as_str(),
        "win-shell.exe"
            | "win-start.exe"
            | "win-shell-host.exe"
            | "win-shell-launcher.exe"
            | "win-shell-watchdog.exe"
    ) {
        return true;
    }
    // Fallback for entries captured before the owning process exited and its
    // `owner_exe` could not be resolved: the standalone Start host's icon tip.
    exe.is_empty()
        && (entry.tip.trim().starts_with("win-start 开始菜单")
            || entry
                .tip
                .trim()
                .starts_with(win_locale::tr("win-start 开始菜单")))
}

/// Filters and stably sorts tray icons for either the taskbar area
/// (`want_visible = true`) or the overflow flyout. Keys present in `order`
/// keep that relative order; newly registered icons follow in registration
/// order without jumping ahead of user-arranged icons.
pub fn sort_tray_icons_for_area(
    icons: Vec<win_sysinfo::tray_icons::TrayIconEntry>,
    visible: &HashSet<String>,
    order: &[String],
    want_visible: bool,
) -> Vec<win_sysinfo::tray_icons::TrayIconEntry> {
    let rank: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(index, key)| (key.as_str(), index))
        .collect();
    let mut filtered: Vec<_> = icons
        .into_iter()
        .filter(|entry| !is_internal_shell_tray_entry(entry))
        .filter(|entry| visible.contains(&tray_icon_key(entry)) == want_visible)
        .collect();
    filtered.sort_by_key(|entry| {
        let key = tray_icon_key(entry);
        rank.get(key.as_str()).copied().unwrap_or(usize::MAX)
    });
    filtered
}

/// Moves `key` into the target area at final index `target_index`
/// (`0..=target.len()` for cross-area drops, `0..target.len()` within an
/// area), updating the global persisted order while preserving entries for
/// apps that are not running right now.
pub fn apply_tray_drag_reorder(
    order: &mut Vec<String>,
    visible_keys: &[String],
    hidden_keys: &[String],
    key: &str,
    target_visible: bool,
    target_index: usize,
) -> bool {
    let mut target: Vec<String> = if target_visible {
        visible_keys.to_vec()
    } else {
        hidden_keys.to_vec()
    };
    target.retain(|existing| existing != key);
    let insert_at = target_index.min(target.len());
    target.insert(insert_at, key.to_string());

    let before = order.clone();
    // Materialize keys the user has never reordered yet (fresh profile or a
    // newly registered app) in their current display order. Without this the
    // first drag on an empty order file would only record the dragged key and
    // the remaining icons would keep their registration order around it.
    for key in visible_keys.iter().chain(hidden_keys.iter()) {
        if !order.iter().any(|existing| existing == key) {
            order.push(key.clone());
        }
    }
    order.retain(|existing| existing != key);
    let insert_position = if insert_at > 0 {
        target
            .get(insert_at - 1)
            .and_then(|previous| order.iter().position(|existing| existing == previous))
            .map(|index| index + 1)
    } else if let Some(next) = target.get(insert_at + 1) {
        order.iter().position(|existing| existing == next)
    } else {
        None
    };
    match insert_position {
        Some(position) => order.insert(position, key.to_string()),
        None => order.push(key.to_string()),
    }
    *order != before
}

/// Stable preference key for a tray icon. GUID registrations win; otherwise
/// the owning executable file name plus the icon id survives restarts and
/// tooltip updates without picking up a transient window handle.
pub fn tray_icon_key(entry: &win_sysinfo::tray_icons::TrayIconEntry) -> String {
    if let Some(guid) = entry.guid {
        let mut key = String::from("guid:");
        for byte in guid {
            use std::fmt::Write as _;
            let _ = write!(key, "{byte:02x}");
        }
        return key;
    }
    let exe_name = Path::new(&entry.owner_exe)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !exe_name.is_empty() {
        format!("exe:{}|{}", exe_name.to_ascii_lowercase(), entry.id)
    } else {
        format!("hwnd:{:x}|{}", entry.owner_hwnd, entry.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tray_entry(
        owner_hwnd: usize,
        id: u32,
        guid: Option<[u8; 16]>,
        owner_exe: &str,
    ) -> win_sysinfo::tray_icons::TrayIconEntry {
        win_sysinfo::tray_icons::TrayIconEntry {
            owner_hwnd,
            id,
            callback_message: 0,
            tip: String::new(),
            png: None,
            icon_blank: false,
            hidden: false,
            state: 0,
            version: 0,
            guid,
            info_title: String::new(),
            info: String::new(),
            info_flags: 0,
            owner_exe: owner_exe.to_string(),
            attention_at_ms: 0,
        }
    }

    #[test]
    fn tray_snapshot_round_trips_and_strips_tabs_newlines() {
        let entries = vec![
            TrayIconSnapshotEntry {
                key: "exe:wechat.exe|1".into(),
                title: "微信\t通知\n消息".into(),
                owner: "C:\\Program Files\\WeChat\\WeChat.exe".into(),
            },
            TrayIconSnapshotEntry {
                key: "guid:abab".into(),
                title: "OneDrive".into(),
                owner: "C:\\OneDrive.exe".into(),
            },
            TrayIconSnapshotEntry {
                key: "exe:wechat.exe|1".into(),
                title: "duplicate key ignored".into(),
                owner: "".into(),
            },
        ];
        let text = serialize_tray_snapshot(&entries);
        let parsed = parse_tray_snapshot(&text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].key, "exe:wechat.exe|1");
        assert_eq!(parsed[0].title, "微信 通知 消息");
        assert_eq!(parsed[1].key, "guid:abab");
        assert!(parse_tray_snapshot("").is_empty());
    }

    #[test]
    fn tray_visible_file_round_trips_and_ignores_comments() {
        let parsed = parse_tray_visible("# comment\n\nexe:foo.exe|1\n  guid:ab  \n");
        assert_eq!(parsed.len(), 2);
        assert!(parsed.contains("exe:foo.exe|1"));
        assert!(parsed.contains("guid:ab"));
        let text = serialize_tray_visible(&parsed);
        assert_eq!(parse_tray_visible(&text), parsed);
        assert_eq!(serialize_tray_visible(&HashSet::new()), "");
    }

    #[test]
    fn tray_visibility_explicit_overrides_win_over_default_promoted() {
        // Unregistered GUID and non-existent exe never match real NotifyIconSettings,
        // so native lookup yields None -> default overflow (`IsPromoted` unset = hidden).
        let key = "guid:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let entry = tray_entry(
            0x44,
            0,
            Some([
                0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa,
                0xaa, 0xaa,
            ]),
            "C:\\definitely-missing-tray-app.exe",
        );
        assert_eq!(tray_icon_key(&entry), key);
        let empty = HashSet::new();
        assert!(!effective_tray_icon_visible(&entry, &empty, &empty));

        let mut hidden = HashSet::new();
        hidden.insert(key.clone());
        assert!(!effective_tray_icon_visible(&entry, &empty, &hidden));
        // Even when explicit_visible also contains a stale entry, hidden wins.
        let mut visible = HashSet::new();
        visible.insert(key.clone());
        assert!(!effective_tray_icon_visible(&entry, &visible, &hidden));
        // Removing from explicit_hidden restores visibility via explicit_visible.
        hidden.remove(&key);
        assert!(effective_tray_icon_visible(&entry, &visible, &hidden));
    }

    #[test]
    fn tray_icon_key_prefers_guid_then_exe_then_hwnd() {
        let guid_entry = tray_entry(0x10, 3, Some([0xab; 16]), "C:\\a.exe");
        assert_eq!(
            tray_icon_key(&guid_entry),
            "guid:abababababababababababababababab"
        );
        let exe_entry = tray_entry(0x10, 3, None, "C:\\Program Files\\App\\Foo.exe");
        let same_app = tray_entry(0x99, 3, None, "D:\\Other\\foo.exe");
        assert_eq!(tray_icon_key(&exe_entry), "exe:foo.exe|3");
        assert_eq!(tray_icon_key(&exe_entry), tray_icon_key(&same_app));
        let unknown = tray_entry(0x2a, 7, None, "");
        assert_eq!(tray_icon_key(&unknown), "hwnd:2a|7");
    }

    #[test]
    fn tray_order_round_trips_and_dedupes() {
        let parsed = parse_tray_order("# comment\n\nb\na\nb\n  c  \n");
        assert_eq!(
            parsed,
            vec!["b".to_string(), "a".to_string(), "c".to_string()]
        );
        assert_eq!(parse_tray_order(&serialize_tray_order(&parsed)), parsed);
    }

    #[test]
    fn sorts_tray_icons_by_persisted_order_within_each_area() {
        let a = tray_entry(1, 1, None, "C:\\a.exe");
        let b = tray_entry(2, 2, None, "C:\\b.exe");
        let c = tray_entry(3, 3, None, "C:\\c.exe");
        let mut visible = HashSet::new();
        visible.insert(tray_icon_key(&a));
        visible.insert(tray_icon_key(&c));
        let order = vec![tray_icon_key(&c), tray_icon_key(&b), tray_icon_key(&a)];
        let shown = sort_tray_icons_for_area(
            vec![a.clone(), b.clone(), c.clone()],
            &visible,
            &order,
            true,
        );
        let shown_keys: Vec<_> = shown.iter().map(tray_icon_key).collect();
        assert_eq!(shown_keys, vec![tray_icon_key(&c), tray_icon_key(&a)]);
        let b_key = tray_icon_key(&b);
        let hidden = sort_tray_icons_for_area(vec![a, b, c], &visible, &order, false);
        assert_eq!(
            hidden.iter().map(tray_icon_key).collect::<Vec<_>>(),
            vec![b_key]
        );
    }

    #[test]
    fn internal_shell_tray_entries_never_reach_taskbar_or_overflow() {
        let mut start = tray_entry(
            10,
            1,
            None,
            "C:\\Users\\demo\\AppData\\Local\\Programs\\WinShell-RS\\win-start.exe",
        );
        start.tip = "win-start 开始菜单".to_string();
        let mut real = tray_entry(
            20,
            2,
            None,
            "C:\\Program Files\\Tencent\\WeChat\\WeChat.exe",
        );
        real.tip = "微信".to_string();
        let visible = HashSet::new();
        let hidden =
            sort_tray_icons_for_area(vec![start.clone(), real.clone()], &visible, &[], false);
        assert_eq!(hidden, vec![real.clone()]);
        let mut visible_pinned = HashSet::new();
        visible_pinned.insert(tray_icon_key(&start));
        visible_pinned.insert(tray_icon_key(&real));
        let shown = sort_tray_icons_for_area(vec![start, real.clone()], &visible_pinned, &[], true);
        assert_eq!(shown, vec![real]);
    }

    #[test]
    fn drag_reorder_moves_within_area_and_across_areas_keeps_absent_keys() {
        let visible = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let hidden = vec!["x".to_string(), "y".to_string()];
        let mut order = vec![
            "a".to_string(),
            "offline".to_string(),
            "b".to_string(),
            "c".to_string(),
            "x".to_string(),
            "y".to_string(),
        ];
        // Move visible a to final index 2 -> b, c, a; unrelated key stays.
        assert!(apply_tray_drag_reorder(
            &mut order, &visible, &hidden, "a", true, 2
        ));
        assert!(order.contains(&"offline".to_string()));
        let visible_rank: Vec<_> = order
            .iter()
            .filter(|key| visible.contains(key))
            .cloned()
            .collect();
        assert_eq!(visible_rank, vec!["b", "c", "a"]);
        assert!(!apply_tray_drag_reorder(
            &mut order, &visible, &hidden, "a", true, 2
        ));

        // Move b into overflow at index 1: hidden becomes x, b, y.
        let latest_visible = vec!["c".to_string(), "a".to_string()];
        assert!(apply_tray_drag_reorder(
            &mut order,
            &latest_visible,
            &hidden,
            "b",
            false,
            1
        ));
        let hidden_rank: Vec<_> = order
            .iter()
            .filter(|key| hidden.contains(key) || key.as_str() == "b")
            .cloned()
            .collect();
        assert_eq!(hidden_rank, vec!["x", "b", "y"]);
        assert!(order.contains(&"offline".to_string()));
    }

    #[test]
    fn drag_reorder_materializes_empty_order_before_first_move() {
        let visible = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        let hidden = vec!["x".to_string()];
        let mut order = Vec::new();
        assert!(apply_tray_drag_reorder(
            &mut order, &visible, &hidden, "a", true, 2
        ));
        assert_eq!(order, vec!["b", "c", "a", "x"]);
        let mut order = Vec::new();
        assert!(apply_tray_drag_reorder(
            &mut order, &visible, &hidden, "b", false, 0
        ));
        let hidden_rank: Vec<_> = order
            .iter()
            .filter(|key| key.as_str() == "b" || key.as_str() == "x")
            .cloned()
            .collect();
        assert_eq!(hidden_rank, vec!["b", "x"]);
    }

    #[test]
    fn overflow_height_grows_with_rows() {
        assert_eq!(tray_overflow_height(0), tray_overflow_height(1));
        assert_eq!(tray_overflow_height(1), 74.0);
        assert_eq!(tray_overflow_height(2), 114.0);
        assert_eq!(tray_overflow_height(3), 154.0);
        assert_eq!(tray_overflow_width(1), 74.0);
        assert_eq!(tray_overflow_width(3), 154.0);
        assert_eq!(tray_overflow_width(5), 234.0);
        assert_eq!(tray_overflow_width(9), 234.0);
        assert_eq!(tray_overflow_columns(0), 1);
        assert_eq!(tray_overflow_columns(3), 3);
        assert_eq!(tray_overflow_columns(9), 5);
        assert_eq!(tray_overflow_rows(0), 1);
        assert_eq!(tray_overflow_rows(5), 1);
        assert_eq!(tray_overflow_rows(6), 2);
    }

    #[test]
    fn overflow_placement_uses_taskbar_client_rect_and_centers_on_anchor() {
        let taskbar = TaskbarClientGeometry {
            left: 0,
            top: 1032,
            width: 1920,
            height: 48,
        };
        let frame = OverflowFrameMetrics {
            frame_w: 6,
            frame_h: 3,
            left_offset: 3,
            top_offset: 1,
        };
        let one_row = place_tray_overflow(taskbar, 1, 1712, 0, DockEdge::Bottom, 48.0, frame);
        assert_eq!(one_row.client_w, 74);
        assert_eq!(one_row.client_h, 74);
        assert_eq!(one_row.outer_w, 80);
        assert_eq!(one_row.outer_h, 77);
        assert_eq!(one_row.x, 1672);
        assert_eq!(one_row.y, 957);
        // Client area is centred on 1712 and sits flush against taskbar top 1032.
        assert_eq!(one_row.x + frame.left_offset + one_row.client_w / 2, 1712);
        assert_eq!(one_row.y + frame.top_offset + one_row.client_h, 1032);

        let two_rows = place_tray_overflow(taskbar, 9, 1712, 0, DockEdge::Bottom, 48.0, frame);
        assert_eq!(two_rows.client_w, 234);
        assert_eq!(two_rows.client_h, 114);
        assert_eq!(two_rows.y, 917);
        assert_eq!(two_rows.y + frame.top_offset + two_rows.client_h, 1032);

        let compact_three = place_tray_overflow(taskbar, 3, 1712, 0, DockEdge::Bottom, 48.0, frame);
        assert_eq!(compact_three.client_w, 154);
        assert_eq!(compact_three.client_h, 74);

        let fallback = place_tray_overflow(taskbar, 1, 0, 0, DockEdge::Bottom, 48.0, frame);
        assert_eq!(fallback.x + frame.left_offset + fallback.client_w, 1908);
        assert_eq!(fallback.x + frame.left_offset, 1834);
    }

    #[test]
    fn overflow_placement_handles_top_dock_and_150_percent_dpi() {
        let top_bar = TaskbarClientGeometry {
            left: 0,
            top: 0,
            width: 1920,
            height: 48,
        };
        let frame = OverflowFrameMetrics {
            frame_w: 6,
            frame_h: 3,
            left_offset: 3,
            top_offset: 1,
        };
        let top = place_tray_overflow(top_bar, 1, 960, 0, DockEdge::Top, 48.0, frame);
        assert_eq!(top.y, 47);
        assert_eq!(top.y + frame.top_offset, 48);

        let hidpi_bar = TaskbarClientGeometry {
            left: 0,
            top: 1548,
            width: 2880,
            height: 72,
        };
        let hidpi_frame = OverflowFrameMetrics {
            frame_w: 9,
            frame_h: 6,
            left_offset: 4,
            top_offset: 3,
        };
        let hidpi = place_tray_overflow(hidpi_bar, 5, 1200, 0, DockEdge::Bottom, 48.0, hidpi_frame);
        assert_eq!(hidpi.client_w, 351);
        assert_eq!(hidpi.client_h, 111);
        assert_eq!(hidpi.x + hidpi_frame.left_offset + hidpi.client_w / 2, 1200);
        assert_eq!(hidpi.y + hidpi_frame.top_offset + hidpi.client_h, 1548);
    }

    #[test]
    fn overflow_placement_handles_vertical_taskbar_docks() {
        let frame = OverflowFrameMetrics {
            frame_w: 6,
            frame_h: 3,
            left_offset: 3,
            top_offset: 1,
        };
        let left_bar = TaskbarClientGeometry {
            left: 0,
            top: 0,
            width: 48,
            height: 1080,
        };
        let left = place_tray_overflow(left_bar, 6, 0, 900, DockEdge::Left, 48.0, frame);
        assert_eq!(left.client_w, 234);
        assert_eq!(left.client_h, 114);
        assert_eq!(left.x + frame.left_offset, 48);
        assert_eq!(left.y + frame.top_offset + left.client_h / 2, 900);
        let left_fallback = place_tray_overflow(left_bar, 1, 0, 0, DockEdge::Left, 48.0, frame);
        assert_eq!(
            left_fallback.y + frame.top_offset + left_fallback.client_h,
            1068
        );
        let right_bar = TaskbarClientGeometry {
            left: 1872,
            top: 0,
            width: 48,
            height: 1080,
        };
        let right = place_tray_overflow(right_bar, 1, 0, 1100, DockEdge::Right, 48.0, frame);
        assert_eq!(right.x + frame.left_offset + right.client_w, 1872);
        assert_eq!(right.y + frame.top_offset + right.client_h, 1068);
    }

    #[test]
    fn strips_shortcut_and_url_extensions_for_display() {
        assert_eq!(display_name("Notepad.lnk"), "Notepad");
        assert_eq!(display_name("Docs.LNK"), "Docs");
        assert_eq!(display_name("Home.url"), "Home");
        assert_eq!(display_name("readme.txt"), "readme.txt");
        assert_eq!(display_name(".lnk"), ".lnk");
    }

    #[test]
    fn desktop_content_rect_reserves_taskbar_strip() {
        let screen = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let full = screen;
        let bottom = desktop_content_rect(screen, full, DockEdge::Bottom, 48);
        assert_eq!(
            bottom,
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1032
            }
        );
        let top = desktop_content_rect(screen, full, DockEdge::Top, 48);
        assert_eq!(
            top,
            ScreenRect {
                left: 0,
                top: 48,
                right: 1920,
                bottom: 1080
            }
        );
        // If the system work area already excludes a bottom explorer taskbar,
        // keep it as-is instead of doubly shrinking.
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let bottom2 = desktop_content_rect(screen, work, DockEdge::Bottom, 48);
        assert_eq!(bottom2, work);
        // AppBar reservation of a top taskbar shrinks work.top to 48.
        let work_top = ScreenRect {
            left: 0,
            top: 48,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(
            desktop_content_rect(screen, work_top, DockEdge::Top, 48),
            work_top
        );
    }

    #[test]
    fn dpi_helpers_convert_logical_and_physical_geometry() {
        assert_eq!(dpi_scale(96), 1.0);
        assert!((dpi_scale(144) - 1.5).abs() < 1e-6);
        assert!((dpi_scale(120) - 1.25).abs() < 1e-6);
        assert!((dpi_scale(192) - 2.0).abs() < 1e-6);
        assert_eq!(dpi_scale(0), 1.0);
        assert_eq!(to_logical(1920, 2.0), 960);
        assert_eq!(to_physical(48.0, 2.0), 96);
        assert_eq!(to_logical(1920, 1.0), 1920);
        assert_eq!(to_logical(1920, 1.5), 1280);
        assert_eq!(to_logical(1440, 1.25), 1152);
        assert_eq!(to_physical(48.0, 1.5), 72);
        assert_eq!(to_physical(48.0, 1.25), 60);

        let screen = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let work = screen;
        let (logical_screen, content) =
            desktop_logical_geometry(DockEdge::Bottom, screen, work, 48.0, 1.5);
        assert_eq!(
            logical_screen,
            ScreenRect {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720
            }
        );
        assert_eq!(
            content,
            ScreenRect {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 672
            }
        );

        // 200% scale on a 3840x2160 panel yields a 1920x1080 logical desktop
        // with a 96 px physical (48 DIP) taskbar.
        let hi = ScreenRect {
            left: 0,
            top: 0,
            right: 3840,
            bottom: 2160,
        };
        let (logical_hi, content_hi) =
            desktop_logical_geometry(DockEdge::Bottom, hi, hi, 48.0, 2.0);
        assert_eq!(
            logical_hi,
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080
            }
        );
        assert_eq!(
            content_hi,
            ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1032
            }
        );

        // Secondary monitor at x=1920 on the same 150% scale: GPUI logical
        // origin is physical / 1.5 = 1280.
        let secondary = ScreenRect {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let local = local_logical_rect(secondary, secondary, 1.5);
        assert_eq!(
            local,
            ScreenRect {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720
            }
        );
        let content_local = local_logical_rect(
            ScreenRect {
                left: 1920,
                top: 0,
                right: 3840,
                bottom: 1008,
            },
            secondary,
            1.5,
        );
        assert_eq!(content_local.bottom, 672);
    }

    #[test]
    fn merge_window_order_keeps_previous_order_and_appends_new() {
        use win_sysinfo::shell_windows::ShellWindow;
        let make = |hwnd: isize, minimized: bool| ShellWindow {
            hwnd,
            pid: 1,
            title: format!("w{hwnd}"),
            class_name: "Notepad".to_string(),
            minimized,
            foreground: false,
            exe_path: None,
            monitor: win_sysinfo::shell_windows::ScreenRect::default(),
        };
        let previous = vec![make(1, false), make(2, false)];
        // Z-order flipped (2 is now above 1) and a new window 3 appeared.
        let latest = vec![make(3, false), make(2, true), make(1, false)];
        let merged = merge_window_order(&previous, latest);
        let order: Vec<isize> = merged.iter().map(|w| w.hwnd).collect();
        assert_eq!(order, vec![1, 2, 3]);
        assert!(merged[1].minimized);
    }

    #[test]
    fn merges_fixture_desktop_dirs_and_deduplicates() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "win-shell-host-desktop-{}-{unique}",
            std::process::id()
        ));
        let public = root.join("public");
        let user = root.join("user");
        fs::create_dir_all(&public).unwrap();
        fs::create_dir_all(&user).unwrap();
        fs::write(public.join("shared.txt"), "public").unwrap();
        fs::write(user.join("shared.txt"), "user").unwrap();
        fs::write(user.join("notes.txt"), "notes").unwrap();
        fs::create_dir_all(user.join("项目")).unwrap();

        let entries = load_entries_from(&[public, user]);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names.len(), 3);
        assert!(names.contains(&"shared.txt"));
        assert!(names.contains(&"notes.txt"));
        assert!(names.contains(&"项目"));
        // First directory wins for duplicate names.
        let shared = entries.iter().find(|e| e.name == "shared.txt").unwrap();
        assert!(shared.path.starts_with(root.join("public")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_entries_use_explorer_natural_order() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "win-shell-host-desktop-natural-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("file10.txt"), "10").unwrap();
        fs::write(dir.join("file2.txt"), "2").unwrap();
        fs::write(dir.join("file1.txt"), "1").unwrap();

        let entries = load_entries_from(std::slice::from_ref(&dir));
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["file1.txt", "file2.txt", "file10.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn desktop_layout_roundtrip_and_rename() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "win-shell-layout-{}-{unique}.tsv",
            std::process::id()
        ));
        let mut layout = DesktopLayout::default();
        layout.set("notes.txt", (2, 3));
        layout.set("folder", (0, 1));
        layout.rename("notes.txt", "renamed.txt");
        layout.remove("folder");
        save_layout_to(&path, &layout).unwrap();
        assert_eq!(layout.len(), 1);
        let loaded = load_layout_from(&path);
        assert_eq!(loaded.position("renamed.txt"), Some((2, 3)));
        assert_eq!(loaded.position("notes.txt"), None);
        assert_eq!(loaded.position("folder"), None);
        // Malformed lines and out-of-range columns are ignored.
        let bad = path.with_extension("bad.tsv");
        fs::write(&bad, "9,9\tok.txt\nbadline\n999,0\toff.txt\n1,2\t\n").unwrap();
        let parsed = load_layout_from(&bad);
        assert_eq!(parsed.position("ok.txt"), Some((9, 9)));
        assert_eq!(parsed.len(), 1);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&bad);
    }

    #[test]
    fn nearest_free_cell_and_point_mapping_work() {
        let mut occupied = HashSet::new();
        occupied.insert((0, 0));
        assert_eq!(nearest_free_cell((0, 0), &occupied, 5), (0, 1));
        assert_eq!(nearest_free_cell((3, 2), &occupied, 5), (3, 2));
        occupied.insert((1, 0));
        let cell = nearest_free_cell((0, 0), &occupied, 5);
        assert_ne!(cell, (0, 0));
        assert_ne!(cell, (1, 0));
        // Origin 12, cell 84x92, gap 4 -> step 88x96.
        assert_eq!(
            cell_at_point(
                12.0 + 88.0 * 2.0 + 10.0,
                12.0 + 96.0 + 10.0,
                12.0,
                12.0,
                84.0,
                92.0,
                4.0,
                5
            ),
            (2, 1)
        );
        assert_eq!(
            cell_at_point(-500.0, 5000.0, 12.0, 12.0, 84.0, 92.0, 4.0, 5),
            (0, 4)
        );
    }

    #[test]
    fn virtual_desktop_entries_default_to_this_pc_and_recycle_bin() {
        let entries = virtual_desktop_entries_with(|_| None);
        let paths: Vec<String> = entries
            .iter()
            .map(|entry| entry.path.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            paths,
            vec![
                format!("::{CLSID_THIS_PC}"),
                format!("::{CLSID_RECYCLE_BIN}"),
            ]
        );
        assert_eq!(
            virtual_desktop_kind(&entries[0].path),
            Some(VirtualDesktopKind::ThisPc)
        );
        assert_eq!(
            virtual_desktop_kind(&entries[1].path),
            Some(VirtualDesktopKind::RecycleBin)
        );
    }

    #[test]
    fn virtual_desktop_entries_honor_hide_desktop_icons_policy() {
        let lookup = |clsid: &str| match clsid {
            CLSID_THIS_PC => Some(1),
            CLSID_RECYCLE_BIN => Some(0),
            CLSID_CONTROL_PANEL => Some(0),
            CLSID_NETWORK => Some(1),
            _ => None,
        };
        let entries = virtual_desktop_entries_with(lookup);
        let paths: Vec<String> = entries
            .iter()
            .map(|entry| entry.path.to_string_lossy().to_string())
            .collect();
        assert_eq!(
            paths,
            vec![
                format!("::{CLSID_RECYCLE_BIN}"),
                format!("::{CLSID_CONTROL_PANEL}"),
            ]
        );
    }

    #[test]
    fn virtual_desktop_kind_only_matches_namespace_paths() {
        assert_eq!(
            virtual_desktop_kind(Path::new(r"C:\Users\me\Desktop")),
            None
        );
        assert!(is_virtual_desktop_path(Path::new(
            "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
        )));
        assert_eq!(
            virtual_desktop_kind(Path::new("::{5399E694-6CE5-4D6C-8FCE-1D8870FDCBA0}")),
            Some(VirtualDesktopKind::Other)
        );
    }

    #[test]
    fn rects_intersection_and_folder_names() {
        assert!(rects_intersect(
            0.0, 0.0, 84.0, 92.0, 50.0, 50.0, 20.0, 20.0
        ));
        assert!(!rects_intersect(
            0.0, 0.0, 84.0, 92.0, 200.0, 200.0, 30.0, 30.0
        ));
        assert_eq!(new_folder_name(&[]), "新建文件夹");
        let existing = vec!["新建文件夹".to_string(), "新建文件夹 (2)".to_string()];
        assert_eq!(new_folder_name(&existing), "新建文件夹 (3)");
    }
}
