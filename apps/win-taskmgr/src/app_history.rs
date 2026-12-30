//! App history ("应用历史记录") data source.
//!
//! Windows Task Manager normally reads 30-day per-app usage from SRUM (`SRUDB.dat`),
//! which is only readable by an elevated/SYSTEM broker (and needs ETL/ESENT access).
//! For a standard-privilege Rust implementation we keep a persisted local journal:
//! while Task Manager runs we diff each process's cumulative CPU time and I/O counters
//! and accumulate them per executable, saved to `%LOCALAPPDATA%\win-shell-rs\app-history.tsv`.
//!
//! Per-process network byte counters come from ETW (`Microsoft-Windows-Kernel-Network`)
//! or SRUM, both of which require administrator privileges; the Network column therefore
//! shows "—" when those counters are unavailable instead of fabricating a value.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::h_flex;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use win_sysinfo::SystemSnapshot;
use winui_core::ShellPalette;

use crate::format::format_bytes;
use crate::proc_table::ResourceCache;

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

#[derive(Clone, Debug, Default)]
pub struct AppEntry {
    pub key: String,
    pub name: String,
    pub cpu_time_100ns: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub first_seen: u64,
    pub last_seen: u64,
    pub packaged: bool,
    pub path: String,
}

#[derive(Clone)]
struct TrackedProcess {
    key: String,
    create_time: u64,
    cpu_time_100ns: u64,
    read_bytes: u64,
    write_bytes: u64,
}

pub struct AppHistory {
    path: PathBuf,
    since_unix: u64,
    since_date: String,
    entries: BTreeMap<String, AppEntry>,
    tracked: HashMap<u32, TrackedProcess>,
    descriptions: HashMap<String, String>,
    dirty: bool,
    ticks: u32,
}

impl AppHistory {
    pub fn default_path() -> PathBuf {
        if let Some(path) = std::env::var_os("WIN_SHELL_APP_HISTORY") {
            return PathBuf::from(path);
        }
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("win-shell-rs").join("app-history.tsv")
    }

    pub fn open_default() -> Self {
        Self::load(Self::default_path())
    }

    pub fn load(path: PathBuf) -> Self {
        let mut store = Self {
            path,
            since_unix: now_unix(),
            since_date: win_sysinfo::current_local_date(),
            entries: BTreeMap::new(),
            tracked: HashMap::new(),
            descriptions: HashMap::new(),
            dirty: false,
            ticks: 0,
        };
        if let Ok(text) = std::fs::read_to_string(&store.path) {
            for line in text.lines() {
                let cols: Vec<&str> = line.split('\t').collect();
                match cols.as_slice() {
                    ["since", unix, date, ..] => {
                        if let Ok(unix) = unix.parse::<u64>() {
                            store.since_unix = unix;
                        }
                        if !date.is_empty() {
                            store.since_date = (*date).to_string();
                        }
                    }
                    [
                        "entry",
                        key,
                        name,
                        cpu,
                        read,
                        write,
                        first,
                        last,
                        packaged,
                        path,
                        ..,
                    ] => {
                        let Ok(cpu) = cpu.parse::<u64>() else {
                            continue;
                        };
                        let Ok(read) = read.parse::<u64>() else {
                            continue;
                        };
                        let Ok(write) = write.parse::<u64>() else {
                            continue;
                        };
                        let Ok(first) = first.parse::<u64>() else {
                            continue;
                        };
                        let Ok(last) = last.parse::<u64>() else {
                            continue;
                        };
                        store.entries.insert(
                            (*key).to_string(),
                            AppEntry {
                                key: (*key).to_string(),
                                name: (*name).to_string(),
                                cpu_time_100ns: cpu,
                                read_bytes: read,
                                write_bytes: write,
                                first_seen: first,
                                last_seen: last,
                                packaged: *packaged == "1",
                                path: (*path).to_string(),
                            },
                        );
                    }
                    _ => {}
                }
            }
        }
        store
    }

    /// Accumulates per-process counter deltas from a fresh snapshot.
    pub fn observe(&mut self, snapshot: &SystemSnapshot) {
        let now = now_unix();
        let mut alive = HashSet::new();
        for p in &snapshot.processes {
            if p.pid == 0 {
                continue;
            }
            alive.insert(p.pid);
            let key = p.name.to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let path = p.path.clone().unwrap_or_default();
            let packaged = path.to_ascii_lowercase().contains("\\windowsapps\\");
            let friendly = if path.is_empty() {
                p.name.clone()
            } else {
                let description = self
                    .descriptions
                    .entry(path.clone())
                    .or_insert_with(|| win_sysinfo::file_description(&path).unwrap_or_default());
                if description.is_empty() {
                    p.name.clone()
                } else {
                    description.clone()
                }
            };

            let (cpu_delta, read_delta, write_delta) = match self.tracked.get(&p.pid) {
                Some(prev) if prev.key == key && prev.create_time == p.create_time => (
                    p.cpu_time_100ns.saturating_sub(prev.cpu_time_100ns),
                    p.read_bytes.saturating_sub(prev.read_bytes),
                    p.write_bytes.saturating_sub(prev.write_bytes),
                ),
                _ => (0, 0, 0),
            };
            self.tracked.insert(
                p.pid,
                TrackedProcess {
                    key: key.clone(),
                    create_time: p.create_time,
                    cpu_time_100ns: p.cpu_time_100ns,
                    read_bytes: p.read_bytes,
                    write_bytes: p.write_bytes,
                },
            );

            let is_new = !self.entries.contains_key(&key);
            if is_new {
                self.entries.insert(
                    key.clone(),
                    AppEntry {
                        key: key.clone(),
                        name: friendly.clone(),
                        first_seen: now,
                        last_seen: now,
                        packaged,
                        path: path.clone(),
                        ..Default::default()
                    },
                );
            }
            if let Some(entry) = self.entries.get_mut(&key) {
                if entry.name != friendly && !friendly.is_empty() {
                    entry.name = friendly;
                    self.dirty = true;
                }
                if !path.is_empty() && entry.path != path {
                    entry.path = path.clone();
                    entry.packaged = packaged;
                    self.dirty = true;
                }
                if cpu_delta > 0 || read_delta > 0 || write_delta > 0 {
                    entry.cpu_time_100ns = entry.cpu_time_100ns.saturating_add(cpu_delta);
                    entry.read_bytes = entry.read_bytes.saturating_add(read_delta);
                    entry.write_bytes = entry.write_bytes.saturating_add(write_delta);
                    entry.last_seen = now;
                    self.dirty = true;
                }
            }
        }
        self.tracked.retain(|pid, _| alive.contains(pid));
    }

    /// Writes the journal at most every 4 samples unless `force` is set.
    pub fn save_if_due(&mut self, force: bool) {
        self.ticks = self.ticks.wrapping_add(1);
        if !self.dirty && !force {
            return;
        }
        if !force && !self.ticks.is_multiple_of(4) {
            return;
        }
        self.save_now();
    }

    pub fn save_now(&mut self) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut out = String::new();
        out.push_str(&format!(
            "since\t{}\t{}\n",
            self.since_unix,
            sanitize(&self.since_date)
        ));
        for entry in self.entries.values() {
            out.push_str(&format!(
                "entry\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                sanitize(&entry.key),
                sanitize(&entry.name),
                entry.cpu_time_100ns,
                entry.read_bytes,
                entry.write_bytes,
                entry.first_seen,
                entry.last_seen,
                if entry.packaged { "1" } else { "0" },
                sanitize(&entry.path),
            ));
        }
        let tmp = self.path.with_extension("tsv.tmp");
        if std::fs::write(&tmp, out).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
        self.dirty = false;
    }

    /// "Delete usage history": clears accumulated data and restarts counting now.
    pub fn delete_history(&mut self) {
        self.entries.clear();
        self.tracked.clear();
        self.since_unix = now_unix();
        self.since_date = win_sysinfo::current_local_date();
        self.dirty = true;
        self.save_now();
    }

    pub fn since_date(&self) -> &str {
        &self.since_date
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> Vec<AppEntry> {
        self.entries.values().cloned().collect()
    }
}

/// Formats 100 ns units as `H:MM:SS` (Task Manager's CPU time format).
pub fn format_cpu_time(units_100ns: u64) -> String {
    let total_secs = units_100ns / 10_000_000;
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{}:{:02}:{:02}", h, m, s)
}

/// Formats a Unix timestamp relative to now (`刚刚`, `N 秒前`, `N 分钟前`, ...).
pub fn format_last_seen(unix_secs: u64) -> String {
    let now = now_unix();
    let delta = now.saturating_sub(unix_secs);
    if delta < 5 {
        win_locale::tr("刚刚").to_string()
    } else if delta < 60 {
        win_locale::tr_format!("{} 秒前", delta)
    } else if delta < 3600 {
        win_locale::tr_format!("{} 分钟前", delta / 60)
    } else if delta < 86_400 {
        win_locale::tr_format!("{} 小时前", delta / 3600)
    } else {
        win_locale::tr_format!("{} 天前", delta / 86_400)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppSortKey {
    Name,
    CpuTime,
    Read,
    Write,
    LastSeen,
}

#[derive(Clone, Copy)]
struct AppSort {
    col: usize,
    ascending: bool,
}

pub struct AppHistoryTable {
    all: Vec<AppEntry>,
    pub rows: Vec<AppEntry>,
    pub show_all: bool,
    pub total_count: usize,
    sort: AppSort,
    palette: ShellPalette,
    cache: ResourceCache,
}

impl AppHistoryTable {
    pub fn new(palette: ShellPalette) -> Self {
        Self {
            all: Vec::new(),
            rows: Vec::new(),
            show_all: true,
            total_count: 0,
            sort: AppSort {
                col: 1,
                ascending: false,
            },
            palette,
            cache: ResourceCache::default(),
        }
    }

    pub fn set_entries(&mut self, entries: Vec<AppEntry>) {
        self.total_count = entries.len();
        self.all = entries;
        self.rebuild();
    }

    pub fn set_show_all(&mut self, show_all: bool) {
        self.show_all = show_all;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.rows = self
            .all
            .iter()
            .filter(|entry| self.show_all || entry.packaged)
            .cloned()
            .collect();
        let key = self.sort_key();
        let ascending = self.sort.ascending;
        self.rows.sort_by(|a, b| {
            let primary = match key {
                AppSortKey::Name => a
                    .name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase()),
                AppSortKey::CpuTime => a.cpu_time_100ns.cmp(&b.cpu_time_100ns),
                AppSortKey::Read => a.read_bytes.cmp(&b.read_bytes),
                AppSortKey::Write => a.write_bytes.cmp(&b.write_bytes),
                AppSortKey::LastSeen => a.last_seen.cmp(&b.last_seen),
            };
            let primary = if ascending {
                primary
            } else {
                primary.reverse()
            };
            primary.then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        });
    }

    fn sort_key(&self) -> AppSortKey {
        match self.sort.col {
            0 => AppSortKey::Name,
            1 => AppSortKey::CpuTime,
            3 => AppSortKey::Read,
            4 => AppSortKey::Write,
            _ => AppSortKey::LastSeen,
        }
    }

    fn click_header(&mut self, col: usize) -> bool {
        if col == 2 {
            return false; // Network column is unavailable without elevation
        }
        if self.sort.col == col {
            self.sort.ascending = !self.sort.ascending;
        } else {
            self.sort.col = col;
            self.sort.ascending = true;
        }
        self.rebuild();
        true
    }

    fn header_state(&self, col: usize) -> Option<(bool, bool)> {
        if col == 2 {
            return None;
        }
        Some((self.sort.col == col, self.sort.ascending))
    }

    pub fn text(&self, row: usize, col: usize) -> Option<SharedString> {
        let entry = self.rows.get(row)?;
        Some(match col {
            0 => entry.name.clone().into(),
            1 => format_cpu_time(entry.cpu_time_100ns).into(),
            2 => "—".into(),
            3 => format_bytes(entry.read_bytes).into(),
            4 => format_bytes(entry.write_bytes).into(),
            _ => format_last_seen(entry.last_seen).into(),
        })
    }
}

impl TableDelegate for AppHistoryTable {
    fn columns_count(&self, _: &App) -> usize {
        6
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        match col {
            0 => Column::new("name", win_locale::tr("名称"))
                .width(px(260.))
                .resizable(true)
                .movable(false),
            1 => Column::new("cpu_time", win_locale::tr("CPU 时间"))
                .width(px(110.))
                .text_right()
                .resizable(true)
                .movable(false),
            2 => Column::new("network", win_locale::tr("网络"))
                .width(px(96.))
                .text_right()
                .resizable(true)
                .movable(false),
            3 => Column::new("read", win_locale::tr("磁盘读取"))
                .width(px(110.))
                .text_right()
                .resizable(true)
                .movable(false),
            4 => Column::new("write", win_locale::tr("磁盘写入"))
                .width(px(110.))
                .text_right()
                .resizable(true)
                .movable(false),
            _ => Column::new("last_seen", win_locale::tr("最近活动"))
                .width(px(120.))
                .resizable(true)
                .movable(false),
        }
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let col = self.column(col_ix, cx);
        let label = col.name;
        let right = matches!(col_ix, 1..=4);
        let sortable = col_ix != 2;
        let state = self.header_state(col_ix);
        let palette = self.palette;
        let entity = cx.entity();
        h_flex()
            .id(("history-th", col_ix))
            .w_full()
            .h_full()
            .items_center()
            .gap_1()
            .when(right, |d| d.justify_end())
            .when(!right, |d| d.justify_between())
            .when(sortable, |d| {
                d.cursor_pointer().on_click(move |_, _, cx: &mut App| {
                    entity.update(cx, |table, cx| {
                        if table.delegate_mut().click_header(col_ix) {
                            table.refresh(cx);
                            cx.notify();
                        }
                    });
                })
            })
            .child(div().truncate().child(label))
            .when(sortable, |d| {
                d.child(
                    div()
                        .w(px(14.))
                        .flex_shrink_0()
                        .text_center()
                        .text_xs()
                        .text_color(rgb(match state {
                            Some((true, _)) => palette.accent,
                            _ => 0x7a7a7a,
                        }))
                        .child(match state {
                            Some((true, true)) => "▲",
                            Some((true, false)) => "▼",
                            _ => "⇅",
                        }),
                )
            })
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if col_ix == 2 {
            return;
        }
        self.sort.col = col_ix;
        self.sort.ascending = matches!(sort, ColumnSort::Ascending);
        self.rebuild();
        cx.notify();
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("app-history-row", row))
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        self.text(row, col)
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(entry) = self.rows.get(row).cloned() else {
            return div().into_any_element();
        };
        let palette = self.palette;
        if col == 0 {
            let icon = self.cache.icon(&entry.path);
            return h_flex()
                .size_full()
                .items_center()
                .gap_2()
                .text_color(rgb(palette.text))
                .child(
                    div()
                        .size(px(18.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(icon.map(|image| img(image).size(px(18.)))),
                )
                .child(div().min_w_0().truncate().child(entry.name))
                .into_any_element();
        }
        let label = self.text(row, col).unwrap_or_default();
        let is_number = matches!(col, 1..=4);
        h_flex()
            .size_full()
            .items_center()
            .when(is_number, |d| d.justify_end())
            .text_color(rgb(if col == 2 {
                0x8a8a8a
            } else if is_number {
                0xcfcfcf
            } else {
                palette.text
            }))
            .child(label)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{AppEntry, AppHistory, AppHistoryTable, format_cpu_time, format_last_seen};
    use std::time::Duration;
    use win_sysinfo::{ProcessSample, SystemSnapshot};
    use winui_core::ShellPalette;

    fn snapshot(processes: Vec<ProcessSample>, secs: u64) -> SystemSnapshot {
        SystemSnapshot {
            processes,
            interval: Duration::from_secs(secs),
            ..Default::default()
        }
    }

    #[test]
    fn accumulates_counter_deltas_and_persists_history() {
        let path = std::env::temp_dir().join(format!(
            "win-shell-rs-app-history-test-{}.tsv",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut store = AppHistory::load(path.clone());
        store.delete_history();

        // First sample establishes the baseline (lifetime counters are not counted).
        store.observe(&snapshot(
            vec![ProcessSample {
                pid: 100,
                name: "demo.exe".into(),
                cpu_time_100ns: 1_000_000_000,
                read_bytes: 1_000,
                write_bytes: 2_000,
                create_time: 7,
                path: Some("C:\\Apps\\demo.exe".into()),
                ..Default::default()
            }],
            1,
        ));
        let entry = store
            .entries()
            .into_iter()
            .find(|e| e.key == "demo.exe")
            .unwrap();
        assert_eq!(entry.cpu_time_100ns, 0);
        assert_eq!(entry.read_bytes, 0);

        // Second sample adds deltas.
        store.observe(&snapshot(
            vec![ProcessSample {
                pid: 100,
                name: "demo.exe".into(),
                cpu_time_100ns: 1_050_000_000,
                read_bytes: 4_000,
                write_bytes: 6_000,
                create_time: 7,
                path: Some("C:\\Apps\\demo.exe".into()),
                ..Default::default()
            }],
            1,
        ));
        store.save_now();
        let entry = store
            .entries()
            .into_iter()
            .find(|e| e.key == "demo.exe")
            .unwrap();
        assert_eq!(entry.cpu_time_100ns, 50_000_000);
        assert_eq!(entry.read_bytes, 3_000);
        assert_eq!(entry.write_bytes, 4_000);

        // Reload from disk.
        let reloaded = AppHistory::load(path.clone());
        let entry = reloaded
            .entries()
            .into_iter()
            .find(|e| e.key == "demo.exe")
            .unwrap();
        assert_eq!(entry.cpu_time_100ns, 50_000_000);
        assert_eq!(entry.read_bytes, 3_000);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn formats_cpu_time_and_relative_age() {
        assert_eq!(format_cpu_time(0), "0:00:00");
        assert_eq!(format_cpu_time(540_000_000), "0:00:54");
        assert_eq!(format_cpu_time(36_610_000_000), "1:01:01");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(format_last_seen(now), "刚刚");
        assert_eq!(format_last_seen(now.saturating_sub(120)), "2 分钟前");
    }

    #[test]
    fn table_filters_packaged_only_and_sorts_by_cpu_time() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut table =
            AppHistoryTable::new(ShellPalette::for_mode(winui_core::SurfaceMode::Solid));
        table.set_entries(vec![
            AppEntry {
                key: "a.exe".into(),
                name: "Alpha".into(),
                cpu_time_100ns: 10,
                last_seen: now,
                ..Default::default()
            },
            AppEntry {
                key: "b.exe".into(),
                name: "Beta".into(),
                cpu_time_100ns: 90,
                last_seen: now,
                ..Default::default()
            },
            AppEntry {
                key: "c.exe".into(),
                name: "Packaged".into(),
                cpu_time_100ns: 50,
                packaged: true,
                last_seen: now,
                ..Default::default()
            },
        ]);
        assert_eq!(table.text(0, 0).as_deref(), Some("Beta"));
        assert_eq!(table.text(0, 1).as_deref(), Some("0:00:00"));
        assert_eq!(table.text(0, 2).as_deref(), Some("—"));

        table.set_show_all(false);
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0].name, "Packaged");

        table.set_show_all(true);
        assert!(table.click_header(0));
        assert_eq!(table.rows[0].name, "Alpha");
    }
}
