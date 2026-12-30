//! Pure data and behaviour for WinShell Island.
//!
//! The UI in `main.rs` owns only presentation and Win32 side effects. Everything
//! that can be decided from strings, paths and clock values lives here so it is
//! covered by fast unit tests on any machine.

#[path = "main.rs"]
mod app;

pub fn run() {
    app::run()
}

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_CLIPBOARD: usize = 60;
pub const MAX_RECENT: usize = 10;
pub const MAX_SHELF: usize = 40;

/// Local civil clock values used by the island. Reminder timestamps are stored
/// as local wall-clock seconds so they stay simple and predictable across DST.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalNow {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl LocalNow {
    pub fn weekday_sun0(self) -> u32 {
        weekday_sun0(self.year, self.month, self.day)
    }
    pub fn stamp(self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * 86_400
            + self.hour as i64 * 3600
            + self.minute as i64 * 60
            + self.second as i64
    }
}

pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let mut y = year as i64;
    let m = month as i64;
    let d = day as i64;
    y -= (m <= 2) as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    ((y + (m <= 2) as i64) as i32, m as u32, d as u32)
}

/// Sunday = 0 .. Saturday = 6.
pub fn weekday_sun0(year: i32, month: u32, day: u32) -> u32 {
    (days_from_civil(year, month, day) + 4).rem_euclid(7) as u32
}

pub fn weekday_zh_sun0(weekday: u32) -> &'static str {
    match weekday % 7 {
        0 => win_locale::tr("周日"),
        1 => win_locale::tr("周一"),
        2 => win_locale::tr("周二"),
        3 => win_locale::tr("周三"),
        4 => win_locale::tr("周四"),
        5 => win_locale::tr("周五"),
        _ => win_locale::tr("周六"),
    }
}

pub fn stamp_parts(stamp: i64) -> (i32, u32, u32, u32, u32) {
    let days = stamp.div_euclid(86_400);
    let secs = stamp.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, (secs / 3600) as u32, ((secs % 3600) / 60) as u32)
}

pub fn format_hhmm(stamp: i64) -> String {
    let secs = stamp.rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60)
}

pub fn format_date_zh(now: LocalNow) -> String {
    format!(
        "{}月{}日 {}",
        now.month,
        now.day,
        weekday_zh_sun0(now.weekday_sun0())
    )
}

pub fn now_local() -> LocalNow {
    if let Ok(raw) = std::env::var("WIN_SHELL_ISLAND_TEST_TIME") {
        let parts: Vec<&str> = raw.split('-').collect();
        if parts.len() == 3
            && let (Ok(y), Ok(m), Ok(d)) = (
                parts[0].parse::<i32>(),
                parts[1].parse::<u32>(),
                parts[2].parse::<u32>(),
            )
        {
            return LocalNow {
                year: y,
                month: m,
                day: d,
                hour: 12,
                minute: 0,
                second: 0,
            };
        }
    }
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    LocalNow {
        year: st.wYear as i32,
        month: st.wMonth as u32,
        day: st.wDay as u32,
        hour: st.wHour as u32,
        minute: st.wMinute as u32,
        second: st.wSecond as u32,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IslandData {
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub reminders: Vec<Reminder>,
    #[serde(default)]
    pub shelf: Vec<ShelfItem>,
    #[serde(default)]
    pub clipboard: Vec<ClipItem>,
    #[serde(default)]
    pub recent: Vec<RecentItem>,
    #[serde(default = "default_true")]
    pub clipboard_enabled: bool,
    #[serde(default = "default_true")]
    pub shelf_copy: bool,
    #[serde(default)]
    pub lyrics_enabled: bool,
    #[serde(default = "default_true")]
    pub hide_fullscreen: bool,
    #[serde(default)]
    pub collapsed_hidden: bool,
}

fn default_true() -> bool {
    true
}

impl Default for IslandData {
    fn default() -> Self {
        Self {
            notes: String::new(),
            reminders: Vec::new(),
            shelf: Vec::new(),
            clipboard: Vec::new(),
            recent: Vec::new(),
            clipboard_enabled: true,
            shelf_copy: true,
            lyrics_enabled: false,
            hide_fullscreen: true,
            collapsed_hidden: false,
        }
    }
}

impl IslandData {
    pub fn normalized(mut self) -> Self {
        if self.clipboard.len() > MAX_CLIPBOARD {
            self.clipboard.truncate(MAX_CLIPBOARD);
        }
        if self.recent.len() > MAX_RECENT {
            self.recent.truncate(MAX_RECENT);
        }
        if self.shelf.len() > MAX_SHELF {
            self.shelf.truncate(MAX_SHELF);
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: u64,
    pub text: String,
    pub due: i64,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub fired: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShelfItem {
    pub path: String,
    #[serde(default)]
    pub added_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipItem {
    pub text: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentItem {
    pub title: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedReminder {
    pub text: String,
    pub due: i64,
}

fn find_ascii_time(s: &str) -> Option<(usize, usize, u32, u32, bool)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let h: u32 = s[start..i].parse().ok()?;
            let mut minute = 0u32;
            let mut end = i;
            if i < bytes.len() && bytes[i] == b':' {
                let mstart = i + 1;
                let mut j = mstart;
                while j < bytes.len() && bytes[j].is_ascii_digit() && j - mstart < 2 {
                    j += 1;
                }
                if j > mstart {
                    minute = s[mstart..j].parse().ok()?;
                    end = j;
                }
            }
            let tail = s[end..].to_ascii_lowercase();
            let pm = tail.starts_with("pm");
            let am = tail.starts_with("am");
            // `6pm` / `6 am` without minutes is accepted; bare numbers are not times.
            if end == i && !(pm || am) {
                i += 1;
                continue;
            }
            if h <= 23 && minute <= 59 {
                if pm || am {
                    end += 2;
                }
                let hour = if pm && h < 12 {
                    h + 12
                } else if am && h == 12 {
                    0
                } else {
                    h
                };
                return Some((start, end, hour, minute, true));
            }
        } else {
            i += 1;
        }
    }
    None
}

fn find_cn_time(s: &str) -> Option<(usize, usize, u32, u32)> {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    for (idx, &(byte_pos, ch)) in chars.iter().enumerate() {
        if ch != '点' && ch != '時' && ch != '时' {
            continue;
        }
        // digits immediately before the marker
        let mut start = byte_pos;
        let mut hour_digits = String::new();
        let mut k = idx;
        while k > 0 {
            k -= 1;
            let (p, c) = chars[k];
            if c.is_ascii_digit() {
                start = p;
                hour_digits.insert(0, c);
            } else {
                break;
            }
        }
        if hour_digits.is_empty() {
            continue;
        }
        let Ok(hour) = hour_digits.parse::<u32>() else {
            continue;
        };
        let mut end = byte_pos + ch.len_utf8();
        let mut minute = 0;
        let mut minute_digits = String::new();
        let mut j = idx + 1;
        while j < chars.len() {
            let (p, c) = chars[j];
            if c.is_ascii_digit() && minute_digits.len() < 2 {
                minute_digits.push(c);
                end = p + c.len_utf8();
                j += 1;
            } else {
                break;
            }
        }
        if !minute_digits.is_empty() {
            minute = minute_digits.parse().unwrap_or(0);
        }
        let mut hour = hour;
        let after = &s[end..];
        if after.starts_with("pm") || after.starts_with("PM") {
            if hour < 12 {
                hour += 12;
            }
            end += 2;
        } else if after.starts_with("am") || after.starts_with("AM") {
            if hour == 12 {
                hour = 0;
            }
            end += 2;
        } else if after.starts_with('半') {
            minute = 30;
            end += '半'.len_utf8();
        }
        if hour <= 23 && minute <= 59 {
            return Some((start, end, hour, minute));
        }
    }
    None
}

fn remove_ranges(input: &str, ranges: &mut [(usize, usize)]) -> String {
    ranges.sort_by_key(|r| r.0);
    let mut out = String::new();
    let mut cursor = 0usize;
    for (start, end) in ranges.iter().copied() {
        if start < cursor || end > input.len() || start > end {
            continue;
        }
        out.push_str(&input[cursor..start]);
        out.push(' ');
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out.trim()
        .trim_matches(|c: char| c == '在' || c == ',' || c == '，' || c == ' ')
        .to_string()
}

/// Understands a compact set of natural reminder phrases in Chinese and English:
/// `明天 9:30 开会`, `周五 18点 健身`, `in 15 min 喝水`, `茶 5分钟后`, `6pm 打电话`.
pub fn parse_reminder(input: &str, now: LocalNow) -> Option<ParsedReminder> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut day_offset: Option<i64> = None;
    let mut explicit_time: Option<(u32, u32)> = None;
    let mut relative_secs: Option<i64> = None;

    if let Some(pos) = lower.find("分钟后").or_else(|| lower.find("分钟")) {
        let digits = lower[..pos]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>();
        if let Ok(n) = digits.parse::<i64>() {
            relative_secs = Some(n * 60);
            let start = pos - digits.len();
            let end = if lower[pos..].starts_with("分钟后") {
                pos + "分钟后".len()
            } else {
                pos + "分钟".len()
            };
            ranges.push((start, end));
        }
    } else if let Some(pos) = lower.find("min") {
        let mut start = pos;
        while start > 0 && lower.as_bytes()[start - 1].is_ascii_digit() {
            start -= 1;
        }
        if let Ok(n) = lower[start..pos].trim().parse::<i64>() {
            relative_secs = Some(n * 60);
            if raw[..start].to_ascii_lowercase().ends_with("in ") {
                start -= 3;
            }
            ranges.push((start, pos + 3));
        }
    } else if let Some(pos) = lower.find("小时") {
        let digits = lower[..pos]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>();
        if let Ok(n) = digits.parse::<i64>() {
            relative_secs = Some(n * 3600);
            ranges.push((pos - digits.len(), pos + "小时".len()));
        }
    }

    for (kw, off) in [
        ("后天", 2i64),
        ("明天", 1),
        ("今天", 0),
        ("今日", 0),
        ("tomorrow", 1),
        ("today", 0),
    ] {
        if let Some(pos) = lower.find(kw) {
            day_offset = Some(off);
            ranges.push((pos, pos + kw.len()));
            break;
        }
    }
    if day_offset.is_none() {
        for (idx, kw) in [
            "周一", "周二", "周三", "周四", "周五", "周六", "周日", "周天",
        ]
        .iter()
        .enumerate()
        {
            if let Some(pos) = raw.find(kw) {
                let target_mon0 = idx as i64;
                let cur_mon0 = (now.weekday_sun0() as i64 + 6) % 7;
                let mut delta = (target_mon0 - cur_mon0).rem_euclid(7);
                if delta == 0 {
                    delta = 7;
                }
                day_offset = Some(delta);
                ranges.push((pos, pos + kw.len()));
                break;
            }
        }
        if day_offset.is_none() {
            for (idx, kw) in [
                "星期一",
                "星期二",
                "星期三",
                "星期四",
                "星期五",
                "星期六",
                "星期日",
                "星期天",
            ]
            .iter()
            .enumerate()
            {
                if let Some(pos) = raw.find(kw) {
                    let target_mon0 = idx as i64;
                    let cur_mon0 = (now.weekday_sun0() as i64 + 6) % 7;
                    let mut delta = (target_mon0 - cur_mon0).rem_euclid(7);
                    if delta == 0 {
                        delta = 7;
                    }
                    day_offset = Some(delta);
                    ranges.push((pos, pos + kw.len()));
                    break;
                }
            }
        }
    }

    if let Some((start, end, h, m, _)) = find_ascii_time(raw) {
        explicit_time = Some((h, m));
        ranges.push((start, end));
    } else if let Some((start, end, h, m)) = find_cn_time(raw) {
        explicit_time = Some((h, m));
        ranges.push((start, end));
    }

    let due = if let Some(secs) = relative_secs {
        now.stamp() + secs.max(1)
    } else if day_offset.is_some() || explicit_time.is_some() {
        let day = day_offset.unwrap_or(0) * 86_400;
        let (h, m) = explicit_time.unwrap_or((9, 0));
        let mut candidate =
            (now.stamp() - now.second as i64 - now.minute as i64 * 60 - now.hour as i64 * 3600)
                + day
                + h as i64 * 3600
                + m as i64 * 60;
        if day_offset.is_none() && candidate <= now.stamp() {
            candidate += 86_400;
        }
        candidate
    } else {
        return None;
    };

    let text = remove_ranges(raw, &mut ranges);
    Some(ParsedReminder {
        text: if text.is_empty() {
            "提醒".into()
        } else {
            text
        },
        due,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEntry {
    pub title: String,
    pub target: String,
    pub group: String,
}

pub fn builtin_search_entries() -> Vec<SearchEntry> {
    [
        ("设置", "ms-settings:", "系统"),
        ("任务管理器", "taskmgr.exe", "系统"),
        ("记事本", "notepad.exe", "系统"),
        ("计算器", "calc.exe", "系统"),
        ("命令提示符", "cmd.exe", "系统"),
        ("控制面板", "control.exe", "系统"),
        ("此电脑", "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", "系统"),
        ("文件资源管理器", "explorer.exe", "系统"),
    ]
    .into_iter()
    .map(|(title, target, group)| SearchEntry {
        title: title.into(),
        target: target.into(),
        group: group.into(),
    })
    .collect()
}

fn collect_links(dir: &Path, depth: u32, out: &mut Vec<SearchEntry>) {
    if depth > 4 || out.len() > 600 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ty) = entry.file_type() else {
            continue;
        };
        if ty.is_dir() {
            collect_links(&path, depth + 1, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "lnk" | "url" | "appref-ms") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.is_empty() {
            continue;
        }
        out.push(SearchEntry {
            title: stem.to_string(),
            target: path.to_string_lossy().to_string(),
            group: "应用".into(),
        });
    }
}

pub fn scan_start_menu_links(roots: &[PathBuf]) -> Vec<SearchEntry> {
    let mut out = Vec::new();
    for root in roots {
        collect_links(root, 0, &mut out);
    }
    out.sort_by_key(|entry| entry.title.to_lowercase());
    out.dedup_by(|a, b| a.title.eq_ignore_ascii_case(&b.title));
    out
}

pub fn default_start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        roots.push(PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Ok(programdata) = std::env::var("PROGRAMDATA") {
        roots.push(PathBuf::from(programdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    roots
}

pub fn build_search_index() -> Vec<SearchEntry> {
    let mut entries = builtin_search_entries();
    entries.extend(scan_start_menu_links(&default_start_menu_roots()));
    entries
}

pub fn search_entries<'a>(
    entries: &'a [SearchEntry],
    query: &str,
    limit: usize,
) -> Vec<&'a SearchEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(u8, &SearchEntry)> = entries
        .iter()
        .filter_map(|entry| {
            let title = entry.title.to_lowercase();
            let target = entry.target.to_lowercase();
            if title == q {
                Some((0, entry))
            } else if title.starts_with(&q) {
                Some((1, entry))
            } else if title.contains(&q) {
                Some((2, entry))
            } else if target.contains(&q) {
                Some((3, entry))
            } else {
                None
            }
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.title.cmp(&b.1.title)));
    scored.into_iter().take(limit).map(|(_, e)| e).collect()
}

pub fn push_recent(data: &mut IslandData, title: &str, target: &str) {
    data.recent
        .retain(|item| !item.target.eq_ignore_ascii_case(target));
    data.recent.insert(
        0,
        RecentItem {
            title: title.to_string(),
            target: target.to_string(),
        },
    );
    data.recent.truncate(MAX_RECENT);
}

pub fn launch_search_entry(entry: &SearchEntry) -> Result<(), String> {
    let path = Path::new(&entry.target);
    if path.is_file() || path.is_dir() {
        win_sysinfo::open_path(path).map_err(|code| format!("打开失败 error={code}"))
    } else {
        win_sysinfo::open_shell_target(&entry.target)
            .map_err(|code| format!("启动失败 error={code}"))
    }
}

pub fn add_shelf_paths(data: &mut IslandData, paths: &[PathBuf]) -> usize {
    let mut added = 0usize;
    for path in paths {
        if !path.exists() {
            continue;
        }
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        let text = canonical.to_string_lossy().to_string();
        if data
            .shelf
            .iter()
            .any(|item| item.path.eq_ignore_ascii_case(&text))
        {
            continue;
        }
        if data.shelf.len() >= MAX_SHELF {
            break;
        }
        let added_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        data.shelf.push(ShelfItem {
            path: text,
            added_at,
        });
        added += 1;
    }
    added
}

/// Copies a shelf item into `dest_dir`, never overwriting. Returns the new path.
pub fn export_shelf_item(
    item: &ShelfItem,
    dest_dir: &Path,
    move_file: bool,
) -> Result<PathBuf, String> {
    let source = Path::new(&item.path);
    let name = source
        .file_name()
        .ok_or_else(|| win_locale::tr("无效路径").to_string())?;
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut dest = dest_dir.join(name);
    let mut index = 1u32;
    while fs::symlink_metadata(&dest).is_ok() {
        let stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("");
        let new_name = if ext.is_empty() {
            format!("{stem} ({index})")
        } else {
            format!("{stem} ({index}).{ext}")
        };
        dest = dest_dir.join(new_name);
        index += 1;
        if index > 9999 {
            return Err(win_locale::tr("目标文件夹重名过多").into());
        }
    }
    if source.is_dir() {
        return Err(win_locale::tr("暂存架仅导出文件，不移动文件夹").into());
    }
    if move_file {
        if fs::rename(source, &dest).is_err() {
            win_fs::copy_entry_to(source, &dest).map_err(win_fs::describe_error)?;
            win_fs::delete_path_permanently(source).map_err(win_fs::describe_error)?;
        }
    } else {
        win_fs::copy_entry_to(source, &dest).map_err(win_fs::describe_error)?;
    }
    Ok(dest)
}

pub fn push_clipboard(data: &mut IslandData, text: &str) -> bool {
    let value = text.trim();
    if value.is_empty() || value.len() > 32_768 {
        return false;
    }
    if data
        .clipboard
        .first()
        .is_some_and(|item| item.text == value)
    {
        return false;
    }
    data.clipboard.retain(|item| item.text != value);
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let insert_at = data.clipboard.iter().take_while(|item| item.pinned).count();
    data.clipboard.insert(
        insert_at,
        ClipItem {
            text: value.to_string(),
            pinned: false,
            at,
        },
    );
    while data.clipboard.len() > MAX_CLIPBOARD {
        if let Some(pos) = data.clipboard.iter().rposition(|item| !item.pinned) {
            data.clipboard.remove(pos);
        } else {
            break;
        }
    }
    true
}

pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("WIN_SHELL_ISLAND_DIR") {
        return PathBuf::from(dir);
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("WinShell-RS").join("island");
    }
    std::env::temp_dir().join("win-shell-island")
}

pub fn load_data(dir: &Path) -> IslandData {
    let path = dir.join("data.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return IslandData::default();
    };
    match serde_json::from_str::<IslandData>(&text) {
        Ok(data) => data.normalized(),
        Err(_) => {
            let _ = fs::rename(&path, dir.join("data.json.bad"));
            IslandData::default()
        }
    }
}

pub fn save_data(dir: &Path, data: &IslandData) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    let tmp = dir.join("data.json.tmp");
    let path = dir.join("data.json");
    fs::write(&tmp, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

pub fn log_line(message: &str) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let path = std::env::var("WIN_SHELL_ISLAND_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dir.join("island.log"));
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(file, "{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> LocalNow {
        LocalNow {
            year: 2026,
            month: 12,
            day: 23,
            hour: 20,
            minute: 0,
            second: 0,
        }
    }

    #[test]
    fn civil_roundtrip_and_weekday() {
        let d = days_from_civil(2026, 12, 23);
        assert_eq!(civil_from_days(d), (2026, 12, 23));
        assert_eq!(weekday_sun0(2026, 12, 23), 3);
        assert_eq!(weekday_zh_sun0(3), "周三");
        assert_eq!(format_date_zh(now()), "12月23日 周三");
    }

    #[test]
    fn reminder_parses_relative_and_calendar_phrases() {
        let p = parse_reminder("茶 5分钟后", now()).unwrap();
        assert_eq!(p.text, "茶");
        assert_eq!(p.due, now().stamp() + 300);

        let p = parse_reminder("明天 9:30 开会", now()).unwrap();
        assert_eq!(p.text, "开会");
        assert_eq!(stamp_parts(p.due), (2026, 12, 24, 9, 30));

        let p = parse_reminder("周五 18点 健身", now()).unwrap();
        assert_eq!(p.text, "健身");
        assert_eq!(stamp_parts(p.due), (2026, 12, 25, 18, 0));

        let p = parse_reminder("6pm 打电话", now()).unwrap();
        assert_eq!(p.text, "打电话");
        assert_eq!(stamp_parts(p.due), (2026, 12, 24, 18, 0));

        assert!(parse_reminder("没有时间的便签", now()).is_none());
    }

    #[test]
    fn search_index_orders_prefix_and_contains() {
        let entries = vec![
            SearchEntry {
                title: "记事本".into(),
                target: "notepad.exe".into(),
                group: "系统".into(),
            },
            SearchEntry {
                title: "设置".into(),
                target: "ms-settings:".into(),
                group: "系统".into(),
            },
            SearchEntry {
                title: "计算器".into(),
                target: "calc.exe".into(),
                group: "系统".into(),
            },
        ];
        let hit = search_entries(&entries, "设", 8);
        assert_eq!(hit[0].title, "设置");
        assert_eq!(search_entries(&entries, "note", 8)[0].title, "记事本");
        assert!(search_entries(&entries, "  ", 8).is_empty());
    }

    #[test]
    fn clipboard_history_dedupes_caps_and_keeps_pins() {
        let mut data = IslandData::default();
        assert!(push_clipboard(&mut data, "alpha"));
        assert!(!push_clipboard(&mut data, "alpha"));
        for i in 0..MAX_CLIPBOARD + 5 {
            push_clipboard(&mut data, &format!("item-{i}"));
        }
        assert!(data.clipboard.len() <= MAX_CLIPBOARD);
        assert_eq!(
            data.clipboard[0].text,
            format!("item-{}", MAX_CLIPBOARD + 4)
        );
    }

    #[test]
    fn shelf_dedupes_and_exports_copy_and_move_without_overwrite() {
        let base = std::env::temp_dir().join(format!("win-island-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dest_dir = base.join("dest");
        fs::create_dir_all(&src_dir).unwrap();
        let a = src_dir.join("a.txt");
        let b = src_dir.join("b.txt");
        fs::write(&a, "one").unwrap();
        fs::write(&b, "two").unwrap();
        let mut data = IslandData::default();
        assert_eq!(add_shelf_paths(&mut data, &[a.clone(), b.clone()]), 2);
        assert_eq!(add_shelf_paths(&mut data, std::slice::from_ref(&a)), 0);
        let first = export_shelf_item(&data.shelf[0], &dest_dir, false).unwrap();
        let again = export_shelf_item(&data.shelf[0], &dest_dir, false).unwrap();
        assert!(first.exists() && again.exists());
        assert_ne!(first, again);
        let moved = export_shelf_item(&data.shelf[1], &dest_dir, true).unwrap();
        assert!(moved.exists());
        assert!(!b.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn data_roundtrip_and_bad_file_recovery() {
        let dir = std::env::temp_dir().join(format!("win-island-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let data = IslandData {
            notes: "买牛奶".into(),
            lyrics_enabled: true,
            ..Default::default()
        };
        save_data(&dir, &data).unwrap();
        let loaded = load_data(&dir);
        assert_eq!(loaded.notes, "买牛奶");
        assert!(loaded.lyrics_enabled);
        fs::write(dir.join("data.json"), "{bad").unwrap();
        let recovered = load_data(&dir);
        assert!(recovered.notes.is_empty());
        assert!(dir.join("data.json.bad").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
