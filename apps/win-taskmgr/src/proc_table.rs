//! Process data delegates for the Task Manager tables.
//!
//! - `ProcessTable`: the Processes page — app groups / background processes, friendly
//!   names, shell icons, efficiency-mode state, row action buttons and a right-click menu.
//! - `DetailsTable`: the flat Details page (adds commit size, handles and image path).
//!
//! Sorting is driven by clicks on the whole column header (`render_th`), with our own
//! arrow indicator so the delegate's sort state and the header stay in sync.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::StyledExt;
use gpui_kit::component::h_flex;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use win_sysinfo::{
    SystemSnapshot, file_description, focus_process_window, open_file_location, show_properties,
};
use winui_core::{ShellPalette, themed_rgb, themed_rgba};

use crate::TaskManagerApp;
use crate::format::{format_bytes, format_cpu, format_network_rate, format_rate};

/// Shared back-pointer from table delegates to the owning application.
pub type AppHandle = Rc<RefCell<Option<WeakEntity<TaskManagerApp>>>>;
/// Shared set of collapsed app-group keys (persists across 1.2 s snapshot refreshes).
pub type CollapsedGroups = Rc<RefCell<HashSet<String>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Synthetic section label: 应用 (N)
    SectionApps,
    /// Synthetic section label: 后台进程 (N)
    SectionBackground,
    /// Aggregate row for a windowed application (multiple processes with the same image).
    AppGroup,
    /// Child process of an expanded application group.
    AppChild,
    /// Background process (no visible top-level window).
    Background,
}

/// Windows Task Manager's power-usage buckets. Windows derives these from
/// resource activity (CPU, GPU, disk) rather than measuring watts directly; we
/// use the same transparent heuristic and never present them as measured power.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum PowerUsage {
    #[default]
    VeryLow,
    Low,
    Moderate,
    High,
    VeryHigh,
}

impl PowerUsage {
    pub fn from_score(score: f32) -> Self {
        if score >= 40.0 {
            Self::VeryHigh
        } else if score >= 15.0 {
            Self::High
        } else if score >= 5.0 {
            Self::Moderate
        } else if score >= 1.0 {
            Self::Low
        } else {
            Self::VeryLow
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::VeryLow => win_locale::tr("非常低"),
            Self::Low => win_locale::tr("低"),
            Self::Moderate => win_locale::tr("中"),
            Self::High => win_locale::tr("高"),
            Self::VeryHigh => win_locale::tr("非常高"),
        }
    }
}

/// Heuristic power score: CPU% + 0.6 × GPU% + disk MB/s × 0.25.
pub fn power_score(cpu: f32, gpu: f32, disk_per_sec: u64) -> f32 {
    let disk_mb_s = disk_per_sec as f32 / (1024.0 * 1024.0);
    cpu.max(0.0) + gpu.clamp(0.0, 100.0) * 0.6 + disk_mb_s * 0.25
}

/// Per-PID history used for the power-usage trend column. The trend is an
/// exponentially smoothed score, matching Task Manager's "direction over time"
/// column while still mapping to the same five labels.
#[derive(Default)]
pub struct PowerHistory {
    ema: HashMap<u32, f32>,
}

impl PowerHistory {
    pub fn observe(&mut self, pid: u32, score: f32) -> f32 {
        let next = match self.ema.get(&pid) {
            Some(prev) => prev * 0.85 + score * 0.15,
            None => score,
        };
        self.ema.insert(pid, next);
        next
    }

    pub fn retain_pids(&mut self, pids: &HashSet<u32>) {
        self.ema.retain(|pid, _| pids.contains(pid));
    }
}

#[derive(Clone, Debug)]
pub struct ProcRow {
    pub kind: RowKind,
    /// Friendly display name (version-resource FileDescription, or image name fallback).
    pub name: SharedString,
    /// Raw image file name, e.g. `explorer.exe`.
    pub exe_name: SharedString,
    pub pid: u32,
    pub pids: Vec<u32>,
    pub group_key: Option<String>,
    pub expanded: bool,
    pub has_window: bool,
    pub protected: bool,
    pub efficiency: bool,
    pub cpu: f32,
    pub memory: u64,
    pub disk_per_sec: u64,
    /// Combined send+receive throughput; `None` when ETW capture is unavailable.
    pub network_per_sec: Option<u64>,
    pub gpu: f32,
    pub gpu_engine: SharedString,
    pub power_score: f32,
    pub power_usage: PowerUsage,
    pub power_trend_score: f32,
    pub power_trend: PowerUsage,
    pub threads: u32,
    pub private_bytes: u64,
    pub handles: u32,
    pub path: SharedString,
    /// Group member count (0 for non-groups).
    pub child_count: usize,
    /// Terminal Services session that owns the process (0 = services).
    pub session_id: u32,
}

impl ProcRow {
    pub fn is_section(&self) -> bool {
        matches!(self.kind, RowKind::SectionApps | RowKind::SectionBackground)
    }

    pub fn is_group(&self) -> bool {
        self.kind == RowKind::AppGroup
    }

    fn status_text(&self) -> SharedString {
        if self.protected {
            win_locale::tr("受保护").into()
        } else {
            win_locale::tr("正在运行").into()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Pid,
    Status,
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
    GpuEngine,
    PowerUsage,
    PowerTrend,
    Threads,
    PrivateBytes,
    Handles,
    Path,
}

/// Builds friendly names and icons once per image path; both are cached for the
/// lifetime of the table so repeated 1.2 s snapshots do not touch version resources.
#[derive(Default)]
pub(crate) struct ResourceCache {
    descriptions: HashMap<String, String>,
    icons: HashMap<String, Option<Arc<Image>>>,
}

impl ResourceCache {
    pub(crate) fn friendly_name(&mut self, exe: &str, path: &str) -> String {
        if path.is_empty() {
            return exe.to_string();
        }
        let cached = self
            .descriptions
            .entry(path.to_string())
            .or_insert_with(|| file_description(path).unwrap_or_default());
        if cached.is_empty() {
            exe.to_string()
        } else {
            cached.clone()
        }
    }

    pub(crate) fn icon(&mut self, path: &str) -> Option<Arc<Image>> {
        if path.is_empty() {
            return None;
        }
        self.icons
            .entry(path.to_string())
            .or_insert_with(|| {
                win_fs::extract_icon_png(Path::new(path), false, 20)
                    .ok()
                    .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)))
            })
            .clone()
    }
}

/// WinShell's shell host and Start menu are part of the OS shell itself, not
/// user-facing applications. Like explorer.exe on a stock Windows desktop they
/// stay in Background processes instead of appearing under Apps when their
/// shell windows are visible.
fn is_internal_shell_process(pid: u32, exe_name: &str) -> bool {
    let name = exe_name.to_ascii_lowercase();
    if !matches!(
        name.as_str(),
        "win-shell.exe" | "win-shell-host.exe" | "win-start.exe"
    ) {
        return false;
    }
    internal_shell_process_from(&name, win_sysinfo::process_args(pid).as_deref())
}

/// Single-exe `win-shell.exe` only hides `host`/`start` modes; `files`,
/// `taskmgr` and `island` are user-facing apps. If another process's command
/// line cannot be read, keep it visible rather than hiding user windows.
fn internal_shell_process_from(name: &str, args: Option<&[String]>) -> bool {
    if !matches!(
        name,
        "win-shell.exe" | "win-shell-host.exe" | "win-start.exe"
    ) {
        return false;
    }
    let mode = args
        .and_then(|argv| argv.get(1))
        .map(|arg| arg.to_ascii_lowercase());
    if matches!(mode.as_deref(), Some("files" | "taskmgr" | "island")) {
        return false;
    }
    if name == "win-shell.exe" {
        return args.is_some();
    }
    true
}

/// Converts a snapshot into flat individual process rows.
fn build_base_rows(
    snapshot: &SystemSnapshot,
    last_io: &mut HashMap<u32, u64>,
    cache: &mut ResourceCache,
    power: &mut PowerHistory,
) -> Vec<ProcRow> {
    let secs = snapshot.interval.as_secs_f64();
    let visible: HashSet<u32> = snapshot.visible_app_pids.iter().copied().collect();
    let network_available = snapshot.network_available;
    let mut new_io = HashMap::with_capacity(snapshot.processes.len());
    let mut pids = HashSet::with_capacity(snapshot.processes.len());
    let rows = snapshot
        .processes
        .iter()
        .map(|p| {
            pids.insert(p.pid);
            let total_io = p.read_bytes.saturating_add(p.write_bytes);
            new_io.insert(p.pid, total_io);
            let disk_per_sec = match (last_io.get(&p.pid), secs > 0.05) {
                (Some(prev), true) => (total_io.saturating_sub(*prev) as f64 / secs) as u64,
                _ => 0,
            };
            let w = p.working_set_bytes;
            let gpu = p.gpu_percent.clamp(0.0, 100.0);
            let score = power_score(p.cpu_percent, gpu, disk_per_sec);
            let trend_score = power.observe(p.pid, score);
            let network_per_sec = network_available.then(|| {
                snapshot
                    .network_bytes_per_sec_by_pid
                    .get(&p.pid)
                    .copied()
                    .unwrap_or(0)
            });
            let protected = p.open_error.is_some();
            let path = p.path.clone().unwrap_or_default();
            let friendly = cache.friendly_name(&p.name, &path);
            let key = p.name.to_ascii_lowercase();
            ProcRow {
                kind: RowKind::Background,
                name: friendly.into(),
                exe_name: p.name.clone().into(),
                pid: p.pid,
                pids: vec![p.pid],
                group_key: (!key.is_empty()).then_some(key),
                expanded: true,
                has_window: visible.contains(&p.pid) && !is_internal_shell_process(p.pid, &p.name),
                protected,
                efficiency: p.efficiency_mode,
                cpu: p.cpu_percent,
                memory: w,
                disk_per_sec,
                network_per_sec,
                gpu,
                gpu_engine: p.gpu_engine.clone().unwrap_or_default().into(),
                power_score: score,
                power_usage: PowerUsage::from_score(score),
                power_trend_score: trend_score,
                power_trend: PowerUsage::from_score(trend_score),
                threads: p.threads,
                private_bytes: p.private_bytes,
                handles: p.handles,
                path: path.into(),
                child_count: 0,
                session_id: p.session_id,
            }
        })
        .collect();
    *last_io = new_io;
    power.retain_pids(&pids);
    rows
}

fn compare_rows(a: &ProcRow, b: &ProcRow, key: SortKey) -> Ordering {
    match key {
        SortKey::Name => a
            .name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase()),
        SortKey::Pid => a.pid.cmp(&b.pid),
        SortKey::Status => a.status_text().cmp(&b.status_text()),
        SortKey::Cpu => a.cpu.total_cmp(&b.cpu),
        SortKey::Memory => a.memory.cmp(&b.memory),
        SortKey::Disk => a.disk_per_sec.cmp(&b.disk_per_sec),
        SortKey::Network => a
            .network_per_sec
            .unwrap_or(0)
            .cmp(&b.network_per_sec.unwrap_or(0)),
        SortKey::Gpu => a.gpu.total_cmp(&b.gpu),
        SortKey::PowerUsage => a.power_score.total_cmp(&b.power_score),
        SortKey::PowerTrend => a.power_trend_score.total_cmp(&b.power_trend_score),
        SortKey::GpuEngine => a
            .gpu_engine
            .to_ascii_lowercase()
            .cmp(&b.gpu_engine.to_ascii_lowercase()),
        SortKey::Threads => a.threads.cmp(&b.threads),
        SortKey::PrivateBytes => a.private_bytes.cmp(&b.private_bytes),
        SortKey::Handles => a.handles.cmp(&b.handles),
        SortKey::Path => a
            .path
            .to_ascii_lowercase()
            .cmp(&b.path.to_ascii_lowercase()),
    }
}

/// Stable row ordering: primary key in the requested direction, ties broken by name
/// (ascending) and then PID so rows never jump around while values are equal.
pub fn sort_rows(rows: &mut [ProcRow], key: SortKey, ascending: bool) {
    rows.sort_by(|a, b| {
        let primary = if ascending {
            compare_rows(a, b, key)
        } else {
            compare_rows(a, b, key).reverse()
        };
        primary
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| {
                a.exe_name
                    .to_ascii_lowercase()
                    .cmp(&b.exe_name.to_ascii_lowercase())
            })
            .then_with(|| a.pid.cmp(&b.pid))
    });
}

fn row_matches(row: &ProcRow, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let pid_filter = filter.parse::<u32>().ok();
    let path_hit = !row.path.is_empty() && row.path.to_ascii_lowercase().contains(filter);
    row.name.to_ascii_lowercase().contains(filter)
        || row.exe_name.to_ascii_lowercase().contains(filter)
        || path_hit
        || pid_filter == Some(row.pid)
}

fn filter_rows(all: &[ProcRow], filter: &str) -> Vec<ProcRow> {
    all.iter()
        .filter(|r| row_matches(r, filter))
        .cloned()
        .collect()
}

fn section_row(kind: RowKind, label: String, key: &str, expanded: bool) -> ProcRow {
    ProcRow {
        kind,
        name: label.into(),
        exe_name: "".into(),
        pid: 0,
        pids: Vec::new(),
        group_key: Some(key.to_string()),
        expanded,
        has_window: false,
        protected: false,
        efficiency: false,
        cpu: 0.0,
        memory: 0,
        disk_per_sec: 0,
        network_per_sec: None,
        gpu: 0.0,
        gpu_engine: "".into(),
        power_score: 0.0,
        power_usage: PowerUsage::VeryLow,
        power_trend_score: 0.0,
        power_trend: PowerUsage::VeryLow,
        threads: 0,
        private_bytes: 0,
        handles: 0,
        path: "".into(),
        child_count: 0,
        session_id: 0,
    }
}

fn aggregate_group(members: &[ProcRow], main: &ProcRow, expanded: bool) -> ProcRow {
    let mut agg = main.clone();
    agg.kind = RowKind::AppGroup;
    agg.pids = members.iter().map(|r| r.pid).collect();
    agg.cpu = members.iter().map(|r| r.cpu).sum();
    agg.memory = members.iter().map(|r| r.memory).sum();
    agg.disk_per_sec = members.iter().map(|r| r.disk_per_sec).sum();
    agg.network_per_sec = if members.iter().all(|r| r.network_per_sec.is_none()) {
        None
    } else {
        Some(
            members
                .iter()
                .filter_map(|r| r.network_per_sec)
                .fold(0u64, |acc, v| acc.saturating_add(v)),
        )
    };
    agg.power_score = members.iter().map(|r| r.power_score).sum();
    agg.power_usage = PowerUsage::from_score(agg.power_score);
    agg.power_trend_score = members.iter().map(|r| r.power_trend_score).sum();
    agg.power_trend = PowerUsage::from_score(agg.power_trend_score);
    agg.gpu = members.iter().map(|r| r.gpu).sum::<f32>().clamp(0.0, 100.0);
    if let Some(busiest) = members
        .iter()
        .filter(|r| !r.gpu_engine.is_empty())
        .max_by(|a, b| a.gpu.total_cmp(&b.gpu))
    {
        agg.gpu_engine = busiest.gpu_engine.clone();
    }
    agg.threads = members.iter().map(|r| r.threads).sum();
    agg.private_bytes = members.iter().map(|r| r.private_bytes).sum();
    agg.handles = members.iter().map(|r| r.handles).sum();
    agg.efficiency = !members.is_empty() && members.iter().all(|r| r.efficiency);
    agg.protected = members.iter().any(|r| r.protected);
    agg.has_window = true;
    agg.expanded = expanded;
    agg.child_count = members.len();
    agg
}

#[derive(Clone, Copy)]
enum TableKind {
    Processes,
    Details,
}

impl TableKind {
    fn sort_key(self, col: usize) -> Option<SortKey> {
        match (self, col) {
            (Self::Processes, 0) => Some(SortKey::Name),
            (Self::Processes, 1) => Some(SortKey::Pid),
            (Self::Processes, 2) => Some(SortKey::Status),
            (Self::Processes, 3) => Some(SortKey::Cpu),
            (Self::Processes, 4) => Some(SortKey::Memory),
            (Self::Processes, 5) => Some(SortKey::Disk),
            (Self::Processes, 6) => Some(SortKey::Network),
            (Self::Processes, 7) => Some(SortKey::Gpu),
            (Self::Processes, 8) => Some(SortKey::GpuEngine),
            (Self::Processes, 9) => Some(SortKey::PowerUsage),
            (Self::Processes, 10) => Some(SortKey::PowerTrend),
            (Self::Processes, 11) => Some(SortKey::Threads),
            (Self::Processes, _) => None,
            (Self::Details, 0) => Some(SortKey::Name),
            (Self::Details, 1) => Some(SortKey::Pid),
            (Self::Details, 2) => Some(SortKey::Status),
            (Self::Details, 3) => Some(SortKey::Cpu),
            (Self::Details, 4) => Some(SortKey::Memory),
            (Self::Details, 5) => Some(SortKey::PrivateBytes),
            (Self::Details, 6) => Some(SortKey::Threads),
            (Self::Details, 7) => Some(SortKey::Handles),
            (Self::Details, 8) => Some(SortKey::Gpu),
            (Self::Details, 9) => Some(SortKey::Path),
            (Self::Details, _) => None,
        }
    }

    /// Default ordering: memory descending (matches Win11 Task Manager).
    fn default_sort(self) -> (usize, bool) {
        (4, false)
    }
}

/// Shared sorting state for both process tables.
#[derive(Clone, Copy)]
struct SortState {
    kind: TableKind,
    col: usize,
    ascending: bool,
}

impl SortState {
    fn new(kind: TableKind) -> Self {
        let (col, ascending) = kind.default_sort();
        Self {
            kind,
            col,
            ascending,
        }
    }

    fn key(self) -> SortKey {
        self.kind.sort_key(self.col).unwrap_or(SortKey::Memory)
    }

    fn apply_sort(&mut self, col: usize, sort: ColumnSort) -> bool {
        if self.kind.sort_key(col).is_none() {
            return false;
        }
        match sort {
            ColumnSort::Ascending => {
                self.col = col;
                self.ascending = true;
            }
            ColumnSort::Descending => {
                self.col = col;
                self.ascending = false;
            }
            ColumnSort::Default => {
                let (col, ascending) = self.kind.default_sort();
                self.col = col;
                self.ascending = ascending;
            }
        }
        true
    }

    /// Windows Task Manager behavior: first click on a new column sorts descending
    /// for numeric columns (CPU / memory / PID ...) and ascending for the name column;
    /// subsequent clicks on the active column flip the direction.
    fn click_header(&mut self, col: usize) -> bool {
        let Some(key) = self.kind.sort_key(col) else {
            return false;
        };
        if self.col == col {
            self.ascending = !self.ascending;
        } else {
            self.col = col;
            self.ascending = matches!(key, SortKey::Name | SortKey::Status);
        }
        true
    }

    fn header_state(&self, col: usize) -> Option<(bool, bool)> {
        self.kind.sort_key(col)?;
        Some((self.col == col, self.ascending))
    }
}

fn header_arrow(active: bool, ascending: bool) -> &'static str {
    if active {
        if ascending { "▲" } else { "▼" }
    } else {
        "⇅"
    }
}

// ---------------------------------------------------------------------------
// Processes page table
// ---------------------------------------------------------------------------

pub struct ProcessTable {
    /// Rows currently displayed (section headers, app groups, children, background).
    pub rows: Vec<ProcRow>,
    pub filter: String,
    pub total_count: usize,
    base: Vec<ProcRow>,
    last_io: HashMap<u32, u64>,
    power: PowerHistory,
    sort: SortState,
    palette: ShellPalette,
    cache: ResourceCache,
    collapsed: CollapsedGroups,
    /// App groups already seen since they last appeared. Native Task Manager
    /// collapses every new multi-process app group by default; an explicit
    /// expand (removing the key from `collapsed`) is remembered while the app
    /// stays open, and a closed/reopened app starts collapsed again.
    known_groups: HashSet<String>,
    app: AppHandle,
}

impl ProcessTable {
    pub fn new(palette: ShellPalette, collapsed: CollapsedGroups, app: AppHandle) -> Self {
        Self {
            rows: Vec::new(),
            filter: String::new(),
            total_count: 0,
            base: Vec::new(),
            last_io: HashMap::new(),
            power: PowerHistory::default(),
            sort: SortState::new(TableKind::Processes),
            palette,
            cache: ResourceCache::default(),
            collapsed,
            known_groups: HashSet::new(),
            app,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: &SystemSnapshot) {
        self.base = build_base_rows(
            snapshot,
            &mut self.last_io,
            &mut self.cache,
            &mut self.power,
        );
        self.total_count = self.base.len();
        self.rebuild();
    }

    /// All individual (ungrouped) processes from the most recent snapshot.
    pub fn individual_rows(&self) -> &[ProcRow] {
        &self.base
    }

    pub fn set_filter(&mut self, query: String) {
        self.filter = query.trim().to_ascii_lowercase();
        self.rebuild();
    }

    /// Called from chevron / context-menu listeners after mutating `collapsed`.
    pub fn rebuild_rows(&mut self) {
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let filter = self.filter.clone();

        // Identify windowed applications by image key; all processes sharing that image
        // (renderer/GPU/utility children) join the same group.
        let mut app_keys: HashMap<String, ()> = HashMap::new();
        for row in &self.base {
            if row.has_window
                && let Some(key) = &row.group_key
            {
                app_keys.insert(key.clone(), ());
            }
        }

        let mut grouped: HashMap<String, Vec<ProcRow>> = HashMap::new();
        let mut background: Vec<ProcRow> = Vec::new();
        for row in &self.base {
            if let Some(key) = &row.group_key
                && app_keys.contains_key(key)
            {
                grouped.entry(key.clone()).or_default().push(row.clone());
                continue;
            }
            background.push(row.clone());
        }

        let mut groups: Vec<(ProcRow, Vec<ProcRow>, bool)> = Vec::new();
        for (_key, members) in grouped {
            let main = members
                .iter()
                .find(|r| r.has_window)
                .unwrap_or(&members[0])
                .clone();
            let title_matches = filter.is_empty()
                || row_matches(&main, &filter)
                || main.name.to_ascii_lowercase().contains(&filter);
            let filtered_members: Vec<ProcRow> = if title_matches {
                members
            } else {
                members
                    .into_iter()
                    .filter(|r| row_matches(r, &filter))
                    .collect()
            };
            if filtered_members.is_empty() {
                continue;
            }
            let main = filtered_members
                .iter()
                .find(|r| r.has_window)
                .unwrap_or(&filtered_members[0])
                .clone();
            let agg = aggregate_group(&filtered_members, &main, false);
            if filtered_members.len() == 1 {
                // A single-process app is shown as one row (no duplicate child row).
                groups.push((agg, Vec::new(), false));
            } else {
                groups.push((agg, filtered_members, false));
            }
        }

        // Default-collapse multi-process app groups like Task Manager. New
        // groups are added to the shared `collapsed` set once; chevron/context
        // menu interactions remove the key to expand and it stays expanded
        // across 1.2 s refreshes until the app exits. While searching, keep
        // matches expanded and do not disturb the remembered state.
        let collapsed_now = if filter.is_empty() {
            let current_multi: HashSet<String> = groups
                .iter()
                .filter(|(_, members, _)| members.len() > 1)
                .filter_map(|(agg, _, _)| agg.group_key.clone())
                .collect();
            self.known_groups.retain(|key| current_multi.contains(key));
            let mut collapsed_set = self.collapsed.borrow_mut();
            for key in &current_multi {
                if self.known_groups.insert(key.clone()) {
                    collapsed_set.insert(key.clone());
                }
            }
            collapsed_set.clone()
        } else {
            self.collapsed.borrow().clone()
        };
        for (agg, members, _) in &mut groups {
            let key = agg.group_key.clone().unwrap_or_default();
            let expanded =
                members.len() > 1 && (!filter.is_empty() || !collapsed_now.contains(&key));
            agg.expanded = expanded;
        }

        // Background filtering.
        background.retain(|r| row_matches(r, &filter));

        let key = self.sort.key();
        let ascending = self.sort.ascending;
        groups.sort_by(|a, b| {
            let primary = compare_rows(&a.0, &b.0, key);
            let primary = if ascending {
                primary
            } else {
                primary.reverse()
            };
            primary
                .then_with(|| {
                    a.0.name
                        .to_ascii_lowercase()
                        .cmp(&b.0.name.to_ascii_lowercase())
                })
                .then_with(|| a.0.pid.cmp(&b.0.pid))
        });
        sort_rows(&mut background, key, ascending);

        let mut rows = Vec::new();
        let apps_expanded = !collapsed_now.contains("section:apps") || !filter.is_empty();
        let background_expanded =
            !collapsed_now.contains("section:background") || !filter.is_empty();
        if !groups.is_empty() {
            rows.push(section_row(
                RowKind::SectionApps,
                win_locale::tr_format!("应用 ({})", groups.len()),
                "section:apps",
                apps_expanded,
            ));
            if apps_expanded {
                for (agg, mut members, _) in groups {
                    let expanded = agg.expanded;
                    rows.push(agg);
                    if expanded {
                        sort_rows(&mut members, key, ascending);
                        for mut child in members {
                            child.kind = RowKind::AppChild;
                            rows.push(child);
                        }
                    }
                }
            }
        }
        if !background.is_empty() {
            rows.push(section_row(
                RowKind::SectionBackground,
                win_locale::tr_format!("后台进程 ({})", background.len()),
                "section:background",
                background_expanded,
            ));
            if background_expanded {
                for row in background {
                    rows.push(row);
                }
            }
        }
        self.rows = rows;
    }

    pub(crate) fn pid_at(&self, row: usize) -> Option<u32> {
        self.rows
            .get(row)
            .filter(|r| !r.is_section())
            .map(|r| r.pid)
    }

    pub fn visible_process_count(&self) -> usize {
        self.rows
            .iter()
            .map(|r| match r.kind {
                RowKind::SectionApps | RowKind::SectionBackground | RowKind::AppChild => 0,
                RowKind::AppGroup => r.child_count.max(1),
                RowKind::Background => 1,
            })
            .sum()
    }

    #[cfg(test)]
    pub fn text(&self, row: usize, col: usize) -> Option<SharedString> {
        let r = self.rows.get(row)?;
        if r.is_section() {
            return Some(if col == 0 { r.name.clone() } else { "".into() });
        }
        Some(match col {
            0 => r.name.clone(),
            1 => r.pid.to_string().into(),
            2 => r.status_text(),
            3 => format_cpu(r.cpu).into(),
            4 => format_bytes(r.memory).into(),
            5 => format_rate(r.disk_per_sec).into(),
            6 => match r.network_per_sec {
                Some(rate) => format_network_rate(rate).into(),
                None => "—".into(),
            },
            7 => format_cpu(r.gpu).into(),
            8 => {
                if r.gpu_engine.is_empty() {
                    "—".into()
                } else {
                    r.gpu_engine.clone()
                }
            }
            9 => r.power_usage.label().into(),
            10 => r.power_trend.label().into(),
            11 => r.threads.to_string().into(),
            _ => "".into(),
        })
    }

    fn click_header(&mut self, col: usize) -> bool {
        let changed = self.sort.click_header(col);
        if changed {
            self.rebuild();
        }
        changed
    }

    fn header_state(&self, col: usize) -> Option<(bool, bool)> {
        self.sort.header_state(col)
    }

    fn menu_for(
        &self,
        row: ProcRow,
        menu: PopupMenu,
        table_entity: Entity<TableState<ProcessTable>>,
    ) -> PopupMenu {
        if row.is_section() {
            let key = row.group_key.clone().unwrap_or_default();
            let collapsed = self.collapsed.clone();
            let label = if row.expanded {
                win_locale::tr("折叠")
            } else {
                win_locale::tr("展开")
            };
            return menu.item(
                PopupMenuItem::new(label).on_click(move |_, _, cx: &mut App| {
                    {
                        let mut set = collapsed.borrow_mut();
                        if !set.remove(&key) {
                            set.insert(key.clone());
                        }
                    }
                    table_entity.update(cx, |table, cx| {
                        table.delegate_mut().rebuild_rows();
                        table.refresh(cx);
                        cx.notify();
                    });
                }),
            );
        }
        let mut menu = menu;
        if row.is_group() && row.child_count > 1 {
            let key = row.group_key.clone().unwrap_or_default();
            let collapsed = self.collapsed.clone();
            let label = if row.expanded {
                win_locale::tr("折叠")
            } else {
                win_locale::tr("展开")
            };
            menu = menu.item(
                PopupMenuItem::new(label).on_click(move |_, _, cx: &mut App| {
                    {
                        let mut set = collapsed.borrow_mut();
                        if !set.remove(&key) {
                            set.insert(key.clone());
                        }
                    }
                    table_entity.update(cx, |table, cx| {
                        table.delegate_mut().rebuild_rows();
                        table.refresh(cx);
                        cx.notify();
                    });
                }),
            );
            menu = menu.item(PopupMenuItem::separator());
        }
        if row.has_window {
            let pid = row.pid;
            menu = menu.item(PopupMenuItem::new(win_locale::tr("切换到")).on_click(
                move |_, _, _cx: &mut App| {
                    let _ = focus_process_window(pid);
                },
            ));
        }
        let app = self.app.clone();
        let name = row.name.to_string();
        let pids = row.pids.clone();
        menu = menu.item(
            PopupMenuItem::new(win_locale::tr("结束任务"))
                .danger()
                .on_click(move |_, _, cx: &mut App| {
                    let name = name.clone();
                    let pids = pids.clone();
                    if let Some(weak) = app.borrow().clone() {
                        let _ = weak.update(cx, |app, cx| {
                            app.request_kill_pids(name, pids, cx);
                        });
                    }
                }),
        );
        let app = self.app.clone();
        let pids = row.pids.clone();
        let enable = !row.efficiency;
        menu = menu.item(
            PopupMenuItem::new(win_locale::tr("效率模式"))
                .checked(row.efficiency)
                .on_click(move |_, _, cx: &mut App| {
                    let pids = pids.clone();
                    if let Some(weak) = app.borrow().clone() {
                        let _ = weak.update(cx, |app, cx| {
                            app.toggle_efficiency_for(pids, enable, cx);
                        });
                    }
                }),
        );
        menu = menu.item(PopupMenuItem::separator());
        let app = self.app.clone();
        let pid = row.pid;
        menu = menu.item(PopupMenuItem::new(win_locale::tr("转到详细信息")).on_click(
            move |_, _, cx: &mut App| {
                if let Some(weak) = app.borrow().clone() {
                    let _ = weak.update(cx, |app, cx| app.open_details_for(pid, cx));
                }
            },
        ));
        let path = row.path.to_string();
        if !path.is_empty() {
            let path_for_open = path.clone();
            menu = menu.item(
                PopupMenuItem::new(win_locale::tr("打开文件所在位置")).on_click(
                    move |_, _, _cx: &mut App| {
                        let _ = open_file_location(&path_for_open);
                    },
                ),
            );
            menu = menu.item(PopupMenuItem::new(win_locale::tr("属性")).on_click(
                move |_, _, _cx: &mut App| {
                    let _ = show_properties(Path::new(&path));
                },
            ));
        }
        menu
    }
}

impl TableDelegate for ProcessTable {
    fn columns_count(&self, _: &App) -> usize {
        13
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        match col {
            0 => Column::new("name", win_locale::tr("名称"))
                .width(px(200.))
                .resizable(true)
                .movable(false),
            1 => Column::new("pid", "PID")
                .width(px(60.))
                .text_right()
                .resizable(true)
                .movable(false),
            2 => Column::new("status", win_locale::tr("状态"))
                .width(px(82.))
                .resizable(true)
                .movable(false),
            3 => Column::new("cpu", "CPU")
                .width(px(68.))
                .text_right()
                .resizable(true)
                .movable(false),
            4 => Column::new("memory", win_locale::tr("内存"))
                .width(px(84.))
                .text_right()
                .resizable(true)
                .movable(false),
            5 => Column::new("disk", win_locale::tr("磁盘"))
                .width(px(88.))
                .text_right()
                .resizable(true)
                .movable(false),
            6 => Column::new("network", win_locale::tr("网络"))
                .width(px(72.))
                .text_right()
                .resizable(true)
                .movable(false),
            7 => Column::new("gpu", "GPU")
                .width(px(70.))
                .text_right()
                .resizable(true)
                .movable(false),
            8 => Column::new("gpu_engine", win_locale::tr("GPU 引擎"))
                .width(px(96.))
                .resizable(true)
                .movable(false),
            9 => Column::new("power", win_locale::tr("电源使用情况"))
                .width(px(112.))
                .resizable(true)
                .movable(false),
            10 => Column::new("power_trend", win_locale::tr("电源使用情况趋势"))
                .width(px(136.))
                .resizable(true)
                .movable(false),
            11 => Column::new("threads", win_locale::tr("线程"))
                .width(px(66.))
                .text_right()
                .resizable(true)
                .movable(false),
            _ => Column::new("actions", win_locale::tr("操作"))
                .width(px(74.))
                .resizable(false)
                .movable(false)
                .selectable(false),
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
        let right = matches!(col_ix, 1 | 3 | 4 | 5 | 6 | 7 | 11);
        let sortable = col_ix < 12;
        let state = self.header_state(col_ix);
        let palette = self.palette;
        let entity = cx.entity();
        h_flex()
            .id(("proc-th", col_ix))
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
                            Some((active, ascending)) => header_arrow(active, ascending),
                            None => "",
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
        if self.sort.apply_sort(col_ix, sort) {
            self.rebuild();
            cx.notify();
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(row) = self.rows.get(row_ix).cloned() else {
            return menu;
        };
        let entity = cx.entity();
        self.menu_for(row, menu, entity)
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("process-row", row))
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        let r = self.rows.get(row)?;
        if r.is_section() {
            return (col == 0).then(|| r.name.clone());
        }
        Some(match col {
            0 => r.name.clone(),
            1 => r.pid.to_string().into(),
            2 => r.status_text(),
            3 => format_cpu(r.cpu).into(),
            4 => format_bytes(r.memory).into(),
            5 => format_rate(r.disk_per_sec).into(),
            6 => match r.network_per_sec {
                Some(rate) => format_network_rate(rate).into(),
                None => "—".into(),
            },
            7 => format_cpu(r.gpu).into(),
            8 => {
                if r.gpu_engine.is_empty() {
                    "—".into()
                } else {
                    r.gpu_engine.clone()
                }
            }
            9 => r.power_usage.label().into(),
            10 => r.power_trend.label().into(),
            11 => r.threads.to_string().into(),
            _ => "".into(),
        })
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let Some(r) = self.rows.get(row).cloned() else {
            return div().into_any_element();
        };
        let palette = self.palette;
        if r.is_section() {
            if col == 0 {
                let key = r.group_key.clone().unwrap_or_default();
                let collapsed = self.collapsed.clone();
                let entity = cx.entity();
                return h_flex()
                    .id(("section-toggle", row))
                    .size_full()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        {
                            let mut set = collapsed.borrow_mut();
                            if !set.remove(&key) {
                                set.insert(key.clone());
                            }
                        }
                        entity.update(cx, |table, cx| {
                            table.delegate_mut().rebuild_rows();
                            table.refresh(cx);
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .size(px(16.))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .text_color(rgb(palette.text_muted))
                            .child(if r.expanded { "▾" } else { "▸" }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(rgb(palette.text_muted))
                            .child(r.name.clone()),
                    )
                    .into_any_element();
            }
            return div().into_any_element();
        }

        // Action column: efficiency-mode toggle + end-task icon.
        if col == 12 {
            let pids = r.pids.clone();
            let enable = !r.efficiency;
            let app = self.app.clone();
            let eff_color = if r.efficiency {
                palette.accent
            } else {
                0x8a8a8a
            };
            let eff_button = div()
                .id(("act-eff", row))
                .size(px(26.))
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                .text_color(rgb(eff_color))
                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    // Do not select the row (which would cancel the pending kill bar).
                    cx.stop_propagation();
                    let pids = pids.clone();
                    if let Some(weak) = app.borrow().clone() {
                        let _ = weak.update(cx, |app, cx| {
                            app.toggle_efficiency_for(pids, enable, cx);
                        });
                    }
                })
                .child("❧");
            let pids = r.pids.clone();
            let name = r.name.to_string();
            let app = self.app.clone();
            let end_button = div()
                .id(("act-end", row))
                .size(px(26.))
                .rounded_md()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(themed_rgba(0xff5a5a26)))
                .text_color(themed_rgb(0xd0d0d0))
                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    // The row underneath also has a click handler that emits SelectRow and
                    // clears `pending_kill`; stop it so the confirmation bar stays visible.
                    cx.stop_propagation();
                    let pids = pids.clone();
                    let name = name.clone();
                    if let Some(weak) = app.borrow().clone() {
                        let _ = weak.update(cx, |app, cx| {
                            app.request_kill_pids(name, pids, cx);
                        });
                    }
                })
                .child("✕");
            return h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .child(eff_button)
                .child(end_button)
                .into_any_element();
        }

        if col == 0 {
            let depth = match r.kind {
                RowKind::AppChild => px(18.),
                _ => px(0.),
            };
            let icon = self.cache.icon(&r.path);
            let label = if r.is_group() && r.child_count > 1 {
                format!("{} ({})", r.name, r.child_count)
            } else {
                r.name.to_string()
            };
            let name_row = h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .pl(depth)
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
                .child(div().min_w_0().truncate().child(label));
            let chevron = if r.is_group() && r.child_count > 1 {
                let key = r.group_key.clone().unwrap_or_default();
                let collapsed = self.collapsed.clone();
                let entity = cx.entity();
                Some(
                    div()
                        .id(("group-toggle", row))
                        .size(px(16.))
                        .flex_shrink_0()
                        .rounded_sm()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(themed_rgba(0xffffff1a)))
                        .text_xs()
                        .text_color(rgb(palette.text_muted))
                        .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            {
                                let mut set = collapsed.borrow_mut();
                                if !set.remove(&key) {
                                    set.insert(key.clone());
                                }
                            }
                            entity.update(cx, |table, cx| {
                                table.delegate_mut().rebuild_rows();
                                table.refresh(cx);
                                cx.notify();
                            });
                        })
                        .child(if r.expanded { "▾" } else { "▸" }),
                )
            } else {
                None
            };
            return h_flex()
                .size_full()
                .items_center()
                .gap_1()
                .children(chevron)
                .child(name_row)
                .into_any_element();
        }

        let is_number = matches!(col, 3 | 4 | 5 | 6 | 7 | 11);
        let hot_cpu = col == 3 && r.cpu >= 50.0;
        let mut cell = h_flex()
            .size_full()
            .items_center()
            .gap_1()
            .when(is_number, |d| d.justify_end())
            .text_color(rgb(if (r.protected && col == 2) || hot_cpu {
                palette.warning
            } else if is_number {
                0xcfcfcf
            } else {
                palette.text
            }));
        if col == 2 && r.efficiency {
            cell = cell.child(div().text_color(rgb(palette.accent)).child("❧"));
        }
        let label = match col {
            1 => r.pid.to_string(),
            2 => r.status_text().to_string(),
            3 => format_cpu(r.cpu),
            4 => format_bytes(r.memory),
            5 => format_rate(r.disk_per_sec),
            6 => match r.network_per_sec {
                Some(rate) => format_network_rate(rate),
                None => "—".to_string(),
            },
            7 => format_cpu(r.gpu),
            8 => {
                if r.gpu_engine.is_empty() {
                    "—".to_string()
                } else {
                    r.gpu_engine.to_string()
                }
            }
            9 => r.power_usage.label().to_string(),
            10 => r.power_trend.label().to_string(),
            11 => r.threads.to_string(),
            _ => String::new(),
        };
        cell.child(label).into_any_element()
    }
}

// ---------------------------------------------------------------------------
// Details page table
// ---------------------------------------------------------------------------

pub struct DetailsTable {
    pub rows: Vec<ProcRow>,
    pub filter: String,
    pub total_count: usize,
    all: Vec<ProcRow>,
    last_io: HashMap<u32, u64>,
    power: PowerHistory,
    sort: SortState,
    palette: ShellPalette,
    cache: ResourceCache,
    app: AppHandle,
}

impl DetailsTable {
    pub fn new(palette: ShellPalette, app: AppHandle) -> Self {
        Self {
            rows: Vec::new(),
            filter: String::new(),
            total_count: 0,
            all: Vec::new(),
            last_io: HashMap::new(),
            power: PowerHistory::default(),
            sort: SortState::new(TableKind::Details),
            palette,
            cache: ResourceCache::default(),
            app,
        }
    }

    pub fn set_snapshot(&mut self, snapshot: &SystemSnapshot) {
        let mut all = build_base_rows(
            snapshot,
            &mut self.last_io,
            &mut self.cache,
            &mut self.power,
        );
        sort_rows(&mut all, self.sort.key(), self.sort.ascending);
        self.total_count = all.len();
        self.all = all;
        self.rebuild();
    }

    pub fn set_filter(&mut self, query: String) {
        self.filter = query.trim().to_ascii_lowercase();
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.rows = filter_rows(&self.all, &self.filter);
    }

    pub fn index_of_pid(&self, pid: u32) -> Option<usize> {
        self.rows.iter().position(|r| r.pid == pid)
    }

    pub fn text(&self, row: usize, col: usize) -> Option<SharedString> {
        let r = self.rows.get(row)?;
        Some(match col {
            0 => r.name.clone(),
            1 => r.pid.to_string().into(),
            2 => r.status_text(),
            3 => format_cpu(r.cpu).into(),
            4 => format_bytes(r.memory).into(),
            5 => format_bytes(r.private_bytes).into(),
            6 => r.threads.to_string().into(),
            7 => r.handles.to_string().into(),
            8 => format_cpu(r.gpu).into(),
            _ => {
                if r.path.is_empty() {
                    "—".into()
                } else {
                    r.path.clone()
                }
            }
        })
    }

    fn click_header(&mut self, col: usize) -> bool {
        let changed = self.sort.click_header(col);
        if changed {
            sort_rows(&mut self.all, self.sort.key(), self.sort.ascending);
            self.rebuild();
        }
        changed
    }

    fn header_state(&self, col: usize) -> Option<(bool, bool)> {
        self.sort.header_state(col)
    }
}

impl TableDelegate for DetailsTable {
    fn columns_count(&self, _: &App) -> usize {
        10
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        match col {
            0 => Column::new("name", win_locale::tr("名称"))
                .width(px(150.))
                .resizable(true)
                .movable(false),
            1 => Column::new("pid", "PID")
                .width(px(70.))
                .text_right()
                .resizable(true)
                .movable(false),
            2 => Column::new("status", win_locale::tr("状态"))
                .width(px(84.))
                .resizable(true)
                .movable(false),
            3 => Column::new("cpu", "CPU")
                .width(px(64.))
                .text_right()
                .resizable(true)
                .movable(false),
            4 => Column::new("memory", win_locale::tr("内存"))
                .width(px(92.))
                .text_right()
                .resizable(true)
                .movable(false),
            5 => Column::new("commit", win_locale::tr("提交大小"))
                .width(px(106.))
                .text_right()
                .resizable(true)
                .movable(false),
            6 => Column::new("threads", win_locale::tr("线程"))
                .width(px(70.))
                .text_right()
                .resizable(true)
                .movable(false),
            7 => Column::new("handles", win_locale::tr("句柄"))
                .width(px(64.))
                .text_right()
                .resizable(true)
                .movable(false),
            8 => Column::new("gpu", "GPU")
                .width(px(70.))
                .text_right()
                .resizable(true)
                .movable(false),
            _ => Column::new("path", win_locale::tr("路径"))
                .width(px(240.))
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
        let right = matches!(col_ix, 1 | 3 | 4 | 5 | 6 | 7 | 8);
        let state = self.header_state(col_ix);
        let palette = self.palette;
        let entity = cx.entity();
        h_flex()
            .id(("details-th", col_ix))
            .w_full()
            .h_full()
            .items_center()
            .gap_1()
            .when(right, |d| d.justify_end())
            .when(!right, |d| d.justify_between())
            .cursor_pointer()
            .on_click(move |_, _, cx: &mut App| {
                entity.update(cx, |table, cx| {
                    if table.delegate_mut().click_header(col_ix) {
                        table.refresh(cx);
                        cx.notify();
                    }
                });
            })
            .child(div().truncate().child(label))
            .child(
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
                        Some((active, ascending)) => header_arrow(active, ascending),
                        None => "",
                    }),
            )
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        if self.sort.apply_sort(col_ix, sort) {
            sort_rows(&mut self.all, self.sort.key(), self.sort.ascending);
            self.rebuild();
            cx.notify();
        }
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let Some(row) = self.rows.get(row_ix).cloned() else {
            return menu;
        };
        let mut menu = menu;
        if row.has_window {
            let pid = row.pid;
            menu = menu.item(PopupMenuItem::new(win_locale::tr("切换到")).on_click(
                move |_, _, _cx: &mut App| {
                    let _ = focus_process_window(pid);
                },
            ));
        }
        let app = self.app.clone();
        let name = row.name.to_string();
        let pids = vec![row.pid];
        menu = menu.item(
            PopupMenuItem::new(win_locale::tr("结束任务"))
                .danger()
                .on_click(move |_, _, cx: &mut App| {
                    let name = name.clone();
                    let pids = pids.clone();
                    if let Some(weak) = app.borrow().clone() {
                        let _ = weak.update(cx, |app, cx| app.request_kill_pids(name, pids, cx));
                    }
                }),
        );
        let app = self.app.clone();
        let pids = vec![row.pid];
        let enable = !row.efficiency;
        menu = menu.item(
            PopupMenuItem::new(win_locale::tr("效率模式"))
                .checked(row.efficiency)
                .on_click(move |_, _, cx: &mut App| {
                    let pids = pids.clone();
                    if let Some(weak) = app.borrow().clone() {
                        let _ =
                            weak.update(cx, |app, cx| app.toggle_efficiency_for(pids, enable, cx));
                    }
                }),
        );
        let path = row.path.to_string();
        if !path.is_empty() {
            let path_for_open = path.clone();
            menu = menu.item(
                PopupMenuItem::new(win_locale::tr("打开文件所在位置")).on_click(
                    move |_, _, _cx: &mut App| {
                        let _ = open_file_location(&path_for_open);
                    },
                ),
            );
            menu = menu.item(PopupMenuItem::new(win_locale::tr("属性")).on_click(
                move |_, _, _cx: &mut App| {
                    let _ = show_properties(Path::new(&path));
                },
            ));
        }
        menu
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        div().id(("details-row", row))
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
        let Some(r) = self.rows.get(row).cloned() else {
            return div().into_any_element();
        };
        let palette = self.palette;
        let label = self.text(row, col).unwrap_or_default();
        let is_number = (3..=8).contains(&col);
        let restricted = col == 2 && r.protected;
        let hot_cpu = col == 3 && r.cpu >= 50.0;

        if col == 9 {
            return div()
                .size_full()
                .flex()
                .items_center()
                .min_w_0()
                .text_xs()
                .text_color(rgb(palette.text_muted))
                .truncate()
                .child(label)
                .into_any_element();
        }

        if col == 0 {
            let icon = self.cache.icon(&r.path);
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
                .child(div().min_w_0().truncate().child(label))
                .into_any_element();
        }

        let mut cell = h_flex()
            .size_full()
            .items_center()
            .gap_1()
            .when(is_number, |d| d.justify_end())
            .text_color(rgb(if restricted || hot_cpu {
                palette.warning
            } else if is_number {
                0xcfcfcf
            } else {
                palette.text
            }));
        if col == 2 && r.efficiency {
            cell = cell.child(div().text_color(rgb(palette.accent)).child("❧"));
        }
        cell.child(label).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // Selective imports: `use super::*` would pull gpui's `test` macro into scope.
    use super::{
        AppHandle, CollapsedGroups, DetailsTable, PowerHistory, PowerUsage, ProcRow, ProcessTable,
        RowKind, SortKey, internal_shell_process_from, power_score, sort_rows,
    };
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};
    use std::rc::Rc;
    use std::time::Duration;
    use win_sysinfo::{ProcessSample, SystemSnapshot};
    use winui_core::ShellPalette;

    fn palette() -> ShellPalette {
        ShellPalette::for_mode(winui_core::SurfaceMode::Solid)
    }

    fn empty_handle() -> AppHandle {
        Rc::new(RefCell::new(None))
    }

    fn collapsed() -> CollapsedGroups {
        Rc::new(RefCell::new(HashSet::new()))
    }

    fn process_table() -> ProcessTable {
        ProcessTable::new(palette(), collapsed(), empty_handle())
    }

    fn snapshot(processes: Vec<ProcessSample>, secs: u64) -> SystemSnapshot {
        SystemSnapshot {
            processes,
            interval: Duration::from_secs(secs),
            ..Default::default()
        }
    }

    #[test]
    fn sorts_by_memory_and_filters_by_name_or_pid() {
        let mut table = process_table();
        table.set_snapshot(&snapshot(
            vec![
                ProcessSample {
                    pid: 10,
                    name: "small.exe".into(),
                    working_set_bytes: 10 * 1024 * 1024,
                    cpu_percent: 25.0,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 20,
                    name: "big.exe".into(),
                    working_set_bytes: 300 * 1024 * 1024,
                    cpu_percent: 0.5,
                    open_error: Some(5),
                    ..Default::default()
                },
            ],
            1,
        ));
        assert_eq!(table.total_count, 2);
        // Background rows follow the section header; default order: working set descending.
        assert_eq!(table.rows[0].kind, RowKind::SectionBackground);
        assert_eq!(table.rows[1].name, "big.exe");
        assert_eq!(table.rows[2].name, "small.exe");
        assert_eq!(table.rows[1].status_text(), "受保护");
        assert_eq!(table.text(1, 3).as_deref(), Some("0.5%"));
        assert_eq!(table.text(2, 3).as_deref(), Some("25%"));

        table.set_filter("SMALL".into());
        assert_eq!(table.visible_process_count(), 1);
        assert_eq!(table.rows.last().unwrap().pid, 10);

        table.set_filter("20".into());
        assert_eq!(table.visible_process_count(), 1);
        assert_eq!(table.rows.last().unwrap().name, "big.exe");

        table.set_filter("no-such-process".into());
        assert!(table.rows.is_empty());

        table.set_filter(String::new());
        assert_eq!(table.visible_process_count(), 2);
    }

    #[test]
    fn computes_disk_rate_from_io_delta_and_interval() {
        let mut table = process_table();
        table.set_snapshot(&snapshot(
            vec![ProcessSample {
                pid: 7,
                name: "io.exe".into(),
                read_bytes: 1_000_000,
                write_bytes: 500_000,
                ..Default::default()
            }],
            0,
        ));
        // First sample has no previous baseline -> rate 0.
        let row = table.rows.iter().find(|r| r.pid == 7).unwrap();
        assert_eq!(row.disk_per_sec, 0);

        table.set_snapshot(&snapshot(
            vec![ProcessSample {
                pid: 7,
                name: "io.exe".into(),
                read_bytes: 3_000_000,
                write_bytes: 1_500_000,
                ..Default::default()
            }],
            2,
        ));
        // Delta = 3,000,000 bytes over 2 seconds = 1,500,000 B/s.
        let row_ix = table.rows.iter().position(|r| r.pid == 7).unwrap();
        assert_eq!(table.rows[row_ix].disk_per_sec, 1_500_000);
        assert_eq!(table.text(row_ix, 5).as_deref(), Some("1.4 MB/秒"));
    }

    #[test]
    fn displays_and_sorts_per_process_gpu_columns() {
        let mut table = process_table();
        table.set_snapshot(&snapshot(
            vec![
                ProcessSample {
                    pid: 1,
                    name: "idle.exe".into(),
                    working_set_bytes: 100,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 2,
                    name: "game.exe".into(),
                    working_set_bytes: 10,
                    gpu_percent: 25.5,
                    gpu_engine: Some("3D".into()),
                    ..Default::default()
                },
            ],
            1,
        ));
        assert!(table.click_header(7));
        let game_ix = table.rows.iter().position(|r| r.pid == 2).unwrap();
        let idle_ix = table.rows.iter().position(|r| r.pid == 1).unwrap();
        assert_eq!(table.text(game_ix, 7).as_deref(), Some("26%"));
        assert_eq!(table.text(game_ix, 8).as_deref(), Some("3D"));
        assert_eq!(table.text(idle_ix, 7).as_deref(), Some("0%"));
        assert_eq!(table.text(idle_ix, 8).as_deref(), Some("—"));
        // GPU rows sort ahead of the section header for descending numeric order.
        assert!(game_ix < idle_ix);
    }

    #[test]
    fn displays_and_sorts_network_column_when_capture_is_available() {
        let mut table = process_table();
        let mut snap = snapshot(
            vec![
                ProcessSample {
                    pid: 1,
                    name: "idle.exe".into(),
                    ..Default::default()
                },
                ProcessSample {
                    pid: 2,
                    name: "net.exe".into(),
                    ..Default::default()
                },
            ],
            1,
        );
        snap.network_available = true;
        snap.network_bytes_per_sec_by_pid = HashMap::from([(2, 1_250_000), (1, 0)]);
        table.set_snapshot(&snap);
        assert!(table.click_header(6));
        let net_ix = table.rows.iter().position(|r| r.pid == 2).unwrap();
        let idle_ix = table.rows.iter().position(|r| r.pid == 1).unwrap();
        assert_eq!(table.text(net_ix, 6).as_deref(), Some("10 Mbps"));
        assert_eq!(table.text(idle_ix, 6).as_deref(), Some("0 Mbps"));
        assert!(net_ix < idle_ix);

        // Without elevation the column is explicitly unavailable, never faked.
        table.set_snapshot(&snapshot(
            vec![ProcessSample {
                pid: 3,
                name: "plain.exe".into(),
                ..Default::default()
            }],
            1,
        ));
        let plain_ix = table.rows.iter().position(|r| r.pid == 3).unwrap();
        assert_eq!(table.text(plain_ix, 6).as_deref(), Some("—"));
    }

    #[test]
    fn maps_resource_scores_to_power_usage_and_trend_labels() {
        assert_eq!(PowerUsage::from_score(0.0), PowerUsage::VeryLow);
        assert_eq!(PowerUsage::from_score(1.0), PowerUsage::Low);
        assert_eq!(PowerUsage::from_score(5.0), PowerUsage::Moderate);
        assert_eq!(PowerUsage::from_score(15.0), PowerUsage::High);
        assert_eq!(PowerUsage::from_score(40.0), PowerUsage::VeryHigh);
        assert_eq!(PowerUsage::VeryLow.label(), "非常低");
        assert_eq!(PowerUsage::VeryHigh.label(), "非常高");
        // 50% CPU + 25% GPU * 0.6 + 4 MB/s disk * 0.25 = 66.
        assert!((power_score(50.0, 25.0, 4 * 1024 * 1024) - 66.0).abs() < 0.01);

        let mut history = PowerHistory::default();
        assert_eq!(history.observe(7, 0.0), 0.0);
        let ema = history.observe(7, 40.0);
        assert!((ema - 6.0).abs() < 0.001); // 0 * 0.85 + 40 * 0.15

        let mut table = process_table();
        table.set_snapshot(&snapshot(
            vec![
                ProcessSample {
                    pid: 1,
                    name: "idle.exe".into(),
                    ..Default::default()
                },
                ProcessSample {
                    pid: 2,
                    name: "busy.exe".into(),
                    cpu_percent: 60.0,
                    ..Default::default()
                },
            ],
            1,
        ));
        let busy_ix = table.rows.iter().position(|r| r.pid == 2).unwrap();
        let idle_ix = table.rows.iter().position(|r| r.pid == 1).unwrap();
        assert_eq!(table.text(busy_ix, 9).as_deref(), Some("非常高"));
        assert_eq!(table.text(busy_ix, 10).as_deref(), Some("非常高"));
        assert_eq!(table.text(idle_ix, 9).as_deref(), Some("非常低"));
        assert!(table.click_header(9));
        let busy_ix = table.rows.iter().position(|r| r.pid == 2).unwrap();
        let idle_ix = table.rows.iter().position(|r| r.pid == 1).unwrap();
        assert!(busy_ix < idle_ix);
    }

    fn sample_row(name: &str, pid: u32, memory: u64) -> ProcRow {
        ProcRow {
            kind: RowKind::Background,
            name: name.into(),
            exe_name: name.into(),
            pid,
            pids: vec![pid],
            group_key: Some(name.to_ascii_lowercase()),
            expanded: true,
            has_window: false,
            protected: false,
            efficiency: false,
            cpu: 0.0,
            memory,
            disk_per_sec: 0,
            network_per_sec: None,
            gpu: 0.0,
            gpu_engine: "".into(),
            power_score: 0.0,
            power_usage: PowerUsage::VeryLow,
            power_trend_score: 0.0,
            power_trend: PowerUsage::VeryLow,
            threads: 1,
            private_bytes: 0,
            handles: 0,
            path: "".into(),
            child_count: 0,
            session_id: 0,
        }
    }

    #[test]
    fn sort_rows_supports_ascending_and_descending_with_stable_ties() {
        let rows = vec![
            ProcRow {
                cpu: 5.0,
                memory: 20,
                threads: 3,
                private_bytes: 40,
                handles: 10,
                protected: false,
                ..sample_row("b.exe", 2, 20)
            },
            ProcRow {
                cpu: 15.0,
                memory: 20,
                threads: 1,
                private_bytes: 30,
                handles: 8,
                protected: false,
                ..sample_row("a.exe", 1, 20)
            },
            ProcRow {
                cpu: 1.0,
                memory: 90,
                threads: 9,
                private_bytes: 60,
                handles: 20,
                protected: true,
                ..sample_row("c.exe", 3, 90)
            },
        ];

        let mut by_memory = rows.clone();
        sort_rows(&mut by_memory, SortKey::Memory, false);
        assert_eq!(
            by_memory
                .iter()
                .map(|r| r.name.as_ref())
                .collect::<Vec<_>>(),
            vec!["c.exe", "a.exe", "b.exe"]
        );

        let mut by_cpu = rows.clone();
        sort_rows(&mut by_cpu, SortKey::Cpu, true);
        assert_eq!(
            by_cpu.iter().map(|r| r.name.as_ref()).collect::<Vec<_>>(),
            vec!["c.exe", "b.exe", "a.exe"]
        );

        let mut by_name = rows.clone();
        sort_rows(&mut by_name, SortKey::Name, true);
        assert_eq!(
            by_name.iter().map(|r| r.name.as_ref()).collect::<Vec<_>>(),
            vec!["a.exe", "b.exe", "c.exe"]
        );
    }

    #[test]
    fn groups_windowed_apps_with_children_and_toggles_collapse() {
        let shared = collapsed();
        let mut table = ProcessTable::new(palette(), shared.clone(), empty_handle());
        let mut snap = snapshot(
            vec![
                ProcessSample {
                    pid: 100,
                    name: "browser.exe".into(),
                    working_set_bytes: 100,
                    efficiency_mode: false,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 101,
                    name: "browser.exe".into(),
                    working_set_bytes: 50,
                    efficiency_mode: true,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 200,
                    name: "svc.exe".into(),
                    working_set_bytes: 30,
                    ..Default::default()
                },
            ],
            1,
        );
        snap.visible_app_pids = vec![100];
        table.set_snapshot(&snap);

        let kinds: Vec<RowKind> = table.rows.iter().map(|r| r.kind).collect();
        // Native Task Manager shows multi-process apps collapsed to one row by default.
        assert_eq!(
            kinds,
            vec![
                RowKind::SectionApps,
                RowKind::AppGroup,
                RowKind::SectionBackground,
                RowKind::Background,
            ]
        );
        let group = &table.rows[1];
        assert_eq!(group.name, "browser.exe");
        assert_eq!(group.child_count, 2);
        assert_eq!(group.memory, 150);
        assert!(!group.efficiency);
        assert_eq!(group.pids, vec![100, 101]);
        assert!(!group.expanded);
        assert_eq!(table.visible_process_count(), 3);

        // Expanding (chevron click removes the key from `collapsed`) reveals
        // every process of the app and survives the next snapshot refresh.
        shared.borrow_mut().remove("browser.exe");
        table.rebuild_rows();
        let kinds: Vec<RowKind> = table.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                RowKind::SectionApps,
                RowKind::AppGroup,
                RowKind::AppChild,
                RowKind::AppChild,
                RowKind::SectionBackground,
                RowKind::Background,
            ]
        );
        assert!(table.rows[1].expanded);
        table.set_snapshot(&snap);
        assert_eq!(
            table
                .rows
                .iter()
                .filter(|r| r.kind == RowKind::AppChild)
                .count(),
            2
        );

        // Collapse the group again.
        shared.borrow_mut().insert("browser.exe".into());
        table.rebuild_rows();
        let kinds: Vec<RowKind> = table.rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            vec![
                RowKind::SectionApps,
                RowKind::AppGroup,
                RowKind::SectionBackground,
                RowKind::Background,
            ]
        );
        assert!(!table.rows[1].expanded);

        // Filtering keeps the matching child and collapses the single remaining member
        // into the app row (no duplicate row).
        table.set_filter("101".into());
        assert_eq!(table.visible_process_count(), 1);
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1].kind, RowKind::AppGroup);
        assert_eq!(table.rows[1].pid, 101);
        assert_eq!(table.rows[1].child_count, 1);
    }

    #[test]
    fn single_exe_shell_modes_are_classified_from_command_line() {
        let argv = |mode: &str| vec!["win-shell.exe".to_string(), mode.to_string()];
        assert!(internal_shell_process_from(
            "win-shell.exe",
            Some(&argv("host"))
        ));
        assert!(internal_shell_process_from(
            "win-shell.exe",
            Some(&argv("start"))
        ));
        assert!(internal_shell_process_from(
            "win-shell.exe",
            Some(&["win-shell.exe".to_string()])
        ));
        assert!(internal_shell_process_from(
            "win-shell.exe",
            Some(&["win-shell.exe".to_string(), "--settings".to_string()])
        ));
        for mode in ["files", "taskmgr", "island"] {
            assert!(!internal_shell_process_from(
                "win-shell.exe",
                Some(&argv(mode))
            ));
        }
        assert!(!internal_shell_process_from("win-shell.exe", None));
        assert!(internal_shell_process_from(
            "win-shell-host.exe",
            Some(&argv("--tray"))
        ));
        assert!(!internal_shell_process_from("win-files.exe", None));
    }

    #[test]
    fn internal_shell_processes_stay_in_background_not_apps() {
        let mut table = process_table();
        let mut snap = snapshot(
            vec![
                ProcessSample {
                    pid: 400,
                    name: "win-shell-host.exe".into(),
                    working_set_bytes: 80,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 401,
                    name: "win-start.exe".into(),
                    working_set_bytes: 40,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 402,
                    name: "win-files.exe".into(),
                    working_set_bytes: 60,
                    ..Default::default()
                },
            ],
            1,
        );
        snap.visible_app_pids = vec![400, 401, 402];
        table.set_snapshot(&snap);
        let app_names: Vec<&str> = table
            .rows
            .iter()
            .filter(|r| matches!(r.kind, RowKind::AppGroup | RowKind::AppChild))
            .map(|r| r.exe_name.as_str())
            .collect();
        assert_eq!(app_names, vec!["win-files.exe"]);
        for internal in ["win-shell-host.exe", "win-start.exe"] {
            assert!(
                table
                    .rows
                    .iter()
                    .any(|r| r.kind == RowKind::Background && r.exe_name == internal),
                "{internal} should stay listed under Background processes"
            );
        }
    }

    #[test]
    fn single_process_app_is_shown_once_without_duplicate_child() {
        let mut table = process_table();
        let mut snap = snapshot(
            vec![ProcessSample {
                pid: 300,
                name: "solo.exe".into(),
                working_set_bytes: 42,
                ..Default::default()
            }],
            1,
        );
        snap.visible_app_pids = vec![300];
        table.set_snapshot(&snap);
        let kinds: Vec<RowKind> = table.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, vec![RowKind::SectionApps, RowKind::AppGroup]);
        assert_eq!(table.rows[1].child_count, 1);
        assert!(!table.rows[1].expanded);
        assert_eq!(table.visible_process_count(), 1);
    }

    #[test]
    fn header_click_cycles_sort_and_ignores_action_column() {
        let mut table = process_table();
        table.set_snapshot(&snapshot(
            vec![
                ProcessSample {
                    pid: 1,
                    name: "a.exe".into(),
                    working_set_bytes: 10,
                    cpu_percent: 1.0,
                    ..Default::default()
                },
                ProcessSample {
                    pid: 2,
                    name: "b.exe".into(),
                    working_set_bytes: 20,
                    cpu_percent: 9.0,
                    ..Default::default()
                },
            ],
            1,
        ));
        // Default: memory descending
        assert_eq!(table.rows[1].name, "b.exe");
        // First click on name sorts ascending.
        assert!(table.click_header(0));
        assert_eq!(table.rows[1].name, "a.exe");
        // Second click flips to descending.
        assert!(table.click_header(0));
        assert_eq!(table.rows[1].name, "b.exe");
        // Action column is not sortable.
        assert!(!table.click_header(12));
        assert_eq!(table.header_state(12), None);
        // First click on a numeric column sorts descending (highest first).
        assert!(table.click_header(3));
        assert_eq!(table.rows[1].name, "b.exe");
        assert_eq!(table.header_state(3), Some((true, false)));
        // Background section collapses and expands again.
        let collapsed = table.collapsed.clone();
        collapsed
            .borrow_mut()
            .insert("section:background".to_string());
        table.rebuild_rows();
        assert!(
            table
                .rows
                .iter()
                .all(|r| r.kind != RowKind::SectionBackground || !r.expanded)
        );
        assert_eq!(table.rows.len(), 1);
        collapsed.borrow_mut().remove("section:background");
        table.rebuild_rows();
        assert_eq!(table.rows.len(), 3);
    }

    #[test]
    fn details_table_exposes_commit_size_and_handles() {
        let mut details = DetailsTable::new(palette(), empty_handle());
        details.set_snapshot(&snapshot(
            vec![ProcessSample {
                pid: 42,
                name: "app.exe".into(),
                working_set_bytes: 128 * 1024 * 1024,
                private_bytes: 64 * 1024 * 1024,
                threads: 12,
                handles: 321,
                gpu_percent: 12.6,
                path: Some("C:\\Apps\\app.exe".into()),
                ..Default::default()
            }],
            1,
        ));
        assert_eq!(details.rows.len(), 1);
        assert_eq!(details.text(0, 4).as_deref(), Some("128.0 MB"));
        assert_eq!(details.text(0, 5).as_deref(), Some("64.0 MB"));
        assert_eq!(details.text(0, 6).as_deref(), Some("12"));
        assert_eq!(details.text(0, 7).as_deref(), Some("321"));
        assert_eq!(details.text(0, 8).as_deref(), Some("13%"));
        assert_eq!(details.text(0, 9).as_deref(), Some("C:\\Apps\\app.exe"));
        assert_eq!(details.index_of_pid(42), Some(0));
        assert_eq!(details.index_of_pid(99), None);
    }
}
