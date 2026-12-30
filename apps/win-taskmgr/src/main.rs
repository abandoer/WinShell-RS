#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Rust Task Manager (P1).
//!
//! Layout baseline: Windows 11 26H2 Task Manager — left navigation rail with the seven
//! pages plus Settings, a summary strip, and virtualized process tables. All eight pages
//! are live: Processes (app groups / background, friendly names, icons, efficiency mode,
//! row actions and context menu), Performance, App history (persisted local CPU/I/O
//! journal), Startup apps, Users, Details, Services and Settings.
//!
//! Material handling lives in `winui-core`: Mica translucency when the session supports
//! it, automatic solid-surface fallback (with diagnostics on the Settings page) when DWM
//! downgrades Mica (virtual display, remote session, transparency off, Win10, ...).

mod app_history;
mod format;
mod performance;
mod proc_table;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::scroll::{ScrollableElement as _, ScrollbarMode};
use gpui_kit::component::{
    Disableable as _, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    table::{DataTable, TableEvent, TableSelection, TableState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use win_sysinfo::perf::{PerfSampler, PerfSnapshot, ProcessGpuSampler, ProcessGpuUsage};
use win_sysinfo::{
    NetworkSampler, Sampler, ServiceEntry, StartupApp, SystemSnapshot, UserSession,
    launch_new_task, list_services, list_sessions, list_startup_apps, open_path_as_admin_with_args,
    restart_service, set_efficiency_mode, set_startup_enabled, start_service, stop_service,
    terminate_process,
};
use winui_core::{MaterialPolicy, ShellPalette, ShellTheme, SurfaceMode, themed_rgb, themed_rgba};

use app_history::{AppHistory, AppHistoryTable};
use format::{format_bytes, format_count, format_cpu};
use performance::PerfSelection;
use proc_table::{AppHandle, CollapsedGroups, DetailsTable, ProcRow, ProcessTable, ResourceCache};

const OK_GREEN: u32 = 0x7fd89a;
const HISTORY_LEN: usize = 60;
const SAMPLE_INTERVAL_MS: u64 = 1200;

// ---------------------------------------------------------------------------
// Pages / navigation
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Processes,
    Performance,
    AppHistory,
    Startup,
    Users,
    Details,
    Services,
    Settings,
}

impl Page {
    const ALL: [Page; 8] = [
        Page::Processes,
        Page::Performance,
        Page::AppHistory,
        Page::Startup,
        Page::Users,
        Page::Details,
        Page::Services,
        Page::Settings,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::Processes => win_locale::t("进程", "Processes"),
            Page::Performance => win_locale::t("性能", "Performance"),
            Page::AppHistory => win_locale::t("应用历史记录", "App history"),
            Page::Startup => win_locale::t("启动应用", "Startup apps"),
            Page::Users => win_locale::t("用户", "Users"),
            Page::Details => win_locale::t("详细信息", "Details"),
            Page::Services => win_locale::t("服务", "Services"),
            Page::Settings => win_locale::t("设置", "Settings"),
        }
    }

    /// Parses `--page <name>` values (English slugs or Chinese labels).
    fn from_arg(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "processes" | "process" | "进程" => Some(Page::Processes),
            "performance" | "perf" | "性能" => Some(Page::Performance),
            "app-history" | "apphistory" | "history" | "应用历史记录" => {
                Some(Page::AppHistory)
            }
            "startup" | "启动应用" => Some(Page::Startup),
            "users" | "user" | "用户" => Some(Page::Users),
            "details" | "detail" | "详细信息" => Some(Page::Details),
            "services" | "service" | "服务" => Some(Page::Services),
            "settings" | "setting" | "设置" => Some(Page::Settings),
            _ => None,
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Page::Processes => "☰",
            Page::Performance => "◔",
            Page::AppHistory => "◷",
            Page::Startup => "↗",
            Page::Users => "◎",
            Page::Details => "≣",
            Page::Services => "⚙",
            Page::Settings => "⚙",
        }
    }
}

// ---------------------------------------------------------------------------
// Application state
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct PendingKill {
    name: SharedString,
    pids: Vec<u32>,
}

struct ActionMessage {
    text: SharedString,
    is_error: bool,
}

#[derive(Clone, Default)]
struct NetworkUsage {
    available: bool,
    bytes_per_sec_by_pid: HashMap<u32, u64>,
}

pub(crate) struct TaskManagerApp {
    policy: MaterialPolicy,
    palette: ShellPalette,
    table: Entity<TableState<ProcessTable>>,
    details: Entity<TableState<DetailsTable>>,
    history: Entity<TableState<AppHistoryTable>>,
    app_history: AppHistory,
    show_all_history: bool,
    delete_history_confirm: bool,
    search: Entity<InputState>,
    active: Page,
    cpu_percent: f32,
    mem_used: u64,
    mem_total: u64,
    mem_load: u32,
    committed_bytes: u64,
    commit_limit_bytes: u64,
    process_count: usize,
    thread_count: u32,
    logical_processors: u32,
    cpu_history: VecDeque<f32>,
    mem_history: VecDeque<f32>,
    perf: Option<PerfSnapshot>,
    perf_selection: PerfSelection,
    core_histories: Vec<VecDeque<f32>>,
    disk_histories: HashMap<u32, VecDeque<f32>>,
    net_histories: HashMap<String, (VecDeque<f32>, VecDeque<f32>)>,
    gpu_histories: HashMap<u32, VecDeque<f32>>,
    pending_kill: Option<PendingKill>,
    action_message: Option<ActionMessage>,
    new_task: Entity<InputState>,
    new_task_open: bool,
    startup_apps: Vec<StartupApp>,
    startup_selected: Option<usize>,
    startup_loaded: bool,
    /// Startup apps column sort: `(column, ascending)`. Defaults to name A→Z
    /// like Task Manager's initial startup list.
    startup_sort: (usize, bool),
    startup_icons: RefCell<ResourceCache>,
    services: Vec<ServiceEntry>,
    services_selected: Option<usize>,
    services_error: Option<u32>,
    user_sessions: Vec<UserSession>,
    sessions_error: Option<u32>,
    users_session: Option<u32>,
    session_procs: Vec<ProcRow>,
    network_available: bool,
    _network_sampler: Arc<NetworkSampler>,
    _subscriptions: Vec<Subscription>,
    _sampler_task: Task<()>,
    _perf_task: Task<()>,
    _gpu_task: Task<()>,
    _net_task: Task<()>,
    _startup_task: Task<()>,
}

impl TaskManagerApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        policy: MaterialPolicy,
        palette: ShellPalette,
        initial_page: Page,
        initial_new_task: Option<String>,
    ) -> Self {
        let collapsed: CollapsedGroups = Rc::new(RefCell::new(HashSet::new()));
        let app_handle: AppHandle = Rc::new(RefCell::new(None));
        let table = cx.new(|cx| {
            TableState::new(
                ProcessTable::new(palette, collapsed.clone(), app_handle.clone()),
                window,
                cx,
            )
            .sortable(false)
            .col_selectable(false)
            .col_movable(false)
            .row_selectable(true)
        });
        let details = cx.new(|cx| {
            TableState::new(DetailsTable::new(palette, app_handle.clone()), window, cx)
                .sortable(false)
                .col_selectable(false)
                .col_movable(false)
                .row_selectable(true)
        });
        let history = cx.new(|cx| {
            TableState::new(AppHistoryTable::new(palette), window, cx)
                .sortable(false)
                .col_selectable(false)
                .col_movable(false)
                .row_selectable(true)
        });
        *app_handle.borrow_mut() = Some(cx.entity().downgrade());
        let app_history = AppHistory::open_default();
        let history_entries = app_history.entries();
        history.update(cx, |table, cx| {
            table.delegate_mut().set_entries(history_entries);
            table.refresh(cx);
            cx.notify();
        });
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(win_locale::t("搜索名称或 PID", "Search name or PID"))
        });
        let new_task_open = initial_new_task.is_some();
        let new_task = cx.new(|cx| {
            let mut state = InputState::new(window, cx)
                .placeholder(win_locale::tr("输入程序、文件夹、文档或 Internet 资源名称"));
            if let Some(text) = initial_new_task {
                state.set_value(text, window, cx);
            }
            state
        });
        let new_task_sub = cx.subscribe_in(
            &new_task,
            window,
            |this, _input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit_new_task(window, cx);
                }
            },
        );

        let search_sub = cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().to_string();
                this.table.update(cx, |table, cx| {
                    table.delegate_mut().set_filter(query.clone());
                    table.refresh(cx);
                    cx.notify();
                });
                this.details.update(cx, |table, cx| {
                    table.delegate_mut().set_filter(query);
                    table.refresh(cx);
                    cx.notify();
                });
                cx.notify();
            }
        });

        let table_sub = cx.subscribe(&table, |this, table, event: &TableEvent, cx| match event {
            TableEvent::SelectRow(_) | TableEvent::ClearSelection | TableEvent::SelectCell(..) => {
                this.pending_kill = None;
                cx.notify();
            }
            TableEvent::DoubleClickedRow(row) | TableEvent::DoubleClickedCell(row, _) => {
                let pid = table.read(cx).delegate().pid_at(*row);
                if let Some(pid) = pid {
                    this.open_details_for(pid, cx);
                }
            }
            _ => {}
        });

        let details_sub = cx.subscribe(
            &details,
            |this, _table, event: &TableEvent, cx| match event {
                TableEvent::SelectRow(_)
                | TableEvent::ClearSelection
                | TableEvent::SelectCell(..) => {
                    this.pending_kill = None;
                    cx.notify();
                }
                _ => {}
            },
        );

        // Keep the UI thread free of PDH initialization: the GPU wildcard query
        // and the performance PDH query can take seconds on older machines.
        let sampler = Arc::new(Mutex::new(Sampler::without_process_gpu()));
        let gpu_usage = Arc::new(Mutex::new(ProcessGpuUsage::default()));
        let gpu_sampler = Arc::new(Mutex::new(None::<ProcessGpuSampler>));
        let perf_sampler = Arc::new(Mutex::new(None::<PerfSampler>));
        let network_sampler = Arc::new(NetworkSampler::start());
        let network_usage = Arc::new(Mutex::new(NetworkUsage::default()));
        let network_for_process = network_usage.clone();
        let startup_task = cx.spawn(async move |this, cx| {
            let apps = cx
                .background_executor()
                .spawn(async { list_startup_apps() })
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |app, cx| {
                app.startup_apps = apps;
                app.startup_loaded = true;
                cx.notify();
            });
        });
        let (services, services_error) = match list_services() {
            Ok(list) => (list, None),
            Err(code) => (Vec::new(), Some(code)),
        };
        let (user_sessions, sessions_error) = match list_sessions() {
            Ok(list) => (list, None),
            Err(code) => (Vec::new(), Some(code)),
        };
        let usage_for_process = gpu_usage.clone();
        let net_for_process = network_for_process.clone();
        let sampler_task = cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let s = sampler.clone();
                let usage_cache = usage_for_process.clone();
                let net_cache = net_for_process.clone();
                let snapshot = cx
                    .background_executor()
                    .spawn(async move {
                        let mut snapshot = s.lock().unwrap_or_else(|err| err.into_inner()).sample();
                        let usage = usage_cache
                            .lock()
                            .unwrap_or_else(|err| err.into_inner())
                            .clone();
                        for process in &mut snapshot.processes {
                            process.gpu_percent = usage
                                .percent_by_pid
                                .get(&process.pid)
                                .copied()
                                .unwrap_or(0.0);
                            process.gpu_engine = usage.engine_by_pid.get(&process.pid).cloned();
                        }
                        let net = net_cache
                            .lock()
                            .unwrap_or_else(|err| err.into_inner())
                            .clone();
                        snapshot.network_available = net.available;
                        snapshot.network_bytes_per_sec_by_pid = net.bytes_per_sec_by_pid;
                        snapshot
                    })
                    .await;

                let Some(this) = this.upgrade() else {
                    break;
                };
                this.update(cx, |app, cx| app.apply_process_snapshot(snapshot, cx));

                // Prime the delta-based counters quickly so the first real numbers
                // appear instead of a full interval of zeroes.
                let delay = if first { 300 } else { SAMPLE_INTERVAL_MS };
                first = false;
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
        });
        let gpu_task = cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let gs = gpu_sampler.clone();
                let cache = gpu_usage.clone();
                cx.background_executor()
                    .spawn(async move {
                        let mut guard = gs.lock().unwrap_or_else(|err| err.into_inner());
                        let sampler = guard.get_or_insert_with(ProcessGpuSampler::new);
                        let usage = sampler.sample();
                        *cache.lock().unwrap_or_else(|err| err.into_inner()) = usage;
                    })
                    .await;
                if this.upgrade().is_none() {
                    break;
                }
                let delay = if first { 300 } else { SAMPLE_INTERVAL_MS };
                first = false;
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
        });
        let perf_task = cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                let ps = perf_sampler.clone();
                let perf = cx
                    .background_executor()
                    .spawn(async move {
                        let mut guard = ps.lock().unwrap_or_else(|err| err.into_inner());
                        let sampler = guard.get_or_insert_with(PerfSampler::new);
                        sampler.sample()
                    })
                    .await;
                let Some(this) = this.upgrade() else {
                    break;
                };
                this.update(cx, |app, cx| app.apply_perf_snapshot(perf, cx));
                let delay = if first { 300 } else { SAMPLE_INTERVAL_MS };
                first = false;
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
        });
        let net_sampler_task = network_sampler.clone();
        let net_usage_task = network_usage.clone();
        let net_task = cx.spawn(async move |this, cx| {
            let mut last_totals: HashMap<u32, u64> = HashMap::new();
            let mut last_at: Option<std::time::Instant> = None;
            loop {
                let snapshot = net_sampler_task.snapshot();
                let now = std::time::Instant::now();
                let elapsed = last_at
                    .map(|t| now.saturating_duration_since(t).as_secs_f64())
                    .unwrap_or(0.0);
                let mut rates = HashMap::new();
                if snapshot.available && elapsed > 0.05 {
                    for (pid, total) in &snapshot.bytes_by_pid {
                        let prev = last_totals.get(pid).copied().unwrap_or(0);
                        let delta = total.saturating_sub(prev);
                        rates.insert(*pid, (delta as f64 / elapsed) as u64);
                    }
                }
                last_totals = snapshot.bytes_by_pid.clone();
                last_at = Some(now);
                *net_usage_task.lock().unwrap_or_else(|err| err.into_inner()) = NetworkUsage {
                    available: snapshot.available,
                    bytes_per_sec_by_pid: rates,
                };
                let Some(this) = this.upgrade() else {
                    break;
                };
                this.update(cx, |_, cx| cx.notify());
                let unavailable = net_sampler_task.is_unavailable();
                let available = net_sampler_task.is_available();
                if unavailable {
                    break;
                }
                // Poll quickly while the ETW session is still starting, then once
                // per Task Manager refresh interval.
                let delay = if available { SAMPLE_INTERVAL_MS } else { 200 };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
        });

        let app = Self {
            policy,
            palette,
            table,
            details,
            history,
            app_history,
            show_all_history: true,
            delete_history_confirm: false,
            search,
            active: initial_page,
            cpu_percent: 0.0,
            mem_used: 0,
            mem_total: 0,
            mem_load: 0,
            committed_bytes: 0,
            commit_limit_bytes: 0,
            process_count: 0,
            thread_count: 0,
            logical_processors: 0,
            cpu_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            mem_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            perf: None,
            perf_selection: PerfSelection::Cpu,
            core_histories: Vec::new(),
            disk_histories: HashMap::new(),
            net_histories: HashMap::new(),
            gpu_histories: HashMap::new(),
            pending_kill: None,
            action_message: None,
            new_task,
            new_task_open,
            startup_apps: Vec::new(),
            startup_selected: None,
            startup_loaded: false,
            startup_sort: (0, true),
            startup_icons: RefCell::new(ResourceCache::default()),
            services,
            services_selected: None,
            services_error,
            user_sessions,
            sessions_error,
            users_session: None,
            session_procs: Vec::new(),
            network_available: false,
            _network_sampler: network_sampler,
            _subscriptions: vec![search_sub, new_task_sub, table_sub, details_sub],
            _sampler_task: sampler_task,
            _perf_task: perf_task,
            _gpu_task: gpu_task,
            _net_task: net_task,
            _startup_task: startup_task,
        };
        if new_task_open {
            app.new_task.update(cx, |input, cx| input.focus(window, cx));
        }
        app
    }

    fn apply_process_snapshot(&mut self, snapshot: SystemSnapshot, cx: &mut Context<Self>) {
        self.cpu_percent = snapshot.cpu_percent;
        self.mem_used = snapshot.memory.used_bytes;
        self.mem_total = snapshot.memory.total_bytes;
        self.mem_load = snapshot.memory.load_percent;
        self.committed_bytes = snapshot.memory.committed_bytes;
        self.commit_limit_bytes = snapshot.memory.commit_limit_bytes;
        self.process_count = snapshot.process_count;
        self.thread_count = snapshot.thread_count;
        self.logical_processors = snapshot.logical_processors;
        self.network_available = snapshot.network_available;

        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_snapshot(&snapshot);
            table.refresh(cx);
            cx.notify();
        });
        self.session_procs = self.table.read(cx).delegate().individual_rows().to_vec();
        self.details.update(cx, |table, cx| {
            table.delegate_mut().set_snapshot(&snapshot);
            table.refresh(cx);
            cx.notify();
        });
        self.app_history.observe(&snapshot);
        self.app_history.save_if_due(false);
        let entries = self.app_history.entries();
        self.history.update(cx, |table, cx| {
            table.delegate_mut().set_entries(entries);
            table.delegate_mut().set_show_all(self.show_all_history);
            table.refresh(cx);
            cx.notify();
        });
        cx.notify();
    }

    fn apply_perf_snapshot(&mut self, perf: PerfSnapshot, cx: &mut Context<Self>) {
        self.record_perf_history(&perf);
        self.perf = Some(perf);
        cx.notify();
    }

    fn selected_proc(&self, cx: &App) -> Option<ProcRow> {
        match self.active {
            Page::Processes => {
                let table = self.table.read(cx);
                let row = match table.selection() {
                    TableSelection::Row(row) | TableSelection::Cell(row, _) => row,
                    _ => return None,
                };
                table
                    .delegate()
                    .rows
                    .get(row)
                    .filter(|r| !r.is_section())
                    .cloned()
            }
            Page::Details => {
                let table = self.details.read(cx);
                let row = match table.selection() {
                    TableSelection::Row(row) | TableSelection::Cell(row, _) => row,
                    _ => return None,
                };
                table.delegate().rows.get(row).cloned()
            }
            _ => None,
        }
    }

    pub(crate) fn open_details_for(&mut self, pid: u32, cx: &mut Context<Self>) {
        self.active = Page::Details;
        self.pending_kill = None;
        self.action_message = None;
        self.details.update(cx, |table, cx| {
            if let Some(index) = table.delegate().index_of_pid(pid) {
                table.set_selected_row(index, cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    fn request_kill_selected(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.selected_proc(cx) else {
            return;
        };
        self.request_kill_pids(row.name.to_string(), row.pids, cx);
    }

    /// Opens the inline confirmation for a single process or for every process in an
    /// application group (same semantics as Task Manager's "End task").
    pub(crate) fn request_kill_pids(
        &mut self,
        name: String,
        pids: Vec<u32>,
        cx: &mut Context<Self>,
    ) {
        if pids.is_empty() {
            return;
        }
        let self_pid = std::process::id();
        if pids
            .iter()
            .any(|pid| *pid == 0 || *pid == 4 || *pid == self_pid)
        {
            self.pending_kill = None;
            self.action_message = Some(ActionMessage {
                text: win_locale::tr_format!("无法结束受系统保护的进程 {} (PID {})", name, pids[0])
                    .into(),
                is_error: true,
            });
            self.schedule_message_auto_clear(cx);
        } else {
            self.action_message = None;
            self.pending_kill = Some(PendingKill {
                pids,
                name: name.into(),
            });
        }
        cx.notify();
    }

    fn confirm_kill(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_kill.take() else {
            return;
        };
        let total = pending.pids.len();
        let mut killed = 0usize;
        let mut first_error: Option<(u32, u32)> = None;
        for pid in &pending.pids {
            match terminate_process(*pid) {
                Ok(()) => killed += 1,
                Err(code) => {
                    if first_error.is_none() {
                        first_error = Some((*pid, code));
                    }
                }
            }
        }
        self.action_message = Some(if let Some((pid, code)) = first_error {
            ActionMessage {
                text: if total > 1 {
                    win_locale::tr_format!(
                        "已结束 {}/{} 个进程，但 PID {} 失败：错误 {}（可能需要管理员身份，或进程受保护）",
                        killed, total, pid, code
                    )
                    .into()
                } else {
                    win_locale::tr_format!(
                        "无法结束 {} (PID {})：错误 {}（可能需要以管理员身份运行，或进程受系统保护）",
                        pending.name, pid, code
                    )
                    .into()
                },
                is_error: true,
            }
        } else if total > 1 {
            ActionMessage {
                text: win_locale::tr_format!("已结束 “{}” 的 {} 个进程", pending.name, total)
                    .into(),
                is_error: false,
            }
        } else {
            ActionMessage {
                text: win_locale::tr_format!("已结束 {} (PID {})", pending.name, pending.pids[0])
                    .into(),
                is_error: false,
            }
        });
        self.table.update(cx, |table, cx| table.clear_selection(cx));
        self.details
            .update(cx, |table, cx| table.clear_selection(cx));
        self.schedule_message_auto_clear(cx);
        cx.notify();
    }

    /// Enables or disables efficiency mode (EcoQoS) for one process or all processes in
    /// an application group, reporting partial failures (protected processes, access denied).
    pub(crate) fn toggle_efficiency_for(
        &mut self,
        pids: Vec<u32>,
        enable: bool,
        cx: &mut Context<Self>,
    ) {
        if pids.is_empty() {
            return;
        }
        let mut ok = 0usize;
        let mut first_error: Option<(u32, u32)> = None;
        for pid in &pids {
            match set_efficiency_mode(*pid, enable) {
                Ok(()) => ok += 1,
                Err(code) => {
                    if first_error.is_none() {
                        first_error = Some((*pid, code));
                    }
                }
            }
        }
        let action = if enable {
            win_locale::tr("开启")
        } else {
            win_locale::tr("关闭")
        };
        self.action_message = Some(match first_error {
            Some((pid, code)) if ok == 0 => ActionMessage {
                text: win_locale::tr_format!(
                    "无法{}效率模式 (PID {})：错误 {}（可能需要管理员身份，或进程受保护）",
                    action,
                    pid,
                    code
                )
                .into(),
                is_error: true,
            },
            Some((pid, code)) => ActionMessage {
                text: win_locale::tr_format!(
                    "已为 {} 个进程{}效率模式，PID {} 失败：错误 {}",
                    ok,
                    action,
                    pid,
                    code
                )
                .into(),
                is_error: true,
            },
            None => ActionMessage {
                text: if pids.len() > 1 {
                    win_locale::tr_format!(
                        "已为 “{}” 的 {} 个进程{}效率模式",
                        pids.len(),
                        ok,
                        action
                    )
                    .into()
                } else {
                    win_locale::tr_format!("已{}效率模式 (PID {})", action, pids[0]).into()
                },
                is_error: false,
            },
        });
        self.pending_kill = None;
        self.schedule_message_auto_clear(cx);
        cx.notify();
    }

    /// Runs the command typed into the "Run new task" bar (Enter or Run button).
    fn submit_new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.new_task.read(cx).value().trim().to_string();
        if command.is_empty() {
            return;
        }
        self.action_message = Some(match launch_new_task(&command) {
            Ok(()) => ActionMessage {
                text: win_locale::tr_format!("已启动新任务：{}", command).into(),
                is_error: false,
            },
            Err(code) => ActionMessage {
                text: win_locale::tr_format!("无法启动新任务 “{}”：错误 {}", command, code).into(),
                is_error: true,
            },
        });
        self.new_task
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_task_open = false;
        self.schedule_message_auto_clear(cx);
        cx.notify();
    }

    /// Clears the result banner after a few seconds so it does not keep shifting the table.
    fn schedule_message_auto_clear(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.action_message.as_ref() else {
            return;
        };
        let expected = message.text.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |app, cx| {
                if app
                    .action_message
                    .as_ref()
                    .is_some_and(|message| message.text.as_ref() == expected.as_str())
                {
                    app.action_message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn header_subtitle(&self, active: Page) -> String {
        match active {
            Page::Processes | Page::Details => {
                win_locale::tr_format!(
                    "{} 个进程 · {} 个线程",
                    self.process_count,
                    self.thread_count
                )
            }
            Page::Performance => {
                win_locale::tr_format!("{} 个逻辑处理器 · 实时更新", self.logical_processors)
            }
            Page::Startup => {
                if !self.startup_loaded {
                    win_locale::tr("正在读取启动项…").to_string()
                } else {
                    win_locale::tr_format!("{} 个启动项", self.startup_apps.len())
                }
            }
            Page::Users => match self.sessions_error {
                Some(code) => win_locale::tr_format!("无法读取用户会话（错误 {}）", code),
                None => win_locale::tr_format!("{} 个会话", self.user_sessions.len()),
            },
            Page::Services => match self.services_error {
                Some(code) => win_locale::tr_format!("无法读取系统服务（错误 {}）", code),
                None => win_locale::tr_format!(
                    "{} 个服务 · {} 个正在运行",
                    self.services.len(),
                    self.services.iter().filter(|s| s.running).count()
                ),
            },
            Page::Settings => win_locale::tr("外观、行为与版本信息").to_string(),
            Page::AppHistory => win_locale::tr_format!(
                "资源使用率历史自 {} 起累计 · {} 个应用（网络使用率需管理员权限）",
                self.app_history.since_date(),
                self.app_history.entry_count()
            ),
        }
    }
}

impl Render for TaskManagerApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.active;
        let p = self.palette;
        let is_perf = active == Page::Performance;

        let content: AnyElement = match active {
            Page::Processes => self.render_processes_page(cx),
            Page::Performance => self.render_performance_page(cx),
            Page::Details => self.render_details_page(cx),
            Page::Startup => self.render_startup_page(cx),
            Page::Users => self.render_users_page(cx),
            Page::Services => self.render_services_page(cx),
            Page::Settings => self.render_settings_page(),
            Page::AppHistory => self.render_app_history_page(cx),
        };

        let mut main = v_flex().flex_1().min_w_0().h_full();
        if !is_perf {
            main = main.px_5().py_4().gap_3().child(self.render_header(active));
        }
        h_flex()
            .size_full()
            .font(winui_core::native_ui_font())
            .text_color(rgb(p.text))
            // Root stays transparent in translucent mode so the DWM backdrop shows through.
            .child(self.render_sidebar(active, cx))
            .child(main.child(content))
    }
}

impl TaskManagerApp {
    fn render_sidebar(&self, active: Page, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let mut rail = v_flex()
            .w(px(236.))
            .h_full()
            .px_3()
            .py_4()
            .gap_1()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pb_3()
                    .mb_1()
                    .child(
                        div()
                            .size(px(28.))
                            .rounded_md()
                            .bg(rgb(p.accent))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(themed_rgb(0x0b1f2a))
                            .text_sm()
                            .font_semibold()
                            .child(win_locale::tr("任")),
                    )
                    .child(
                        h_flex().items_center().child(
                            div()
                                .text_base()
                                .font_semibold()
                                .child(win_locale::t("任务管理器", "Task Manager")),
                        ),
                    ),
            );

        for page in Page::ALL {
            let selected = page == active;
            rail = rail.child(self.render_nav_item(page, selected, cx));
        }

        rail
    }

    fn render_nav_item(
        &self,
        page: Page,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        div()
            .id(page.label())
            .w_full()
            .h(px(38.))
            .px_3()
            .rounded_md()
            .flex()
            .items_center()
            .gap_3()
            .cursor_pointer()
            .when(selected, |d| d.bg(p.card_strong))
            .hover(|s| s.bg(themed_rgba(0xffffff14)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.active = page;
                this.pending_kill = None;
                this.action_message = None;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(18.))
                    .text_center()
                    .text_sm()
                    .text_color(rgb(if selected { p.accent } else { p.text_muted }))
                    .child(page.glyph()),
            )
            .child(
                div()
                    .text_sm()
                    .when(selected, |d| d.font_semibold())
                    .child(page.label()),
            )
    }

    fn render_header(&self, active: Page) -> impl IntoElement {
        let p = self.palette;
        let show_search = matches!(active, Page::Processes | Page::Details);
        h_flex()
            .items_center()
            .justify_between()
            .child(
                v_flex()
                    .gap_0p5()
                    .child(div().text_2xl().font_semibold().child(active.label()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(p.text_muted))
                            .child(self.header_subtitle(active)),
                    ),
            )
            .child(div().w(px(260.)).when(show_search, |d| {
                d.child(
                    Input::new(&self.search)
                        .small()
                        .cleanable(true)
                        .aria_label(win_locale::t("搜索进程", "Search processes")),
                )
            }))
    }

    fn render_summary_cards(&self) -> Vec<AnyElement> {
        let p = self.palette;
        let cards: [(&str, String); 4] = [
            ("CPU", format_cpu(self.cpu_percent)),
            (
                win_locale::tr("内存"),
                format!(
                    "{} / {} ({}%)",
                    format_bytes(self.mem_used),
                    format_bytes(self.mem_total),
                    self.mem_load
                ),
            ),
            (win_locale::tr("进程"), self.process_count.to_string()),
            (win_locale::tr("线程"), format_count(self.thread_count)),
        ];
        cards
            .into_iter()
            .map(|(label, value)| {
                v_flex()
                    .flex_1()
                    .p_3()
                    .gap_1()
                    .rounded_lg()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .child(div().text_xs().text_color(rgb(p.text_muted)).child(label))
                    .child(div().text_lg().font_semibold().child(value))
                    .into_any_element()
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // Processes page
    // -----------------------------------------------------------------------

    fn render_processes_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let (filtered, total) = {
            let delegate = self.table.read(cx).delegate();
            (delegate.visible_process_count(), delegate.total_count)
        };
        let has_selection = self.selected_proc(cx).is_some();

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .children(self.render_summary_cards()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .rounded_lg()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(self.render_table_toolbar(
                        "end-task-processes",
                        win_locale::tr("进程"),
                        win_locale::tr_format!(
                            "显示 {} / {} 个进程 · 点击列头任意位置排序，右键打开菜单，双击查看详细信息{}",
                            filtered,
                            total,
                            if self.network_available {
                                ""
                            } else {
                                win_locale::tr(" · 网络使用率需管理员权限")
                            }
                        ),
                        has_selection,
                        true,
                        cx,
                    ))
                    .when(self.new_task_open, |d| d.child(self.render_new_task_bar(cx)))
                    .when(self.pending_kill.is_some(), |d| d.child(self.render_confirm_bar(cx)))
                    .when(self.action_message.is_some(), |d| d.child(self.render_message_bar()))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(
                                DataTable::new(&self.table)
                                    .stripe(true)
                                    .scrollbar_visible(true, true)
                                    .scrollbar_mode(ScrollbarMode::Always),
                            ),
                    ),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Details page
    // -----------------------------------------------------------------------

    fn render_details_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let (filtered, total) = {
            let delegate = self.details.read(cx).delegate();
            (delegate.rows.len(), delegate.total_count)
        };
        let has_selection = self.selected_proc(cx).is_some();

        v_flex()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(self.render_table_toolbar(
                "end-task-details",
                win_locale::tr("详细信息"),
                win_locale::tr_format!(
                    "显示 {} / {} 个 · 点击列头任意位置排序，右键打开菜单",
                    filtered,
                    total
                ),
                has_selection,
                false,
                cx,
            ))
            .when(self.pending_kill.is_some(), |d| {
                d.child(self.render_confirm_bar(cx))
            })
            .when(self.action_message.is_some(), |d| {
                d.child(self.render_message_bar())
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.details).stripe(true)),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Startup apps page
    // -----------------------------------------------------------------------

    fn toggle_startup_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(app) = self.startup_apps.get(index).cloned() else {
            return;
        };
        let target = !app.enabled;
        self.action_message = Some(match set_startup_enabled(&app, target) {
            Ok(()) => {
                if let Some(item) = self.startup_apps.get_mut(index) {
                    item.enabled = target;
                }
                let key = (app.name.clone(), app.location, app.command.clone());
                self._startup_task = cx.spawn(async move |this, cx| {
                    let apps = cx
                        .background_executor()
                        .spawn(async { list_startup_apps() })
                        .await;
                    let Some(this) = this.upgrade() else {
                        return;
                    };
                    this.update(cx, |app, cx| {
                        app.startup_apps = apps;
                        let fallback = index.min(app.startup_apps.len().saturating_sub(1));
                        app.startup_selected = app
                            .startup_apps
                            .iter()
                            .position(|item| {
                                item.name == key.0
                                    && item.location == key.1
                                    && item.command == key.2
                            })
                            .or_else(|| {
                                (!app.startup_apps.is_empty()).then_some(fallback)
                            });
                        cx.notify();
                    });
                });
                ActionMessage {
                    text: win_locale::tr_format!(
                        "已{}启动项 “{}”",
                        if target { win_locale::tr("启用") } else { win_locale::tr("禁用") },
                        app.name
                    )
                    .into(),
                    is_error: false,
                }
            }
            Err(code) => ActionMessage {
                text: win_locale::tr_format!(
                    "无法{}启动项 “{}”：错误 {}（所有用户启动项需要管理员身份，受策略控制的应用无法修改）",
                    if target { win_locale::tr("启用") } else { win_locale::tr("禁用") },
                    app.name,
                    code
                )
                .into(),
                is_error: true,
            },
        });
        self.schedule_message_auto_clear(cx);
        cx.notify();
    }

    fn render_startup_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let mut order: Vec<usize> = (0..self.startup_apps.len()).collect();
        let (sort_col, sort_asc) = self.startup_sort;
        order.sort_by(|&a, &b| {
            let left = &self.startup_apps[a];
            let right = &self.startup_apps[b];
            let ordering = match sort_col {
                1 => left
                    .publisher
                    .to_ascii_lowercase()
                    .cmp(&right.publisher.to_ascii_lowercase()),
                2 | 3 => left.enabled.cmp(&right.enabled),
                _ => left
                    .name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase()),
            };
            let ordering = if sort_asc {
                ordering
            } else {
                ordering.reverse()
            };
            ordering.then_with(|| {
                left.name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase())
            })
        });
        let sort_arrow = |column: usize| -> &'static str {
            if self.startup_sort.0 == column {
                if self.startup_sort.1 { " ▲" } else { " ▼" }
            } else {
                " ⇅"
            }
        };
        let name_header = win_locale::tr_format!("名称{}", sort_arrow(0));
        let publisher_header = win_locale::tr_format!("发布者{}", sort_arrow(1));
        let status_header = win_locale::tr_format!("状态{}", sort_arrow(2));
        let impact_header = win_locale::tr_format!("启动影响{}", sort_arrow(3));
        let header_click = |column: usize| {
            cx.listener(
                move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                    if this.startup_sort.0 == column {
                        this.startup_sort.1 = !this.startup_sort.1;
                    } else {
                        this.startup_sort = (column, true);
                    }
                    cx.notify();
                },
            )
        };
        let enabled_count = self.startup_apps.iter().filter(|app| app.enabled).count();
        let selected = self
            .startup_selected
            .and_then(|index| self.startup_apps.get(index).cloned());
        let toggle_label = match &selected {
            Some(app) if app.enabled => Self::startup_toggle_label(true),
            Some(_) => Self::startup_toggle_label(false),
            None => win_locale::tr("禁用"),
        };
        let summary = if self.startup_loaded {
            win_locale::tr_format!(
                "共 {} 项 · 已启用 {} 项 · 右键可快速启用/禁用",
                self.startup_apps.len(),
                enabled_count
            )
        } else {
            win_locale::tr("正在读取启动项…").to_string()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(win_locale::tr("启动应用")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(summary),
                    )
                    .child(
                        Button::new("startup-toggle")
                            .compact()
                            .ghost()
                            .label(toggle_label)
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(index) = this.startup_selected {
                                    this.toggle_startup_entry(index, cx);
                                }
                            })),
                    ),
            )
            .when(self.action_message.is_some(), |d| {
                d.child(self.render_message_bar())
            })
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(
                        div()
                            .id("startup-th-name")
                            .w(px(220.))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(p.text)))
                            .child(name_header)
                            .on_click(header_click(0)),
                    )
                    .child(
                        div()
                            .id("startup-th-publisher")
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(p.text)))
                            .child(publisher_header)
                            .on_click(header_click(1)),
                    )
                    .child(
                        div()
                            .id("startup-th-status")
                            .w(px(90.))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(p.text)))
                            .child(status_header)
                            .on_click(header_click(2)),
                    )
                    .child(
                        div()
                            .id("startup-th-impact")
                            .w(px(110.))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(p.text)))
                            .child(impact_header)
                            .on_click(header_click(3)),
                    ),
            )
            .child(
                v_flex()
                    .id("startup-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .when(self.startup_apps.is_empty(), |d| {
                        d.child(div().p_6().text_sm().text_color(rgb(p.text_muted)).child(
                            if self.startup_loaded {
                                win_locale::tr("未发现启动项。")
                            } else {
                                win_locale::tr("正在读取启动项…")
                            },
                        ))
                    })
                    .children(order.into_iter().map(|index| {
                        let app = &self.startup_apps[index];
                        let is_selected = self.startup_selected == Some(index);
                        let icon_path = Self::startup_icon_path(app);
                        let menu_entity = cx.entity();
                        let menu_path = icon_path.clone();
                        let menu_enabled = app.enabled;
                        let icon = if icon_path.is_empty() {
                            None
                        } else {
                            self.startup_icons.borrow_mut().icon(&icon_path)
                        };
                        let row_bg = if is_selected {
                            match p.mode {
                                SurfaceMode::Solid => themed_rgb(0x2a3a4a),
                                SurfaceMode::Translucent => themed_rgba(0x4aa8ff26),
                            }
                        } else {
                            themed_rgba(0x00000000)
                        };
                        h_flex()
                            .id(("startup-row", index))
                            .w_full()
                            .px_4()
                            .py_2()
                            .gap_3()
                            .items_center()
                            .bg(row_bg)
                            .cursor_pointer()
                            .border_b_1()
                            .border_color(p.border)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.startup_selected = Some(index);
                                this.action_message = None;
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, _, cx| {
                                    // Native Task Manager selects the row under the cursor
                                    // before opening its context menu.
                                    this.startup_selected = Some(index);
                                    cx.notify();
                                }),
                            )
                            .context_menu(move |menu, _window, _cx| {
                                let entity = menu_entity.clone();
                                let label = Self::startup_toggle_label(menu_enabled);
                                let mut menu = menu.item(PopupMenuItem::new(label).on_click(
                                    move |_, _, cx: &mut App| {
                                        entity.update(cx, |this, cx| {
                                            this.startup_selected = Some(index);
                                            this.toggle_startup_entry(index, cx);
                                        });
                                    },
                                ));
                                if !menu_path.is_empty() {
                                    let path_for_open = menu_path.clone();
                                    let path_for_props = menu_path.clone();
                                    menu = menu
                                        .item(PopupMenuItem::separator())
                                        .item(
                                            PopupMenuItem::new(win_locale::tr("打开文件所在位置"))
                                                .on_click(move |_, _, _cx: &mut App| {
                                                    let _ = win_sysinfo::open_file_location(
                                                        &path_for_open,
                                                    );
                                                }),
                                        )
                                        .item(PopupMenuItem::new(win_locale::tr("属性")).on_click(
                                            move |_, _, _cx: &mut App| {
                                                let _ = win_sysinfo::show_properties(
                                                    std::path::Path::new(&path_for_props),
                                                );
                                            },
                                        ));
                                }
                                menu
                            })
                            .child(
                                h_flex()
                                    .w(px(220.))
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .children(icon.map(|image| img(image).size(px(18.))))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .text_sm()
                                            .truncate()
                                            .child(app.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .truncate()
                                    .child(if app.publisher.is_empty() {
                                        "—".to_string()
                                    } else {
                                        app.publisher.clone()
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(90.))
                                    .flex_shrink_0()
                                    .text_sm()
                                    .text_color(rgb(if app.enabled {
                                        OK_GREEN
                                    } else {
                                        p.text_muted
                                    }))
                                    .child(if app.enabled {
                                        win_locale::tr("已启用")
                                    } else {
                                        win_locale::tr("已禁用")
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(110.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child(if app.enabled {
                                        win_locale::tr("未测量")
                                    } else {
                                        win_locale::tr("无")
                                    }),
                            )
                    })),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Users page
    // -----------------------------------------------------------------------

    fn startup_toggle_label(enabled: bool) -> &'static str {
        if enabled {
            win_locale::tr("禁用")
        } else {
            win_locale::tr("启用")
        }
    }

    fn startup_icon_path(app: &StartupApp) -> String {
        let command = app.command.trim();
        if let Some(inner) = command.strip_prefix('"') {
            return inner
                .split('"')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
        }
        let lowered = command.to_ascii_lowercase();
        if let Some(index) = lowered.find(".exe") {
            return command[..index + 4].trim().to_string();
        }
        command
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches('"')
            .to_string()
    }

    fn is_critical_image(name: &str) -> bool {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "system"
                | "registry"
                | "smss.exe"
                | "csrss.exe"
                | "wininit.exe"
                | "services.exe"
                | "lsass.exe"
                | "winlogon.exe"
                | "fontdrvhost.exe"
                | "dwm.exe"
        )
    }

    fn session_processes_for(&self, session_id: u32) -> Vec<ProcRow> {
        let mut rows: Vec<ProcRow> = self
            .session_procs
            .iter()
            .filter(|row| row.session_id == session_id)
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            b.cpu
                .total_cmp(&a.cpu)
                .then_with(|| b.memory.cmp(&a.memory))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
                .then_with(|| a.pid.cmp(&b.pid))
        });
        rows
    }

    /// PIDs that a normal user may terminate for this session: excludes protected
    /// processes, critical system images, the idle/system PIDs and ourselves.
    fn session_kill_pids(&self, session_id: u32) -> Vec<u32> {
        let self_pid = std::process::id();
        self.session_procs
            .iter()
            .filter(|row| {
                row.session_id == session_id
                    && !row.protected
                    && row.pid > 4
                    && row.pid != self_pid
                    && !Self::is_critical_image(&row.exe_name)
            })
            .map(|row| row.pid)
            .collect()
    }

    fn request_kill_session(&mut self, session_id: u32, cx: &mut Context<Self>) {
        let pids = self.session_kill_pids(session_id);
        if pids.is_empty() {
            self.pending_kill = None;
            self.action_message = Some(ActionMessage {
                text: win_locale::tr_format!(
                    "会话 {} 没有可结束的用户进程（系统/受保护进程已过滤）",
                    session_id
                )
                .into(),
                is_error: true,
            });
            self.schedule_message_auto_clear(cx);
            cx.notify();
            return;
        }
        let label = self
            .user_sessions
            .iter()
            .find(|s| s.session_id == session_id)
            .map(|s| {
                if s.user_name.is_empty() {
                    win_locale::tr_format!("会话 {}", session_id)
                } else {
                    win_locale::tr_format!("会话 {} ({})", session_id, s.user_name)
                }
            })
            .unwrap_or_else(|| win_locale::tr_format!("会话 {}", session_id));
        self.request_kill_pids(label, pids, cx);
    }

    fn render_users_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        // Only real user sessions belong in Task Manager's Users page (skip the
        // Services session 0 and the RDP listener pseudo-session).
        let sessions: Vec<&UserSession> = self
            .user_sessions
            .iter()
            .filter(|s| s.session_id > 0 && s.state != win_locale::tr("侦听"))
            .collect();
        let active_users = sessions.iter().filter(|s| !s.user_name.is_empty()).count();
        let selected = self
            .users_session
            .and_then(|sid| sessions.iter().find(|s| s.session_id == sid).copied());
        let selected_kill_pids = selected
            .map(|s| self.session_kill_pids(s.session_id))
            .unwrap_or_default();

        let mut body_rows: Vec<AnyElement> = Vec::new();
        for (index, session) in sessions.iter().enumerate() {
            let display_name = if session.user_name.is_empty() {
                "—".to_string()
            } else {
                session.user_name.clone()
            };
            let active = session.state == win_locale::tr("活动");
            let procs = self.session_processes_for(session.session_id);
            let proc_count = procs.len();
            let cpu_sum: f32 = procs.iter().map(|r| r.cpu).sum();
            let mem_sum: u64 = procs.iter().map(|r| r.memory).sum();
            let expanded = self.users_session == Some(session.session_id);
            let row_bg = if expanded {
                match p.mode {
                    SurfaceMode::Solid => themed_rgb(0x2a3a4a),
                    SurfaceMode::Translucent => themed_rgba(0x4aa8ff26),
                }
            } else {
                themed_rgba(0x00000000)
            };
            let sid = session.session_id;
            body_rows.push(
                h_flex()
                    .id(("user-row", index))
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .bg(row_bg)
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(p.border)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.users_session = if this.users_session == Some(sid) {
                            None
                        } else {
                            Some(sid)
                        };
                        this.pending_kill = None;
                        this.action_message = None;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .w(px(150.))
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .size(px(16.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child(if expanded { "▾" } else { "▸" }),
                            )
                            .child(div().min_w_0().truncate().text_sm().child(display_name)),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(session.session_id.to_string()),
                    )
                    .child(
                        div()
                            .w(px(76.))
                            .flex_shrink_0()
                            .text_sm()
                            .text_color(rgb(if active { OK_GREEN } else { p.text_muted }))
                            .child(session.state),
                    )
                    .child(
                        div()
                            .w(px(120.))
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .truncate()
                            .child(session.station_name.clone()),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(themed_rgb(0xcfcfcf))
                            .child(proc_count.to_string()),
                    )
                    .child(
                        div()
                            .w(px(72.))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(themed_rgb(0xcfcfcf))
                            .child(format_cpu(cpu_sum)),
                    )
                    .child(
                        div()
                            .w(px(100.))
                            .flex_shrink_0()
                            .text_right()
                            .text_xs()
                            .text_color(themed_rgb(0xcfcfcf))
                            .child(format_bytes(mem_sum)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .truncate()
                            .child(if session.client_name.is_empty() {
                                win_locale::tr("本地").to_string()
                            } else {
                                session.client_name.clone()
                            }),
                    )
                    .into_any_element(),
            );

            if expanded {
                if procs.is_empty() {
                    body_rows.push(
                        h_flex()
                            .w_full()
                            .pl(px(44.))
                            .pr_4()
                            .py_2()
                            .border_b_1()
                            .border_color(p.border)
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr("该会话当前没有可见进程。"))
                            .into_any_element(),
                    );
                }
                for (proc_index, proc_row) in procs.into_iter().enumerate() {
                    let pid = proc_row.pid;
                    let kill_name = proc_row.name.to_string();
                    let can_kill = !proc_row.protected
                        && pid > 4
                        && pid != std::process::id()
                        && !Self::is_critical_image(&proc_row.exe_name);
                    body_rows.push(
                        h_flex()
                            .id(("user-proc-row", proc_index))
                            .w_full()
                            .py_1p5()
                            .pl(px(44.))
                            .pr_4()
                            .gap_3()
                            .items_center()
                            .border_b_1()
                            .border_color(p.border)
                            .child(
                                h_flex()
                                    .w(px(150.))
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_2()
                                    .child(div().size(px(6.)).rounded_full().bg(rgb(
                                        if proc_row.protected {
                                            p.warning
                                        } else {
                                            p.accent
                                        },
                                    )))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .child(proc_row.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child(pid.to_string()),
                            )
                            .child(
                                div()
                                    .w(px(76.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(if proc_row.protected {
                                        p.warning
                                    } else {
                                        OK_GREEN
                                    }))
                                    .child(if proc_row.protected {
                                        win_locale::tr("受保护")
                                    } else {
                                        win_locale::tr("正在运行")
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(120.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child(proc_row.exe_name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(64.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(themed_rgb(0xcfcfcf))
                                    .child(format_cpu(proc_row.cpu)),
                            )
                            .child(
                                div()
                                    .w(px(72.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(themed_rgb(0xcfcfcf))
                                    .child(format_bytes(proc_row.memory)),
                            )
                            .child(div().w(px(100.)).flex_shrink_0())
                            .child(div().flex_1().min_w_0())
                            .when(can_kill, |d| {
                                d.child(
                                    div()
                                        .id(("user-proc-end", proc_index))
                                        .size(px(24.))
                                        .rounded_md()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(themed_rgba(0xff5a5a26)))
                                        .text_color(themed_rgb(0xd0d0d0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.request_kill_pids(
                                                kill_name.clone(),
                                                vec![pid],
                                                cx,
                                            );
                                        }))
                                        .child("✕"),
                                )
                            })
                            .into_any_element(),
                    );
                }
            }
        }

        v_flex()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().text_sm().font_semibold().child(win_locale::tr("用户")))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr_format!(
                                "共 {} 个用户会话 · {} 个已登录用户 · 点击会话展开进程，可按会话结束其用户进程",
                                sessions.len(),
                                active_users
                            )),
                    )
                    .child(
                        Button::new("user-end-session")
                            .compact()
                            .ghost()
                            .label(win_locale::tr("结束会话进程"))
                            .disabled(selected_kill_pids.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(sid) = this.users_session {
                                    this.request_kill_session(sid, cx);
                                }
                            })),
                    ),
            )
            .when(self.pending_kill.is_some(), |d| {
                d.child(self.render_confirm_bar(cx))
            })
            .when(self.action_message.is_some(), |d| {
                d.child(self.render_message_bar())
            })
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(div().w(px(150.)).flex_shrink_0().child(win_locale::tr("用户")))
                    .child(div().w(px(64.)).flex_shrink_0().text_right().child(win_locale::tr("会话 ID")))
                    .child(div().w(px(76.)).flex_shrink_0().child(win_locale::tr("状态")))
                    .child(div().w(px(120.)).flex_shrink_0().child(win_locale::tr("会话站点")))
                    .child(div().w(px(64.)).flex_shrink_0().text_right().child(win_locale::tr("进程")))
                    .child(div().w(px(72.)).flex_shrink_0().text_right().child("CPU"))
                    .child(div().w(px(100.)).flex_shrink_0().text_right().child(win_locale::tr("内存")))
                    .child(div().flex_1().min_w_0().child(win_locale::tr("客户端"))),
            )
            .child(
                v_flex()
                    .id("users-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .when(sessions.is_empty(), |d| {
                        d.child(
                            div()
                                .p_6()
                                .text_sm()
                                .text_color(rgb(p.text_muted))
                                .child(match self.sessions_error {
                                    Some(code) => win_locale::tr_format!("无法读取用户会话（错误 {}）", code),
                                    None => win_locale::tr("没有已登录的用户会话。").to_string(),
                                }),
                        )
                    })
                    .children(body_rows),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Services page
    // -----------------------------------------------------------------------

    fn control_selected_service(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(service) = self
            .services_selected
            .and_then(|index| self.services.get(index).cloned())
        else {
            return;
        };
        let result = match action {
            "start" => start_service(&service.name),
            "stop" => stop_service(&service.name),
            _ => restart_service(&service.name),
        };
        let verb = match action {
            "start" => win_locale::tr("启动"),
            "stop" => win_locale::tr("停止"),
            _ => win_locale::tr("重新启动"),
        };
        match result {
            Ok(()) => {
                let (services, error) = match list_services() {
                    Ok(list) => (list, None),
                    Err(code) => (Vec::new(), Some(code)),
                };
                self.services = services;
                self.services_error = error;
                self.services_selected = self
                    .services
                    .iter()
                    .position(|item| item.name == service.name);
                self.action_message = Some(ActionMessage {
                    text: win_locale::tr_format!("已{}服务 “{}”", verb, service.display_name)
                        .into(),
                    is_error: false,
                });
            }
            Err(code) => {
                let detail = match code {
                    5 => win_locale::tr("拒绝访问，系统服务控制需要以管理员身份运行"),
                    1053 => win_locale::tr("等待服务停止超时"),
                    1060 => win_locale::tr("服务不存在"),
                    1062 => win_locale::tr("服务未启动"),
                    1072 => win_locale::tr("服务已被标记为删除"),
                    _ => win_locale::tr("系统服务控制失败"),
                };
                self.action_message = Some(ActionMessage {
                    text: win_locale::tr_format!(
                        "无法{}服务 “{}”：错误 {}（{}）",
                        verb,
                        service.display_name,
                        code,
                        detail
                    )
                    .into(),
                    is_error: true,
                });
            }
        }
        self.schedule_message_auto_clear(cx);
        cx.notify();
    }

    fn render_services_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let running_count = self.services.iter().filter(|s| s.running).count();
        let selected = self
            .services_selected
            .and_then(|index| self.services.get(index).cloned());
        let can_start = selected.as_ref().is_some_and(|s| !s.running);
        let can_stop = selected.as_ref().is_some_and(|s| s.running);
        v_flex()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(win_locale::tr("服务")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr_format!(
                                "共 {} 个服务 · {} 个正在运行，点击行可启动、停止或重新启动",
                                self.services.len(),
                                running_count
                            )),
                    )
                    .child(
                        Button::new("service-start")
                            .compact()
                            .ghost()
                            .label(win_locale::tr("启动"))
                            .disabled(!can_start)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.control_selected_service("start", cx);
                            })),
                    )
                    .child(
                        Button::new("service-stop")
                            .compact()
                            .ghost()
                            .label(win_locale::tr("停止"))
                            .disabled(!can_stop)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.control_selected_service("stop", cx);
                            })),
                    )
                    .child(
                        Button::new("service-restart")
                            .compact()
                            .ghost()
                            .label(win_locale::tr("重新启动"))
                            .disabled(!can_stop)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.control_selected_service("restart", cx);
                            })),
                    ),
            )
            .when(self.action_message.is_some(), |d| {
                d.child(self.render_message_bar())
            })
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(
                        div()
                            .w(px(240.))
                            .flex_shrink_0()
                            .child(win_locale::tr("显示名称")),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .flex_shrink_0()
                            .child(win_locale::tr("服务名称")),
                    )
                    .child(
                        div()
                            .w(px(90.))
                            .flex_shrink_0()
                            .child(win_locale::tr("状态")),
                    )
                    .child(div().w(px(70.)).flex_shrink_0().text_right().child("PID")),
            )
            .child(
                v_flex()
                    .id("services-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .when(self.services.is_empty(), |d| {
                        d.child(div().p_6().text_sm().text_color(rgb(p.text_muted)).child(
                            match self.services_error {
                                Some(code) => {
                                    win_locale::tr_format!("无法读取系统服务（错误 {}）", code)
                                }
                                None => win_locale::tr("没有可显示的服务。").to_string(),
                            },
                        ))
                    })
                    .children(self.services.iter().enumerate().map(|(index, service)| {
                        let is_selected = self.services_selected == Some(index);
                        let row_bg = if is_selected {
                            match p.mode {
                                SurfaceMode::Solid => themed_rgb(0x2a3a4a),
                                SurfaceMode::Translucent => themed_rgba(0x4aa8ff26),
                            }
                        } else {
                            themed_rgba(0x00000000)
                        };
                        h_flex()
                            .id(("service-row", index))
                            .w_full()
                            .px_4()
                            .py_2()
                            .gap_3()
                            .items_center()
                            .bg(row_bg)
                            .cursor_pointer()
                            .border_b_1()
                            .border_color(p.border)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.services_selected = Some(index);
                                this.action_message = None;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(240.))
                                    .flex_shrink_0()
                                    .text_sm()
                                    .truncate()
                                    .child(service.display_name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(180.))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .truncate()
                                    .child(service.name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(90.))
                                    .flex_shrink_0()
                                    .text_sm()
                                    .text_color(rgb(if service.running {
                                        OK_GREEN
                                    } else {
                                        p.text_muted
                                    }))
                                    .child(service.state),
                            )
                            .child(
                                div()
                                    .w(px(70.))
                                    .flex_shrink_0()
                                    .text_right()
                                    .text_xs()
                                    .text_color(rgb(p.text_muted))
                                    .child(if service.pid == 0 {
                                        "—".to_string()
                                    } else {
                                        service.pid.to_string()
                                    }),
                            )
                    })),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Settings page
    // -----------------------------------------------------------------------

    fn render_settings_page(&self) -> AnyElement {
        let caps = self.policy.caps;
        let translucency = self.policy.is_translucent();

        let appearance_rows = vec![
            (
                win_locale::tr("窗口外观"),
                if translucency {
                    win_locale::tr("半透明").to_string()
                } else {
                    win_locale::tr("纯色").to_string()
                },
            ),
            (
                win_locale::tr("高对比度"),
                if caps.high_contrast {
                    win_locale::tr("已开启").to_string()
                } else {
                    win_locale::tr("已关闭").to_string()
                },
            ),
        ];
        let behavior_rows = vec![
            (
                win_locale::tr("结束任务确认"),
                win_locale::tr("开启（支持整组应用）").to_string(),
            ),
            (
                win_locale::tr("默认排序"),
                win_locale::tr("内存占用从高到低").to_string(),
            ),
            (
                win_locale::tr("进程分组"),
                win_locale::tr("按应用合并进程").to_string(),
            ),
            (
                win_locale::tr("应用历史记录"),
                win_locale::tr("保存在本机").to_string(),
            ),
            (
                win_locale::tr("全局热键"),
                win_locale::tr("Ctrl+Shift+Esc 打开任务管理器").to_string(),
            ),
        ];
        let about_rows = vec![(
            win_locale::tr("版本"),
            env!("CARGO_PKG_VERSION").to_string(),
        )];

        v_flex()
            .id("settings-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .gap_3()
            .items_start()
            .child(self.settings_card(win_locale::tr("外观"), appearance_rows))
            .child(self.settings_card(win_locale::tr("行为"), behavior_rows))
            .child(self.settings_card(win_locale::tr("关于"), about_rows))
            .into_any_element()
    }

    fn settings_card(&self, title: &'static str, rows: Vec<(&'static str, String)>) -> AnyElement {
        let p = self.palette;
        v_flex()
            .w_full()
            .p_4()
            .gap_1()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .child(div().text_sm().font_semibold().pb_1().child(title))
            .children(rows.into_iter().map(|(label, value)| {
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_4()
                    .py_1()
                    .child(
                        div()
                            .w(px(190.))
                            .flex_shrink_0()
                            .text_sm()
                            .text_color(rgb(p.text_muted))
                            .child(label),
                    )
                    .child(div().flex_1().min_w_0().text_sm().child(value))
            }))
            .into_any_element()
    }

    fn confirm_delete_history(&mut self, cx: &mut Context<Self>) {
        self.delete_history_confirm = false;
        self.app_history.delete_history();
        let entries = self.app_history.entries();
        self.history.update(cx, |table, cx| {
            table.delegate_mut().set_entries(entries);
            table.delegate_mut().set_show_all(self.show_all_history);
            table.refresh(cx);
            cx.notify();
        });
        self.action_message = Some(ActionMessage {
            text: win_locale::tr("已删除应用使用历史记录，资源使用率将重新开始累计").into(),
            is_error: false,
        });
        self.schedule_message_auto_clear(cx);
        cx.notify();
    }

    fn render_app_history_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let (visible, total) = {
            let delegate = self.history.read(cx).delegate();
            (delegate.rows.len(), delegate.total_count)
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().text_sm().font_semibold().child(win_locale::tr("应用历史记录")))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr_format!(
                                "资源使用率历史自 {} 起累计 · 显示 {} / {} 个应用 · 点击列头任意位置排序",
                                self.app_history.since_date(),
                                visible,
                                total
                            )),
                    )
                    .child(
                        Button::new("history-show-all")
                            .compact()
                            .ghost()
                            .label(if self.show_all_history {
                                win_locale::tr("☑ 显示所有进程历史")
                            } else {
                                win_locale::tr("☐ 显示所有进程历史")
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_all_history = !this.show_all_history;
                                let show_all = this.show_all_history;
                                this.history.update(cx, |table, cx| {
                                    table.delegate_mut().set_show_all(show_all);
                                    table.refresh(cx);
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("history-delete")
                            .compact()
                            .ghost()
                            .label(win_locale::tr("删除使用历史"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.delete_history_confirm = true;
                                this.action_message = None;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.delete_history_confirm, |d| {
                d.child(self.render_history_delete_bar(cx))
            })
            .when(self.action_message.is_some(), |d| {
                d.child(self.render_message_bar())
            })
            .child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_1p5()
                    .gap_2()
                    .items_center()
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().text_xs().text_color(rgb(p.text_muted)).child("ℹ"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(p.text_muted))
                            .child(
                                win_locale::tr("CPU 时间与磁盘读写统计来自任务管理器的本地记录；网络使用率需要管理员权限，当前显示 —。"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.history).stripe(true)),
            )
            .into_any_element()
    }

    fn render_history_delete_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let bar_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x3a3222),
            SurfaceMode::Translucent => themed_rgba(0xe0b15c24),
        };
        h_flex()
            .w_full()
            .px_4()
            .py_2()
            .gap_3()
            .items_center()
            .bg(bar_bg)
            .border_b_1()
            .border_color(p.border)
            .child(div().text_sm().text_color(rgb(p.warning)).child("⚠"))
            .child(div().flex_1().min_w_0().text_sm().child(win_locale::tr(
                "要删除所有应用使用历史记录吗？累计的 CPU 时间与磁盘 I/O 将清零，此操作无法撤销。",
            )))
            .child(
                Button::new("cancel-delete-history")
                    .compact()
                    .ghost()
                    .label(win_locale::tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.delete_history_confirm = false;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("confirm-delete-history")
                    .compact()
                    .danger()
                    .label(win_locale::tr("删除"))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_delete_history(cx))),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Shared table chrome
    // -----------------------------------------------------------------------

    fn render_table_toolbar(
        &self,
        button_id: &'static str,
        title: &'static str,
        hint: String,
        has_selection: bool,
        allow_new_task: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette;
        let enable_network_prompt = allow_new_task && !self.network_available;
        let selected = if allow_new_task {
            self.selected_proc(cx)
        } else {
            None
        };
        let eff_label = match &selected {
            Some(row) if row.efficiency => win_locale::tr("关闭效率模式"),
            _ => win_locale::tr("效率模式"),
        };
        let eff_disabled = selected.is_none();
        let eff_target = selected.map(|row| (row.pids, !row.efficiency));
        h_flex()
            .w_full()
            .px_4()
            .py_2()
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .child(div().text_sm().font_semibold().child(title))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(hint),
            )
            .when(allow_new_task, |d| {
                d.child(
                    Button::new("new-task-toggle")
                        .compact()
                        .ghost()
                        .label(win_locale::tr("运行新任务"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.new_task_open = !this.new_task_open;
                            this.action_message = None;
                            if this.new_task_open {
                                this.new_task
                                    .update(cx, |input, cx| input.focus(window, cx));
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("efficiency-toggle")
                        .compact()
                        .ghost()
                        .label(eff_label)
                        .disabled(eff_disabled)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some((pids, enable)) = eff_target.clone() {
                                this.toggle_efficiency_for(pids, enable, cx);
                            }
                        })),
                )
            })
            .when(enable_network_prompt, |d| {
                d.child(
                    Button::new("elevate-network")
                        .compact()
                        .ghost()
                        .label(win_locale::tr("管理员身份启用网络列"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let result = std::env::current_exe()
                                .map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
                                .and_then(|path| {
                                    let is_multi = path
                                        .file_name()
                                        .and_then(|name| name.to_str())
                                        .is_some_and(|name| {
                                            name.eq_ignore_ascii_case(win_sysinfo::WIN_SHELL_EXE)
                                        });
                                    let args = if is_multi {
                                        "taskmgr --page processes"
                                    } else {
                                        "--page processes"
                                    };
                                    open_path_as_admin_with_args(&path, args)
                                });
                            this.action_message = Some(match result {
                                Ok(()) => ActionMessage {
                                    text: win_locale::tr(
                                        "已请求管理员权限，授权后将重新打开任务管理器",
                                    )
                                    .into(),
                                    is_error: false,
                                },
                                Err(code) => ActionMessage {
                                    text: win_locale::tr_format!("无法请求管理员权限：错误 {code}")
                                        .into(),
                                    is_error: true,
                                },
                            });
                            this.schedule_message_auto_clear(cx);
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new(button_id)
                    .compact()
                    .label(win_locale::tr("结束任务"))
                    .disabled(!has_selection)
                    .on_click(cx.listener(|this, _, _, cx| this.request_kill_selected(cx))),
            )
    }

    fn render_new_task_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let bar_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x262b2e),
            SurfaceMode::Translucent => themed_rgba(0x60cdff14),
        };
        h_flex()
            .w_full()
            .px_4()
            .py_2()
            .gap_3()
            .items_center()
            .bg(bar_bg)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(p.accent))
                    .child(win_locale::tr("新建任务")),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.new_task)
                        .small()
                        .cleanable(true)
                        .aria_label(win_locale::tr("输入要运行的任务")),
                ),
            )
            .child(
                Button::new("new-task-cancel")
                    .compact()
                    .ghost()
                    .label(win_locale::tr("取消"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_task_open = false;
                        this.new_task
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        cx.notify();
                    })),
            )
            .child(
                Button::new("new-task-run")
                    .compact()
                    .primary()
                    .label(win_locale::tr("运行"))
                    .on_click(cx.listener(|this, _, window, cx| this.submit_new_task(window, cx))),
            )
            .into_any_element()
    }

    fn render_confirm_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let Some(pending) = self.pending_kill.as_ref() else {
            return div().into_any_element();
        };
        let bar_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x3a3222),
            SurfaceMode::Translucent => themed_rgba(0xe0b15c24),
        };
        h_flex()
            .w_full()
            .px_4()
            .py_2()
            .gap_3()
            .items_center()
            .bg(bar_bg)
            .border_b_1()
            .border_color(p.border)
            .child(div().text_sm().text_color(rgb(p.warning)).child("⚠"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .child(if pending.pids.len() > 1 {
                        win_locale::tr_format!(
                            "要结束 “{}” 的全部 {} 个进程吗？未保存的数据可能会丢失。",
                            pending.name,
                            pending.pids.len()
                        )
                    } else {
                        win_locale::tr_format!(
                            "要结束 “{}” (PID {}) 吗？未保存的数据可能会丢失。",
                            pending.name,
                            pending.pids.first().copied().unwrap_or(0)
                        )
                    }),
            )
            .child(
                Button::new("cancel-kill")
                    .compact()
                    .ghost()
                    .label(win_locale::tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pending_kill = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("confirm-kill")
                    .compact()
                    .danger()
                    .label(win_locale::tr("结束进程"))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm_kill(cx))),
            )
            .into_any_element()
    }

    fn render_message_bar(&self) -> AnyElement {
        let p = self.palette;
        let Some(message) = self.action_message.as_ref() else {
            return div().into_any_element();
        };
        let color = if message.is_error {
            p.warning
        } else {
            OK_GREEN
        };
        h_flex()
            .w_full()
            .px_4()
            .py_2()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(color))
                    .child(message.text.clone()),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

pub fn run() {
    let startup_args: Vec<String> = win_sysinfo::app_args();
    if startup_args
        .iter()
        .skip(1)
        .any(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "{}",
            win_locale::tr_format!("win-shell.exe taskmgr — 任务管理器")
        );
        println!(
            "{}",
            win_locale::tr_format!(
                "用法: win-shell.exe taskmgr [--page processes|performance|app-history|startup|users|details|services|settings] [--new-task <命令>]"
            )
        );
        return;
    }
    // Single-instance Task Manager: a second launch (e.g. Ctrl+Shift+Esc via
    // IFEO or the Start menu) restores and focuses the existing window instead
    // of opening another copy.
    let _singleton = match win_sysinfo::hotkey::try_singleton() {
        Some(guard) => guard,
        None => {
            win_sysinfo::hotkey::focus_existing_instance();
            return;
        }
    };
    // Background WH_KEYBOARD_LL host for Ctrl+Shift+Esc and the internal
    // restore/foreground trigger. Runs for the lifetime of the process.
    let _hotkey_thread = win_sysinfo::hotkey::start_taskmgr_hotkey_host();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);

            // Decide between Mica translucency and solid fallback before painting anything;
            // the chosen mode also drives the Fluent tokens installed into GPUI's theme.
            let theme = ShellTheme::detect();
            let policy = theme.policy;
            let palette = theme.palette;
            winui_core::apply_theme_with(cx, &theme);

            // Optional `--page <name>` for development / screenshots (default: Processes).
            let args: Vec<String> = win_sysinfo::app_args();
            let initial_page = args
                .iter()
                .position(|arg| arg == "--page")
                .and_then(|index| args.get(index + 1))
                .and_then(|value| Page::from_arg(value))
                .unwrap_or(Page::Processes);
            // Optional `--new-task <command>` pre-fills and opens the Run-new-task bar.
            let initial_new_task = args
                .iter()
                .position(|arg| arg == "--new-task")
                .and_then(|index| args.get(index + 1))
                .cloned();

            let (win_left, win_top, win_w, win_h) =
                win_sysinfo::shell_windows::centered_window_bounds_logical(1220.0, 780.0);
            let bounds = Bounds {
                origin: point(px(win_left), px(win_top)),
                size: size(px(win_w), px(win_h)),
            };
            let window_background = policy.window_background();
            let dark_titlebar = theme.variant != winui_core::ThemeVariant::Light;
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some(win_locale::t("任务管理器", "Task Manager").into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    winui_core::apply_native_titlebar_theme(dark_titlebar);
                    cx.new(|cx| {
                        TaskManagerApp::new(
                            window,
                            cx,
                            policy,
                            palette,
                            initial_page,
                            initial_new_task,
                        )
                    })
                },
            )
            .detach_and_log_err(cx);
        });
}

#[cfg(test)]
mod tests {
    use super::TaskManagerApp;

    #[test]
    fn startup_toggle_label_follows_current_enabled_state() {
        assert_eq!(TaskManagerApp::startup_toggle_label(true), "禁用");
        assert_eq!(TaskManagerApp::startup_toggle_label(false), "启用");
    }
}
