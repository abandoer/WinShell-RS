#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Rust Start menu (P3 step 1 skeleton).
//!
//! Layout baseline: Windows 11 26H2 Start — 858×890 rounded panel with a
//! sticky rounded search field, eight-column pinned grid, inline "全部" app
//! list (category / grid / list views), and a fixed account/phone/settings/
//! power footer. Material: Desktop Acrylic (`BackdropMode::Acrylic` → GPUI
//! `Blurred`) when the session supports translucency, automatic solid fallback
//! via `winui-core`.
//!
//! Windows 11 26H2 scope: real Start Menu shortcut discovery and pin
//! layout persistence (v3 `start-pinned.txt`), default pins without filler,
//! case-insensitive search with Enter-to-launch and a two-column results page
//! (best match + settings suggestions / detail card), inline "全部" apps with
//! category, grid and list views persisted to `start-view.txt`, pinned-tile
//! context menu with real reorder/unpin/manage/properties/network-drive and
//! folder shortcuts, Win32 `.lnk` / UWP-MSIX launching through `win-sysinfo`,
//! account/power flyouts with the real Windows account picture and email,
//! Win-key activation, tray hosting, and Windows-style dismiss-on-focus-loss
//! / Esc closing (`--stay-open` disables both for tests). Real power actions
//! remain in `power.rs`.

mod cache;
mod library;
mod power;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use library::{
    AppFolder, StartApp, add_app_to_folder, create_folder_for_app, current_account_email,
    current_user_name, folder_id_from_token, folder_member_apps, folder_pin_token,
    folders_store_path, group_apps_by_category, group_apps_by_initial, is_pinned,
    load_folders_from, load_or_migrate_pinned, pinned_store_path, rank_search_matches,
    reorder_visible_pins, save_folders_to, save_pinned_to, scan_installed_apps, toggle_pin,
};
use win_sysinfo::desktop_style::resolve_shortcut_target;
use winui_core::{
    BackdropMode, ShellPalette, ShellTheme, SurfaceMode, svg_icon, themed_hex, themed_rgb,
    themed_rgba, truncate_chars,
};

const IC_SEARCH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>"#;
const IC_POWER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/></svg>"#;
const IC_CHEVRON_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"#;
const IC_CHEVRON_LEFT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></svg>"#;
const IC_MOON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/></svg>"#;
const IC_SHUTDOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/></svg>"#;
const IC_RESTART: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>"#;
const IC_LOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>"#;

const IC_PHONE_LINK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="3" width="12" height="18" rx="2"/><path d="M10 18h4"/></svg>"#;
const IC_SETTINGS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06-2.83 2.83-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1.03 1.56V21h-4v-.08a1.7 1.7 0 0 0-1.03-1.56 1.7 1.7 0 0 0-1.87.34l-.06.06-2.83-2.83.06-.06A1.7 1.7 0 0 0 4.6 15a1.7 1.7 0 0 0-1.56-1.03H3v-4h.04A1.7 1.7 0 0 0 4.6 8.94a1.7 1.7 0 0 0-.34-1.87L4.2 7l2.83-2.83.06.06a1.7 1.7 0 0 0 1.87.34A1.7 1.7 0 0 0 9.99 3V3h4v.04a1.7 1.7 0 0 0 1.03 1.56 1.7 1.7 0 0 0 1.87-.34l.06-.06L19.78 7l-.06.06a1.7 1.7 0 0 0-.34 1.87A1.7 1.7 0 0 0 20.94 10H21v4h-.08A1.7 1.7 0 0 0 19.4 15Z"/></svg>"#;
const IC_CHEVRON_DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#;
const IC_ARROW_LEFT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M19 12H5"/><path d="m11 18-6-6 6-6"/></svg>"#;
const IC_ARROW_RIGHT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="m13 6 6 6-6 6"/></svg>"#;
const IC_PIN_OFF: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m3 3 18 18"/><path d="M9 3h6l-1 6 3 3v2H9"/><path d="M10 14v7"/></svg>"#;
const IC_FOLDER_PLUS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><path d="M12 11v5"/><path d="M9.5 13.5h5"/></svg>"#;

/// Windows 11 26H2 Start panel logical size, measured on the native
/// SearchHost "搜索" window at 1920×1080 / 100% DPI: 858×890, centred and
/// flush with the 48-DIP taskbar.
const PIN_COLUMNS: usize = 8;
/// Manual pins may grow the pinned grid; the native 26H2 grid scrolls inside
/// the same content area as the inline all-apps list.
const PIN_LIMIT: usize = 60;
const START_WIDTH: f32 = 858.0;
const START_HEIGHT: f32 = 890.0;
const START_RADIUS: f32 = 16.0;
const START_FOOTER_HEIGHT: f32 = 60.0;
const PIN_SCROLL_EDGE: f32 = 64.0;
/// Native 26H2 account flyout extends 70 logical pixels past the Start panel's
/// left edge. The window temporarily grows left by this gutter while the
/// account flyout is open, then shrinks back.
const ACCOUNT_FLYOUT_OVERFLOW: f32 = 70.0;
const AVATAR_COLORS: [u32; 6] = [0x4f8cff, 0x7a5cff, 0x2fa37a, 0xd9822b, 0xc94f7c, 0x3b9aa8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AllAppsView {
    Categories,
    Grid,
    List,
}

impl AllAppsView {
    fn label(self) -> &'static str {
        match self {
            Self::Categories => win_locale::t("类别", "Categories"),
            Self::Grid => win_locale::t("网格", "Grid"),
            Self::List => win_locale::t("列表", "List"),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_lowercase().as_str() {
            "category" | "categories" | "类别" => Some(Self::Categories),
            "grid" | "网格" => Some(Self::Grid),
            "list" | "列表" => Some(Self::List),
            _ => None,
        }
    }

    fn store_value(self) -> &'static str {
        match self {
            Self::Categories => "categories",
            Self::Grid => "grid",
            Self::List => "list",
        }
    }
}

fn start_view_store_path() -> PathBuf {
    if let Ok(path) = std::env::var("WIN_SHELL_START_VIEW_FILE") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("win-shell-rs")
        .join("start-view.txt")
}

fn load_all_apps_view() -> AllAppsView {
    if let Ok(value) = std::env::var("WIN_SHELL_START_VIEW")
        && let Some(view) = AllAppsView::parse(&value)
    {
        return view;
    }
    std::fs::read_to_string(start_view_store_path())
        .ok()
        .and_then(|text| AllAppsView::parse(text.lines().next().unwrap_or("")))
        .unwrap_or(AllAppsView::Grid)
}

fn save_all_apps_view(view: AllAppsView) {
    let path = start_view_store_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format!("{}\n", view.store_value()));
}

/// Real WinShell Settings pages surfaced as Start search suggestions. Every row
/// opens the existing built-in settings app at `page`; nothing here is a
/// decorative or dead result.
const SETTINGS_SUGGESTIONS: [(&str, &str, &str); 12] = [
    ("显示", "屏幕、亮度、夜间模式、分辨率", "display"),
    ("声音", "音量、输出设备、输入设备、声音", "sound"),
    (
        "蓝牙和其他设备",
        "蓝牙、配对、鼠标、键盘、设备",
        "bluetooth",
    ),
    (
        "网络和 Internet",
        "Wi-Fi、无线网络、拨号、VPN、代理",
        "network",
    ),
    ("个性化", "背景、颜色、主题、锁屏", "personalization"),
    ("应用", "安装的应用、卸载、默认应用、启动应用", "apps"),
    ("账户", "你的信息、电子邮件、登录选项、账户", "account"),
    (
        "时间和语言",
        "日期和时间、时间同步、语言、区域",
        "timelanguage",
    ),
    (
        "辅助功能",
        "放大镜、讲述人、屏幕键盘、视觉效果",
        "accessibility",
    ),
    (
        "隐私和安全性",
        "Windows 安全中心、位置、相机、麦克风",
        "privacy",
    ),
    ("Windows 更新", "检查更新、暂停更新、更新历史", "update"),
    (
        "任务栏",
        "任务栏行为、对齐、自动隐藏、合并按钮、系统托盘",
        "taskbar",
    ),
];

fn matching_settings(query: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    SETTINGS_SUGGESTIONS
        .iter()
        .filter(|(title, description, page)| {
            title.to_lowercase().contains(&needle)
                || description.to_lowercase().contains(&needle)
                || win_locale::tr(title).to_lowercase().contains(&needle)
                || win_locale::tr(description).to_lowercase().contains(&needle)
                || page.to_lowercase().contains(&needle)
                || (needle == "wifi" && page == &"network")
        })
        .copied()
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Popup {
    None,
    Account,
    Power,
}

#[derive(Default)]
struct StartOptions {
    /// Command-line view override for screenshots/tests (`--all-apps` keeps
    /// the historical list view).
    initial_view: Option<AllAppsView>,
    initial_query: String,
    /// Disable the Windows-style "dismiss when focus is lost" behaviour.
    stay_open: bool,
    /// Tray-resident mode: Win key toggles the window, blur/Esc hide it, tray menu exits.
    tray_mode: bool,
    /// With `tray_mode`: hide the window right after launch (logon style).
    start_hidden: bool,
    /// With `tray_mode`: keep the hidden IPC message window and Win-key hook
    /// but do not register a standalone notification-area icon. `win-shell-host`
    /// launches Start with this flag because the host owns the taskbar/tray.
    no_tray_icon: bool,
    /// Open on the search page (taskbar Search button launch).
    start_search: bool,
    /// Taskbar monitor geometry `(left, top, right, bottom, scale)` supplied by
    /// win-shell-host so the Start window opens above that taskbar instead of
    /// centred on the primary monitor. `None` keeps the legacy centred open.
    monitor: Option<(i32, i32, i32, i32, f32)>,
    /// Logical panel height for the target monitor; 890 DIPs normally and
    /// clamped to the available work area on short/heavily scaled displays.
    panel_height: f32,
}

#[derive(Clone, Debug)]
enum PinnedEntry {
    App(StartApp),
    Folder(AppFolder),
}

#[derive(Clone, Debug)]
struct PinContextMenu {
    app: StartApp,
    position: Point<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PinDragState {
    source: usize,
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    active: bool,
    target: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct IconKey {
    path: PathBuf,
    size: u32,
}

struct IconLoaderState {
    results: HashMap<IconKey, Option<Arc<Vec<u8>>>>,
    pending: VecDeque<IconKey>,
    queued: HashSet<IconKey>,
    version: u64,
    shutdown: bool,
}

/// Background Shell icon extraction queue. Rendering never touches the Shell
/// synchronously: cache misses enqueue work and show the fallback tile until
/// the worker publishes PNG bytes and wakes the GPUI loop.
#[derive(Clone)]
struct IconLoader {
    state: Arc<(Mutex<IconLoaderState>, Condvar)>,
}

impl IconLoader {
    fn new() -> Self {
        let loader = Self {
            state: Arc::new((
                Mutex::new(IconLoaderState {
                    results: HashMap::new(),
                    pending: VecDeque::new(),
                    queued: HashSet::new(),
                    version: 0,
                    shutdown: false,
                }),
                Condvar::new(),
            )),
        };
        let worker_state = loader.state.clone();
        let _ = std::thread::Builder::new()
            .name("win-start-icons".to_string())
            .spawn(move || icon_worker(worker_state));
        loader
    }

    fn request(&self, key: IconKey) {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        if state.shutdown || state.results.contains_key(&key) || state.queued.contains(&key) {
            return;
        }
        state.queued.insert(key.clone());
        state.pending.push_back(key);
        cv.notify_one();
    }

    /// Demand request from the current frame (search result icon, avatar):
    /// jump ahead of the background preload queue so a freshly opened search
    /// page never sits on fallback glyphs while hundreds of tiles warm up.
    fn request_urgent(&self, key: IconKey) {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        if state.shutdown || state.results.contains_key(&key) || state.queued.contains(&key) {
            return;
        }
        state.queued.insert(key.clone());
        state.pending.push_front(key);
        cv.notify_one();
    }

    /// `None` = still pending, `Some(None)` = extraction failed, `Some(Some(bytes))` = ready.
    fn result(&self, key: &IconKey) -> Option<Option<Arc<Vec<u8>>>> {
        let (lock, _) = &*self.state;
        let state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        state.results.get(key).cloned()
    }

    fn version(&self) -> u64 {
        let (lock, _) = &*self.state;
        let state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        state.version
    }
}

impl Drop for IconLoader {
    fn drop(&mut self) {
        let (lock, cv) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        state.shutdown = true;
        cv.notify_all();
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn is_file_explorer_shortcut(path: &Path, label: &str) -> bool {
    let label = label.trim();
    if label.eq_ignore_ascii_case("file explorer")
        || label == "文件资源管理器"
        || label == win_locale::tr("文件资源管理器")
    {
        return true;
    }
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    if stem.eq_ignore_ascii_case("file explorer")
        || stem == "文件资源管理器"
        || stem == win_locale::tr("文件资源管理器")
    {
        return true;
    }
    resolve_shortcut_target(path)
        .and_then(|target| target.file_name().map(|name| name.to_ascii_lowercase()))
        .and_then(|name| name.to_str().map(str::to_owned))
        .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
}

fn spawn_win_files_window() -> Result<(), String> {
    let current =
        std::env::current_exe().map_err(|err| win_locale::tr_format!("无法定位当前程序：{err}"))?;
    std::process::Command::new(current)
        .arg("files")
        .arg("--this-pc")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|err| err.to_string())
}

fn load_icon_png_bytes(key: &IconKey) -> Option<Vec<u8>> {
    let text = key.path.to_string_lossy();
    if let Some(rest) = text.strip_prefix("uwp|") {
        let (id, _) = rest.split_once('|')?;
        let cache_key = cache::icon_cache_key(&key.path, key.size, &key.path);
        if let Some(cached) = cache::load_icon_cache(&cache_key) {
            return Some(cached);
        }
        let bytes = win_fs::extract_apps_folder_icon_png(id, key.size)
            .or_else(|_| win_fs::extract_apps_folder_icon_png(id, 32))
            .ok()?;
        cache::store_icon_cache(&cache_key, &bytes);
        return Some(bytes);
    }
    // Account pictures are plain cached JPEG/PNG files, not PE/ICO resources.
    if key.path.extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
            || ext.eq_ignore_ascii_case("png")
    }) {
        return std::fs::read(&key.path).ok();
    }
    let target = resolve_shortcut_target(&key.path);
    let source = target.clone().unwrap_or_else(|| key.path.clone());
    let cache_key = cache::icon_cache_key(&key.path, key.size, &source);
    if let Some(cached) = cache::load_icon_cache(&cache_key) {
        return Some(cached);
    }
    // Match Explorer: a .lnk owns the display icon (IconLocation or target
    // fallback). Extracting the resolved target first breaks script-launcher
    // shortcuts whose target (.vbs/.bat) has a generic icon.
    let bytes = win_fs::extract_icon_png(&key.path, false, key.size)
        .or_else(|_| match target.as_deref() {
            Some(target) if target != key.path.as_path() => {
                win_fs::extract_icon_png(target, false, key.size)
            }
            _ => Err(2),
        })
        .ok()?;
    cache::store_icon_cache(&cache_key, &bytes);
    Some(bytes)
}

fn icon_worker(state: Arc<(Mutex<IconLoaderState>, Condvar)>) {
    loop {
        let key = {
            let (lock, cv) = &*state;
            let mut guard = lock.lock().unwrap_or_else(|poison| poison.into_inner());
            loop {
                if guard.shutdown {
                    return;
                }
                if let Some(key) = guard.pending.pop_front() {
                    guard.queued.remove(&key);
                    break key;
                }
                guard = cv.wait(guard).unwrap_or_else(|poison| poison.into_inner());
            }
        };
        let bytes = load_icon_png_bytes(&key).map(Arc::new);
        let (lock, _) = &*state;
        let mut guard = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.results.insert(key, bytes);
        guard.version = guard.version.wrapping_add(1);
    }
}

struct StartMenuApp {
    focus_handle: FocusHandle,
    search: Entity<InputState>,
    _search_sub: Subscription,
    palette: ShellPalette,
    all_apps: Vec<StartApp>,
    pins: Vec<PathBuf>,
    folders: Vec<AppFolder>,
    /// Folder currently opened from a pinned folder tile.
    open_folder: Option<String>,
    icon_loader: IconLoader,
    icon_images: RefCell<HashMap<IconKey, Option<Arc<Image>>>>,
    icon_version_seen: Cell<u64>,
    query: String,
    /// Search page requested explicitly (taskbar Search button / `--search`),
    /// so the page stays visible even while the query box is still empty.
    search_mode: bool,
    /// Inline "全部" view mode (native 26H2 categories / grid / list selector).
    all_view: AllAppsView,
    view_menu_open: bool,
    /// Category card drilled into; `None` shows the category cards.
    category_filter: Option<&'static str>,
    /// "选项" toggle in the search details card.
    search_options_open: bool,
    /// Real WSearch state: stopped/disabled shows the native
    /// “搜索索引已关闭。 重新打开索引” status bar on the search page.
    search_index_off: bool,
    popup: Popup,
    /// Physical pixels added to the left of the window while the account
    /// flyout overflows the Start panel; 0 when collapsed.
    account_gutter_px: i32,
    panel_height: f32,
    user_name: String,
    account_email: Option<String>,
    account_picture_small: Option<PathBuf>,
    account_picture_large: Option<PathBuf>,
    pin_menu: Option<PinContextMenu>,
    pin_drag: Option<PinDragState>,
    suppress_pin_click_until: Option<Instant>,
    pin_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    home_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
    selected_index: Option<usize>,
    _key_interceptor_sub: Subscription,
    pin_autoscroll_running: bool,
    close_on_blur: bool,
    stay_open: bool,
    tray_mode: bool,
    was_active: bool,
    _activation_sub: Option<Subscription>,
}

impl StartMenuApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        palette: ShellPalette,
        options: StartOptions,
    ) -> Self {
        if options.start_hidden {
            // Logon prewarm: get the fresh window off-screen before GPUI paints
            // its first frame so rendering/warming never flashes on the desktop.
            win_sysinfo::shell_host::move_process_window_offscreen_for_warmup();
        }
        let cached_apps = cache::load_app_list_cache();
        let needs_background_rescan = cached_apps.is_some();
        let all_apps = cached_apps.unwrap_or_else(|| {
            let apps = scan_installed_apps();
            cache::save_app_list_cache(&apps);
            apps
        });
        let store = pinned_store_path();
        let mut pins = load_or_migrate_pinned(&store, &all_apps, PIN_LIMIT);
        let folders = load_folders_from(&folders_store_path());
        let before_prune = pins.len();
        pins.retain(|path| {
            folder_id_from_token(path)
                .map(|id| folders.iter().any(|folder| folder.id == id))
                .unwrap_or(true)
        });
        if pins.len() != before_prune {
            let _ = save_pinned_to(&store, &pins);
        }
        let all_view = options.initial_view.unwrap_or_else(load_all_apps_view);
        let panel_height = if options.panel_height.is_finite() && options.panel_height > 100.0 {
            options.panel_height
        } else {
            START_HEIGHT
        };
        let search_index_off = win_sysinfo::search_index_disabled();

        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(win_locale::t(
                "搜索应用、设置和文档",
                "Search apps, settings, and documents",
            ))
        });
        let initial_query = options.initial_query.trim().to_string();
        if !initial_query.is_empty() {
            search.update(cx, |input, cx| {
                input.set_value(initial_query.clone(), window, cx);
            });
        }
        let _search_sub =
            cx.subscribe(&search, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.query = input.read(cx).value().to_string();
                    this.popup = Popup::None;
                    this.view_menu_open = false;
                    this.search_options_open = false;
                    this.selected_index = None;
                    this.list_scroll.set_offset(Point {
                        x: px(0.),
                        y: px(0.),
                    });
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.launch_selected_match(cx);
                }
                _ => {}
            });

        let focus_handle = cx.focus_handle();
        let input_handle = search.read(cx).focus_handle(cx);
        window.focus(&input_handle, cx);

        // gpui-component's text input binds Home/End before element-level key
        // listeners run, so intercept them at the app level while a Start
        // list with selectable rows is showing. Down/Up stay on the root's
        // capture_key_down listener.
        let weak_self = cx.entity().downgrade();
        let _key_interceptor_sub = cx.intercept_keystrokes(move |event, _window, cx| {
            let key = event.keystroke.key.as_str();
            if key != "home" && key != "end" {
                return;
            }
            let handled = weak_self
                .update(cx, |this, cx| {
                    if this.popup != Popup::None
                        || this.pin_menu.is_some()
                        || this.selection_len() == 0
                    {
                        return false;
                    }
                    this.set_selection_edge(key == "end", cx);
                    true
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });

        let mut app = Self {
            focus_handle,
            search,
            _search_sub,
            palette,
            all_apps,
            pins,
            folders,
            open_folder: None,
            icon_loader: IconLoader::new(),
            icon_images: RefCell::new(HashMap::new()),
            icon_version_seen: Cell::new(0),
            query: initial_query,
            search_mode: options.start_search,
            all_view,
            view_menu_open: false,
            category_filter: None,
            search_options_open: false,
            search_index_off,
            popup: Popup::None,
            account_gutter_px: 0,
            panel_height,
            user_name: current_user_name(),
            account_email: current_account_email(),
            account_picture_small: win_sysinfo::current_account_picture(48),
            account_picture_large: win_sysinfo::current_account_picture(192),
            pin_menu: None,
            pin_drag: None,
            suppress_pin_click_until: None,
            pin_bounds: Rc::new(RefCell::new(HashMap::new())),
            home_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            selected_index: None,
            _key_interceptor_sub,
            pin_autoscroll_running: false,
            close_on_blur: !options.stay_open && !options.tray_mode,
            stay_open: options.stay_open,
            tray_mode: options.tray_mode,
            // A window created hidden reports active from GPUI's point of view;
            // treat it as inactive so the first Win-key reveal is not dismissed
            // by the blur handler before activation settles.
            was_active: window.is_window_active() && !options.start_hidden,
            _activation_sub: None,
        };
        if app.close_on_blur || app.tray_mode {
            let sub = cx.observe_window_activation(window, |this, window, _cx| {
                let active = window.is_window_active();
                if this.was_active && !active {
                    if this.tray_mode {
                        // Ignore transient deactivation while the shell host is
                        // revealing the window; hidden instead of exiting.
                        if win_sysinfo::shell_host::ms_since_last_toggle() >= 500 {
                            win_sysinfo::shell_host::hide_process_window();
                        }
                    } else {
                        // Windows 11 Start dismisses when focus moves elsewhere.
                        window.remove_window();
                    }
                }
                this.was_active = active;
            });
            app._activation_sub = Some(sub);
        }
        // Capture the loader version *before* enqueueing preloads: a fast worker
        // can publish (and bump the version) before this task's first poll, and
        // starting from the post-bump value would drop that wake-up, leaving
        // already-loaded tiles/avatar stuck on fallback glyphs until a click.
        let initial_icon_version = app.icon_loader.version();
        app.preload_icons();
        // Re-render when the background icon worker publishes new PNG/JPEG bytes.
        let loader_wake = app.icon_loader.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let mut seen = initial_icon_version;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let current = loader_wake.version();
                if current == seen {
                    continue;
                }
                seen = current;
                let alive = weak.update_in(cx, |this, _window, cx| {
                    if this.icon_version_seen.get() != current {
                        this.icon_version_seen.set(current);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Poll taskbar Start/Search presentation requests (WM_APP + 2 / + 3).
        // 80 ms keeps the click-to-page latency well below human perception
        // while costing a single atomic swap per tick.
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let mode = win_sysinfo::shell_host::take_start_show_mode();
                if mode == win_sysinfo::shell_host::START_SHOW_NONE {
                    continue;
                }
                let alive = weak.update_in(cx, |this, window, cx| {
                    this.popup = Popup::None;
                    this.collapse_account_overflow();
                    this.pin_menu = None;
                    this.view_menu_open = false;
                    this.category_filter = None;
                    this.open_folder = None;
                    this.search_options_open = false;
                    this.selected_index = None;
                    this.search_index_off = win_sysinfo::search_index_disabled();
                    this.list_scroll.set_offset(Point {
                        x: px(0.),
                        y: px(0.),
                    });
                    this.search_mode = mode == win_sysinfo::shell_host::START_SHOW_SEARCH;
                    this.query.clear();
                    let input = this.search.clone();
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                    let handle = input.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        // Re-scan the Start Menu directories/shell:AppsFolder off the UI thread
        // when this launch hydrated from the disk app-list cache. The cached
        // list gives an instant first frame; newly installed/removed apps are
        // folded in as soon as the fresh scan completes.
        if needs_background_rescan {
            cx.spawn_in(window, async move |weak, cx| {
                let fresh = cx
                    .background_executor()
                    .spawn(async {
                        let apps = scan_installed_apps();
                        cache::save_app_list_cache(&apps);
                        apps
                    })
                    .await;
                let _ = weak.update_in(cx, |this, _window, cx| {
                    if this.all_apps != fresh {
                        this.all_apps = fresh;
                        this.preload_icons();
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        // Logon prewarm: the window was moved off-screen above; let GPUI draw
        // one complete frame, then on the following frame restore it to its
        // taskbar-aligned position and hide synchronously. Subsequent taskbar
        // or Win-key reveals composite the warmed frame immediately.
        if options.start_hidden {
            let monitor = options.monitor;
            let dock = win_sysinfo::desktop_style::taskbar_dock_edge();
            window.on_next_frame(move |window, _cx| {
                window.on_next_frame(move |_window, _cx| {
                    win_sysinfo::shell_host::finish_hidden_start_warmup(monitor, dock);
                });
            });
        }
        app
    }

    fn is_pinned(&self, path: &Path) -> bool {
        is_pinned(&self.pins, path)
            || self
                .folders
                .iter()
                .any(|folder| folder.apps.iter().any(|app| app == path))
    }

    /// Temporarily widens the live Start window to the left by 70 logical
    /// pixels so the account flyout can extend past the panel like native
    /// 26H2. Returns false when there is not enough room (panel at monitor
    /// left edge) or the native window cannot be measured.
    fn expand_account_overflow(&mut self, cx: &mut Context<Self>) -> bool {
        if self.account_gutter_px > 0 {
            return true;
        }
        let hwnd = win_sysinfo::shell_host::find_process_window();
        let Some(rect) = win_sysinfo::shell_windows::own_window_rect(hwnd) else {
            return false;
        };
        let Some(metrics) = win_sysinfo::shell_windows::own_window_metrics(hwnd) else {
            return false;
        };
        let scale = (metrics.client_w as f32 / START_WIDTH).clamp(0.5, 4.0);
        let extra = (ACCOUNT_FLYOUT_OVERFLOW * scale).round() as i32;
        let client_left = rect.left + metrics.left_offset;
        let client_top = rect.top + metrics.top_offset;
        let monitor = win_sysinfo::shell_windows::enumerate_monitors()
            .into_iter()
            .find(|monitor| {
                client_left >= monitor.rect.left
                    && client_left < monitor.rect.right
                    && client_top >= monitor.rect.top
                    && client_top < monitor.rect.bottom
            });
        let Some(monitor) = monitor else {
            return false;
        };
        if client_left - extra < monitor.rect.left {
            return false;
        }
        let new_width = (rect.right - rect.left) + extra;
        let target_top = rect.top;
        let target_height = rect.bottom - rect.top;
        let target_left = rect.left - extra;
        // Set the layout offset immediately so the next frame already puts
        // the panel on the right. Applying the native resize synchronously
        // inside a GPUI click listener makes WM_SIZE's resize callback
        // re-enter the still-borrowed App, so the viewport stays 858 wide and
        // the extra 70 px gutter is left unpainted. Defer the OS resize to the
        // foreground executor after the listener returns; WM_SIZE then updates
        // the viewport to 928 and the full gutter paints with the theme.
        self.account_gutter_px = extra;
        eprintln!("win-start: account flyout overflow expand pending px={extra}");
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(8))
                .await;
            let still_expanded = this
                .update(cx, |this, _| this.account_gutter_px == extra)
                .unwrap_or(false);
            if !still_expanded {
                return;
            }
            match win_sysinfo::shell_windows::set_own_window_outer_rect(
                hwnd,
                target_left,
                target_top,
                new_width,
                target_height,
            ) {
                Ok(()) => eprintln!("win-start: account flyout overflow expanded px={extra}"),
                Err(code) => {
                    eprintln!("win-start: account flyout overflow expand failed error={code}");
                    let _ = this.update(cx, |this, cx| {
                        this.account_gutter_px = 0;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        true
    }

    /// Restores the Start window to the native 858-wide panel after the
    /// account flyout closes. Safe to call repeatedly.
    fn collapse_account_overflow(&mut self) {
        let extra = self.account_gutter_px;
        if extra <= 0 {
            return;
        }
        self.account_gutter_px = 0;
        let hwnd = win_sysinfo::shell_host::find_process_window();
        if let Some(rect) = win_sysinfo::shell_windows::own_window_rect(hwnd) {
            let new_width = (rect.right - rect.left) - extra;
            if new_width > 0 {
                let _ = win_sysinfo::shell_windows::set_own_window_outer_rect(
                    hwnd,
                    rect.left + extra,
                    rect.top,
                    new_width,
                    rect.bottom - rect.top,
                );
                eprintln!("win-start: account flyout overflow collapsed px={extra}");
            }
        }
    }

    fn move_pinned(&mut self, path: &Path, delta: isize, cx: &mut Context<Self>) {
        let visible: Vec<PathBuf> = self.pinned_pin_tokens();
        let Some(index) = visible.iter().position(|candidate| candidate == path) else {
            return;
        };
        let Some(target) = index.checked_add_signed(delta) else {
            return;
        };
        if target < visible.len() {
            self.reorder_pins(index, target, cx);
            self.pin_menu = None;
            cx.notify();
        }
    }

    fn show_app_properties(&mut self, app: &StartApp, cx: &mut Context<Self>) {
        self.pin_menu = None;
        self.popup = Popup::None;
        if app.package_id().is_some() {
            self.open_settings_page("apps", cx);
            return;
        }
        let path = resolve_shortcut_target(&app.path).unwrap_or_else(|| app.path.clone());
        if self.tray_mode {
            win_sysinfo::shell_host::hide_process_window();
        }
        cx.notify();
        std::thread::spawn(move || {
            if let Err(code) = win_sysinfo::show_properties(&path) {
                eprintln!(
                    "{}",
                    win_locale::tr_format!(
                        "win-start: 无法显示属性（错误 {code}）：{}",
                        path.display()
                    )
                );
            }
        });
    }

    fn unpin_from_taskbar(&mut self, app: &StartApp, cx: &mut Context<Self>) {
        self.pin_menu = None;
        let Some(shortcut) = library::taskbar_pinned_shortcut_for(app) else {
            return;
        };
        match std::fs::remove_file(&shortcut) {
            Ok(()) => eprintln!(
                "win-start: unpinned from taskbar name={} file={}",
                app.name,
                shortcut.display()
            ),
            Err(err) => eprintln!(
                "{}",
                win_locale::tr_format!(
                    "win-start: 无法从任务栏取消固定 name={} err={err}",
                    app.name
                )
            ),
        }
        cx.notify();
    }

    fn toggle_pin_for(&mut self, path: PathBuf, name: &str, cx: &mut Context<Self>) {
        let top_level = self.pins.iter().any(|pin| pin == &path);
        let now_pinned = if top_level {
            toggle_pin(&mut self.pins, &path)
        } else if let Some(folder_index) = self
            .folders
            .iter()
            .position(|folder| folder.apps.iter().any(|app| app == &path))
        {
            self.folders[folder_index].apps.retain(|app| app != &path);
            if self.folders[folder_index].apps.is_empty() {
                let id = self.folders[folder_index].id.clone();
                self.folders.remove(folder_index);
                let token = folder_pin_token(&id);
                self.pins.retain(|pin| pin != &token);
                if self.open_folder.as_deref() == Some(id.as_str()) {
                    self.open_folder = None;
                }
            }
            let _ = save_folders_to(&folders_store_path(), &self.folders);
            false
        } else {
            toggle_pin(&mut self.pins, &path)
        };
        let store = pinned_store_path();
        match save_pinned_to(&store, &self.pins) {
            Ok(()) => eprintln!("win-start: pin toggled name={name} pinned={now_pinned}"),
            Err(err) => eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 无法保存固定布局：{err}")
            ),
        }
        self.pin_menu = None;
        self.popup = Popup::None;
        self.collapse_account_overflow();
        cx.notify();
    }

    fn reorder_pins(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let visible: Vec<PathBuf> = self.pinned_pin_tokens();
        if reorder_visible_pins(&mut self.pins, &visible, from, to) {
            let store = pinned_store_path();
            match save_pinned_to(&store, &self.pins) {
                Ok(()) => eprintln!("win-start: pin order saved from={from} to={to}"),
                Err(err) => eprintln!(
                    "{}",
                    win_locale::tr_format!("win-start: 无法保存固定布局：{err}")
                ),
            }
            cx.notify();
        }
    }

    fn create_folder_from_app(&mut self, app: &StartApp, cx: &mut Context<Self>) {
        let folder = create_folder_for_app(&mut self.folders, &app.path);
        if let Some(position) = self.pins.iter().position(|pin| pin == &app.path) {
            self.pins[position] = folder_pin_token(&folder.id);
        } else {
            self.pins.push(folder_pin_token(&folder.id));
        }
        match save_folders_to(&folders_store_path(), &self.folders) {
            Ok(()) => eprintln!(
                "win-start: folder created id={} name={} first_app={}",
                folder.id, folder.name, app.name
            ),
            Err(err) => eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 无法保存开始菜单文件夹：{err}")
            ),
        }
        if let Err(err) = save_pinned_to(&pinned_store_path(), &self.pins) {
            eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 无法保存固定布局：{err}")
            );
        }
        self.pin_menu = None;
        self.popup = Popup::None;
        self.collapse_account_overflow();
        self.open_folder = Some(folder.id);
        cx.notify();
    }

    fn add_pinned_to_folder(&mut self, app_path: &Path, folder_id: &str, cx: &mut Context<Self>) {
        let Some(folder) = self
            .folders
            .iter_mut()
            .find(|folder| folder.id == folder_id)
        else {
            return;
        };
        let added = add_app_to_folder(folder, app_path);
        let folder_name = folder.name.clone();
        if !added {
            return;
        }
        self.pins.retain(|pin| pin != app_path);
        let _ = save_folders_to(&folders_store_path(), &self.folders);
        let _ = save_pinned_to(&pinned_store_path(), &self.pins);
        eprintln!(
            "win-start: folder app added folder={} name={} app={}",
            folder_id,
            folder_name,
            app_path.display()
        );
        cx.notify();
    }

    fn pin_target_at(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.pin_bounds.borrow();
        bounds
            .iter()
            .find(|(_, bounds)| {
                position.x >= bounds.origin.x
                    && position.x <= bounds.origin.x + bounds.size.width
                    && position.y >= bounds.origin.y
                    && position.y <= bounds.origin.y + bounds.size.height
            })
            .map(|(&index, _)| index)
    }

    fn start_pin_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.pin_autoscroll_running {
            return;
        }
        self.pin_autoscroll_running = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    let Some(state) = this.pin_drag else {
                        this.pin_autoscroll_running = false;
                        return false;
                    };
                    if !state.active {
                        this.pin_autoscroll_running = false;
                        return false;
                    }
                    let viewport = this.home_scroll.bounds();
                    let top = viewport.origin.y / px(1.0);
                    let bottom = (viewport.origin.y + viewport.size.height) / px(1.0);
                    let viewport_height = (bottom - top).max(1.0);
                    let threshold = PIN_SCROLL_EDGE.min(viewport_height * 0.25);
                    let pointer_y = state.pointer.y / px(1.0);
                    let mut changed = false;
                    let mut offset = this.home_scroll.offset();
                    let max_scroll = (this.home_scroll.max_offset().y / px(1.0)).max(0.0);
                    if max_scroll > 0.0 && viewport.size.height > px(0.) {
                        let down = bottom - pointer_y;
                        let up = pointer_y - top;
                        let mut speed = 0.0f32;
                        if down >= -16.0 && down < threshold {
                            speed = 4.0 + ((threshold - down) / threshold).clamp(0.0, 1.0) * 14.0;
                        } else if up >= -16.0 && up < threshold {
                            speed = -(4.0 + ((threshold - up) / threshold).clamp(0.0, 1.0) * 14.0);
                        }
                        if speed != 0.0 {
                            let current = offset.y / px(1.0);
                            let next = (current - speed).clamp(-max_scroll, 0.0);
                            if (next - current).abs() > 0.01 {
                                offset.y = px(next);
                                this.home_scroll.set_offset(offset);
                                changed = true;
                            }
                        }
                    }
                    if let Some(target) = this.pin_target_at(state.pointer) {
                        if let Some(drag) = this.pin_drag.as_mut()
                            && drag.target != target
                        {
                            drag.target = target;
                            changed = true;
                        }
                    } else if let Some(drag) = this.pin_drag.as_mut()
                        && drag.target != drag.source
                    {
                        drag.target = drag.source;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                    true
                });
                if !keep_going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn update_pin_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(mut state) = self.pin_drag else {
            return;
        };
        state.pointer = position;
        let mut activated = false;
        if !state.active {
            let dx = (position.x - state.start.x) / px(1.0);
            let dy = (position.y - state.start.y) / px(1.0);
            if dx * dx + dy * dy < 36.0 {
                if self.pin_drag.as_ref() != Some(&state) {
                    self.pin_drag = Some(state);
                }
                return;
            }
            state.active = true;
            activated = true;
        }
        if let Some(target) = self.pin_target_at(position) {
            state.target = target;
        }
        if self.pin_drag.as_ref() != Some(&state) {
            self.pin_drag = Some(state);
            cx.notify();
        }
        if activated {
            cx.notify();
            self.start_pin_autoscroll(cx);
        }
    }

    fn finish_pin_drag(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.pin_drag.take() else {
            return;
        };
        if state.active {
            self.suppress_pin_click_until = Some(Instant::now() + Duration::from_millis(300));
            if state.source != state.target {
                let entries = self.pinned_entries();
                match (entries.get(state.source), entries.get(state.target)) {
                    (Some(PinnedEntry::App(app)), Some(PinnedEntry::Folder(folder))) => {
                        let app_path = app.path.clone();
                        let folder_id = folder.id.clone();
                        self.add_pinned_to_folder(&app_path, &folder_id, cx);
                    }
                    _ => self.reorder_pins(state.source, state.target, cx),
                }
            } else {
                cx.notify();
            }
        }
    }

    fn pinned_pin_tokens(&self) -> Vec<PathBuf> {
        let by_path: HashMap<&Path, &StartApp> = self
            .all_apps
            .iter()
            .map(|app| (app.path.as_path(), app))
            .collect();
        let mut seen = HashSet::new();
        self.pins
            .iter()
            .filter(|path| seen.insert((*path).clone()))
            .filter(|path| {
                if let Some(id) = folder_id_from_token(path) {
                    self.folders.iter().any(|folder| folder.id == id)
                } else {
                    by_path.contains_key(path.as_path()) || StartApp::from_stored(path).is_some()
                }
            })
            .cloned()
            .collect()
    }

    fn pinned_entries(&self) -> Vec<PinnedEntry> {
        let by_path: HashMap<&Path, &StartApp> = self
            .all_apps
            .iter()
            .map(|app| (app.path.as_path(), app))
            .collect();
        let mut seen = HashSet::new();
        self.pins
            .iter()
            .filter(|path| seen.insert((*path).clone()))
            .filter_map(|path| {
                if let Some(id) = folder_id_from_token(path) {
                    return self
                        .folders
                        .iter()
                        .find(|folder| folder.id == id)
                        .cloned()
                        .map(PinnedEntry::Folder);
                }
                let app = by_path
                    .get(path.as_path())
                    .map(|app| (*app).clone())
                    .or_else(|| StartApp::from_stored(path))?;
                Some(PinnedEntry::App(app))
            })
            .take(PIN_LIMIT)
            .collect()
    }

    fn pinned_apps(&self) -> Vec<StartApp> {
        self.pinned_entries()
            .into_iter()
            .filter_map(|entry| match entry {
                PinnedEntry::App(app) => Some(app),
                PinnedEntry::Folder(_) => None,
            })
            .collect()
    }

    fn folder_by_id(&self, id: &str) -> Option<&AppFolder> {
        self.folders.iter().find(|folder| folder.id == id)
    }

    fn preload_icons(&self) {
        // Pinned tiles first (32px) so the home page resolves immediately;
        // then every all-apps entry at 48px (grid / category cards) and 32px
        // (list rows). The worker runs off the UI thread while the window is
        // typically launched hidden at logon so caches are warm by first open.
        // Account pictures first: the footer is visible on the very first frame and
        // must not wait behind hundreds of app-icon extractions.
        if let Some(path) = &self.account_picture_small {
            self.icon_loader.request(IconKey {
                path: path.clone(),
                size: 48,
            });
        }
        if let Some(path) = &self.account_picture_large {
            self.icon_loader.request(IconKey {
                path: path.clone(),
                size: 192,
            });
        }
        for folder in &self.folders {
            for app in folder_member_apps(folder, &self.all_apps) {
                self.icon_loader.request(IconKey {
                    path: app.path,
                    size: 32,
                });
            }
        }
        for app in self.pinned_apps() {
            self.icon_loader.request(IconKey {
                path: app.path,
                size: 32,
            });
        }
        for app in &self.all_apps {
            self.icon_loader.request(IconKey {
                path: app.path.clone(),
                size: 48,
            });
        }
        for app in &self.all_apps {
            self.icon_loader.request(IconKey {
                path: app.path.clone(),
                size: 32,
            });
        }
    }

    fn log_search_index_action(&self, line: &str) {
        if let Ok(path) = std::env::var("WIN_START_SEARCH_INDEX_LOG") {
            let path = path.trim();
            if path.is_empty() {
                return;
            }
            if let Some(parent) = Path::new(path).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                use std::io::Write as _;
                let _ = writeln!(file, "{line}");
            }
        }
    }

    /// Handles “重新打开索引” on the search page status bar. Requests an
    /// elevated PowerShell that enables and starts WSearch, then re-queries
    /// the real service state after a short delay so the bar disappears only
    /// if Windows Search is genuinely running.
    fn enable_search_index(&mut self, cx: &mut Context<Self>) {
        eprintln!("win-start: request enable search index");
        self.popup = Popup::None;
        self.collapse_account_overflow();
        if std::env::var("WIN_START_SEARCH_INDEX_ACTION_DRY_RUN")
            .ok()
            .as_deref()
            == Some("1")
        {
            self.log_search_index_action("action=enable_index dry_run=1 ok=1 error=0");
            eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 演练：已请求重新打开搜索索引")
            );
            cx.notify();
            return;
        }
        match win_sysinfo::request_enable_search_index() {
            Ok(()) => {
                self.log_search_index_action("action=enable_index dry_run=0 ok=1 error=0");
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(4)).await;
                    let _ = this.update(cx, |this, cx| {
                        let off = win_sysinfo::search_index_disabled();
                        if this.search_index_off != off {
                            this.search_index_off = off;
                            eprintln!("win-start: search index state refreshed off={off}");
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Err(code) => {
                self.log_search_index_action(&format!(
                    "action=enable_index dry_run=0 ok=0 error={code}"
                ));
                eprintln!(
                    "{}",
                    win_locale::tr_format!("win-start: 无法请求重新打开搜索索引 error={code}")
                );
            }
        }
        cx.notify();
    }

    fn cached_icon(&self, key: IconKey) -> Option<Arc<Image>> {
        if let Some(cached) = self.icon_images.borrow().get(&key) {
            return cached.clone();
        }
        match self.icon_loader.result(&key) {
            Some(Some(bytes)) => {
                let format = if bytes.starts_with(&[0xFF, 0xD8]) {
                    ImageFormat::Jpeg
                } else {
                    ImageFormat::Png
                };
                let image = Some(Arc::new(Image::from_bytes(format, (*bytes).clone())));
                self.icon_images.borrow_mut().insert(key, image.clone());
                image
            }
            Some(None) => {
                self.icon_images.borrow_mut().insert(key, None);
                None
            }
            None => {
                self.icon_loader.request_urgent(key);
                None
            }
        }
    }

    fn icon_element_from(&self, image: Option<Arc<Image>>, name: &str, size: u32) -> AnyElement {
        let side = size as f32;
        if let Some(image) = image {
            img(image)
                .w(px(side))
                .h(px(side))
                .flex_shrink_0()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            let color = AVATAR_COLORS[name.len() % AVATAR_COLORS.len()];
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
                .rounded(px((side * 0.24).max(4.0)))
                .bg(rgb(color))
                .text_color(rgb(0xffffff))
                .text_size(px(side * 0.44))
                .child(initial)
                .into_any_element()
        }
    }

    /// Circular account avatar shared by the footer (30px, cached 48px picture)
    /// and the account flyout (56px, cached 192px picture). Falls back to the
    /// user's initial on a blue disc only when Windows has no custom picture.
    fn account_avatar_element(&self, large: bool) -> AnyElement {
        let (picture, cache_size, display) = if large {
            (self.account_picture_large.as_ref(), 192u32, 56.0f32)
        } else {
            (self.account_picture_small.as_ref(), 48u32, 30.0f32)
        };
        if let Some(image) = picture.and_then(|path| {
            self.cached_icon(IconKey {
                path: path.clone(),
                size: cache_size,
            })
        }) {
            return div()
                .w(px(display))
                .h(px(display))
                .flex_shrink_0()
                .rounded_full()
                .overflow_hidden()
                .child(
                    img(image)
                        .w(px(display))
                        .h(px(display))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element();
        }
        let initial = self
            .user_name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().collect::<String>())
            .unwrap_or_else(|| "U".to_string());
        div()
            .w(px(display))
            .h(px(display))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(themed_rgb(0x4f8cff))
            .text_size(px(if large { 21. } else { 12. }))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(themed_rgb(0xffffff))
            .child(initial)
            .into_any_element()
    }

    /// Resolves an app icon, using `shell:AppsFolder` for packaged apps (UWP /
    /// MSIX) and the shortcut/exe icon path for classic desktop apps.
    fn app_icon_for(&self, app: &StartApp, size: u32) -> Option<Arc<Image>> {
        self.cached_icon(IconKey {
            path: app.path.clone(),
            size,
        })
    }

    fn app_icon_element(&self, app: &StartApp, size: u32) -> AnyElement {
        self.icon_element_from(self.app_icon_for(app, size), &app.name, size)
    }

    fn launch_path(&mut self, path: PathBuf, label: &str, cx: &mut Context<Self>) {
        let label = label.to_string();
        self.popup = Popup::None;
        self.collapse_account_overflow();
        // Windows 11 dismisses Start as soon as a result is chosen. Do it
        // synchronously before any shell activation so a slow or failing
        // launcher can never leave the hidden Start window holding focus.
        if self.tray_mode {
            win_sysinfo::shell_host::hide_process_window();
        }
        cx.notify();
        if is_file_explorer_shortcut(&path, &label) {
            std::thread::spawn(move || match spawn_win_files_window() {
                Ok(()) => eprintln!("win-start: launched WinShell Files"),
                Err(err) => eprintln!(
                    "{}",
                    win_locale::tr_format!("win-start: 启动文件资源管理器失败：{err}")
                ),
            });
            return;
        }
        // ShellExecuteExW may pump messages / block for tens of seconds (for
        // example an unavailable UWP handler). Never run it on the GPUI
        // executor or UI thread: use a detached OS thread so the Start UI and
        // the keyboard hook stay responsive even if activation fails.
        std::thread::spawn(move || match win_sysinfo::open_path(&path) {
            Ok(()) => eprintln!("win-start: launched {label}"),
            Err(code) => eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 启动失败（错误 {code}）：{label}")
            ),
        });
    }

    fn launch_app(&mut self, app: &StartApp, cx: &mut Context<Self>) {
        let label = app.name.clone();
        self.popup = Popup::None;
        self.collapse_account_overflow();
        if self.tray_mode {
            win_sysinfo::shell_host::hide_process_window();
        }
        cx.notify();
        // Settings is served by the built-in WinShell Settings window: the
        // Windows Settings UWP app cannot activate without Explorer on
        // Windows 11 Pro and its activation call blocks for ~45 seconds.
        if app
            .package_id()
            .is_some_and(|id| id.to_ascii_lowercase().contains("immersivecontrolpanel"))
        {
            std::thread::spawn(move || {
                match win_sysinfo::settings_launcher::spawn_settings_app("home") {
                    Ok(()) => eprintln!("win-start: launched WinShell Settings"),
                    Err(code) => eprintln!(
                        "{}",
                        win_locale::tr_format!("win-start: 启动设置失败（错误 {code}）")
                    ),
                }
            });
            return;
        }
        let Some(id) = app.package_id().map(str::to_string) else {
            self.launch_path(app.path.clone(), &label, cx);
            return;
        };
        std::thread::spawn(move || match win_sysinfo::activate_packaged_app(&id) {
            Ok(_) => eprintln!("win-start: launched packaged app {label}"),
            Err(code) => eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 启动失败（错误 0x{code:08X}）：{label}")
            ),
        });
    }

    fn open_settings_page(&mut self, page: &'static str, cx: &mut Context<Self>) {
        self.popup = Popup::None;
        self.collapse_account_overflow();
        self.pin_menu = None;
        self.view_menu_open = false;
        if self.tray_mode {
            win_sysinfo::shell_host::hide_process_window();
        }
        cx.notify();
        eprintln!("win-start: opening settings page={page}");
        std::thread::spawn(move || {
            if let Err(code) = win_sysinfo::settings_launcher::spawn_settings_app(page) {
                eprintln!(
                    "{}",
                    win_locale::tr_format!(
                        "win-start: 无法启动 WinShell 设置（错误 {code}）：{page}"
                    )
                );
            }
        });
    }

    fn open_phone_link(&mut self, cx: &mut Context<Self>) {
        let phone = self
            .all_apps
            .iter()
            .find(|app| {
                let name = app.name.to_lowercase();
                name.contains("手机连接") || name.contains("phone link")
            })
            .cloned();
        match phone {
            Some(app) => self.launch_app(&app, cx),
            None => self.open_settings_page("bluetooth", cx),
        }
    }

    fn launch_in_private(&mut self, app: &StartApp, cx: &mut Context<Self>) {
        let label = app.name.clone();
        self.popup = Popup::None;
        self.collapse_account_overflow();
        self.pin_menu = None;
        if self.tray_mode {
            win_sysinfo::shell_host::hide_process_window();
        }
        cx.notify();
        let path = app.path.clone();
        std::thread::spawn(move || {
            let target = resolve_shortcut_target(&path).unwrap_or_else(|| path.clone());
            match std::process::Command::new(&target)
                .arg("--inprivate")
                .spawn()
            {
                Ok(mut child) => {
                    let _ = child.wait();
                    eprintln!("win-start: launched InPrivate {label}");
                }
                Err(err) => eprintln!(
                    "{}",
                    win_locale::tr_format!("win-start: 无法启动 InPrivate {label}: {err}")
                ),
            }
        });
    }

    fn execute_power_action(&mut self, action: power::PowerAction, cx: &mut Context<Self>) {
        self.popup = Popup::None;
        self.collapse_account_overflow();
        cx.notify();
        if power::dry_run_enabled() {
            let result: Result<(), String> = Ok(());
            power::log_power_event(action, true, &result);
            eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 演练：已请求{}", action.label())
            );
            return;
        }
        eprintln!(
            "{}",
            win_locale::tr_format!("win-start: 请求{}", action.label())
        );
        std::thread::spawn(move || {
            let result = action.execute();
            power::log_power_event(action, false, &result);
        });
    }

    fn selection_len(&self) -> usize {
        if self.query.trim().is_empty() {
            0
        } else {
            rank_search_matches(&self.all_apps, self.query.trim()).len()
        }
    }

    fn scroll_vertical_range_into_view(&self, top: f32, bottom: f32) {
        let viewport = (self.list_scroll.bounds().size.height / px(1.0)).max(0.0);
        if viewport <= 0.0 {
            return;
        }
        let max_scroll = (self.list_scroll.max_offset().y / px(1.0)).max(0.0);
        let current = -(self.list_scroll.offset().y / px(1.0));
        let mut next = current;
        if top < current {
            next = top;
        } else if bottom > current + viewport {
            next = bottom - viewport;
        }
        let next = next.clamp(0.0, max_scroll);
        self.list_scroll.set_offset(Point {
            x: px(0.),
            y: px(-next),
        });
    }

    fn scroll_selection_into_view(&self, index: usize) {
        if self.query.trim().is_empty() {
            return;
        }
        if index == 0 {
            self.scroll_vertical_range_into_view(0.0, 0.0);
        } else {
            // Left-column result rows are 44px pitch below the best match.
            let top = (index - 1) as f32 * 44.0;
            self.scroll_vertical_range_into_view(top, top + 40.0);
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.selection_len();
        if len == 0 {
            return;
        }
        let next = match self.selected_index {
            Some(index) => (index as isize + delta).clamp(0, len as isize - 1) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    len - 1
                }
            }
        };
        self.selected_index = Some(next);
        self.scroll_selection_into_view(next);
        cx.notify();
    }

    fn set_selection_edge(&mut self, end: bool, cx: &mut Context<Self>) {
        let len = self.selection_len();
        if len == 0 {
            return;
        }
        let index = if end { len - 1 } else { 0 };
        self.selected_index = Some(index);
        self.scroll_selection_into_view(index);
        cx.notify();
    }

    fn launch_selected_match(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let matches = rank_search_matches(&self.all_apps, &query);
        let index = self.selected_index.unwrap_or(0);
        if let Some(app) = matches.get(index).cloned() {
            self.launch_app(&app, cx);
        } else {
            eprintln!(
                "{}",
                win_locale::tr_format!("win-start: 未找到匹配的应用：“{query}”")
            );
        }
    }

    fn render_search_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let input_focus = cx.listener(|this, _: &MouseDownEvent, window, cx| {
            let handle = this.search.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        let show_controls = self.search_mode || !self.query.trim().is_empty();
        let rewards_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.popup = Popup::None;
                this.collapse_account_overflow();
                cx.notify();
                let url = "https://account.microsoft.com/rewards";
                std::thread::spawn(move || {
                    let _ = win_sysinfo::open_path(Path::new(url));
                });
            },
        );
        let phone_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.open_phone_link(cx);
            },
        );
        let settings_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.open_settings_page("home", cx);
            },
        );
        let p = self.palette;
        v_flex().w_full().pt(px(27.)).pb(px(20.)).px(px(45.)).child(
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .h(px(35.))
                        .px(px(13.))
                        .gap(px(8.))
                        .items_center()
                        .rounded(px(18.))
                        .bg(themed_rgba(0xffffff0a))
                        .border_1()
                        .border_color(themed_rgba(0xffffff16))
                        .on_mouse_down(MouseButton::Left, input_focus)
                        .child(svg_icon(IC_SEARCH, 15., 0x5aa7ff))
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.search)
                                    .small()
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .w_full()
                                    .aria_label(win_locale::t(
                                        "搜索应用、设置和文档",
                                        "Search apps, settings, and documents",
                                    )),
                            ),
                        ),
                )
                .when(show_controls, |row| {
                    row.child(
                        h_flex()
                            .id("search-top-rewards")
                            .w(px(26.))
                            .h(px(26.))
                            .items_center()
                            .justify_center()
                            .rounded(px(13.))
                            .border_1()
                            .border_color(themed_rgba(0xffffff3d))
                            .cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff16)))
                            .on_click(rewards_click)
                            .child(div().text_size(px(11.)).text_color(rgb(p.text)).child("1")),
                    )
                    .child(
                        h_flex()
                            .id("search-top-phone")
                            .w(px(26.))
                            .h(px(26.))
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff16)))
                            .on_click(phone_click)
                            .child(svg_icon(IC_PHONE_LINK, 14., p.text)),
                    )
                    .child(
                        h_flex()
                            .id("search-top-settings")
                            .w(px(26.))
                            .h(px(26.))
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff16)))
                            .on_click(settings_click)
                            .child(svg_icon(IC_SETTINGS, 14., p.text)),
                    )
                }),
        )
    }

    fn render_search_index_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        h_flex()
            .id("search-index-bar")
            .w(px(374.))
            .h(px(42.))
            .ml(px(45.))
            .mb(px(8.))
            .px(px(14.))
            .gap(px(6.))
            .items_center()
            .rounded(px(6.))
            .bg(themed_rgba(0xffffff0e))
            .border_1()
            .border_color(themed_rgba(0xffffff14))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(p.text))
                    .child(win_locale::tr("搜索索引已关闭。")),
            )
            .child(
                h_flex()
                    .id("search-index-enable")
                    .h(px(28.))
                    .px(px(2.))
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(cx.listener(
                        |this: &mut Self,
                         _: &ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
                            this.enable_search_index(cx);
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(themed_rgb(0x4cc2ff))
                            .child(win_locale::tr("重新打开索引")),
                    ),
            )
            .into_any_element()
    }

    fn section_header(&self, title: &str) -> impl IntoElement {
        div()
            .w_full()
            .h(px(28.))
            .px(px(30.))
            .flex()
            .items_center()
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(13.5))
            .text_color(rgb(self.palette.text))
            .child(title.to_string())
    }

    fn render_pinned_tile(
        &self,
        app: &StartApp,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let click_app = app.clone();
        let display_name = app.name.clone();
        let click = cx.listener(
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if this
                    .suppress_pin_click_until
                    .is_some_and(|until| Instant::now() < until)
                {
                    return;
                }
                this.launch_app(&click_app, cx);
            },
        );
        let menu_app = app.clone();
        let dragging = self.pin_drag.filter(|drag| drag.active);
        let is_drag_source = dragging.is_some_and(|drag| drag.source == index);
        let is_drop_target =
            dragging.is_some_and(|drag| drag.target == index && drag.source != index);
        let bounds_map = self.pin_bounds.clone();
        div()
            .id(("pin-tile-wrap", index))
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                v_flex()
                    .id(("pin-tile", index))
                    .w_full()
                    .h(px(86.))
                    .items_center()
                    .justify_center()
                    .gap(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if is_drop_target || is_drag_source {
                        rgb(p.accent)
                    } else {
                        themed_rgba(0x00000000)
                    })
                    .when(is_drop_target, |d| d.bg(themed_rgba(0x4f8cff26)))
                    .when(is_drag_source, |d| {
                        d.bg(themed_rgba(0xffffff14)).opacity(0.38)
                    })
                    .when(!is_drag_source && !is_drop_target, |d| {
                        d.hover(|s| s.bg(themed_rgba(0xffffff12)))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.pin_menu = None;
                            this.view_menu_open = false;
                            this.collapse_account_overflow();
                            this.pin_drag = Some(PinDragState {
                                source: index,
                                start: event.position,
                                pointer: event.position,
                                active: false,
                                target: index,
                            });
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.pin_drag = None;
                            this.view_menu_open = false;
                            this.popup = Popup::None;
                            this.collapse_account_overflow();
                            this.pin_menu = Some(PinContextMenu {
                                app: menu_app.clone(),
                                position: event.position,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(click)
                    .child(self.app_icon_element(app, 32))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .h(px(30.))
                            .px(px(2.))
                            // Native Start wraps long pinned names onto up to
                            // two centered lines and ellipsizes beyond that,
                            // instead of spilling/clipping into neighbours.
                            .text_center()
                            .text_size(px(12.))
                            .line_height(px(14.))
                            .text_color(rgb(p.text))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(display_name),
                    ),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_map.borrow_mut().insert(index, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full(),
            )
            .into_any_element()
    }

    fn render_folder_tile(
        &self,
        folder: &AppFolder,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let members = folder_member_apps(folder, &self.all_apps);
        let dragging = self.pin_drag.filter(|drag| drag.active);
        let is_drop_target =
            dragging.is_some_and(|drag| drag.target == index && drag.source != index);
        let bounds_map = self.pin_bounds.clone();
        let folder_id = folder.id.clone();
        let mut previews = v_flex().items_center().justify_center().gap(px(4.));
        if members.len() == 1 {
            previews = previews.child(self.app_icon_element(&members[0], 30));
        } else {
            for row_members in members.chunks(2).take(2) {
                let mut row = h_flex().items_center().justify_center().gap(px(6.));
                for app in row_members {
                    row = row.child(self.app_icon_element(app, 18));
                }
                previews = previews.child(row);
            }
        }
        let folder_name = folder.name.clone();
        div()
            .id(("folder-tile-wrap", index))
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                v_flex()
                    .id(format!("folder-tile-{}", folder.id))
                    .w_full()
                    .h(px(86.))
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if is_drop_target {
                        rgb(p.accent)
                    } else {
                        themed_rgba(0x00000000)
                    })
                    .when(is_drop_target, |d| d.bg(themed_rgba(0x4f8cff26)))
                    .when(!is_drop_target, |d| {
                        d.hover(|s| s.bg(themed_rgba(0xffffff12)))
                    })
                    .on_click(cx.listener(
                        move |this: &mut Self,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            this.open_folder = Some(folder_id.clone());
                            this.pin_menu = None;
                            this.popup = Popup::None;
                            this.view_menu_open = false;
                            this.home_scroll.set_offset(Point {
                                x: px(0.),
                                y: px(0.),
                            });
                            cx.notify();
                        },
                    ))
                    .child(
                        div()
                            .w(px(52.))
                            .h(px(52.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.))
                            .bg(themed_rgba(0xffffff0e))
                            .border_1()
                            .border_color(themed_rgba(0xffffff16))
                            .child(previews),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(24.))
                            .px(px(4.))
                            .flex()
                            .justify_center()
                            .text_center()
                            .text_size(px(12.))
                            .line_height(px(14.))
                            .text_color(rgb(p.text))
                            .truncate()
                            .child(folder_name),
                    ),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        bounds_map.borrow_mut().insert(index, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .left(px(0.))
                .top(px(0.))
                .size_full(),
            )
            .into_any_element()
    }

    fn render_pinned_grid(&self, entries: &[PinnedEntry], cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        if entries.is_empty() {
            return v_flex()
                .w_full()
                .h(px(96.))
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(rgb(p.text_muted))
                .child(win_locale::t("尚未固定应用", "No pinned apps yet"))
                .into_any_element();
        }
        let mut grid = v_flex().w_full().gap(px(0.));
        let mut tile_index = 0usize;
        for chunk in entries.chunks(PIN_COLUMNS) {
            let mut row = h_flex().w_full().gap(px(0.));
            for entry in chunk {
                let tile = match entry {
                    PinnedEntry::App(app) => self.render_pinned_tile(app, tile_index, cx),
                    PinnedEntry::Folder(folder) => self.render_folder_tile(folder, tile_index, cx),
                };
                row = row.child(tile);
                tile_index += 1;
            }
            for _ in chunk.len()..PIN_COLUMNS {
                row = row.child(div().flex_1());
            }
            grid = grid.child(row);
        }
        grid.into_any_element()
    }

    fn render_all_grid_tile(
        &self,
        app: &StartApp,
        index: usize,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let click_app = app.clone();
        let menu_app = app.clone();
        h_flex()
            .id(format!("{id_prefix}-grid-{index}"))
            .flex_1()
            .min_w_0()
            .h(px(92.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff0e)))
            .justify_center()
            .on_click(cx.listener(
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.launch_app(&click_app, cx);
                },
            ))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.pin_drag = None;
                    this.view_menu_open = false;
                    this.popup = Popup::None;
                    this.pin_menu = Some(PinContextMenu {
                        app: menu_app.clone(),
                        position: event.position,
                    });
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap(px(5.))
                    .child(self.app_icon_element(app, 48))
                    .child(
                        div()
                            .w_full()
                            .px(px(3.))
                            .text_center()
                            .text_size(px(11.5))
                            .line_height(px(13.5))
                            .text_color(rgb(p.text))
                            .child(app.name.clone()),
                    ),
            )
            .into_any_element()
    }

    fn render_all_grid(
        &self,
        apps: &[StartApp],
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if apps.is_empty() {
            return self.render_empty_apps(win_locale::t(
                "开始菜单目录为空。",
                "The Start menu catalogue is empty.",
            ));
        }
        let p = self.palette;
        let groups = group_apps_by_initial(apps);
        let mut list = v_flex().w_full();
        let mut index = 0usize;
        for (letter, group_apps) in groups {
            let mut section = v_flex().w_full().pb(px(4.));
            section = section.child(
                div()
                    .w_full()
                    .h(px(34.))
                    .px(px(32.))
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.))
                    .text_color(rgb(p.text))
                    .child(letter.to_string()),
            );
            for chunk in group_apps.chunks(PIN_COLUMNS) {
                let mut row = h_flex().w_full().gap(px(0.));
                for app in chunk {
                    row = row.child(self.render_all_grid_tile(app, index, id_prefix, cx));
                    index += 1;
                }
                for _ in chunk.len()..PIN_COLUMNS {
                    row = row.child(div().flex_1());
                }
                section = section.child(row);
            }
            list = list.child(section);
        }
        list.into_any_element()
    }

    fn render_all_list(&self, apps: &[StartApp], cx: &mut Context<Self>) -> AnyElement {
        if apps.is_empty() {
            return self.render_empty_apps(win_locale::t(
                "开始菜单目录为空。",
                "The Start menu catalogue is empty.",
            ));
        }
        let p = self.palette;
        let groups = group_apps_by_initial(apps);
        let mut list = v_flex().w_full();
        let mut index = 0usize;
        for (letter, group_apps) in groups {
            let mut section = v_flex().w_full().pb(px(2.));
            section = section.child(
                div()
                    .w_full()
                    .h(px(32.))
                    .px(px(38.))
                    .flex()
                    .items_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.))
                    .text_color(rgb(p.text))
                    .child(letter.to_string()),
            );
            for app in &group_apps {
                let click_app = app.clone();
                let menu_app = app.clone();
                section = section.child(
                    h_flex()
                        .id(format!("all-app-list-{index}"))
                        .w_full()
                        .h(px(52.))
                        .px(px(30.))
                        .gap(px(14.))
                        .items_center()
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff0e)))
                        .on_click(cx.listener(
                            move |this: &mut Self,
                                  _: &ClickEvent,
                                  _: &mut Window,
                                  cx: &mut Context<Self>| {
                                this.launch_app(&click_app, cx);
                            },
                        ))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.pin_drag = None;
                                this.view_menu_open = false;
                                this.popup = Popup::None;
                                this.pin_menu = Some(PinContextMenu {
                                    app: menu_app.clone(),
                                    position: event.position,
                                });
                                cx.notify();
                            }),
                        )
                        .child(self.app_icon_element(app, 32))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(13.))
                                .text_color(rgb(p.text))
                                .child(app.name.clone()),
                        ),
                );
                index += 1;
            }
            list = list.child(section);
        }
        list.into_any_element()
    }

    fn render_category_cards(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let groups = group_apps_by_category(&self.all_apps);
        if groups.is_empty() {
            return self.render_empty_apps(win_locale::t(
                "开始菜单目录为空。",
                "The Start menu catalogue is empty.",
            ));
        }
        let mut rows = v_flex().w_full().pt(px(6.)).gap(px(24.));
        for chunk in groups.chunks(4) {
            let mut row = h_flex().w_full().pl(px(34.)).gap(px(29.));
            for (category, members) in chunk {
                let mut card_icons = v_flex()
                    .w_full()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap(px(17.));
                for icon_row in members.chunks(2).take(2) {
                    let mut icon_line = h_flex().w_full().justify_center().gap(px(38.));
                    for app in icon_row {
                        icon_line = icon_line.child(self.app_icon_element(app, 32));
                    }
                    card_icons = card_icons.child(icon_line);
                }
                let cat = *category;
                row = row.child(
                    v_flex()
                        .id(format!("category-{cat}"))
                        .w(px(154.))
                        .gap(px(8.))
                        .items_center()
                        .child(
                            div()
                                .id(format!("category-card-{cat}"))
                                .w_full()
                                .h(px(156.))
                                .rounded(px(8.))
                                .bg(themed_rgba(0xffffff0e))
                                .border_1()
                                .border_color(themed_rgba(0xffffff0a))
                                .cursor_pointer()
                                .hover(|s| s.bg(themed_rgba(0xffffff16)))
                                .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                                    this.category_filter = Some(cat);
                                    this.view_menu_open = false;
                                    this.home_scroll.set_offset(Point { x: px(0.), y: px(0.) });
                                    cx.notify();
                                }))
                                .child(card_icons),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.text))
                                .child(win_locale::tr(category)),
                        ),
                );
            }
            rows = rows.child(row);
        }
        rows.into_any_element()
    }

    fn render_all_apps_content(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(category) = self.category_filter {
            let members: Vec<StartApp> = self
                .all_apps
                .iter()
                .filter(|app| library::app_category(app) == category)
                .cloned()
                .collect();
            let mut panel = v_flex().w_full().gap(px(4.)).child(
                h_flex()
                    .w_full()
                    .h(px(38.))
                    .px(px(30.))
                    .gap(px(8.))
                    .items_center()
                    .child(
                        h_flex()
                            .id("category-back")
                            .h(px(30.))
                            .px(px(8.))
                            .gap(px(6.))
                            .items_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff14)))
                            .on_click(cx.listener(
                                |this: &mut Self,
                                 _: &ClickEvent,
                                 _: &mut Window,
                                 cx: &mut Context<Self>| {
                                    this.category_filter = None;
                                    cx.notify();
                                },
                            ))
                            .child(svg_icon(IC_CHEVRON_LEFT, 12., self.palette.text))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(self.palette.text))
                                    .child(win_locale::tr(category)),
                            ),
                    ),
            );
            panel = panel.child(self.render_all_grid(&members, "category-app", cx));
            return panel.into_any_element();
        }
        match self.all_view {
            AllAppsView::Categories => self.render_category_cards(cx),
            AllAppsView::Grid => self.render_all_grid(&self.all_apps, "all-app", cx),
            AllAppsView::List => self.render_all_list(&self.all_apps, cx),
        }
    }

    fn render_home(&self, cx: &mut Context<Self>) -> AnyElement {
        let open_folder = self
            .open_folder
            .as_deref()
            .and_then(|id| self.folder_by_id(id).cloned());
        if let Some(folder) = open_folder {
            let members = folder_member_apps(&folder, &self.all_apps);
            let folder_name = folder.name.clone();
            return v_flex()
                .id("start-home-scroll")
                .track_scroll(&self.home_scroll)
                .flex_1()
                .min_h_0()
                .w_full()
                .px(px(45.))
                .pt(px(18.))
                .pb(px(8.))
                .overflow_y_scroll()
                .child(
                    h_flex()
                        .w_full()
                        .h(px(40.))
                        .gap(px(8.))
                        .items_center()
                        .child(
                            h_flex()
                                .id("folder-back")
                                .h(px(32.))
                                .px(px(8.))
                                .gap(px(6.))
                                .items_center()
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(themed_rgba(0xffffff14)))
                                .on_click(cx.listener(
                                    |this: &mut Self,
                                     _: &ClickEvent,
                                     _: &mut Window,
                                     cx: &mut Context<Self>| {
                                        this.open_folder = None;
                                        this.home_scroll.set_offset(Point {
                                            x: px(0.),
                                            y: px(0.),
                                        });
                                        cx.notify();
                                    },
                                ))
                                .child(svg_icon(IC_CHEVRON_LEFT, 13., self.palette.text))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(self.palette.text))
                                        .child(folder_name),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(self.palette.text_muted))
                                .child(win_locale::tr_format!("{} 个应用", members.len())),
                        ),
                )
                .child(self.render_all_grid(&members, "folder-app", cx))
                .into_any_element();
        }
        let pinned = self.pinned_entries();
        let view_toggle = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.view_menu_open = !this.view_menu_open;
                this.popup = Popup::None;
                this.pin_menu = None;
                this.collapse_account_overflow();
                cx.notify();
            },
        );
        v_flex()
            .id("start-home-scroll")
            .track_scroll(&self.home_scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(45.))
            .pt(px(24.))
            .pb(px(8.))
            .overflow_y_scroll()
            .child(self.section_header(win_locale::t("已固定", "Pinned")))
            .child(self.render_pinned_grid(&pinned, cx))
            .child(
                h_flex()
                    .w_full()
                    .h(px(38.))
                    .mt(px(18.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .child(self.section_header(win_locale::t("全部", "All"))),
                    )
                    .child(
                        h_flex()
                            .id("all-view-button")
                            .h(px(34.))
                            .px(px(11.))
                            .gap(px(7.))
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(themed_rgba(0xffffff24))
                            .cursor_pointer()
                            .hover(|s| s.bg(themed_rgba(0xffffff12)))
                            .on_click(view_toggle)
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(rgb(self.palette.text))
                                    .child(format!(
                                        "{}{}",
                                        win_locale::t("视图: ", "View: "),
                                        self.all_view.label()
                                    )),
                            )
                            .child(svg_icon(IC_CHEVRON_DOWN, 12., self.palette.text)),
                    ),
            )
            .child(self.render_all_apps_content(cx))
            .into_any_element()
    }

    fn render_view_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.view_menu_open {
            return None;
        }
        let p = self.palette;
        let popup_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2b2b2b),
            SurfaceMode::Translucent => themed_rgba(0x2a2f36f5),
        };
        let mut panel = v_flex()
            .id("all-view-menu")
            .absolute()
            .right(px(55.))
            .top(px(372.))
            .w(px(108.))
            .p(px(5.))
            .gap(px(1.))
            .rounded(px(7.))
            .bg(popup_bg)
            .border_1()
            .border_color(themed_rgba(0xffffff1f))
            .occlude();
        for view in [
            AllAppsView::Categories,
            AllAppsView::Grid,
            AllAppsView::List,
        ] {
            let selected = self.all_view == view;
            panel = panel.child(
                h_flex()
                    .id(format!("all-view-{}", view.store_value()))
                    .w_full()
                    .h(px(30.))
                    .px(px(7.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(themed_rgba(0xffffff10)))
                    .hover(|s| s.bg(themed_rgba(0xffffff18)))
                    .on_click(cx.listener(
                        move |this: &mut Self,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            this.all_view = view;
                            this.category_filter = None;
                            this.view_menu_open = false;
                            save_all_apps_view(view);
                            this.home_scroll.set_offset(Point {
                                x: px(0.),
                                y: px(0.),
                            });
                            cx.notify();
                        },
                    ))
                    .child(
                        div()
                            .w(px(14.))
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(if selected { "✓" } else { "" }),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(p.text))
                            .child(view.label()),
                    ),
            );
        }
        Some(panel.into_any_element())
    }

    fn app_subtitle(_app: &StartApp) -> &'static str {
        win_locale::tr("应用")
    }

    fn render_empty_apps(&self, empty_text: &str) -> AnyElement {
        let p = self.palette;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .text_color(rgb(p.text_muted))
            .child(svg_icon(IC_SEARCH, 28., themed_hex(0x6b7077)))
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(rgb(p.text))
                    .child(win_locale::t(
                        "没有找到匹配的应用",
                        "No matching apps found",
                    )),
            )
            .child(div().text_size(px(12.)).child(empty_text.to_string()))
            .into_any_element()
    }

    fn render_best_match(
        &self,
        app: &StartApp,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let click_app = app.clone();
        let click = cx.listener(
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.selected_index = Some(0);
                this.launch_app(&click_app, cx);
            },
        );
        let menu_app = app.clone();
        h_flex()
            .id("search-best-match")
            .relative()
            .w_full()
            .h(px(54.))
            .px(px(10.))
            .gap(px(10.))
            .items_center()
            .rounded(px(6.))
            .bg(themed_rgba(0xffffff12))
            .border_1()
            .border_color(if selected {
                themed_rgba(0xffffff20)
            } else {
                themed_rgba(0x00000000)
            })
            .cursor_pointer()
            .hover(|s| s.bg(themed_rgba(0xffffff1a)))
            .on_click(click)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.selected_index = Some(0);
                    this.pin_drag = None;
                    this.pin_menu = Some(PinContextMenu {
                        app: menu_app.clone(),
                        position: event.position,
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(15.))
                    .w(px(3.))
                    .h(px(24.))
                    .rounded_full()
                    .bg(themed_rgb(0x4cc2ff)),
            )
            .child(self.app_icon_element(app, 34))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(rgb(p.text))
                            .child(app.name.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_size(px(11.))
                            .text_color(rgb(p.text_muted))
                            .child(Self::app_subtitle(app)),
                    ),
            )
    }

    fn render_result_row(
        &self,
        app: &StartApp,
        index: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let click_app = app.clone();
        let menu_app = app.clone();
        h_flex()
            .id(format!("search-app-{index}"))
            .w_full()
            .h(px(52.))
            .px(px(10.))
            .gap(px(12.))
            .items_center()
            .rounded(px(6.))
            .when(selected, |d| d.bg(themed_rgba(0xffffff14)))
            .hover(|s| s.bg(themed_rgba(0xffffff12)))
            .cursor_pointer()
            .on_click(cx.listener(
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.selected_index = Some(index);
                    this.launch_app(&click_app, cx);
                },
            ))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.selected_index = Some(index);
                    this.pin_drag = None;
                    this.pin_menu = Some(PinContextMenu {
                        app: menu_app.clone(),
                        position: event.position,
                    });
                    cx.notify();
                }),
            )
            .child(self.app_icon_element(app, 34))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(rgb(p.text))
                            .child(app.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(p.text_muted))
                            .child(Self::app_subtitle(app)),
                    ),
            )
            .into_any_element()
    }

    fn render_search_results(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let query = self.query.trim().to_string();
        if query.is_empty() {
            let mut empty =
                v_flex().flex_1().min_h_0().w_full().child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(svg_icon(IC_SEARCH, 32., 0x5aa7ff))
                        .child(div().text_size(px(14.)).text_color(rgb(p.text)).child(
                            win_locale::t(
                                "搜索应用、设置和文档",
                                "Search apps, settings, and documents",
                            ),
                        ))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.text_muted))
                                .child(win_locale::t(
                                    "在顶部输入关键词以查看结果",
                                    "Type above to see results",
                                )),
                        ),
                );
            if self.search_index_off {
                empty = empty.child(self.render_search_index_bar(cx));
            }
            return empty.into_any_element();
        }
        let matches = rank_search_matches(&self.all_apps, &query);
        let selected_index = self
            .selected_index
            .unwrap_or(0)
            .min(matches.len().saturating_sub(1));
        let selected_app = matches.get(selected_index).cloned();
        let mut left = v_flex()
            .w(px(410.))
            .flex_shrink_0()
            .min_h_0()
            .h_full()
            .gap(px(4.));
        if matches.is_empty() {
            left = left
                .child(self.section_header(&win_locale::tr_format!("“{query}” 的搜索结果")))
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .child(div().text_size(px(14.)).text_color(rgb(p.text)).child(
                            win_locale::t("没有找到匹配的应用", "No matching apps found"),
                        ))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.text_muted))
                                .child(win_locale::t(
                                    "请尝试其他关键词。",
                                    "Try a different search term.",
                                )),
                        ),
                );
        } else {
            left = left
                .child(
                    div()
                        .w_full()
                        .h(px(30.))
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(13.))
                        .text_color(rgb(p.text))
                        .child(win_locale::t("最佳匹配", "Best match")),
                )
                .child(self.render_best_match(&matches[0], selected_index == 0, cx));
            if matches.len() > 1 {
                left = left.child(
                    v_flex()
                        .id("search-app-scroll")
                        .track_scroll(&self.list_scroll)
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .pt(px(8.))
                        .gap(px(2.))
                        .overflow_y_scroll()
                        .children(matches.iter().enumerate().skip(1).map(|(index, app)| {
                            self.render_result_row(app, index, selected_index == index, cx)
                        })),
                );
            } else {
                left = left.child(div().flex_1());
            }
        }
        let settings = matching_settings(&query);
        if !settings.is_empty() {
            left = left.child(
                h_flex()
                    .w_full()
                    .h(px(30.))
                    .px(px(4.))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.))
                            .text_color(rgb(p.text))
                            .child(win_locale::tr("设置")),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(p.text_muted))
                            .child("›"),
                    ),
            );
            for (title, keywords, page) in settings.into_iter().take(3) {
                left = left.child(
                    h_flex()
                        .id(format!("search-setting-{page}"))
                        .w_full()
                        .h(px(52.))
                        .px(px(10.))
                        .gap(px(12.))
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff12)))
                        .on_click(cx.listener(
                            move |this: &mut Self,
                                  _: &ClickEvent,
                                  _: &mut Window,
                                  cx: &mut Context<Self>| {
                                this.open_settings_page(page, cx);
                            },
                        ))
                        .child(
                            div()
                                .w(px(32.))
                                .h(px(32.))
                                .rounded(px(4.))
                                .bg(themed_rgba(0xffffff12))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(svg_icon(IC_SETTINGS, 17., p.text)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .text_color(rgb(p.text))
                                        .child(win_locale::tr(title)),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(rgb(p.text_muted))
                                        .child(win_locale::tr(keywords)),
                                ),
                        ),
                );
            }
        }
        let mut right = v_flex()
            .w(px(340.))
            .flex_shrink_0()
            .h_full()
            .rounded(px(8.))
            .bg(themed_rgba(0xffffff0e))
            .border_1()
            .border_color(themed_rgba(0xffffff12))
            .p(px(24.))
            .gap(px(8.));
        if let Some(app) = selected_app {
            let open_app = app.clone();
            let action_app = app.clone();
            let is_edge = app.name.to_lowercase().contains("edge")
                || app.path.to_string_lossy().to_lowercase().contains("msedge");
            let options_toggle = cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.search_options_open = !this.search_options_open;
                    cx.notify();
                },
            );
            right = right
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(14.))
                        .text_color(rgb(p.text))
                        .child(app.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(p.text_muted))
                        .child(Self::app_subtitle(&app)),
                )
                .child(
                    h_flex().w_full().h(px(112.)).rounded(px(6.)).border_1().border_color(themed_rgba(0xffffff16)).items_center().justify_center().child(self.app_icon_element(&app, 68)),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(7.))
                        .child(
                            div()
                                .id("search-open-button")
                                .flex_1()
                                .h(px(34.))
                                .rounded(px(4.))
                                .bg(themed_rgba(0xffffff14))
                                .border_1()
                                .border_color(themed_rgba(0xffffff18))
                                .cursor_pointer()
                                .hover(|s| s.bg(themed_rgba(0xffffff22)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.5))
                                .text_color(rgb(p.text))
                                .child(win_locale::t("打开", "Open"))
                                .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                                    this.launch_app(&open_app, cx);
                                })),
                        )
                        .child(
                            h_flex()
                                .id("search-options-button")
                                .flex_1()
                                .h(px(34.))
                                .gap(px(6.))
                                .rounded(px(4.))
                                .bg(themed_rgba(0xffffff14))
                                .border_1()
                                .border_color(themed_rgba(0xffffff18))
                                .cursor_pointer()
                                .hover(|s| s.bg(themed_rgba(0xffffff22)))
                                .justify_center()
                                .items_center()
                                .text_size(px(12.5))
                                .text_color(rgb(p.text))
                                .child(win_locale::t("选项", "Options"))
                                .child(svg_icon(IC_CHEVRON_DOWN, 11., p.text))
                                .on_click(options_toggle),
                        ),
                )
                .child(
                    div()
                        .pt(px(8.))
                        .pb(px(2.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12.5))
                        .text_color(rgb(p.text))
                        .child(win_locale::t("操作", "Actions")),
                );
            let new_window_app = action_app.clone();
            right = right.child(
                h_flex()
                    .id("search-action-new-window")
                    .w_full()
                    .h(px(36.))
                    .px(px(4.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(cx.listener(
                        move |this: &mut Self,
                              _: &ClickEvent,
                              _: &mut Window,
                              cx: &mut Context<Self>| {
                            this.launch_app(&new_window_app, cx);
                        },
                    ))
                    .child(svg_icon(IC_CHEVRON_RIGHT, 13., p.text_muted))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(p.text))
                            .child(win_locale::t("新建窗口(N)", "New window (N)")),
                    ),
            );
            if is_edge {
                let private_app = action_app;
                right = right.child(
                    h_flex()
                        .id("search-action-inprivate")
                        .w_full()
                        .h(px(36.))
                        .px(px(4.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff12)))
                        .on_click(cx.listener(
                            move |this: &mut Self,
                                  _: &ClickEvent,
                                  _: &mut Window,
                                  cx: &mut Context<Self>| {
                                this.launch_in_private(&private_app, cx);
                            },
                        ))
                        .child(svg_icon(IC_ARROW_LEFT, 13., p.text_muted))
                        .child(div().text_size(px(12.5)).text_color(rgb(p.text)).child(
                            win_locale::t("新建 InPrivate 窗口(I)", "New InPrivate window (I)"),
                        )),
                );
            }
        } else {
            right = right.child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(p.text_muted))
                    .child(win_locale::t(
                        "选择左侧结果以查看详情和操作",
                        "Select a result on the left to see details and actions",
                    )),
            );
        }
        let mut results = v_flex().flex_1().min_h_0().w_full().child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .gap(px(20.))
                .px(px(45.))
                .pt(px(24.))
                .pb(px(16.))
                .child(left)
                .child(right),
        );
        if self.search_index_off {
            results = results.child(self.render_search_index_bar(cx));
        }
        results.into_any_element()
    }
    fn render_bottom_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let account_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if this.popup == Popup::Account {
                    this.popup = Popup::None;
                    this.collapse_account_overflow();
                } else {
                    this.popup = Popup::Account;
                    this.expand_account_overflow(cx);
                }
                this.view_menu_open = false;
                this.pin_menu = None;
                cx.notify();
            },
        );
        let phone_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.open_phone_link(cx);
            },
        );
        let settings_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.open_settings_page("home", cx);
            },
        );
        let power_click = cx.listener(
            |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.collapse_account_overflow();
                this.popup = if this.popup == Popup::Power {
                    Popup::None
                } else {
                    Popup::Power
                };
                this.view_menu_open = false;
                this.pin_menu = None;
                cx.notify();
            },
        );
        let account_avatar = self.account_avatar_element(false);
        h_flex()
            .w_full()
            .h(px(START_FOOTER_HEIGHT))
            .pl(px(73.))
            .pr(px(62.))
            .gap(px(0.))
            .items_center()
            .border_t_1()
            .border_color(themed_rgba(0xffffff0a))
            .child(
                h_flex()
                    .id("account-button")
                    .h(px(40.))
                    .pr(px(10.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(account_click)
                    .child(account_avatar)
                    .child(
                        div()
                            .max_w(px(190.))
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(self.user_name.clone()),
                    ),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .id("phone-link-button")
                    .w(px(34.))
                    .h(px(34.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(phone_click)
                    .child(svg_icon(IC_PHONE_LINK, 16., p.text)),
            )
            .child(div().w(px(4.)))
            .child(
                h_flex()
                    .id("settings-button")
                    .w(px(34.))
                    .h(px(34.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(settings_click)
                    .child(svg_icon(IC_SETTINGS, 16., p.text)),
            )
            .child(div().w(px(4.)))
            .child(
                h_flex()
                    .id("power-button")
                    .w(px(34.))
                    .h(px(34.))
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff12)))
                    .on_click(power_click)
                    .child(svg_icon(IC_POWER, 16., p.text)),
            )
    }
    fn render_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.popup == Popup::None {
            return None;
        }
        let p = self.palette;
        let popup_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2b2b2b),
            SurfaceMode::Translucent => themed_rgba(0x2a2f36f5),
        };
        if self.popup == Popup::Account {
            let account_avatar = self.account_avatar_element(true);
            let signout_click = cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.execute_power_action(power::PowerAction::SignOut, cx);
                },
            );
            // Local accounts have no Microsoft identity, OneDrive quota or
            // M365 subscription. Showing the Microsoft brand/promo rows made
            // every row read "无法加载" on local Win10 accounts, so use the
            // compact local-account flyout instead.
            if self.account_email.is_none() {
                let settings_click = cx.listener(
                    |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                        this.popup = Popup::None;
                        this.collapse_account_overflow();
                        this.open_settings_page("account", cx);
                    },
                );
                let panel = v_flex()
                    .id("account-popup")
                    .absolute()
                    .left(px(if self.account_gutter_px > 0 { 0. } else { 12. }))
                    .bottom(px(66.))
                    .w(px(360.))
                    .p(px(12.))
                    .gap(px(4.))
                    .rounded(px(8.))
                    .bg(popup_bg)
                    .border_1()
                    .border_color(themed_rgba(0xffffff1f))
                    .occlude()
                    .child(
                        h_flex()
                            .w_full()
                            .h(px(30.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(p.text))
                                    .child(win_locale::t("本地帐户", "Local account")),
                            )
                            .child(
                                h_flex()
                                    .id("account-popup-signout")
                                    .h(px(26.))
                                    .px(px(8.))
                                    .items_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                                    .on_click(signout_click)
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(rgb(p.text))
                                            .child(win_locale::t("注销", "Sign out")),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .pt(px(8.))
                            .pb(px(10.))
                            .gap(px(12.))
                            .items_center()
                            .child(account_avatar)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .w_full()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(16.))
                                            .text_color(rgb(p.text))
                                            .child(self.user_name.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("account-popup-local-settings-link")
                                            .text_size(px(11.5))
                                            .text_color(themed_rgb(0x4cc2ff))
                                            .cursor_pointer()
                                            .hover(|s| s.text_color(themed_rgb(0x8ad8ff)))
                                            .on_click(settings_click)
                                            .child(win_locale::t(
                                                "更改帐户设置",
                                                "Change account settings",
                                            )),
                                    ),
                            ),
                    );
                return Some(panel.into_any_element());
            }
            let msa_click = cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.open_settings_page("account", cx);
                },
            );
            let m365_click = cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.popup = Popup::None;
                    this.collapse_account_overflow();
                    cx.notify();
                    let url = "https://account.microsoft.com/services";
                    std::thread::spawn(move || {
                        let _ = win_sysinfo::open_path(Path::new(url));
                    });
                },
            );
            let cloud_click = cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.popup = Popup::None;
                    this.collapse_account_overflow();
                    cx.notify();
                    let url = "https://onedrive.live.com";
                    std::thread::spawn(move || {
                        let _ = win_sysinfo::open_path(Path::new(url));
                    });
                },
            );
            let benefits_click = cx.listener(
                |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.popup = Popup::None;
                    this.collapse_account_overflow();
                    cx.notify();
                    let url = "https://account.microsoft.com/rewards";
                    std::thread::spawn(move || {
                        let _ = win_sysinfo::open_path(Path::new(url));
                    });
                },
            );
            let cloud_ready = std::env::var("OneDrive")
                .ok()
                .is_some_and(|path| !path.trim().is_empty());
            let mut panel = v_flex()
                .id("account-popup")
                .absolute()
                .left(px(if self.account_gutter_px > 0 { 0. } else { 12. }))
                .bottom(px(66.))
                .w(px(360.))
                .p(px(12.))
                .gap(px(4.))
                .rounded(px(8.))
                .bg(popup_bg)
                .border_1()
                .border_color(themed_rgba(0xffffff1f))
                .occlude();
            // Microsoft brand row with the four-colour square mark and sign out.
            panel = panel
                .child(
                    h_flex()
                        .w_full()
                        .h(px(30.))
                        .items_center()
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .w(px(14.))
                                .flex_wrap()
                                .gap(px(1.))
                                .child(
                                    v_flex()
                                        .gap(px(1.))
                                        .child(div().w(px(6.)).h(px(6.)).bg(themed_rgb(0xf25022)))
                                        .child(div().w(px(6.)).h(px(6.)).bg(themed_rgb(0x00a4ef))),
                                )
                                .child(
                                    v_flex()
                                        .gap(px(1.))
                                        .child(div().w(px(6.)).h(px(6.)).bg(themed_rgb(0x7fba00)))
                                        .child(div().w(px(6.)).h(px(6.)).bg(themed_rgb(0xffb900))),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(p.text))
                                .child("Microsoft"),
                        )
                        .child(
                            h_flex()
                                .id("account-popup-signout")
                                .h(px(26.))
                                .px(px(8.))
                                .items_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(themed_rgba(0xffffff14)))
                                .on_click(signout_click)
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(rgb(p.text))
                                        .child(win_locale::t("注销", "Sign out")),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .pt(px(8.))
                        .pb(px(10.))
                        .gap(px(12.))
                        .items_center()
                        .child(account_avatar)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(16.))
                                        .text_color(rgb(p.text))
                                        .child(self.user_name.clone()),
                                )
                                .when_some(self.account_email.clone(), |d, email| {
                                    d.child(
                                        div()
                                            .w_full()
                                            .truncate()
                                            .text_size(px(11.5))
                                            .text_color(rgb(p.text_muted))
                                            .child(email),
                                    )
                                })
                                .child(
                                    div()
                                        .id("account-popup-msa-link")
                                        .text_size(px(11.5))
                                        .text_color(themed_rgb(0x4cc2ff))
                                        .cursor_pointer()
                                        .hover(|s| s.text_color(themed_rgb(0x8ad8ff)))
                                        .on_click(msa_click)
                                        .child(win_locale::t(
                                            "我的 Microsoft 帐户",
                                            "My Microsoft account",
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(1.))
                        .my(px(4.))
                        .bg(themed_rgba(0xffffff12)),
                )
                .child(
                    h_flex()
                        .id("account-popup-m365")
                        .w_full()
                        .h(px(38.))
                        .px(px(4.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff12)))
                        .on_click(m365_click)
                        .child(
                            div()
                                .w(px(16.))
                                .h(px(16.))
                                .rounded(px(3.))
                                .bg(themed_rgb(0x8b5cf6)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(rgb(p.text))
                                .child("Microsoft 365"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(p.text_muted))
                                .child(win_locale::t("获取 M365", "Get Microsoft 365")),
                        ),
                )
                .child(
                    h_flex()
                        .id("account-popup-cloud")
                        .w_full()
                        .h(px(38.))
                        .px(px(4.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff12)))
                        .on_click(cloud_click)
                        .child(
                            div()
                                .w(px(16.))
                                .h(px(16.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(rgb(p.text_muted)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(rgb(p.text))
                                .child(win_locale::t("云存储空间", "Cloud storage")),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(p.text_muted))
                                .child(if cloud_ready {
                                    win_locale::t("打开 OneDrive", "Open OneDrive")
                                } else {
                                    win_locale::t("无法加载", "Unable to load")
                                }),
                        ),
                )
                .child(
                    h_flex()
                        .id("account-popup-benefits")
                        .w_full()
                        .h(px(32.))
                        .pt(px(4.))
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff10)))
                        .on_click(benefits_click)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(themed_rgb(0x4cc2ff))
                                .child(win_locale::t("查看我的福利", "View my benefits")),
                        ),
                );
            return Some(panel.into_any_element());
        }

        let rows = [
            (
                "power-lock-item",
                IC_LOCK,
                win_locale::t("锁定", "Lock"),
                power::PowerAction::Lock,
            ),
            (
                "power-sleep-item",
                IC_MOON,
                win_locale::t("睡眠", "Sleep"),
                power::PowerAction::Sleep,
            ),
            (
                "power-shutdown-item",
                IC_SHUTDOWN,
                win_locale::t("关机", "Shut down"),
                power::PowerAction::ShutDown,
            ),
            (
                "power-restart-item",
                IC_RESTART,
                win_locale::t("重启", "Restart"),
                power::PowerAction::Restart,
            ),
        ];
        let mut panel = v_flex()
            .id("power-popup")
            .absolute()
            .right(px(18.))
            .bottom(px(68.))
            .w(px(100.))
            .p(px(5.))
            .gap(px(1.))
            .rounded(px(8.))
            .bg(popup_bg)
            .border_1()
            .border_color(themed_rgba(0xffffff1f))
            .occlude();
        for (id, icon, label, action) in rows {
            let click = cx.listener(
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    this.execute_power_action(action, cx);
                },
            );
            panel = panel.child(
                h_flex()
                    .id(id)
                    .w_full()
                    .h(px(31.))
                    .px(px(7.))
                    .gap(px(8.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0x26ffffff)))
                    .on_click(click)
                    .child(svg_icon(icon, 14., p.text))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(label),
                    ),
            );
        }
        Some(panel.into_any_element())
    }
    fn render_pin_ghost(&self) -> Option<AnyElement> {
        let drag = self.pin_drag.filter(|drag| drag.active)?;
        let entries = self.pinned_entries();
        let PinnedEntry::App(app) = entries.get(drag.source)? else {
            return None;
        };
        let p = self.palette;
        let x = (drag.pointer.x / px(1.0) - 44.0).clamp(4.0, START_WIDTH - 92.0);
        let y = (drag.pointer.y / px(1.0) - 36.0).clamp(4.0, self.panel_height - 84.0);
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(88.))
                .h(px(76.))
                .child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .top(px(5.))
                        .w(px(88.))
                        .h(px(76.))
                        .rounded(px(10.))
                        .bg(themed_rgba(0x00000066)),
                )
                .child(
                    v_flex()
                        .relative()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap(px(5.))
                        .rounded(px(8.))
                        .bg(themed_rgba(0x2b3038f7))
                        .border_1()
                        .border_color(rgb(p.accent))
                        .child(self.app_icon_element(app, 30))
                        .child(
                            div()
                                .w_full()
                                .px(px(4.))
                                .text_center()
                                .text_size(px(11.5))
                                .text_color(rgb(p.text))
                                .truncate()
                                .child(truncate_chars(&app.name, 12)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_drag_scroll_indicator(&self) -> Option<AnyElement> {
        if !self.pin_drag.is_some_and(|drag| drag.active) {
            return None;
        }
        let bounds = self.home_scroll.bounds();
        let max = (self.home_scroll.max_offset().y / px(1.0)).max(0.0);
        let view_height = bounds.size.height / px(1.0);
        if max <= 0.5 || view_height <= 0.0 {
            return None;
        }
        let offset = (-self.home_scroll.offset().y / px(1.0)).clamp(0.0, max);
        let content_height = view_height + max;
        let thumb_height = (view_height * view_height / content_height).max(28.0);
        let travel = (view_height - thumb_height).max(1.0);
        let top = bounds.origin.y / px(1.0) + 4.0 + (offset / max) * travel;
        let left = ((bounds.origin.x + bounds.size.width) / px(1.0) - 8.0).min(START_WIDTH - 6.0);
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(4.))
                .h(px(thumb_height))
                .rounded(px(2.))
                .bg(themed_rgba(0xffffff55))
                .into_any_element(),
        )
    }

    fn render_pin_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.pin_menu.as_ref()?;
        let p = self.palette;
        let x = (menu.position.x / px(1.0)).clamp(8.0, START_WIDTH - 198.0);
        let y = (menu.position.y / px(1.0)).clamp(8.0, (self.panel_height - 568.0).max(8.0));
        let popup_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x2b2b2b),
            SurfaceMode::Translucent => themed_rgba(0x2a2f36f5),
        };
        let app = menu.app.clone();
        let pinned = self.is_pinned(&app.path);
        let visible: Vec<PathBuf> = self.pinned_pin_tokens();
        let pin_index = visible.iter().position(|path| path == &app.path);
        let taskbar_pin = library::taskbar_pinned_shortcut_for(&app);
        let toggle_path = app.path.clone();
        let toggle_name = app.name.clone();
        let menu_width = 190.0f32;
        let sep = || {
            div()
                .w_full()
                .h(px(1.))
                .my(px(4.))
                .mx(px(6.))
                .bg(themed_rgba(0xffffff14))
        };
        let mut panel = v_flex()
            .id("pin-context-menu")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(menu_width))
            .p(px(5.))
            .gap(px(1.))
            .rounded(px(8.))
            .bg(popup_bg)
            .border_1()
            .border_color(themed_rgba(0xffffff1f))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.pin_menu = None;
                cx.notify();
            }));
        if pinned {
            let can_left = pin_index.is_some_and(|index| index > 0);
            let can_right = pin_index.is_some_and(|index| index + 1 < visible.len());
            let left_row = h_flex()
                .id("pin-menu-left")
                .w_full()
                .h(px(32.))
                .px(px(10.))
                .gap(px(10.))
                .items_center()
                .rounded(px(4.));
            panel = panel.child(if can_left {
                let path = app.path.clone();
                left_row
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                            this.move_pinned(&path, -1, cx);
                        },
                    ))
                    .child(svg_icon(IC_ARROW_LEFT, 14., p.text))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(win_locale::tr("左移")),
                    )
            } else {
                left_row
                    .opacity(0.42)
                    .child(svg_icon(IC_ARROW_LEFT, 14., p.text_muted))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr("左移")),
                    )
            });
            let right_row = h_flex()
                .id("pin-menu-right")
                .w_full()
                .h(px(32.))
                .px(px(10.))
                .gap(px(10.))
                .items_center()
                .rounded(px(4.));
            panel = panel.child(if can_right {
                let path = app.path.clone();
                right_row
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                            this.move_pinned(&path, 1, cx);
                        },
                    ))
                    .child(svg_icon(IC_ARROW_RIGHT, 14., p.text))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(win_locale::tr("右移")),
                    )
            } else {
                right_row
                    .opacity(0.42)
                    .child(svg_icon(IC_ARROW_RIGHT, 14., p.text_muted))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr("右移")),
                    )
            });
            if pin_index.is_some() {
                let folder_app = app.clone();
                panel = panel.child(
                    h_flex()
                        .id("pin-menu-create-folder")
                        .w_full()
                        .h(px(32.))
                        .px(px(10.))
                        .gap(px(10.))
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff14)))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                                this.create_folder_from_app(&folder_app, cx);
                            },
                        ))
                        .child(svg_icon(IC_FOLDER_PLUS, 14., p.text))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(p.text))
                                .child(win_locale::tr("创建新的应用文件夹")),
                        ),
                );
            }
            panel = panel.child(
                h_flex()
                    .id("pin-menu-toggle")
                    .w_full()
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                            this.toggle_pin_for(toggle_path.clone(), &toggle_name, cx);
                        },
                    ))
                    .child(svg_icon(IC_PIN_OFF, 14., p.text))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(win_locale::t("从“开始”屏幕取消固定", "Unpin from Start")),
                    ),
            );
        } else {
            panel = panel.child(
                h_flex()
                    .id("pin-menu-toggle")
                    .w_full()
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                            this.toggle_pin_for(toggle_path.clone(), &toggle_name, cx);
                        },
                    ))
                    .child(svg_icon(IC_PIN_OFF, 14., p.text))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(win_locale::t("固定到“开始”屏幕", "Pin to Start")),
                    ),
            );
        }
        let manage_app = app.clone();
        panel = panel.child(sep()).child(
            h_flex()
                .id("pin-menu-manage")
                .w_full()
                .h(px(32.))
                .px(px(10.))
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(themed_rgba(0xffffff14)))
                .on_click(cx.listener(
                    move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                        this.pin_menu = None;
                        this.open_settings_page("apps", cx);
                        let _ = &manage_app;
                    },
                ))
                .child(
                    div()
                        .pl(px(24.))
                        .text_size(px(12.))
                        .text_color(rgb(p.text))
                        .child(win_locale::tr("管理")),
                ),
        );
        let prop_app = app.clone();
        panel = panel.child(
            h_flex()
                .id("pin-menu-properties")
                .w_full()
                .h(px(32.))
                .px(px(10.))
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(themed_rgba(0xffffff14)))
                .on_click(cx.listener(
                    move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                        this.show_app_properties(&prop_app, cx);
                    },
                ))
                .child(
                    div()
                        .pl(px(24.))
                        .text_size(px(12.))
                        .text_color(rgb(p.text))
                        .child(win_locale::tr("属性")),
                ),
        );
        if let Some(_shortcut) = taskbar_pin {
            let taskbar_app = app.clone();
            panel = panel.child(sep()).child(
                h_flex()
                    .id("pin-menu-unpin-taskbar")
                    .w_full()
                    .h(px(32.))
                    .px(px(10.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(themed_rgba(0xffffff14)))
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                            this.unpin_from_taskbar(&taskbar_app, cx);
                        },
                    ))
                    .child(svg_icon(IC_PIN_OFF, 14., p.text))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(p.text))
                            .child(win_locale::t("从任务栏取消固定", "Unpin from taskbar")),
                    ),
            );
        }
        Some(panel.into_any_element())
    }
}

impl Render for StartMenuApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let root_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x202020),
            SurfaceMode::Translucent => themed_rgba(0x1e2226f0),
        };
        let body = if self.search_mode || !self.query.trim().is_empty() {
            self.render_search_results(cx)
        } else {
            self.render_home(cx)
        };
        let view_menu = self.render_view_menu(cx);
        let popup = self.render_popup(cx);
        let pin_menu = self.render_pin_menu(cx);
        let pin_ghost = self.render_pin_ghost();
        let drag_scroll_indicator = self.render_drag_scroll_indicator();
        let panel_offset = if self.account_gutter_px > 0 {
            ACCOUNT_FLYOUT_OVERFLOW
        } else {
            0.0
        };
        let popup_is_outer = self.account_gutter_px > 0 && self.popup == Popup::Account;
        let (outer_popup, panel_popup) = if popup_is_outer {
            (popup, None)
        } else {
            (None, popup)
        };
        let panel = v_flex()
            .id("start-panel")
            .relative()
            .font(winui_core::native_ui_font())
            .flex_shrink_0()
            .w(px(START_WIDTH))
            .h_full()
            .when(panel_offset > 0.0, |d| d.ml(px(panel_offset)))
            .overflow_hidden()
            .rounded(px(START_RADIUS))
            .bg(root_bg)
            .track_focus(&self.focus_handle)
            .capture_key_down(cx.listener(
                |this: &mut Self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>| {
                    if this.popup != Popup::None || this.pin_menu.is_some() || this.view_menu_open {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "down" => {
                            if this.selection_len() > 0 {
                                this.move_selection(1, cx);
                                cx.stop_propagation();
                            }
                        }
                        "up" if this.selection_len() > 0 => {
                            this.move_selection(-1, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                },
            ))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.update_pin_drag(event.position, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_pin_drag(cx);
                }),
            )
            .on_key_down(cx.listener(
                |this: &mut Self,
                 event: &KeyDownEvent,
                 window: &mut Window,
                 cx: &mut Context<Self>| {
                    if event.keystroke.key != "escape" {
                        return;
                    }
                    if this.view_menu_open {
                        this.view_menu_open = false;
                        cx.notify();
                        cx.stop_propagation();
                    } else if this.pin_menu.take().is_some() {
                        cx.notify();
                        cx.stop_propagation();
                    } else if this.popup != Popup::None {
                        this.popup = Popup::None;
                        this.collapse_account_overflow();
                        cx.notify();
                        cx.stop_propagation();
                    } else if !this.query.is_empty() {
                        // `InputState::set_value` does not emit `InputEvent::Change`
                        // for programmatic edits, so keep the mirror field in sync here.
                        this.query.clear();
                        this.popup = Popup::None;
                        this.selected_index = None;
                        this.list_scroll.set_offset(Point {
                            x: px(0.),
                            y: px(0.),
                        });
                        let input = this.search.clone();
                        input.update(cx, |input, cx| input.set_value("", window, cx));
                        cx.notify();
                        cx.stop_propagation();
                    } else if this.category_filter.take().is_some()
                        || this.open_folder.take().is_some()
                    {
                        cx.notify();
                        cx.stop_propagation();
                    } else if this.search_mode {
                        this.search_mode = false;
                        cx.notify();
                        cx.stop_propagation();
                    } else {
                        this.search_mode = false;
                        if this.tray_mode {
                            win_sysinfo::shell_host::hide_process_window();
                        } else if !this.stay_open {
                            window.remove_window();
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }
                },
            ))
            .child(self.render_search_bar(cx))
            .child(div().w_full().h(px(1.)).bg(themed_rgba(0xffffff0d)))
            .child(body)
            .child(self.render_bottom_bar(cx))
            .when_some(view_menu, |d, menu| d.child(menu))
            .when_some(pin_menu, |d, menu| d.child(menu))
            .when_some(drag_scroll_indicator, |d, bar| d.child(bar))
            .when_some(pin_ghost, |d, ghost| d.child(ghost))
            .when_some(panel_popup, |d, popup| d.child(popup));
        let mut root = div()
            .id("start-root")
            .relative()
            .size_full()
            // When the account flyout expands the live window leftwards,
            // paint the gutter with the Start surface color; otherwise the
            // unpainted native frame shows through as white bars in dark mode.
            .when(panel_offset > 0.0, |d| d.bg(root_bg))
            .child(panel);
        if let Some(popup) = outer_popup {
            root = root.child(popup);
        }
        root
    }
}
fn parse_args() -> Result<StartOptions, String> {
    let args: Vec<String> = win_sysinfo::app_args();
    let mut options = StartOptions::default();
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--all-apps" => options.initial_view = Some(AllAppsView::List),
            "--view" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(win_locale::tr("--view 需要 categories|grid|list").to_string());
                };
                let Some(view) = AllAppsView::parse(value) else {
                    return Err(win_locale::tr_format!("--view 无效视图：{value}"));
                };
                options.initial_view = Some(view);
            }
            "--search" => options.start_search = true,
            "--stay-open" => options.stay_open = true,
            "--tray" => options.tray_mode = true,
            "--no-tray-icon" => options.no_tray_icon = true,
            "--hidden" => {
                options.tray_mode = true;
                options.start_hidden = true;
            }
            "--query" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(win_locale::tr("--query 需要一个搜索关键词").to_string());
                };
                options.initial_query = value.clone();
            }
            "--monitor" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(
                        win_locale::tr("--monitor 需要 left,top,right,bottom,scale").to_string()
                    );
                };
                let parts: Vec<&str> = value.split(',').collect();
                if parts.len() != 5 {
                    return Err(win_locale::tr_format!("--monitor 格式错误：{value}"));
                }
                let parse_i = |s: &str| {
                    s.trim()
                        .parse::<i32>()
                        .map_err(|_| win_locale::tr_format!("--monitor 数值错误：{s}"))
                };
                let left = parse_i(parts[0])?;
                let top = parse_i(parts[1])?;
                let right = parse_i(parts[2])?;
                let bottom = parse_i(parts[3])?;
                let scale = parts[4]
                    .trim()
                    .parse::<f32>()
                    .map_err(|_| win_locale::tr_format!("--monitor 缩放错误：{}", parts[4]))?;
                if right <= left || bottom <= top || !scale.is_finite() || scale <= 0.25 {
                    return Err(win_locale::tr_format!("--monitor 无效范围：{value}"));
                }
                options.monitor = Some((left, top, right, bottom, scale));
            }
            "--help" | "-h" => {
                println!(
                    "{}",
                    win_locale::tr_format!("win-shell.exe start — 开始菜单")
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "用法: win-shell.exe start [--all-apps] [--view categories|grid|list] [--search] [--query <关键词>] [--stay-open] [--tray] [--hidden] [--monitor left,top,right,bottom,scale]"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --all-apps   以列表视图打开内联“全部”区（历史参数兼容）"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --view       指定“全部”区初始视图：categories / grid / list"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!("  --search     直接打开搜索页（任务栏搜索按钮形态）")
                );
                println!(
                    "{}",
                    win_locale::tr_format!("  --stay-open  保持窗口打开（不因失焦或 Esc 关闭）")
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --tray       托盘常驻模式：Win 键切换显示/隐藏，失焦或 Esc 隐藏窗口，托盘菜单可退出"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --no-tray-icon  配合 --tray：不注册独立通知区图标（由 win-shell-host 管理开始菜单时使用）"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --hidden     等同 --tray 且启动后立即隐藏窗口（登录自启形态）"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  --monitor    按指定任务栏显示器定位：底部居中、紧贴任务栏"
                    )
                );
                println!("{}", win_locale::tr_format!("环境变量:"));
                println!(
                    "{}",
                    win_locale::tr_format!("  WIN_SHELL_SURFACE=solid|translucent  覆盖材质策略")
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  WIN_SHELL_START_MENU_DIRS=<dir1;dir2> 覆盖开始菜单快捷方式目录"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  WIN_SHELL_START_PINS=<file>          覆盖已固定布局文件路径"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  WIN_SHELL_START_FOLDERS=<file>       覆盖开始菜单应用文件夹存储路径"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  WIN_SHELL_START_VIEW=grid|list|categories 覆盖全部区视图"
                    )
                );
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "  WIN_SHELL_START_VIEW_FILE=<file>     覆盖视图持久化文件路径"
                    )
                );
                return Ok(StartOptions::default());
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

/// Claims the session-wide tray-resident Start slot. A second `--tray` launch
/// (for example the host's click fallback racing the logon prewarm) must not
/// create a duplicate hidden window, duplicate icon worker, or duplicate
/// keyboard/mouse hooks; the caller reveals the existing instance instead.
fn acquire_start_tray_mutex() -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "Local\\WinShellRsStartTray\0".encode_utf16().collect();
    unsafe {
        match CreateMutexW(None, true, windows::core::PCWSTR(name.as_ptr())) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(handle);
                    false
                } else {
                    // Keep the handle open for the lifetime of the process.
                    true
                }
            }
            Err(_) => true,
        }
    }
}

pub fn run() {
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    if win_sysinfo::app_args()
        .iter()
        .any(|arg| arg == "--help" || arg == "-h")
    {
        return;
    }
    if options.tray_mode && !options.stay_open && !acquire_start_tray_mutex() {
        // Another Start tray process already owns the panel (normally the
        // logon prewarm). Its WinShellRsTrayWindow may still be coming up for
        // a few dozen ms; retry the handoff before dropping the request so an
        // immediate click right after sign-in is never lost.
        let wants_search = options.start_search || !options.initial_query.is_empty();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2500);
        loop {
            let handed_off = if wants_search {
                win_sysinfo::shell_host::request_existing_start_search()
            } else {
                win_sysinfo::shell_host::toggle_existing_start_window()
            };
            if handed_off {
                return;
            }
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);

            // Start follows Windows mode (SystemUsesLightTheme), matching the
            // taskbar; on Windows 10 this is dark even when app mode is light.
            let theme = ShellTheme::detect_system_for(BackdropMode::Acrylic);
            let policy = theme.policy;
            let palette = theme.palette;
            winui_core::apply_theme_with(cx, &theme);

            let target_display_id = options.monitor.and_then(|(left, top, right, bottom, _)| {
                // GPUI validates given bounds against the selected display and
                // falls back to its 1536x1095 default when the bounds centre is
                // outside `display_id` (which defaults to the primary display).
                // Match the physical monitor rect to its HMONITOR-backed id.
                win_sysinfo::shell_windows::enumerate_monitors()
                    .into_iter()
                    .find(|monitor| {
                        monitor.rect.left == left
                            && monitor.rect.top == top
                            && monitor.rect.right == right
                            && monitor.rect.bottom == bottom
                    })
                    .map(|monitor| DisplayId::new(monitor.display_id))
            });
            let dock = win_sysinfo::desktop_style::taskbar_dock_edge();
            let panel_height = match options.monitor {
                Some((left, top, right, bottom, scale)) => {
                    win_sysinfo::shell_host::start_menu_logical_height_for_dock(
                        dock, left, top, right, bottom, scale,
                    )
                }
                None => win_sysinfo::shell_windows::enumerate_monitors()
                    .into_iter()
                    .find(|monitor| monitor.primary)
                    .map(|monitor| {
                        let scale = if monitor.dpi > 0 {
                            monitor.dpi as f32 / 96.0
                        } else {
                            1.0
                        };
                        win_sysinfo::shell_host::start_menu_logical_height_for_dock(
                            dock,
                            monitor.rect.left,
                            monitor.rect.top,
                            monitor.rect.right,
                            monitor.rect.bottom,
                            scale,
                        )
                    })
                    .unwrap_or(START_HEIGHT),
            };
            let bounds = match options.monitor {
                Some((left, top, right, bottom, scale)) => {
                    let (x, y) = win_sysinfo::shell_host::start_logical_origin_on_monitor_for_dock(
                        dock, left, top, right, bottom, scale,
                    );
                    Bounds {
                        origin: point(px(x), px(y)),
                        size: size(px(START_WIDTH), px(panel_height)),
                    }
                }
                None => Bounds::centered(None, size(px(START_WIDTH), px(panel_height)), cx),
            };
            let window_background = policy.window_background();
            let tray_mode = options.tray_mode;
            let start_hidden = options.start_hidden;
            let register_tray_icon = !options.no_tray_icon;
            let initial_options = StartOptions {
                initial_view: options.initial_view,
                initial_query: options.initial_query.clone(),
                stay_open: options.stay_open,
                tray_mode: options.tray_mode,
                start_hidden: options.start_hidden,
                no_tray_icon: options.no_tray_icon,
                start_search: options.start_search,
                monitor: options.monitor,
                panel_height,
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id: target_display_id,
                    window_background,
                    kind: WindowKind::PopUp,
                    is_resizable: false,
                    is_minimizable: false,
                    titlebar: Some(TitlebarOptions {
                        title: Some(win_locale::t("开始", "Start").into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let options = StartOptions {
                        initial_view: initial_options.initial_view,
                        initial_query: initial_options.initial_query.clone(),
                        stay_open: initial_options.stay_open,
                        tray_mode: initial_options.tray_mode,
                        start_hidden: initial_options.start_hidden,
                        no_tray_icon: initial_options.no_tray_icon,
                        start_search: initial_options.start_search,
                        monitor: initial_options.monitor,
                        panel_height: initial_options.panel_height,
                    };
                    cx.new(|cx| StartMenuApp::new(window, cx, palette, options))
                },
            )
            .detach_and_log_err(cx);
            if tray_mode {
                // The native window handle exists after `open_window`; the
                // helper thread retries briefly in case GPUI creates it async.
                std::thread::spawn(move || {
                    let mut hwnd = 0isize;
                    for _ in 0..100 {
                        hwnd = win_sysinfo::shell_host::find_process_window();
                        if hwnd != 0 {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    if hwnd == 0 {
                        eprintln!("win-start: tray host could not locate Start window");
                        return;
                    }
                    let _ = win_sysinfo::shell_host::start_shell_host(
                        hwnd,
                        true,
                        register_tray_icon,
                        start_hidden,
                    );
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::is_file_explorer_shortcut;

    #[test]
    fn detects_explorer_shortcut_without_resolvable_target() {
        let lnk = PathBuf::from(r"C:\Users\demo\Start Menu\Programs\File Explorer.lnk");
        assert!(is_file_explorer_shortcut(&lnk, "文件资源管理器"));
        assert!(is_file_explorer_shortcut(&lnk, ""));
        assert!(is_file_explorer_shortcut(
            Path::new(r"C:\temp\文件资源管理器.lnk"),
            "其他名称"
        ));
        assert!(!is_file_explorer_shortcut(
            Path::new(r"C:\temp\Notepad.lnk"),
            "记事本"
        ));
    }
}
