//! Start menu data layer: installed-app discovery, deterministic sorting, search
//! filtering, default pinned selection, and pinned-layout persistence.
//!
//! P3 step 1 intentionally sticks to documented, low-privilege sources: the two
//! Start Menu `Programs` directories (`%APPDATA%` and `%ProgramData%`, overridable
//! with `WIN_SHELL_START_MENU_DIRS` for isolated tests). Packaged UWP/MSIX entries
//! and `shell:AppsFolder` activation land in a later P3 milestone.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Globalization::{CompareStringEx, NORM_IGNORECASE, WideCharToMultiByte};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface as _, PCSTR, PCWSTR};

/// One launchable Start menu entry: either a Win32 shortcut/exe or a packaged
/// (UWP/MSIX) app identified by its AppUserModelId.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartApp {
    pub name: String,
    /// For packaged apps this is the logical pin key `uwp|<aumid>|<name>`.
    pub path: PathBuf,
    pub package_id: Option<String>,
}

impl StartApp {
    pub fn from_path(path: PathBuf) -> Self {
        let mut name = display_name(&path);
        // Windows' own Start menu localizes Explorer's display name; shortcut
        // file stems stay English on disk ("File Explorer.lnk").
        if name.eq_ignore_ascii_case("file explorer") {
            name = "文件资源管理器".to_string();
        }
        Self {
            name,
            path,
            package_id: None,
        }
    }

    pub fn packaged(app_user_model_id: &str, name: &str) -> Self {
        let id = app_user_model_id.trim().to_string();
        let name = name.trim().to_string();
        Self {
            path: PathBuf::from(format!("uwp|{id}|{name}")),
            package_id: Some(id),
            name,
        }
    }

    /// Rehydrates a stored pinned entry; returns `None` when a classic
    /// shortcut/exe no longer exists on disk.
    pub fn from_stored(path: &Path) -> Option<Self> {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix("uwp|") {
            let (id, name) = rest.split_once('|')?;
            return Some(Self {
                name: name.to_string(),
                path: path.to_path_buf(),
                package_id: Some(id.to_string()),
            });
        }
        if path.exists() {
            Some(Self::from_path(path.to_path_buf()))
        } else {
            None
        }
    }

    pub fn package_id(&self) -> Option<&str> {
        self.package_id.as_deref()
    }
}

/// Start Menu `Programs` roots to scan. `WIN_SHELL_START_MENU_DIRS` (semicolon
/// separated) overrides the real per-user + all-users directories for tests.
pub fn start_menu_dirs() -> Vec<PathBuf> {
    if let Ok(raw) = env::var("WIN_SHELL_START_MENU_DIRS") {
        let dirs: Vec<PathBuf> = raw
            .split(';')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(PathBuf::from)
            .collect();
        if !dirs.is_empty() {
            return dirs;
        }
    }
    let mut dirs = Vec::new();
    if let Ok(appdata) = env::var("APPDATA") {
        dirs.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Ok(program_data) = env::var("ProgramData") {
        dirs.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    dirs
}

/// Scans the real Start Menu directories plus `shell:AppsFolder` (packaged
/// UWP/MSIX apps and classic entries), returning a name-deduplicated list
/// sorted by lowercase display name (with the original string as tie-breaker).
pub fn scan_installed_apps() -> Vec<StartApp> {
    let mut apps = scan_apps_in(&start_menu_dirs());
    merge_apps_folder(&mut apps, win_sysinfo::enumerate_apps_folder());
    sort_apps(&mut apps);
    apps
}

/// Merges `shell:AppsFolder` entries into an existing shortcut list. Classic
/// shortcut names win on duplicates; web links and unresolved shell GUID
/// paths are skipped. Packaged apps are stored with a `uwp|` pin key.
pub fn merge_apps_folder(apps: &mut Vec<StartApp>, entries: Vec<win_sysinfo::AppsFolderEntry>) {
    let mut seen: HashSet<String> = apps.iter().map(|app| app.name.to_lowercase()).collect();
    for entry in entries {
        let name = entry.name.trim().to_string();
        let lower = name.to_lowercase();
        let target = entry.target.trim();
        if name.is_empty() || seen.contains(&lower) || is_noise_name(&lower) {
            continue;
        }
        if is_internal_winshell_name(&lower)
            || (lower.starts_with("winshell ") && is_internal_shell_target(Path::new(target)))
        {
            continue;
        }
        if target.starts_with("http://") || target.starts_with("https://") {
            continue;
        }
        if is_utility_filler(Path::new(target), &lower) {
            continue;
        }
        let app = if Path::new(target).exists() {
            StartApp {
                name: name.clone(),
                path: PathBuf::from(target),
                package_id: None,
            }
        } else if looks_like_packaged_id(target) {
            StartApp::packaged(target, &name)
        } else {
            continue;
        };
        seen.insert(lower);
        apps.push(app);
    }
    sort_apps(apps);
}

fn looks_like_packaged_id(target: &str) -> bool {
    let trimmed = target.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 200
        && !trimmed.contains('\\')
        && !trimmed.contains('/')
        && !trimmed.starts_with('{')
        && !trimmed.contains(':')
}

/// Scans explicit roots in priority order. The first entry seen for a given
/// case-insensitive display name wins (per-user shortcuts shadow all-users ones).
pub fn scan_apps_in(dirs: &[PathBuf]) -> Vec<StartApp> {
    const MAX_DEPTH: usize = 8;
    const MAX_FILES: usize = 4000;

    let mut found = Vec::new();
    for dir in dirs {
        collect_shortcuts(dir, 0, MAX_DEPTH, MAX_FILES, &mut found);
    }

    let mut seen = HashSet::new();
    let mut apps: Vec<StartApp> = found
        .into_iter()
        .filter_map(|path| {
            if is_internal_winshell_shortcut(&path) {
                return None;
            }
            let app = StartApp::from_path(path);
            let key = app.name.to_lowercase();
            if app.name.is_empty() || is_noise_name(&key) {
                return None;
            }
            if seen.insert(key) { Some(app) } else { None }
        })
        .collect();
    sort_apps(&mut apps);
    apps
}

fn collect_shortcuts(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    limit: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > max_depth || out.len() >= limit {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = read_dir.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_lowercase());
    for entry in entries {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_shortcuts(&path, depth + 1, max_depth, limit, out);
        } else if meta.is_file() && is_shortcut_file(&path) {
            out.push(path);
        }
    }
}

fn is_shortcut_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "lnk" | "url" | "appref-ms"
            )
        })
}

/// WinShell's own components replace built-in Windows parts (shell, file
/// manager, Start, Task Manager) and must never show up as extra third-party
/// apps in Start's All apps list or search results. Older installers created
/// desktop/Start Menu shortcuts for them; filter those leftovers too.
const INTERNAL_SHORTCUT_NAMES: [&str; 4] = [
    "winshell 文件资源管理器.lnk",
    "winshell 任务管理器.lnk",
    "winshell 开始菜单.lnk",
    "winshell 桌面与任务栏.lnk",
];

fn is_internal_winshell_name(lower_name: &str) -> bool {
    if INTERNAL_SHORTCUT_NAMES.contains(&lower_name) {
        return true;
    }
    let with_ext = format!("{lower_name}.lnk");
    INTERNAL_SHORTCUT_NAMES.contains(&with_ext.as_str())
}

fn is_internal_shell_target(target: &Path) -> bool {
    target
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name.to_ascii_lowercase().as_str(),
                "win-files.exe" | "win-taskmgr.exe" | "win-start.exe" | "win-shell-host.exe"
            )
        })
}

fn is_internal_winshell_shortcut(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = file_name.to_lowercase();
    if !lower.ends_with(".lnk") {
        return false;
    }
    if INTERNAL_SHORTCUT_NAMES.contains(&lower.as_str()) {
        return true;
    }
    lower.starts_with("winshell ")
        && resolve_shortcut_target(path).is_some_and(|target| is_internal_shell_target(&target))
}

/// Shortcut names Windows itself keeps out of the All apps list (uninstallers,
/// readme/help/website/release-note stubs).
fn is_noise_name(lower_name: &str) -> bool {
    const PREFIXES: &[&str] = &["卸载", "uninstall"];
    const EXACT: &[&str] = &["readme", "website", "帮助页面", "release notes"];
    PREFIXES.iter().any(|prefix| lower_name.starts_with(prefix))
        || EXACT.contains(&lower_name)
        || lower_name.ends_with("release notes")
}

/// Human-readable name derived from the shortcut filename.
pub fn display_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_string())
        .unwrap_or_default();
    for suffix in [" - 快捷方式", " - Shortcut"] {
        if let Some(stripped) = stem.strip_suffix(suffix) {
            return stripped.trim().to_string();
        }
    }
    stem
}

/// Sorts by lowercase name, then by original name and full path for stability.
pub fn sort_apps(apps: &mut [StartApp]) {
    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
}

/// Case-insensitive substring filter over app names; empty query returns all.
#[allow(dead_code)]
pub fn filter_apps(apps: &[StartApp], query: &str) -> Vec<StartApp> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return apps.to_vec();
    }
    apps.iter()
        .filter(|app| app.name.to_lowercase().contains(&needle))
        .cloned()
        .collect()
}

/// Ranks search matches the way Windows Start prioritizes the "best match":
/// exact name, prefix, word-boundary match, then plain substring. Ties keep
/// the alphabetical order already established by `sort_apps`.
pub fn rank_search_matches(apps: &[StartApp], query: &str) -> Vec<StartApp> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return apps.to_vec();
    }
    let mut scored: Vec<(u8, usize, StartApp)> = apps
        .iter()
        .enumerate()
        .filter_map(|(index, app)| {
            let lower = app.name.to_lowercase();
            let rank = if lower == needle {
                0
            } else if lower.starts_with(&needle) {
                1
            } else if lower
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|part| !part.is_empty())
                .any(|part| part.starts_with(&needle))
            {
                2
            } else if lower.contains(&needle) {
                3
            } else {
                return None;
            };
            Some((rank, index, app.clone()))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, app)| app).collect()
}

/// GB2312 level-1 Han characters are ordered by pinyin; these are the first
/// GBK code of each initial's block (no I/U/V initials exist in pinyin).
const PINYIN_INITIALS: &[u8] = b"ABCDEFGHJKLMNOPQRSTWXYZ";
const PINYIN_INITIAL_BOUNDARIES: [u16; 23] = [
    0xB0A1, 0xB0C5, 0xB2C1, 0xB4EE, 0xB6EA, 0xB7A2, 0xB8C1, 0xB9FE, 0xBBF7, 0xBFA6, 0xC0AC, 0xC2E8,
    0xC4C3, 0xC5B6, 0xC5BE, 0xC6DA, 0xC8BB, 0xC8F6, 0xCBFA, 0xCDDA, 0xCEF4, 0xD1B9, 0xD4D1,
];

fn is_han(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

/// Pinyin initial for a common Han character. Windows Start groups Chinese
/// app names under their pinyin initial (`便笺` → B, `计算器` → J), not `#`.
fn han_pinyin_initial(ch: char) -> Option<char> {
    if !is_han(ch) || (ch as u32) > 0xFFFF {
        return None;
    }
    let mut gbk = [0u8; 4];
    let written =
        unsafe { WideCharToMultiByte(936, 0, &[ch as u16], Some(&mut gbk), PCSTR::null(), None) };
    if written != 2 {
        return None;
    }
    let code = u16::from_be_bytes([gbk[0], gbk[1]]);
    if code < PINYIN_INITIAL_BOUNDARIES[0] || code > 0xD7F9 {
        return None;
    }
    let mut index = 0usize;
    for (i, boundary) in PINYIN_INITIAL_BOUNDARIES.iter().enumerate() {
        if code >= *boundary {
            index = i;
        } else {
            break;
        }
    }
    Some(PINYIN_INITIALS[index] as char)
}

fn compare_names_zh_cn(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if a.is_empty() || b.is_empty() {
        return a.cmp(b);
    }
    let locale: Vec<u16> = "zh-CN".encode_utf16().chain(std::iter::once(0)).collect();
    let a_wide: Vec<u16> = a.encode_utf16().collect();
    let b_wide: Vec<u16> = b.encode_utf16().collect();
    let result = unsafe {
        CompareStringEx(
            PCWSTR(locale.as_ptr()),
            NORM_IGNORECASE,
            &a_wide,
            &b_wide,
            None,
            None,
            None,
        )
    };
    match result.0 {
        1 => Ordering::Less,
        3 => Ordering::Greater,
        _ => a.cmp(b),
    }
}

/// Native Start menu order inside one initial group: Latin/ASCII names come
/// first in case-insensitive alphabetical order, then Han names follow the
/// Windows zh-CN (pinyin) collation used by Explorer and Start.
fn compare_app_display_order(a: &StartApp, b: &StartApp) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let a_han = a.name.chars().next().is_some_and(is_han);
    let b_han = b.name.chars().next().is_some_and(is_han);
    if a_han != b_han {
        return if a_han {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    if a_han {
        compare_names_zh_cn(&a.name, &b.name)
    } else {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    }
}

/// Group letter used by the All apps list: ASCII letters are upper-cased,
/// Han names use their pinyin initial (matching zh-CN Windows Start), and
/// digits/symbols/unmapped characters fall under `#`.
pub fn app_group_key(app: &StartApp) -> char {
    app.name
        .chars()
        .next()
        .map(|ch| {
            let upper = ch.to_uppercase().next().unwrap_or(ch);
            if upper.is_ascii_uppercase() {
                upper
            } else {
                han_pinyin_initial(ch).unwrap_or('#')
            }
        })
        .unwrap_or('#')
}

/// Groups apps by their initial letter (`#` sorts before A–Z) and applies the
/// fixed native order inside each group, so grid columns and list rows flow
/// downward in the same order as Windows Start even when the input came from
/// an unsorted cache.
pub fn group_apps_by_initial(apps: &[StartApp]) -> Vec<(char, Vec<StartApp>)> {
    let mut grouped: std::collections::BTreeMap<char, Vec<StartApp>> =
        std::collections::BTreeMap::new();
    for app in apps {
        grouped
            .entry(app_group_key(app))
            .or_default()
            .push(app.clone());
    }
    grouped
        .into_iter()
        .map(|(key, mut members)| {
            members.sort_by(|a, b| {
                compare_app_display_order(a, b)
                    .then_with(|| a.name.cmp(&b.name))
                    .then_with(|| a.path.cmp(&b.path))
            });
            (key, members)
        })
        .collect()
}

/// Curated pin order mirroring the built-in apps Windows 11 pins on a clean
/// install (Edge / Word / Excel / PowerPoint / Store / Photos / Settings /
/// Calculator / Notepad / Paint / Snipping Tool / Terminal / Clock / Media
/// Player / Camera / Phone Link / Security / Sticky Notes). Exact
/// (case-insensitive) name matches win; English/Chinese aliases resolve on
/// both zh-CN and en-US installs. Third-party apps are never pinned by
/// default — the user pins those explicitly from All Apps.
const CURATED_NAMES: &[&[&str]] = &[
    &["microsoft edge", "edge"],
    &["word", "microsoft word"],
    &["excel", "microsoft excel"],
    &["powerpoint", "microsoft powerpoint"],
    &["microsoft store"],
    &["文件资源管理器", "file explorer"],
    &["设置", "settings"],
    &["照片", "photos"],
    &["记事本", "notepad"],
    &["计算器", "calculator"],
    &["终端", "terminal", "windows terminal"],
    &["画图", "paint"],
    &["截图工具", "snipping tool"],
    &["时钟", "clock"],
    &["媒体播放器", "media player", "windows media player"],
    &["相机", "camera"],
    &["手机连接", "phone link"],
    &["windows 安全中心", "windows security"],
    &["便笺", "sticky notes"],
    &["快速助手", "quick assist"],
    &["outlook", "microsoft outlook"],
    &["regions", "solitaire", "纸牌"],
    &["xbox"],
];

/// Native Windows 11 (24H2+) clean-install pinned order. Exact name matches
/// with English/Chinese aliases; apps not installed are skipped without
/// pulling in unrelated replacements. Used when no native layout snapshot was
/// captured before shell takeover (for example upgrades on a machine that
/// already runs WinShell).
const NATIVE_DEFAULT_NAMES: &[&[&str]] = &[
    &["microsoft edge", "edge"],
    &["microsoft store"],
    &["照片", "photos"],
    &["设置", "settings"],
    &["计算器", "calculator"],
    &["画图", "paint"],
    &["电影和电视", "movies & tv", "movies and tv"],
    &["文件资源管理器", "file explorer"],
    &["记事本", "notepad"],
    &["终端", "terminal", "windows terminal"],
    &["截图工具", "snipping tool"],
    &["相机", "camera"],
    &["时钟", "clock"],
    &["媒体播放器", "media player", "windows media player"],
];

/// Default capped at the native 18-slot grid (three rows of six tiles).
pub const DEFAULT_PIN_LIMIT: usize = 18;

/// Names that the pre-alignment default pin generator could have selected
/// automatically (it filled up to 60 slots from `CURATED_NAMES` and then the
/// whole Start Menu alphabetically). Only a store whose every entry belongs to
/// this set is treated as auto-generated and migrated to the clean built-in
/// defaults; any user-pinned third-party entry marks the store as custom and
/// is preserved verbatim.
const LEGACY_AUTO_PIN_NAMES: &[&str] = &[
    "文件资源管理器",
    "file explorer",
    "设置",
    "settings",
    "豆包",
    "microsoft edge",
    "edge",
    "记事本",
    "notepad",
    "计算器",
    "calculator",
    "终端",
    "terminal",
    "windows terminal",
    "画图",
    "paint",
    "照片",
    "photos",
    "截图工具",
    "snipping tool",
    "microsoft store",
    "微信",
    "qq",
    "任务管理器",
    "task manager",
    "命令提示符",
    "command prompt",
    "windows powershell",
    "华为电脑管家",
    "火绒安全软件",
    "图吧工具箱",
    "嘉立创下单助手",
    "网易有道翻译",
    "应用市场",
    "git bash",
    "git gui",
    "nvidia app",
    "trae cn",
    "workbuddy",
    "uu远程",
    "wsl",
    "时钟",
    "clock",
    "日历",
    "calendar",
    "媒体播放器",
    "media player",
    "windows media player",
    "相机",
    "camera",
    "wps office",
    "wps",
    "word",
    "microsoft word",
    "excel",
    "microsoft excel",
    "powerpoint",
    "microsoft powerpoint",
    "visual studio code",
    "vs code",
];

const PIN_STORE_HEADER_V2: &str = "# win-start pinned layout v2 (one shortcut path per line)";
const PIN_STORE_HEADER_V3: &str =
    "# win-start pinned layout v3 (one shortcut path per line, native Windows layout first)";
const NATIVE_LAYOUT_HEADER: &str = "# win-shell native start layout snapshot v1";

fn was_legacy_auto_pin(path: &Path) -> bool {
    let name = display_name(path).to_lowercase();
    LEGACY_AUTO_PIN_NAMES.iter().any(|known| *known == name)
}

/// Filters obvious administrative / vendor-utility shortcuts out of the
/// alphabetical filler (curated pins are chosen before the filler runs).
fn is_utility_filler(path: &Path, lower_name: &str) -> bool {
    const FILLER_NOISE: &[&str] = &[
        "bug report",
        "install manager",
        "hms core",
        "uninstall",
        "release notes",
        "faqs",
        "documentation",
        "install additional",
        "odbc data sources",
        "narrator",
        "magnify",
        "on-screen keyboard",
        "livecaptions",
        "voiceaccess",
        "steps recorder",
        "recoverydrive",
        "vmcreate",
        "security configuration",
        "performance monitor",
        "resource monitor",
        "event viewer",
        "services",
        "system configuration",
        "system information",
        "task scheduler",
        "registry editor",
        "remote desktop",
        "hyper-v",
        "iscsi",
        "print management",
        "memory diagnostics",
        "disk cleanup",
        "dfrgui",
        "character map",
        "component services",
        "computer management",
        "administrative tools",
    ];
    let path_lower = path.to_string_lossy().to_lowercase();
    const SYSTEM_SEGMENTS: &[&str] = &[
        "\\administrative tools\\",
        "\\system tools\\",
        "\\accessibility\\",
    ];
    FILLER_NOISE.iter().any(|noise| lower_name.contains(noise))
        || SYSTEM_SEGMENTS
            .iter()
            .any(|segment| path_lower.contains(segment))
}

/// Picks up to `limit` unique clean-install native Windows pins. No
/// alphabetical filler: apps the user installed are never silently pinned.
pub fn default_pins(apps: &[StartApp], limit: usize) -> Vec<PathBuf> {
    pick_by_aliases(apps, NATIVE_DEFAULT_NAMES, limit.min(DEFAULT_PIN_LIMIT))
}

/// Previous curated v2 defaults. Kept so an unchanged v2 store written by the
/// older WinShell can be recognised and migrated once to the native layout,
/// while genuinely custom stores remain untouched.
fn curated_default_pins(apps: &[StartApp], limit: usize) -> Vec<PathBuf> {
    pick_by_aliases(apps, CURATED_NAMES, limit.min(DEFAULT_PIN_LIMIT))
}

fn pick_by_aliases(apps: &[StartApp], catalog: &[&[&str]], limit: usize) -> Vec<PathBuf> {
    let mut picked: Vec<PathBuf> = Vec::new();
    let mut used: HashSet<PathBuf> = HashSet::new();
    for aliases in catalog {
        if picked.len() >= limit {
            break;
        }
        if let Some(app) = apps.iter().find(|app| {
            let lower = app.name.to_lowercase();
            aliases.iter().any(|alias| lower == *alias)
        }) && used.insert(app.path.clone())
        {
            picked.push(app.path.clone());
        }
    }
    picked
}

/// Snapshot written by the installer before the first shell takeover, holding
/// the original Windows Start pinned tiles in visual order.
pub fn native_layout_snapshot_path() -> PathBuf {
    if let Ok(path) = env::var("WIN_SHELL_START_NATIVE_LAYOUT") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| env::temp_dir())
        .join("win-shell-rs")
        .join("start-native-layout.txt")
}

/// Parses the installer snapshot (`rect|left|top|width|height|name`) into
/// visual row order. Tolerates a UTF-8 BOM, blank lines, and legacy plain
/// `name|<display name>` lines.
pub fn pins_from_native_snapshot(text: &str, apps: &[StartApp], limit: usize) -> Vec<PathBuf> {
    let mut tiles: Vec<(f64, f64, usize, String)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    for (line_index, raw) in text.lines().enumerate() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line == NATIVE_LAYOUT_HEADER {
            continue;
        }
        if let Some(rest) = line.strip_prefix("rect|") {
            let parts: Vec<&str> = rest.splitn(5, '|').collect();
            if parts.len() == 5
                && let (Ok(left), Ok(top)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>())
            {
                let name = parts[4].trim().to_string();
                if !name.is_empty() {
                    tiles.push((top, left, line_index, name));
                }
            }
            continue;
        }
        if let Some(name) = line.strip_prefix("name|") {
            let name = name.trim().to_string();
            if !name.is_empty() {
                plain.push(name);
            }
        }
    }

    let ordered_names: Vec<String> = if !tiles.is_empty() {
        tiles.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let mut row_top = f64::NAN;
        let mut row: Vec<(f64, f64, usize, String)> = Vec::new();
        let mut rows: Vec<Vec<(f64, f64, usize, String)>> = Vec::new();
        for tile in tiles {
            if row.is_empty() || (tile.0 - row_top).abs() <= 20.0 {
                if row.is_empty() {
                    row_top = tile.0;
                }
                row.push(tile);
            } else {
                row.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
                rows.push(std::mem::take(&mut row));
                row_top = tile.0;
                row.push(tile);
            }
        }
        if !row.is_empty() {
            row.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
            rows.push(row);
        }
        rows.into_iter()
            .flat_map(|row| row.into_iter().map(|(_, _, _, name)| name))
            .collect()
    } else {
        plain
    };

    let mut picked = Vec::new();
    let mut used = HashSet::new();
    for name in ordered_names {
        if picked.len() >= limit {
            break;
        }
        let lower = name.to_lowercase();
        let matched = apps
            .iter()
            .find(|app| app.name.to_lowercase() == lower)
            .or_else(|| {
                apps.iter().find(|app| {
                    let app_lower = app.name.to_lowercase();
                    !app_lower.is_empty()
                        && (lower.starts_with(&app_lower) || app_lower.starts_with(&lower))
                })
            });
        if let Some(app) = matched
            && used.insert(app.path.clone())
        {
            picked.push(app.path.clone());
        }
    }
    picked
}

fn native_pins_with_snapshot(
    apps: &[StartApp],
    limit: usize,
    snapshot: Option<&str>,
) -> Vec<PathBuf> {
    if let Some(text) = snapshot {
        let from_snapshot = pins_from_native_snapshot(text, apps, limit);
        if !from_snapshot.is_empty() {
            return from_snapshot;
        }
    }
    default_pins(apps, limit)
}

/// Reimplements the pre-alignment default pin generator exactly (curated
/// names first, then alphabetical apps up to `limit`, skipping utility
/// filler). Needed because a legacy store could contain third-party app names
/// (e.g. "steam") that are not in `LEGACY_AUTO_PIN_NAMES`; the exact output
/// lets us recognise that store as auto-generated without misclassifying a
/// custom layout.
fn legacy_auto_default_pins(apps: &[StartApp], limit: usize) -> Vec<PathBuf> {
    let mut picked: Vec<PathBuf> = Vec::new();
    let mut used: HashSet<PathBuf> = HashSet::new();
    for aliases in CURATED_NAMES {
        if picked.len() >= limit {
            break;
        }
        if let Some(app) = apps.iter().find(|app| {
            let lower = app.name.to_lowercase();
            aliases.iter().any(|alias| lower == *alias)
        }) && used.insert(app.path.clone())
        {
            picked.push(app.path.clone());
        }
    }
    for app in apps {
        if picked.len() >= limit {
            break;
        }
        if is_utility_filler(&app.path, &app.name.to_lowercase()) {
            continue;
        }
        if used.insert(app.path.clone()) {
            picked.push(app.path.clone());
        }
    }
    picked
}

fn looks_like_legacy_auto_store(pins: &[PathBuf], apps: &[StartApp], limit: usize) -> bool {
    if pins.is_empty() {
        return false;
    }
    let legacy = legacy_auto_default_pins(apps, limit);
    if !legacy.is_empty() && pins.iter().all(|path| legacy.contains(path)) {
        return true;
    }
    pins.iter().all(|path| was_legacy_auto_pin(path))
        || (pins.len() > DEFAULT_PIN_LIMIT
            && pins
                .iter()
                .all(|path| apps.iter().any(|app| app.path == *path)))
}

/// Loads the persisted pinned layout, creating clean built-in defaults on
/// first run and migrating a legacy auto-generated store once.
///
/// Stores written before v2 were auto-filled with third-party and alphabetical
/// apps. A legacy store is migrated when it matches the old auto-fill output
/// (or consists solely of known legacy auto-pin names, or exceeds the clean
/// 18-item layout with only installed entries); it is backed up next to the
/// store as `start-pinned.legacy.txt` and replaced with the built-in default
/// pins. Stores containing any custom entry are preserved and re-saved with
/// the v2 header so they are never migrated again.
pub fn load_or_migrate_pinned(store: &Path, apps: &[StartApp], limit: usize) -> Vec<PathBuf> {
    let snapshot = fs::read_to_string(native_layout_snapshot_path()).ok();
    load_or_migrate_pinned_with_snapshot(store, apps, limit, snapshot.as_deref())
}

fn load_or_migrate_pinned_with_snapshot(
    store: &Path,
    apps: &[StartApp],
    limit: usize,
    snapshot: Option<&str>,
) -> Vec<PathBuf> {
    let text = fs::read_to_string(store).unwrap_or_default();
    let is_v3 = text.lines().any(|line| line.trim() == PIN_STORE_HEADER_V3);
    let is_v2 = text.lines().any(|line| line.trim() == PIN_STORE_HEADER_V2);
    let mut pins = load_pinned_from(store);
    let mut needs_save = !store.exists() || pins.is_empty() || !is_v3;
    let native_pins = native_pins_with_snapshot(apps, limit, snapshot);
    let backup_copy = |name: &str| {
        if let Some(parent) = store.parent()
            && !parent.as_os_str().is_empty()
        {
            let _ = fs::create_dir_all(parent);
        }
        let backup = store.with_file_name(name);
        if !backup.exists() {
            let _ = fs::write(&backup, &text);
        }
    };
    if pins.is_empty() {
        pins = native_pins;
        needs_save = true;
    } else if !is_v3 && !is_v2 && looks_like_legacy_auto_store(&pins, apps, limit) {
        backup_copy("start-pinned.legacy.txt");
        pins = native_pins;
        needs_save = true;
    } else if is_v2 && pins == curated_default_pins(apps, limit) && pins != native_pins {
        // v2 shipped WinShell's own curated approximate list. Replace that
        // untouched default once with the original Windows layout (installer
        // snapshot, or clean-install defaults) and keep a backup.
        backup_copy("start-pinned.v2.txt");
        pins = native_pins;
        needs_save = true;
    } else if is_v3
        && pins == default_pins(apps, limit)
        && !native_pins.is_empty()
        && pins != native_pins
    {
        // The fallback clean-install layout was saved before an installer
        // snapshot became available; honour the user's original layout once.
        backup_copy("start-pinned.v3-default.txt");
        pins = native_pins;
        needs_save = true;
    }
    if needs_save {
        let _ = save_pinned_to(store, &pins);
    }
    pins
}

/// Resolves a `.lnk` shortcut to its on-disk target so Start icons can be
/// extracted from the target executable (clean icon, without the shortcut-arrow
/// overlay Windows adds when extracting from the `.lnk` itself).
pub fn resolve_shortcut_target(path: &Path) -> Option<PathBuf> {
    let is_lnk = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"));
    if !is_lnk {
        return None;
    }
    unsafe {
        let co_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let resolved = (|| {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
            let mut buffer = [0u16; 1024];
            link.GetPath(&mut buffer, std::ptr::null_mut(), 0).ok()?;
            let len = buffer
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(buffer.len());
            if len == 0 {
                return None;
            }
            let target = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
            target.exists().then_some(target)
        })();
        if co_init.is_ok() {
            CoUninitialize();
        }
        resolved
    }
}

/// Persisted pinned-layout store. `WIN_SHELL_START_PINS` overrides the default
/// `%LOCALAPPDATA%\win-shell-rs\start-pinned.txt` path for isolated testing.
pub fn pinned_store_path() -> PathBuf {
    if let Ok(path) = env::var("WIN_SHELL_START_PINS") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| env::temp_dir())
        .join("win-shell-rs")
        .join("start-pinned.txt")
}

/// Reads one shortcut path per line; blank lines and `#` comments are ignored.
pub fn load_pinned_from(path: &Path) -> Vec<PathBuf> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(PathBuf::from)
        .filter(|path| seen.insert(path.clone()))
        .collect()
}

/// Writes the pinned layout as one path per line, creating parent directories.
pub fn save_pinned_to(path: &Path, pins: &[PathBuf]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let mut text = String::from(PIN_STORE_HEADER_V3);
    text.push('\n');
    for pin in pins {
        let line = pin.to_string_lossy();
        if !line.trim().is_empty() && !line.contains('\n') && !line.contains('\r') {
            text.push_str(line.trim());
            text.push('\n');
        }
    }
    fs::write(path, text)
}

/// Returns whether `path` is currently pinned.
pub fn is_pinned(pins: &[PathBuf], path: &Path) -> bool {
    pins.iter().any(|pin| pin == path)
}

/// Toggles a pin in place. Returns `true` when the app is now pinned, `false`
/// when it was unpinned. New pins append to the end of the layout.
pub fn toggle_pin(pins: &mut Vec<PathBuf>, path: &Path) -> bool {
    if let Some(index) = pins.iter().position(|pin| pin == path) {
        pins.remove(index);
        false
    } else {
        pins.push(path.to_path_buf());
        true
    }
}

/// Reorders `pins` by dragging `from` onto `to` as indices in the visible
/// pinned list (which omits missing shortcut files). Keeps other entries in
/// their original slots. Returns `true` if the order changed.
pub fn reorder_visible_pins(
    pins: &mut Vec<PathBuf>,
    visible: &[PathBuf],
    from: usize,
    to: usize,
) -> bool {
    if from == to {
        return false;
    }
    let (Some(source), Some(target)) = (visible.get(from), visible.get(to)) else {
        return false;
    };
    let Some(source_index) = pins.iter().position(|pin| pin == source) else {
        return false;
    };
    pins.remove(source_index);
    let Some(target_index) = pins.iter().position(|pin| pin == target) else {
        pins.insert(source_index, source.clone());
        return false;
    };
    let insert_at = if from < to {
        target_index + 1
    } else {
        target_index
    };
    pins.insert(insert_at.min(pins.len()), source.clone());
    true
}

/// Finds the current user's taskbar shortcut matching a Start entry, used by
/// the Start context menu "从任务栏取消固定". Matches by shortcut display name
/// (localized Explorer names included) so unrelated pinned shortcuts are never
/// removed.
pub fn taskbar_pinned_shortcut_for(app: &StartApp) -> Option<PathBuf> {
    let needle = app.name.to_lowercase();
    win_sysinfo::desktop_style::pinned_taskbar_shortcuts()
        .into_iter()
        .find(|path| display_name(path).to_lowercase() == needle)
}

/// Windows 11 26H2 Start "All apps" category order. Categories are derived
/// from real installed entries; unknown apps stay in 其他 rather than being
/// dropped or invented.
pub const APP_CATEGORIES: [&str; 5] = ["高效工作", "其他", "娱乐", "实用程序与工具", "辅助功能"];

pub fn app_category(app: &StartApp) -> &'static str {
    let name = app.name.to_lowercase();
    const ACCESSIBILITY: &[&str] = &[
        "放大镜",
        "讲述人",
        "屏幕键盘",
        "语音访问",
        "实时字幕",
        "辅助功能",
        "轻松使用",
        "magnifier",
        "magnify",
        "narrator",
        "on-screen keyboard",
        "voice access",
        "live captions",
        "accessibility",
        "access",
    ];
    const ENTERTAINMENT: &[&str] = &[
        "wegame",
        "uu远程",
        "xbox",
        "媒体播放器",
        "media player",
        "movies",
        "电影",
        "照片",
        "photos",
        "相机",
        "camera",
        "音乐",
        "music",
        "spotify",
        "steam",
        "游戏",
        "game",
        "酷狗",
        "网易云音乐",
        "爱奇艺",
        "哔哩哔哩",
        "bilibili",
    ];
    const UTILITIES: &[&str] = &[
        "设置",
        "settings",
        "计算器",
        "calculator",
        "记事本",
        "notepad",
        "画图",
        "paint",
        "截图工具",
        "snipping tool",
        "时钟",
        "clock",
        "microsoft store",
        "终端",
        "terminal",
        "powershell",
        "命令提示符",
        "command prompt",
        "控制面板",
        "control panel",
        "任务管理器",
        "task manager",
        "图吧工具箱",
        "嘉立创下单助手",
        "windows 安全中心",
        "windows security",
        "注册表",
    ];
    const PRODUCTIVITY: &[&str] = &[
        "microsoft edge",
        "edge",
        "文件资源管理器",
        "file explorer",
        "豆包",
        "微信",
        "qq",
        "word",
        "microsoft word",
        "excel",
        "microsoft excel",
        "powerpoint",
        "microsoft powerpoint",
        "outlook",
        "microsoft outlook",
        "wps office",
        "wps",
        "teams",
        "便笺",
        "sticky notes",
        "日历",
        "calendar",
    ];
    if ACCESSIBILITY
        .iter()
        .any(|alias| name == *alias || name.contains(alias))
    {
        "辅助功能"
    } else if ENTERTAINMENT
        .iter()
        .any(|alias| name == *alias || name.contains(alias))
    {
        "娱乐"
    } else if UTILITIES
        .iter()
        .any(|alias| name == *alias || name.contains(alias))
    {
        "实用程序与工具"
    } else if PRODUCTIVITY
        .iter()
        .any(|alias| name == *alias || name.contains(alias))
    {
        "高效工作"
    } else {
        "其他"
    }
}

/// Groups every app exactly once into the native category order. Empty
/// categories are omitted.
pub fn group_apps_by_category(apps: &[StartApp]) -> Vec<(&'static str, Vec<StartApp>)> {
    APP_CATEGORIES
        .iter()
        .filter_map(|category| {
            let members: Vec<StartApp> = apps
                .iter()
                .filter(|app| app_category(app) == *category)
                .cloned()
                .collect();
            (!members.is_empty()).then_some((*category, members))
        })
        .collect()
}

/// Current user's display label for the Start menu account button.
pub fn current_user_name() -> String {
    #[link(name = "secur32")]
    unsafe extern "system" {
        fn GetUserNameExW(name_format: u32, name_buffer: *mut u16, size: *mut u32) -> u8;
    }
    // NameDisplay = 3 (secext.h), returns the display name instead of the SAM profile folder.
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    let ok = unsafe { GetUserNameExW(3, buffer.as_mut_ptr(), &mut size) };
    if ok != 0 && size > 0 {
        let len = (size as usize).min(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..len]).trim().to_string();
        if !text.is_empty() {
            return text;
        }
    }
    for key in ["USERNAME", "USER"] {
        if let Ok(name) = env::var(key) {
            let name = name.trim();
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    "本地用户".to_string()
}

/// Reads the signed-in Microsoft account email from the current user's
/// IdentityCRL property keys. Returns `None` for local accounts; never
/// fabricates an address.
pub fn current_account_email() -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    // Automated GUI verification can force the local-account flyout even on a
    // machine signed in with a Microsoft account.
    if env::var("WIN_SHELL_START_TEST_LOCAL_ACCOUNT")
        .map(|value| value == "1")
        .unwrap_or(false)
    {
        return None;
    }
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    };
    struct KeyGuard(HKEY);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
    let subkey: Vec<u16> = "Software\\Microsoft\\IdentityCRL\\UserExtendedProperties"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut handle = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_READ,
            &mut handle,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let _guard = KeyGuard(handle);
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 256];
        let mut name_len = name.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                handle,
                index,
                Some(windows::core::PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let candidate = String::from_utf16_lossy(&name[..name_len as usize]);
        if candidate.contains('@') {
            return Some(candidate);
        }
        index += 1;
    }
}

/// One pinned app folder in the Start pinned grid. A folder is referenced
/// from the pinned layout by the token `folder|<id>`; its members stay in
/// `apps` so the folder renders as one composite tile and survives restarts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppFolder {
    pub id: String,
    pub name: String,
    pub apps: Vec<PathBuf>,
}

const FOLDER_STORE_HEADER: &str = "# WinShell-RS Start folders v1";

/// Persisted Start folder store. `WIN_SHELL_START_FOLDERS` overrides the
/// default `%LOCALAPPDATA%\win-shell-rs\start-folders.txt` for isolated tests.
pub fn folders_store_path() -> PathBuf {
    if let Ok(path) = env::var("WIN_SHELL_START_FOLDERS") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| env::temp_dir())
        .join("win-shell-rs")
        .join("start-folders.txt")
}

/// Pin-store token referencing a folder instead of a single app.
pub fn folder_pin_token(id: &str) -> PathBuf {
    PathBuf::from(format!("folder|{id}"))
}

/// Extracts the folder id from a `folder|<id>` pin-store token.
pub fn folder_id_from_token(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    let id = text.strip_prefix("folder|")?.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Loads folders, ignoring blank lines, comments and malformed rows. Each row
/// is `id<TAB>name<TAB>app...`; duplicate ids and duplicate app paths within a
/// folder are dropped.
pub fn load_folders_from(path: &Path) -> Vec<AppFolder> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut seen_ids = HashSet::new();
    let mut folders = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('\t');
        let id = fields.next().unwrap_or("").trim().to_string();
        let name = fields.next().unwrap_or("").trim().to_string();
        if id.is_empty() || name.is_empty() || !seen_ids.insert(id.clone()) {
            continue;
        }
        let mut seen_apps = HashSet::new();
        let apps = fields
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(PathBuf::from)
            .filter(|app| seen_apps.insert(app.clone()))
            .collect();
        folders.push(AppFolder { id, name, apps });
    }
    folders
}

/// Writes the folder store at `path`, creating parent directories as needed.
/// Tab/newline characters in ids or names are rejected by replacing them with
/// spaces so a corrupted name can never break the row format.
pub fn save_folders_to(path: &Path, folders: &[AppFolder]) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ").trim().to_string();
    let mut text = String::from(FOLDER_STORE_HEADER);
    text.push('\n');
    for folder in folders {
        let id = clean(&folder.id);
        let name = clean(&folder.name);
        if id.is_empty() || name.is_empty() || id.contains('|') {
            continue;
        }
        text.push_str(&id);
        text.push('\t');
        text.push_str(&name);
        for app in &folder.apps {
            let value = clean(&app.to_string_lossy());
            if !value.is_empty() {
                text.push('\t');
                text.push_str(&value);
            }
        }
        text.push('\n');
    }
    fs::write(path, text)
}

/// Next free folder id (`f1`, `f2`, ...).
pub fn next_folder_id(folders: &[AppFolder]) -> String {
    let used: HashSet<&str> = folders.iter().map(|folder| folder.id.as_str()).collect();
    let mut index = 1u32;
    loop {
        let candidate = format!("f{index}");
        if !used.contains(candidate.as_str()) {
            return candidate;
        }
        index += 1;
    }
}

/// Native-style default folder name, disambiguated when one already exists.
pub fn next_folder_name(folders: &[AppFolder]) -> String {
    let used: HashSet<&str> = folders.iter().map(|folder| folder.name.as_str()).collect();
    if !used.contains("新建文件夹") {
        return "新建文件夹".to_string();
    }
    let mut index = 2u32;
    loop {
        let candidate = format!("新建文件夹 ({index})");
        if !used.contains(candidate.as_str()) {
            return candidate;
        }
        index += 1;
    }
}

/// Creates a new folder containing `app` at the end of the folder list.
pub fn create_folder_for_app(folders: &mut Vec<AppFolder>, app: &Path) -> AppFolder {
    let folder = AppFolder {
        id: next_folder_id(folders),
        name: next_folder_name(folders),
        apps: vec![app.to_path_buf()],
    };
    folders.push(folder.clone());
    folder
}

/// Adds an app to a folder; returns false when already present.
pub fn add_app_to_folder(folder: &mut AppFolder, app: &Path) -> bool {
    if folder.apps.iter().any(|existing| existing == app) {
        return false;
    }
    folder.apps.push(app.to_path_buf());
    true
}

/// Resolves the app entries of a folder against the installed app list, or
/// rehydrates stored paths when the app catalog did not include them.
pub fn folder_member_apps(folder: &AppFolder, apps: &[StartApp]) -> Vec<StartApp> {
    let by_path: std::collections::HashMap<&Path, &StartApp> =
        apps.iter().map(|app| (app.path.as_path(), app)).collect();
    folder
        .apps
        .iter()
        .filter_map(|path| {
            by_path
                .get(path.as_path())
                .map(|app| (*app).clone())
                .or_else(|| StartApp::from_stored(path))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "win-start-lib-{}-{}-{}",
            std::process::id(),
            name,
            stamp
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"stub").unwrap();
    }

    #[test]
    fn scan_dedups_sorts_and_filters_noise() {
        let root = fixture("scan");
        let user = root.join("user");
        let common = root.join("common");

        touch(&user.join("Terminal.lnk"));
        touch(&user.join("Nested").join("beta.url"));
        touch(&user.join("Alpha.appref-ms"));
        touch(&user.join("Alpha.exe")); // unsupported extension
        touch(&user.join("Uninstall Tool.lnk"));
        touch(&user.join("卸载微信.lnk"));
        touch(&user.join("readme.lnk"));
        touch(&common.join("Terminal.lnk")); // duplicate name -> user copy wins
        touch(&common.join("Gamma.lnk"));

        let apps = scan_apps_in(&[user.clone(), common.clone()]);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "Gamma", "Terminal"]);
        let terminal = apps.iter().find(|app| app.name == "Terminal").unwrap();
        assert!(
            terminal.path.starts_with(&user),
            "user shortcut must shadow common"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scan_filters_winshell_internal_shortcuts() {
        let root = fixture("internal");
        let user = root.join("user");
        for name in [
            "WinShell 文件资源管理器.lnk",
            "WinShell 任务管理器.lnk",
            "WinShell 开始菜单.lnk",
            "WinShell 桌面与任务栏.lnk",
        ] {
            touch(&user.join(name));
        }
        touch(&user.join("Notepad.lnk"));
        let apps = scan_apps_in(&[user]);
        let names: Vec<&str> = apps.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, vec!["Notepad"]);

        let mut merged = Vec::new();
        merge_apps_folder(
            &mut merged,
            vec![
                win_sysinfo::AppsFolderEntry {
                    name: "WinShell 任务管理器".into(),
                    target: r"C:\Users\x\AppData\Local\Programs\WinShell-RS\win-taskmgr.exe".into(),
                },
                win_sysinfo::AppsFolderEntry {
                    name: "Calculator".into(),
                    target: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(),
                },
            ],
        );
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "Calculator");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filter_is_case_insensitive_and_trims() {
        let apps = vec![
            StartApp {
                name: "Terminal".into(),
                path: "t".into(),
                package_id: None,
            },
            StartApp {
                name: "记事本".into(),
                path: "n".into(),
                package_id: None,
            },
            StartApp {
                name: "Camera".into(),
                path: "c".into(),
                package_id: None,
            },
        ];
        assert_eq!(filter_apps(&apps, "  TER ").len(), 1);
        assert_eq!(filter_apps(&apps, "记").len(), 1);
        assert_eq!(filter_apps(&apps, "").len(), 3);
        assert!(filter_apps(&apps, "zzz").is_empty());
    }

    #[test]
    fn rank_search_matches_prefers_exact_prefix_and_word_boundary() {
        let make = |name: &str| StartApp {
            name: name.into(),
            path: PathBuf::from(format!("{name}.lnk")),
            package_id: None,
        };
        let apps = vec![
            make("Camera"),
            make("Visual Studio Code"),
            make("Code"),
            make("Codex"),
            make("Wire"),
        ];
        let ranked = rank_search_matches(&apps, "code");
        let names: Vec<&str> = ranked.iter().map(|app| app.name.as_str()).collect();
        assert_eq!(names, vec!["Code", "Codex", "Visual Studio Code"]);
        let ranked = rank_search_matches(&apps, "CAM");
        assert_eq!(ranked.first().map(|app| app.name.as_str()), Some("Camera"));
        assert!(rank_search_matches(&apps, "zzz").is_empty());
    }

    #[test]
    fn group_apps_by_initial_uses_pinyin_and_native_order() {
        let make = |name: &str| StartApp {
            name: name.into(),
            path: PathBuf::from(format!("{name}.lnk")),
            package_id: None,
        };
        // Deliberately unsorted (as if read from an old cache): grouping must
        // apply the fixed native pinyin initial and in-group ordering.
        let apps = vec![
            make("截图工具"),
            make("7-Zip"),
            make("火绒安全实验室"),
            make("Alpha"),
            make("记事本"),
            make("beta"),
            make("豆包"),
            make("HUAWEI"),
            make("嘉立创下单助手"),
            make("Arc"),
            make("画图"),
            make("计算器"),
            make("微信"),
            make("360 Zip"),
        ];
        let groups = group_apps_by_initial(&apps);
        let summary: Vec<(char, Vec<&str>)> = groups
            .iter()
            .map(|(key, apps)| (*key, apps.iter().map(|app| app.name.as_str()).collect()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ('#', vec!["360 Zip", "7-Zip"]),
                ('A', vec!["Alpha", "Arc"]),
                ('B', vec!["beta"]),
                ('D', vec!["豆包"]),
                ('H', vec!["HUAWEI", "画图", "火绒安全实验室"]),
                ('J', vec!["计算器", "记事本", "嘉立创下单助手", "截图工具"],),
                ('W', vec!["微信"]),
            ]
        );
        assert_eq!(app_group_key(&make("计算器")), 'J');
        assert_eq!(app_group_key(&make("豆包")), 'D');
        assert_eq!(app_group_key(&make("微信")), 'W');
        assert_eq!(app_group_key(&make("火绒安全软件")), 'H');
        assert_eq!(app_group_key(&make("事件查看器")), 'S');
        assert_eq!(app_group_key(&make("UU远程")), 'U');
        assert_eq!(app_group_key(&make("7-Zip")), '#');
    }

    #[test]
    fn default_pins_only_picks_curated_builtins_without_filler() {
        let make = |name: &str| StartApp {
            name: name.into(),
            path: PathBuf::from(format!("{name}.lnk")),
            package_id: None,
        };
        let apps = vec![
            make("Alpha"),
            make("File Explorer"),
            make("记事本"),
            make("Zoom"),
            make("设置"),
            make("豆包"),
            make("微信"),
        ];
        let pins = default_pins(&apps, 4);
        let names: Vec<String> = pins.iter().map(|path| display_name(path)).collect();
        // Native clean-install order first, no alphabetical filler and no
        // third-party apps.
        assert_eq!(names, vec!["设置", "File Explorer", "记事本"]);
        assert_eq!(default_pins(&apps, 10).len(), 3);
        assert!(default_pins(&[make("微信"), make("Zoom")], 18).is_empty());
    }

    #[test]
    fn native_snapshot_orders_rows_and_matches_installed_apps() {
        let make = |name: &str| StartApp {
            name: name.into(),
            path: PathBuf::from(format!("{name}.lnk")),
            package_id: None,
        };
        let apps = vec![
            make("文件资源管理器"),
            make("设置"),
            make("Microsoft Store"),
            make("Microsoft Edge"),
            make("画图"),
            make("计算器"),
            make("微信"),
        ];
        let snapshot = "\u{feff}# win-shell native start layout snapshot v1\n\
rect|100|500|80|80|画图\n\
rect|50|300|80|80|Microsoft Edge\n\
rect|200|300|80|80|Microsoft Store\n\
rect|350|300|80|80|设置\n\
rect|50|400|80|80|未知应用\n\
rect|150|400|80|80|文件资源管理器\n\
rect|250|400|80|80|计算器\n\
rect|50|650|80|80|微信\n";
        let pins = pins_from_native_snapshot(snapshot, &apps, 18);
        let names: Vec<String> = pins.iter().map(|path| display_name(path)).collect();
        assert_eq!(
            names,
            vec![
                "Microsoft Edge",
                "Microsoft Store",
                "设置",
                "文件资源管理器",
                "计算器",
                "画图",
                "微信"
            ]
        );
    }

    #[test]
    fn v2_curated_default_migrates_to_native_layout_and_backs_up() {
        let root = fixture("pins-v2-native");
        let store = root.join("start-pinned.txt");
        fs::create_dir_all(&root).unwrap();
        let make = |name: &str| StartApp {
            name: name.into(),
            path: PathBuf::from(format!(r"C:\x\{name}.lnk")),
            package_id: None,
        };
        let apps = vec![
            make("Microsoft Edge"),
            make("Microsoft Store"),
            make("文件资源管理器"),
            make("设置"),
            make("记事本"),
            make("计算器"),
            make("画图"),
        ];
        let curated = curated_default_pins(&apps, 18);
        save_pinned_to(&store, &curated).unwrap();
        let v2_text = fs::read_to_string(&store)
            .unwrap()
            .replace(PIN_STORE_HEADER_V3, PIN_STORE_HEADER_V2);
        fs::write(&store, v2_text).unwrap();
        let snapshot =
            "rect|10|10|80|80|画图\nrect|110|10|80|80|设置\nrect|210|10|80|80|文件资源管理器\n";
        let pins = load_or_migrate_pinned_with_snapshot(&store, &apps, 18, Some(snapshot));
        let names: Vec<String> = pins.iter().map(|path| display_name(path)).collect();
        assert_eq!(names, vec!["画图", "设置", "文件资源管理器"]);
        assert!(root.join("start-pinned.v2.txt").exists());
        assert!(
            fs::read_to_string(&store)
                .unwrap()
                .contains(PIN_STORE_HEADER_V3)
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn v3_custom_pins_are_never_replaced_by_snapshot() {
        let root = fixture("pins-v3-custom");
        let store = root.join("start-pinned.txt");
        fs::create_dir_all(&root).unwrap();
        let make = |name: &str| StartApp {
            name: name.into(),
            path: PathBuf::from(format!(r"C:\x\{name}.lnk")),
            package_id: None,
        };
        let apps = vec![make("设置"), make("画图"), make("微信")];
        let custom = vec![PathBuf::from(r"C:\x\微信.lnk")];
        save_pinned_to(&store, &custom).unwrap();
        let snapshot = "rect|10|10|80|80|画图\nrect|110|10|80|80|设置\n";
        let pins = load_or_migrate_pinned_with_snapshot(&store, &apps, 18, Some(snapshot));
        assert_eq!(pins, custom);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_auto_store_migrates_to_builtins_and_preserves_backup() {
        let root = fixture("pins-migrate");
        let store = root.join("start-pinned.txt");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            &store,
            "# win-start pinned layout (one shortcut path per line)\nC:\\x\\File Explorer.lnk\nC:\\x\\豆包.lnk\nC:\\x\\微信.lnk\nC:\\x\\NVIDIA App.lnk\n",
        )
        .unwrap();
        let apps = vec![
            StartApp {
                name: "File Explorer".into(),
                path: PathBuf::from(r"C:\x\File Explorer.lnk"),
                package_id: None,
            },
            StartApp {
                name: "设置".into(),
                path: PathBuf::from(r"C:\x\设置.lnk"),
                package_id: None,
            },
            StartApp {
                name: "豆包".into(),
                path: PathBuf::from(r"C:\x\豆包.lnk"),
                package_id: None,
            },
            StartApp {
                name: "微信".into(),
                path: PathBuf::from(r"C:\x\微信.lnk"),
                package_id: None,
            },
        ];
        let pins = load_or_migrate_pinned_with_snapshot(&store, &apps, 18, None);
        assert_eq!(
            pins,
            vec![
                PathBuf::from(r"C:\x\设置.lnk"),
                PathBuf::from(r"C:\x\File Explorer.lnk")
            ]
        );
        let backup = root.join("start-pinned.legacy.txt");
        assert!(backup.exists());
        assert!(fs::read_to_string(&backup).unwrap().contains("豆包.lnk"));
        let reloaded = load_or_migrate_pinned_with_snapshot(&store, &apps, 18, None);
        assert_eq!(reloaded, pins);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_auto_fill_with_third_party_entries_migrates() {
        let root = fixture("pins-migrate-auto-fill");
        let store = root.join("start-pinned.txt");
        fs::create_dir_all(&root).unwrap();
        let mut apps = vec![
            StartApp {
                name: "File Explorer".into(),
                path: PathBuf::from(r"C:\x\File Explorer.lnk"),
                package_id: None,
            },
            StartApp {
                name: "设置".into(),
                path: PathBuf::from(r"C:\x\设置.lnk"),
                package_id: None,
            },
            StartApp {
                name: "记事本".into(),
                path: PathBuf::from(r"C:\x\记事本.lnk"),
                package_id: None,
            },
        ];
        for index in 0..20 {
            let name = format!("ThirdParty{index:02}");
            apps.push(StartApp {
                name: name.clone(),
                path: PathBuf::from(format!(r"C:\x\{name}.lnk")),
                package_id: None,
            });
        }
        // Pre-alignment stores had no v2 header and auto-filled up to 60
        // entries, including third-party apps that were never curated.
        let legacy = legacy_auto_default_pins(&apps, 60);
        assert!(legacy.len() > DEFAULT_PIN_LIMIT);
        assert!(
            legacy
                .iter()
                .any(|path| display_name(path).starts_with("ThirdParty"))
        );
        let mut text = String::from("# win-start pinned layout (one shortcut path per line)\n");
        for path in &legacy {
            text.push_str(&format!("{}\n", path.display()));
        }
        fs::write(&store, text).unwrap();

        let pins = load_or_migrate_pinned_with_snapshot(&store, &apps, 60, None);
        let names: Vec<String> = pins.iter().map(|path| display_name(path)).collect();
        assert_eq!(names, vec!["设置", "File Explorer", "记事本"]);
        assert!(root.join("start-pinned.legacy.txt").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn custom_store_is_preserved_and_upgraded_to_v3() {
        let root = fixture("pins-custom");
        let store = root.join("start-pinned.txt");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            &store,
            "# win-start pinned layout (one shortcut path per line)\nC:\\x\\File Explorer.lnk\nC:\\x\\Zoom.lnk\n",
        )
        .unwrap();
        let apps = vec![
            StartApp {
                name: "File Explorer".into(),
                path: PathBuf::from(r"C:\x\File Explorer.lnk"),
                package_id: None,
            },
            StartApp {
                name: "设置".into(),
                path: PathBuf::from(r"C:\x\设置.lnk"),
                package_id: None,
            },
        ];
        let pins = load_or_migrate_pinned_with_snapshot(&store, &apps, 18, None);
        assert_eq!(
            pins,
            vec![
                PathBuf::from(r"C:\x\File Explorer.lnk"),
                PathBuf::from(r"C:\x\Zoom.lnk")
            ]
        );
        assert!(!root.join("start-pinned.legacy.txt").exists());
        let saved = fs::read_to_string(&store).unwrap();
        assert!(saved.contains("win-start pinned layout v3"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pinned_store_roundtrips_and_creates_parent() {
        let root = fixture("pins");
        let store = root.join("nested").join("start-pinned.txt");
        let pins = vec![
            PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\App A.lnk"),
            PathBuf::from(
                r"C:\Users\demo\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\App B.lnk",
            ),
        ];
        save_pinned_to(&store, &pins).unwrap();
        assert_eq!(load_pinned_from(&store), pins);
        assert!(load_pinned_from(&root.join("missing.txt")).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn display_name_strips_shortcut_suffix() {
        assert_eq!(
            display_name(Path::new(r"C:\x\记事本 - 快捷方式.lnk")),
            "记事本"
        );
        assert_eq!(display_name(Path::new(r"C:\x\App - Shortcut.lnk")), "App");
        assert_eq!(display_name(Path::new(r"C:\x\终端.appref-ms")), "终端");
    }

    #[test]
    fn app_categories_match_native_order_and_keep_every_app() {
        let app = |name: &str| StartApp {
            name: name.to_string(),
            path: PathBuf::from(format!(r"C:\x\{name}.lnk")),
            package_id: None,
        };
        assert_eq!(app_category(&app("设置")), "实用程序与工具");
        assert_eq!(app_category(&app("Microsoft Edge")), "高效工作");
        assert_eq!(app_category(&app("WeGame")), "娱乐");
        assert_eq!(app_category(&app("放大镜")), "辅助功能");
        assert_eq!(app_category(&app("WorkBuddy")), "其他");
        assert_eq!(
            APP_CATEGORIES,
            ["高效工作", "其他", "娱乐", "实用程序与工具", "辅助功能"]
        );

        let apps = vec![
            app("WeGame"),
            app("WorkBuddy"),
            app("设置"),
            app("Microsoft Edge"),
            app("放大镜"),
        ];
        let grouped = group_apps_by_category(&apps);
        let order: Vec<&str> = grouped.iter().map(|(category, _)| *category).collect();
        assert_eq!(order, APP_CATEGORIES.to_vec());
        let total: usize = grouped.iter().map(|(_, members)| members.len()).sum();
        assert_eq!(total, apps.len());
    }

    #[test]
    fn merge_apps_folder_skips_duplicates_urls_and_missing_paths() {
        use win_sysinfo::AppsFolderEntry;
        let mut apps = vec![StartApp {
            name: "微信".to_string(),
            path: PathBuf::from("wechat.lnk"),
            package_id: None,
        }];
        let entries = vec![
            AppsFolderEntry {
                name: "微信".to_string(),
                target: "wx".to_string(),
            },
            AppsFolderEntry {
                name: "计算器".to_string(),
                target: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_string(),
            },
            AppsFolderEntry {
                name: "官网".to_string(),
                target: "https://example.com".to_string(),
            },
            AppsFolderEntry {
                name: "缺失路径".to_string(),
                target: "{6D809377-6AF0-444B-8957-A3773F02200E}\\x\\y.exe".to_string(),
            },
        ];
        merge_apps_folder(&mut apps, entries);
        assert_eq!(apps.len(), 2);
        let calc = apps.iter().find(|app| app.name == "计算器").unwrap();
        assert_eq!(
            calc.package_id(),
            Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            calc.path.to_string_lossy(),
            "uwp|Microsoft.WindowsCalculator_8wekyb3d8bbwe!App|计算器"
        );
        let stored = StartApp::from_stored(&calc.path).unwrap();
        assert_eq!(stored.name, "计算器");
        assert_eq!(
            stored.package_id(),
            Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
        );
        assert!(StartApp::from_stored(Path::new("missing.lnk")).is_none());
    }

    #[test]
    fn toggle_pin_adds_appends_and_removes() {
        let mut pins = vec![PathBuf::from("a.lnk")];
        assert!(toggle_pin(&mut pins, Path::new("b.lnk")));
        assert_eq!(pins, vec![PathBuf::from("a.lnk"), PathBuf::from("b.lnk")]);
        assert!(is_pinned(&pins, Path::new("b.lnk")));
        assert!(!toggle_pin(&mut pins, Path::new("a.lnk")));
        assert_eq!(pins, vec![PathBuf::from("b.lnk")]);
    }

    #[test]
    fn reorder_visible_pins_moves_around_missing_entries() {
        let visible: Vec<PathBuf> = ["a", "b", "c"].iter().map(PathBuf::from).collect();
        let mut pins = vec![
            PathBuf::from("a"),
            PathBuf::from("missing"),
            PathBuf::from("b"),
            PathBuf::from("c"),
        ];
        assert!(reorder_visible_pins(&mut pins, &visible, 0, 2));
        let order: Vec<String> = pins
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        assert_eq!(order, vec!["missing", "b", "c", "a"]);
        let visible_now: Vec<PathBuf> = ["b", "c", "a"].iter().map(PathBuf::from).collect();
        assert!(reorder_visible_pins(&mut pins, &visible_now, 2, 0));
        let order: Vec<String> = pins
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        assert_eq!(order, vec!["missing", "a", "b", "c"]);
        assert!(!reorder_visible_pins(&mut pins, &visible, 1, 1));
        assert!(!reorder_visible_pins(&mut pins, &visible, 0, 9));
    }

    #[test]
    fn folders_roundtrip_tokens_and_default_names() {
        let dir = fixture("folders");
        let store = dir.join("start-folders.txt");
        let mut folders = Vec::new();
        let first = create_folder_for_app(&mut folders, Path::new("C:\\Apps\\Edge.lnk"));
        assert_eq!(first.id, "f1");
        assert_eq!(first.name, "新建文件夹");
        let second = create_folder_for_app(&mut folders, Path::new("uwp|Contoso.App|应用"));
        assert_eq!(second.id, "f2");
        assert_eq!(second.name, "新建文件夹 (2)");
        assert!(add_app_to_folder(
            &mut folders[0],
            Path::new("C:\\Apps\\QQ.lnk")
        ));
        assert!(!add_app_to_folder(
            &mut folders[0],
            Path::new("C:\\Apps\\QQ.lnk")
        ));
        save_folders_to(&store, &folders).unwrap();
        let loaded = load_folders_from(&store);
        assert_eq!(loaded, folders);
        assert_eq!(
            folder_id_from_token(&folder_pin_token("f2")).as_deref(),
            Some("f2")
        );
        assert!(folder_id_from_token(Path::new("C:\\Apps\\Edge.lnk")).is_none());
        assert!(folder_id_from_token(&folder_pin_token(" ")).is_none());
        // Folder pin tokens survive the pinned layout store unchanged.
        let pins_store = dir.join("start-pinned.txt");
        let pins = vec![folder_pin_token("f1"), PathBuf::from("C:\\Apps\\Edge.lnk")];
        save_pinned_to(&pins_store, &pins).unwrap();
        assert_eq!(load_pinned_from(&pins_store), pins);
    }
}
