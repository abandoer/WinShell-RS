#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Rust File Explorer (P2 skeleton).
//!
//! Layout baseline: Windows 11 26H2 File Explorer — tab/title area, command bar,
//! navigation buttons + breadcrumb address bar + search box, left navigation pane
//! (Quick Access + This PC drives), details view with sortable columns, status bar.
//!
//! Material: Mica Alt (`BackdropMode::MicaAlt`) when available, automatic solid fallback
//! via `winui-core` diagnostics (same policy as the Task Manager).
//!
//! P2 skeleton scope: browsing local folders, history (back/forward/up), breadcrumb
//! navigation, sorting, filtering, hidden-item toggle. File operations (copy/move/
//! delete/rename/context menu/tabs/thumbnails/MFT search) land in later P2 milestones.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::AnimationExt as _;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    Disableable as _, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use win_fs::{
    DragOutcome, DriveInfo, ERR_CANCELLED, FsEntry, RecycleProgress, SortKey,
    assign_recycle_unique_names, breadcrumb, clear_file_clipboard, clipboard_has_files,
    copy_entry_to, copy_entry_with_progress, create_bitmap_image, create_folder, create_shortcut,
    create_text_document, create_zip_folder, cursor_position, default_folder,
    delete_path_permanently, delete_recycle_entries_permanently, delete_to_recycle_bin,
    describe_error, empty_recycle_bin_with_progress, existing_conflicts, format_size,
    format_timestamp, gallery_entries, is_recycle_payload, left_button_down, libraries,
    list_directory, list_recycle_bin, list_recycle_bin_with_progress, load_quick_pins,
    load_view_prefs_ext, logical_drives, measure_paths, move_entry, move_entry_with_progress,
    network_locations, onedrive_folder, quick_access, read_file_clipboard, recent_files,
    rename_entry, restore_recycle_entries_with_progress, restore_recycle_entry, save_quick_pins,
    save_view_prefs_ext, search_recursive_parallel, sort_entries, start_file_drag_ole,
    write_file_clipboard,
};
use winui_core::{
    BackdropMode, ShellPalette, ShellTheme, SurfaceMode, ThemeVariant, svg_icon, themed_rgb,
    themed_rgba,
};

mod open_with_picker;

const FOLDER_ICON: u32 = 0xe8b339;
const FILE_ICON: u32 = 0x9aa0a6;
const DRIVE_ICON: u32 = 0x8ab4f8;
const OK_GREEN: u32 = 0x7fd89a;

const IC_HOME: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10.5 12 3l9 7.5"/><path d="M5 9.5V21h14V9.5"/><path d="M9.5 21v-6h5v6"/></svg>"#;
const IC_GALLERY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/></svg>"#;
const IC_FOLDER_FILLED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor" stroke="none"><path d="M2 6.5A2.5 2.5 0 0 1 4.5 4h4.2a2 2 0 0 1 1.6.8l1.1 1.45c.3.4.77.63 1.26.63h6.84A2.5 2.5 0 0 1 22 9.38V17.5a2.5 2.5 0 0 1-2.5 2.5h-15A2.5 2.5 0 0 1 2 17.5Z"/></svg>"#;
const IC_STATUS_DETAILS_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><rect x="2" y="2" width="20" height="20" rx="3"/></svg>"#;
const IC_STATUS_DETAILS_LINES: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"><path d="M5.5 7h13M5.5 10h13M5.5 13h13M5.5 16h13"/></svg>"#;
const IC_STATUS_ICONS_OUTER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="2.6" y="3.2" width="18.8" height="17.6" rx="2.6"/></svg>"#;
const IC_STATUS_ICONS_INNER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><rect x="6" y="6.6" width="12" height="10.8" rx="1"/></svg>"#;
const IC_DELETE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></svg>"#;
const IC_FOLDER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>"#;
#[allow(dead_code)]
const IC_DRIVE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><line x1="22" x2="2" y1="12" y2="12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/><line x1="6" x2="6.01" y1="16" y2="16"/><line x1="10" x2="10.01" y1="16" y2="16"/></svg>"#;
const IC_PC: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/></svg>"#;
const IC_NETWORK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="16" y="16" width="6" height="6" rx="1"/><rect x="2" y="16" width="6" height="6" rx="1"/><rect x="9" y="2" width="6" height="6" rx="1"/><path d="M5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3"/><path d="M12 12V8"/></svg>"#;
const IC_RECYCLE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M10 11v6"/><path d="M14 11v6"/></svg>"#;
const IC_CHEVRON_DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#;
const IC_CHEVRON_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"#;
const IC_CHECK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12.5 4.5 4.5L19 7"/></svg>"#;
const IC_RESTORE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><rect x="8" y="4" width="12" height="12" rx="1"/><path d="M16 16v3a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1h3"/></svg>"#;
#[allow(dead_code)]
const IC_SEARCH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"#;

/// Picks the highest Windows icon font installed on this machine.
///
/// Windows 11 ships `Segoe Fluent Icons` (`SegoeIcons.ttf`); Windows 10 and
/// Windows Server 2022 only have `Segoe MDL2 Assets` (`segmdl2.ttf`).
/// GPUI does not synthesize missing Private Use Area glyphs from a fallback
/// font, so requesting Fluent on Win10 renders tofu boxes / stray letters.
/// The glyphs used by Explorer chrome share legacy MDL2 codepoints, so
/// switching the family is sufficient.
fn select_icon_font_for_fonts_dir(fonts_dir: &std::path::Path) -> &'static str {
    if fonts_dir.join("SegoeIcons.ttf").is_file() {
        "Segoe Fluent Icons"
    } else {
        "Segoe MDL2 Assets"
    }
}

fn icon_font_family() -> &'static str {
    static FAMILY: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FAMILY.get_or_init(|| {
        let fonts = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
            .join("Fonts");
        select_icon_font_for_fonts_dir(&fonts)
    })
}

/// Renders a Windows shell icon-font glyph (navigation, command and
/// window-control chrome). Uses `Segoe Fluent Icons` on Windows 11 and falls
/// back to `Segoe MDL2 Assets` on Windows 10 / Server.
fn fluent_icon(ch: char, size: f32, color: u32) -> AnyElement {
    div()
        .flex_none()
        .font_family(icon_font_family())
        .text_size(px(size))
        .line_height(px(size))
        .text_color(rgb(color))
        .child(ch.to_string())
        .into_any_element()
}

/// Renders two monochrome SVG layers on top of each other so Explorer's
/// two-tone command icons (neutral base + accent detail) keep both colours:
/// GPUI's `Icon` tints a whole SVG with `text_color`, so a single asset cannot
/// carry two paints.
fn layered_svg_icon(
    base: &'static str,
    accent: &'static str,
    size: f32,
    base_color: u32,
    accent_color: u32,
) -> AnyElement {
    div()
        .relative()
        .w(px(size))
        .h(px(size))
        .flex_none()
        .child(
            div()
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .child(svg_icon(base, size, base_color)),
        )
        .child(div().absolute().left(px(0.)).top(px(0.)).child(svg_icon(
            accent,
            size,
            accent_color,
        )))
        .into_any_element()
}

const IC_NEW_CMD_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><circle cx="12" cy="12" r="10.1"/></svg>"#;
const IC_NEW_CMD_PLUS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"><path d="M12 7.9v8.2M7.9 12h8.2"/></svg>"#;
/// Custom command-bar glyphs matching Explorer's 26H2 paint bounds more
/// closely than the nearest Fluent glyph (vertical rhythm / dot spacing).
const IC_CMD_VIEW_LINES: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M2 6.4h20M2 10.6h20M2 14.8h20M2 19h20"/></svg>"#;
const IC_CMD_MORE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="currentColor"><circle cx="3.2" cy="12" r="2.25"/><circle cx="12" cy="12" r="2.25"/><circle cx="20.8" cy="12" r="2.25"/></svg>"#;
/// Two-tone Explorer command-bar icon layers (neutral base + accent detail).
const IC_CMD_SORT_UP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M6.5 19.6V4.4M1.9 9 6.5 4.4 11.1 9"/></svg>"#;
const IC_CMD_SORT_DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M17.5 4.4v15.2M12.9 15 17.5 19.6 22.1 15"/></svg>"#;
const IC_CMD_CUT_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3.8 16.8 15.6M19 3.8 7.2 15.6"/></svg>"#;
const IC_CMD_CUT_ACCENT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"><circle cx="6.1" cy="18" r="3.2"/><circle cx="17.9" cy="18" r="3.2"/></svg>"#;
const IC_CMD_COPY_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><rect x="3.5" y="6.5" width="10.5" height="13" rx="1.8"/></svg>"#;
const IC_CMD_COPY_ACCENT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><rect x="10" y="3.5" width="10.5" height="13" rx="1.8"/></svg>"#;
const IC_CMD_PASTE_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><rect x="3.5" y="5" width="11" height="15" rx="1.8"/><rect x="8.8" y="2.8" width="5.2" height="3.4" rx="1.2"/></svg>"#;
const IC_CMD_PASTE_ACCENT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><rect x="9.5" y="8.5" width="10" height="12.5" rx="1.6"/></svg>"#;
const IC_CMD_RENAME_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="6" width="11" height="12" rx="1.8"/><path d="M5.2 15.6 7.8 8.8l2.6 6.8M6.1 13.6h3.4"/></svg>"#;
const IC_CMD_RENAME_ACCENT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M16.3 2.6v18.8M14.2 2.6h4.2M14.2 21.4h4.2"/></svg>"#;
const IC_CMD_SHARE_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M11.5 5H5.4A1.6 1.6 0 0 0 3.8 6.6v11.6A1.6 1.6 0 0 0 5.4 19.8h11.6a1.6 1.6 0 0 0 1.6-1.6V13"/></svg>"#;
const IC_CMD_SHARE_ACCENT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12.6 12.2c2-4 5.2-5.2 8.1-5.2M16.8 3.1 21 7l-4.2 3.8"/></svg>"#;
const IC_CMD_DELETE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 6.5h16M9.2 6.5V4.4A1.3 1.3 0 0 1 10.5 3.1h3A1.3 1.3 0 0 1 14.8 4.4v2.1"/><path d="M5.8 6.5 7 19.1a1.6 1.6 0 0 0 1.6 1.4h6.8a1.6 1.6 0 0 0 1.6-1.4l1.2-12.6"/><path d="M10.2 10v6.8M13.8 10v6.8"/></svg>"#;
const IC_CMD_DETAILS_BASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"><rect x="2.8" y="4.5" width="10.4" height="15" rx="1.9"/></svg>"#;
const IC_CMD_DETAILS_ACCENT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round" stroke-linecap="round"><rect x="14.8" y="4.5" width="6.4" height="15" rx="1.3"/><path d="M16.8 11h2.4M16.8 13.5h2.4M16.8 16h2.4"/></svg>"#;

/// Pending inline operation shown directly in the file list (Windows Explorer
/// renames and new folders in place instead of using a top action bar).
#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingOp {
    None,
    Rename(PathBuf),
}

/// Modal confirmation request (Windows-style delete / recycle dialogs).
#[derive(Clone, Debug, PartialEq, Eq)]
enum DeletePrompt {
    /// Move items in a normal folder to the Recycle Bin.
    Recycle(Vec<PathBuf>),
    /// Permanently delete selected items inside a normal folder (Shift+Delete).
    PermanentFiles(Vec<PathBuf>),
    /// Permanently delete selected items currently inside the Recycle Bin.
    PermanentRecycle(Vec<PathBuf>),
    /// Empty the whole Recycle Bin.
    EmptyRecycleBin,
}

/// Chooses the correct confirmation for a delete request. `permanent` is set
/// by Shift+Delete (keyboard), Shift-click on Delete (command bar / in-app
/// menu), or Shift held while picking Delete from the native Shell menu.
/// Inside the Recycle Bin deleting is always permanent; other special views
/// do not support deleting.
fn delete_prompt_for(
    paths: Vec<PathBuf>,
    permanent: bool,
    special: Option<SpecialView>,
) -> Option<DeletePrompt> {
    if paths.is_empty() {
        return None;
    }
    match special {
        Some(SpecialView::RecycleBin) => Some(DeletePrompt::PermanentRecycle(paths)),
        None if permanent => Some(DeletePrompt::PermanentFiles(paths)),
        None => Some(DeletePrompt::Recycle(paths)),
        Some(_) => None,
    }
}

/// In-app clipboard fallback (mirrors the system CF_HDROP clipboard).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipMode {
    Copy,
    Cut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContextMenuKind {
    Item,
    Empty,
    Header,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    Open,
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    RestoreRecycle,
    EmptyRecycleBin,
    NewFolder,
    NewTextDocument,
    Refresh,
    ToggleHidden,
    Properties,
    ShellMore,
    AutoFitColumns,
    ResetColumns,
    SortBy(SortKey),
    SortDirection(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColumnToggle {
    Origin,
    Modified,
    Type,
    Size,
}

#[derive(Clone, Copy, Debug)]
struct ContextMenuState {
    kind: ContextMenuKind,
    position: Point<Pixels>,
}

fn sort_key_label(key: SortKey) -> &'static str {
    match key {
        SortKey::Name => win_locale::tr("名称"),
        SortKey::Modified => win_locale::tr("修改日期"),
        SortKey::Type => win_locale::tr("类型"),
        SortKey::Size => win_locale::tr("大小"),
    }
}

/// Native Shell context menu request for the default right-click behavior.
#[derive(Clone, Debug, PartialEq, Eq)]
enum NativeContextMenuRequest {
    Items(Vec<PathBuf>),
    FolderBackground(PathBuf),
}

fn native_context_menu_request_for(
    kind: ContextMenuKind,
    special: Option<SpecialView>,
    selected: &[PathBuf],
    folder: &Path,
) -> Option<NativeContextMenuRequest> {
    match kind {
        ContextMenuKind::Header => None,
        ContextMenuKind::Item => {
            if special == Some(SpecialView::RecycleBin) || selected.is_empty() {
                return None;
            }
            Some(NativeContextMenuRequest::Items(selected.to_vec()))
        }
        ContextMenuKind::Empty => {
            if special.is_some() {
                return None;
            }
            Some(NativeContextMenuRequest::FolderBackground(
                folder.to_path_buf(),
            ))
        }
    }
}

/// After a native Shell item menu closes, find selected paths that were moved
/// to the Recycle Bin so the host can push them onto its undo stack. Native
/// `IContextMenu` deletes are handled inside the temporary Shell menu host and
/// never reach `delete_paths_to_recycle`, so without this the background
/// "撤消 删除" / Ctrl+Z action would have nothing to undo.
fn detect_native_deleted_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let missing: Vec<PathBuf> = paths
        .iter()
        .filter(|path| !path.exists())
        .cloned()
        .collect();
    if missing.is_empty() {
        return Vec::new();
    }
    for attempt in 0..15 {
        let entries = list_recycle_bin();
        let deleted: Vec<PathBuf> = missing
            .iter()
            .filter(|path| {
                entries
                    .iter()
                    .any(|entry| entry.origin.as_ref() == Some(*path))
            })
            .cloned()
            .collect();
        if !deleted.is_empty() || attempt == 14 {
            return deleted;
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    Vec::new()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolbarMenuKind {
    New,
    Sort,
    View,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewMode {
    Icons,
    List,
    Details,
    Tiles,
    Content,
}

fn estimate_text_width(text: &str, font_px: f32) -> f32 {
    text.chars()
        .map(|ch| {
            if (ch as u32) >= 0x2E80 {
                font_px
            } else if ch.is_ascii_uppercase() || ch == 'W' || ch == 'M' {
                font_px * 0.66
            } else {
                font_px * 0.55
            }
        })
        .sum()
}

impl ViewMode {
    fn key(self) -> &'static str {
        match self {
            ViewMode::Icons => "icons",
            ViewMode::List => "list",
            ViewMode::Details => "details",
            ViewMode::Tiles => "tiles",
            ViewMode::Content => "content",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "icons" => ViewMode::Icons,
            "list" => ViewMode::List,
            "tiles" => ViewMode::Tiles,
            "content" => ViewMode::Content,
            _ => ViewMode::Details,
        }
    }

    fn is_grid(self) -> bool {
        matches!(self, ViewMode::Icons | ViewMode::Tiles)
    }
}

#[derive(Clone, Copy, Debug)]
struct ToolbarMenuState {
    kind: ToolbarMenuKind,
}

/// One reversible Explorer action kept on the Ctrl+Z undo stack.
#[derive(Clone, Debug)]
enum UndoOp {
    Rename { from: PathBuf, to: PathBuf },
    Created { path: PathBuf, is_dir: bool },
    Moved { pairs: Vec<(PathBuf, PathBuf)> },
    Copied { pairs: Vec<(PathBuf, PathBuf)> },
    Deleted { paths: Vec<PathBuf> },
    Unsupported { label: &'static str },
}

impl UndoOp {
    fn label(&self) -> &'static str {
        match self {
            UndoOp::Rename { .. } => win_locale::tr("重命名"),
            UndoOp::Created { .. } => win_locale::tr("新建"),
            UndoOp::Moved { .. } => win_locale::tr("移动"),
            UndoOp::Copied { .. } => win_locale::tr("复制"),
            UndoOp::Deleted { .. } => win_locale::tr("删除"),
            UndoOp::Unsupported { label } => label,
        }
    }
}

#[derive(Clone, Debug)]
struct MarqueeState {
    start: Point<Pixels>,
    current: Point<Pixels>,
    /// Selection that existed before this drag (kept for Ctrl+drag additive selection).
    base: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
struct DragState {
    /// Row where the left button went down.
    source: PathBuf,
    /// Paths being dragged (selection snapshot once the drag threshold is passed).
    paths: Vec<PathBuf>,
    start: Point<Pixels>,
    current: Point<Pixels>,
    active: bool,
    copy: bool,
}

const DRAG_THRESHOLD: f32 = 6.0;

const ROW_HEIGHT: f32 = 28.0;
const NAME_COL_WIDTH: f32 = 250.0;
const ORIGIN_COL_WIDTH: f32 = 210.0;
/// Ctrl+wheel zoom levels (0.85x .. 1.5x), default index 2 = 1.0x.
const ZOOM_FACTORS: [f32; 6] = [0.85, 0.92, 1.0, 1.15, 1.3, 1.5];
const GRID_PAD: f32 = 16.0;
const GRID_GAP: f32 = 6.0;
const LIST_COL_WIDTH: f32 = 230.0;
const LIST_PAD: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListHitLayout {
    Grid,
    List,
    Details,
    Content,
}

/// Pure geometry for mapping a pointer position onto a visible file entry.
/// Kept separate from GPUI state so blank-area/marquee boundaries are testable.
#[derive(Clone, Copy, Debug)]
struct ListHitTest {
    layout: ListHitLayout,
    bounds_x: f32,
    bounds_y: f32,
    bounds_w: f32,
    bounds_h: f32,
    scroll_x: f32,
    scroll_y: f32,
    count: usize,
    row_height: f32,
    grid_cell_w: f32,
    grid_cell_h: f32,
    grid_cols: usize,
    list_col_width: f32,
    list_rows_per_col: usize,
    list_pad: f32,
    /// Left padding + content columns width for Details rows.
    details_width: f32,
}

impl ListHitTest {
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        if self.count == 0
            || x < self.bounds_x
            || x >= self.bounds_x + self.bounds_w
            || y < self.bounds_y
            || y >= self.bounds_y + self.bounds_h
        {
            return None;
        }
        // Row/cell positions are relative to the scrollable content, while the
        // pointer remains in viewport coordinates.
        let content_x = x - self.bounds_x - self.scroll_x;
        let content_y = y - self.bounds_y - self.scroll_y;
        match self.layout {
            ListHitLayout::Grid => {
                let stride_x = self.grid_cell_w + GRID_GAP;
                let stride_y = self.grid_cell_h + GRID_GAP;
                let local_x = content_x - GRID_PAD;
                let local_y = content_y - GRID_PAD;
                if local_x < 0.0 || local_y < 0.0 {
                    return None;
                }
                let col = (local_x / stride_x).floor() as usize;
                let row = (local_y / stride_y).floor() as usize;
                if col >= self.grid_cols.max(1) {
                    return None;
                }
                if local_x - col as f32 * stride_x > self.grid_cell_w
                    || local_y - row as f32 * stride_y > self.grid_cell_h
                {
                    return None;
                }
                let index = row * self.grid_cols.max(1) + col;
                (index < self.count).then_some(index)
            }
            ListHitLayout::List => {
                let local_x = content_x - self.list_pad;
                let local_y = content_y - self.list_pad;
                if local_x < 0.0 || local_y < 0.0 || self.list_col_width <= 0.0 {
                    return None;
                }
                let col = (local_x / self.list_col_width).floor() as usize;
                let row = (local_y / self.row_height).floor() as usize;
                if row >= self.list_rows_per_col.max(1) {
                    return None;
                }
                let index = col * self.list_rows_per_col.max(1) + row;
                (index < self.count).then_some(index)
            }
            ListHitLayout::Details => {
                if content_y < 0.0 {
                    return None;
                }
                let index = (content_y / self.row_height).floor() as usize;
                if index >= self.count {
                    return None;
                }
                // The row box spans the viewport width so the highlight is
                // full-width, but only the columns themselves select/drag the
                // item; the blank strip on the right is marquee background.
                if x > self.bounds_x + self.details_width {
                    return None;
                }
                Some(index)
            }
            ListHitLayout::Content => {
                if content_y < 0.0 {
                    return None;
                }
                let index = (content_y / self.row_height).floor() as usize;
                (index < self.count).then_some(index)
            }
        }
    }
}

/// Tab width is computed deterministically so drag-to-tab hit testing can reuse
/// the same layout arithmetic without recording paint bounds.
fn tab_width(title: &str) -> f32 {
    (170.0 + title.chars().count() as f32 * 10.0).clamp(240.0, 280.0)
}

fn path_string_id(path: &Path) -> usize {
    // FNV-1a over the UTF-8 lossy path for a stable GPUI ElementId.
    let text = path.to_string_lossy();
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash as usize
}

fn valid_drop_target(target: &Path, dragging: &[PathBuf]) -> bool {
    !dragging
        .iter()
        .any(|source| target == source.as_path() || target.starts_with(source))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeColumn {
    Modified,
    Type,
    Size,
}

#[derive(Clone, Debug)]
struct TabDragState {
    id: u64,
    start: Point<Pixels>,
    active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// OneDrive / Libraries remain supported as deferred special views for callers
// that navigate to them programmatically, but Explorer 26H2 no longer shows
// them in the default navigation pane.
#[allow(dead_code)]
enum SpecialView {
    Home,
    Gallery,
    ThisPc,
    RecycleBin,
    Network,
    OneDrive,
    Libraries,
}

impl SpecialView {
    fn title(self) -> &'static str {
        match self {
            SpecialView::Home => win_locale::t("主文件夹", "Home"),
            SpecialView::Gallery => win_locale::t("图库", "Gallery"),
            SpecialView::ThisPc => win_locale::t("此电脑", "This PC"),
            SpecialView::RecycleBin => win_locale::t("回收站", "Recycle Bin"),
            SpecialView::Network => win_locale::t("网络", "Network"),
            SpecialView::OneDrive => "OneDrive",
            SpecialView::Libraries => win_locale::t("库", "Libraries"),
        }
    }

    fn empty_message(self) -> &'static str {
        match self {
            SpecialView::Home => win_locale::t("最近没有可显示的文件", "No recent files to show"),
            SpecialView::Gallery => win_locale::t("图库中还没有图片", "No pictures in Gallery yet"),
            SpecialView::ThisPc => {
                win_locale::t("没有可显示的文件夹或驱动器", "No folders or drives to show")
            }
            SpecialView::RecycleBin => win_locale::t("回收站为空", "Recycle Bin is empty"),
            SpecialView::Network => win_locale::t(
                "未发现网络位置（没有映射的网络驱动器）",
                "No network locations found (no mapped network drives)",
            ),
            SpecialView::OneDrive => win_locale::t(
                "此设备未配置 OneDrive",
                "OneDrive is not configured on this device",
            ),
            SpecialView::Libraries => {
                win_locale::t("没有可用的库文件夹", "No library folders available")
            }
        }
    }
}

struct SearchShared {
    root: PathBuf,
    finished: bool,
    results: Vec<FsEntry>,
    scanned: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileOpKind {
    Copy,
    Move,
}

impl FileOpKind {
    fn verb(self) -> &'static str {
        match self {
            FileOpKind::Copy => win_locale::tr("复制"),
            FileOpKind::Move => win_locale::tr("移动"),
        }
    }
}

/// Shared progress written by the background worker thread and polled by the UI.
struct OpShared {
    bytes_total: u64,
    bytes_done: u64,
    items_total: usize,
    items_done: usize,
    current: String,
    finished: bool,
    cancelled: bool,
    results: Vec<PathBuf>,
    source_results: Vec<PathBuf>,
    errors: Vec<u32>,
}

struct BackgroundOp {
    kind: FileOpKind,
    dest: PathBuf,
    overwrite: bool,
    /// When set (internal drag), select this destination folder row after the op.
    select_target: Option<PathBuf>,
    /// Whether a successful move should clear the system clipboard (cut + paste).
    clear_clipboard: bool,
    shared: Arc<Mutex<OpShared>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecycleOpKind {
    Empty,
    Delete,
    Restore,
}

impl RecycleOpKind {
    fn dialog_title(self) -> &'static str {
        match self {
            RecycleOpKind::Empty => win_locale::tr("清空回收站"),
            RecycleOpKind::Delete => win_locale::tr("永久删除项目"),
            RecycleOpKind::Restore => win_locale::tr("还原项目"),
        }
    }

    fn working_label(self) -> &'static str {
        match self {
            RecycleOpKind::Empty => win_locale::tr("正在清空回收站…"),
            RecycleOpKind::Delete => win_locale::tr("正在永久删除项目…"),
            RecycleOpKind::Restore => win_locale::tr("正在还原项目…"),
        }
    }

    fn scanning_label(self) -> &'static str {
        match self {
            RecycleOpKind::Empty => win_locale::tr("正在扫描回收站项目…"),
            RecycleOpKind::Delete => win_locale::tr("正在准备删除…"),
            RecycleOpKind::Restore => win_locale::tr("正在准备还原…"),
        }
    }
}

/// Background Recycle Bin operation (empty / permanent delete / restore).
/// Workers update `RecycleProgress` atomics; the UI polls every 80 ms so large
/// selections never block the UI thread or trigger Windows "not responding".
struct RecycleOp {
    kind: RecycleOpKind,
    progress: Arc<RecycleProgress>,
    started: Instant,
    single_name: Option<String>,
}

/// Modal "replace or skip" dialog shown before an operation hits existing names.
struct ConflictDialog {
    kind: FileOpKind,
    sources: Vec<PathBuf>,
    dest: PathBuf,
    conflicts: Vec<PathBuf>,
    cut_clipboard: bool,
    select_target: Option<PathBuf>,
}

/// Per-tab browsing state (Win11 26H2 Explorer opens each tab with its own
/// history, selection, error state and search filter).
/// Navigation history item: regular filesystem path or a specialized view.
#[derive(Clone, Debug, PartialEq, Eq)]
enum HistoryEntry {
    Path(PathBuf),
    Special(SpecialView),
}

impl HistoryEntry {
    fn label(&self) -> String {
        match self {
            HistoryEntry::Path(path) => path.display().to_string(),
            HistoryEntry::Special(view) => view.title().to_string(),
        }
    }
}

struct TabState {
    id: u64,
    path: PathBuf,
    entries: Vec<FsEntry>,
    /// Selected paths in selection order (deduplicated).
    selected: Vec<PathBuf>,
    /// Anchor/focused item used for Shift-range selection and F2 rename.
    anchor: Option<PathBuf>,
    history: Vec<HistoryEntry>,
    history_index: usize,
    error: Option<u32>,
    filter: String,
    special: Option<SpecialView>,
}

impl TabState {
    fn build(
        id: u64,
        path: PathBuf,
        show_hidden: bool,
        sort_key: SortKey,
        sort_ascending: bool,
    ) -> Self {
        let (mut entries, error) = match list_directory(&path, show_hidden) {
            Ok(entries) => (entries, None),
            Err(code) => (Vec::new(), Some(code)),
        };
        sort_entries(&mut entries, sort_key, sort_ascending);
        Self {
            id,
            history: vec![HistoryEntry::Path(path.clone())],
            path,
            entries,
            selected: Vec::new(),
            anchor: None,
            history_index: 0,
            error,
            filter: String::new(),
            special: None,
        }
    }

    fn title(&self) -> String {
        if let Some(view) = self.special {
            return view.title().to_string();
        }
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

fn is_thumbnail_candidate(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "jpe"
            | "gif"
            | "bmp"
            | "webp"
            | "tif"
            | "tiff"
            | "ico"
            | "mp4"
            | "m4v"
            | "mkv"
            | "mov"
            | "avi"
            | "wmv"
            | "webm"
            | "mp3"
            | "flac"
            | "wav"
            | "pdf"
    )
}

type SpecialOpResult = Arc<Mutex<(bool, Vec<FsEntry>)>>;

struct FileExplorerApp {
    palette: ShellPalette,
    tabs: Vec<TabState>,
    active: usize,
    next_tab_id: u64,
    sort_key: SortKey,
    sort_ascending: bool,
    /// Background View submenu toggles ("自动排列图标" / "将图标与网格对齐"),
    /// persisted with the view/zoom preferences.
    auto_arrange: bool,
    align_to_grid: bool,
    show_hidden: bool,
    show_extensions: bool,
    details_open: bool,
    view_mode: ViewMode,
    /// Index into `ZOOM_FACTORS`; changed by Ctrl + mouse wheel.
    zoom_index: i32,
    zoom_at: Option<Instant>,
    /// Scroll containers for marquee/drop hit-testing under scroll.
    list_scroll: UniformListScrollHandle,
    grid_scroll: ScrollHandle,
    /// Last seen directory mtime for lightweight auto-refresh.
    watch_stamp: Option<(PathBuf, SystemTime)>,
    toolbar_menu: Option<ToolbarMenuState>,
    undo_stack: Vec<UndoOp>,
    redo_stack: Vec<UndoOp>,
    /// Set right after Ctrl+Shift+N / 新建文本文档 creates an item so the
    /// subsequent inline rename turns into a single reversible "Created" undo.
    pending_created: Option<PathBuf>,
    type_ahead: String,
    type_ahead_at: Option<Instant>,
    search: Entity<InputState>,
    search_placeholder: String,
    this_pc_icon_cache: RefCell<HashMap<PathBuf, Option<Arc<Image>>>>,
    /// Shell namespace icons (Home / Gallery / This PC / Network) extracted at
    /// 32px so the 16px sidebar renders the authentic Windows 11 icons.
    special_icon_cache: RefCell<HashMap<String, Option<Arc<Image>>>>,
    action_input: Entity<InputState>,
    address_input: Entity<InputState>,
    address_editing: bool,
    history_open: bool,
    address_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    icon_cache: RefCell<HashMap<PathBuf, Option<Arc<Image>>>>,
    /// Extension/directory keyed icon cache for Recycle Bin entries, so 79k
    /// duplicate-named deleted files share a handful of shell icons instead of
    /// extracting and retaining one image per path.
    recycle_icon_cache: RefCell<HashMap<String, Option<Arc<Image>>>>,
    gallery_cache: RefCell<HashMap<PathBuf, Option<Arc<Image>>>>,
    /// Incremented on navigation/page change so the content transition animation restarts.
    view_gen: u64,
    pending: PendingOp,
    operation: Option<BackgroundOp>,
    recycle_op: Option<RecycleOp>,
    conflict: Option<ConflictDialog>,
    delete_prompt: Option<DeletePrompt>,
    action_message: Option<(String, bool)>,
    recycle_loading_message: Option<String>,
    clipboard: Option<(ClipMode, Vec<PathBuf>)>,
    quick: Vec<(&'static str, PathBuf)>,
    pinned: Vec<PathBuf>,
    libs: Vec<(&'static str, PathBuf)>,
    this_pc_expanded: bool,
    network_expanded: bool,
    linux_expanded: bool,
    /// Registered WSL distribution names; Linux nav row is shown only when non-empty.
    linux_distros: Vec<String>,
    nav_show_home: bool,
    nav_show_gallery: bool,
    this_pc_drives_collapsed: bool,
    drives: Vec<DriveInfo>,
    expanded_drives: HashSet<char>,
    expanded_nav_dirs: HashSet<PathBuf>,
    nav_children_cache: RefCell<HashMap<PathBuf, Vec<PathBuf>>>,
    searching: bool,
    search_op: Option<(Arc<AtomicBool>, Arc<Mutex<SearchShared>>)>,
    special_loading: bool,
    special_gen: u64,
    special_op: Option<(SpecialView, u64, SpecialOpResult)>,
    special_progress: Option<Arc<RecycleProgress>>,
    recycle_cache: Option<Vec<FsEntry>>,
    last_click: Option<(PathBuf, Instant)>,
    context_menu: Option<ContextMenuState>,
    marquee: Option<MarqueeState>,
    drag: Option<DragState>,
    drag_watchdog: bool,
    tab_drag: Option<TabDragState>,
    /// Widths of Modified / Type / Size columns (Name grows to fill).
    col_widths: [f32; 3],
    /// Column chooser visibility (Name is always visible).
    show_col_origin: bool,
    show_col_modified: bool,
    show_col_type: bool,
    show_col_size: bool,
    col_resize: Option<(ResizeColumn, f32, f32)>,
    /// `Some(None)` = pending window close, `Some(Some(index))` = pending tab close.
    close_confirm: Option<Option<usize>>,
    suppress_click_until: Option<Instant>,
    list_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Screen-space bounds of sidebar rows, used as drop targets for dragging.
    nav_bounds: Rc<RefCell<HashMap<PathBuf, Bounds<Pixels>>>>,
    focus_handle: FocusHandle,
    _search_sub: Subscription,
    _action_sub: Subscription,
    _address_sub: Subscription,
}

/// Display label for a navigation tree path. UNC roots such as
/// `\\wsl.localhost\Ubuntu-24.04` have no `file_name()` on Windows (they are
/// the root of a network share); show the share/distro name instead of the
/// whole path.
fn nav_path_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| {
            let text = path.display().to_string();
            text.trim_end_matches(['\\', '/'])
                .rsplit(['\\', '/'])
                .next()
                .filter(|part| !part.is_empty())
                .unwrap_or(&text)
                .to_string()
        })
}

/// WSL entries (`\\wsl$\<distro>` on Windows 10, `\\wsl.localhost\<distro>`
/// on Windows 11) use the Tux icon from `wsl.exe`. Windows 10/Server builds
/// may not register the Linux shell namespace CLSID used for the status icon,
/// which previously produced a blank generic page icon in the navigation pane.
fn is_wsl_unc_path(path: &Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    let text = text.trim_start_matches(['\\', '/']);
    let mut parts = text.split(['\\', '/']);
    let Some(host) = parts.next() else {
        return false;
    };
    let host_ok = host.eq_ignore_ascii_case("wsl$") || host.eq_ignore_ascii_case("wsl.localhost");
    host_ok && parts.next().is_some_and(|part| !part.is_empty())
}

/// Path to the Windows `wsl.exe` launcher used as the source of the Linux
/// penguin icon. Respects non-C: Windows installations via `SystemRoot`.
fn wsl_executable_path() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join("wsl.exe")
}

/// OS build used for optional Explorer navigation rows. Verification can
/// override it via `WIN_SHELL_FILES_NAV_BUILD` to exercise Windows 10 layout
/// on a Windows 11 host without touching the live OS.
fn nav_os_build() -> u32 {
    if let Ok(raw) = std::env::var("WIN_SHELL_FILES_NAV_BUILD")
        && let Ok(build) = raw.trim().parse::<u32>()
    {
        return build;
    }
    win_sysinfo::windows_build_number()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OptionalNavVisibility {
    home: bool,
    gallery: bool,
    linux: bool,
}

/// Explorer navigation pane entries that depend on the OS build or installed
/// optional components. Windows 10 has neither Home nor Gallery; Gallery
/// arrived with Windows 11 22621+. Linux is shown only with a registered WSL
/// distribution; otherwise the namespace renders as an empty/white row.
fn optional_nav_visibility(build: u32, wsl_distros: &[String]) -> OptionalNavVisibility {
    let windows_11 = build == 0 || build >= 22000;
    OptionalNavVisibility {
        home: windows_11,
        gallery: build == 0 || build >= 22621,
        linux: !wsl_distros.is_empty(),
    }
}

impl FileExplorerApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        palette: ShellPalette,
        mut initial_paths: Vec<PathBuf>,
        initial_special: Option<SpecialView>,
    ) -> Self {
        let quick = quick_access();
        let pinned = load_quick_pins();
        let libs = libraries();
        let drives = logical_drives();
        let linux_distros = win_sysinfo::wsl_registered_distributions();
        let nav_visibility = optional_nav_visibility(nav_os_build(), &linux_distros);
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(win_locale::t(
                "在当前文件夹中搜索",
                "Search in current folder",
            ))
        });
        let search_sub = cx.subscribe(&search, |this, input, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                let value = input.read(cx).value().to_string();
                let empty = value.trim().is_empty();
                if let Some(tab) = this.tabs.get_mut(this.active) {
                    tab.filter = value;
                }
                if empty && this.searching {
                    this.cancel_search();
                    this.reload(cx);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                this.start_recursive_search(cx);
            }
            _ => {}
        });
        let default_this_pc = initial_paths.is_empty() && initial_special.is_none();
        let initial_special = initial_special.or(default_this_pc.then_some(SpecialView::ThisPc));
        if initial_paths.is_empty() {
            // Placeholder path; the tab is switched to `initial_special` below.
            initial_paths.push(default_folder());
        }
        let tabs: Vec<TabState> = initial_paths
            .into_iter()
            .enumerate()
            .map(|(index, path)| {
                TabState::build(index as u64 + 1, path, false, SortKey::Name, true)
            })
            .collect();
        let next_tab_id = tabs.len() as u64 + 1;
        let active = tabs.len() - 1;
        let action_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(win_locale::tr("输入名称")));
        let action_sub = cx.subscribe_in(
            &action_input,
            window,
            |this, _input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.submit_action(window, cx);
                }
                InputEvent::Blur => {
                    if matches!(this.pending, PendingOp::Rename(_)) {
                        this.submit_action(window, cx);
                    }
                }
                _ => {}
            },
        );
        let address_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(win_locale::tr("输入路径")));
        let address_sub = cx.subscribe_in(
            &address_input,
            window,
            |this, _input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.commit_address(window, cx),
                InputEvent::Blur if this.address_editing => {
                    this.address_editing = false;
                    cx.notify();
                }
                _ => {}
            },
        );
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let (saved_view_mode, saved_zoom, saved_auto_arrange, saved_align_to_grid) =
            load_view_prefs_ext();
        let mut app = Self {
            palette,
            tabs,
            active,
            next_tab_id,
            sort_key: SortKey::Name,
            sort_ascending: true,
            auto_arrange: saved_auto_arrange,
            align_to_grid: saved_align_to_grid,
            show_hidden: false,
            show_extensions: true,
            details_open: false,
            view_mode: ViewMode::from_key(&saved_view_mode),
            zoom_index: saved_zoom.clamp(0, (ZOOM_FACTORS.len() - 1) as i32),
            zoom_at: None,
            list_scroll: UniformListScrollHandle::new(),
            grid_scroll: ScrollHandle::new(),
            watch_stamp: None,
            toolbar_menu: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pending_created: None,
            type_ahead: String::new(),
            type_ahead_at: None,
            search,
            search_placeholder: win_locale::t("在当前文件夹中搜索", "Search in current folder")
                .to_string(),
            this_pc_icon_cache: RefCell::new(HashMap::new()),
            special_icon_cache: RefCell::new(HashMap::new()),
            action_input,
            address_input,
            address_editing: false,
            history_open: false,
            address_bounds: Rc::new(Cell::new(None)),
            icon_cache: RefCell::new(HashMap::new()),
            recycle_icon_cache: RefCell::new(HashMap::new()),
            gallery_cache: RefCell::new(HashMap::new()),
            view_gen: 0,
            pending: PendingOp::None,
            operation: None,
            recycle_op: None,
            conflict: None,
            delete_prompt: None,
            action_message: None,
            recycle_loading_message: None,
            clipboard: None,
            quick,
            pinned,
            libs,
            this_pc_expanded: false,
            network_expanded: false,
            linux_expanded: false,
            linux_distros,
            nav_show_home: nav_visibility.home,
            nav_show_gallery: nav_visibility.gallery,
            this_pc_drives_collapsed: false,
            drives,
            expanded_drives: HashSet::new(),
            expanded_nav_dirs: HashSet::new(),
            nav_children_cache: RefCell::new(HashMap::new()),
            searching: false,
            search_op: None,
            special_loading: false,
            special_gen: 0,
            special_op: None,
            special_progress: None,
            recycle_cache: None,
            last_click: None,
            context_menu: None,
            marquee: None,
            drag: None,
            drag_watchdog: false,
            tab_drag: None,
            col_widths: [132.0, 108.0, 68.0],
            show_col_origin: true,
            show_col_modified: true,
            show_col_type: true,
            show_col_size: true,
            col_resize: None,
            close_confirm: None,
            suppress_click_until: None,
            list_bounds: Rc::new(Cell::new(None)),
            nav_bounds: Rc::new(RefCell::new(HashMap::new())),
            focus_handle,
            _search_sub: search_sub,
            _action_sub: action_sub,
            _address_sub: address_sub,
        };
        if let Some(special) = initial_special {
            let tab = &mut app.tabs[app.active];
            tab.history = vec![HistoryEntry::Special(special)];
            tab.history_index = 0;
            app.open_special_internal(special, false, window, cx);
        } else {
            let path = app.active_path();
            app.watch_stamp = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()
                .map(|stamp| (path.clone(), stamp));
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
                if this
                    .update(cx, |app, cx| app.check_auto_refresh(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        app
    }

    /// Lightweight directory watch: polls the active folder's mtime and
    /// refreshes the listing when Explorer-external changes add/remove/rename
    /// items. Skipped while a modal, rename, drag or search is in progress.
    fn check_auto_refresh(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get(self.active) else {
            return true;
        };
        let path = tab.path.clone();
        if tab.special.is_some()
            || self.searching
            || self.operation.is_some()
            || self.conflict.is_some()
            || self.delete_prompt.is_some()
            || self.close_confirm.is_some()
            || self.pending != PendingOp::None
            || self.address_editing
            || self.marquee.is_some()
            || self.drag.is_some()
            || self.tab_drag.is_some()
        {
            return true;
        }
        let Ok(stamp) = std::fs::metadata(&path).and_then(|meta| meta.modified()) else {
            return true;
        };
        let changed = match &self.watch_stamp {
            Some((watched, old)) if watched == &path => *old != stamp,
            _ => false,
        };
        self.watch_stamp = Some((path.clone(), stamp));
        if !changed {
            return true;
        }
        let show_hidden = self.show_hidden;
        let key = self.sort_key;
        let ascending = self.sort_ascending;
        if let Ok(mut entries) = list_directory(&path, show_hidden) {
            sort_entries(&mut entries, key, ascending);
            let existing: HashSet<PathBuf> =
                entries.iter().map(|entry| entry.path.clone()).collect();
            let tab = &mut self.tabs[self.active];
            tab.selected.retain(|selected| existing.contains(selected));
            if tab
                .anchor
                .as_ref()
                .is_some_and(|anchor| !existing.contains(anchor))
            {
                tab.anchor = tab.selected.last().cloned();
            }
            tab.entries = entries;
            tab.error = None;
            cx.notify();
        }
        true
    }

    fn active_path(&self) -> PathBuf {
        self.tabs[self.active].path.clone()
    }

    fn sync_search_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.tabs[self.active].filter.clone();
        self.search
            .update(cx, |input, cx| input.set_value(filter, window, cx));
    }

    // -----------------------------------------------------------------------
    // Editable address bar + history dropdown
    // -----------------------------------------------------------------------

    fn resolve_address_input(&self, raw: &str) -> PathBuf {
        let expanded = expand_env_vars(raw);
        let path = PathBuf::from(expanded.trim());
        let joined = if path.is_absolute() {
            path
        } else {
            self.active_path().join(path)
        };
        normalize_lexical(&joined)
    }

    fn begin_address_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.active_path().display().to_string();
        self.address_editing = true;
        self.history_open = false;
        self.context_menu = None;
        self.address_input.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.select_all(window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn cancel_address_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.address_editing = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn commit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.address_input.read(cx).value().trim().to_string();
        if raw.is_empty() {
            self.cancel_address_edit(window, cx);
            return;
        }
        let cleaned = raw.trim_matches('"').trim();
        let target = self.resolve_address_input(cleaned);
        if target.is_dir() {
            self.address_editing = false;
            self.history_open = false;
            self.navigate_to(target, true, cx);
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else if target.is_file() {
            self.address_editing = false;
            self.history_open = false;
            if let Err(code) = win_sysinfo::open_path(&target) {
                self.action_message = Some((
                    win_locale::tr_format!(
                        "无法打开“{}”：{}",
                        target.display(),
                        describe_error(code)
                    ),
                    false,
                ));
            }
            window.focus(&self.focus_handle, cx);
            cx.notify();
        } else {
            self.action_message = Some((
                win_locale::tr_format!("找不到路径“{}”", target.display()),
                false,
            ));
            cx.notify();
        }
    }

    fn open_history_entry(
        &mut self,
        target: HistoryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.tabs[self.active]
            .history
            .iter()
            .rposition(|entry| entry == &target);
        self.history_open = false;
        self.address_editing = false;
        if let Some(index) = index {
            self.tabs[self.active].history_index = index;
            self.navigate_history_entry(target, window, cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn history_menu_bounds(&self) -> Option<Bounds<Pixels>> {
        if !self.history_open {
            return None;
        }
        let bounds = self.address_bounds.get()?;
        let count = self.tabs[self.active]
            .history
            .iter()
            .rev()
            .take(12)
            .count()
            .max(1);
        let height = 34.0 + count as f32 * 28.0 + 8.0;
        Some(Bounds {
            origin: point(
                bounds.origin.x,
                bounds.origin.y + bounds.size.height + px(4.),
            ),
            size: size(bounds.size.width, px(height)),
        })
    }

    fn icon_for(&self, path: &Path, is_dir: bool) -> Option<Arc<Image>> {
        if let Some(cached) = self.icon_cache.borrow().get(path) {
            return cached.clone();
        }
        let png = if !is_dir && is_thumbnail_candidate(path) {
            win_fs::extract_thumbnail_png(path, 32)
                .or_else(|_| win_fs::extract_icon_png(path, false, 32))
        } else {
            win_fs::extract_icon_png(path, is_dir, 32)
        };
        let image = png
            .ok()
            .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        self.icon_cache
            .borrow_mut()
            .insert(path.to_path_buf(), image.clone());
        image
    }

    fn icon_for_this_pc(&self, path: &Path) -> Option<Arc<Image>> {
        if let Some(cached) = self.this_pc_icon_cache.borrow().get(path) {
            return cached.clone();
        }
        let image = win_fs::extract_icon_png(path, true, 48)
            .ok()
            .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        self.this_pc_icon_cache
            .borrow_mut()
            .insert(path.to_path_buf(), image.clone());
        image
    }

    fn special_icon_for(&self, parsing: &'static str) -> Option<Arc<Image>> {
        let recycle_empty =
            (parsing == "shell:RecycleBinFolder").then(win_fs::recycle_bin_is_empty);
        let cache_key = match recycle_empty {
            Some(empty) => format!("{parsing}|empty={empty}"),
            None => parsing.to_string(),
        };
        if let Some(cached) = self.special_icon_cache.borrow().get(&cache_key) {
            return cached.clone();
        }
        let png = match recycle_empty {
            Some(empty) => win_fs::recycle_bin_icon_png(empty, 32)
                .or_else(|_| win_fs::extract_parsing_name_icon_png(parsing, 32)),
            None => win_fs::extract_parsing_name_icon_png(parsing, 32),
        };
        let image = png
            .ok()
            .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        self.special_icon_cache
            .borrow_mut()
            .insert(cache_key, image.clone());
        image
    }

    /// Linux penguin icon shared by the WSL root row and its distribution
    /// children. Prefer `wsl.exe`'s own icon because Windows 10/Server 2022
    /// may not register the Linux shell namespace CLSID; fall back to the
    /// namespace icon only when the executable is unavailable.
    fn wsl_icon(&self) -> Option<Arc<Image>> {
        let exe = wsl_executable_path();
        if exe.is_file() {
            self.icon_for(&exe, false)
        } else {
            self.special_icon_for("shell:::{B2B4A4D1-2754-4140-A2EB-9A76D9D7CDC6}")
        }
    }

    /// Formats drive capacities the way Explorer's This PC tiles do: three
    /// significant digits, truncated rather than rounded (`44.2 GB`, `298 GB`).
    fn format_capacity_short(bytes: u64) -> String {
        const KB: f64 = 1024.0;
        const MB: f64 = KB * 1024.0;
        const GB: f64 = MB * 1024.0;
        const TB: f64 = GB * 1024.0;
        let value = bytes as f64;
        let (scaled, unit) = if value >= TB {
            (value / TB, "TB")
        } else if value >= GB {
            (value / GB, "GB")
        } else if value >= MB {
            (value / MB, "MB")
        } else if value >= KB {
            (value / KB, "KB")
        } else {
            return win_locale::tr_format!("{} 字节", bytes);
        };
        let text = if scaled >= 100.0 {
            format!("{}", scaled.floor())
        } else if scaled >= 10.0 {
            format!("{:.1}", (scaled * 10.0).floor() / 10.0)
        } else {
            format!("{:.2}", (scaled * 100.0).floor() / 100.0)
        };
        format!("{text} {unit}")
    }

    /// Recycle Bin entries often repeat the same extension tens of thousands
    /// of times. Cache their shell icon by type/directory instead of by the
    /// `$R...` payload path so scrolling/selecting large bins stays cheap and
    /// does not accumulate one decoded image per entry. Executables/links keep
    /// per-path icons because each can carry its own artwork.
    fn icon_for_entry(&self, entry: &FsEntry) -> Option<Arc<Image>> {
        if entry.origin.is_some() {
            let ext = if entry.is_dir {
                String::new()
            } else {
                entry
                    .path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase()
            };
            let path_specific = !entry.is_dir
                && matches!(
                    ext.as_str(),
                    "exe" | "lnk" | "msi" | "ico" | "cur" | "cpl" | "scr" | "url"
                );
            if !path_specific {
                let key = if entry.is_dir {
                    "dir".to_string()
                } else {
                    format!("ext:{ext}")
                };
                if let Some(cached) = self.recycle_icon_cache.borrow().get(&key) {
                    return cached.clone();
                }
                let image = win_fs::extract_icon_png(&entry.path, entry.is_dir, 32)
                    .ok()
                    .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
                self.recycle_icon_cache
                    .borrow_mut()
                    .insert(key, image.clone());
                return image;
            }
        }
        self.icon_for(&entry.path, entry.is_dir)
    }

    fn gallery_thumb(&self, path: &Path) -> Option<Arc<Image>> {
        if let Some(cached) = self.gallery_cache.borrow().get(path) {
            return cached.clone();
        }
        let png = win_fs::extract_thumbnail_png(path, 128)
            .or_else(|_| win_fs::extract_icon_png(path, false, 128));
        let image = png
            .ok()
            .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)));
        self.gallery_cache
            .borrow_mut()
            .insert(path.to_path_buf(), image.clone());
        image
    }

    fn open_home_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = TabState::build(
            id,
            default_folder(),
            self.show_hidden,
            self.sort_key,
            self.sort_ascending,
        );
        tab.history = vec![HistoryEntry::Special(SpecialView::ThisPc)];
        tab.history_index = 0;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.view_gen = self.view_gen.wrapping_add(1);
        self.last_click = None;
        self.open_special_internal(SpecialView::ThisPc, false, window, cx);
    }

    fn activate_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() || index == self.active {
            return;
        }
        self.cancel_search();
        self.invalidate_special_load();
        self.active = index;
        self.view_gen = self.view_gen.wrapping_add(1);
        self.last_click = None;
        self.address_editing = false;
        self.history_open = false;
        self.sync_search_input(window, cx);
        cx.notify();
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Keep at least one tab in the skeleton; closing the last tab in Windows
        // closes the window (handled by Ctrl+W / window close).
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return;
        }
        if self.operation.is_some() && self.close_confirm.is_none() {
            self.close_confirm = Some(Some(index));
            cx.notify();
            return;
        }
        self.force_close_tab(index, window, cx);
    }

    fn force_close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        self.last_click = None;
        self.address_editing = false;
        self.history_open = false;
        self.sync_search_input(window, cx);
        cx.notify();
    }

    fn cancel_running_operation(&mut self) {
        if let Some(op) = self.operation.take() {
            op.cancel.store(true, Ordering::SeqCst);
        }
        self.conflict = None;
    }

    fn confirm_close_force(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.close_confirm.take() else {
            return;
        };
        match request {
            Some(index) => {
                self.cancel_running_operation();
                self.force_close_tab(index, window, cx);
            }
            None => {
                if let Some(op) = &self.operation {
                    // Cancel first and wait briefly for the worker to delete its
                    // partial temp file before tearing down the window/process.
                    op.cancel.store(true, Ordering::SeqCst);
                    let shared = op.shared.clone();
                    cx.spawn_in(window, async move |weak, cx| {
                        for _ in 0..400 {
                            let finished =
                                shared.lock().map(|state| state.finished).unwrap_or(true);
                            if finished {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(25))
                                .await;
                        }
                        let _ = weak.update_in(cx, |app, window, cx| {
                            app.operation = None;
                            app.conflict = None;
                            window.remove_window();
                            cx.notify();
                        });
                    })
                    .detach();
                } else {
                    window.remove_window();
                }
            }
        }
        cx.notify();
    }

    fn begin_tab_drag(&mut self, id: u64, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.tab_drag = Some(TabDragState {
            id,
            start: position,
            active: false,
        });
        cx.notify();
    }

    fn update_tab_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(state) = self.tab_drag.as_mut() else {
            return;
        };
        if !state.active {
            let dx = (position.x - state.start.x) / px(1.0);
            if dx.abs() < DRAG_THRESHOLD {
                return;
            }
            state.active = true;
            self.suppress_click_until = Some(Instant::now() + Duration::from_millis(300));
        }
        let id = state.id;
        let Some(from) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let Some(to) = self.tab_target_at(position) else {
            return;
        };
        if to == from || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if self.active == from {
            self.active = to;
        } else if from < self.active && to >= self.active {
            self.active -= 1;
        } else if from > self.active && to <= self.active {
            self.active += 1;
        }
        self.last_click = None;
        cx.notify();
    }

    fn apply_sort(&mut self) {
        let key = self.sort_key;
        let ascending = self.sort_ascending;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            sort_entries(&mut tab.entries, key, ascending);
            if tab.special == Some(SpecialView::RecycleBin) {
                assign_recycle_unique_names(&mut tab.entries);
            }
        }
    }

    /// Moves the active tab's Recycle Bin entries into the in-memory cache
    /// without cloning ~80k `FsEntry` values. The cache is consumed (moved
    /// back) the next time Recycle Bin is opened, so switching views or tabs
    /// is instant instead of stalling the UI thread.
    fn stash_recycle_entries(&mut self, tab_index: usize) {
        if self.recycle_cache.is_some() {
            return;
        }
        let entries = {
            let Some(tab) = self.tabs.get_mut(tab_index) else {
                return;
            };
            if tab.special != Some(SpecialView::RecycleBin) {
                return;
            }
            if self.special_loading && tab.entries.is_empty() {
                return;
            }
            std::mem::take(&mut tab.entries)
        };
        self.recycle_cache = Some(entries);
    }

    fn refresh_inactive_tabs(&mut self, cx: &mut Context<Self>) {
        let show_hidden = self.show_hidden;
        let key = self.sort_key;
        let ascending = self.sort_ascending;
        for index in 0..self.tabs.len() {
            if index == self.active {
                continue;
            }
            let tab = &mut self.tabs[index];
            match list_directory(&tab.path, show_hidden) {
                Ok(mut entries) => {
                    sort_entries(&mut entries, key, ascending);
                    let exists = |path: &PathBuf| entries.iter().any(|entry| &entry.path == path);
                    tab.selected.retain(|path| exists(path));
                    if tab.anchor.as_ref().is_some_and(|anchor| !exists(anchor)) {
                        tab.anchor = None;
                    }
                    tab.entries = entries;
                    tab.error = None;
                }
                Err(code) => {
                    tab.entries.clear();
                    tab.selected.clear();
                    tab.anchor = None;
                    tab.error = Some(code);
                }
            }
        }
        cx.notify();
    }

    fn cancel_search(&mut self) {
        if let Some((cancel, shared)) = self.search_op.take() {
            cancel.store(true, Ordering::SeqCst);
            if let Ok(mut state) = shared.lock() {
                state.finished = true;
            }
        }
        self.searching = false;
    }

    fn start_recursive_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        if query.is_empty() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.special.is_some() {
            return;
        }
        let root = tab.path.clone();
        self.cancel_search();
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.filter = query.clone();
            tab.selected.clear();
            tab.anchor = None;
            tab.error = None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(SearchShared {
            root: root.clone(),
            finished: false,
            results: Vec::new(),
            scanned: 0,
        }));
        let cancel_worker = cancel.clone();
        let shared_worker = shared.clone();
        let include_hidden = self.show_hidden;
        std::thread::spawn(move || {
            let (results, scanned) =
                search_recursive_parallel(&root, &query, include_hidden, 500, &cancel_worker);
            if let Ok(mut state) = shared_worker.lock() {
                state.results = results;
                state.scanned = scanned;
                state.finished = true;
            }
        });
        self.searching = true;
        self.search_op = Some((cancel, shared.clone()));
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let finished = shared.lock().map(|state| state.finished).unwrap_or(true);
                if !finished {
                    continue;
                }
                let Some(this) = weak.upgrade() else {
                    break;
                };
                this.update(cx, |app, cx| app.finish_search(&shared, cx));
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn finish_search(&mut self, shared: &Arc<Mutex<SearchShared>>, cx: &mut Context<Self>) {
        if !self
            .search_op
            .as_ref()
            .is_some_and(|(_, current)| Arc::ptr_eq(current, shared))
        {
            return;
        }
        self.search_op = None;
        self.searching = false;
        let (root, results, scanned) = {
            let state = shared.lock().unwrap_or_else(|err| err.into_inner());
            (state.root.clone(), state.results.clone(), state.scanned)
        };
        let mut found = 0usize;
        if let Some(tab) = self.tabs.get_mut(self.active)
            && tab.path == root
            && tab.special.is_none()
        {
            let mut entries = results;
            sort_entries(&mut entries, self.sort_key, self.sort_ascending);
            found = entries.len();
            tab.entries = entries;
            tab.error = None;
            tab.selected.clear();
            tab.anchor = None;
        }
        self.action_message = Some(if found > 0 {
            (
                win_locale::tr_format!(
                    "找到 {} 个项目（含子文件夹 · 并行扫描 {} 项）",
                    found,
                    scanned
                ),
                true,
            )
        } else {
            (
                win_locale::tr_format!("未找到匹配项（扫描 {} 项）", scanned),
                false,
            )
        });
        cx.notify();
    }

    fn build_special_entries(&self, view: SpecialView) -> Vec<FsEntry> {
        let folder_entry = |label: &str, path: PathBuf| FsEntry {
            name: label.to_string(),
            path: path.clone(),
            is_dir: true,
            is_hidden: false,
            is_system: false,
            size: 0,
            modified: std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
            type_label: win_locale::tr("文件夹").to_string(),
            display_name: None,
            origin: None,
        };
        match view {
            SpecialView::Home => recent_files(12),
            SpecialView::Gallery => gallery_entries(240),
            SpecialView::ThisPc => self
                .drives
                .iter()
                .map(|drive| FsEntry {
                    name: drive.display_name.clone(),
                    display_name: None,
                    path: drive.path.clone(),
                    is_dir: true,
                    is_hidden: false,
                    is_system: false,
                    size: drive.total_bytes,
                    modified: None,
                    type_label: drive.kind.to_string(),
                    origin: None,
                })
                .collect(),
            SpecialView::Libraries => self
                .libs
                .iter()
                .map(|(label, path)| folder_entry(label, path.clone()))
                .collect(),
            SpecialView::OneDrive => onedrive_folder()
                .map(|path| vec![folder_entry("OneDrive", path)])
                .unwrap_or_default(),
            SpecialView::RecycleBin | SpecialView::Network => Vec::new(),
        }
    }

    fn load_special_entries_slow(
        view: SpecialView,
        progress: Option<&RecycleProgress>,
    ) -> Vec<FsEntry> {
        match view {
            SpecialView::RecycleBin => match progress {
                Some(progress) => list_recycle_bin_with_progress(progress),
                None => list_recycle_bin(),
            },
            SpecialView::Network => network_locations()
                .into_iter()
                .map(|drive| FsEntry {
                    name: drive.display_name,
                    display_name: None,
                    path: drive.path,
                    is_dir: true,
                    is_hidden: false,
                    is_system: false,
                    size: 0,
                    modified: None,
                    type_label: win_locale::tr("网络驱动器").to_string(),
                    origin: None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn invalidate_special_load(&mut self) {
        self.special_gen = self.special_gen.wrapping_add(1);
        self.special_op = None;
        self.special_loading = false;
        self.special_progress = None;
    }

    fn spawn_special_load(&mut self, view: SpecialView, cx: &mut Context<Self>) {
        self.invalidate_special_load();
        let token = self.special_gen;
        let shared = Arc::new(Mutex::new((false, Vec::new())));
        let progress = (view == SpecialView::RecycleBin).then(|| Arc::new(RecycleProgress::new()));
        let worker_progress = progress.clone();
        let worker = shared.clone();
        std::thread::spawn(move || {
            let entries = Self::load_special_entries_slow(view, worker_progress.as_deref());
            if let Ok(mut state) = worker.lock() {
                state.1 = entries;
                state.0 = true;
            }
        });
        self.special_loading = true;
        self.special_progress = progress;
        self.special_op = Some((view, token, shared.clone()));
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let finished = shared.lock().map(|state| state.0).unwrap_or(true);
                if finished {
                    let Some(this) = weak.upgrade() else {
                        break;
                    };
                    this.update(cx, |app, cx| {
                        app.finish_special_load(view, token, &shared, cx)
                    });
                    break;
                }
                let Some(this) = weak.upgrade() else {
                    break;
                };
                this.update(cx, |app, cx| {
                    app.tick_special_load_progress(view, token, cx)
                });
            }
        })
        .detach();
    }

    fn tick_special_load_progress(
        &mut self,
        view: SpecialView,
        token: u64,
        cx: &mut Context<Self>,
    ) {
        if self.special_gen != token
            || self.special_op.as_ref().map(|(_, g, _)| *g) != Some(token)
            || view != SpecialView::RecycleBin
        {
            return;
        }
        let Some(progress) = self.special_progress.as_ref() else {
            return;
        };
        let done = progress.done.load(Ordering::Relaxed);
        let total = progress.total.load(Ordering::Relaxed);
        let message = if total == 0 {
            win_locale::tr("正在读取回收站…").to_string()
        } else {
            win_locale::tr_format!("正在读取回收站… {done}/{total}")
        };
        let can_update = self.recycle_op.is_none()
            && self.action_message.as_ref().is_none_or(|(message, _)| {
                self.recycle_loading_message.as_deref() == Some(message.as_str())
            });
        if can_update {
            self.recycle_loading_message = Some(message.clone());
            self.action_message = Some((message, true));
        }
        cx.notify();
    }

    fn finish_special_load(
        &mut self,
        view: SpecialView,
        token: u64,
        shared: &Arc<Mutex<(bool, Vec<FsEntry>)>>,
        cx: &mut Context<Self>,
    ) {
        let entries = shared
            .lock()
            .map(|mut state| std::mem::take(&mut state.1))
            .unwrap_or_default();
        if self.special_gen != token || self.special_op.as_ref().map(|(_, g, _)| *g) != Some(token)
        {
            return;
        }
        self.special_op = None;
        self.special_loading = false;
        self.special_progress = None;
        if self.action_message.as_ref().is_some_and(|(message, _)| {
            self.recycle_loading_message.as_deref() == Some(message.as_str())
        }) {
            self.action_message = None;
        }
        self.recycle_loading_message = None;
        if let Some(tab) = self.tabs.get_mut(self.active)
            && tab.special == Some(view)
        {
            // win-fs already ran `assign_recycle_unique_names` after its
            // Modified sort; re-running it here would repeat an 80k-item
            // pass on the UI thread.
            tab.entries = entries;
            tab.error = None;
            tab.selected.clear();
            tab.anchor = None;
        }
        cx.notify();
    }

    fn open_special(&mut self, view: SpecialView, window: &mut Window, cx: &mut Context<Self>) {
        self.open_special_internal(view, true, window, cx);
    }

    fn open_special_internal(
        &mut self,
        view: SpecialView,
        push_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_search();
        self.stash_recycle_entries(self.active);
        self.invalidate_special_load();
        self.pending = PendingOp::None;
        self.delete_prompt = None;
        self.context_menu = None;
        self.marquee = None;
        self.drag = None;
        self.address_editing = false;
        self.history_open = false;
        self.linux_distros = win_sysinfo::wsl_registered_distributions();
        if self.linux_distros.is_empty() {
            self.linux_expanded = false;
        }
        if view == SpecialView::ThisPc {
            self.quick = quick_access();
            self.drives = logical_drives();
            self.nav_children_cache.borrow_mut().clear();
        }
        let (entries, cached_recycle) = if view == SpecialView::RecycleBin {
            match self.recycle_cache.take() {
                Some(entries) => (entries, true),
                None => (Vec::new(), false),
            }
        } else {
            (self.build_special_entries(view), false)
        };
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.special = Some(view);
            tab.entries = entries;
            tab.selected.clear();
            tab.anchor = None;
            tab.error = None;
            tab.filter.clear();
            if push_history {
                let entry = HistoryEntry::Special(view);
                if tab.history.get(tab.history_index) != Some(&entry) {
                    tab.history.truncate(tab.history_index + 1);
                    tab.history.push(entry);
                    tab.history_index = tab.history.len() - 1;
                }
            }
        }
        self.view_gen = self.view_gen.wrapping_add(1);
        if matches!(view, SpecialView::RecycleBin | SpecialView::Network) && !cached_recycle {
            self.spawn_special_load(view, cx);
        }
        self.action_message = None;
        self.last_click = None;
        self.sync_search_input(window, cx);
        cx.notify();
    }

    fn pin_current_folder(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.special.is_some() {
            self.action_message =
                Some((win_locale::tr("只能固定文件系统文件夹").to_string(), false));
            cx.notify();
            return;
        }
        let path = tab.path.clone();
        if self.quick.iter().any(|(_, existing)| *existing == path) || self.pinned.contains(&path) {
            self.action_message =
                Some((win_locale::tr("该文件夹已在快速访问中").to_string(), false));
            cx.notify();
            return;
        }
        self.pinned.push(path);
        self.action_message = Some(match save_quick_pins(&self.pinned) {
            Ok(()) => (win_locale::tr("已固定到快速访问").to_string(), true),
            Err(code) => (
                win_locale::tr_format!("固定失败：{}", describe_error(code)),
                false,
            ),
        });
        cx.notify();
    }

    fn unpin_folder(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.pinned.len() {
            return;
        }
        self.pinned.remove(index);
        self.action_message = Some(match save_quick_pins(&self.pinned) {
            Ok(()) => (win_locale::tr("已取消固定").to_string(), true),
            Err(code) => (
                win_locale::tr_format!("保存固定项失败：{}", describe_error(code)),
                false,
            ),
        });
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.cancel_search();
        if let Some(view) = self.tabs.get(self.active).and_then(|tab| tab.special) {
            if matches!(view, SpecialView::RecycleBin | SpecialView::Network) {
                if view == SpecialView::RecycleBin {
                    self.recycle_cache = None;
                }
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.entries.clear();
                    tab.selected.clear();
                    tab.anchor = None;
                }
                self.spawn_special_load(view, cx);
            } else {
                self.invalidate_special_load();
                if view == SpecialView::ThisPc {
                    self.quick = quick_access();
                    self.drives = logical_drives();
                    self.nav_children_cache.borrow_mut().clear();
                }
                let entries = self.build_special_entries(view);
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.entries = entries;
                    tab.error = None;
                    tab.selected.clear();
                    tab.anchor = None;
                }
            }
            self.last_click = None;
            self.view_gen = self.view_gen.wrapping_add(1);
            cx.notify();
            return;
        }
        let watched_path = self.tabs.get(self.active).map(|tab| tab.path.clone());
        let show_hidden = self.show_hidden;
        let key = self.sort_key;
        let ascending = self.sort_ascending;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            match list_directory(&tab.path, show_hidden) {
                Ok(mut entries) => {
                    sort_entries(&mut entries, key, ascending);
                    tab.entries = entries;
                    tab.error = None;
                }
                Err(code) => {
                    tab.entries.clear();
                    tab.error = Some(code);
                }
            }
            tab.selected.clear();
            tab.anchor = None;
        }
        self.watch_stamp = watched_path.and_then(|path| {
            std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok()
                .map(|stamp| (path, stamp))
        });
        self.last_click = None;
        self.view_gen = self.view_gen.wrapping_add(1);
        cx.notify();
    }

    fn navigate_to(&mut self, target: PathBuf, push_history: bool, cx: &mut Context<Self>) {
        if !target.is_dir() {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.error = Some(3); // ERROR_PATH_NOT_FOUND
            }
            cx.notify();
            return;
        }
        self.cancel_search();
        self.stash_recycle_entries(self.active);
        self.invalidate_special_load();
        self.pending = PendingOp::None;
        self.delete_prompt = None;
        self.context_menu = None;
        self.marquee = None;
        self.drag = None;
        self.address_editing = false;
        self.history_open = false;
        let show_hidden = self.show_hidden;
        let key = self.sort_key;
        let ascending = self.sort_ascending;
        match list_directory(&target, show_hidden) {
            Ok(mut entries) => {
                sort_entries(&mut entries, key, ascending);
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    if push_history {
                        tab.history.truncate(tab.history_index + 1);
                        tab.history.push(HistoryEntry::Path(target.clone()));
                        tab.history_index = tab.history.len() - 1;
                    }
                    tab.path = target.clone();
                    tab.entries = entries;
                    tab.selected.clear();
                    tab.anchor = None;
                    tab.error = None;
                    tab.special = None;
                }
                self.watch_stamp = Some((
                    target.clone(),
                    std::fs::metadata(&target)
                        .and_then(|meta| meta.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH),
                ));
                self.view_gen = self.view_gen.wrapping_add(1);
                self.action_message = None;
                // Like Explorer's default navigation-pane options, the sidebar
                // stays collapsed when navigating and only expands on request.
                self.last_click = None;
                cx.notify();
            }
            Err(code) => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.error = Some(code);
                }
                cx.notify();
            }
        }
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = {
            let tab = &self.tabs[self.active];
            if tab.history_index == 0 {
                return;
            }
            tab.history[tab.history_index - 1].clone()
        };
        self.tabs[self.active].history_index -= 1;
        self.navigate_history_entry(entry, window, cx);
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = {
            let tab = &self.tabs[self.active];
            if tab.history_index + 1 >= tab.history.len() {
                return;
            }
            tab.history[tab.history_index + 1].clone()
        };
        self.tabs[self.active].history_index += 1;
        self.navigate_history_entry(entry, window, cx);
    }

    fn navigate_history_entry(
        &mut self,
        entry: HistoryEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match entry {
            HistoryEntry::Path(path) => self.navigate_to(path, false, cx),
            HistoryEntry::Special(view) => self.open_special_internal(view, false, window, cx),
        }
    }

    fn go_up(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            return;
        }
        let current = self.tabs[self.active].path.clone();
        if let Some(parent) = current.parent() {
            let parent = parent.to_path_buf();
            if parent != current {
                self.navigate_to(parent, true, cx);
            }
        }
    }

    fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        if self.sort_key == key {
            self.sort_ascending = !self.sort_ascending;
        } else {
            self.sort_key = key;
            self.sort_ascending = true;
        }
        self.apply_sort();
        cx.notify();
    }

    fn handle_row_click(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        mods: Modifiers,
        click_position: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        // A drag ends with a mouse-up that may still synthesize a click on the
        // source row; ignore that click so it does not reset the drag outcome.
        if self
            .suppress_click_until
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        // Clicks in the empty area to the right of the Details columns belong
        // to the background (marquee), not to the row whose full-width box
        // happens to be underneath the pointer. This PC uses a custom tile
        // layout, so the list hit-test geometry does not apply there.
        if self.tabs[self.active].special != Some(SpecialView::ThisPc)
            && click_position.is_some_and(|position| self.entry_hit_at(position).is_none())
        {
            return;
        }
        if matches!(&self.pending, PendingOp::Rename(target) if target == &path) {
            return;
        }
        let ctrl = mods.control;
        let shift = mods.shift;

        // Shift+click: select the contiguous range in visible list order from
        // the anchor (previous plain/ctrl click) to the clicked item.
        if shift {
            let visible: Vec<PathBuf> = self
                .visible_entries()
                .into_iter()
                .map(|entry| entry.path.clone())
                .collect();
            let clicked_index = visible.iter().position(|p| p == &path);
            if let Some(clicked_index) = clicked_index {
                let anchor = self.tabs[self.active]
                    .anchor
                    .clone()
                    .filter(|p| visible.iter().any(|v| v == p))
                    .unwrap_or_else(|| path.clone());
                let anchor_index = visible
                    .iter()
                    .position(|p| p == &anchor)
                    .unwrap_or(clicked_index);
                let (lo, hi) = if anchor_index <= clicked_index {
                    (anchor_index, clicked_index)
                } else {
                    (clicked_index, anchor_index)
                };
                let tab = &mut self.tabs[self.active];
                tab.selected = visible[lo..=hi].to_vec();
                tab.anchor = Some(anchor);
            }
            self.last_click = Some((path, Instant::now()));
            cx.notify();
            return;
        }

        let now = Instant::now();
        let is_double = !ctrl
            && self.last_click.as_ref().is_some_and(|(last_path, at)| {
                last_path == &path && at.elapsed() < Duration::from_millis(500)
            });

        if ctrl {
            let tab = &mut self.tabs[self.active];
            if let Some(pos) = tab.selected.iter().position(|p| p == &path) {
                tab.selected.remove(pos);
                if tab.selected.is_empty() {
                    tab.anchor = None;
                } else if tab.anchor.as_ref() == Some(&path) {
                    tab.anchor = tab.selected.last().cloned();
                }
            } else {
                tab.selected.push(path.clone());
                tab.anchor = Some(path.clone());
            }
            self.last_click = None;
            cx.notify();
            return;
        }

        self.tabs[self.active].selected = vec![path.clone()];
        self.tabs[self.active].anchor = Some(path.clone());
        if is_double {
            self.last_click = None;
            // Recycle Bin rows point at hidden `$R*` payloads; never navigate
            // into `$Recycle.Bin` or launch a deleted payload from this view.
            if self.tabs[self.active].special == Some(SpecialView::RecycleBin) {
                cx.notify();
                return;
            }
            if is_dir {
                self.navigate_to(path, true, cx);
                return;
            }
            if let Err(code) = win_sysinfo::open_path(&path) {
                self.tabs[self.active].error = Some(code);
            }
        } else {
            self.last_click = Some((path, now));
        }
        cx.notify();
    }

    fn start_marquee(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        if self.list_bounds.get().is_none() {
            return;
        }
        // Clicks on a row/cell are handled by that item; any empty area —
        // below the last row, between cells, or to the right of the Details
        // columns/grid cells — starts a rubber-band selection (and clears the
        // selection unless Ctrl is held).
        if self.entry_hit_at(event.position).is_some() {
            return;
        }
        let ctrl = event.modifiers.control;
        let base = if ctrl {
            self.tabs[self.active].selected.clone()
        } else {
            Vec::new()
        };
        if !ctrl {
            let tab = &mut self.tabs[self.active];
            tab.selected.clear();
            tab.anchor = None;
        }
        self.last_click = None;
        self.context_menu = None;
        self.marquee = Some(MarqueeState {
            start: event.position,
            current: event.position,
            base,
        });
        cx.notify();
    }

    fn apply_marquee(&mut self, cursor: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.list_bounds.get() else {
            return;
        };
        let Some(marquee) = self.marquee.as_ref() else {
            return;
        };
        let start = marquee.start;
        let base = marquee.base.clone();
        if let Some(marquee) = self.marquee.as_mut() {
            marquee.current = cursor;
        }

        let bx = bounds.origin.x / px(1.0);
        let by = bounds.origin.y / px(1.0);
        let bw = bounds.size.width / px(1.0);
        let bh = bounds.size.height / px(1.0);
        let sx = start.x / px(1.0);
        let sy = start.y / px(1.0);
        let cx0 = cursor.x / px(1.0);
        let cy0 = cursor.y / px(1.0);
        let x0 = sx.min(cx0).max(bx);
        let x1 = sx.max(cx0).min(bx + bw);
        let y0 = sy.min(cy0).max(by);
        let y1 = sy.max(cy0).min(by + bh);

        let mut selected = base;
        if x1 > x0 && y1 > y0 {
            let visible: Vec<PathBuf> = self
                .visible_entries()
                .into_iter()
                .map(|entry| entry.path.clone())
                .collect();
            let scroll_x = self.grid_scroll.offset().x / px(1.0);
            let scroll_y = self.scroll_offset_y();
            if self.is_grid_view() {
                let (cell_w, cell_h) = self.grid_cell_size();
                let cols = self.grid_columns().max(1);
                for (index, path) in visible.iter().enumerate() {
                    let col = index % cols;
                    let row = index / cols;
                    let left = bx + GRID_PAD + scroll_x + col as f32 * (cell_w + GRID_GAP);
                    let top = by + GRID_PAD + scroll_y + row as f32 * (cell_h + GRID_GAP);
                    if left + cell_w > x0
                        && left < x1
                        && top + cell_h > y0
                        && top < y1
                        && !selected.iter().any(|p| p == path)
                    {
                        selected.push(path.clone());
                    }
                }
            } else if self.effective_view_mode() == ViewMode::List {
                let pad = LIST_PAD * self.zoom_scale();
                let col_w = self.list_column_width();
                let row_height = self.row_height();
                let rows_per_col = self.list_rows_per_col().max(1);
                for (index, path) in visible.iter().enumerate() {
                    let col = index / rows_per_col;
                    let row = index % rows_per_col;
                    let left = bx + pad + scroll_x + col as f32 * col_w;
                    let top = by + pad + scroll_y + row as f32 * row_height;
                    if left + col_w > x0
                        && left < x1
                        && top + row_height > y0
                        && top < y1
                        && !selected.iter().any(|p| p == path)
                    {
                        selected.push(path.clone());
                    }
                }
            } else {
                let row_height = self.row_height();
                for (index, path) in visible.iter().enumerate() {
                    let row_top = by + scroll_y + index as f32 * row_height;
                    let row_bottom = row_top + row_height;
                    if row_bottom > y0 && row_top < y1 && !selected.iter().any(|p| p == path) {
                        selected.push(path.clone());
                    }
                }
            }
        }
        let tab = &mut self.tabs[self.active];
        tab.anchor = selected.first().cloned();
        tab.selected = selected;
        cx.notify();
    }

    fn finish_marquee(&mut self, cursor: Point<Pixels>, cx: &mut Context<Self>) {
        let moved = self
            .marquee
            .as_ref()
            .is_some_and(|marquee| marquee.start != marquee.current);
        self.apply_marquee(cursor, cx);
        self.marquee = None;
        if moved {
            // Suppress the synthetic row click that can follow a drag that
            // started in the blank right side of a full-width row.
            self.suppress_click_until = Some(Instant::now() + Duration::from_millis(250));
        }
        cx.notify();
    }

    fn details_row_content_width(&self) -> f32 {
        let scale = self.zoom_scale();
        let gap = (12.0 * scale).max(8.0);
        let in_recycle = self.tabs[self.active].special == Some(SpecialView::RecycleBin);
        let mut width = self.name_col_width();
        if in_recycle && self.show_col_origin {
            width += gap + self.origin_col_width();
        }
        if self.show_col_modified {
            width += gap + self.scaled_col_width(0);
        }
        if self.show_col_type {
            width += gap + self.scaled_col_width(1);
        }
        if self.show_col_size {
            width += gap + self.scaled_col_width(2);
        }
        width
    }

    /// Returns the visible entry index whose clickable hit-box contains the
    /// window-space position, or `None` for blank background.
    fn entry_hit_at(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.list_bounds.get()?;
        let mode = self.effective_view_mode();
        let layout = if mode.is_grid() {
            ListHitLayout::Grid
        } else if mode == ViewMode::List {
            ListHitLayout::List
        } else if mode == ViewMode::Details {
            ListHitLayout::Details
        } else {
            ListHitLayout::Content
        };
        let (cell_w, cell_h) = self.grid_cell_size();
        let geometry = ListHitTest {
            layout,
            bounds_x: bounds.origin.x / px(1.0),
            bounds_y: bounds.origin.y / px(1.0),
            bounds_w: bounds.size.width / px(1.0),
            bounds_h: bounds.size.height / px(1.0),
            scroll_x: self.grid_scroll.offset().x / px(1.0),
            scroll_y: self.scroll_offset_y(),
            count: self.visible_entries().len(),
            row_height: self.row_height(),
            grid_cell_w: cell_w,
            grid_cell_h: cell_h,
            grid_cols: self.grid_columns(),
            list_col_width: self.list_column_width(),
            list_rows_per_col: self.list_rows_per_col(),
            list_pad: LIST_PAD * self.zoom_scale(),
            details_width: if layout == ListHitLayout::Details {
                16.0 + self.details_row_content_width()
            } else {
                0.0
            },
        };
        geometry.hit(position.x / px(1.0), position.y / px(1.0))
    }

    // -----------------------------------------------------------------------
    // Keyboard navigation
    // -----------------------------------------------------------------------

    fn focused_visible_index(&self, visible: &[PathBuf]) -> Option<usize> {
        let tab = &self.tabs[self.active];
        tab.anchor
            .as_ref()
            .and_then(|anchor| visible.iter().position(|path| path == anchor))
            .or_else(|| {
                tab.selected
                    .iter()
                    .rev()
                    .find_map(|path| visible.iter().position(|item| item == path))
            })
    }

    fn select_visible_index(&mut self, target: usize, extend: bool, cx: &mut Context<Self>) {
        let visible: Vec<PathBuf> = self
            .visible_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        if visible.is_empty() {
            return;
        }
        let target = target.min(visible.len() - 1);
        let tab = &mut self.tabs[self.active];
        if !extend {
            tab.selected = vec![visible[target].clone()];
            tab.anchor = Some(visible[target].clone());
        } else {
            let anchor = tab
                .anchor
                .clone()
                .filter(|path| visible.iter().any(|item| item == path))
                .unwrap_or_else(|| visible[target].clone());
            let anchor_index = visible
                .iter()
                .position(|path| path == &anchor)
                .unwrap_or(target);
            let (lo, hi) = if anchor_index <= target {
                (anchor_index, target)
            } else {
                (target, anchor_index)
            };
            tab.selected = visible[lo..=hi].to_vec();
            tab.anchor = Some(anchor);
        }
        self.last_click = None;
        cx.notify();
    }

    fn move_selection(&mut self, delta: i32, extend: bool, cx: &mut Context<Self>) {
        let delta = if self.is_grid_view() && delta.abs() == 1 {
            let step = self.grid_columns().max(1) as i32;
            if delta > 0 { step } else { -step }
        } else {
            delta
        };
        let visible: Vec<PathBuf> = self
            .visible_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        if visible.is_empty() {
            return;
        }
        let current = self.focused_visible_index(&visible);
        let target = match current {
            Some(index) => (index as i32 + delta).clamp(0, visible.len() as i32 - 1) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    visible.len() - 1
                }
            }
        };
        self.select_visible_index(target, extend, cx);
    }

    fn select_visible_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        let len = self.visible_entries().len();
        if len == 0 {
            return;
        }
        let target = if end { len - 1 } else { 0 };
        self.select_visible_index(target, extend, cx);
    }

    fn open_selected_any(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special == Some(SpecialView::RecycleBin) {
            return;
        }
        let Some(path) = self.rename_target() else {
            return;
        };
        if path.is_dir() {
            self.navigate_to(path, true, cx);
        } else if let Err(code) = win_sysinfo::open_path(&path) {
            self.tabs[self.active].error = Some(code);
            cx.notify();
        }
    }

    fn properties_selected(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special == Some(SpecialView::RecycleBin) {
            return;
        }
        let Some(path) = self.rename_target() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { win_sysinfo::show_properties(&path) })
                .await;
            if let Err(code) = result {
                let _ = this.update(cx, |app, cx| {
                    if let Some(tab) = app.tabs.get_mut(app.active) {
                        tab.error = Some(code);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn share_selected(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            return;
        }
        let paths: Vec<PathBuf> = self
            .selected_paths()
            .into_iter()
            .filter(|path| path.exists())
            .collect();
        if paths.is_empty() {
            return;
        }
        let hwnd = win_sysinfo::foreground_window_handle();
        match win_sysinfo::share_paths(hwnd, &paths) {
            Ok(()) => {
                self.action_message = None;
                cx.notify();
            }
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("共享失败：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
            }
        }
    }

    fn open_selected_dir(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special == Some(SpecialView::RecycleBin) {
            return;
        }
        let Some(path) = self.rename_target() else {
            return;
        };
        let is_dir = self
            .visible_entries()
            .into_iter()
            .find(|entry| entry.path == path)
            .is_some_and(|entry| entry.is_dir);
        if is_dir {
            self.navigate_to(path, true, cx);
        }
    }

    fn go_up_selecting_child(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            return;
        }
        let current = self.active_path();
        let Some(parent) = current.parent().map(|parent| parent.to_path_buf()) else {
            return;
        };
        if parent == current {
            return;
        }
        self.navigate_to(parent.clone(), true, cx);
        let tab = &mut self.tabs[self.active];
        if tab.path == parent && tab.entries.iter().any(|entry| entry.path == current) {
            tab.selected = vec![current.clone()];
            tab.anchor = Some(current);
            self.last_click = None;
            cx.notify();
        }
    }

    // -----------------------------------------------------------------------
    // Internal drag & drop (move by default, Ctrl to copy)
    // -----------------------------------------------------------------------

    fn begin_drag_candidate(&mut self, path: PathBuf, position: Point<Pixels>) {
        if self.marquee.is_some() {
            return;
        }
        self.drag = Some(DragState {
            source: path.clone(),
            paths: vec![path],
            start: position,
            current: position,
            active: false,
            copy: false,
        });
    }

    fn tab_layout(&self) -> Vec<(usize, Bounds<Pixels>)> {
        let mut x = 4.0_f32;
        let mut out = Vec::with_capacity(self.tabs.len());
        for (index, tab) in self.tabs.iter().enumerate() {
            let width = tab_width(&tab.title());
            out.push((
                index,
                Bounds {
                    origin: point(px(x), px(8.)),
                    size: size(px(width), px(32.)),
                },
            ));
            x += width + 4.0;
        }
        out
    }

    fn tab_target_at(&self, cursor: Point<Pixels>) -> Option<usize> {
        self.tab_layout()
            .into_iter()
            .find(|(_, bounds)| bounds.contains(&cursor))
            .map(|(index, _)| index)
    }

    fn nav_target_at(&self, cursor: Point<Pixels>) -> Option<PathBuf> {
        self.nav_bounds
            .borrow()
            .iter()
            .find(|(_, bounds)| bounds.contains(&cursor))
            .map(|(path, _)| path.clone())
    }

    /// Removes a source path after a successful OLE move. Uses `symlink_metadata`
    /// so a symlink/junction is removed as an entry instead of recursively following
    /// it into the target directory. Missing paths are already moved and are OK.
    fn remove_moved_source(path: &std::path::Path) -> std::io::Result<()> {
        match win_fs::delete_path_permanently(path) {
            Ok(()) => Ok(()),
            Err(code) if code == 2 || code == 3 => Ok(()),
            Err(code) => Err(std::io::Error::from_raw_os_error(code as i32)),
        }
    }

    fn begin_external_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if !drag.active || drag.paths.is_empty() {
            return;
        }
        self.drag_watchdog = false;
        self.suppress_click_until = Some(Instant::now() + Duration::from_millis(600));
        let count = drag.paths.len();
        let result = start_file_drag_ole(&drag.paths, !drag.copy);
        match result {
            Ok(DragOutcome::Copy) => {
                // GPUI's Windows drop target currently reports COPY even when
                // the destination consumed the items (the WinShell desktop
                // Recycle Bin deletes dropped paths synchronously). Observe
                // the filesystem the same way we do for DROPEFFECT_NONE so a
                // dropped item disappears from the list immediately.
                let remaining = drag.paths.iter().filter(|path| path.exists()).count();
                if remaining == 0 {
                    self.clipboard = None;
                    self.reload(cx);
                    self.refresh_inactive_tabs(cx);
                    self.action_message =
                        Some((win_locale::tr_format!("已移动 {} 个项目", count), true));
                } else if remaining < count {
                    self.reload(cx);
                    self.refresh_inactive_tabs(cx);
                    self.action_message = Some((
                        win_locale::tr_format!(
                            "部分项目已移出原位置（{} 项保留），请检查",
                            remaining
                        ),
                        false,
                    ));
                } else {
                    self.action_message =
                        Some((win_locale::tr_format!("已复制 {} 个项目", count), true));
                }
            }
            Ok(DragOutcome::Move) => {
                let mut failed = 0usize;
                for path in &drag.paths {
                    if Self::remove_moved_source(path).is_err() {
                        failed += 1;
                    }
                }
                self.clipboard = None;
                self.reload(cx);
                self.refresh_inactive_tabs(cx);
                if failed == 0 {
                    self.action_message =
                        Some((win_locale::tr_format!("已移动 {} 个项目", count), true));
                } else {
                    self.action_message = Some((
                        win_locale::tr_format!(
                            "已移动 {} 个项目，但有 {} 个源项未能删除，请手动检查",
                            count,
                            failed
                        ),
                        false,
                    ));
                }
            }
            Ok(DragOutcome::None) => {
                // DROPEFFECT_NONE means no move was committed. Never delete
                // source paths in this branch: some shell targets move files
                // themselves yet report NONE, so we only observe the filesystem.
                // Blindly deleting remaining sources here could destroy files
                // that the target never moved (e.g. multi-item partial moves or
                // stale listings with one already-missing path).
                let remaining = drag.paths.iter().filter(|path| path.exists()).count();
                if remaining == 0 {
                    self.clipboard = None;
                    self.reload(cx);
                    self.refresh_inactive_tabs(cx);
                    self.action_message =
                        Some((win_locale::tr_format!("已移动 {} 个项目", count), true));
                } else if remaining < count {
                    self.reload(cx);
                    self.refresh_inactive_tabs(cx);
                    self.action_message = Some((
                        win_locale::tr_format!(
                            "部分项目已不在原位置（{} 项保留），未执行额外删除，请检查",
                            remaining
                        ),
                        false,
                    ));
                } else {
                    self.action_message = Some((win_locale::tr("已取消拖拽").to_string(), false));
                }
            }
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("拖拽失败：{}", describe_error(code)),
                    false,
                ));
            }
        }
        cx.notify();
    }

    /// GPUI hit-testing stops delivering mouse-move events once the cursor
    /// leaves the window, so crossing the window edge during a file drag is
    /// detected by polling the OS cursor position and button state.
    fn spawn_drag_watchdog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = window.bounds();
        let scale = window.scale_factor().max(0.1);
        self.drag_watchdog = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let Some(this) = this.upgrade() else {
                    break;
                };
                let keep_running = this.update(cx, |app, cx| {
                    if !app.drag_watchdog {
                        return false;
                    }
                    if !app.drag.as_ref().is_some_and(|drag| drag.active) {
                        app.drag_watchdog = false;
                        return false;
                    }
                    let Some((physical_x, physical_y)) = cursor_position() else {
                        app.drag_watchdog = false;
                        return false;
                    };
                    let logical_x = physical_x as f32 / scale;
                    let logical_y = physical_y as f32 / scale;
                    let left = bounds.origin.x / px(1.0);
                    let top = bounds.origin.y / px(1.0);
                    let right = left + bounds.size.width / px(1.0);
                    let bottom = top + bounds.size.height / px(1.0);
                    let inside = logical_x >= left
                        && logical_x <= right
                        && logical_y >= top
                        && logical_y <= bottom;
                    if !left_button_down() {
                        // Released without leaving the window: the normal mouse-up
                        // handler owns the drop. If we are outside, cancel quietly.
                        if !inside {
                            app.drag = None;
                            cx.notify();
                        }
                        app.drag_watchdog = false;
                        return false;
                    }
                    if !inside {
                        app.begin_external_drag(cx);
                        return false;
                    }
                    true
                });
                if !keep_running {
                    break;
                }
            }
        })
        .detach();
    }

    fn update_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_ref() else {
            return;
        };
        if !drag.active && event.pressed_button != Some(MouseButton::Left) {
            // The button was released outside our listener (e.g. outside the
            // window); drop the stale candidate instead of starting a drag on hover.
            self.drag = None;
            return;
        }
        let dx = (event.position.x - drag.start.x) / px(1.0);
        let dy = (event.position.y - drag.start.y) / px(1.0);
        if !drag.active && (dx * dx + dy * dy).sqrt() < DRAG_THRESHOLD {
            return;
        }
        let mut activated = false;
        if !drag.active {
            let source = drag.source.clone();
            let (paths, need_select) = {
                let tab = &self.tabs[self.active];
                if tab.selected.iter().any(|path| path == &source) {
                    (tab.selected.clone(), false)
                } else {
                    (vec![source.clone()], true)
                }
            };
            if need_select {
                let tab = &mut self.tabs[self.active];
                tab.selected = vec![source.clone()];
                tab.anchor = Some(source);
            }
            self.last_click = None;
            self.context_menu = None;
            self.marquee = None;
            if let Some(drag) = self.drag.as_mut() {
                drag.paths = paths;
                drag.active = true;
            }
            activated = true;
        }
        if let Some(drag) = self.drag.as_mut() {
            drag.current = event.position;
            drag.copy = event.modifiers.control;
        }
        if activated {
            self.spawn_drag_watchdog(window, cx);
        }
        let vp = window.viewport_size();
        let pos = event.position;
        if pos.x < px(0.) || pos.y < px(0.) || pos.x > vp.width || pos.y > vp.height {
            self.begin_external_drag(cx);
            return;
        }
        cx.notify();
    }

    fn drop_target_at(
        &self,
        cursor: Point<Pixels>,
        dragging: &[PathBuf],
    ) -> Option<(usize, PathBuf)> {
        let bounds = self.list_bounds.get()?;
        let x = cursor.x / px(1.0);
        let y = cursor.y / px(1.0);
        let bx = bounds.origin.x / px(1.0);
        let by = bounds.origin.y / px(1.0);
        let bw = bounds.size.width / px(1.0);
        let bh = bounds.size.height / px(1.0);
        if x < bx || x > bx + bw || y < by || y >= by + bh {
            return None;
        }
        let index = if self.is_grid_view() {
            let (cell_w, cell_h) = self.grid_cell_size();
            let cols = self.grid_columns().max(1);
            let local_x = x - bx - GRID_PAD - self.grid_scroll.offset().x / px(1.0);
            let local_y = y - by - GRID_PAD - self.scroll_offset_y();
            if local_x < 0.0 || local_y < 0.0 {
                return None;
            }
            let col = (local_x / (cell_w + GRID_GAP)).floor() as usize;
            let row = (local_y / (cell_h + GRID_GAP)).floor() as usize;
            if col >= cols {
                return None;
            }
            let in_col = local_x - col as f32 * (cell_w + GRID_GAP);
            let in_row = local_y - row as f32 * (cell_h + GRID_GAP);
            if in_col > cell_w || in_row > cell_h {
                return None;
            }
            row * cols + col
        } else if self.effective_view_mode() == ViewMode::List {
            let pad = LIST_PAD * self.zoom_scale();
            let col_w = self.list_column_width();
            let row_h = self.row_height();
            let rows_per_col = self.list_rows_per_col().max(1);
            let local_x = x - bx - pad - self.grid_scroll.offset().x / px(1.0);
            let local_y = y - by - pad - self.scroll_offset_y();
            if local_x < 0.0 || local_y < 0.0 {
                return None;
            }
            let col = (local_x / col_w).floor() as usize;
            let row = (local_y / row_h).floor() as usize;
            if row >= rows_per_col || local_x - col as f32 * col_w > col_w {
                return None;
            }
            col * rows_per_col + row
        } else {
            let local_y = y - by - self.scroll_offset_y();
            if local_y < 0.0 {
                return None;
            }
            (local_y / self.row_height()).floor() as usize
        };
        let visible = self.visible_entries();
        let entry = visible.get(index)?;
        if !entry.is_dir {
            return None;
        }
        let path = entry.path.clone();
        // Cannot drop a folder onto itself or into one of its descendants.
        if dragging
            .iter()
            .any(|source| path == *source || path.starts_with(source))
        {
            return None;
        }
        Some((index, path))
    }

    fn finish_drag(
        &mut self,
        cursor: Point<Pixels>,
        ctrl: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.drag_watchdog = false;
        if !drag.active {
            return;
        }
        self.suppress_click_until = Some(Instant::now() + Duration::from_millis(300));
        let copy = ctrl || drag.copy;
        let kind = if copy {
            FileOpKind::Copy
        } else {
            FileOpKind::Move
        };

        // 1) Drop onto a tab: switch to that tab and drop into its folder.
        if let Some(index) = self.tab_target_at(cursor) {
            let (dest, usable) = {
                let tab = &self.tabs[index];
                (tab.path.clone(), tab.error.is_none() && tab.path.is_dir())
            };
            if usable && valid_drop_target(&dest, &drag.paths) {
                if drag
                    .paths
                    .iter()
                    .all(|p| p.parent() == Some(dest.as_path()))
                {
                    self.action_message =
                        Some((win_locale::tr("这些项目已在该文件夹中").to_string(), false));
                    cx.notify();
                    return;
                }
                self.activate_tab(index, window, cx);
                self.begin_file_operation_with_conflicts(kind, drag.paths, dest, false, None, cx);
                return;
            }
        }

        // 2) Drop onto a sidebar item (Quick Access entry or drive).
        if let Some(dest) = self.nav_target_at(cursor)
            && dest.is_dir()
            && valid_drop_target(&dest, &drag.paths)
        {
            if drag
                .paths
                .iter()
                .all(|p| p.parent() == Some(dest.as_path()))
            {
                self.action_message =
                    Some((win_locale::tr("这些项目已在该文件夹中").to_string(), false));
                cx.notify();
                return;
            }
            self.begin_file_operation_with_conflicts(kind, drag.paths, dest, false, None, cx);
            return;
        }

        // 3) Drop onto a folder row in the current listing.
        let Some((_, target)) = self.drop_target_at(cursor, &drag.paths) else {
            cx.notify();
            return;
        };
        self.begin_file_operation_with_conflicts(
            kind,
            drag.paths,
            target.clone(),
            false,
            Some(target),
            cx,
        );
    }

    fn render_drag_ghost(&self) -> Option<AnyElement> {
        let drag = self.drag.as_ref().filter(|drag| drag.active)?;
        let p = self.palette;
        let count = drag.paths.len();
        let subject = if count == 1 {
            drag.paths[0]
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| win_locale::tr("项目").to_string())
        } else {
            win_locale::tr_format!("{} 个项目", count)
        };
        let label = format!(
            "{} {}",
            if drag.copy {
                win_locale::tr("复制")
            } else {
                win_locale::tr("移动")
            },
            subject
        );
        let x = drag.current.x / px(1.0) + 14.0;
        let y = drag.current.y / px(1.0) + 16.0;
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .px_3()
                .py(px(6.))
                .rounded_md()
                .bg(match p.mode {
                    SurfaceMode::Solid => themed_rgb(0x2d3236),
                    SurfaceMode::Translucent => themed_rgba(0x262b30f0),
                })
                .border_1()
                .border_color(rgb(p.accent))
                .text_xs()
                .text_color(rgb(p.text))
                .child(label)
                .into_any_element(),
        )
    }

    fn marquee_paint_rect(&self) -> Option<(f32, f32, f32, f32)> {
        let bounds = self.list_bounds.get()?;
        let marquee = self.marquee.as_ref()?;
        let bx = bounds.origin.x / px(1.0);
        let by = bounds.origin.y / px(1.0);
        let bw = bounds.size.width / px(1.0);
        let bh = bounds.size.height / px(1.0);
        let sx = marquee.start.x / px(1.0);
        let sy = marquee.start.y / px(1.0);
        let cx0 = marquee.current.x / px(1.0);
        let cy0 = marquee.current.y / px(1.0);
        let x0 = sx.min(cx0).max(bx);
        let x1 = sx.max(cx0).min(bx + bw);
        let y0 = sy.min(cy0).max(by);
        let y1 = sy.max(cy0).min(by + bh);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some((x0, y0, x1 - x0, y1 - y0))
    }

    fn select_all_visible(&mut self, cx: &mut Context<Self>) {
        let visible: Vec<PathBuf> = self
            .visible_entries()
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect();
        let tab = &mut self.tabs[self.active];
        tab.anchor = visible.first().cloned();
        tab.selected = visible;
        self.last_click = None;
        cx.notify();
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.tabs[self.active].selected.clone()
    }

    fn rename_target(&self) -> Option<PathBuf> {
        let tab = &self.tabs[self.active];
        tab.anchor
            .clone()
            .filter(|p| tab.selected.iter().any(|s| s == p))
            .or_else(|| tab.selected.last().cloned())
    }

    fn context_menu_height(&self, kind: ContextMenuKind) -> f32 {
        let in_recycle =
            self.tabs.get(self.active).and_then(|tab| tab.special) == Some(SpecialView::RecycleBin);
        match (kind, in_recycle) {
            (ContextMenuKind::Item, true) => 86.,
            (ContextMenuKind::Empty, true) => 80.,
            (ContextMenuKind::Item, false) => 296.,
            (ContextMenuKind::Empty, false) => 210.,
            (ContextMenuKind::Header, true) => 421.,
            (ContextMenuKind::Header, false) => 390.,
        }
    }

    fn toggle_column(&mut self, column: ColumnToggle, cx: &mut Context<Self>) {
        match column {
            ColumnToggle::Origin => self.show_col_origin = !self.show_col_origin,
            ColumnToggle::Modified => self.show_col_modified = !self.show_col_modified,
            ColumnToggle::Type => self.show_col_type = !self.show_col_type,
            ColumnToggle::Size => self.show_col_size = !self.show_col_size,
        }
        cx.notify();
    }

    fn toolbar_menu_geometry(kind: ToolbarMenuKind) -> (f32, f32, f32, f32) {
        let (left, width, items, seps) = match kind {
            ToolbarMenuKind::New => (10.0, 224.0, 5usize, 0usize),
            ToolbarMenuKind::Sort => (404.0, 224.0, 6, 1),
            ToolbarMenuKind::View => (486.0, 248.0, 9, 1),
            ToolbarMenuKind::More => (568.0, 224.0, 7, 2),
        };
        let height = 10.0
            + 30.0 * items as f32
            + 7.0 * seps as f32
            + (items + seps).saturating_sub(1) as f32;
        (left, 126.0, width, height)
    }

    fn toolbar_menu_bounds(kind: ToolbarMenuKind) -> Bounds<Pixels> {
        let (left, top, width, height) = Self::toolbar_menu_geometry(kind);
        Bounds {
            origin: point(px(left), px(top)),
            size: size(px(width), px(height)),
        }
    }

    fn toolbar_trigger_contains(pos: Point<Pixels>) -> bool {
        let in_command_bar = pos.y >= px(88.) && pos.y <= px(136.);
        if !in_command_bar {
            return false;
        }
        let hit = |left: f32, right: f32| pos.x >= px(left) && pos.x <= px(right);
        hit(8., 92.) || hit(402., 482.) || hit(484., 564.) || hit(566., 612.)
    }

    fn toggle_toolbar_menu(&mut self, kind: ToolbarMenuKind, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.history_open = false;
        if self.toolbar_menu.is_some_and(|menu| menu.kind == kind) {
            self.toolbar_menu = None;
        } else {
            self.toolbar_menu = Some(ToolbarMenuState { kind });
        }
        cx.notify();
    }

    fn effective_view_mode(&self) -> ViewMode {
        let Some(tab) = self.tabs.get(self.active) else {
            return ViewMode::Details;
        };
        if tab.special == Some(SpecialView::ThisPc) {
            return ViewMode::Details;
        }
        // Tens of thousands of Recycle Bin entries would instantiate every
        // grid/list cell up front and can freeze/crash the renderer. Details
        // uses a virtualized list, so force it for oversized bins.
        if tab.special == Some(SpecialView::RecycleBin) && tab.entries.len() > 2000 {
            return ViewMode::Details;
        }
        self.view_mode
    }

    fn zoom_scale(&self) -> f32 {
        ZOOM_FACTORS[self.zoom_index.clamp(0, 5) as usize]
    }

    /// Row height for the current view + zoom level (grid views use cell sizes).
    fn scaled_col_width(&self, index: usize) -> f32 {
        (self.col_widths[index] * self.zoom_scale()).round()
    }

    fn name_col_width(&self) -> f32 {
        (NAME_COL_WIDTH * self.zoom_scale()).round()
    }

    fn origin_col_width(&self) -> f32 {
        (ORIGIN_COL_WIDTH * self.zoom_scale()).round()
    }

    fn row_height(&self) -> f32 {
        let scale = self.zoom_scale();
        match self.effective_view_mode() {
            ViewMode::List => (24.0 * scale).round().max(18.0),
            ViewMode::Content => (48.0 * scale).round().max(34.0),
            _ => (ROW_HEIGHT * scale).round().max(20.0),
        }
    }

    fn grid_cell_size(&self) -> (f32, f32) {
        let scale = self.zoom_scale();
        match self.view_mode {
            ViewMode::Icons => {
                let size = (112.0 * scale).round().max(84.0);
                (size, size)
            }
            ViewMode::Tiles => (
                (228.0 * scale).round().max(170.0),
                (66.0 * scale).round().max(50.0),
            ),
            _ => (0.0, 0.0),
        }
    }

    fn grid_icon_size(&self) -> f32 {
        (48.0 * self.zoom_scale()).round().max(32.0)
    }

    fn is_grid_view(&self) -> bool {
        self.effective_view_mode().is_grid()
    }

    fn scroll_offset_y(&self) -> f32 {
        if self.is_grid_view() || self.effective_view_mode() == ViewMode::List {
            self.grid_scroll.offset().y / px(1.0)
        } else {
            self.list_scroll.0.borrow().base_handle.offset().y / px(1.0)
        }
    }

    fn list_column_width(&self) -> f32 {
        (LIST_COL_WIDTH * self.zoom_scale()).round().max(140.0)
    }

    fn list_rows_per_col(&self) -> usize {
        let Some(bounds) = self.list_bounds.get() else {
            return 20;
        };
        let pad = LIST_PAD * self.zoom_scale();
        let available = (bounds.size.height / px(1.0) - pad * 2.0).max(self.row_height());
        (available / self.row_height()).floor().max(1.0) as usize
    }

    fn grid_columns(&self) -> usize {
        let Some(bounds) = self.list_bounds.get() else {
            return 1;
        };
        let (cell_w, _) = self.grid_cell_size();
        let available = (bounds.size.width / px(1.0) - GRID_PAD * 2.0).max(cell_w);
        (((available + GRID_GAP) / (cell_w + GRID_GAP)).floor() as usize).max(1)
    }

    fn save_layout_prefs(&self) {
        let _ = save_view_prefs_ext(
            self.view_mode.key(),
            self.zoom_index,
            self.auto_arrange,
            self.align_to_grid,
        );
    }

    fn change_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        self.change_view_mode_with_zoom(mode, None, cx);
    }

    /// Applies a view mode and optional explicit zoom index in one operation.
    /// Used by the native View submenu so 超大/大/中/小图标 select distinct icon
    /// sizes instead of collapsing into the same Icons mode (the old code
    /// returned early when already in Icons, making size changes a no-op).
    fn change_view_mode_with_zoom(
        &mut self,
        mode: ViewMode,
        zoom: Option<i32>,
        cx: &mut Context<Self>,
    ) {
        let next_zoom = zoom.map(|index| index.clamp(0, (ZOOM_FACTORS.len() - 1) as i32));
        if self.view_mode == mode && next_zoom.is_none_or(|index| index == self.zoom_index) {
            return;
        }
        self.view_mode = mode;
        if let Some(index) = next_zoom {
            self.zoom_index = index;
        }
        self.context_menu = None;
        self.toolbar_menu = None;
        self.marquee = None;
        self.drag = None;
        self.tab_drag = None;
        self.last_click = None;
        self.list_scroll = UniformListScrollHandle::new();
        self.grid_scroll = ScrollHandle::new();
        self.view_gen = self.view_gen.wrapping_add(1);
        self.save_layout_prefs();
        cx.notify();
    }

    fn apply_zoom(&mut self, delta: i32, cx: &mut Context<Self>) {
        if delta == 0 {
            return;
        }
        let now = Instant::now();
        if self
            .zoom_at
            .is_some_and(|at| now.duration_since(at) < Duration::from_millis(70))
        {
            return;
        }
        let old = self.zoom_index;
        self.zoom_index = (self.zoom_index + delta).clamp(0, ZOOM_FACTORS.len() as i32 - 1);
        self.zoom_at = Some(now);
        if self.zoom_index != old {
            self.save_layout_prefs();
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)] // UI helper mirroring menu columns one-to-one.
    fn toolbar_menu_item<F>(
        &self,
        id: &'static str,
        label: &'static str,
        shortcut: &'static str,
        checked: bool,
        enabled: bool,
        cx: &mut Context<Self>,
        action: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    {
        let p = self.palette;
        let text_color = if enabled { p.text } else { p.text_muted };
        h_flex()
            .id(id)
            .w_full()
            .h(px(30.))
            .px(px(6.))
            .gap(px(6.))
            .items_center()
            .rounded_sm()
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.toolbar_menu = None;
                        if enabled {
                            action(this, window, cx);
                        }
                        cx.notify();
                    }))
            })
            .when(!enabled, |d| d.opacity(0.4))
            .child(
                div()
                    .w(px(16.))
                    .flex()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(rgb(p.accent))
                    .child(if checked { "✓" } else { "" }),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .text_color(rgb(text_color))
                    .child(label),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(shortcut),
            )
            .into_any_element()
    }

    fn render_toolbar_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.toolbar_menu?;
        let p = self.palette;
        let is_special = self.tabs[self.active].special.is_some();
        let has_selection = !is_special && !self.tabs[self.active].selected.is_empty();
        let has_entries = !is_special && !self.visible_entries().is_empty();
        let can_undo = !self.undo_stack.is_empty();
        let can_redo = !self.redo_stack.is_empty();
        let (left, top, width, height) = Self::toolbar_menu_geometry(menu.kind);
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f5),
        };
        let separator = || div().w_full().h(px(1.)).my(px(3.)).bg(p.border);
        let mut panel = v_flex()
            .id("toolbar-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .min_h(px(height))
            .p(px(5.))
            .gap(px(1.))
            .rounded_md()
            .bg(menu_bg)
            .border_1()
            .border_color(p.border)
            .occlude();
        match menu.kind {
            ToolbarMenuKind::New => {
                panel = panel
                    .child(self.toolbar_menu_item(
                        "tmenu-new-folder",
                        win_locale::tr("新建文件夹"),
                        "Ctrl+Shift+N",
                        false,
                        !is_special,
                        cx,
                        |this, window, cx| this.begin_new_folder(window, cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-new-shortcut",
                        win_locale::tr("新建快捷方式"),
                        "",
                        false,
                        !is_special,
                        cx,
                        |this, window, cx| this.begin_new_shortcut(window, cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-new-text",
                        win_locale::tr("新建文本文档"),
                        "",
                        false,
                        !is_special,
                        cx,
                        |this, window, cx| this.begin_new_text_document(window, cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-new-bitmap",
                        win_locale::tr("新建位图图像"),
                        "",
                        false,
                        !is_special,
                        cx,
                        |this, window, cx| this.begin_new_bitmap_image(window, cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-new-zip",
                        win_locale::tr("压缩(zipped)文件夹"),
                        "",
                        false,
                        !is_special,
                        cx,
                        |this, window, cx| this.begin_new_zip_folder(window, cx),
                    ));
            }
            ToolbarMenuKind::Sort => {
                let current = self.sort_key;
                let asc = self.sort_ascending;
                panel = panel
                    .child(self.toolbar_menu_item(
                        "tmenu-sort-name",
                        win_locale::tr("名称"),
                        "",
                        current == SortKey::Name,
                        true,
                        cx,
                        |this, _, cx| {
                            this.sort_key = SortKey::Name;
                            this.sort_ascending = true;
                            this.apply_sort();
                            this.action_message =
                                Some((win_locale::tr("排序：名称").to_string(), true));
                            cx.notify();
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-sort-modified",
                        win_locale::tr("修改日期"),
                        "",
                        current == SortKey::Modified,
                        true,
                        cx,
                        |this, _, cx| {
                            this.sort_key = SortKey::Modified;
                            this.sort_ascending = true;
                            this.apply_sort();
                            this.action_message =
                                Some((win_locale::tr("排序：修改日期").to_string(), true));
                            cx.notify();
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-sort-type",
                        win_locale::tr("类型"),
                        "",
                        current == SortKey::Type,
                        true,
                        cx,
                        |this, _, cx| {
                            this.sort_key = SortKey::Type;
                            this.sort_ascending = true;
                            this.apply_sort();
                            this.action_message =
                                Some((win_locale::tr("排序：类型").to_string(), true));
                            cx.notify();
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-sort-size",
                        win_locale::tr("大小"),
                        "",
                        current == SortKey::Size,
                        true,
                        cx,
                        |this, _, cx| {
                            this.sort_key = SortKey::Size;
                            this.sort_ascending = true;
                            this.apply_sort();
                            this.action_message =
                                Some((win_locale::tr("排序：大小").to_string(), true));
                            cx.notify();
                        },
                    ))
                    .child(separator())
                    .child(self.toolbar_menu_item(
                        "tmenu-sort-asc",
                        win_locale::tr("递增"),
                        "",
                        asc,
                        true,
                        cx,
                        |this, _, cx| {
                            this.sort_ascending = true;
                            this.apply_sort();
                            cx.notify();
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-sort-desc",
                        win_locale::tr("递减"),
                        "",
                        !asc,
                        true,
                        cx,
                        |this, _, cx| {
                            this.sort_ascending = false;
                            this.apply_sort();
                            cx.notify();
                        },
                    ));
            }
            ToolbarMenuKind::View => {
                let hidden = self.show_hidden;
                let extensions = self.show_extensions;
                let details = self.details_open;
                let current_mode = self.view_mode;
                let modes = [
                    ViewMode::Icons,
                    ViewMode::List,
                    ViewMode::Details,
                    ViewMode::Tiles,
                    ViewMode::Content,
                ];
                for mode in modes {
                    let (id, label) = match mode {
                        ViewMode::Icons => ("tmenu-view-icons", win_locale::tr("大图标")),
                        ViewMode::List => ("tmenu-view-list", win_locale::tr("列表")),
                        ViewMode::Details => (
                            "tmenu-view-details-mode",
                            win_locale::t("详细信息", "Details"),
                        ),
                        ViewMode::Tiles => ("tmenu-view-tiles", win_locale::tr("平铺")),
                        ViewMode::Content => ("tmenu-view-content", win_locale::tr("内容")),
                    };
                    panel = panel.child(self.toolbar_menu_item(
                        id,
                        label,
                        "",
                        current_mode == mode,
                        true,
                        cx,
                        move |this, _, cx| this.change_view_mode(mode, cx),
                    ));
                }
                panel = panel
                    .child(separator())
                    .child(self.toolbar_menu_item(
                        "tmenu-view-hidden",
                        win_locale::tr("显示隐藏的项目"),
                        "",
                        hidden,
                        !is_special,
                        cx,
                        |this, _, cx| {
                            this.show_hidden = !this.show_hidden;
                            this.reload(cx);
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-view-ext",
                        win_locale::tr("显示文件扩展名"),
                        "",
                        extensions,
                        true,
                        cx,
                        |this, _, cx| {
                            this.show_extensions = !this.show_extensions;
                            cx.notify();
                        },
                    ))
                    .child(separator())
                    .child(self.toolbar_menu_item(
                        "tmenu-view-details",
                        win_locale::tr("详细信息窗格"),
                        "",
                        details,
                        true,
                        cx,
                        |this, _, cx| {
                            this.details_open = !this.details_open;
                            cx.notify();
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-view-refresh",
                        win_locale::tr("刷新"),
                        "F5",
                        false,
                        true,
                        cx,
                        |this, _, cx| this.reload(cx),
                    ));
            }
            ToolbarMenuKind::More => {
                let hidden = self.show_hidden;
                panel = panel
                    .child(self.toolbar_menu_item(
                        "tmenu-more-undo",
                        win_locale::tr("撤销"),
                        "Ctrl+Z",
                        false,
                        can_undo,
                        cx,
                        |this, window, cx| this.undo_last(window, cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-more-redo",
                        win_locale::tr("重做"),
                        "Ctrl+Y",
                        false,
                        can_redo,
                        cx,
                        |this, window, cx| this.redo_last(window, cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-more-select-all",
                        win_locale::tr("全选"),
                        "Ctrl+A",
                        false,
                        has_entries && !is_special,
                        cx,
                        |this, _, cx| this.select_all_visible(cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-more-properties",
                        win_locale::tr("属性"),
                        "Alt+Enter",
                        false,
                        has_selection,
                        cx,
                        |this, _, cx| this.properties_selected(cx),
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-more-pin",
                        win_locale::tr("固定当前文件夹到快速访问"),
                        "",
                        false,
                        !is_special,
                        cx,
                        |this, _, cx| this.pin_current_folder(cx),
                    ))
                    .child(separator())
                    .child(self.toolbar_menu_item(
                        "tmenu-more-hidden",
                        win_locale::tr("显示隐藏的项目"),
                        "",
                        hidden,
                        !is_special,
                        cx,
                        |this, _, cx| {
                            this.show_hidden = !this.show_hidden;
                            this.reload(cx);
                        },
                    ))
                    .child(self.toolbar_menu_item(
                        "tmenu-more-refresh",
                        win_locale::tr("刷新"),
                        "F5",
                        false,
                        true,
                        cx,
                        |this, _, cx| this.reload(cx),
                    ));
            }
        }
        Some(panel.into_any_element())
    }

    fn display_entry_name(&self, entry: &FsEntry) -> String {
        if let Some(display_name) = &entry.display_name {
            return display_name.clone();
        }
        if self.show_extensions || entry.is_dir || entry.origin.is_some() {
            return entry.name.clone();
        }
        let path = Path::new(&entry.name);
        match (path.file_stem(), path.extension()) {
            (Some(stem), Some(ext)) if !stem.is_empty() && !ext.is_empty() => {
                stem.to_string_lossy().to_string()
            }
            _ => entry.name.clone(),
        }
    }

    fn open_context_menu(
        &mut self,
        kind: ContextMenuKind,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drag = None;
        self.marquee = None;
        self.history_open = false;
        self.toolbar_menu = None;
        self.context_menu = None;
        let tab = &self.tabs[self.active];
        let native_request =
            native_context_menu_request_for(kind, tab.special, &tab.selected, &tab.path);
        if let Some(request) = native_request {
            self.open_native_context_menu(kind, request, cursor, window, cx);
            return;
        }
        self.show_custom_context_menu(kind, cursor, window, cx);
    }

    fn shell_background_menu_state(&self) -> win_fs::ShellBackgroundMenuState {
        let view = if self.tabs[self.active].special.is_some() {
            None
        } else {
            match self.effective_view_mode() {
                ViewMode::Icons => Some(match self.zoom_index {
                    5 => win_fs::ShellViewStyle::ExtraLarge,
                    4 => win_fs::ShellViewStyle::Large,
                    0 | 1 => win_fs::ShellViewStyle::Small,
                    _ => win_fs::ShellViewStyle::Medium,
                }),
                ViewMode::List => Some(win_fs::ShellViewStyle::List),
                ViewMode::Details => Some(win_fs::ShellViewStyle::Details),
                ViewMode::Tiles => Some(win_fs::ShellViewStyle::Tiles),
                ViewMode::Content => Some(win_fs::ShellViewStyle::Details),
            }
        };
        let sort_key = match self.sort_key {
            SortKey::Name => win_fs::ShellSortKey::Name,
            SortKey::Modified => win_fs::ShellSortKey::Modified,
            SortKey::Type => win_fs::ShellSortKey::Type,
            SortKey::Size => win_fs::ShellSortKey::Size,
        };
        win_fs::ShellBackgroundMenuState {
            view,
            sort_key,
            sort_ascending: self.sort_ascending,
            auto_arrange: self.auto_arrange,
            align_to_grid: self.align_to_grid,
            can_undo_delete: self.can_undo(),
            undo_label: self.undo_stack.last().map(|op| op.label()),
        }
    }

    fn apply_shell_background_action(
        &mut self,
        action: win_fs::ShellBackgroundAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use win_fs::ShellBackgroundAction as Action;
        use win_fs::ShellSortKey as Key;
        match action {
            Action::Refresh => self.reload(cx),
            Action::Paste => self.paste_clipboard(window, cx),
            Action::UndoDelete => self.undo_last(window, cx),
            Action::DisplaySettings | Action::Personalize => {
                let (uri, label) = if matches!(action, Action::DisplaySettings) {
                    ("ms-settings:display", win_locale::tr("显示设置"))
                } else {
                    ("ms-settings:personalization", win_locale::tr("个性化"))
                };
                let result = win_sysinfo::settings_launcher::open_settings_uri(uri);
                self.action_message = Some((
                    match result {
                        Ok(()) => win_locale::tr_format!("已打开：{label}"),
                        Err(code) => win_locale::tr_format!("打开失败（错误 {code}）：{label}"),
                    },
                    result.is_ok(),
                ));
                cx.notify();
            }
            Action::Properties | Action::CustomizeFolder | Action::ShareWith => {
                let folder = self.tabs[self.active].path.clone();
                let result = match action {
                    Action::Properties => win_fs::open_folder_properties(&folder),
                    Action::CustomizeFolder => win_fs::open_folder_customize(&folder),
                    _ => win_fs::open_folder_sharing(&folder),
                };
                if let Err(code) = result {
                    self.action_message = Some((
                        win_locale::tr_format!("无法打开文件夹属性：{}", describe_error(code)),
                        false,
                    ));
                }
                cx.notify();
            }
            Action::View(style) => {
                let zoom = match style {
                    win_fs::ShellViewStyle::ExtraLarge => Some(5),
                    win_fs::ShellViewStyle::Large => Some(4),
                    win_fs::ShellViewStyle::Medium => Some(2),
                    win_fs::ShellViewStyle::Small => Some(0),
                    win_fs::ShellViewStyle::List
                    | win_fs::ShellViewStyle::Details
                    | win_fs::ShellViewStyle::Tiles => None,
                };
                let mode = match style {
                    win_fs::ShellViewStyle::ExtraLarge
                    | win_fs::ShellViewStyle::Large
                    | win_fs::ShellViewStyle::Medium
                    | win_fs::ShellViewStyle::Small => ViewMode::Icons,
                    win_fs::ShellViewStyle::List => ViewMode::List,
                    win_fs::ShellViewStyle::Details => ViewMode::Details,
                    win_fs::ShellViewStyle::Tiles => ViewMode::Tiles,
                };
                self.change_view_mode_with_zoom(mode, zoom, cx);
            }
            Action::AutoArrange => {
                self.auto_arrange = !self.auto_arrange;
                self.save_layout_prefs();
                self.action_message = Some((
                    if self.auto_arrange {
                        win_locale::tr("已开启自动排列图标").to_string()
                    } else {
                        win_locale::tr("已关闭自动排列图标").to_string()
                    },
                    true,
                ));
                cx.notify();
            }
            Action::AlignToGrid => {
                self.align_to_grid = !self.align_to_grid;
                self.save_layout_prefs();
                self.action_message = Some((
                    if self.align_to_grid {
                        win_locale::tr("已将图标与网格对齐").to_string()
                    } else {
                        win_locale::tr("已取消将图标与网格对齐").to_string()
                    },
                    true,
                ));
                cx.notify();
            }
            Action::Sort { key, ascending } => {
                if let Some(key) = key {
                    self.sort_key = match key {
                        Key::Name => SortKey::Name,
                        Key::Modified => SortKey::Modified,
                        Key::Type => SortKey::Type,
                        Key::Size => SortKey::Size,
                    };
                }
                self.sort_ascending = match (key, ascending) {
                    (_, Some(value)) => value,
                    (Some(_), None) => true,
                    (None, None) => self.sort_ascending,
                };
                self.apply_sort();
                cx.notify();
            }
        }
    }

    fn open_native_context_menu(
        &mut self,
        kind: ContextMenuKind,
        request: NativeContextMenuRequest,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Use the actual pointer location in physical screen pixels so the
        // native popup opens exactly at the right-clicked row/blank area even
        // on high-DPI or multi-monitor setups.
        let (screen_x, screen_y) = cursor_position().unwrap_or((0, 0));
        let menu_state = self.shell_background_menu_state();
        let background_before: Option<(PathBuf, HashSet<PathBuf>)> = match &request {
            NativeContextMenuRequest::FolderBackground(folder) => {
                std::fs::read_dir(folder).ok().map(|iter| {
                    let set: HashSet<PathBuf> = iter
                        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                        .collect();
                    (folder.clone(), set)
                })
            }
            NativeContextMenuRequest::Items(_) => None,
        };
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    match request {
                        NativeContextMenuRequest::Items(paths) => {
                            match win_fs::run_shell_items_context_menu(
                                &paths, screen_x, screen_y, true,
                            ) {
                                Ok(item_action) => {
                                    let shift = win_sysinfo::shift_key_down();
                                    let deleted = detect_native_deleted_paths(&paths);
                                    Ok((None, item_action, deleted, paths, Vec::new(), shift))
                                }
                                Err(code) => Err(code),
                            }
                        }
                        NativeContextMenuRequest::FolderBackground(folder) => {
                            win_fs::run_folder_background_context_menu_with_state(
                                &folder, screen_x, screen_y, menu_state,
                            )
                            .map(|action| {
                                let created = if let Some((dir, before)) = background_before {
                                    let mut created: Vec<PathBuf> = std::fs::read_dir(&dir)
                                        .ok()
                                        .into_iter()
                                        .flatten()
                                        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                                        .filter(|path| !before.contains(path))
                                        .collect();
                                    created.sort();
                                    created
                                } else {
                                    Vec::new()
                                };
                                (action, None, Vec::new(), Vec::new(), created, false)
                            })
                        }
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok((action, item_action, deleted, menu_paths, created, shift)) => {
                        if let Some(win_fs::ShellItemAction::Delete) = item_action {
                            this.begin_delete_paths(menu_paths, shift, cx);
                            cx.notify();
                            return;
                        }
                        if let Some(win_fs::ShellItemAction::Properties) = item_action {
                            let paths = menu_paths;
                            cx.spawn(async move |this, cx| {
                                let result = cx
                                    .background_spawn(async move {
                                        if paths.len() == 1 {
                                            win_sysinfo::show_properties(&paths[0])
                                        } else {
                                            win_fs::show_multi_properties(&paths)
                                        }
                                    })
                                    .await;
                                if let Err(code) = result {
                                    let _ = this.update(cx, |app, cx| {
                                        if let Some(tab) = app.tabs.get_mut(app.active) {
                                            tab.error = Some(code);
                                        }
                                        cx.notify();
                                    });
                                }
                            })
                            .detach();
                            return;
                        }
                        if !deleted.is_empty() {
                            let message = if deleted.len() == 1 {
                                let name = deleted[0]
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string())
                                    .unwrap_or_else(|| deleted[0].display().to_string());
                                win_locale::tr_format!("已移到回收站：{name}")
                            } else {
                                win_locale::tr_format!("已移动 {} 个项目到回收站", deleted.len())
                            };
                            this.push_undo(UndoOp::Deleted { paths: deleted });
                            this.action_message = Some((message, true));
                        }
                        if !created.is_empty() {
                            let message = if created.len() == 1 {
                                let name = created[0]
                                    .file_name()
                                    .map(|name| name.to_string_lossy().to_string())
                                    .unwrap_or_else(|| created[0].display().to_string());
                                win_locale::tr_format!("已新建：{name}")
                            } else {
                                win_locale::tr_format!("已新建 {} 个项目", created.len())
                            };
                            for path in created {
                                let is_dir = path.is_dir();
                                this.push_undo(UndoOp::Created { path, is_dir });
                            }
                            this.action_message = Some((message, true));
                        }
                        if let Some(action) = action {
                            this.apply_shell_background_action(action, window, cx);
                        } else {
                            // Native verbs (rename/delete/new/open-with) may
                            // have changed the folder; refresh so the list
                            // stays in sync.
                            this.reload(cx);
                        }
                    }
                    Err(code) => {
                        this.show_custom_context_menu(kind, cursor, window, cx);
                        this.action_message = Some((
                            win_locale::tr_format!(
                                "无法打开系统右键菜单，已回退内置菜单：{}",
                                describe_error(code)
                            ),
                            false,
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_custom_context_menu(
        &mut self,
        kind: ContextMenuKind,
        cursor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let viewport = window.viewport_size();
        let menu_w = px(236.);
        let menu_h = px(self.context_menu_height(kind));
        let margin = px(6.);
        let x = cursor
            .x
            .max(margin)
            .min((viewport.width - menu_w - margin).max(margin));
        let y = cursor
            .y
            .max(margin)
            .min((viewport.height - menu_h - margin).max(margin));
        self.context_menu = Some(ContextMenuState {
            kind,
            position: point(x, y),
        });
        cx.notify();
    }

    fn run_menu_action(
        &mut self,
        action: MenuAction,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        match action {
            MenuAction::Open => {
                let selected = self.selected_paths();
                if selected.len() > 1 {
                    for path in selected {
                        if let Err(code) = win_sysinfo::open_path(&path) {
                            self.tabs[self.active].error = Some(code);
                            cx.notify();
                            break;
                        }
                    }
                } else if let Some(path) = self.rename_target() {
                    if path.is_dir() {
                        self.navigate_to(path, true, cx);
                    } else if let Err(code) = win_sysinfo::open_path(&path) {
                        self.tabs[self.active].error = Some(code);
                        cx.notify();
                    }
                }
            }
            MenuAction::Cut => self.copy_selected(true, cx),
            MenuAction::Copy => self.copy_selected(false, cx),
            MenuAction::Paste => self.paste_clipboard(window, cx),
            MenuAction::Rename => self.begin_rename(window, cx),
            MenuAction::Delete => self.begin_delete_mode(shift, cx),
            MenuAction::RestoreRecycle => self.restore_selected_recycle(window, cx),
            MenuAction::EmptyRecycleBin => {
                if !self.visible_entries().is_empty() {
                    self.delete_prompt = Some(DeletePrompt::EmptyRecycleBin);
                }
            }
            MenuAction::NewFolder => self.begin_new_folder(window, cx),
            MenuAction::NewTextDocument => self.begin_new_text_document(window, cx),
            MenuAction::Refresh => self.reload(cx),
            MenuAction::Properties => self.properties_selected(cx),
            MenuAction::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.reload(cx);
            }
            MenuAction::AutoFitColumns => {
                let entries = self.visible_entries();
                let mut max0 = 0.0f32;
                let mut max1 = 0.0f32;
                let mut max2 = 0.0f32;
                for entry in &entries {
                    max0 = max0.max(estimate_text_width(&format_timestamp(entry.modified), 12.5));
                    max1 = max1.max(estimate_text_width(&entry.type_label, 12.5));
                    let size_text = if entry.is_dir {
                        String::new()
                    } else {
                        format_size(entry.size)
                    };
                    max2 = max2.max(estimate_text_width(&size_text, 12.5));
                }
                self.col_widths = [
                    (max0 + 38.0).clamp(80.0, 360.0).round(),
                    (max1 + 38.0).clamp(70.0, 260.0).round(),
                    (max2 + 38.0).clamp(70.0, 220.0).round(),
                ];
                cx.notify();
            }
            MenuAction::ResetColumns => {
                self.col_widths = [132.0, 108.0, 110.0];
                cx.notify();
            }
            MenuAction::SortBy(key) => {
                self.sort_key = key;
                self.sort_ascending = true;
                self.apply_sort();
                self.action_message = Some((
                    win_locale::tr_format!("排序：{}", sort_key_label(key)),
                    true,
                ));
                cx.notify();
            }
            MenuAction::SortDirection(ascending) => {
                self.sort_ascending = ascending;
                self.apply_sort();
                self.action_message = Some((
                    win_locale::tr_format!(
                        "排序：{}{}",
                        sort_key_label(self.sort_key),
                        if ascending {
                            win_locale::tr("递增")
                        } else {
                            win_locale::tr("递减")
                        }
                    ),
                    true,
                ));
                cx.notify();
            }
            MenuAction::ShellMore => {
                let paths = self.selected_paths();
                let folder = self.tabs[self.active].path.clone();
                let special = self.tabs[self.active].special;
                let menu_state = self.shell_background_menu_state();
                // The native Shell context menu runs a modal message loop;
                // show it on a worker thread so it never re-enters the GPUI
                // window procedure while the app state is borrowed. An empty
                // selection opens the real current-folder background menu
                // (desktop root only for special shell pages such as This PC).
                cx.spawn_in(window, async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            if paths.is_empty() {
                                if special.is_some() {
                                    win_fs::run_shell_background_context_menu_with_state(
                                        0,
                                        0,
                                        win_fs::ShellBackgroundMenuState::default(),
                                    )
                                    .map(|action| (action, None, Vec::new(), Vec::new(), false))
                                } else {
                                    win_fs::run_folder_background_context_menu_with_state(
                                        &folder, 0, 0, menu_state,
                                    )
                                    .map(|action| (action, None, Vec::new(), Vec::new(), false))
                                }
                            } else {
                                match win_fs::run_shell_items_context_menu(&paths, 0, 0, true) {
                                    Ok(item_action) => {
                                        let shift = win_sysinfo::shift_key_down();
                                        let deleted = detect_native_deleted_paths(&paths);
                                        Ok((None, item_action, deleted, paths, shift))
                                    }
                                    Err(code) => Err(code),
                                }
                            }
                        })
                        .await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        match result {
                            Ok((action, item_action, deleted, menu_paths, shift)) => {
                                if let Some(win_fs::ShellItemAction::Delete) = item_action {
                                    this.begin_delete_paths(menu_paths, shift, cx);
                                    cx.notify();
                                    return;
                                }
                                if let Some(win_fs::ShellItemAction::Properties) = item_action {
                                    let paths = menu_paths;
                                    cx.spawn(async move |this, cx| {
                                        let result = cx
                                            .background_spawn(async move {
                                                if paths.len() == 1 {
                                                    win_sysinfo::show_properties(&paths[0])
                                                } else {
                                                    win_fs::show_multi_properties(&paths)
                                                }
                                            })
                                            .await;
                                        if let Err(code) = result {
                                            let _ = this.update(cx, |app, cx| {
                                                if let Some(tab) = app.tabs.get_mut(app.active) {
                                                    tab.error = Some(code);
                                                }
                                                cx.notify();
                                            });
                                        }
                                    })
                                    .detach();
                                    return;
                                }
                                if !deleted.is_empty() {
                                    this.push_undo(UndoOp::Deleted { paths: deleted });
                                }
                                if let Some(action) = action {
                                    this.apply_shell_background_action(action, window, cx);
                                } else {
                                    this.reload(cx);
                                }
                            }
                            Err(code) => {
                                this.action_message = Some((
                                    win_locale::tr_format!(
                                        "无法打开系统菜单：{}",
                                        describe_error(code)
                                    ),
                                    false,
                                ))
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn begin_new_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            self.action_message =
                Some((win_locale::tr("无法在此位置新建文件夹").to_string(), false));
            cx.notify();
            return;
        }
        let parent = self.active_path();
        let mut name = win_locale::tr("新建文件夹").to_string();
        let mut result = create_folder(&parent, &name);
        let mut suffix = 2u32;
        while let Err(code) = result {
            if code != 183 || suffix > 999 {
                self.action_message = Some((
                    win_locale::tr_format!("无法新建文件夹：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
                return;
            }
            name = win_locale::tr_format!("新建文件夹 ({})", suffix);
            suffix += 1;
            result = create_folder(&parent, &name);
        }
        let Ok(path) = result else {
            return;
        };
        let path_clone = path.clone();
        self.reload(cx);
        let tab = &mut self.tabs[self.active];
        tab.selected = vec![path.clone()];
        tab.anchor = Some(path);
        self.action_message = None;
        // Windows creates the folder immediately and enters inline rename with
        // the whole default name selected.
        self.begin_rename(window, cx);
        self.pending_created = Some(path_clone);
    }

    fn begin_new_text_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            self.action_message = Some((
                win_locale::tr("无法在此位置新建文本文档").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        let parent = self.active_path();
        match create_text_document(&parent) {
            Ok(path) => {
                let path_clone = path.clone();
                self.reload(cx);
                let tab = &mut self.tabs[self.active];
                tab.selected = vec![path.clone()];
                tab.anchor = Some(path);
                self.action_message = None;
                self.begin_rename(window, cx);
                self.pending_created = Some(path_clone);
            }
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("无法新建文本文档：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
            }
        }
    }

    fn begin_new_zip_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            self.action_message = Some((
                win_locale::tr("无法在此位置新建压缩文件夹").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        let parent = self.active_path();
        match create_zip_folder(&parent) {
            Ok(path) => {
                let path_clone = path.clone();
                self.reload(cx);
                let tab = &mut self.tabs[self.active];
                tab.selected = vec![path.clone()];
                tab.anchor = Some(path);
                self.action_message = None;
                self.begin_rename(window, cx);
                self.pending_created = Some(path_clone);
            }
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("无法新建压缩文件夹：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
            }
        }
    }

    fn begin_new_bitmap_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            self.action_message = Some((
                win_locale::tr("无法在此位置新建位图图像").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        let parent = self.active_path();
        match create_bitmap_image(&parent) {
            Ok(path) => {
                let path_clone = path.clone();
                self.reload(cx);
                let tab = &mut self.tabs[self.active];
                tab.selected = vec![path.clone()];
                tab.anchor = Some(path);
                self.action_message = None;
                self.begin_rename(window, cx);
                self.pending_created = Some(path_clone);
            }
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("无法新建位图图像：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
            }
        }
    }

    fn begin_new_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            self.action_message = Some((
                win_locale::tr("无法在此位置新建快捷方式").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        let parent = self.active_path();
        let selected = self.rename_target().filter(|path| path.exists());
        let target = selected.clone().unwrap_or_else(|| parent.clone());
        let preferred = selected.as_ref().and_then(|path| {
            path.file_name()
                .map(|name| win_locale::tr_format!("{} - 快捷方式", name.to_string_lossy()))
        });
        match create_shortcut(&parent, &target, preferred.as_deref()) {
            Ok(path) => {
                let path_clone = path.clone();
                self.reload(cx);
                let tab = &mut self.tabs[self.active];
                tab.selected = vec![path.clone()];
                tab.anchor = Some(path);
                self.action_message = None;
                self.begin_rename(window, cx);
                self.pending_created = Some(path_clone);
            }
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("无法新建快捷方式：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
            }
        }
    }

    fn can_undo(&self) -> bool {
        self.recycle_op.is_none() && self.operation.is_none() && self.undo_stack.last().is_some()
    }

    fn push_undo(&mut self, op: UndoOp) {
        self.redo_stack.clear();
        if self.undo_stack.len() >= 24 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(op);
    }

    fn push_redo(&mut self, op: UndoOp) {
        if self.redo_stack.len() >= 24 {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(op);
    }

    fn push_undo_keep_redo(&mut self, op: UndoOp) {
        if self.undo_stack.len() >= 24 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(op);
    }

    /// Applies an undo descriptor backward (`forward == false`) or forward
    /// (redo, `forward == true`). Recycle-bin undo is asynchronous and handled
    /// separately by `undo_last`; this helper covers all filesystem-local ops.
    fn apply_history_op(op: &UndoOp, forward: bool) -> Result<(), u32> {
        match op {
            UndoOp::Rename { from, to } => {
                let (src, dst) = if forward { (from, to) } else { (to, from) };
                let Some(name) = dst.file_name().and_then(|n| n.to_str()) else {
                    return Err(123);
                };
                if !src.exists() {
                    return Err(2);
                }
                rename_entry(src, name).map(|_| ())
            }
            UndoOp::Created { path, is_dir } => {
                if forward {
                    let Some(parent) = path.parent() else {
                        return Err(3);
                    };
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        return Err(123);
                    };
                    if path.exists() {
                        return Err(183);
                    }
                    if *is_dir {
                        create_folder(parent, name).map(|_| ())
                    } else {
                        std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(path)
                            .map(|_| ())
                            .map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
                    }
                } else if path.exists() {
                    if path.is_dir()
                        && std::fs::read_dir(path)
                            .map(|mut iter| iter.next().is_some())
                            .unwrap_or(false)
                    {
                        return Err(145); // ERROR_DIR_NOT_EMPTY; never delete user data
                    }
                    // Undo must be recoverable: recycle instead of permanently deleting.
                    delete_to_recycle_bin(path)
                } else {
                    Ok(())
                }
            }
            UndoOp::Moved { pairs } => {
                let ordered: Vec<&(PathBuf, PathBuf)> = if forward {
                    pairs.iter().collect()
                } else {
                    pairs.iter().rev().collect()
                };
                for (from, to) in ordered {
                    let (src, dst) = if forward { (from, to) } else { (to, from) };
                    if !src.exists() {
                        return Err(2);
                    }
                    let Some(parent) = dst.parent() else {
                        return Err(3);
                    };
                    move_entry(src, parent)?;
                }
                Ok(())
            }
            UndoOp::Copied { pairs } => {
                if forward {
                    for (src, dst) in pairs {
                        copy_entry_to(src, dst)?;
                    }
                } else {
                    for (_, dst) in pairs.iter().rev() {
                        if dst.exists() {
                            // Recycle so undoing a copy never destroys data irreversibly.
                            delete_to_recycle_bin(dst)?;
                        }
                    }
                }
                Ok(())
            }
            UndoOp::Deleted { paths } => {
                if forward {
                    for path in paths {
                        if path.exists() {
                            delete_to_recycle_bin(path)?;
                        }
                    }
                }
                Ok(())
            }
            UndoOp::Unsupported { .. } => Ok(()),
        }
    }

    fn undo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(op) = self.undo_stack.pop() else {
            self.action_message = Some((win_locale::tr("没有可撤销的操作").to_string(), false));
            cx.notify();
            return;
        };
        let label = op.label();
        if matches!(op, UndoOp::Unsupported { .. }) {
            self.action_message = Some((win_locale::tr_format!("无法撤销{}操作", label), false));
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if let UndoOp::Deleted { paths } = op {
            self.action_message = Some((win_locale::tr("正在撤销删除…").to_string(), true));
            cx.notify();
            window.focus(&self.focus_handle, cx);
            let paths_for_task = paths.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        let entries = list_recycle_bin();
                        let mut restored = 0usize;
                        for target in &paths_for_task {
                            let found = entries
                                .iter()
                                .filter(|entry| entry.origin.as_ref() == Some(target))
                                .max_by_key(|entry| entry.modified);
                            match found {
                                Some(entry) => match restore_recycle_entry(&entry.path) {
                                    Ok(_) => restored += 1,
                                    Err(code) => return Err((restored, code)),
                                },
                                None => return Err((restored, 2)),
                            }
                        }
                        Ok(restored)
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    match result {
                        Ok(count) => {
                            app.push_redo(UndoOp::Deleted { paths });
                            app.reload(cx);
                            app.action_message = Some((
                                win_locale::tr_format!("已撤销：删除（已还原 {} 个项目）", count),
                                true,
                            ));
                        }
                        Err((restored, code)) => {
                            // Restored items move to redo (re-delete); the rest stay
                            // on the undo stack so a failed restore is not lost.
                            if restored > 0 {
                                app.push_redo(UndoOp::Deleted {
                                    paths: paths[..restored].to_vec(),
                                });
                            }
                            app.push_undo_keep_redo(UndoOp::Deleted {
                                paths: paths[restored..].to_vec(),
                            });
                            app.reload(cx);
                            app.action_message = Some((
                                win_locale::tr_format!("无法撤销删除：{}", describe_error(code)),
                                false,
                            ));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let result = Self::apply_history_op(&op, false);
        match result {
            Ok(()) => {
                self.push_redo(op);
                self.reload(cx);
                self.action_message = Some((win_locale::tr_format!("已撤销：{}", label), true));
            }
            Err(code) => {
                // Keep the record so the user can retry after fixing the cause.
                self.push_undo_keep_redo(op);
                self.action_message = Some((
                    win_locale::tr_format!("无法撤销{}：{}", label, describe_error(code)),
                    false,
                ));
            }
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn redo_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(op) = self.redo_stack.pop() else {
            self.action_message = Some((win_locale::tr("没有可重做的操作").to_string(), false));
            cx.notify();
            return;
        };
        let label = op.label();
        if matches!(op, UndoOp::Unsupported { .. }) {
            self.action_message = Some((win_locale::tr_format!("无法重做{}操作", label), false));
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        match Self::apply_history_op(&op, true) {
            Ok(()) => {
                self.push_undo_keep_redo(op);
                self.reload(cx);
                self.action_message = Some((win_locale::tr_format!("已重做：{}", label), true));
            }
            Err(code) => {
                // Keep the record so redo can be retried after fixing the cause.
                self.push_redo(op);
                self.action_message = Some((
                    win_locale::tr_format!("无法重做{}：{}", label, describe_error(code)),
                    false,
                ));
            }
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn type_ahead_push(&mut self, ch: char, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            return;
        }
        let now = Instant::now();
        let expired = self
            .type_ahead_at
            .is_none_or(|at| now.duration_since(at) > Duration::from_millis(900));
        if expired {
            self.type_ahead.clear();
        }
        self.type_ahead_at = Some(now);
        self.type_ahead.push(ch.to_ascii_lowercase());
        let prefix = self.type_ahead.clone();
        let entries = self.visible_entries();
        if entries.is_empty() {
            return;
        }
        let start = entries
            .iter()
            .position(|entry| {
                self.tabs[self.active]
                    .selected
                    .iter()
                    .any(|p| p == &entry.path)
            })
            .map(|index| (index + 1) % entries.len())
            .unwrap_or(0);
        let found = (0..entries.len())
            .map(|offset| entries[(start + offset) % entries.len()])
            .find(|entry| entry.name.to_lowercase().starts_with(&prefix))
            .map(|entry| entry.path.clone());
        if let Some(path) = found {
            let tab = &mut self.tabs[self.active];
            tab.selected = vec![path.clone()];
            tab.anchor = Some(path);
            cx.notify();
        }
    }

    fn begin_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            return;
        }
        let Some(path) = self.rename_target() else {
            return;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            return;
        }
        // Explorer selects only the base name for files (`.txt` stays
        // unselected), and the whole folder name for directories.
        let select_len = if path.is_file() {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(|stem| stem.len())
                .unwrap_or(name.len())
        } else {
            name.len()
        };
        self.pending = PendingOp::Rename(path);
        self.pending_created = None;
        self.action_message = None;
        self.context_menu = None;
        self.action_input.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
            input.set_selected_range(0..select_len, cx);
        });
        cx.notify();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let ctrl = mods.control;
        let alt = mods.alt;
        let shift = mods.shift;

        if self.close_confirm.is_some() {
            if key == "escape" {
                self.close_confirm = None;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        // Recycle Bin operations show a blocking modal progress dialog; ignore
        // background shortcuts until the worker finishes.
        if self.recycle_op.is_some() {
            cx.stop_propagation();
            return;
        }
        if self.delete_prompt.is_some() {
            match key {
                "escape" | "n" => self.resolve_delete_prompt(false, window, cx),
                "enter" | "y" => self.resolve_delete_prompt(true, window, cx),
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.conflict.is_some() {
            self.resolve_conflict(None, window, cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.address_editing {
            self.cancel_address_edit(window, cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.history_open {
            self.history_open = false;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.toolbar_menu.is_some() {
            self.toolbar_menu = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.context_menu.is_some() {
            self.context_menu = None;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if (ctrl && !alt && key == "l") || (alt && !ctrl && key == "d") {
            self.begin_address_edit(window, cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.pending != PendingOp::None {
            self.cancel_action(window, cx);
            cx.stop_propagation();
            return;
        }

        // While typing in an input, only tab/window shortcuts are allowed; text
        // editing keys (Delete/Backspace/Ctrl+A etc.) belong to the input.
        let search_focused = self.search.read(cx).focus_handle(cx).is_focused(window);
        let action_focused = self
            .action_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let address_focused = self
            .address_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        if address_focused && ctrl && !alt && matches!(key, "a" | "c" | "x" | "v") {
            return;
        }
        if (search_focused || action_focused || address_focused)
            && !(ctrl && !alt && matches!(key, "t" | "w" | "c" | "x" | "v"))
        {
            return;
        }

        if ctrl && !alt {
            if shift && key == "n" {
                self.begin_new_folder(window, cx);
                cx.stop_propagation();
                return;
            }
            match key {
                "a" => {
                    self.select_all_visible(cx);
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    self.copy_selected(false, cx);
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    self.copy_selected(true, cx);
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    self.paste_clipboard(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    if shift {
                        self.redo_last(window, cx);
                    } else {
                        self.undo_last(window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "y" => {
                    self.redo_last(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "n" => {
                    if let Ok(exe) = std::env::current_exe() {
                        let is_multi =
                            exe.file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| {
                                    name.eq_ignore_ascii_case(win_sysinfo::WIN_SHELL_EXE)
                                });
                        let mut cmd = std::process::Command::new(exe);
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                        if is_multi {
                            cmd.arg("files");
                        }
                        let tab = &self.tabs[self.active];
                        if tab.special.is_none() {
                            cmd.arg("--path").arg(&tab.path);
                        }
                        let _ = cmd.spawn();
                    }
                    cx.stop_propagation();
                    return;
                }
                "t" => {
                    self.open_home_tab(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "w" => {
                    if self.tabs.len() <= 1 {
                        window.remove_window();
                    } else {
                        let index = self.active;
                        self.close_tab(index, window, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if alt && !ctrl {
            match key {
                "left" => {
                    self.go_back(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    self.go_forward(window, cx);
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    self.go_up(cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    self.properties_selected(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }

        if !ctrl && !alt {
            match key {
                "up" => {
                    self.move_selection(-1, shift, cx);
                    cx.stop_propagation();
                }
                "down" => {
                    self.move_selection(1, shift, cx);
                    cx.stop_propagation();
                }
                "pageup" => {
                    self.move_selection(-10, shift, cx);
                    cx.stop_propagation();
                }
                "pagedown" => {
                    self.move_selection(10, shift, cx);
                    cx.stop_propagation();
                }
                "home" => {
                    self.select_visible_edge(false, shift, cx);
                    cx.stop_propagation();
                }
                "end" => {
                    self.select_visible_edge(true, shift, cx);
                    cx.stop_propagation();
                }
                "left" if self.is_grid_view() => {
                    self.move_selection(-1, shift, cx);
                    cx.stop_propagation();
                }
                "right" if self.is_grid_view() => {
                    self.move_selection(1, shift, cx);
                    cx.stop_propagation();
                }
                "left" if !shift => {
                    self.go_up_selecting_child(cx);
                    cx.stop_propagation();
                }
                "right" if !shift => {
                    self.open_selected_dir(cx);
                    cx.stop_propagation();
                }
                "f2" => {
                    self.begin_rename(window, cx);
                    cx.stop_propagation();
                }
                "enter" => {
                    self.open_selected_any(cx);
                    cx.stop_propagation();
                }
                "delete" => {
                    self.begin_delete_mode(shift, cx);
                    cx.stop_propagation();
                }
                "f5" => {
                    self.reload(cx);
                    cx.stop_propagation();
                }
                "backspace" if !shift => {
                    self.go_back(window, cx);
                    cx.stop_propagation();
                }
                _ => {
                    if !shift {
                        let ch = if key == "space" {
                            Some(' ')
                        } else if key.len() == 1 {
                            key.chars().next().filter(|c| {
                                c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
                            })
                        } else {
                            None
                        };
                        if let Some(ch) = ch {
                            self.type_ahead_push(ch, cx);
                            cx.stop_propagation();
                        }
                    }
                }
            }
        }
    }

    fn copy_selected(&mut self, cut: bool, cx: &mut Context<Self>) {
        if self.tabs[self.active].special.is_some() {
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let verb = if cut {
            win_locale::tr("剪切")
        } else {
            win_locale::tr("复制")
        };
        let system_ok = write_file_clipboard(&paths, cut).is_ok();
        let message = if paths.len() == 1 {
            let name = paths[0]
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| paths[0].display().to_string());
            if system_ok {
                win_locale::tr_format!("已{}到剪贴板：{}", verb, name)
            } else {
                win_locale::tr_format!("已{}到应用内剪贴板：{}（系统剪贴板不可用）", verb, name)
            }
        } else if system_ok {
            win_locale::tr_format!("已{} {} 个项目到剪贴板", verb, paths.len())
        } else {
            win_locale::tr_format!(
                "已{} {} 个项目到应用内剪贴板（系统剪贴板不可用）",
                verb,
                paths.len()
            )
        };
        self.clipboard = Some((if cut { ClipMode::Cut } else { ClipMode::Copy }, paths));
        self.action_message = Some((message, system_ok));
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)] // One parameter per operation parameter, keeps call sites explicit.
    fn start_file_operation(
        &mut self,
        kind: FileOpKind,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        overwrite: bool,
        clear_clipboard: bool,
        select_target: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || self.recycle_op.is_some() {
            self.action_message = Some((
                if self.recycle_op.is_some() {
                    win_locale::tr("回收站操作正在进行，请等待完成").to_string()
                } else {
                    win_locale::tr("已有文件操作正在进行，请等待完成或取消").to_string()
                },
                false,
            ));
            cx.notify();
            return;
        }
        if sources.is_empty() {
            return;
        }
        let shared = Arc::new(Mutex::new(OpShared {
            bytes_total: 0,
            bytes_done: 0,
            items_total: sources.len(),
            items_done: 0,
            current: String::new(),
            finished: false,
            cancelled: false,
            results: Vec::new(),
            source_results: Vec::new(),
            errors: Vec::new(),
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        self.operation = Some(BackgroundOp {
            kind,
            dest: dest.clone(),
            overwrite,
            select_target,
            clear_clipboard,
            shared: shared.clone(),
            cancel: cancel.clone(),
            started: Instant::now(),
        });
        self.pending = PendingOp::None;
        self.conflict = None;
        self.context_menu = None;
        self.drag = None;
        self.marquee = None;
        self.action_message = None;
        cx.notify();

        let shared_worker = shared.clone();
        let cancel_worker = cancel.clone();
        let sources_worker = sources.clone();
        let dest_worker = dest.clone();
        std::thread::spawn(move || {
            let per_source: Vec<u64> = sources_worker
                .iter()
                .map(|src| measure_paths(std::slice::from_ref(src)).0)
                .collect();
            let total: u64 = per_source.iter().sum();
            {
                let mut state = shared_worker.lock().unwrap_or_else(|err| err.into_inner());
                state.bytes_total = total;
            }
            let mut results = Vec::new();
            let mut source_results = Vec::new();
            let mut errors = Vec::new();
            let mut cancelled = false;
            let mut base_bytes = 0u64;
            for (index, src) in sources_worker.iter().enumerate() {
                if cancel_worker.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let name = src
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                shared_worker
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .current = name;
                let mut report = |done: u64, current: &str| {
                    if let Ok(mut state) = shared_worker.lock() {
                        let total_done = base_bytes.saturating_add(done);
                        state.bytes_done = total_done;
                        if state.bytes_total < total_done {
                            state.bytes_total = total_done;
                        }
                        state.current = current.to_string();
                    }
                };
                let result = match kind {
                    FileOpKind::Copy => copy_entry_with_progress(
                        src,
                        &dest_worker,
                        overwrite,
                        &cancel_worker,
                        &mut report,
                    ),
                    FileOpKind::Move => move_entry_with_progress(
                        src,
                        &dest_worker,
                        overwrite,
                        &cancel_worker,
                        &mut report,
                    ),
                };
                match result {
                    Ok(path) => {
                        results.push(path);
                        source_results.push(src.clone());
                        base_bytes = base_bytes.saturating_add(per_source[index]);
                        let mut state = shared_worker.lock().unwrap_or_else(|err| err.into_inner());
                        state.items_done += 1;
                        state.bytes_done = base_bytes.min(state.bytes_total);
                    }
                    Err(code) if code == ERR_CANCELLED => {
                        cancelled = true;
                        break;
                    }
                    Err(code) => {
                        errors.push(code);
                        base_bytes = base_bytes.saturating_add(per_source[index]);
                        let mut state = shared_worker.lock().unwrap_or_else(|err| err.into_inner());
                        state.items_done += 1;
                        state.bytes_done = base_bytes.min(state.bytes_total);
                    }
                }
            }
            if let Ok(mut state) = shared_worker.lock() {
                state.finished = true;
                state.cancelled = cancelled;
                state.results = results;
                state.source_results = source_results;
                state.errors = errors;
                state.current.clear();
            }
        });

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let Some(this) = this.upgrade() else {
                    break;
                };
                if this.update(cx, |app, cx| app.poll_file_operation(&shared, cx)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn begin_file_operation_with_conflicts(
        &mut self,
        kind: FileOpKind,
        sources: Vec<PathBuf>,
        dest: PathBuf,
        cut_clipboard: bool,
        select_target: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() || self.recycle_op.is_some() {
            self.action_message = Some((
                if self.recycle_op.is_some() {
                    win_locale::tr("回收站操作正在进行，请等待完成").to_string()
                } else {
                    win_locale::tr("已有文件操作正在进行，请等待完成或取消").to_string()
                },
                false,
            ));
            cx.notify();
            return;
        }
        if sources.is_empty() {
            return;
        }
        let conflicts = if kind == FileOpKind::Copy {
            // Copying into the same folder produces " - 副本" duplicates, so
            // those sources never conflict with themselves.
            let dest_canon = std::fs::canonicalize(&dest).ok();
            let conflict_sources: Vec<PathBuf> = sources
                .iter()
                .filter(|src| {
                    let same = src
                        .parent()
                        .and_then(|parent| std::fs::canonicalize(parent).ok())
                        .zip(dest_canon.clone())
                        .is_some_and(|(a, b)| a == b);
                    !same
                })
                .cloned()
                .collect();
            existing_conflicts(&conflict_sources, &dest)
        } else {
            existing_conflicts(&sources, &dest)
        };
        if !conflicts.is_empty() {
            self.conflict = Some(ConflictDialog {
                kind,
                sources,
                dest,
                conflicts,
                cut_clipboard,
                select_target,
            });
            self.pending = PendingOp::None;
            self.context_menu = None;
            self.drag = None;
            self.action_message = None;
            cx.notify();
            return;
        }
        self.start_file_operation(kind, sources, dest, false, cut_clipboard, select_target, cx);
    }

    fn resolve_conflict(
        &mut self,
        replace: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.conflict.take() else {
            return;
        };
        let ConflictDialog {
            kind,
            sources,
            dest,
            conflicts,
            cut_clipboard,
            select_target,
        } = dialog;
        let Some(overwrite) = replace else {
            self.action_message = Some((win_locale::tr("已取消操作").to_string(), false));
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        };
        let sources = if overwrite {
            sources
        } else {
            sources
                .into_iter()
                .filter(|src| {
                    src.file_name()
                        .map(|name| dest.join(name))
                        .is_some_and(|target| !conflicts.iter().any(|c| c == &target))
                })
                .collect::<Vec<_>>()
        };
        if sources.is_empty() {
            self.action_message = Some((win_locale::tr("已跳过所有同名项目").to_string(), false));
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        self.start_file_operation(
            kind,
            sources,
            dest,
            overwrite,
            cut_clipboard,
            select_target,
            cx,
        );
    }

    fn handle_external_drop(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        if let Some(special) = self.tabs[self.active].special {
            if special == SpecialView::RecycleBin {
                let sources: Vec<PathBuf> = paths
                    .paths()
                    .iter()
                    .filter(|path| path.exists() && !is_recycle_payload(path))
                    .cloned()
                    .collect();
                if sources.is_empty() {
                    self.action_message =
                        Some((win_locale::tr("没有可移到回收站的项目").to_string(), false));
                    cx.notify();
                    return;
                }
                let mut deleted = 0usize;
                let mut failed = 0usize;
                let mut last_error = 0u32;
                for source in &sources {
                    match delete_to_recycle_bin(source) {
                        Ok(()) => deleted += 1,
                        Err(code) => {
                            failed += 1;
                            last_error = code;
                        }
                    }
                }
                self.clipboard = None;
                self.reload(cx);
                self.refresh_inactive_tabs(cx);
                self.action_message = Some(if deleted > 0 && failed == 0 {
                    (
                        win_locale::tr_format!("已移到回收站 {deleted} 个项目"),
                        true,
                    )
                } else if deleted > 0 {
                    (
                        win_locale::tr_format!(
                            "已移到回收站 {deleted} 个项目，{failed} 个失败：{}",
                            describe_error(last_error)
                        ),
                        false,
                    )
                } else {
                    (
                        win_locale::tr_format!("移到回收站失败：{}", describe_error(last_error)),
                        false,
                    )
                });
                cx.notify();
                return;
            }
            self.action_message = Some((win_locale::tr("无法将项目放入此位置").to_string(), false));
            cx.notify();
            return;
        }
        let sources: Vec<PathBuf> = paths.paths().to_vec();
        if sources.is_empty() {
            return;
        }
        let dest = self.active_path();
        if sources.iter().all(|p| p.parent() == Some(dest.as_path())) {
            self.action_message =
                Some((win_locale::tr("这些项目已在该文件夹中").to_string(), false));
            cx.notify();
            return;
        }
        self.begin_file_operation_with_conflicts(FileOpKind::Copy, sources, dest, false, None, cx);
    }

    fn poll_file_operation(
        &mut self,
        shared: &Arc<Mutex<OpShared>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let finished = shared.lock().map(|state| state.finished).unwrap_or(true);
        if !finished {
            cx.notify();
            return false;
        }
        if !self
            .operation
            .as_ref()
            .is_some_and(|op| Arc::ptr_eq(&op.shared, shared))
        {
            return true;
        }
        let Some(op) = self.operation.take() else {
            return true;
        };
        let (cancelled, results, source_results, errors) = {
            let state = shared.lock().unwrap_or_else(|err| err.into_inner());
            (
                state.cancelled,
                state.results.clone(),
                state.source_results.clone(),
                state.errors.clone(),
            )
        };
        let moved_count = results.len();
        if !op.overwrite && !results.is_empty() {
            match op.kind {
                FileOpKind::Copy => {
                    let pairs: Vec<(PathBuf, PathBuf)> = source_results
                        .iter()
                        .cloned()
                        .zip(results.iter().cloned())
                        .collect();
                    if !pairs.is_empty() {
                        self.push_undo(UndoOp::Copied { pairs });
                    }
                }
                FileOpKind::Move => {
                    let pairs: Vec<(PathBuf, PathBuf)> = source_results
                        .iter()
                        .cloned()
                        .zip(results.iter().cloned())
                        .collect();
                    if !pairs.is_empty() {
                        self.push_undo(UndoOp::Moved { pairs });
                    }
                }
            }
        }
        let active_is_dest = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.path == op.dest);
        // Always refresh the active view so moved/copied sources disappear even
        // when the destination is a tab or sidebar folder other than the active one.
        self.reload(cx);
        self.refresh_inactive_tabs(cx);
        if active_is_dest {
            let tab = &mut self.tabs[self.active];
            if let Some(target) = &op.select_target {
                if tab.entries.iter().any(|entry| &entry.path == target) {
                    tab.selected = vec![target.clone()];
                    tab.anchor = Some(target.clone());
                }
            } else if !results.is_empty() {
                tab.selected = results.clone();
                tab.anchor = results.last().cloned();
            }
        }
        if op.clear_clipboard && op.kind == FileOpKind::Move && moved_count > 0 {
            let _ = clear_file_clipboard();
            self.clipboard = None;
        }
        let verb = op.kind.verb();
        let ok = errors.is_empty() && !cancelled;
        let message = if cancelled {
            win_locale::tr_format!("已取消{}操作，已完成 {} 个项目", verb, moved_count)
        } else if moved_count == 0 {
            let code = errors.first().copied().unwrap_or(1);
            win_locale::tr_format!("无法{}：{}", verb, describe_error(code))
        } else if let Some(target) = &op.select_target {
            let target_name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| target.display().to_string());
            if let Some(code) = errors.first() {
                win_locale::tr_format!(
                    "已{} {} 个项目到“{}”，部分失败：{}",
                    verb,
                    moved_count,
                    target_name,
                    describe_error(*code)
                )
            } else {
                win_locale::tr_format!("已{} {} 个项目到“{}”", verb, moved_count, target_name)
            }
        } else if moved_count == 1 {
            let name = results[0]
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            win_locale::tr_format!("已{}：{}", verb, name)
        } else if let Some(code) = errors.first() {
            win_locale::tr_format!(
                "已{} {} 个项目，部分失败：{}",
                verb,
                moved_count,
                describe_error(*code)
            )
        } else {
            win_locale::tr_format!("已{} {} 个项目", verb, moved_count)
        };
        self.action_message = Some((message, ok));
        self.pending = PendingOp::None;
        cx.notify();
        true
    }

    fn cancel_operation(&mut self, cx: &mut Context<Self>) {
        if let Some(op) = &self.operation {
            op.cancel.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_some() || self.recycle_op.is_some() {
            self.action_message = Some((
                if self.recycle_op.is_some() {
                    win_locale::tr("回收站操作正在进行，请等待完成").to_string()
                } else {
                    win_locale::tr("已有文件操作正在进行，请等待完成或取消").to_string()
                },
                false,
            ));
            cx.notify();
            return;
        }
        if self.tabs[self.active].special.is_some() {
            self.action_message = Some((win_locale::tr("无法在此位置粘贴项目").to_string(), false));
            cx.notify();
            return;
        }
        let dest = self.active_path();

        // Prefer the real system clipboard (CF_HDROP) so files copied in Windows
        // Explorer can be pasted here, and our copy/cut works in Explorer too.
        let (paths, cut) = match read_file_clipboard() {
            Ok(Some((paths, cut))) => (paths, cut),
            Ok(None) => match self.clipboard.clone() {
                Some((mode, paths)) if !paths.is_empty() => (paths, mode == ClipMode::Cut),
                _ => {
                    self.action_message = Some((
                        win_locale::tr("剪贴板中没有可粘贴的文件").to_string(),
                        false,
                    ));
                    cx.notify();
                    return;
                }
            },
            Err(code) => {
                self.action_message = Some((
                    win_locale::tr_format!("无法读取系统剪贴板：{}", describe_error(code)),
                    false,
                ));
                cx.notify();
                return;
            }
        };
        let kind = if cut {
            FileOpKind::Move
        } else {
            FileOpKind::Copy
        };
        self.begin_file_operation_with_conflicts(kind, paths, dest, cut, None, cx);
        let _ = window;
    }

    fn begin_delete(&mut self, cx: &mut Context<Self>) {
        self.begin_delete_mode(false, cx);
    }

    fn begin_delete_mode(&mut self, permanent: bool, cx: &mut Context<Self>) {
        let paths = self.selected_paths();
        self.begin_delete_paths(paths, permanent, cx);
    }

    /// Starts the deletion confirmation for an explicit path list. Used by the
    /// native item context menu's rerouted Delete command so it shares the
    /// in-app recycle-bin path and undo history with the Delete key.
    fn begin_delete_paths(&mut self, paths: Vec<PathBuf>, permanent: bool, cx: &mut Context<Self>) {
        if self.recycle_op.is_some() {
            self.action_message = Some((
                win_locale::tr("回收站操作正在进行，请等待完成").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        if paths.is_empty() {
            return;
        }
        let Some(prompt) = delete_prompt_for(paths, permanent, self.tabs[self.active].special)
        else {
            self.action_message = Some((win_locale::tr("无法在此位置删除项目").to_string(), false));
            cx.notify();
            return;
        };
        self.delete_prompt = Some(prompt);
        self.pending = PendingOp::None;
        self.context_menu = None;
        self.history_open = false;
        self.action_message = None;
        cx.notify();
    }

    fn resolve_delete_prompt(
        &mut self,
        confirm: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(prompt) = self.delete_prompt.take() else {
            return;
        };
        if !confirm {
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        match prompt {
            DeletePrompt::Recycle(paths) => self.delete_paths_to_recycle(paths, window, cx),
            DeletePrompt::PermanentFiles(paths) => self.permanent_delete_files(paths, window, cx),
            DeletePrompt::PermanentRecycle(paths) => {
                self.permanent_delete_recycle(paths, window, cx)
            }
            DeletePrompt::EmptyRecycleBin => self.empty_recycle_bin_confirmed(cx),
        }
    }

    fn cancel_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let PendingOp::Rename(path) = self.pending.clone()
            && self.pending_created.as_ref() == Some(&path)
        {
            self.pending_created = None;
            let is_dir = path.is_dir();
            self.push_undo(UndoOp::Created { path, is_dir });
        }
        self.pending = PendingOp::None;
        self.action_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn finish_action(
        &mut self,
        message: String,
        success: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pending = PendingOp::None;
        self.action_message = Some((message, success));
        self.action_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn submit_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.pending.clone();
        match pending {
            PendingOp::Rename(path) => {
                let name = self.action_input.read(cx).value().trim().to_string();
                let same = path
                    .file_name()
                    .is_some_and(|current| current.to_string_lossy() == name);
                if same {
                    self.cancel_action(window, cx);
                    return;
                }
                let was_dir = path.is_dir();
                match rename_entry(&path, &name) {
                    Ok(new_path) => {
                        let new_path = new_path.clone();
                        let was_created = self.pending_created.as_ref() == Some(&path);
                        self.pending_created = None;
                        if was_created {
                            self.push_undo(UndoOp::Created {
                                path: new_path.clone(),
                                is_dir: was_dir,
                            });
                        } else {
                            self.push_undo(UndoOp::Rename {
                                from: path.clone(),
                                to: new_path.clone(),
                            });
                        }
                        self.reload(cx);
                        let tab = &mut self.tabs[self.active];
                        tab.selected = vec![new_path.clone()];
                        tab.anchor = Some(new_path);
                        self.finish_action(
                            win_locale::tr_format!("已重命名：{}", name),
                            true,
                            window,
                            cx,
                        );
                    }
                    Err(code) => {
                        self.action_message = Some((
                            win_locale::tr_format!("无法重命名：{}", describe_error(code)),
                            false,
                        ));
                        cx.notify();
                    }
                }
            }
            PendingOp::None => {}
        }
    }

    fn delete_paths_to_recycle(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        let mut deleted: Vec<PathBuf> = Vec::new();
        let mut failed: Vec<(PathBuf, u32)> = Vec::new();
        for path in &paths {
            match delete_to_recycle_bin(path) {
                Ok(()) => deleted.push(path.clone()),
                Err(code) => failed.push((path.clone(), code)),
            }
        }

        if deleted.is_empty() {
            let (_, code) = failed
                .first()
                .cloned()
                .unwrap_or_else(|| (paths[0].clone(), 1));
            self.pending = PendingOp::None;
            self.action_message = Some((
                win_locale::tr_format!("无法删除：{}", describe_error(code)),
                false,
            ));
            cx.notify();
            return;
        }

        if let Some((_, clipped)) = self.clipboard.as_mut() {
            clipped.retain(|p| !deleted.iter().any(|d| d == p));
        }
        if self
            .clipboard
            .as_ref()
            .is_some_and(|(_, clipped)| clipped.is_empty())
        {
            self.clipboard = None;
        }
        self.push_undo(UndoOp::Deleted {
            paths: deleted.clone(),
        });

        self.reload(cx);
        if failed.is_empty() {
            let message = if deleted.len() == 1 {
                let name = deleted[0]
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| deleted[0].display().to_string());
                win_locale::tr_format!("已移到回收站：{}", name)
            } else {
                win_locale::tr_format!("已移动 {} 个项目到回收站", deleted.len())
            };
            self.finish_action(message, true, window, cx);
        } else {
            let (_, code) = &failed[0];
            let message = win_locale::tr_format!(
                "已移动 {} 个项目到回收站，{} 个失败：{}",
                deleted.len(),
                failed.len(),
                describe_error(*code)
            );
            self.pending = PendingOp::None;
            self.action_message = Some((message, false));
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn permanent_delete_files(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        let mut deleted: Vec<PathBuf> = Vec::new();
        let mut failed: Vec<(PathBuf, u32)> = Vec::new();
        for path in &paths {
            match delete_path_permanently(path) {
                Ok(()) => deleted.push(path.clone()),
                Err(code) => failed.push((path.clone(), code)),
            }
        }
        if deleted.is_empty() {
            let (_, code) = failed
                .first()
                .cloned()
                .unwrap_or_else(|| (paths[0].clone(), 1));
            self.pending = PendingOp::None;
            self.action_message = Some((
                win_locale::tr_format!("无法永久删除：{}", describe_error(code)),
                false,
            ));
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if let Some((_, clipped)) = self.clipboard.as_mut() {
            clipped.retain(|p| !deleted.iter().any(|d| d == p));
        }
        if self
            .clipboard
            .as_ref()
            .is_some_and(|(_, clipped)| clipped.is_empty())
        {
            self.clipboard = None;
        }
        self.push_undo(UndoOp::Unsupported {
            label: win_locale::tr("永久删除"),
        });
        self.reload(cx);
        let message = if failed.is_empty() {
            if deleted.len() == 1 {
                let name = deleted[0]
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| deleted[0].display().to_string());
                win_locale::tr_format!("已永久删除：{}", name)
            } else {
                win_locale::tr_format!("已永久删除 {} 个项目", deleted.len())
            }
        } else {
            win_locale::tr_format!(
                "已永久删除 {} 个项目，{} 个失败：{}",
                deleted.len(),
                failed.len(),
                describe_error(failed[0].1)
            )
        };
        self.finish_action(message, failed.is_empty(), window, cx);
    }

    fn permanent_delete_recycle(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if self.recycle_op.is_some() {
            self.action_message = Some((
                win_locale::tr("回收站操作正在进行，请等待完成").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        let single_name = if paths.len() == 1 {
            let target = &paths[0];
            self.tabs
                .get(self.active)
                .and_then(|tab| {
                    tab.entries
                        .iter()
                        .find(|entry| entry.path == *target)
                        .map(|entry| {
                            entry
                                .display_name
                                .clone()
                                .unwrap_or_else(|| entry.name.clone())
                        })
                })
                .or_else(|| {
                    target
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
        } else {
            None
        };
        self.start_recycle_op(RecycleOpKind::Delete, paths, single_name, cx);
    }

    fn restore_selected_recycle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recycle_op.is_some() {
            self.action_message = Some((
                win_locale::tr("回收站操作正在进行，请等待完成").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        let single_name = if paths.len() == 1 {
            self.tabs
                .get(self.active)
                .and_then(|tab| {
                    tab.entries
                        .iter()
                        .find(|entry| entry.path == paths[0])
                        .map(|entry| {
                            entry
                                .display_name
                                .clone()
                                .unwrap_or_else(|| entry.name.clone())
                        })
                })
                .or_else(|| {
                    paths[0]
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
        } else {
            None
        };
        self.start_recycle_op(RecycleOpKind::Restore, paths, single_name, cx);
        let _ = window;
    }

    fn empty_recycle_bin_confirmed(&mut self, cx: &mut Context<Self>) {
        if self.tabs[self.active].special != Some(SpecialView::RecycleBin) {
            return;
        }
        if self.recycle_op.is_some() {
            self.delete_prompt = None;
            self.action_message = Some((
                win_locale::tr("回收站操作正在进行，请等待完成").to_string(),
                false,
            ));
            cx.notify();
            return;
        }
        self.delete_prompt = None;
        self.start_recycle_op(RecycleOpKind::Empty, Vec::new(), None, cx);
    }

    fn start_recycle_op(
        &mut self,
        kind: RecycleOpKind,
        paths: Vec<PathBuf>,
        single_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.recycle_op.is_some() || self.operation.is_some() {
            self.action_message = Some((
                if self.recycle_op.is_some() {
                    win_locale::tr("回收站操作正在进行，请等待完成").to_string()
                } else {
                    win_locale::tr("文件操作正在进行，请等待完成或取消").to_string()
                },
                false,
            ));
            self.delete_prompt = None;
            cx.notify();
            return;
        }
        let progress = Arc::new(RecycleProgress::new());
        if kind != RecycleOpKind::Empty {
            progress.begin(paths.len());
        }
        let result_shared: Arc<Mutex<Option<Result<(), u32>>>> = Arc::new(Mutex::new(None));
        self.recycle_op = Some(RecycleOp {
            kind,
            progress: progress.clone(),
            started: Instant::now(),
            single_name,
        });
        self.pending = PendingOp::None;
        self.delete_prompt = None;
        self.conflict = None;
        self.context_menu = None;
        self.drag = None;
        self.marquee = None;
        self.action_message = None;
        cx.notify();

        let worker_progress = progress.clone();
        let worker_result = result_shared.clone();
        std::thread::spawn(move || {
            let outcome = match kind {
                RecycleOpKind::Empty => empty_recycle_bin_with_progress(&worker_progress),
                RecycleOpKind::Delete => {
                    delete_recycle_entries_permanently(&paths, &worker_progress)
                }
                RecycleOpKind::Restore => {
                    restore_recycle_entries_with_progress(&paths, &worker_progress)
                }
            };
            if let Ok(mut slot) = worker_result.lock() {
                *slot = Some(outcome);
            }
        });

        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let done = result_shared
                    .lock()
                    .map(|slot| slot.is_some())
                    .unwrap_or(true);
                if done {
                    let Some(this) = weak.upgrade() else {
                        break;
                    };
                    this.update(cx, |app, cx| {
                        app.finish_recycle_op(&result_shared, &progress, cx);
                    });
                    break;
                }
                let Some(this) = weak.upgrade() else {
                    break;
                };
                this.update(cx, |_app, cx| cx.notify());
            }
        })
        .detach();
    }

    fn finish_recycle_op(
        &mut self,
        result_shared: &Arc<Mutex<Option<Result<(), u32>>>>,
        progress: &Arc<RecycleProgress>,
        cx: &mut Context<Self>,
    ) {
        let outcome = result_shared.lock().ok().and_then(|mut slot| slot.take());
        let Some(result) = outcome else {
            cx.notify();
            return;
        };
        let Some(op) = self.recycle_op.take() else {
            return;
        };
        let total = progress.total.load(Ordering::Relaxed);
        let done = progress.done.load(Ordering::Relaxed);
        let failed = progress.failed.load(Ordering::Relaxed);
        let succeeded = done.saturating_sub(failed);
        let active_recycle = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.special == Some(SpecialView::RecycleBin));
        self.recycle_cache = None;
        if active_recycle {
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.entries.clear();
                tab.selected.clear();
                tab.anchor = None;
            }
            self.reload(cx);
        }
        let (message, success) = match (op.kind, result) {
            (RecycleOpKind::Empty, Ok(())) => (win_locale::tr("回收站已清空").to_string(), true),
            (RecycleOpKind::Empty, Err(code)) => (
                win_locale::tr_format!("清空回收站失败：{}", describe_error(code)),
                false,
            ),
            (RecycleOpKind::Delete, Ok(())) => {
                if total == 1 {
                    (
                        win_locale::tr_format!(
                            "已永久删除：{}",
                            op.single_name
                                .unwrap_or_else(|| win_locale::tr("所选项目").to_string())
                        ),
                        true,
                    )
                } else {
                    (
                        win_locale::tr_format!("已永久删除 {succeeded} 个项目"),
                        true,
                    )
                }
            }
            (RecycleOpKind::Delete, Err(code)) => {
                if succeeded == 0 {
                    (
                        win_locale::tr_format!("无法永久删除：{}", describe_error(code)),
                        false,
                    )
                } else {
                    (
                        win_locale::tr_format!(
                            "已永久删除 {succeeded} 个项目，{failed} 个失败：{}",
                            describe_error(code)
                        ),
                        false,
                    )
                }
            }
            (RecycleOpKind::Restore, Ok(())) => {
                if total == 1 {
                    (
                        win_locale::tr_format!(
                            "已还原到原位置：{}",
                            op.single_name
                                .unwrap_or_else(|| win_locale::tr("所选项目").to_string())
                        ),
                        true,
                    )
                } else {
                    (
                        win_locale::tr_format!("已还原 {succeeded} 个项目到原位置"),
                        true,
                    )
                }
            }
            (RecycleOpKind::Restore, Err(code)) => {
                if succeeded == 0 {
                    (
                        win_locale::tr_format!("还原失败：{}", describe_error(code)),
                        false,
                    )
                } else {
                    (
                        win_locale::tr_format!(
                            "已还原 {succeeded} 个项目，{failed} 个失败：{}",
                            describe_error(code)
                        ),
                        false,
                    )
                }
            }
        };
        self.action_message = Some((message, success));
        cx.notify();
    }

    fn selected_entry(&self) -> Option<&FsEntry> {
        let tab = &self.tabs[self.active];
        let first = tab.selected.first()?;
        tab.entries.iter().find(|entry| &entry.path == first)
    }

    fn visible_entries(&self) -> Vec<&FsEntry> {
        let tab = &self.tabs[self.active];
        let filter = tab.filter.trim().to_ascii_lowercase();
        let is_this_pc = tab.special == Some(SpecialView::ThisPc);
        tab.entries
            .iter()
            .filter(|entry| {
                if is_this_pc && self.this_pc_drives_collapsed {
                    let is_drive = self.drives.iter().any(|drive| drive.path == entry.path);
                    if is_drive {
                        return false;
                    }
                }
                filter.is_empty()
                    || entry.name.to_ascii_lowercase().contains(&filter)
                    || entry
                        .display_name
                        .as_ref()
                        .is_some_and(|alias| alias.to_ascii_lowercase().contains(&filter))
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // Navigation-pane folder tree helpers (expanded drives / folders)
    // -----------------------------------------------------------------------

    fn nav_children_for(&self, path: &Path) -> Vec<PathBuf> {
        if let Some(children) = self.nav_children_cache.borrow().get(path) {
            return children.clone();
        }
        let mut dirs: Vec<PathBuf> = list_directory(path, false)
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.is_dir)
            .map(|entry| entry.path)
            .collect();
        dirs.sort_by(|a, b| {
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
        self.nav_children_cache
            .borrow_mut()
            .insert(path.to_path_buf(), dirs.clone());
        dirs
    }

    // -----------------------------------------------------------------------
    // Rendering
    // -----------------------------------------------------------------------

    fn render_tab_strip(&self, maximized: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let can_close = self.tabs.len() > 1;
        let tabs: Vec<(usize, u64, String, bool, Option<SpecialView>, PathBuf)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                (
                    index,
                    tab.id,
                    tab.title(),
                    index == self.active,
                    tab.special,
                    tab.path.clone(),
                )
            })
            .collect();
        let title_bg = if p.mode == SurfaceMode::Solid {
            themed_rgb(0x0a111e)
        } else {
            p.sidebar
        };
        let active_tab_bg = if p.mode == SurfaceMode::Solid {
            themed_rgb(0x1f232a)
        } else {
            p.card_strong
        };
        let mut strip = h_flex()
            .w_full()
            .h(px(40.))
            .pl(px(8.))
            .gap(px(2.))
            .items_end()
            .bg(title_bg);
        let drag_hover_tab = self.drag.as_ref().filter(|d| d.active).and_then(|d| {
            let index = self.tab_target_at(d.current)?;
            let tab = self.tabs.get(index)?;
            (tab.error.is_none() && tab.path.is_dir() && valid_drop_target(&tab.path, &d.paths))
                .then_some(index)
        });
        for (index, id, title, selected, special, path) in tabs {
            let width = tab_width(&title);
            let is_drop_target = drag_hover_tab == Some(index);
            let tab_shell_icon = match special {
                Some(SpecialView::ThisPc) => self.special_icon_for("shell:MyComputerFolder"),
                Some(SpecialView::Network) => self.special_icon_for("shell:NetworkPlacesFolder"),
                Some(SpecialView::Home) => {
                    self.special_icon_for("shell:::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}")
                }
                Some(SpecialView::Gallery) => {
                    self.special_icon_for("shell:::{E88865EA-0E1C-4E20-9AA6-EDCD0212C87C}")
                }
                Some(SpecialView::RecycleBin) => self.special_icon_for("shell:RecycleBinFolder"),
                Some(SpecialView::Libraries) => self.special_icon_for("shell:Libraries"),
                Some(SpecialView::OneDrive) | None => self.icon_for(&path, true),
            };
            strip = strip.child(
                h_flex()
                    .id(("tab", id))
                    .h(px(31.))
                    .w(px(width))
                    .flex_shrink_0()
                    .pl(px(8.))
                    .pr(px(11.))
                    .gap(px(10.))
                    .items_center()
                    .rounded_t(px(8.))
                    .cursor_pointer()
                    .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
                    .when(!is_drop_target && selected, |d| d.bg(active_tab_bg))
                    .when(!is_drop_target && !selected, |d| {
                        d.hover(|s| s.bg(themed_rgba(0xffffff12)))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.begin_tab_drag(id, event.position, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if this
                            .suppress_click_until
                            .is_some_and(|until| Instant::now() < until)
                        {
                            return;
                        }
                        this.activate_tab(index, window, cx);
                    }))
                    .child(
                        div()
                            .w(px(16.))
                            .h(px(16.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(match tab_shell_icon {
                                Some(image) => img(image)
                                    .w(px(16.))
                                    .h(px(16.))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element(),
                                None => {
                                    svg_icon(IC_FOLDER_FILLED, 16., FOLDER_ICON).into_any_element()
                                }
                            }),
                    )
                    .child(
                        h_flex().flex_1().min_w_0().child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family("Segoe UI Variable")
                                .text_size(px(12.))
                                .child(title),
                        ),
                    )
                    .child(
                        div()
                            .id(("tab-close", id))
                            .w(px(18.))
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(can_close, |d| d.hover(|s| s.bg(themed_rgba(0xffffff20))))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(index, window, cx);
                            }))
                            .child(fluent_icon('\u{E711}', 12., p.text)),
                    ),
            );
        }
        strip = strip.child(
            div()
                .id("new-tab")
                .ml(px(6.))
                .w(px(28.))
                .h(px(28.))
                .mb(px(1.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(themed_rgba(0xffffff14)))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_home_tab(window, cx);
                }))
                .child(fluent_icon('\u{E710}', 16., p.text)),
        );
        // Drag region + custom window controls (26H2 tabs live in the titlebar).
        strip = strip
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                div()
                    .id("win-min")
                    .w(px(46.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Min)
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .child(fluent_icon('\u{E921}', 12., p.text)),
            )
            .child(
                div()
                    .id("win-max")
                    .w(px(46.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Max)
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .child(fluent_icon(
                        if maximized { '\u{E923}' } else { '\u{E922}' },
                        12.,
                        p.text,
                    )),
            )
            .child(
                div()
                    .id("win-close")
                    .w(px(46.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Close)
                    .hover(|s| s.bg(themed_rgb(0xc42b1c)))
                    .child(fluent_icon('\u{E8BB}', 12., p.text)),
            );
        strip
    }

    fn command_icon_button<F>(
        &self,
        id: impl Into<ElementId>,
        icon: AnyElement,
        enabled: bool,
        cx: &mut Context<Self>,
        action: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    {
        let click = cx.listener(
            move |this: &mut Self,
                  event: &ClickEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                if enabled {
                    action(this, event.modifiers().shift, window, cx);
                }
            },
        );
        div()
            .id(id)
            .w(px(42.))
            .h(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(click)
            })
            .when(!enabled, |d| d.opacity(0.45))
            .child(div().pt(px(4.)).child(icon))
            .into_any_element()
    }

    fn nav_icon_button<F>(
        &self,
        id: impl Into<ElementId>,
        glyph: char,
        enabled: bool,
        cx: &mut Context<Self>,
        action: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    {
        let p = self.palette;
        let click = cx.listener(
            move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                if enabled {
                    action(this, window, cx);
                }
            },
        );
        let color = if enabled {
            p.text
        } else if p.variant == ThemeVariant::Dark {
            0x767676
        } else {
            p.text_muted
        };
        div()
            .id(id)
            .w(px(42.))
            .h(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(click)
            })
            .child(fluent_icon(glyph, 12., color))
            .into_any_element()
    }

    /// Small command-bar dropdown chevron. Fluent's E70D is visually denser
    /// than Explorer's 6×3 chevron at 12px, so it is rendered at 8px and
    /// nudged onto Explorer's lower optical baseline.
    fn command_chevron(&self, color: u32) -> AnyElement {
        div()
            .flex_none()
            .pt(px(3.))
            .child(fluent_icon('\u{E70D}', 8., color))
            .into_any_element()
    }

    fn command_bar_separator(&self) -> AnyElement {
        div()
            .w(px(1.))
            .h(px(16.))
            .flex_shrink_0()
            .bg(themed_rgba(0xffffff14))
            .into_any_element()
    }

    fn render_command_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let is_special = tab.special.is_some();
        if tab.special == Some(SpecialView::RecycleBin) {
            let has_selection = !tab.selected.is_empty();
            let has_items = !self.visible_entries().is_empty();
            let cmd_style =
                |id: &'static str,
                 enabled: bool,
                 cx: &mut Context<Self>,
                 f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                    let p = self.palette;
                    h_flex()
                        .id(id)
                        .h(px(30.))
                        .px(px(8.))
                        .gap(px(6.))
                        .items_center()
                        .rounded(px(4.))
                        .when(enabled, |d| {
                            d.cursor_pointer().hover(|s| s.bg(themed_rgba(0xffffff14)))
                        })
                        .when(!enabled, |d| d.opacity(0.4))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            if enabled {
                                f(this, window, cx);
                            }
                        }))
                        .child(div().text_size(px(12.5)).text_color(rgb(p.text)))
                };
            return h_flex()
                .w_full()
                .h(px(48.))
                .pl(px(10.))
                .pr(px(16.))
                .gap(px(6.))
                .items_center()
                .border_b_1()
                .border_color(themed_rgba(0xffffff10))
                .child(
                    cmd_style("cmd-empty-recycle", has_items, cx, |this, _, cx| {
                        this.delete_prompt = Some(DeletePrompt::EmptyRecycleBin);
                        this.context_menu = None;
                        cx.notify();
                    })
                    .child(svg_icon(IC_DELETE, 15., p.warning))
                    .child(win_locale::tr("清空回收站")),
                )
                .child(div().w(px(8.)).flex_shrink_0())
                .child(
                    cmd_style(
                        "cmd-restore-recycle",
                        has_selection,
                        cx,
                        |this, window, cx| {
                            this.restore_selected_recycle(window, cx);
                        },
                    )
                    .child(svg_icon(IC_RESTORE, 15., p.text))
                    .child(win_locale::tr("还原选定的项目")),
                )
                .child(
                    cmd_style("cmd-delete-recycle", has_selection, cx, |this, _, cx| {
                        this.begin_delete(cx);
                    })
                    .child(svg_icon(IC_DELETE, 15., p.warning))
                    .child(win_locale::tr("永久删除")),
                )
                .into_any_element();
        }
        let new_enabled = !is_special || tab.special == Some(SpecialView::ThisPc);
        let has_selection = !is_special && !tab.selected.is_empty();
        let has_clipboard = !is_special && (self.clipboard.is_some() || clipboard_has_files());
        let new_click = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.toggle_toolbar_menu(ToolbarMenuKind::New, cx);
        });
        let sort_click = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.toggle_toolbar_menu(ToolbarMenuKind::Sort, cx);
        });
        let view_click = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.toggle_toolbar_menu(ToolbarMenuKind::View, cx);
        });
        let chev_color = if p.variant == ThemeVariant::Dark {
            0xadadad
        } else {
            p.text_muted
        };
        let bottom_border = if p.mode == SurfaceMode::Solid && p.variant == ThemeVariant::Dark {
            themed_rgb(0x3a3a3a)
        } else {
            themed_rgba(0xffffff10)
        };
        let cmd_base = if p.variant == ThemeVariant::Dark {
            0xc4c4c4
        } else {
            0x5f5f5f
        };
        let cmd_accent = if p.variant == ThemeVariant::Dark {
            0x4cc2ff
        } else {
            0x0067c0
        };
        let new_icon =
            layered_svg_icon(IC_NEW_CMD_BASE, IC_NEW_CMD_PLUS, 16., cmd_base, cmd_accent);
        h_flex()
            .w_full()
            .h(px(48.))
            .pl(px(10.))
            .pr(px(16.))
            .gap(px(6.))
            .items_center()
            .border_b_1()
            .border_color(bottom_border)
            .child(
                h_flex()
                    .id("cmd-new")
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(4.))
                    .when(new_enabled, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff14)))
                            .on_click(new_click)
                    })
                    .when(!new_enabled, |d| d.opacity(0.45))
                    .mr(px(2.))
                    .child(div().pt(px(4.)).child(new_icon))
                    .child(
                        div()
                            .pt(px(4.))
                            .pl(px(3.))
                            .text_size(px(12.))
                            .child(win_locale::t("新建", "New")),
                    )
                    .child(div().ml(px(-2.)).child(self.command_chevron(chev_color))),
            )
            .child(self.command_bar_separator())
            .child(div().ml(px(-1.)).child(self.command_icon_button(
                "cmd-cut",
                layered_svg_icon(
                    IC_CMD_CUT_BASE,
                    IC_CMD_CUT_ACCENT,
                    16.,
                    cmd_base,
                    cmd_accent,
                ),
                has_selection,
                cx,
                |this, _, _, cx| this.copy_selected(true, cx),
            )))
            .child(self.command_icon_button(
                "cmd-copy",
                layered_svg_icon(
                    IC_CMD_COPY_BASE,
                    IC_CMD_COPY_ACCENT,
                    16.,
                    cmd_base,
                    cmd_accent,
                ),
                has_selection,
                cx,
                |this, _, _, cx| this.copy_selected(false, cx),
            ))
            .child(self.command_icon_button(
                "cmd-paste",
                layered_svg_icon(
                    IC_CMD_PASTE_BASE,
                    IC_CMD_PASTE_ACCENT,
                    16.,
                    cmd_base,
                    cmd_accent,
                ),
                has_clipboard,
                cx,
                |this, _, window, cx| this.paste_clipboard(window, cx),
            ))
            .child(self.command_icon_button(
                "cmd-rename",
                layered_svg_icon(
                    IC_CMD_RENAME_BASE,
                    IC_CMD_RENAME_ACCENT,
                    16.,
                    cmd_base,
                    cmd_accent,
                ),
                has_selection,
                cx,
                |this, _, window, cx| this.begin_rename(window, cx),
            ))
            .child(self.command_icon_button(
                "cmd-share",
                layered_svg_icon(
                    IC_CMD_SHARE_BASE,
                    IC_CMD_SHARE_ACCENT,
                    16.,
                    cmd_base,
                    cmd_accent,
                ),
                has_selection,
                cx,
                |this, _, _, cx| this.share_selected(cx),
            ))
            .child(self.command_icon_button(
                "cmd-delete",
                svg_icon(IC_CMD_DELETE, 16., cmd_base).into_any_element(),
                has_selection,
                cx,
                |this, shift, _, cx| this.begin_delete_mode(shift, cx),
            ))
            .child(div().ml(px(-1.)).child(self.command_bar_separator()))
            .child(
                h_flex()
                    .id("cmd-sort")
                    .ml(px(2.))
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(sort_click)
                    .child(div().pt(px(4.)).child(layered_svg_icon(
                        IC_CMD_SORT_UP,
                        IC_CMD_SORT_DOWN,
                        16.,
                        p.text,
                        cmd_accent,
                    )))
                    .child(
                        div()
                            .pt(px(4.))
                            .pl(px(4.))
                            .text_size(px(12.))
                            .child(win_locale::t("排序", "Sort")),
                    )
                    .child(self.command_chevron(chev_color)),
            )
            .child(
                h_flex()
                    .id("cmd-view")
                    .ml(px(5.))
                    .h(px(30.))
                    .pl(px(8.))
                    .pr(px(10.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(view_click)
                    .child(
                        div()
                            .pt(px(4.))
                            .child(svg_icon(IC_CMD_VIEW_LINES, 16., p.text)),
                    )
                    .child(
                        div()
                            .pt(px(4.))
                            .text_size(px(12.))
                            .child(win_locale::t("查看", "View")),
                    )
                    .child(div().ml(px(-3.)).child(self.command_chevron(chev_color))),
            )
            .child(self.command_bar_separator())
            .child(div().ml(px(-3.)).child(self.command_icon_button(
                "cmd-more",
                svg_icon(IC_CMD_MORE, 16., p.text).into_any_element(),
                true,
                cx,
                |this, _, _, cx| this.toggle_toolbar_menu(ToolbarMenuKind::More, cx),
            )))
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("cmd-details")
                    .h(px(30.))
                    .px(px(8.))
                    .gap(px(5.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.details_open = !this.details_open;
                        cx.notify();
                    }))
                    .child(div().pt(px(4.)).child(layered_svg_icon(
                        IC_CMD_DETAILS_BASE,
                        IC_CMD_DETAILS_ACCENT,
                        16.,
                        p.text,
                        cmd_accent,
                    )))
                    .child(
                        div()
                            .pt(px(4.))
                            .text_size(px(12.))
                            .child(win_locale::t("详细信息", "Details")),
                    ),
            )
            .into_any_element()
    }

    fn render_action_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let bar_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x262b2e),
            SurfaceMode::Translucent => themed_rgba(0x60cdff14),
        };
        // Recycle Bin operations are rendered in a centered modal progress
        // dialog (render_recycle_progress_dialog), not as an inline strip above
        // the file list. Keep the action bar collapsed during those operations.
        if self.recycle_op.is_some() {
            return div().into_any_element();
        }
        if let Some(op) = &self.operation {
            let (bytes_done, bytes_total, items_done, items_total, current) = {
                let state = op.shared.lock().unwrap_or_else(|err| err.into_inner());
                (
                    state.bytes_done,
                    state.bytes_total,
                    state.items_done,
                    state.items_total,
                    state.current.clone(),
                )
            };
            let pct = if bytes_total > 0 {
                (bytes_done as f32 / bytes_total as f32).clamp(0.0, 1.0)
            } else if items_total > 0 {
                (items_done as f32 / items_total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut label = win_locale::tr_format!(
                "正在{} {} 个项目（已完成 {}）",
                op.kind.verb(),
                items_total.max(1),
                items_done
            );
            if bytes_total > 0 {
                label.push_str(&format!(
                    " · {} / {}",
                    format_size(bytes_done),
                    format_size(bytes_total)
                ));
            }
            if !current.is_empty() {
                label.push_str(&format!(" · {}", current));
            }
            let elapsed = op.started.elapsed().as_secs();
            if elapsed > 0 {
                label.push_str(&win_locale::tr_format!(" · {} 秒", elapsed));
            }
            let cancel_requested = op.cancel.load(Ordering::Relaxed);
            return h_flex()
                .w_full()
                .px_4()
                .py(px(8.))
                .gap_3()
                .items_center()
                .bg(bar_bg)
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(rgb(p.accent))
                        .child(label),
                )
                .child(
                    h_flex()
                        .w(px(200.))
                        .h(px(6.))
                        .flex_shrink_0()
                        .rounded_sm()
                        .bg(themed_rgba(0xffffff20))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(pct.max(0.0)))
                                .rounded_sm()
                                .bg(rgb(p.accent)),
                        ),
                )
                .child(div().flex_1())
                .child(
                    Button::new("op-cancel")
                        .compact()
                        .ghost()
                        .label(if cancel_requested {
                            win_locale::tr("正在取消…")
                        } else {
                            win_locale::tr("取消")
                        })
                        .disabled(cancel_requested)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_operation(cx))),
                )
                .into_any_element();
        }
        match &self.pending {
            PendingOp::None | PendingOp::Rename(_) => div().into_any_element(),
        }
    }

    fn render_address_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let can_back = tab.history_index > 0;
        let can_forward = tab.history_index + 1 < tab.history.len();
        let can_up =
            tab.special.is_none() && tab.path.parent().is_some_and(|parent| parent != tab.path);
        let leading_pc = tab.special.is_none() || tab.special == Some(SpecialView::ThisPc);
        let crumbs: Vec<(String, PathBuf, Option<SpecialView>)> = match tab.special {
            Some(view) => vec![(view.title().to_string(), tab.path.clone(), Some(view))],
            None => {
                let mut items: Vec<(String, PathBuf, Option<SpecialView>)> = Vec::new();
                items.push((
                    win_locale::tr("此电脑").to_string(),
                    PathBuf::new(),
                    Some(SpecialView::ThisPc),
                ));
                let mut path_crumbs = breadcrumb(&tab.path);
                if let Some((first_label, _)) = path_crumbs.first_mut() {
                    let letter = first_label.trim_end_matches(':').chars().next();
                    if let Some(drive) = letter.and_then(|letter| {
                        self.drives
                            .iter()
                            .find(|drive| drive.letter.eq_ignore_ascii_case(&letter))
                    }) {
                        *first_label = drive.display_name.clone();
                    }
                }
                for (label, target) in path_crumbs {
                    items.push((label, target, None));
                }
                items
            }
        };

        let mut crumb_row = h_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .items_center()
            .overflow_hidden();
        if leading_pc {
            let shell_icon = self.special_icon_for("shell:MyComputerFolder");
            crumb_row = crumb_row.child(
                div()
                    .id("crumb-pc")
                    .w(px(34.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.open_special(SpecialView::ThisPc, window, cx);
                    }))
                    .child(match shell_icon {
                        Some(image) => img(image)
                            .w(px(16.))
                            .h(px(16.))
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        None => svg_icon(IC_PC, 16., p.text).into_any_element(),
                    }),
            );
        }
        for (index, (label, target, special)) in crumbs.into_iter().enumerate() {
            if index > 0 || leading_pc {
                let chevron = div()
                    .flex()
                    .items_center()
                    .child(fluent_icon('\u{E76C}', 12., p.text));
                let chevron = if index == 0 && leading_pc {
                    chevron.ml(px(4.))
                } else {
                    chevron
                };
                crumb_row = crumb_row.child(chevron);
            }
            crumb_row = crumb_row.child(
                div()
                    .id(("crumb", index))
                    .px(px(12.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if let Some(view) = special {
                            this.open_special(view, window, cx);
                        } else {
                            this.navigate_to(target.clone(), true, cx);
                        }
                    }))
                    .child(label),
            );
        }
        if leading_pc {
            crumb_row = crumb_row.child(
                div()
                    .id("address-history-toggle")
                    .w(px(18.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.history_open = !this.history_open;
                        this.context_menu = None;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(fluent_icon('\u{E76C}', 12., p.text)),
            );
        }

        let editing = self.address_editing;
        let address_content: AnyElement = if editing {
            Input::new(&self.address_input)
                .small()
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .w_full()
                .aria_label(win_locale::tr("地址"))
                .into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .items_center()
                .overflow_hidden()
                .child(crumb_row)
                .into_any_element()
        };

        let bounds_cell = self.address_bounds.clone();
        let address_box = div()
            .relative()
            .flex_1()
            .min_w_0()
            .ml(px(3.))
            .mr(px(2.))
            .h(px(32.))
            .child(
                h_flex()
                    .w_full()
                    .h_full()
                    .pl(px(4.))
                    .pr(px(2.))
                    .gap(px(2.))
                    .items_center()
                    .rounded(px(4.))
                    .bg(p.card)
                    .when(editing, |d| d.border_1().border_color(rgb(p.accent)))
                    .child(address_content),
            )
            .child(
                canvas(
                    move |bounds, _window, _cx| {
                        bounds_cell.set(Some(bounds));
                    },
                    |_bounds, _state, _window, _cx| {},
                )
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full(),
            );

        let row_bg = if p.mode == SurfaceMode::Solid {
            themed_rgb(0x1f232a)
        } else {
            p.card_strong
        };
        h_flex()
            .w_full()
            .h(px(48.))
            .pl(px(6.))
            .pr(px(12.))
            .gap(px(6.))
            .items_center()
            .bg(row_bg)
            .child(self.nav_icon_button(
                "nav-back",
                '\u{E72B}',
                can_back,
                cx,
                |this, window, cx| this.go_back(window, cx),
            ))
            .child(self.nav_icon_button(
                "nav-forward",
                '\u{E72A}',
                can_forward,
                cx,
                |this, window, cx| this.go_forward(window, cx),
            ))
            .child(
                self.nav_icon_button("nav-up", '\u{E74A}', can_up, cx, |this, _, cx| {
                    this.go_up(cx)
                }),
            )
            .child(
                self.nav_icon_button("nav-refresh", '\u{E72C}', true, cx, |this, _, cx| {
                    this.reload(cx)
                }),
            )
            .child(address_box)
            .child(
                div().w(px(304.)).flex_shrink_0().child(
                    Input::new(&self.search)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .h(px(32.))
                        .pl(px(15.))
                        .rounded(px(4.))
                        .bg(p.card)
                        .cleanable(true)
                        .aria_label(win_locale::tr("搜索当前文件夹"))
                        .suffix(fluent_icon('\u{E721}', 16., p.text)),
                ),
            )
    }

    fn render_history_dropdown(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu_bounds = self.history_menu_bounds()?;
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let entries: Vec<(HistoryEntry, String, bool)> = tab
            .history
            .iter()
            .rev()
            .take(12)
            .map(|entry| {
                let current = match entry {
                    HistoryEntry::Path(path) => tab.special.is_none() && path == &tab.path,
                    HistoryEntry::Special(view) => tab.special == Some(*view),
                };
                (entry.clone(), entry.label(), current)
            })
            .collect();
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f5),
        };
        let mut panel = v_flex()
            .id("history-menu")
            .absolute()
            .left(menu_bounds.origin.x)
            .top(menu_bounds.origin.y)
            .w(menu_bounds.size.width)
            .p(px(5.))
            .gap(px(1.))
            .rounded_md()
            .bg(menu_bg)
            .border_1()
            .border_color(p.border)
            .occlude()
            .child(
                div()
                    .px_2()
                    .py(px(4.))
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(win_locale::tr("历史记录")),
            );
        if entries.is_empty() {
            panel = panel.child(
                div()
                    .px_2()
                    .py(px(4.))
                    .text_sm()
                    .text_color(rgb(p.text_muted))
                    .child(win_locale::tr("暂无历史记录")),
            );
        } else {
            for (index, (entry, label, current)) in entries.into_iter().enumerate() {
                let target = entry.clone();
                let icon = match &entry {
                    HistoryEntry::Path(path) => self.icon_for(path, true),
                    HistoryEntry::Special(_) => None,
                };
                let special_icon = match &entry {
                    HistoryEntry::Special(SpecialView::ThisPc) => Some(IC_PC),
                    HistoryEntry::Special(SpecialView::RecycleBin) => Some(IC_RECYCLE),
                    HistoryEntry::Special(SpecialView::Network) => Some(IC_NETWORK),
                    HistoryEntry::Special(_) => Some(IC_HOME),
                    HistoryEntry::Path(_) => None,
                };
                panel = panel.child(
                    h_flex()
                        .id(("history-row", index))
                        .w_full()
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .items_center()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(current, |d| d.bg(p.card_strong))
                        .hover(|s| s.bg(themed_rgba(0xffffff16)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.open_history_entry(target.clone(), window, cx);
                        }))
                        .child(if let Some(image) = icon {
                            img(image)
                                .w(px(16.))
                                .h(px(16.))
                                .flex_shrink_0()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        } else if let Some(svg) = special_icon {
                            svg_icon(svg, 15., p.text_muted).into_any_element()
                        } else {
                            div()
                                .w(px(14.))
                                .h(px(11.))
                                .rounded_sm()
                                .flex_shrink_0()
                                .bg(rgb(FOLDER_ICON))
                                .into_any_element()
                        })
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_sm()
                                .text_color(rgb(if current { p.accent } else { p.text }))
                                .child(label),
                        ),
                );
            }
        }
        Some(panel.into_any_element())
    }

    fn render_nav_drop_surface(&self, target: &Path, height: f32) -> impl IntoElement {
        let bounds_cell = self.nav_bounds.clone();
        let bounds_target = target.to_path_buf();
        canvas(
            move |bounds, _window, _cx| {
                bounds_cell
                    .borrow_mut()
                    .insert(bounds_target.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .left(px(0.))
        .top(px(0.))
        .w_full()
        .h(px(height))
    }

    fn render_drive_nav_item(&self, drive: DriveInfo, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let active_path = self.active_path();
        let is_selected = self.tabs[self.active].special.is_none() && active_path == drive.path;
        let expanded = self.expanded_drives.contains(&drive.letter);
        let is_drop_target = self.drag.as_ref().filter(|d| d.active).is_some_and(|d| {
            self.nav_target_at(d.current).as_deref() == Some(drive.path.as_path())
                && valid_drop_target(&drive.path, &d.paths)
        });
        let icon = self.icon_for(&drive.path, true);
        let target = drive.path.clone();
        let arrow_target = drive.path.clone();
        let letter = drive.letter;
        let arrow = if expanded { '\u{E70D}' } else { '\u{E76C}' };
        h_flex()
            .id(("drive", letter as usize))
            .relative()
            .w_full()
            .h(px(32.))
            .pl(px(19.))
            .pr(px(3.))
            .gap(px(6.))
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .tooltip({
                let text = drive.display_name.clone();
                move |window, cx| Tooltip::new(text.clone()).build(window, cx)
            })
            .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
            .when(!is_drop_target && is_selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(1.))
                        .bottom(px(1.))
                        .rounded(px(4.))
                        .bg(p.card_strong),
                )
            })
            .when(!is_selected, |d| d.hover(|s| s.bg(themed_rgba(0xffffff12))))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.navigate_to(target.clone(), true, cx);
            }))
            .child(
                div()
                    .id(("drive-toggle", letter as usize))
                    .w(px(16.))
                    .h(px(22.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(2.))
                    .hover(|s| s.bg(themed_rgba(0xffffff1c)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if this.expanded_drives.contains(&letter) {
                            this.expanded_drives.remove(&letter);
                        } else {
                            let _ = this.nav_children_for(&arrow_target);
                            this.expanded_drives.insert(letter);
                        }
                        cx.notify();
                    }))
                    .child(fluent_icon(arrow, 12., p.text_muted)),
            )
            .child(if let Some(image) = icon {
                img(image)
                    .w(px(16.))
                    .h(px(16.))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                svg_icon(IC_DRIVE, 16., DRIVE_ICON).into_any_element()
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .child(drive.display_name.clone()),
            )
            .child(self.render_nav_drop_surface(&drive.path, 32.))
            .into_any_element()
    }

    fn render_nav_tree_dir(
        &self,
        path: PathBuf,
        depth: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let expanded = self.expanded_nav_dirs.contains(&path);
        let arrow = if expanded {
            IC_CHEVRON_DOWN
        } else {
            IC_CHEVRON_RIGHT
        };
        let label = nav_path_label(&path);
        let icon = if is_wsl_unc_path(&path) {
            self.wsl_icon()
        } else {
            self.icon_for(&path, true)
        };
        let target = path.clone();
        let toggle_path = path.clone();
        let id_path = path_string_id(&path);
        let indent = 42.0 + depth as f32 * 12.0;
        let is_drop_target = self.drag.as_ref().filter(|d| d.active).is_some_and(|d| {
            self.nav_target_at(d.current).as_deref() == Some(path.as_path())
                && valid_drop_target(&path, &d.paths)
        });
        h_flex()
            .id(("nav-dir", id_path))
            .relative()
            .w_full()
            .h(px(28.))
            .pl(px(indent))
            .pr(px(6.))
            .gap(px(4.))
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .tooltip({
                let text = label.clone();
                move |window, cx| Tooltip::new(text.clone()).build(window, cx)
            })
            .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
            .when(!is_drop_target && selected, |d| d.bg(p.card_strong))
            .hover(|s| s.bg(themed_rgba(0xffffff12)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.navigate_to(target.clone(), true, cx);
            }))
            .child(
                div()
                    .id(("nav-dir-toggle", id_path))
                    .w(px(14.))
                    .h(px(20.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(2.))
                    .hover(|s| s.bg(themed_rgba(0xffffff1c)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if this.expanded_nav_dirs.contains(&toggle_path) {
                            this.expanded_nav_dirs.remove(&toggle_path);
                        } else {
                            let _ = this.nav_children_for(&toggle_path);
                            this.expanded_nav_dirs.insert(toggle_path.clone());
                        }
                        cx.notify();
                    }))
                    .child(svg_icon(arrow, 10., p.text_muted)),
            )
            .child(if let Some(image) = icon {
                img(image)
                    .w(px(16.))
                    .h(px(16.))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                svg_icon(IC_FOLDER, 16., FOLDER_ICON).into_any_element()
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.5))
                    .child(label),
            )
            .child(self.render_nav_drop_surface(&path, 28.))
            .into_any_element()
    }

    fn render_nav_tree_children(
        &self,
        parent: &Path,
        depth: usize,
        active_path: &Path,
        active_special: Option<SpecialView>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let children = self
            .nav_children_cache
            .borrow()
            .get(parent)
            .cloned()
            .unwrap_or_default();
        let mut rows = Vec::new();
        for child in children {
            let selected = active_special.is_none() && active_path == child;
            rows.push(self.render_nav_tree_dir(child.clone(), depth, selected, cx));
            if self.expanded_nav_dirs.contains(&child) {
                rows.extend(self.render_nav_tree_children(
                    &child,
                    depth + 1,
                    active_path,
                    active_special,
                    cx,
                ));
            }
        }
        rows
    }

    fn render_nav_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let active_path = self.active_path().to_path_buf();
        let active_special = self.tabs.get(self.active).and_then(|tab| tab.special);
        let mut nav = v_flex()
            .id("nav-scroll")
            .w(px(160.))
            .h_full()
            .flex_shrink_0()
            .pl(px(3.))
            .pr(px(4.))
            .pt(px(6.))
            .pb(px(4.))
            .font_family("Segoe UI Variable")
            .bg(p.sidebar)
            .border_r_1()
            .border_color(themed_rgba(0xffffff0d))
            .overflow_y_scrollbar();

        // 主文件夹 (Home) and 图库 (Gallery) are Windows 11 virtual views. Windows
        // 10 and older builds do not expose these namespaces, so omit them
        // instead of showing a blank shell icon.
        if self.nav_show_home {
            nav = nav.child(self.render_special_nav_item(
                ("home-view", 0usize),
                win_locale::t("主文件夹", "Home"),
                "shell:::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}",
                active_special == Some(SpecialView::Home),
                SpecialView::Home,
                cx,
            ));
        }
        if self.nav_show_gallery {
            nav = nav.child(self.render_special_nav_item(
                ("gallery-view", 0usize),
                win_locale::t("图库", "Gallery"),
                "shell:::{E88865EA-0E1C-4E20-9AA6-EDCD0212C87C}",
                active_special == Some(SpecialView::Gallery),
                SpecialView::Gallery,
                cx,
            ));
        }
        if self.nav_show_home || self.nav_show_gallery {
            nav = nav.child(
                div()
                    .mx(px(9.))
                    .mt(px(16.))
                    .mb(px(14.))
                    .h(px(1.))
                    .flex_shrink_0()
                    .bg(themed_rgba(0xffffff24)),
            );
        }
        for (index, (label, target)) in self.quick.clone().into_iter().enumerate() {
            nav = nav.child(self.render_nav_item(
                ("quick", index),
                label.to_string(),
                FOLDER_ICON,
                active_special.is_none() && active_path == target,
                target,
                false,
                None,
                true,
                cx,
            ));
        }
        for (index, path) in self.pinned.clone().into_iter().enumerate() {
            if !path.is_dir() {
                continue;
            }
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path.display().to_string());
            nav = nav.child(self.render_nav_item(
                ("pinned", index),
                label,
                FOLDER_ICON,
                active_special.is_none() && active_path == path,
                path,
                false,
                Some(index),
                false,
                cx,
            ));
        }

        nav = nav.child(
            div()
                .mx(px(9.))
                .mt(px(17.))
                .mb(px(15.))
                .h(px(1.))
                .flex_shrink_0()
                .bg(themed_rgba(0xffffff24)),
        );

        // 此电脑 (This PC) with expandable drive list. Explorer keeps this
        // node collapsed by default; it highlights when the active folder is
        // not revealed in the tree.
        let pc_arrow = if self.this_pc_expanded {
            '\u{E70D}'
        } else {
            '\u{E76C}'
        };
        let pc_selected = active_special == Some(SpecialView::ThisPc)
            || (!self.this_pc_expanded && active_special.is_none());
        let pc_shell_icon = self.special_icon_for("shell:MyComputerFolder");
        nav = nav.child(
            h_flex()
                .id("this-pc-root")
                .relative()
                .w_full()
                .h(px(32.))
                .pl(px(9.))
                .pr(px(3.))
                .gap(px(6.))
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .when(!pc_selected, |d| d.hover(|s| s.bg(themed_rgba(0xffffff12))))
                .when(pc_selected, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(1.))
                            .bottom(px(1.))
                            .rounded(px(4.))
                            .bg(p.card_strong),
                    )
                })
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_special(SpecialView::ThisPc, window, cx);
                }))
                .child(
                    div()
                        .id("this-pc-toggle")
                        .w(px(16.))
                        .h(px(22.))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.))
                        .hover(|s| s.bg(themed_rgba(0xffffff1c)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.this_pc_expanded = !this.this_pc_expanded;
                            cx.notify();
                        }))
                        .child(fluent_icon(pc_arrow, 12., p.text_muted)),
                )
                .child(match pc_shell_icon {
                    Some(image) => img(image)
                        .w(px(16.))
                        .h(px(16.))
                        .flex_shrink_0()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => svg_icon(IC_PC, 16., DRIVE_ICON).into_any_element(),
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(12.))
                        .child(win_locale::t("此电脑", "This PC")),
                ),
        );
        if self.this_pc_expanded {
            for drive in self.drives.clone() {
                let letter = drive.letter;
                nav = nav.child(self.render_drive_nav_item(drive, cx));
                if self.expanded_drives.contains(&letter) {
                    let root = PathBuf::from(format!("{}:\\", letter));
                    for row in
                        self.render_nav_tree_children(&root, 0, &active_path, active_special, cx)
                    {
                        nav = nav.child(row);
                    }
                }
            }
        }

        // 网络 (Network) with the expand chevron Explorer shows at 26H2.
        let net_arrow = if self.network_expanded {
            '\u{E70D}'
        } else {
            '\u{E76C}'
        };
        let net_selected = active_special == Some(SpecialView::Network);
        let net_icon = self.special_icon_for("shell:NetworkPlacesFolder");
        nav = nav.child(
            h_flex()
                .id("network-root")
                .relative()
                .w_full()
                .h(px(32.))
                .pl(px(9.))
                .pr(px(3.))
                .gap(px(6.))
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .when(!net_selected, |d| {
                    d.hover(|s| s.bg(themed_rgba(0xffffff12)))
                })
                .when(net_selected, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(1.))
                            .bottom(px(1.))
                            .rounded(px(4.))
                            .bg(p.card_strong),
                    )
                })
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_special(SpecialView::Network, window, cx);
                }))
                .child(
                    div()
                        .id("network-toggle")
                        .w(px(16.))
                        .h(px(22.))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(2.))
                        .hover(|s| s.bg(themed_rgba(0xffffff1c)))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.network_expanded = !this.network_expanded;
                            cx.notify();
                        }))
                        .child(fluent_icon(net_arrow, 12., p.text_muted)),
                )
                .child(match net_icon {
                    Some(image) => img(image)
                        .w(px(16.))
                        .h(px(16.))
                        .flex_shrink_0()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element(),
                    None => svg_icon(IC_NETWORK, 16., DRIVE_ICON).into_any_element(),
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(px(12.))
                        .child(win_locale::t("网络", "Network")),
                ),
        );

        // Linux (WSL) node: only shown when the current user has a registered
        // WSL distribution. Machines without WSL have no usable namespace and
        // previously rendered an always-present blank/white row.
        if !self.linux_distros.is_empty() {
            let linux_arrow = if self.linux_expanded {
                '\u{E70D}'
            } else {
                '\u{E76C}'
            };
            let linux_icon = self.wsl_icon();
            nav = nav.child(
                h_flex()
                    .id("linux-root")
                    .relative()
                    .w_full()
                    .h(px(32.))
                    .pl(px(9.))
                    .pr(px(3.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.linux_expanded = !this.linux_expanded;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(16.))
                            .h(px(22.))
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .child(fluent_icon(linux_arrow, 12., p.text_muted)),
                    )
                    .child(match linux_icon {
                        Some(image) => img(image)
                            .w(px(16.))
                            .h(px(16.))
                            .flex_shrink_0()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        None => svg_icon(IC_NETWORK, 16., DRIVE_ICON).into_any_element(),
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(12.))
                            .child("Linux"),
                    ),
            );
            if self.linux_expanded {
                let root = if win_sysinfo::windows_build_number() >= 22000 {
                    r"\\wsl.localhost"
                } else {
                    r"\\wsl$"
                };
                for distro in &self.linux_distros {
                    let path = PathBuf::from(format!("{root}\\{distro}"));
                    let selected = active_special.is_none() && active_path == path;
                    nav = nav.child(self.render_nav_tree_dir(path, 0, selected, cx));
                }
            }
        }
        nav
    }

    #[allow(clippy::too_many_arguments)] // Navigation item renderer shared by sidebar sections.
    fn render_special_nav_item(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        shell_parsing: &'static str,
        selected: bool,
        view: SpecialView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let shell_icon = self.special_icon_for(shell_parsing);
        h_flex()
            .id(id)
            .relative()
            .w_full()
            .h(px(32.))
            .pl(px(31.))
            .pr(px(3.))
            .gap(px(5.))
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(1.))
                        .bottom(px(1.))
                        .rounded(px(4.))
                        .bg(p.card_strong),
                )
            })
            .when(!selected, |d| d.hover(|s| s.bg(themed_rgba(0xffffff12))))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_special(view, window, cx);
            }))
            .child(match shell_icon {
                Some(image) => img(image)
                    .w(px(16.))
                    .h(px(16.))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => svg_icon(IC_FOLDER, 16., DRIVE_ICON).into_any_element(),
            })
            .child(div().min_w_0().truncate().text_size(px(12.)).child(label))
    }

    #[allow(clippy::too_many_arguments)] // Navigation item renderer shared by sidebar sections.
    fn render_nav_item(
        &self,
        id: impl Into<ElementId>,
        label: String,
        icon_color: u32,
        selected: bool,
        target: PathBuf,
        indent: bool,
        unpin_index: Option<usize>,
        pin_marker: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let icon = self.icon_for(&target, true);
        let is_drop_target = self.drag.as_ref().filter(|d| d.active).is_some_and(|d| {
            self.nav_target_at(d.current).as_deref() == Some(target.as_path())
                && target.is_dir()
                && valid_drop_target(&target, &d.paths)
        });
        let bounds_cell = self.nav_bounds.clone();
        let bounds_target = target.clone();
        h_flex()
            .id(id)
            .relative()
            .w_full()
            .h(px(32.))
            .pl(px(if indent { 52.0 } else { 31.0 }))
            .pr(px(3.))
            .gap(px(6.))
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .tooltip({
                let text = label.clone();
                move |window, cx| Tooltip::new(text.clone()).build(window, cx)
            })
            .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
            .when(!is_drop_target && selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(1.))
                        .bottom(px(1.))
                        .rounded(px(4.))
                        .bg(p.card_strong),
                )
            })
            .when(!selected, |d| d.hover(|s| s.bg(themed_rgba(0xffffff12))))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.navigate_to(target.clone(), true, cx);
            }))
            .child(if let Some(image) = icon {
                img(image)
                    .w(px(16.))
                    .h(px(16.))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                svg_icon(IC_FOLDER, 16., icon_color).into_any_element()
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .child(label),
            )
            .when(pin_marker, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .child(fluent_icon('\u{E718}', 12., p.text_muted)),
                )
            })
            .when_some(unpin_index, |d, index| {
                d.child(
                    div()
                        .id(("nav-unpin", index))
                        .w(px(20.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.))
                        .text_size(px(12.))
                        .text_color(rgb(p.text_muted))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff22)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.unpin_folder(index, cx);
                        }))
                        .child("×"),
                )
            })
            .child(
                canvas(
                    move |bounds, _window, _cx| {
                        bounds_cell
                            .borrow_mut()
                            .insert(bounds_target.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .w_full()
                .h(px(32.)),
            )
    }

    #[allow(clippy::too_many_arguments)] // Column header renderer needs the full column spec.
    fn render_header_cell(
        &self,
        label: &'static str,
        key: SortKey,
        width: f32,
        grow: bool,
        right: bool,
        resize: Option<ResizeColumn>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let active = self.sort_key == key;
        let sep_color = if p.mode == SurfaceMode::Solid && p.variant == ThemeVariant::Dark {
            themed_rgb(0x636363)
        } else {
            themed_rgba(0xffffff33)
        };
        h_flex()
            .id(("sort-header", key as usize))
            .relative()
            .items_center()
            .gap(px(3.))
            .when(grow, |d| d.flex_1().min_w_0())
            .when(!grow, |d| d.w(px(width)).flex_shrink_0())
            .when(right, |d| d.justify_end())
            .text_size(px(12.))
            .text_color(rgb(p.text))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_sort(key, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_context_menu(ContextMenuKind::Header, event.position, window, cx);
                }),
            )
            .child(div().min_w_0().truncate().child(label))
            .when(active, |d| {
                // Explorer renders the sort chevron horizontally centred in
                // the column and pinned to the top edge of the header.
                d.child(
                    div()
                        .absolute()
                        .left(px(0.))
                        .right(px(0.))
                        .top(px(-3.))
                        .flex()
                        .justify_center()
                        .child(fluent_icon(
                            if self.sort_ascending {
                                '\u{E70E}'
                            } else {
                                '\u{E70D}'
                            },
                            10.,
                            0xababab,
                        )),
                )
            })
            .child(
                div()
                    .absolute()
                    .right(px(-6.))
                    .top(px(0.))
                    .w(px(1.))
                    .h(px(27.))
                    .bg(sep_color),
            )
            .when_some(resize, |d, col| {
                d.child(self.render_col_resize_handle(col, cx))
            })
    }

    fn render_col_resize_handle(
        &self,
        col: ResizeColumn,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(("col-resize", col as usize))
            .absolute()
            .right(px(-8.))
            .top(px(-10.))
            .w(px(14.))
            .h(px(30.))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff33)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let start_x = event.position.x / px(1.0);
                    this.col_resize = Some((col, start_x, this.col_widths[col as usize]));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.stop_propagation()))
    }

    fn render_home_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let quick = self.quick.clone();
        let mut cards = h_flex().flex_wrap().gap(px(8.));
        for (index, (label, path)) in quick.into_iter().enumerate() {
            let target = path.clone();
            let icon = self.icon_for(&path, true);
            cards = cards.child(
                h_flex()
                    .id(("home-card", index))
                    .w(px(212.))
                    .h(px(50.))
                    .px(px(10.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(5.))
                    .bg(themed_rgba(0xffffff0d))
                    .border_1()
                    .border_color(themed_rgba(0xffffff12))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.card_strong))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.navigate_to(target.clone(), true, cx);
                    }))
                    .child(if let Some(image) = icon {
                        img(image)
                            .w(px(24.))
                            .h(px(24.))
                            .flex_shrink_0()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else {
                        svg_icon(IC_FOLDER, 24., FOLDER_ICON).into_any_element()
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(12.5))
                            .child(label),
                    )
                    .child(fluent_icon('\u{E718}', 12., p.text_muted)),
            );
        }
        let mut recent_list = v_flex().w_full().gap(px(2.));
        let visible = self.visible_entries();
        if visible.is_empty() {
            recent_list = recent_list.child(
                div()
                    .py(px(24.))
                    .text_size(px(12.))
                    .text_color(rgb(p.text_muted))
                    .child(if tab.filter.trim().is_empty() {
                        win_locale::tr("最近没有可显示的文件")
                    } else {
                        win_locale::tr("没有与搜索匹配的项目")
                    }),
            );
        } else {
            for (index, entry) in visible.into_iter().enumerate() {
                let path = entry.path.clone();
                let icon = self.icon_for(&entry.path, false);
                let parent = entry
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                recent_list = recent_list.child(
                    h_flex()
                        .id(("home-recent", index))
                        .w_full()
                        .h(px(44.))
                        .px(px(8.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff12)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Err(code) = win_sysinfo::open_path(&path) {
                                this.action_message = Some((
                                    win_locale::tr_format!("无法打开：{}", describe_error(code)),
                                    false,
                                ));
                                cx.notify();
                            }
                        }))
                        .child(if let Some(image) = icon {
                            img(image)
                                .w(px(24.))
                                .h(px(24.))
                                .flex_shrink_0()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        } else {
                            svg_icon(IC_FOLDER, 22., FILE_ICON).into_any_element()
                        })
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.5))
                                        .child(entry.name.clone()),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(rgb(p.text_muted))
                                        .child(parent),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(rgb(p.text_muted))
                                .child(format_timestamp(entry.modified)),
                        ),
                );
            }
        }
        v_flex()
            .id("home-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scrollbar()
            .px(px(20.))
            .py(px(16.))
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(win_locale::tr("快速访问")),
            )
            .child(cards)
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(win_locale::tr("最近")),
            )
            .child(recent_list)
            .into_any_element()
    }

    fn render_gallery_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let entries: Vec<FsEntry> = self.visible_entries().into_iter().cloned().collect();
        if entries.is_empty() {
            return v_flex()
                .id("gallery-empty")
                .flex_1()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .text_color(rgb(p.text_muted))
                .child(if tab.filter.trim().is_empty() {
                    win_locale::tr("图库中还没有图片")
                } else {
                    win_locale::tr("没有与搜索匹配的图片")
                })
                .into_any_element();
        }
        let mut grid = h_flex().flex_wrap().gap(px(10.));
        for (index, entry) in entries.into_iter().enumerate() {
            let path = entry.path.clone();
            let thumb = self.gallery_thumb(&entry.path);
            let is_dir = entry.is_dir;
            grid = grid.child(
                v_flex()
                    .id(("gallery-card", index))
                    .w(px(150.))
                    .h(px(176.))
                    .rounded(px(6.))
                    .bg(themed_rgba(0xffffff0d))
                    .border_1()
                    .border_color(themed_rgba(0xffffff12))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(|s| s.bg(p.card_strong))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if is_dir {
                            this.navigate_to(path.clone(), true, cx);
                        } else if let Err(code) = win_sysinfo::open_path(&path) {
                            this.action_message = Some((
                                win_locale::tr_format!("无法打开：{}", describe_error(code)),
                                false,
                            ));
                            cx.notify();
                        }
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .items_center()
                            .justify_center()
                            .bg(themed_rgba(0x00000026))
                            .child(if let Some(image) = thumb {
                                img(image)
                                    .w(px(96.))
                                    .h(px(96.))
                                    .object_fit(ObjectFit::Contain)
                                    .into_any_element()
                            } else {
                                svg_icon(IC_GALLERY, 36., p.text_muted).into_any_element()
                            }),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(34.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .truncate()
                            .text_size(px(12.))
                            .child(entry.name.clone()),
                    ),
            );
        }
        v_flex()
            .id("gallery-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scrollbar()
            .px(px(16.))
            .py(px(14.))
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(win_locale::tr_format!(
                        "图库 · {} 张图片",
                        self.tabs[self.active].entries.len()
                    )),
            )
            .child(grid)
            .into_any_element()
    }

    fn render_this_pc_group_header(
        &self,
        id: &'static str,
        label: String,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let arrow = if collapsed {
            IC_CHEVRON_RIGHT
        } else {
            IC_CHEVRON_DOWN
        };
        h_flex()
            .id(id)
            .w_full()
            .h(px(28.))
            .pl(px(6.))
            .pr(px(6.))
            .gap(px(4.))
            .items_center()
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff0a)))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.this_pc_drives_collapsed = !this.this_pc_drives_collapsed;
                this.context_menu = None;
                cx.notify();
            }))
            .child(svg_icon(arrow, 11., p.text_muted))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.text))
                    .child(label),
            )
            .into_any_element()
    }

    fn render_this_pc_drive_tile(
        &self,
        index: usize,
        entry: &FsEntry,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let path = entry.path.clone();
        let path_click = path.clone();
        let path_menu = path.clone();
        let icon = self.icon_for_this_pc(&entry.path);
        let (total, free) = self
            .drives
            .iter()
            .find(|drive| drive.path == entry.path)
            .map(|drive| (drive.total_bytes, drive.free_bytes))
            .unwrap_or((entry.size, 0));
        let used_fraction = if total > 0 {
            (1.0 - free as f32 / total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let capacity_text = if total > 0 {
            win_locale::tr_format!(
                "{} 可用，共 {}",
                Self::format_capacity_short(free),
                Self::format_capacity_short(total)
            )
        } else {
            win_locale::tr("容量不可用").to_string()
        };
        let (track_color, border_color, fill_color) = match p.variant {
            ThemeVariant::Dark => (rgb(0xe6e6e6), rgb(0xbcbcbc), rgb(0x0070cb)),
            ThemeVariant::Light => (rgb(0xd4d4d4), rgb(0x9e9e9e), rgb(0x0078d4)),
            ThemeVariant::HighContrast => (p.card, p.border, rgb(p.accent)),
        };
        let bar = div()
            .w(px(189.))
            .h(px(15.))
            .rounded(px(2.))
            .bg(track_color)
            .border_1()
            .border_color(border_color)
            .overflow_hidden()
            .child(div().h_full().w(relative(used_fraction)).bg(fill_color));
        h_flex()
            .id(("this-pc-drive-row", index))
            .w(px(246.))
            .h(px(66.))
            .p(px(4.))
            .gap(px(4.))
            .items_start()
            .rounded(px(4.))
            .cursor_pointer()
            .when(selected, |d| d.bg(p.card_strong))
            .hover(|s| s.bg(themed_rgba(0xffffff10)))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let mods = event.modifiers();
                this.handle_row_click(path_click.clone(), true, mods, event.mouse_position(), cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let tab = &mut this.tabs[this.active];
                    if !tab.selected.iter().any(|p| p == &path_menu) {
                        tab.selected = vec![path_menu.clone()];
                    }
                    tab.anchor = Some(path_menu.clone());
                    this.last_click = None;
                    this.open_context_menu(ContextMenuKind::Item, event.position, window, cx);
                }),
            )
            .child(
                div()
                    .w(px(48.))
                    .h(px(48.))
                    .ml(px(-2.))
                    .mt(px(2.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if let Some(image) = icon {
                        img(image)
                            .w(px(48.))
                            .h(px(48.))
                            .object_fit(ObjectFit::Contain)
                            .into_any_element()
                    } else {
                        svg_icon(IC_DRIVE, 40., DRIVE_ICON).into_any_element()
                    }),
            )
            .child(
                v_flex()
                    .w(px(188.))
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .w_full()
                            .pl(px(1.))
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(rgb(p.text))
                            .child(entry.name.clone()),
                    )
                    .child(bar)
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(14.))
                            .text_color(themed_rgb(0xdedede))
                            .child(capacity_text),
                    ),
            )
            .into_any_element()
    }

    fn render_this_pc_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let visible = self.visible_entries();
        let filter = tab.filter.trim().to_ascii_lowercase();
        if !filter.is_empty() && visible.is_empty() {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(p.text_muted))
                        .child(win_locale::tr("没有与搜索匹配的项目")),
                )
                .into_any_element();
        }
        let is_drive = |entry: &FsEntry| self.drives.iter().any(|drive| drive.path == entry.path);
        let drives: Vec<&FsEntry> = visible
            .iter()
            .copied()
            .filter(|entry| is_drive(entry))
            .collect();

        let mut list = v_flex()
            .id("this-pc-list")
            .flex_1()
            .min_h_0()
            .pt(px(4.))
            .overflow_y_scrollbar()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.open_context_menu(ContextMenuKind::Empty, event.position, window, cx);
                }),
            )
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.handle_external_drop(paths, cx);
            }));

        if !drives.is_empty() || filter.is_empty() {
            list = list.child(self.render_this_pc_group_header(
                "thispc-group-drives",
                win_locale::tr("设备和驱动器").to_string(),
                self.this_pc_drives_collapsed,
                cx,
            ));
            if !self.this_pc_drives_collapsed {
                let mut grid = h_flex().flex_wrap().pl(px(16.)).gap(px(9.)).items_start();
                for (index, entry) in drives.into_iter().enumerate() {
                    let selected = tab.selected.iter().any(|path| path == &entry.path);
                    grid = grid.child(self.render_this_pc_drive_tile(index, entry, selected, cx));
                }
                list = list.child(grid);
            }
        }
        list.into_any_element()
    }

    fn render_details_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let header = h_flex()
            .w_full()
            .h(px(40.))
            .px(px(14.))
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(win_locale::tr("详细信息")),
            )
            .child(
                div()
                    .id("details-close")
                    .w(px(26.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.details_open = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_size(px(15.))
                            .text_color(rgb(p.text_muted))
                            .child("×"),
                    ),
            );
        let body: AnyElement = if let Some(entry) = self.selected_entry() {
            let icon = self.icon_for(&entry.path, entry.is_dir);
            let name = self.display_entry_name(entry);
            let icon_el: AnyElement = if let Some(image) = icon {
                img(image)
                    .w(px(48.))
                    .h(px(48.))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                div()
                    .w(px(40.))
                    .h(px(40.))
                    .rounded_md()
                    .bg(rgb(if entry.is_dir { FOLDER_ICON } else { FILE_ICON }))
                    .into_any_element()
            };
            let location = entry
                .path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| parent.display().to_string())
                .unwrap_or_else(|| entry.path.display().to_string());
            let size_text = if entry.is_dir {
                "—".to_string()
            } else {
                format_size(entry.size)
            };
            let modified_text = format_timestamp(entry.modified);
            let field = |label: &'static str, value: String, p: ShellPalette| {
                v_flex()
                    .w_full()
                    .gap(px(2.))
                    .child(div().text_xs().text_color(rgb(p.text_muted)).child(label))
                    .child(
                        div()
                            .w_full()
                            .text_size(px(12.5))
                            .text_color(rgb(p.text))
                            .child(value),
                    )
                    .into_any_element()
            };
            v_flex()
                .w_full()
                .p(px(14.))
                .gap(px(14.))
                .items_center()
                .child(icon_el)
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(10.))
                        .child(field(win_locale::tr("类型"), entry.type_label.clone(), p))
                        .child(field(win_locale::tr("位置"), location, p))
                        .child(field(win_locale::tr("大小"), size_text, p))
                        .child(field(win_locale::tr("修改日期"), modified_text, p)),
                )
                .into_any_element()
        } else {
            v_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(16.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(p.text_muted))
                        .child(win_locale::tr("选择项目以查看详细信息")),
                )
                .into_any_element()
        };
        v_flex()
            .id("details-pane")
            .w(px(260.))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(themed_rgba(0xffffff12))
            .bg(match p.mode {
                SurfaceMode::Solid => themed_rgb(0x1c1f22),
                SurfaceMode::Translucent => themed_rgba(0x1e2226d9),
            })
            .child(header)
            .child(div().w_full().h(px(1.)).bg(themed_rgba(0xffffff10)))
            .child(div().flex_1().min_h_0().overflow_y_scrollbar().child(body))
            .into_any_element()
    }

    fn render_file_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        if tab.special == Some(SpecialView::Home) {
            return self.render_home_view(cx);
        }
        if tab.special == Some(SpecialView::Gallery) {
            return self.render_gallery_view(cx);
        }
        let in_recycle = tab.special == Some(SpecialView::RecycleBin);
        let visible = self.visible_entries();
        let effective_mode = self.effective_view_mode();
        let show_header =
            effective_mode == ViewMode::Details && tab.special != Some(SpecialView::ThisPc);
        let mut header_opt: Option<AnyElement> = None;
        if show_header {
            let header_scale = self.zoom_scale();
            let header_gap = (12.0 * header_scale).max(8.0);
            let mut header = h_flex()
                .w_full()
                .h(px(30.))
                .pl(px(30.))
                .pr(px(16.))
                .pb(px(2.))
                .gap(px(header_gap))
                .items_center()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.open_context_menu(ContextMenuKind::Header, event.position, window, cx);
                    }),
                )
                .child(self.render_header_cell(
                    win_locale::tr("名称"),
                    SortKey::Name,
                    // Header has 14px more left padding than a file row
                    // (30 vs 16), so trim that from the first cell to keep
                    // every column boundary aligned at all zoom levels.
                    self.name_col_width() - 14.0,
                    false,
                    false,
                    None,
                    cx,
                ));
            if in_recycle && self.show_col_origin {
                header = header.child(
                    div()
                        .relative()
                        .w(px(self.origin_col_width()))
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(rgb(p.text))
                        .child(win_locale::tr("原位置"))
                        .child(
                            div()
                                .absolute()
                                .right(px(-6.))
                                .top(px(0.))
                                .w(px(1.))
                                .h(px(27.))
                                .bg(
                                    if p.mode == SurfaceMode::Solid
                                        && p.variant == ThemeVariant::Dark
                                    {
                                        themed_rgb(0x636363)
                                    } else {
                                        themed_rgba(0xffffff33)
                                    },
                                ),
                        ),
                );
            }
            if self.show_col_modified {
                header = header.child(self.render_header_cell(
                    if in_recycle {
                        win_locale::tr("删除日期")
                    } else {
                        win_locale::tr("修改日期")
                    },
                    SortKey::Modified,
                    self.scaled_col_width(0),
                    false,
                    false,
                    Some(ResizeColumn::Modified),
                    cx,
                ));
            }
            if self.show_col_type {
                header = header.child(self.render_header_cell(
                    win_locale::tr("类型"),
                    SortKey::Type,
                    self.scaled_col_width(1),
                    false,
                    false,
                    Some(ResizeColumn::Type),
                    cx,
                ));
            }
            if self.show_col_size {
                header = header.child(self.render_header_cell(
                    if tab.special == Some(SpecialView::ThisPc) {
                        win_locale::tr("可用空间")
                    } else {
                        win_locale::tr("大小")
                    },
                    SortKey::Size,
                    self.scaled_col_width(2),
                    false,
                    false,
                    Some(ResizeColumn::Size),
                    cx,
                ));
            }
            header_opt = Some(header.into_any_element());
        }

        let body: AnyElement = if let Some(code) = tab.error {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .child(div().text_sm().child(win_locale::tr("无法访问此文件夹")))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(p.text_muted))
                        .child(win_locale::tr_format!(
                            "Win32 错误 {} · {}",
                            code,
                            tab.path.display()
                        )),
                )
                .into_any_element()
        } else if tab.special == Some(SpecialView::ThisPc) {
            self.render_this_pc_body(cx)
        } else if visible.is_empty() {
            v_flex()
                .id("empty-list-drop")
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .on_drop::<ExternalPaths>(cx.listener(
                    |this, paths: &ExternalPaths, _window, cx| {
                        this.handle_external_drop(paths, cx);
                    },
                ))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(p.text_muted))
                        .child(if self.searching {
                            win_locale::tr("正在搜索子文件夹…")
                        } else if self.special_loading || self.searching {
                            win_locale::tr("正在加载…")
                        } else if let Some(view) = tab.special {
                            view.empty_message()
                        } else if tab.filter.is_empty() {
                            win_locale::tr("此文件夹为空")
                        } else {
                            win_locale::tr("没有与搜索匹配的项目")
                        }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.open_context_menu(ContextMenuKind::Empty, event.position, window, cx);
                    }),
                )
                .into_any_element()
        } else if effective_mode.is_grid() {
            let entries: Vec<FsEntry> = visible.iter().map(|entry| (*entry).clone()).collect();
            let drop_target_index = self
                .drag
                .as_ref()
                .filter(|drag| drag.active)
                .and_then(|drag| self.drop_target_at(drag.current, &drag.paths))
                .map(|(index, _)| index);
            let selected_paths: Vec<PathBuf> = self.tabs[self.active].selected.clone();
            let mut grid = h_flex()
                .flex_wrap()
                .gap(px(GRID_GAP))
                .px(px(GRID_PAD))
                .py(px(GRID_PAD))
                .items_start();
            for (index, entry) in entries.iter().enumerate() {
                let selected = selected_paths.iter().any(|p| p == &entry.path);
                grid = grid.child(self.render_grid_cell(
                    index,
                    entry,
                    selected,
                    drop_target_index == Some(index),
                    cx,
                ));
            }
            v_flex()
                .id("file-list-scroll")
                .flex_1()
                .min_h_0()
                .track_scroll(&self.grid_scroll)
                .overflow_y_scrollbar()
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    this.handle_list_scroll_wheel(event, cx);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.start_marquee(event, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.open_context_menu(ContextMenuKind::Empty, event.position, window, cx);
                    }),
                )
                .on_drop::<ExternalPaths>(cx.listener(
                    |this, paths: &ExternalPaths, _window, cx| {
                        this.handle_external_drop(paths, cx);
                    },
                ))
                .child(grid)
                .into_any_element()
        } else if effective_mode == ViewMode::List {
            let entries: Vec<FsEntry> = visible.iter().map(|entry| (*entry).clone()).collect();
            drop(visible);
            let scale = self.zoom_scale();
            let pad = LIST_PAD * scale;
            let col_w = self.list_column_width();
            let rows_per_col = self.list_rows_per_col().max(1);
            let drop_target_index = self
                .drag
                .as_ref()
                .filter(|drag| drag.active)
                .and_then(|drag| self.drop_target_at(drag.current, &drag.paths))
                .map(|(index, _)| index);
            let selected_paths: Vec<PathBuf> = self.tabs[self.active].selected.clone();
            let mut columns = h_flex().items_start();
            let mut start = 0usize;
            while start < entries.len() {
                let end = (start + rows_per_col).min(entries.len());
                let mut column = v_flex().w(px(col_w)).flex_shrink_0();
                for (index, entry) in entries.iter().enumerate().take(end).skip(start) {
                    let selected = selected_paths.iter().any(|p| p == &entry.path);
                    column = column.child(self.render_compact_file_row(
                        index,
                        entry,
                        selected,
                        drop_target_index == Some(index),
                        false,
                        Some(col_w),
                        cx,
                    ));
                }
                columns = columns.child(column);
                start = end;
            }
            let scroll_area = h_flex()
                .id("file-list-scroll")
                .size_full()
                .items_start()
                .track_scroll(&self.grid_scroll)
                .overflow_scroll()
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    this.handle_list_scroll_wheel(event, cx);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.start_marquee(event, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.open_context_menu(ContextMenuKind::Empty, event.position, window, cx);
                    }),
                )
                .on_drop::<ExternalPaths>(cx.listener(
                    |this, paths: &ExternalPaths, _window, cx| {
                        this.handle_external_drop(paths, cx);
                    },
                ))
                .child(
                    h_flex()
                        .flex_none()
                        .min_w_full()
                        .min_h_full()
                        .p(px(pad))
                        .items_start()
                        .child(columns),
                );
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(scroll_area)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::new(&self.grid_scroll).id("file-list-scrollbars")),
                )
                .into_any_element()
        } else {
            let item_count = visible.len();
            drop(visible);
            let view_mode = effective_mode;
            let processor = cx.processor(
                move |this: &mut Self,
                      range: std::ops::Range<usize>,
                      _window: &mut Window,
                      cx: &mut Context<Self>| {
                    let visible = this.visible_entries();
                    let drop_target_index = this
                        .drag
                        .as_ref()
                        .filter(|drag| drag.active)
                        .and_then(|drag| this.drop_target_at(drag.current, &drag.paths))
                        .map(|(index, _)| index);
                    let tab = &this.tabs[this.active];
                    // Full-selection (Ctrl+A on a 79k-item Recycle Bin) would
                    // make a linear scan per visible row O(N*S). Use a set
                    // lookup once selection gets large, and skip building the
                    // set entirely when every entry is selected (the common
                    // Ctrl+A + hover/scroll case).
                    let all_selected = tab.selected.len() == tab.entries.len()
                        && tab.selected.len() == visible.len();
                    let selected_lookup: Option<HashSet<&Path>> =
                        if !all_selected && tab.selected.len() > 64 {
                            Some(tab.selected.iter().map(PathBuf::as_path).collect())
                        } else {
                            None
                        };
                    let mut rows = Vec::with_capacity(range.end.saturating_sub(range.start));
                    for index in range {
                        let Some(entry) = visible.get(index).copied() else {
                            break;
                        };
                        let selected = all_selected
                            || match &selected_lookup {
                                Some(set) => set.contains(entry.path.as_path()),
                                None => tab.selected.iter().any(|p| p == &entry.path),
                            };
                        let is_drop_target = drop_target_index == Some(index);
                        rows.push(match view_mode {
                            ViewMode::Details => {
                                this.render_file_row(index, entry, selected, is_drop_target, cx)
                            }
                            ViewMode::List => this.render_compact_file_row(
                                index,
                                entry,
                                selected,
                                is_drop_target,
                                false,
                                None,
                                cx,
                            ),
                            _ => this.render_compact_file_row(
                                index,
                                entry,
                                selected,
                                is_drop_target,
                                true,
                                None,
                                cx,
                            ),
                        });
                    }
                    rows
                },
            );
            v_flex()
                .id("file-list-scroll")
                .flex_1()
                .min_h_0()
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    this.handle_list_scroll_wheel(event, cx);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.start_marquee(event, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.open_context_menu(ContextMenuKind::Empty, event.position, window, cx);
                    }),
                )
                .on_drop::<ExternalPaths>(cx.listener(
                    |this, paths: &ExternalPaths, _window, cx| {
                        this.handle_external_drop(paths, cx);
                    },
                ))
                .child(
                    uniform_list("file-list-uniform", item_count, processor)
                        .track_scroll(&self.list_scroll)
                        .flex_grow_1()
                        .size_full()
                        .with_sizing_behavior(ListSizingBehavior::Auto),
                )
                .into_any_element()
        };

        let bounds_cell = self.list_bounds.clone();
        let paint_rect = self.marquee_paint_rect();
        let overlay = canvas(
            move |bounds, _window, _cx| {
                bounds_cell.set(Some(bounds));
            },
            move |_bounds, _state, window, _cx| {
                if let Some((x, y, w, h)) = paint_rect {
                    let rect_bounds = Bounds {
                        origin: point(px(x), px(y)),
                        size: size(px(w), px(h)),
                    };
                    window.paint_quad(
                        fill(rect_bounds, themed_rgba(0x4cc2ff33))
                            .border_widths(Edges::all(px(1.)))
                            .border_color(themed_rgba(0x4cc2ffcc)),
                    );
                }
            },
        )
        .absolute()
        .left(px(0.))
        .top(px(0.))
        .size_full();

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .when_some(header_opt, |d, header| d.child(header))
            .child(
                v_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .child(overlay),
            )
            .with_animation(
                ("view-fade", self.view_gen),
                Animation::new(Duration::from_millis(120)).with_easing(|t| t),
                |el, delta| el.opacity(0.90 + 0.10 * delta),
            )
            .into_any_element()
    }

    fn highlighted_name(&self, name: &str, query: &str) -> AnyElement {
        let p = self.palette;
        let font = (12.5 * self.zoom_scale()).max(10.5);
        let needle = query.trim();
        // Fixed-height Details/Compact rows must never wrap a long file name
        // onto a second line, otherwise the tail overlaps the next row and
        // looks like two names are shown in one row (very visible in the
        // Recycle Bin, where names are hash-like). Truncate with an ellipsis.
        if needle.is_empty() {
            return div()
                .min_w_0()
                .truncate()
                .text_size(px(font))
                .child(name.to_string())
                .into_any_element();
        }
        let hay = name.to_ascii_lowercase();
        let low = needle.to_ascii_lowercase();
        let Some(start) = hay.find(&low) else {
            return div()
                .min_w_0()
                .truncate()
                .text_size(px(font))
                .child(name.to_string())
                .into_any_element();
        };
        let end = start + low.len();
        let mut row = h_flex().min_w_0().items_center().truncate();
        if start > 0 {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(font))
                    .child(name[..start].to_string()),
            );
        }
        row = row.child(
            div()
                .flex_shrink_0()
                .px(px(1.))
                .rounded(px(2.))
                .bg(themed_rgba(0x60cdff3d))
                .text_color(themed_rgb(0xffffff))
                .text_size(px(font))
                .child(name[start..end].to_string()),
        );
        if end < name.len() {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(font))
                    .child(name[end..].to_string()),
            );
        }
        let _ = p;
        row.into_any_element()
    }

    fn render_file_row(
        &self,
        index: usize,
        entry: &FsEntry,
        selected: bool,
        is_drop_target: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let path = entry.path.clone();
        let path_click = path.clone();
        let path_menu = path.clone();
        let path_down = path.clone();
        let is_dir = entry.is_dir;
        let icon_color = if is_dir { FOLDER_ICON } else { FILE_ICON };
        let scale = self.zoom_scale();
        let icon_box = (16.0 * scale).round().max(12.0);
        let (icon_w, icon_h) = if is_dir {
            (icon_box, (icon_box * 0.78).round().max(9.0))
        } else {
            ((icon_box * 0.76).round().max(8.0), icon_box)
        };
        let meta_font = (12.0 * scale).max(9.5);
        let icon = self.icon_for_entry(entry);
        let display_name = self.display_entry_name(entry);
        let query = self.tabs[self.active].filter.trim().to_string();
        let in_recycle = self.tabs[self.active].special == Some(SpecialView::RecycleBin);
        let is_renaming =
            matches!(&self.pending, PendingOp::Rename(rename_path) if rename_path == &path);
        let is_cut = self.clipboard.as_ref().is_some_and(|(mode, paths)| {
            *mode == ClipMode::Cut && paths.iter().any(|item| item == &entry.path)
        });
        let origin_text = entry
            .origin
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "—".to_string());
        // Recycle Bin rows have no hover tooltip at all. A filename/path popup
        // floats over neighbouring rows and made Ctrl+A + moving the mouse
        // show another name on top of the list; original locations are kept
        // in the dedicated 原位置 column instead.
        let origin_width = self.origin_col_width();
        h_flex()
            .id(("file-row", index))
            .w_full()
            .h(px(self.row_height()))
            .pt(px(2.))
            .px(px(16.))
            .gap(px((12.0 * scale).max(8.0)))
            .items_center()
            .cursor_pointer()
            .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
            .when(!is_drop_target && selected, |d| d.bg(p.card_strong))
            .when(is_cut, |d| d.opacity(0.55))
            .when(!is_drop_target, |d| {
                d.hover(|s| s.bg(themed_rgba(0xffffff10)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    if this.entry_hit_at(event.position).is_some() {
                        this.begin_drag_candidate(path_down.clone(), event.position);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let mods = event.modifiers();
                this.handle_row_click(path_click.clone(), is_dir, mods, event.mouse_position(), cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.entry_hit_at(event.position).is_none() {
                        return;
                    }
                    cx.stop_propagation();
                    let tab = &mut this.tabs[this.active];
                    if !tab.selected.iter().any(|p| p == &path_menu) {
                        tab.selected = vec![path_menu.clone()];
                    }
                    tab.anchor = Some(path_menu.clone());
                    this.last_click = None;
                    this.open_context_menu(ContextMenuKind::Item, event.position, window, cx);
                }),
            )
            .child(
                h_flex()
                    .w(px(self.name_col_width()))
                    .flex_shrink_0()
                    .min_w_0()
                    .gap(px(if is_dir { 4.0 * scale } else { 6.0 * scale }))
                    .items_center()
                    .child(if let Some(image) = icon {
                        let draw_size = if is_dir {
                            (18.0 * scale).round().max(12.0)
                        } else {
                            icon_box
                        };
                        div()
                            .w(px(draw_size))
                            .h(px(draw_size))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(image)
                                    .w(px(draw_size))
                                    .h(px(draw_size))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .w(px(icon_w))
                            .h(px(icon_h))
                            .rounded_sm()
                            .flex_shrink_0()
                            .bg(rgb(icon_color))
                            .into_any_element()
                    })
                    .child(if is_renaming {
                        div()
                            .flex_1()
                            .min_w_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(
                                Input::new(&self.action_input)
                                    .small()
                                    .cleanable(false)
                                    .aria_label(win_locale::tr("重命名")),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(self.highlighted_name(&display_name, &query))
                            .into_any_element()
                    }),
            )
            .when(in_recycle && self.show_col_origin, move |d| {
                d.child(
                    div()
                        .w(px(origin_width))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(meta_font))
                        .text_color(rgb(p.text_muted))
                        .child(origin_text),
                )
            })
            .when(self.show_col_modified, |d| {
                d.child(
                    div()
                        .w(px(self.scaled_col_width(0)))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(meta_font))
                        .text_color(rgb(p.text))
                        .child(format_timestamp(entry.modified)),
                )
            })
            .when(self.show_col_type, |d| {
                d.child(
                    div()
                        .w(px(self.scaled_col_width(1)))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(meta_font))
                        .text_color(rgb(p.text))
                        .child(entry.type_label.clone()),
                )
            })
            .when(self.show_col_size, |d| {
                d.child(
                    h_flex()
                        .w(px(self.scaled_col_width(2)))
                        .flex_shrink_0()
                        .text_size(px(meta_font))
                        .text_color(rgb(p.text))
                        .child(if entry.is_dir {
                            String::new()
                        } else {
                            format_size(entry.size)
                        }),
                )
            })
            .into_any_element()
    }

    fn handle_list_scroll_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = match event.delta {
            ScrollDelta::Lines(delta) => delta.y,
            ScrollDelta::Pixels(delta) => delta.y / px(1.0),
        };
        if delta.abs() < 0.01 {
            return;
        }
        if event.modifiers.control {
            self.apply_zoom(if delta > 0.0 { 1 } else { -1 }, cx);
            cx.stop_propagation();
            return;
        }
        // Explorer scrolls multi-column List view horizontally with Shift+wheel.
        if event.modifiers.shift && self.effective_view_mode() == ViewMode::List {
            let pixels = match event.delta {
                ScrollDelta::Lines(delta) => delta.y * 48.0,
                ScrollDelta::Pixels(delta) => delta.y / px(1.0),
            };
            let max_x = (self.grid_scroll.max_offset().x / px(1.0)).abs();
            let current = self.grid_scroll.offset();
            let x = (current.x / px(1.0) + pixels).clamp(-max_x, 0.0);
            self.grid_scroll.set_offset(point(px(x), current.y));
            cx.stop_propagation();
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)] // Compact row renderer shares state flags with the details view.
    fn render_compact_file_row(
        &self,
        index: usize,
        entry: &FsEntry,
        selected: bool,
        is_drop_target: bool,
        content: bool,
        cell_width: Option<f32>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let path = entry.path.clone();
        let path_click = path.clone();
        let path_menu = path.clone();
        let path_down = path.clone();
        let is_dir = entry.is_dir;
        let scale = self.zoom_scale();
        let meta_font = (11.5 * scale).max(9.5);
        let icon_size = ((if content { 28.0 } else { 16.0 }) * scale)
            .round()
            .max(12.0);
        let edit_width = cell_width
            .map(|w| (w - 48.0 * scale).max(80.0))
            .unwrap_or(220.0 * scale);
        let icon = self.icon_for_entry(entry);
        let display_name = self.display_entry_name(entry);
        let query = self.tabs[self.active].filter.trim().to_string();
        let is_renaming =
            matches!(&self.pending, PendingOp::Rename(rename_path) if rename_path == &path);
        let is_cut = self.clipboard.as_ref().is_some_and(|(mode, paths)| {
            *mode == ClipMode::Cut && paths.iter().any(|item| item == &entry.path)
        });
        let mut row = h_flex()
            .id(("compact-row", index))
            .h(px(self.row_height()))
            .when_some(cell_width, |d, w| {
                d.w(px(w)).flex_shrink_0().px(px((8.0 * scale).round()))
            })
            .when(cell_width.is_none(), |d| {
                d.w_full().px(px(if content { 16.0 } else { 12.0 }))
            })
            .gap(px((8.0 * scale).max(6.0)))
            .items_center()
            .cursor_pointer()
            .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
            .when(!is_drop_target && selected, |d| d.bg(p.card_strong))
            .when(is_cut, |d| d.opacity(0.55))
            .when(!is_drop_target, |d| {
                d.hover(|s| s.bg(themed_rgba(0xffffff10)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    if this.entry_hit_at(event.position).is_some() {
                        this.begin_drag_candidate(path_down.clone(), event.position);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let mods = event.modifiers();
                this.handle_row_click(path_click.clone(), is_dir, mods, event.mouse_position(), cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.entry_hit_at(event.position).is_none() {
                        return;
                    }
                    cx.stop_propagation();
                    let tab = &mut this.tabs[this.active];
                    if !tab.selected.iter().any(|p| p == &path_menu) {
                        tab.selected = vec![path_menu.clone()];
                    }
                    tab.anchor = Some(path_menu.clone());
                    this.last_click = None;
                    this.open_context_menu(ContextMenuKind::Item, event.position, window, cx);
                }),
            )
            .child(if let Some(image) = icon {
                img(image)
                    .w(px(icon_size))
                    .h(px(icon_size))
                    .flex_shrink_0()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else if is_dir {
                svg_icon(IC_FOLDER, icon_size, FOLDER_ICON).into_any_element()
            } else {
                div()
                    .w(px((icon_size * 0.76).round()))
                    .h(px(icon_size))
                    .rounded_sm()
                    .flex_shrink_0()
                    .bg(rgb(FILE_ICON))
                    .into_any_element()
            })
            .child(if is_renaming {
                div()
                    .w(px(edit_width))
                    .min_w_0()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        Input::new(&self.action_input)
                            .small()
                            .cleanable(false)
                            .aria_label(win_locale::tr("重命名")),
                    )
                    .into_any_element()
            } else {
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(self.highlighted_name(&display_name, &query))
                    .into_any_element()
            });
        if content {
            let meta_color = rgb(p.text_muted);
            row = row
                .child(
                    div()
                        .w(px((150.0 * scale).round()))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(meta_font))
                        .text_color(meta_color)
                        .child(format_timestamp(entry.modified)),
                )
                .child(
                    div()
                        .w(px((100.0 * scale).round()))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(meta_font))
                        .text_color(meta_color)
                        .child(entry.type_label.clone()),
                )
                .child(
                    h_flex()
                        .w(px((80.0 * scale).round()))
                        .flex_shrink_0()
                        .justify_end()
                        .text_size(px(meta_font))
                        .text_color(meta_color)
                        .child(if entry.is_dir {
                            String::new()
                        } else {
                            format_size(entry.size)
                        }),
                );
        }
        row.into_any_element()
    }

    fn render_grid_cell(
        &self,
        index: usize,
        entry: &FsEntry,
        selected: bool,
        is_drop_target: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let path = entry.path.clone();
        let path_click = path.clone();
        let path_menu = path.clone();
        let path_down = path.clone();
        let is_dir = entry.is_dir;
        let scale = self.zoom_scale();
        let tiles = self.view_mode == ViewMode::Tiles;
        let (cell_w, cell_h) = self.grid_cell_size();
        let icon_size = self.grid_icon_size();
        let font = (12.5 * scale).max(10.5);
        let meta_font = (11.5 * scale).max(9.5);
        let icon = self.icon_for_entry(entry);
        let display_name = self.display_entry_name(entry);
        // Recycle Bin cells deliberately have no hover tooltip: the original
        // location already has a dedicated column in Details view, and a
        // filename popup over neighbouring rows made Ctrl+A + hover show two
        // filenames at once.
        let tip_name = if entry.origin.is_some() {
            None
        } else {
            Some(display_name.clone())
        };
        let query = self.tabs[self.active].filter.trim().to_string();
        let is_renaming =
            matches!(&self.pending, PendingOp::Rename(rename_path) if rename_path == &path);
        let is_cut = self.clipboard.as_ref().is_some_and(|(mode, paths)| {
            *mode == ClipMode::Cut && paths.iter().any(|item| item == &entry.path)
        });
        let meta_text = if entry.is_dir {
            win_locale::tr("文件夹").to_string()
        } else {
            format!("{} · {}", entry.type_label, format_size(entry.size))
        };
        let icon_el: AnyElement = if let Some(image) = icon {
            img(image)
                .w(px(icon_size))
                .h(px(icon_size))
                .flex_shrink_0()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else if is_dir {
            svg_icon(IC_FOLDER, icon_size, FOLDER_ICON).into_any_element()
        } else {
            div()
                .w(px((icon_size * 0.76).round()))
                .h(px(icon_size))
                .rounded_sm()
                .flex_shrink_0()
                .bg(rgb(FILE_ICON))
                .into_any_element()
        };
        let mut cell = div()
            .id(("grid-cell", index))
            .flex()
            .when(tiles, |d| {
                d.flex_row().items_center().px(px(8.)).gap(px(8.))
            })
            .when(!tiles, |d| {
                d.flex_col()
                    .items_center()
                    .justify_start()
                    .px(px(6.))
                    .py(px(8.))
                    .gap(px(6.))
            })
            .w(px(cell_w))
            .h(px(cell_h))
            .flex_shrink_0()
            .rounded(px(6.))
            .overflow_hidden()
            .cursor_pointer()
            .when_some(tip_name, |d, text| {
                d.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            })
            .when(is_drop_target, |d| d.bg(themed_rgba(0x4cc2ff3a)))
            .when(!is_drop_target && selected, |d| d.bg(p.card_strong))
            .when(is_cut, |d| d.opacity(0.55))
            .when(!is_drop_target, |d| {
                d.hover(|s| s.bg(themed_rgba(0xffffff10)))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    if this.entry_hit_at(event.position).is_some() {
                        this.begin_drag_candidate(path_down.clone(), event.position);
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let mods = event.modifiers();
                this.handle_row_click(path_click.clone(), is_dir, mods, event.mouse_position(), cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if this.entry_hit_at(event.position).is_none() {
                        return;
                    }
                    cx.stop_propagation();
                    let tab = &mut this.tabs[this.active];
                    if !tab.selected.iter().any(|p| p == &path_menu) {
                        tab.selected = vec![path_menu.clone()];
                    }
                    tab.anchor = Some(path_menu.clone());
                    this.last_click = None;
                    this.open_context_menu(ContextMenuKind::Item, event.position, window, cx);
                }),
            );
        if tiles {
            cell = cell.child(icon_el).child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(2.))
                    .child(if is_renaming {
                        div()
                            .min_w_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Input::new(&self.action_input)
                                    .small()
                                    .cleanable(false)
                                    .aria_label(win_locale::tr("重命名")),
                            )
                            .into_any_element()
                    } else {
                        self.highlighted_name(&display_name, &query)
                    })
                    .child(
                        div()
                            .truncate()
                            .text_size(px(meta_font))
                            .text_color(rgb(p.text_muted))
                            .child(meta_text),
                    ),
            );
        } else {
            cell = cell
                .child(
                    div()
                        .w(px(cell_w - 12.0))
                        .h(px(icon_size + 10.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon_el),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .justify_center()
                        .child(if is_renaming {
                            div()
                                .w_full()
                                .min_w_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Input::new(&self.action_input)
                                        .small()
                                        .cleanable(false)
                                        .aria_label(win_locale::tr("重命名")),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .max_w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .text_size(px(font))
                                .child(display_name)
                                .into_any_element()
                        }),
                );
        }
        cell.into_any_element()
    }

    fn context_menu_item(
        &self,
        id: &'static str,
        label: &'static str,
        shortcut: &'static str,
        enabled: bool,
        action: MenuAction,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let text_color = if enabled { p.text } else { p.text_muted };
        h_flex()
            .id(id)
            .w_full()
            .h(px(30.))
            .px_2()
            .gap_2()
            .items_center()
            .rounded_sm()
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff16)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.run_menu_action(action, event.modifiers().shift, window, cx)
                    }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(text_color))
                    .child(label),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(shortcut),
            )
            .into_any_element()
    }

    fn column_toggle_item(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        enabled: bool,
        column: ColumnToggle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let text_color = if enabled { p.text } else { p.text_muted };
        let check_color = if enabled { p.accent } else { p.text_muted };
        h_flex()
            .id(id)
            .w_full()
            .h(px(30.))
            .px_2()
            .gap_2()
            .items_center()
            .rounded_sm()
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff16)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.toggle_column(column, cx);
                    }))
            })
            .when(!enabled, |d| d.opacity(0.8))
            .child(
                div()
                    .w(px(16.))
                    .h(px(16.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .when(checked, |d| d.child(svg_icon(IC_CHECK, 13., check_color))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(text_color))
                    .child(label),
            )
            .into_any_element()
    }

    fn render_context_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu?;
        let p = self.palette;
        let special = self.tabs[self.active].special;
        let can_edit = special.is_none();
        let has_selection = !self.tabs[self.active].selected.is_empty();
        let editable_selection = can_edit && has_selection;
        let has_clipboard = can_edit && (self.clipboard.is_some() || clipboard_has_files());
        let in_recycle = special == Some(SpecialView::RecycleBin);
        let has_entries = !self.tabs[self.active].entries.is_empty();
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f5),
        };
        let separator = || div().w_full().h(px(1.)).my(px(3.)).bg(p.border);

        let mut panel = v_flex()
            .id("context-menu")
            .absolute()
            .left(menu.position.x)
            .top(menu.position.y)
            .w(px(236.))
            .p(px(5.))
            .gap(px(1.))
            .rounded_md()
            .bg(menu_bg)
            .border_1()
            .border_color(p.border)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.context_menu = None;
                cx.notify();
            }));

        match menu.kind {
            ContextMenuKind::Header => {
                let modified_label = if in_recycle {
                    win_locale::tr("删除日期")
                } else {
                    win_locale::tr("修改日期")
                };
                let size_label = if special == Some(SpecialView::ThisPc) {
                    win_locale::tr("可用空间")
                } else {
                    win_locale::tr("大小")
                };
                panel = panel.child(self.column_toggle_item(
                    "menu-col-name",
                    win_locale::tr("名称"),
                    true,
                    false,
                    ColumnToggle::Modified,
                    cx,
                ));
                if in_recycle {
                    panel = panel.child(self.column_toggle_item(
                        "menu-col-origin",
                        win_locale::tr("原位置"),
                        self.show_col_origin,
                        true,
                        ColumnToggle::Origin,
                        cx,
                    ));
                }
                panel = panel
                    .child(self.column_toggle_item(
                        "menu-col-modified",
                        modified_label,
                        self.show_col_modified,
                        true,
                        ColumnToggle::Modified,
                        cx,
                    ))
                    .child(self.column_toggle_item(
                        "menu-col-type",
                        win_locale::tr("类型"),
                        self.show_col_type,
                        true,
                        ColumnToggle::Type,
                        cx,
                    ))
                    .child(self.column_toggle_item(
                        "menu-col-size",
                        size_label,
                        self.show_col_size,
                        true,
                        ColumnToggle::Size,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-autofit-columns",
                        win_locale::tr("自动调整所有列宽"),
                        "",
                        true,
                        MenuAction::AutoFitColumns,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-reset-columns",
                        win_locale::tr("重置列宽"),
                        "",
                        true,
                        MenuAction::ResetColumns,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-header-sort-name",
                        win_locale::tr("名称"),
                        "",
                        true,
                        MenuAction::SortBy(SortKey::Name),
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-header-sort-modified",
                        modified_label,
                        "",
                        true,
                        MenuAction::SortBy(SortKey::Modified),
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-header-sort-type",
                        win_locale::tr("类型"),
                        "",
                        true,
                        MenuAction::SortBy(SortKey::Type),
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-header-sort-size",
                        size_label,
                        "",
                        true,
                        MenuAction::SortBy(SortKey::Size),
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-header-sort-asc",
                        win_locale::tr("递增"),
                        "",
                        self.sort_ascending,
                        MenuAction::SortDirection(true),
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-header-sort-desc",
                        win_locale::tr("递减"),
                        "",
                        !self.sort_ascending,
                        MenuAction::SortDirection(false),
                        cx,
                    ));
            }
            ContextMenuKind::Item if in_recycle => {
                panel = panel
                    .child(self.context_menu_item(
                        "menu-restore-recycle",
                        win_locale::tr("还原"),
                        "",
                        has_selection,
                        MenuAction::RestoreRecycle,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-delete-recycle",
                        win_locale::tr("删除"),
                        "Delete",
                        has_selection,
                        MenuAction::Delete,
                        cx,
                    ));
            }
            ContextMenuKind::Empty if in_recycle => {
                panel = panel
                    .child(self.context_menu_item(
                        "menu-empty-recycle",
                        win_locale::tr("清空回收站"),
                        "",
                        has_entries,
                        MenuAction::EmptyRecycleBin,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-refresh-recycle",
                        win_locale::tr("刷新"),
                        "F5",
                        true,
                        MenuAction::Refresh,
                        cx,
                    ));
            }
            ContextMenuKind::Item => {
                panel = panel
                    .child(self.context_menu_item(
                        "menu-open",
                        win_locale::tr("打开"),
                        "",
                        has_selection,
                        MenuAction::Open,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-cut",
                        win_locale::tr("剪切"),
                        "Ctrl+X",
                        editable_selection,
                        MenuAction::Cut,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-copy",
                        win_locale::tr("复制"),
                        "Ctrl+C",
                        editable_selection,
                        MenuAction::Copy,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-paste",
                        win_locale::tr("粘贴"),
                        "Ctrl+V",
                        has_clipboard,
                        MenuAction::Paste,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-rename",
                        win_locale::tr("重命名"),
                        "F2",
                        editable_selection,
                        MenuAction::Rename,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-delete",
                        win_locale::tr("删除"),
                        "Delete",
                        editable_selection,
                        MenuAction::Delete,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-properties",
                        win_locale::tr("属性"),
                        "Alt+Enter",
                        has_selection,
                        MenuAction::Properties,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-shell-more",
                        win_locale::tr("显示更多选项"),
                        "",
                        has_selection,
                        MenuAction::ShellMore,
                        cx,
                    ));
            }
            ContextMenuKind::Empty => {
                panel = panel
                    .child(self.context_menu_item(
                        "menu-new-folder",
                        win_locale::tr("新建文件夹"),
                        "",
                        can_edit,
                        MenuAction::NewFolder,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-new-text",
                        win_locale::tr("新建文本文档"),
                        "",
                        can_edit,
                        MenuAction::NewTextDocument,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-empty-paste",
                        win_locale::tr("粘贴"),
                        "Ctrl+V",
                        has_clipboard,
                        MenuAction::Paste,
                        cx,
                    ))
                    .child(self.context_menu_item(
                        "menu-refresh",
                        win_locale::tr("刷新"),
                        "F5",
                        true,
                        MenuAction::Refresh,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-toggle-hidden",
                        if self.show_hidden {
                            win_locale::tr("隐藏隐藏项目")
                        } else {
                            win_locale::tr("显示隐藏项目")
                        },
                        "",
                        can_edit,
                        MenuAction::ToggleHidden,
                        cx,
                    ))
                    .child(separator())
                    .child(self.context_menu_item(
                        "menu-shell-more-empty",
                        win_locale::tr("显示更多选项"),
                        "",
                        true,
                        MenuAction::ShellMore,
                        cx,
                    ));
            }
        }
        Some(panel.into_any_element())
    }

    fn render_close_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let request = self.close_confirm?;
        let p = self.palette;
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f8),
        };
        let message = match request {
            Some(_) => win_locale::tr(
                "文件操作仍在进行中。关闭这个标签页将取消当前的复制/移动操作，确定继续吗？",
            ),
            None => win_locale::tr(
                "文件操作仍在进行中。现在关闭窗口将取消当前的复制/移动操作，确定继续吗？",
            ),
        };
        Some(
            div()
                .id("close-confirm-overlay")
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(themed_rgba(0x000000a0))
                .occlude()
                .child(
                    v_flex()
                        .id("close-confirm-dialog")
                        .w(px(420.))
                        .p_5()
                        .gap_3()
                        .rounded_lg()
                        .bg(menu_bg)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_lg()
                                .font_bold()
                                .text_color(rgb(p.text))
                                .child(win_locale::tr("文件操作仍在进行中")),
                        )
                        .child(div().text_sm().text_color(rgb(p.text_muted)).child(message))
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("close-confirm-cancel")
                                        .ghost()
                                        .label(win_locale::tr("返回"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.close_confirm = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("close-confirm-ok")
                                        .primary()
                                        .label(win_locale::tr("仍要关闭"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            cx.stop_propagation();
                                            this.confirm_close_force(window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_delete_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.delete_prompt.clone()?;
        let p = self.palette;
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f8),
        };
        let tab = &self.tabs[self.active];
        let entry_is_dir = |path: &Path| {
            tab.entries
                .iter()
                .find(|entry| entry.path == path)
                .map(|entry| entry.is_dir)
                .unwrap_or_else(|| path.is_dir())
        };
        let display_name = |path: &Path| {
            tab.entries
                .iter()
                .find(|entry| entry.path == path)
                .map(|entry| {
                    entry
                        .display_name
                        .clone()
                        .unwrap_or_else(|| entry.name.clone())
                })
                .unwrap_or_else(|| {
                    let raw = path
                        .file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_default();
                    // Never surface the internal $R... payload name for a
                    // Recycle Bin entry that vanished from the snapshot.
                    if raw.starts_with("$R") || raw.starts_with("$r") {
                        win_locale::tr("所选项目").to_string()
                    } else if raw.is_empty() {
                        path.display().to_string()
                    } else {
                        raw
                    }
                })
        };
        let (title, body) = match &prompt {
            DeletePrompt::Recycle(paths) if paths.len() == 1 => {
                let name = display_name(&paths[0]);
                if entry_is_dir(&paths[0]) {
                    (
                        win_locale::tr("删除文件夹"),
                        win_locale::tr_format!("确定要将文件夹“{}”移到回收站吗？", name),
                    )
                } else {
                    (
                        win_locale::tr("删除文件"),
                        win_locale::tr_format!("确定要将“{}”移到回收站吗？", name),
                    )
                }
            }
            DeletePrompt::Recycle(paths) => (
                win_locale::tr("删除多个项目"),
                win_locale::tr_format!("确定要将这 {} 个项目移到回收站吗？", paths.len()),
            ),
            DeletePrompt::PermanentFiles(paths) if paths.len() == 1 => {
                let name = display_name(&paths[0]);
                if entry_is_dir(&paths[0]) {
                    (
                        win_locale::tr("删除文件夹"),
                        win_locale::tr_format!("确定要永久删除文件夹“{}”吗？", name),
                    )
                } else {
                    (
                        win_locale::tr("删除文件"),
                        win_locale::tr_format!("确定要永久删除“{}”吗？", name),
                    )
                }
            }
            DeletePrompt::PermanentFiles(paths) => (
                win_locale::tr("删除多个项目"),
                win_locale::tr_format!("确定要永久删除这 {} 个项目吗？", paths.len()),
            ),
            DeletePrompt::PermanentRecycle(paths) if paths.len() == 1 => {
                let name = display_name(&paths[0]);
                if entry_is_dir(&paths[0]) {
                    (
                        win_locale::tr("删除文件夹"),
                        win_locale::tr_format!("确定要永久删除文件夹“{}”吗？", name),
                    )
                } else {
                    (
                        win_locale::tr("删除文件"),
                        win_locale::tr_format!("确定要永久删除“{}”吗？", name),
                    )
                }
            }
            DeletePrompt::PermanentRecycle(paths) => (
                win_locale::tr("删除多个项目"),
                win_locale::tr_format!("确定要永久删除这 {} 个项目吗？", paths.len()),
            ),
            DeletePrompt::EmptyRecycleBin => (
                win_locale::tr("清空回收站"),
                win_locale::tr("确定要永久删除回收站中的所有项目吗？").to_string(),
            ),
        };
        Some(
            div()
                .id("delete-confirm-overlay")
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(themed_rgba(0x000000a0))
                .occlude()
                .child(
                    v_flex()
                        .id("delete-confirm-dialog")
                        .w(px(420.))
                        .p_5()
                        .gap_3()
                        .rounded_lg()
                        .bg(menu_bg)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_lg()
                                .font_bold()
                                .text_color(rgb(p.text))
                                .child(title),
                        )
                        .child(div().text_sm().text_color(rgb(p.text_muted)).child(body))
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("delete-dialog-yes")
                                        .primary()
                                        .label(win_locale::tr("是(Y)"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.resolve_delete_prompt(true, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("delete-dialog-no")
                                        .ghost()
                                        .label(win_locale::tr("否(N)"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.resolve_delete_prompt(false, window, cx);
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Centered modal progress dialog for Recycle Bin operations (empty /
    /// permanent delete / restore). While the worker is still scanning the
    /// Recycle Bin (`total == 0`) it shows an indeterminate marching bar and
    /// "正在扫描回收站项目…". Once the total is known it shows the processed
    /// count, percentage, and an explicit "已运行：N 秒" counter (elapsed time
    /// since the user confirmed, never an estimated completion time).
    fn render_recycle_progress_dialog(&self) -> Option<AnyElement> {
        let op = self.recycle_op.as_ref()?;
        let p = self.palette;
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f8),
        };
        let total = op.progress.total.load(Ordering::Relaxed);
        let done = op.progress.done.load(Ordering::Relaxed);
        let scanning = total == 0;
        let elapsed = op.started.elapsed().as_secs();
        let progress_bar = if scanning {
            // Indeterminate marquee: a 30%-wide accent segment sliding across
            // the track on a 1.4s loop, refreshed by the 80ms UI poll timer.
            let shift = ((op.started.elapsed().as_millis() % 1400) as f32 / 1400.0) * 0.7;
            div()
                .relative()
                .w_full()
                .h(px(8.))
                .rounded_sm()
                .bg(themed_rgba(0xffffff20))
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .left(relative(shift))
                        .h_full()
                        .w(relative(0.3))
                        .rounded_sm()
                        .bg(rgb(p.accent)),
                )
                .into_any_element()
        } else {
            let done_clamped = done.min(total);
            let pct = (done_clamped as f32 / total as f32).clamp(0.0, 1.0);
            div()
                .w_full()
                .h(px(8.))
                .rounded_sm()
                .bg(themed_rgba(0xffffff20))
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(pct))
                        .rounded_sm()
                        .bg(rgb(p.accent)),
                )
                .into_any_element()
        };
        let status_text = if scanning {
            op.kind.scanning_label().to_string()
        } else {
            op.kind.working_label().to_string()
        };
        let count_text = if scanning {
            win_locale::tr("正在统计项目数量…").to_string()
        } else {
            let done_clamped = done.min(total);
            let pct = (done_clamped as f64 / total as f64 * 100.0).round() as u32;
            win_locale::tr_format!("已处理：{} / {} 个项目（{}%）", done_clamped, total, pct)
        };
        Some(
            div()
                .id("recycle-progress-overlay")
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(themed_rgba(0x000000a0))
                .occlude()
                .child(
                    v_flex()
                        .id("recycle-progress-dialog")
                        .w(px(460.))
                        .p_5()
                        .gap_3()
                        .rounded_lg()
                        .bg(menu_bg)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_lg()
                                .font_bold()
                                .text_color(rgb(p.text))
                                .child(op.kind.dialog_title()),
                        )
                        .child(div().text_sm().text_color(rgb(p.text)).child(status_text))
                        .child(progress_bar)
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .text_color(rgb(p.text_muted))
                                        .child(count_text),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_sm()
                                        .text_color(rgb(p.text_muted))
                                        .child(win_locale::tr_format!("已运行：{} 秒", elapsed)),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_conflict_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dialog = self.conflict.as_ref()?;
        let p = self.palette;
        let count = dialog.conflicts.len();
        let mut list = v_flex()
            .w_full()
            .max_h(px(150.))
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(match p.mode {
                SurfaceMode::Solid => themed_rgb(0x1f2326),
                SurfaceMode::Translucent => themed_rgba(0x00000050),
            })
            .overflow_hidden();
        for target in dialog.conflicts.iter().take(5) {
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| target.display().to_string());
            list = list.child(
                div()
                    .truncate()
                    .text_sm()
                    .text_color(rgb(p.text))
                    .child(name),
            );
        }
        if count > 5 {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(win_locale::tr_format!("……以及其他 {} 个项目", count - 5)),
            );
        }
        let menu_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2d3236),
            SurfaceMode::Translucent => themed_rgba(0x262b30f8),
        };
        Some(
            div()
                .id("conflict-overlay")
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(themed_rgba(0x000000a0))
                .occlude()
                .child(
                    v_flex()
                        .id("conflict-dialog")
                        .w(px(480.))
                        .p_5()
                        .gap_3()
                        .rounded_lg()
                        .bg(menu_bg)
                        .border_1()
                        .border_color(p.border)
                        .child(
                            div()
                                .text_lg()
                                .font_bold()
                                .text_color(rgb(p.text))
                                .child(win_locale::tr("替换或跳过文件")),
                        )
                        .child(div().text_sm().text_color(rgb(p.text_muted)).child(
                            win_locale::tr_format!(
                                    "目标文件夹“{}”已包含 {} 个同名项目。要{}这些项目吗？",
                                    dialog
                                        .dest
                                        .file_name()
                                        .map(|n| n.to_string_lossy().to_string())
                                        .unwrap_or_else(|| dialog.dest.display().to_string()),
                                    count,
                                    dialog.kind.verb()
                                ),
                        ))
                        .child(list)
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("conflict-replace")
                                        .primary()
                                        .label(win_locale::tr("替换目标中的文件"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.resolve_conflict(Some(true), window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("conflict-skip")
                                        .ghost()
                                        .label(win_locale::tr("跳过这些文件"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.resolve_conflict(Some(false), window, cx)
                                        })),
                                )
                                .child(
                                    Button::new("conflict-cancel")
                                        .ghost()
                                        .label(win_locale::tr("取消"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.resolve_conflict(None, window, cx)
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn search_placeholder_text(&self) -> String {
        let Some(tab) = self.tabs.get(self.active) else {
            return win_locale::t("在当前文件夹中搜索", "Search in current folder").to_string();
        };
        if let Some(view) = tab.special {
            return win_locale::tf("在 {} 中搜索", "Search in {}", &[view.title()]);
        }
        let name = tab
            .path
            .file_name()
            .filter(|name| !name.is_empty())
            .map(|name| name.to_string_lossy().to_string())
            .or_else(|| {
                self.drives
                    .iter()
                    .find(|drive| tab.path.starts_with(&drive.path))
                    .map(|drive| drive.display_name.clone())
            })
            .unwrap_or_else(|| tab.title());
        win_locale::tf("在 {} 中搜索", "Search in {}", &[&name])
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let tab = &self.tabs[self.active];
        let filter = tab.filter.trim().to_ascii_lowercase();
        let item_count = tab
            .entries
            .iter()
            .filter(|entry| filter.is_empty() || entry.name.to_ascii_lowercase().contains(&filter))
            .count();
        let selected_text = if tab.selected.is_empty() {
            String::new()
        } else if tab.selected.len() == 1 {
            let selected_path = &tab.selected[0];
            let display = tab
                .entries
                .iter()
                .find(|entry| &entry.path == selected_path)
                .map(|entry| entry.name.clone())
                .or_else(|| {
                    selected_path
                        .file_name()
                        .map(|name| name.to_string_lossy().to_string())
                });
            match display {
                Some(name) => win_locale::tr_format!("已选择：{}", name),
                None => win_locale::tr("已选择 1 个项目").to_string(),
            }
        } else {
            win_locale::tr_format!("已选择 {} 个项目", tab.selected.len())
        };
        let left: AnyElement = if let Some((message, success)) = &self.action_message {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.))
                .text_color(rgb(if *success { OK_GREEN } else { p.warning }))
                .child(message.clone())
                .into_any_element()
        } else {
            h_flex()
                .gap(px(10.))
                .items_center()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(
                            if p.mode == SurfaceMode::Solid && p.variant == ThemeVariant::Dark {
                                0xdedede
                            } else {
                                p.text
                            },
                        ))
                        .child(win_locale::tr_format!("{} 个项目", item_count)),
                )
                .when(!selected_text.is_empty(), |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(p.text_muted))
                            .child(selected_text.clone()),
                    )
                })
                .child(div().w(px(1.)).h(px(12.)).bg(
                    if p.mode == SurfaceMode::Solid && p.variant == ThemeVariant::Dark {
                        themed_rgb(0xe6e6e6)
                    } else {
                        themed_rgba(0xffffff1f)
                    },
                ))
                .into_any_element()
        };
        let current_view = self.effective_view_mode();
        let dark_status = p.mode == SurfaceMode::Solid && p.variant == ThemeVariant::Dark;
        let status_bg = if dark_status {
            themed_rgb(0x1c1c1c)
        } else {
            p.sidebar
        };
        let view_mode_button = |id: &'static str, mode: ViewMode, cx: &mut Context<Self>| {
            let active = current_view == mode;
            let p = self.palette;
            let icon: AnyElement = match mode {
                ViewMode::Details => layered_svg_icon(
                    IC_STATUS_DETAILS_BASE,
                    IC_STATUS_DETAILS_LINES,
                    16.,
                    if dark_status { 0xc2c0c0 } else { 0x5f5f5f },
                    if dark_status {
                        if active { 0x000000 } else { 0x1c1c1c }
                    } else if active {
                        0xffffff
                    } else {
                        0xf3f3f3
                    },
                ),
                ViewMode::Icons => layered_svg_icon(
                    IC_STATUS_ICONS_OUTER,
                    IC_STATUS_ICONS_INNER,
                    16.,
                    if dark_status { 0xbcbcbc } else { 0x5f5f5f },
                    if dark_status { 0xffffff } else { 0x1f1f1f },
                ),
                _ => fluent_icon('\u{E8FD}', 16., p.text),
            };
            div()
                .id(id)
                .w(px(24.))
                .h(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.))
                .cursor_pointer()
                .when(active, |d| {
                    d.bg(if dark_status {
                        themed_rgb(0x4d4d4d)
                    } else {
                        p.card_strong
                    })
                })
                .hover(|s| s.bg(themed_rgba(0xffffff18)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change_view_mode(mode, cx);
                }))
                .child(icon)
        };
        h_flex()
            .w_full()
            .h(px(26.))
            .pl(px(14.))
            .pr(px(4.))
            .gap(px(8.))
            .items_center()
            .bg(status_bg)
            .child(left)
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap(px(2.))
                    .items_center()
                    .child(view_mode_button(
                        "status-view-details",
                        ViewMode::Details,
                        cx,
                    ))
                    .child(view_mode_button("status-view-icons", ViewMode::Icons, cx)),
            )
    }
}

impl Render for FileExplorerApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_: &mut Window, cx: &mut App| {
            entity
                .update(cx, |app, cx| {
                    if app.close_confirm.is_some() {
                        return false;
                    }
                    if app.operation.is_some() {
                        app.close_confirm = Some(None);
                        cx.notify();
                        return false;
                    }
                    true
                })
                .unwrap_or(true)
        });
        let p = self.palette;
        let want_placeholder = self.search_placeholder_text();
        if self.search_placeholder != want_placeholder {
            self.search_placeholder = want_placeholder.clone();
            self.search.update(cx, |state, cx| {
                state.set_placeholder(want_placeholder, window, cx);
            });
        }
        let context_menu = self.render_context_menu(cx);
        let conflict_dialog = self.render_conflict_dialog(cx);
        let close_dialog = self.render_close_dialog(cx);
        let delete_dialog = self.render_delete_dialog(cx);
        let recycle_dialog = self.render_recycle_progress_dialog();
        let history_dropdown = self.render_history_dropdown(cx);
        let toolbar_menu = self.render_toolbar_menu(cx);
        let drag_ghost = self.render_drag_ghost();
        let maximized = window.is_maximized();
        let content = h_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .items_start()
            .child(self.render_nav_pane(cx))
            .child(self.render_file_list(cx))
            .when(self.details_open, |d| d.child(self.render_details_pane(cx)));
        v_flex()
            .id("explorer-root")
            .relative()
            .font(winui_core::native_ui_font())
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.handle_key_down(event, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if let Some(menu) = this.toolbar_menu {
                        let bounds = Self::toolbar_menu_bounds(menu.kind);
                        if !Self::toolbar_trigger_contains(event.position)
                            && !bounds.contains(&event.position)
                        {
                            this.toolbar_menu = None;
                            cx.notify();
                        }
                    }
                    if let Some(menu) = this.context_menu {
                        let menu_h = px(this.context_menu_height(menu.kind));
                        let menu_bounds = Bounds {
                            origin: menu.position,
                            size: size(px(236.), menu_h),
                        };
                        if !menu_bounds.contains(&event.position) {
                            this.context_menu = None;
                            cx.notify();
                        }
                    }
                    if this.history_open {
                        let in_address_bar = this
                            .address_bounds
                            .get()
                            .is_some_and(|bounds| bounds.contains(&event.position));
                        let in_history_menu = this
                            .history_menu_bounds()
                            .is_some_and(|bounds| bounds.contains(&event.position));
                        if !in_address_bar && !in_history_menu {
                            this.history_open = false;
                            cx.notify();
                        }
                    }
                    let focused = window.focused(cx);
                    let fallback = this.focus_handle.clone();
                    let focused = focused.unwrap_or_else(|| fallback.clone());
                    let search_focused = this.search.read(cx).focus_handle(cx) == focused;
                    let action_focused = this.action_input.read(cx).focus_handle(cx) == focused;
                    let address_focused = this.address_input.read(cx).focus_handle(cx) == focused;
                    if !search_focused && !action_focused && !address_focused {
                        window.focus(&this.focus_handle, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if let Some((col, start_x, start_width)) = this.col_resize {
                    let bounds = match col {
                        ResizeColumn::Modified => (60.0_f32, 360.0_f32),
                        ResizeColumn::Type => (50.0_f32, 260.0_f32),
                        ResizeColumn::Size => (50.0_f32, 200.0_f32),
                    };
                    let dx = (event.position.x - px(start_x)) / px(1.0);
                    let width = (start_width + dx).clamp(bounds.0, bounds.1);
                    this.col_widths[col as usize] = width;
                    cx.notify();
                    return;
                }
                if this.tab_drag.is_some() {
                    this.update_tab_drag(event.position, cx);
                    return;
                }
                if this.marquee.is_some() {
                    this.apply_marquee(event.position, cx);
                }
                if this.drag.is_some() {
                    this.update_drag(event, window, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if this.col_resize.take().is_some() {
                        cx.notify();
                        return;
                    }
                    if let Some(state) = this.tab_drag.take()
                        && state.active
                    {
                        this.suppress_click_until =
                            Some(Instant::now() + Duration::from_millis(300));
                        cx.notify();
                        return;
                    }
                    let had_active_drag = this.drag.as_ref().is_some_and(|drag| drag.active);
                    if this.drag.is_some() {
                        this.finish_drag(event.position, event.modifiers.control, window, cx);
                    }
                    if had_active_drag {
                        return;
                    }
                    if this.marquee.is_some() {
                        this.finish_marquee(event.position, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.context_menu = None;
                    this.marquee = None;
                    this.drag = None;
                    this.go_back(window, cx);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.context_menu = None;
                    this.marquee = None;
                    this.drag = None;
                    this.go_forward(window, cx);
                    cx.notify();
                }),
            )
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.handle_external_drop(paths, cx);
            }))
            .size_full()
            .bg(p.sidebar)
            .text_color(rgb(p.text))
            .child(self.render_tab_strip(maximized, cx))
            .child(self.render_address_bar(cx))
            .child(self.render_command_bar(cx))
            .child(self.render_action_bar(cx))
            .child(content)
            .child(self.render_status_bar(cx))
            .when_some(drag_ghost, |d, ghost| d.child(ghost))
            .when_some(history_dropdown, |d, menu| d.child(menu))
            .when_some(toolbar_menu, |d, menu| d.child(menu))
            .when_some(context_menu, |d, menu| d.child(menu))
            .when_some(conflict_dialog, |d, dialog| d.child(dialog))
            .when_some(close_dialog, |d, dialog| d.child(dialog))
            .when_some(delete_dialog, |d, dialog| d.child(dialog))
            .when_some(recycle_dialog, |d, dialog| d.child(dialog))
    }
}

/// Expands Windows-style `%VAR%` environment variables in an address-bar input.
fn expand_env_vars(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push('%');
            out.push_str(after);
            return out;
        };
        let name = &after[..end];
        if name.is_empty() {
            out.push('%');
        } else if let Ok(value) = std::env::var(name) {
            out.push_str(&value);
        } else {
            out.push('%');
            out.push_str(name);
            out.push('%');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Lexically normalizes `.` and `..` components without touching the filesystem
/// (avoids turning paths into `\\?\` verbatim paths or resolving symlinks).
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        out
    }
}

fn resolve_cli_path(raw: &str, cwd: &Path) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || Path::new(trimmed).is_absolute()
        || trimmed.contains("://")
        || trimmed.to_ascii_lowercase().starts_with("shell:")
    {
        return trimmed.to_string();
    }
    cwd.join(trimmed).to_string_lossy().into_owned()
}

/// Resolves relative `--path` / `--open-with` values before the process leaves
/// the caller's working directory, so detaching the inherited cwd cannot break
/// relative command-line targets.
fn absolutize_path_args(args: &mut [String], cwd: Option<&Path>) {
    let Some(cwd) = cwd else {
        return;
    };
    let mut index = 1;
    while index + 1 < args.len() {
        let flag = args[index].clone();
        if flag == "--path" || flag == "--open-with" {
            args[index + 1] = resolve_cli_path(&args[index + 1], cwd);
            index += 2;
        } else {
            index += 1;
        }
    }
}

fn neutral_working_directory() -> PathBuf {
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let system32 = windows.join("System32");
    if system32.is_dir() {
        system32
    } else if windows.is_dir() {
        windows
    } else {
        PathBuf::from("C:\\")
    }
}

/// Drops the working directory inherited from whatever application launched
/// Explorer. Windows keeps an open handle to a process's current directory,
/// which prevents apps installed under that directory (for example a
/// `D:\Doubao\app` updater) from renaming/replacing their own folder while an
/// Explorer window is open.
fn release_inherited_working_directory() {
    let target = neutral_working_directory();
    let already_detached = std::env::current_dir()
        .map(|cwd| cwd == target)
        .unwrap_or(false);
    if !already_detached {
        let _ = std::env::set_current_dir(&target);
    }
}

/// Splits repeated `--path <target>` arguments into existing directories
/// (rendered inside WinShell Explorer) and non-directory targets (URLs,
/// `shell:` namespace items, `.html`/`.url`/`.lnk` files or nonexistent paths)
/// which must be handed to Windows' default shell verb instead of being
/// silently dropped to "此电脑".
fn partition_initial_targets(args: &[String]) -> (Vec<PathBuf>, Vec<String>) {
    let mut dirs = Vec::new();
    let mut external = Vec::new();
    for pair in args.windows(2) {
        if pair[0] != "--path" {
            continue;
        }
        let raw = pair[1].trim();
        if raw.is_empty() {
            continue;
        }
        let path = PathBuf::from(raw);
        if path.is_dir() {
            dirs.push(path);
        } else {
            external.push(raw.to_string());
        }
    }
    (dirs, external)
}

pub fn run() {
    let mut startup_args: Vec<String> = win_sysinfo::app_args();
    let initial_cwd = std::env::current_dir().ok();
    absolutize_path_args(&mut startup_args, initial_cwd.as_deref());
    if startup_args
        .iter()
        .skip(1)
        .any(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "{}",
            win_locale::tr_format!("win-shell.exe files — 文件资源管理器")
        );
        println!(
            "{}",
            win_locale::tr_format!(
                "用法: win-shell.exe files [--path <目录>]... [--this-pc] [--recycle-bin] [--open-with <文件>]"
            )
        );
        return;
    }
    if let Some(target) = open_with_picker::parse_open_with_arg(&startup_args) {
        release_inherited_working_directory();
        open_with_picker::run(target);
        return;
    }
    release_inherited_working_directory();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);

            let mut theme = ShellTheme::detect_for(BackdropMode::MicaAlt);
            if theme.policy.mode == SurfaceMode::Solid && theme.variant == ThemeVariant::Dark {
                // Flat fallback approximating Win11 26H2 dark Explorer surfaces when
                // DWM Mica Alt is unavailable (e.g. virtual / remote displays).
                theme.palette.sidebar = themed_rgb(0x191919);
                theme.palette.surface = themed_rgb(0x191919);
                theme.palette.card = themed_rgb(0x2d2f34);
                theme.palette.card_strong = themed_rgb(0x333333);
                theme.palette.border = themed_rgb(0x3a3a3a);
                theme.palette.text = 0xffffff;
            }
            let policy = theme.policy;
            let palette = theme.palette;
            winui_core::apply_theme_with(cx, &theme);
            // Match Explorer's brighter search placeholder against the dark surfaces.
            let placeholder_rgb = match theme.variant {
                ThemeVariant::Dark => 0xd0d0d0,
                ThemeVariant::Light => 0x5f5f5f,
                ThemeVariant::HighContrast => theme.palette.text,
            };
            gpui_kit::component::Theme::update(cx, |ui_theme| {
                ui_theme.colors.muted_foreground = rgb(placeholder_rgb).into();
            });

            // Optional repeated `--path <dir>` for development / screenshots: the first
            // path is the initial tab and each additional path opens one more tab.
            let args: Vec<String> = startup_args;
            let (initial_paths, external_targets) = partition_initial_targets(&args);
            // Without --path the Explorer opens the "此电脑" page like clicking This PC.
            // `--recycle-bin` opens the Recycle Bin page directly (used by the desktop
            // shell host when double-clicking the Recycle Bin namespace icon).
            let initial_special = if args.iter().any(|arg| arg == "--recycle-bin") {
                Some(SpecialView::RecycleBin)
            } else if args.iter().any(|arg| arg == "--this-pc") {
                Some(SpecialView::ThisPc)
            } else {
                None
            };
            if !external_targets.is_empty() {
                // Hand non-folder targets (URLs, shell namespace items, HTML/.url
                // files, shortcuts) to the registered default verb without DDEWAIT.
                // Previously `--path "https://..."` fell through `is_dir()` and
                // opened an empty "此电脑" window ("浏览器加载不出来/页面点不开").
                for target in &external_targets {
                    let _ = win_sysinfo::open_shell_target(target);
                }
                if initial_paths.is_empty() && initial_special.is_none() {
                    cx.quit();
                    return;
                }
            }

            let (win_left, win_top, win_w, win_h) =
                win_sysinfo::shell_windows::centered_window_bounds_logical(1270.0, 782.0);
            let bounds = Bounds {
                origin: point(px(win_left), px(win_top)),
                size: size(px(win_w), px(win_h)),
            };
            let window_background = policy.window_background();
            let dark_titlebar = theme.variant != ThemeVariant::Light;
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some(win_locale::t("文件资源管理器", "File Explorer").into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    winui_core::apply_native_titlebar_theme(dark_titlebar);
                    cx.new(|cx| {
                        FileExplorerApp::new(window, cx, palette, initial_paths, initial_special)
                    })
                },
            )
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    use super::{
        ContextMenuKind, DeletePrompt, FileExplorerApp, ListHitLayout, ListHitTest,
        NativeContextMenuRequest, SpecialView, absolutize_path_args, delete_prompt_for,
        is_wsl_unc_path, native_context_menu_request_for, nav_path_label, optional_nav_visibility,
        partition_initial_targets, resolve_cli_path, select_icon_font_for_fonts_dir,
    };

    #[test]
    fn relative_cli_paths_are_resolved_before_working_directory_detaches() {
        use std::path::Path;
        let cwd = Path::new(r"D:\Doubao\app");
        let mut args = vec![
            "win-shell.exe".to_string(),
            "files".to_string(),
            "--path".to_string(),
            r"docs\demo".to_string(),
            "--path".to_string(),
            r"C:\Windows".to_string(),
            "--path".to_string(),
            "https://example.com/".to_string(),
            "--path".to_string(),
            "shell:AppsFolder".to_string(),
            "--open-with".to_string(),
            "note.txt".to_string(),
        ];
        absolutize_path_args(&mut args, Some(cwd));
        assert_eq!(Path::new(&args[3]), cwd.join(r"docs\demo"));
        assert_eq!(Path::new(&args[5]), Path::new(r"C:\Windows"));
        assert_eq!(args[7], "https://example.com/");
        assert_eq!(args[9], "shell:AppsFolder");
        assert_eq!(Path::new(&args[11]), cwd.join("note.txt"));
        assert_eq!(resolve_cli_path("", cwd), "");
    }

    #[test]
    fn nav_path_label_names_wsl_unc_share() {
        use std::path::Path;
        assert_eq!(nav_path_label(Path::new(r"C:\Users\demo\Music")), "Music");
        assert_eq!(
            nav_path_label(Path::new(r"\\wsl.localhost\Ubuntu-24.04")),
            "Ubuntu-24.04"
        );
        assert_eq!(
            nav_path_label(Path::new(r"\\wsl$\Ubuntu-24.04\")),
            "Ubuntu-24.04"
        );
    }

    #[test]
    fn wsl_unc_detection_handles_both_namespace_roots() {
        use std::path::Path;
        // Windows 10 uses \\wsl$ and Windows 11 uses \\wsl.localhost; both
        // need the penguin icon even when the shell namespace CLSID is absent.
        assert!(is_wsl_unc_path(Path::new(r"\\wsl$\Ubuntu-22.04")));
        assert!(is_wsl_unc_path(Path::new(
            r"\\WSL.LOCALHOST\Ubuntu-24.04\home"
        )));
        assert!(!is_wsl_unc_path(Path::new(r"\\server\share")));
        assert!(!is_wsl_unc_path(Path::new(r"\\wsl$")));
        assert!(!is_wsl_unc_path(Path::new(r"C:\wsl$\Ubuntu")));
    }

    #[test]
    fn optional_nav_items_follow_os_build_and_registered_wsl() {
        // Windows 10 22H2 without WSL: only the base This PC / Network / quick
        // links remain, no Home/Gallery/Linux placeholders.
        let win10 = optional_nav_visibility(19045, &[]);
        assert!(!win10.home);
        assert!(!win10.gallery);
        assert!(!win10.linux);

        // Early Windows 11 21H2 has Home but not Gallery; WSL shown only when
        // a distribution is actually registered.
        let win11_21h2 = optional_nav_visibility(22000, &[]);
        assert!(win11_21h2.home);
        assert!(!win11_21h2.gallery);
        assert!(!win11_21h2.linux);

        let win11_with_wsl = optional_nav_visibility(26300, &["Ubuntu".to_string()]);
        assert!(win11_with_wsl.home);
        assert!(win11_with_wsl.gallery);
        assert!(win11_with_wsl.linux);

        // Windows 10 with WSL still exposes the Linux namespace (native
        // Explorer behavior) while keeping Win10's quick-access layout.
        let win10_with_wsl = optional_nav_visibility(19045, &["Ubuntu-22.04".to_string()]);
        assert!(!win10_with_wsl.home);
        assert!(!win10_with_wsl.gallery);
        assert!(win10_with_wsl.linux);
    }

    #[test]
    fn icon_font_falls_back_to_mdl2_when_fluent_is_absent() {
        let root =
            std::env::temp_dir().join(format!("winshell-files-icon-font-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(select_icon_font_for_fonts_dir(&root), "Segoe MDL2 Assets");
        std::fs::write(root.join("SegoeIcons.ttf"), b"fixture").unwrap();
        assert_eq!(select_icon_font_for_fonts_dir(&root), "Segoe Fluent Icons");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn non_directory_path_args_are_delegated_not_dropped() {
        let dir = std::env::temp_dir();
        let dir_text = dir.display().to_string();
        let args = vec![
            "win-files.exe".to_string(),
            "--path".to_string(),
            dir_text,
            "--path".to_string(),
            "https://example.com/".to_string(),
            "--path".to_string(),
            "shell:AppsFolder".to_string(),
        ];
        let (dirs, external) = partition_initial_targets(&args);
        assert_eq!(dirs, vec![dir]);
        assert_eq!(
            external,
            vec![
                "https://example.com/".to_string(),
                "shell:AppsFolder".to_string()
            ]
        );
    }

    #[test]
    fn drive_capacity_uses_three_significant_digits_truncated() {
        const GB: u64 = 1024 * 1024 * 1024;
        assert_eq!(FileExplorerApp::format_capacity_short(298 * GB), "298 GB");
        // 44.29 GB truncates to 44.2 GB like Explorer's drive tiles.
        assert_eq!(
            FileExplorerApp::format_capacity_short(47_556_000_000),
            "44.2 GB"
        );
        // 512.71 GB / 919.16 GB / 931.51 GB keep only the integer part.
        assert_eq!(
            FileExplorerApp::format_capacity_short(550_460_000_000),
            "512 GB"
        );
        assert_eq!(
            FileExplorerApp::format_capacity_short(9_870_000_000),
            "9.19 GB"
        );
        assert_eq!(
            FileExplorerApp::format_capacity_short(512 * 1024 * 1024),
            "512 MB"
        );
        assert_eq!(FileExplorerApp::format_capacity_short(512), "512 字节");
    }

    #[test]
    fn delete_prompts_follow_shift_and_location() {
        use std::path::PathBuf;
        let paths = vec![PathBuf::from(r"C:\Users\example\Documents\a.txt")];

        // Plain Delete in a normal folder recycles; Shift forces permanent.
        assert!(matches!(
            delete_prompt_for(paths.clone(), false, None),
            Some(DeletePrompt::Recycle(_))
        ));
        assert!(matches!(
            delete_prompt_for(paths.clone(), true, None),
            Some(DeletePrompt::PermanentFiles(_))
        ));
        // Anything deleted inside the Recycle Bin is already permanent.
        assert!(matches!(
            delete_prompt_for(paths.clone(), false, Some(SpecialView::RecycleBin)),
            Some(DeletePrompt::PermanentRecycle(_))
        ));
        // Unsupported special pages and empty selections do nothing.
        assert_eq!(
            delete_prompt_for(paths, false, Some(SpecialView::ThisPc)),
            None
        );
        assert_eq!(delete_prompt_for(Vec::new(), true, None), None);
    }

    #[test]
    fn hit_test_excludes_blank_right_strip_for_details_marquee() {
        let details = ListHitTest {
            layout: ListHitLayout::Details,
            bounds_x: 100.0,
            bounds_y: 50.0,
            bounds_w: 800.0,
            bounds_h: 600.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            count: 5,
            row_height: 28.0,
            grid_cell_w: 0.0,
            grid_cell_h: 0.0,
            grid_cols: 1,
            list_col_width: 0.0,
            list_rows_per_col: 1,
            list_pad: 0.0,
            // 16px row padding + 400px of columns.
            details_width: 416.0,
        };
        // Over a row's columns: hit.
        assert_eq!(details.hit(200.0, 60.0), Some(0));
        assert_eq!(details.hit(100.0 + 416.0, 50.0 + 2.0 * 28.0 + 5.0), Some(2));
        // Blank area to the right of the last column belongs to the marquee.
        assert_eq!(details.hit(600.0, 60.0), None);
        assert_eq!(details.hit(100.0 + 416.0 + 0.5, 60.0), None);
        // Blank space below the last entry also belongs to the marquee.
        assert_eq!(details.hit(200.0, 50.0 + 5.0 * 28.0), None);
    }

    #[test]
    fn hit_test_reports_blank_gaps_in_grid_and_list_views() {
        let mut grid = ListHitTest {
            layout: ListHitLayout::Grid,
            bounds_x: 0.0,
            bounds_y: 0.0,
            bounds_w: 800.0,
            bounds_h: 600.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            count: 4,
            row_height: 0.0,
            grid_cell_w: 100.0,
            grid_cell_h: 100.0,
            grid_cols: 3,
            list_col_width: 0.0,
            list_rows_per_col: 1,
            list_pad: 0.0,
            details_width: 0.0,
        };
        assert_eq!(grid.hit(21.0, 21.0), Some(0));
        assert_eq!(grid.hit(16.0 + 2.0 * 106.0 + 5.0, 21.0), Some(2));
        // Gap between cells and the right edge beyond the last column.
        assert_eq!(grid.hit(16.0 + 102.0, 21.0), None);
        assert_eq!(grid.hit(16.0 + 3.0 * 106.0, 21.0), None);
        // Row 1 / col 0 exists; an empty trailing cell does not.
        assert_eq!(grid.hit(21.0, 16.0 + 106.0 + 5.0), Some(3));
        assert_eq!(grid.hit(16.0 + 106.0 + 5.0, 16.0 + 106.0 + 5.0), None);

        grid.layout = ListHitLayout::List;
        grid.count = 5;
        grid.row_height = 24.0;
        grid.list_col_width = 230.0;
        grid.list_rows_per_col = 3;
        grid.list_pad = 6.0;
        grid.bounds_x = 10.0;
        grid.bounds_y = 20.0;
        assert_eq!(grid.hit(26.0, 36.0), Some(0));
        assert_eq!(grid.hit(26.0, 20.0 + 6.0 + 2.0 * 24.0 + 5.0), Some(2));
        assert_eq!(grid.hit(10.0 + 6.0 + 230.0 + 5.0, 36.0), Some(3));
        assert_eq!(
            grid.hit(10.0 + 6.0 + 230.0 + 5.0, 20.0 + 6.0 + 24.0 + 5.0),
            Some(4)
        );
        // Row 2 of column 1 is past the final entry.
        assert_eq!(grid.hit(10.0 + 6.0 + 230.0 + 5.0, 79.0), None);
        // Column 2 has no entries.
        assert_eq!(grid.hit(10.0 + 6.0 + 2.0 * 230.0 + 5.0, 36.0), None);
    }

    #[test]
    fn default_right_click_routes_to_real_shell_menus() {
        use std::path::PathBuf;

        let folder = PathBuf::from(r"C:\Users\example\Documents");
        let selected = vec![
            PathBuf::from(r"C:\Users\example\Documents\a.txt"),
            PathBuf::from(r"C:\Users\example\Documents\b.txt"),
        ];

        assert_eq!(
            native_context_menu_request_for(ContextMenuKind::Item, None, &selected, &folder,),
            Some(NativeContextMenuRequest::Items(selected.clone()))
        );
        assert_eq!(
            native_context_menu_request_for(ContextMenuKind::Empty, None, &[], &folder,),
            Some(NativeContextMenuRequest::FolderBackground(folder.clone()))
        );
        // Header and Recycle Bin / This PC special views keep their in-app
        // menus (Recycle Bin entries are $I/$R metadata, not normal items).
        assert_eq!(
            native_context_menu_request_for(ContextMenuKind::Header, None, &selected, &folder),
            None
        );
        assert_eq!(
            native_context_menu_request_for(
                ContextMenuKind::Item,
                Some(SpecialView::RecycleBin),
                &selected,
                &folder,
            ),
            None
        );
        assert_eq!(
            native_context_menu_request_for(
                ContextMenuKind::Empty,
                Some(SpecialView::RecycleBin),
                &[],
                &folder,
            ),
            None
        );
        assert_eq!(
            native_context_menu_request_for(ContextMenuKind::Item, None, &[], &folder,),
            None
        );
    }
}
