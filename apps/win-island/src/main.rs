//! WinShell Island — a top-center dynamic island for Windows.
//!
//! The window is a small borderless popup. Hovering the collapsed clock capsule
//! expands it into a tabbed card; leaving auto-collapses unless the user pinned
//! it. All state lives in one local JSON file and all tabs work offline.

#[path = "platform.rs"]
mod platform;

use crate::{
    ClipItem, IslandData, LocalNow, Reminder, SearchEntry, SearchEntry as Entry, add_shelf_paths,
    build_search_index, data_dir, export_shelf_item, format_date_zh, load_data, log_line,
    now_local, parse_reminder, push_clipboard, push_recent, save_data, search_entries, stamp_parts,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use win_sysinfo::calendar;

const C_BG: u32 = 0x11141b;
const C_BG_SOFT: u32 = 0x1a1f2b;
const C_BG_HOVER: u32 = 0x252c3b;
const C_BORDER: u32 = 0x2d3445;
const C_TEXT: u32 = 0xf2f5fa;
const C_MUTED: u32 = 0x93a0b5;
const C_ACCENT: u32 = 0x62b0ff;
const C_ACCENT_BG: u32 = 0x1d3a5c;
const C_WARN: u32 = 0xffcf66;
const C_DANGER: u32 = 0xff7b72;

/// Generation counter so a delayed geometry worker for an older open/collapsed
/// state cannot overwrite the latest requested bounds.
static GEOMETRY_GEN: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Music,
    Search,
    Calendar,
    Notes,
    Shelf,
    Controls,
    Tasks,
    Tools,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Tab::Music => win_locale::t("音乐", "Music"),
            Tab::Search => win_locale::t("搜索", "Search"),
            Tab::Calendar => win_locale::t("日历", "Calendar"),
            Tab::Notes => win_locale::t("便签", "Notes"),
            Tab::Shelf => win_locale::t("暂存架", "Shelf"),
            Tab::Controls => win_locale::t("控制", "Controls"),
            Tab::Tasks => win_locale::t("任务", "Tasks"),
            Tab::Tools => win_locale::t("工具", "Tools"),
        }
    }
    fn id(self) -> &'static str {
        match self {
            Tab::Music => "tab-music",
            Tab::Search => "tab-search",
            Tab::Calendar => "tab-calendar",
            Tab::Notes => "tab-notes",
            Tab::Shelf => "tab-shelf",
            Tab::Controls => "tab-controls",
            Tab::Tasks => "tab-tasks",
            Tab::Tools => "tab-tools",
        }
    }
    fn from_name(name: &str) -> Option<Tab> {
        match name.to_ascii_lowercase().as_str() {
            "music" | "音乐" => Some(Tab::Music),
            "search" | "搜索" => Some(Tab::Search),
            "calendar" | "日历" => Some(Tab::Calendar),
            "notes" | "便签" => Some(Tab::Notes),
            "shelf" | "暂存架" => Some(Tab::Shelf),
            "controls" | "控制" => Some(Tab::Controls),
            "tasks" | "任务" => Some(Tab::Tasks),
            "tools" | "工具" => Some(Tab::Tools),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct TaskRow {
    pid: u32,
    name: String,
    cpu: f32,
    mem_mb: u64,
}

struct IslandApp {
    data_dir: PathBuf,
    data: IslandData,
    now: LocalNow,
    cal_year: i32,
    cal_month: u32,
    open: bool,
    pinned: bool,
    hovered: bool,
    hover_seq: u64,
    outside_ticks: u32,
    hidden_fullscreen: bool,
    tab: Tab,
    index: Vec<SearchEntry>,
    query: String,
    results: Vec<SearchEntry>,
    search_input: Entity<InputState>,
    reminder_input: Entity<InputState>,
    note_input: Entity<InputState>,
    pending_clear_reminder: bool,
    pending_clear_note: bool,
    music: platform::MusicSnapshot,
    volume: Option<u8>,
    muted: bool,
    brightness: Option<u8>,
    wifi: Option<bool>,
    bt: Option<bool>,
    sampler: win_sysinfo::Sampler,
    tasks: Vec<TaskRow>,
    cpu_percent: f32,
    mem_percent: u32,
    status: String,
    alert_text: String,
    alert_until_stamp: i64,
    last_clipboard: String,
    last_clipboard_seq: Option<u32>,
    tick_count: u32,
    _subs: Vec<Subscription>,
}

/// Finds this process's island window regardless of its current size, so the
/// collapsed 320×48 capsule can still be measured and recentred when expanded.
fn own_hwnd() -> isize {
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId,
    };
    use windows::core::BOOL;
    static PID: AtomicU32 = AtomicU32::new(0);
    static FOUND: AtomicIsize = AtomicIsize::new(0);
    PID.store(std::process::id(), Ordering::SeqCst);
    FOUND.store(0, Ordering::SeqCst);
    unsafe extern "system" fn cb(hwnd: HWND, _: LPARAM) -> BOOL {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid != PID.load(Ordering::SeqCst) {
            return BOOL(1);
        }
        let mut buf = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == "Zed::Window" {
            FOUND.store(hwnd.0 as isize, Ordering::SeqCst);
            return BOOL(0);
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(0));
    }
    FOUND.load(Ordering::SeqCst)
}

fn pointer_inside_window(hwnd: isize) -> bool {
    if let Some(path) = std::env::var_os("WIN_SHELL_ISLAND_CURSOR_FILE")
        && let Ok(text) = std::fs::read_to_string(path)
    {
        return text.trim().eq_ignore_ascii_case("inside");
    }
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let mut rect = RECT::default();
        if GetWindowRect(HWND(hwnd as *mut _), &mut rect).is_err() {
            return false;
        }
        pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom
    }
}

fn logical_scale(hwnd: isize) -> f32 {
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let dpi = if hwnd != 0 {
        unsafe { GetDpiForWindow(windows::Win32::Foundation::HWND(hwnd as *mut _)) }
    } else {
        96
    };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

fn primary_screen_logical() -> (f32, f32, f32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(640);
    let h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(480);
    let scale = logical_scale(0);
    (w as f32 / scale, h as f32 / scale, scale)
}

impl IslandApp {
    fn new(window: &mut Window, cx: &mut Context<Self>, initial_tab: Option<Tab>) -> Self {
        let dir = data_dir();
        let data = load_data(&dir);
        let now = now_local();
        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(win_locale::t(
                "搜索应用、设置，或输入文件/文件夹路径…",
                "Search apps and settings, or enter a file/folder path…",
            ))
        });
        let reminder_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(win_locale::t(
                "例如：明天 9:30 开会 / 茶 5分钟后 / 周五 18点 健身",
                "e.g. Meeting tomorrow 9:30 / tea in 5 minutes / gym Friday 18:00",
            ))
        });
        let note_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(win_locale::t(
                "写点便签，自动保存到本地…",
                "Write a note; saved locally automatically…",
            ))
        });
        let notes = data.notes.clone();
        note_input.update(cx, |input, cx| input.set_value(notes, window, cx));
        let _ = window;

        let search_sub = cx.subscribe(
            &search_input,
            |this: &mut Self, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.query = input.read(cx).value().to_string();
                    this.update_results();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.launch_top_result(cx);
                }
                _ => {}
            },
        );
        let reminder_sub = cx.subscribe(
            &reminder_input,
            |this: &mut Self, input, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let raw = input.read(cx).value().to_string();
                    this.add_reminder(&raw);
                }
            },
        );
        let note_sub = cx.subscribe(
            &note_input,
            |this: &mut Self, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    let value = input.read(cx).value().to_string();
                    if this.data.notes != value {
                        this.data.notes = value;
                        this.save();
                        cx.notify();
                    }
                }
            },
        );

        let index = build_search_index();
        let (cal_year, cal_month) = (now.year, now.month);
        let mut app = Self {
            data_dir: dir,
            data,
            now,
            cal_year,
            cal_month,
            open: false,
            pinned: false,
            hovered: false,
            hover_seq: 0,
            outside_ticks: 0,
            hidden_fullscreen: false,
            tab: Tab::Music,
            index,
            query: String::new(),
            results: Vec::new(),
            search_input,
            reminder_input,
            note_input,
            pending_clear_reminder: false,
            pending_clear_note: false,
            music: platform::MusicSnapshot::default(),
            volume: None,
            muted: false,
            brightness: None,
            wifi: None,
            bt: None,
            sampler: win_sysinfo::Sampler::without_process_gpu(),
            tasks: Vec::new(),
            cpu_percent: 0.0,
            mem_percent: 0,
            status: String::new(),
            alert_text: String::new(),
            alert_until_stamp: 0,
            last_clipboard: String::new(),
            last_clipboard_seq: None,
            tick_count: 0,
            _subs: vec![search_sub, reminder_sub, note_sub],
        };
        app.last_clipboard_seq = Some(platform::clipboard_sequence_number());
        app.last_clipboard = platform::read_clipboard_text().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        if let Some(tab) = initial_tab {
            app.tab = tab;
            app.open = true;
            app.pinned = true;
            app.refresh_tab_data();
            app.apply_geometry();
        }
        log_line(&format!(
            "boot open={} tab={} index={} data_dir={}",
            app.open,
            app.tab.label(),
            app.index.len(),
            app.data_dir.display()
        ));
        app
    }

    fn save(&self) {
        if let Err(err) = save_data(&self.data_dir, &self.data) {
            log_line(&format!("save_error {err}"));
        }
    }

    /// Resizes and re-centres the native window from a short background thread.
    /// Doing SetWindowPos on the UI thread while GPUI is inside an update makes
    /// its synchronous WM_SIZE handler re-enter the app and drop the resize;
    /// the worker posts it while the UI thread is idle in its message loop.
    fn apply_geometry(&self) {
        let hwnd = own_hwnd();
        if hwnd == 0 {
            return;
        }
        let scale = logical_scale(hwnd);
        let logical_w = if self.open { 760.0 } else { 320.0 };
        let logical_h = if self.open { 560.0 } else { 48.0 };
        // GPUI's borderless popup adds 6×3 DIPs of non-client frame around the
        // content; include it so the logical viewport is exactly 760×560.
        let phys_w = ((logical_w + 6.0) * scale).round() as i32;
        let phys_h = ((logical_h + 3.0) * scale).round() as i32;
        let m = win_sysinfo::shell_windows::window_monitor_rect(hwnd);
        let (left, top) = if m.right > m.left && m.bottom > m.top {
            (
                m.left + (m.right - m.left - phys_w) / 2,
                m.top + (6.0 * scale).round() as i32,
            )
        } else {
            let (sw, _, _) = primary_screen_logical();
            (
                ((sw - logical_w) / 2.0 * scale).round() as i32,
                (6.0 * scale).round() as i32,
            )
        };
        let open = self.open;
        let generation = GEOMETRY_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::spawn(move || {
            // GPUI may apply its own initial native bounds shortly after the
            // window is shown. On multi-monitor/remote sessions that late
            // resize can land after our first SetWindowPos and leave the
            // window at the desktop default size. Keep re-asserting the target
            // rect briefly until it stays in place, and abandon this worker if
            // a newer expand/collapse request superseded it.
            std::thread::sleep(Duration::from_millis(20));
            let deadline = Instant::now() + Duration::from_millis(800);
            let mut applied = 0usize;
            loop {
                if GEOMETRY_GEN.load(Ordering::SeqCst) != generation {
                    return;
                }
                let current = win_sysinfo::shell_windows::own_window_rect(hwnd);
                let matches = current
                    .map(|r| {
                        r.left == left
                            && r.top == top
                            && r.right - r.left == phys_w
                            && r.bottom - r.top == phys_h
                    })
                    .unwrap_or(false);
                if !matches {
                    let _ = win_sysinfo::shell_windows::set_own_window_outer_rect(
                        hwnd, left, top, phys_w, phys_h,
                    );
                    applied += 1;
                }
                if Instant::now() >= deadline {
                    let (w, h) = current
                        .map(|r| (r.right - r.left, r.bottom - r.top))
                        .unwrap_or((0, 0));
                    log_line(&format!(
                        "geometry open={open} pos={left},{top} size={phys_w}x{phys_h} applied={applied} final={w}x{h}"
                    ));
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }

    fn expand(&mut self, cx: &mut Context<Self>) {
        if self.hidden_fullscreen || self.open {
            return;
        }
        self.open = true;
        self.apply_geometry();
        self.refresh_tab_data();
        cx.notify();
    }

    fn collapse(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.pinned = false;
        self.apply_geometry();
        cx.notify();
    }

    fn set_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.hovered == hovered {
            return;
        }
        self.hovered = hovered;
        self.hover_seq = self.hover_seq.wrapping_add(1);
        if hovered {
            if !self.open {
                self.expand(cx);
            }
        } else if self.open && !self.pinned {
            let seq = self.hover_seq;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.hover_seq == seq && !this.hovered && !this.pinned && this.open {
                        this.collapse(cx);
                    }
                });
            })
            .detach();
        }
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.pinned = true;
        if !self.open {
            self.open = true;
            self.apply_geometry();
        }
        self.refresh_tab_data();
        cx.notify();
    }

    fn refresh_tab_data(&mut self) {
        match self.tab {
            Tab::Music => self.refresh_music(),
            Tab::Controls => self.refresh_quick(),
            Tab::Tasks => self.refresh_tasks(),
            Tab::Search => self.update_results(),
            _ => {}
        }
    }

    fn refresh_music(&mut self) {
        self.music = platform::music_snapshot();
    }

    fn refresh_quick(&mut self) {
        if let Some(audio) = win_sysinfo::audio::default_render_state() {
            self.volume = Some(audio.volume_percent);
            self.muted = audio.muted;
        } else {
            self.volume = None;
        }
        self.brightness = win_sysinfo::brightness::default_brightness_state().map(|b| b.percent);
        if let Ok(radios) = win_sysinfo::radio::radios() {
            self.wifi = radios
                .iter()
                .find(|r| r.kind == win_sysinfo::radio::RadioKindId::Wifi)
                .map(|r| r.on);
            self.bt = radios
                .iter()
                .find(|r| r.kind == win_sysinfo::radio::RadioKindId::Bluetooth)
                .map(|r| r.on);
        }
    }

    fn refresh_tasks(&mut self) {
        let snap = self.sampler.sample();
        self.cpu_percent = snap.cpu_percent;
        self.mem_percent = snap.memory.load_percent;
        let mut processes = snap.processes;
        processes.sort_by(|a, b| {
            b.cpu_percent
                .partial_cmp(&a.cpu_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
        });
        processes.truncate(8);
        self.tasks = processes
            .into_iter()
            .map(|p| TaskRow {
                pid: p.pid,
                name: p.name,
                cpu: p.cpu_percent,
                mem_mb: p.working_set_bytes / (1024 * 1024),
            })
            .collect();
    }

    fn update_results(&mut self) {
        self.results = search_entries(&self.index, &self.query, 8)
            .into_iter()
            .cloned()
            .collect();
    }

    fn launch_entry(&mut self, entry: SearchEntry) {
        match crate::launch_search_entry(&entry) {
            Ok(()) => {
                push_recent(&mut self.data, &entry.title, &entry.target);
                self.save();
                self.status = win_locale::tr_format!("已打开：{}", entry.title);
                log_line(&format!(
                    "search_launch title=\"{}\" target=\"{}\"",
                    entry.title, entry.target
                ));
            }
            Err(err) => {
                self.status = err.clone();
                log_line(&format!("search_launch_error {err}"));
            }
        }
    }

    fn launch_top_result(&mut self, cx: &mut Context<Self>) {
        let query = self.query.trim().to_string();
        if query.is_empty() {
            return;
        }
        let path = Path::new(&query);
        if path.exists() {
            let title = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&query)
                .to_string();
            let entry = Entry {
                title: title.clone(),
                target: query.clone(),
                group: win_locale::tr("路径").into(),
            };
            self.launch_entry(entry);
            cx.notify();
            return;
        }
        if let Some(first) = self.results.first().cloned() {
            self.launch_entry(first);
        } else if query.contains('.') && !query.contains(' ') && !query.contains('\\') {
            let url = format!("https://www.bing.com/search?q={}", query.replace(' ', "+"));
            let entry = Entry {
                title: win_locale::tr_format!("搜索网页：{query}"),
                target: url,
                group: win_locale::tr("网页").into(),
            };
            self.launch_entry(entry);
        } else {
            self.status = win_locale::tr("没有匹配结果，按完整路径可直接打开").into();
        }
        cx.notify();
    }

    fn add_reminder(&mut self, raw: &str) {
        let Some(parsed) = parse_reminder(raw, self.now) else {
            self.status = win_locale::tr("没听懂时间：试试“明天 9:30 开会”或“5分钟后 喝水”").into();
            log_line(&format!("reminder_reject raw=\"{raw}\""));
            return;
        };
        let id = self.data.reminders.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let (_, _, _, h, m) = stamp_parts(parsed.due);
        self.status = win_locale::tr_format!("已添加提醒：{} {}:{:02}", parsed.text, h, m);
        log_line(&format!(
            "reminder_add id={id} text=\"{}\" due={}",
            parsed.text, parsed.due
        ));
        self.data.reminders.push(Reminder {
            id,
            text: parsed.text,
            due: parsed.due,
            done: false,
            fired: false,
        });
        self.save();
        self.pending_clear_reminder = true;
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.tick_count = self.tick_count.wrapping_add(1);
        let mut changed = false;
        let new_now = now_local();
        if new_now.second != self.now.second {
            self.now = new_now;
            changed = true;
        }

        let hwnd = own_hwnd();
        // GPUI's Windows backend does not emit MouseExited, so `on_hover(false)`
        // never fires when the pointer leaves the window. Poll the real cursor
        // while open to auto-collapse; an optional cursor file gives hidden
        // desktop probes deterministic inside/outside control.
        if self.open && !self.pinned && hwnd != 0 && self.tick_count.is_multiple_of(2) {
            if pointer_inside_window(hwnd) {
                self.outside_ticks = 0;
            } else if self.hovered {
                self.outside_ticks += 1;
                if self.outside_ticks >= 3 {
                    self.outside_ticks = 0;
                    self.hovered = false;
                    self.collapse(cx);
                    changed = true;
                }
            }
        }
        if hwnd != 0 && self.tick_count.is_multiple_of(4) && self.data.hide_fullscreen {
            let fullscreen =
                if let Some(path) = std::env::var_os("WIN_SHELL_ISLAND_FULLSCREEN_HWND_FILE") {
                    std::fs::read_to_string(path)
                        .ok()
                        .and_then(|raw| raw.trim().parse::<isize>().ok())
                        .and_then(win_sysinfo::shell_windows::fullscreen_window_info)
                        .is_some()
                } else {
                    win_sysinfo::shell_windows::foreground_fullscreen_window().is_some()
                };
            if fullscreen && !self.hidden_fullscreen {
                self.hidden_fullscreen = true;
                let _ = win_sysinfo::shell_windows::set_own_window_visible(hwnd, false);
                log_line("fullscreen hidden");
            } else if !fullscreen && self.hidden_fullscreen {
                self.hidden_fullscreen = false;
                let _ = win_sysinfo::shell_windows::show_own_window_no_activate_topmost(hwnd);
                log_line("fullscreen restored");
            }
        }

        if platform::SEARCH_HOTKEY.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.select_tab(Tab::Search, cx);
            log_line("hotkey search");
            changed = true;
        }
        if platform::SHOT_HOTKEY.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.take_screenshot();
            log_line("hotkey screenshot");
            changed = true;
        }

        if self.open && self.tick_count.is_multiple_of(4) {
            match self.tab {
                Tab::Music => {
                    self.refresh_music();
                    changed = true;
                }
                Tab::Tasks => {
                    self.refresh_tasks();
                    changed = true;
                }
                _ => {}
            }
        }

        if self.data.clipboard_enabled && self.tick_count.is_multiple_of(3) {
            // GetClipboardSequenceNumber is a lock-free counter; only inspect
            // clipboard contents when the sequence actually changed. This
            // avoids opening the clipboard every 750 ms while another app or a
            // remote-desktop clipboard sync owns it.
            let seq = platform::clipboard_sequence_number();
            if self.last_clipboard_seq != Some(seq) {
                if !platform::clipboard_has_text() {
                    // Image/file/non-text clipboard: consume the sequence
                    // without opening the clipboard.
                    self.last_clipboard_seq = Some(seq);
                } else if let Some(text) = platform::read_clipboard_text() {
                    // Only consume the sequence after a successful read; if
                    // another process temporarily holds the clipboard, retry
                    // on the next tick instead of losing the change.
                    self.last_clipboard_seq = Some(seq);
                    if text != self.last_clipboard {
                        self.last_clipboard = text.clone();
                        if push_clipboard(&mut self.data, &text) {
                            self.save();
                            log_line(&format!("clipboard_push len={}", text.chars().count()));
                            changed = true;
                        }
                    }
                }
            }
        }

        if self.tick_count.is_multiple_of(2) {
            let stamp = self.now.stamp();
            let mut fired = Vec::new();
            for reminder in &mut self.data.reminders {
                if !reminder.done && !reminder.fired && reminder.due <= stamp {
                    reminder.fired = true;
                    fired.push(reminder.text.clone());
                }
            }
            if let Some(text) = fired.last() {
                self.alert_text = win_locale::tr_format!("提醒：{text}");
                self.alert_until_stamp = stamp + 20;
                self.status = self.alert_text.clone();
                log_line(&format!("reminder_fire text=\"{text}\""));
                self.save();
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn take_screenshot(&mut self) {
        match platform::capture_screen(&self.data_dir) {
            Ok(path) => {
                self.status = win_locale::tr_format!("截图已保存：{}", path.display());
                log_line(&format!("screenshot ok path=\"{}\"", path.display()));
            }
            Err(err) => {
                self.status = win_locale::tr_format!("截图失败：{err}");
                log_line(&format!("screenshot error {err}"));
            }
        }
    }

    fn music_control(&mut self, action: &str, cx: &mut Context<Self>) {
        let result = match action {
            "toggle" => platform::music_toggle(),
            "next" => platform::music_next(),
            "prev" => platform::music_previous(),
            _ => Ok(()),
        };
        match result {
            Ok(()) => log_line(&format!("music control={action} ok")),
            Err(err) => {
                self.status = win_locale::tr_format!("媒体控制失败：{err}");
                log_line(&format!("music control={action} error=\"{err}\""));
            }
        }
        self.refresh_music();
        cx.notify();
    }

    fn adjust_volume(&mut self, delta: i32) {
        let current = self.volume.unwrap_or(50) as i32;
        let next = (current + delta).clamp(0, 100) as u8;
        match win_sysinfo::audio::set_default_render_volume(next) {
            Ok(state) => {
                self.volume = Some(state.volume_percent);
                self.muted = state.muted;
                self.status = win_locale::tr_format!("音量 {}%", state.volume_percent);
                log_line(&format!("volume value={}", state.volume_percent));
            }
            Err(err) => self.status = win_locale::tr_format!("音量失败：{err}"),
        }
    }

    fn toggle_mute(&mut self) {
        match win_sysinfo::audio::toggle_default_render_mute() {
            Ok(state) => {
                self.volume = Some(state.volume_percent);
                self.muted = state.muted;
                self.status = if state.muted {
                    win_locale::tr("已静音").into()
                } else {
                    win_locale::tr("已取消静音").into()
                };
                log_line(&format!("mute muted={}", state.muted));
            }
            Err(err) => self.status = win_locale::tr_format!("静音失败：{err}"),
        }
    }

    fn adjust_brightness(&mut self, delta: i32) {
        let current = self.brightness.unwrap_or(50) as i32;
        let next = (current + delta).clamp(0, 100) as u8;
        match win_sysinfo::brightness::set_default_brightness_percent(next) {
            Ok(state) => {
                self.brightness = Some(state.percent);
                self.status = win_locale::tr_format!("亮度 {}%", state.percent);
                log_line(&format!("brightness value={}", state.percent));
            }
            Err(code) => self.status = win_locale::tr_format!("亮度失败 error={code}"),
        }
    }

    fn toggle_radio(&mut self, wifi: bool) {
        let kind = if wifi {
            win_sysinfo::radio::RadioKindId::Wifi
        } else {
            win_sysinfo::radio::RadioKindId::Bluetooth
        };
        let current = if wifi {
            self.wifi.unwrap_or(false)
        } else {
            self.bt.unwrap_or(false)
        };
        match win_sysinfo::radio::set_radio_enabled(kind, !current) {
            Ok(on) => {
                if wifi {
                    self.wifi = Some(on);
                } else {
                    self.bt = Some(on);
                }
                self.status = win_locale::tr_format!(
                    "{}已{}",
                    if wifi {
                        "Wi-Fi"
                    } else {
                        win_locale::tr("蓝牙")
                    },
                    if on {
                        win_locale::tr("开启")
                    } else {
                        win_locale::tr("关闭")
                    }
                );
                log_line(&format!(
                    "radio kind={} on={on}",
                    if wifi { "wifi" } else { "bt" }
                ));
            }
            Err(err) => self.status = win_locale::tr_format!("无线开关失败：{err}"),
        }
    }

    fn close_reminder(&mut self, id: u64) {
        self.data.reminders.retain(|r| r.id != id);
        self.save();
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.select_tab(tab, cx);
    }

    // ---------- rendering ----------

    fn chip(&self, tab: Tab, cx: &mut Context<Self>) -> AnyElement {
        let active = self.tab == tab;
        div()
            .id(tab.id())
            .px(px(11.))
            .py(px(5.))
            .rounded_full()
            .cursor_pointer()
            .when(active, |d| d.bg(rgb(C_ACCENT_BG)).text_color(rgb(C_ACCENT)))
            .when(!active, |d| {
                d.text_color(rgb(C_MUTED))
                    .hover(|s| s.bg(rgb(C_BG_HOVER)).text_color(rgb(C_TEXT)))
            })
            .text_size(px(13.))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.set_tab(tab, cx);
            }))
            .child(tab.label())
            .into_any_element()
    }

    fn render_collapsed(&self, cx: &mut Context<Self>) -> AnyElement {
        let time_text = format!("{:02}:{:02}", self.now.hour, self.now.minute);
        let alert_active = !self.alert_text.is_empty() && self.now.stamp() < self.alert_until_stamp;
        let right_text = if alert_active {
            self.alert_text.clone()
        } else if self.music.playing && self.music.available {
            format!(
                "♪ {}",
                if self.music.title.is_empty() {
                    win_locale::tr("播放中")
                } else {
                    &self.music.title
                }
            )
        } else {
            format_date_zh(self.now)
        };
        div()
            .id("island-capsule")
            .w(px(312.))
            .h(px(40.))
            .rounded_full()
            .bg(rgb(C_BG))
            .border_1()
            .border_color(rgb(C_BORDER))
            .flex()
            .items_center()
            .justify_between()
            .px(px(16.))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(C_ACCENT)))
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.pinned = true;
                this.expand(cx);
            }))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(C_TEXT))
                    .child(time_text),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(if alert_active { C_WARN } else { C_MUTED }))
                    .child(right_text),
            )
            .into_any_element()
    }

    fn render_open(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut tabs = Vec::new();
        for tab in [
            Tab::Music,
            Tab::Search,
            Tab::Calendar,
            Tab::Notes,
            Tab::Shelf,
            Tab::Controls,
            Tab::Tasks,
            Tab::Tools,
        ] {
            tabs.push(self.chip(tab, cx));
        }
        let body = match self.tab {
            Tab::Music => self.music_view(cx),
            Tab::Search => self.search_view(cx),
            Tab::Calendar => self.calendar_view(cx),
            Tab::Notes => self.notes_view(cx),
            Tab::Shelf => self.shelf_view(cx),
            Tab::Controls => self.controls_view(cx),
            Tab::Tasks => self.tasks_view(cx),
            Tab::Tools => self.tools_view(cx),
        };
        div()
            .id("island-card")
            .w(px(744.))
            .h(px(536.))
            .rounded(px(22.))
            .bg(rgb(C_BG))
            .border_1()
            .border_color(rgb(C_BORDER))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(44.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .border_b_1()
                    .border_color(rgb(C_BORDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(C_TEXT))
                                    .child("WinShell Island"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgb(C_ACCENT))
                                    .child(format!("{:02}:{:02}", self.now.hour, self.now.minute)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(C_MUTED))
                                    .child(format_date_zh(self.now)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when(!self.status.is_empty(), |d| {
                                d.child(
                                    div()
                                        .max_w(px(320.))
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(rgb(C_MUTED))
                                        .child(self.status.clone()),
                                )
                            })
                            .child(
                                div()
                                    .id("island-pin")
                                    .px(px(9.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(rgb(if self.pinned { C_ACCENT } else { C_MUTED }))
                                    .hover(|s| s.bg(rgb(C_BG_HOVER)))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.pinned = !this.pinned;
                                        if !this.pinned && !this.hovered {
                                            this.collapse(cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child(if self.pinned {
                                        win_locale::t("已固定", "Pinned")
                                    } else {
                                        win_locale::t("固定", "Pin")
                                    }),
                            )
                            .child(
                                div()
                                    .id("island-collapse")
                                    .px(px(9.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .text_size(px(12.))
                                    .text_color(rgb(C_MUTED))
                                    .hover(|s| s.bg(rgb(C_BG_HOVER)))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.collapse(cx);
                                    }))
                                    .child(win_locale::t("收起", "Collapse")),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(14.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(rgb(C_BORDER))
                    .children(tabs),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .text_color(rgb(C_TEXT))
                    .child(body),
            )
            .into_any_element()
    }

    fn music_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let title = if self.music.title.is_empty() {
            win_locale::t("暂无正在播放的媒体", "Nothing playing right now").to_string()
        } else {
            self.music.title.clone()
        };
        let artist = if self.music.available && !self.music.artist.is_empty() {
            self.music.artist.clone()
        } else if self.music.available {
            win_locale::t("未知艺术家", "Unknown artist").to_string()
        } else {
            win_locale::tr("在浏览器、Spotify 或其他播放器中开始播放后会显示在这里").to_string()
        };
        let control = |id: &'static str,
                       label: &'static str,
                       action: &'static str,
                       cx: &mut Context<Self>| {
            let action = action.to_string();
            action_button(
                id.into(),
                label.into(),
                action == "toggle",
                cx,
                move |this, cx| {
                    this.music_control(&action, cx);
                },
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                div()
                    .p(px(18.))
                    .rounded(px(16.))
                    .bg(rgb(C_BG_SOFT))
                    .border_1()
                    .border_color(rgb(C_BORDER))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(div().text_size(px(14.)).text_color(rgb(C_MUTED)).child(artist))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(C_ACCENT))
                            .child(if self.music.available {
                                format!(
                                    "{}  {} / {}",
                                    if self.music.playing { win_locale::tr("正在播放") } else { win_locale::tr("已暂停") },
                                    self.music.position,
                                    self.music.duration
                                )
                            } else {
                                win_locale::tr("Windows 媒体会话不可用或没有活动会话").into()
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(control("music-prev", win_locale::tr("上一首"), "prev", cx))
                    .child(control("music-toggle", if self.music.playing { win_locale::tr("暂停") } else { win_locale::tr("播放") }, "toggle", cx))
                    .child(control("music-next", win_locale::tr("下一首"), "next", cx))
                    .child(action_button("music-refresh".into(), win_locale::tr("刷新").into(), false, cx, |this, cx| {
                        this.refresh_music();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr("使用 Windows 系统媒体传输控件（SMTC），无需额外登录或联网；QQ 音乐、网易云、浏览器等支持系统媒体会话的播放器都可以控制。")),
            )
            .into_any_element()
    }

    fn search_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if !self.query.trim().is_empty() {
            if self.results.is_empty() {
                rows.push(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(C_MUTED))
                        .child(win_locale::tr(
                            "没有匹配的应用；输入完整文件或文件夹路径后按 Enter 可直接打开。",
                        ))
                        .into_any_element(),
                );
            }
            for (idx, entry) in self.results.iter().enumerate() {
                let title = entry.title.clone();
                let group = entry.group.clone();
                rows.push(
                    div()
                        .id(format!("search-row-{idx}"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(C_BG_HOVER)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            if let Some(entry) = this.results.get(idx).cloned() {
                                this.launch_entry(entry);
                                cx.notify();
                            }
                        }))
                        .child(div().text_size(px(14.)).child(title))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(C_MUTED))
                                .child(group),
                        )
                        .into_any_element(),
                );
            }
        } else {
            rows.push(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr("输入关键词搜索开始菜单快捷方式、内置系统入口；没有输入时显示最近打开和剪贴板历史。"))
                    .into_any_element(),
            );
            if !self.data.recent.is_empty() {
                rows.push(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(C_ACCENT))
                        .child(win_locale::t("最近打开", "Recent"))
                        .into_any_element(),
                );
                for (idx, item) in self.data.recent.iter().take(5).enumerate() {
                    let title = item.title.clone();
                    let label = item.title.clone();
                    let target = item.target.clone();
                    rows.push(
                        div()
                            .id(format!("recent-row-{idx}"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(C_BG_HOVER)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                let entry = Entry {
                                    title: title.clone(),
                                    target: target.clone(),
                                    group: win_locale::tr("最近").into(),
                                };
                                this.launch_entry(entry);
                                cx.notify();
                            }))
                            .child(div().text_size(px(13.)).child(label))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(C_MUTED))
                                    .child(win_locale::tr("回车打开")),
                            )
                            .into_any_element(),
                    );
                }
            }
        }

        let clip_items: Vec<ClipItem> = self.data.clipboard.iter().take(6).cloned().collect();
        let mut clip_rows: Vec<AnyElement> = Vec::new();
        for (idx, item) in clip_items.iter().enumerate() {
            let preview: String = item.text.chars().take(56).collect();
            let preview = preview.replace('\n', " ");
            let value = item.text.clone();
            clip_rows.push(
                div()
                    .id(format!("clip-row-{idx}"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(C_BG_HOVER)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        if platform::write_clipboard_text(&value).is_ok() {
                            this.last_clipboard = value.clone();
                            this.last_clipboard_seq = Some(platform::clipboard_sequence_number());
                            this.status = win_locale::tr("已复制到剪贴板").into();
                            log_line("clipboard_click_copy");
                            cx.notify();
                        }
                    }))
                    .child(div().flex_1().truncate().text_size(px(12.)).child(preview))
                    .when(item.pinned, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .text_color(rgb(C_ACCENT))
                                .child(win_locale::tr("已固定")),
                        )
                    })
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .h(px(38.))
                    .rounded(px(10.))
                    .bg(rgb(C_BG_SOFT))
                    .border_1()
                    .border_color(rgb(C_BORDER))
                    .child(
                        Input::new(&self.search_input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full(),
                    ),
            )
            .child(div().flex().flex_col().gap(px(2.)).children(rows))
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.)).text_color(rgb(C_ACCENT)).child(
                                win_locale::tr_format!(
                                    "剪贴板历史（{}）",
                                    self.data.clipboard.len()
                                ),
                            ))
                            .child(
                                div()
                                    .id("clipboard-clear")
                                    .text_size(px(11.))
                                    .text_color(rgb(C_MUTED))
                                    .cursor_pointer()
                                    .hover(|s| s.text_color(rgb(C_DANGER)))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                        this.data.clipboard.retain(|c| c.pinned);
                                        this.save();
                                        cx.notify();
                                    }))
                                    .child(win_locale::t("清空未固定", "Clear unpinned")),
                            ),
                    )
                    .when(self.data.clipboard.is_empty(), |d| {
                        d.child(
                            div().text_size(px(12.)).text_color(rgb(C_MUTED)).child(
                                win_locale::tr("复制文本后会自动记住，点击条目可再次复制。"),
                            ),
                        )
                    })
                    .children(clip_rows),
            )
            .into_any_element()
    }

    fn calendar_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let month = calendar::month(self.cal_year, self.cal_month);
        let mut grid_rows: Vec<AnyElement> = Vec::new();
        grid_rows.push(
            div()
                .grid()
                .grid_cols(7)
                .gap(px(4.))
                .children(
                    [
                        win_locale::tr("日"),
                        win_locale::tr("一"),
                        win_locale::tr("二"),
                        win_locale::tr("三"),
                        win_locale::tr("四"),
                        win_locale::tr("五"),
                        win_locale::tr("六"),
                    ]
                    .into_iter()
                    .map(|d| {
                        div()
                            .text_center()
                            .text_size(px(11.))
                            .text_color(rgb(C_MUTED))
                            .child(d)
                            .into_any_element()
                    }),
                )
                .into_any_element(),
        );
        for week in 0..6 {
            let mut cells = Vec::new();
            for wd in 0..7 {
                let cell = month.cells[week * 7 + wd];
                let is_today = cell == Some(self.now.day)
                    && self.cal_year == self.now.year
                    && self.cal_month == self.now.month;
                let day_stamp_base = format!(
                    "{}-{:02}-{:02}",
                    self.cal_year,
                    self.cal_month,
                    cell.unwrap_or(0)
                );
                let has_reminder = cell.is_some_and(|d| {
                    let day = crate::days_from_civil(self.cal_year, self.cal_month, d);
                    self.data
                        .reminders
                        .iter()
                        .any(|r| !r.done && r.due.div_euclid(86_400) == day)
                });
                let _ = day_stamp_base;
                cells.push(
                    div()
                        .h(px(26.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(2.))
                        .text_size(px(12.))
                        .when(is_today, |d| {
                            d.bg(rgb(C_ACCENT_BG))
                                .text_color(rgb(C_ACCENT))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!is_today, |d| {
                            d.text_color(rgb(if cell.is_some() { C_TEXT } else { 0x3a4254 }))
                        })
                        .child(cell.map(|d| d.to_string()).unwrap_or_default())
                        .when(has_reminder, |d| {
                            d.child(div().w(px(3.)).h(px(3.)).rounded_full().bg(rgb(C_WARN)))
                        })
                        .into_any_element(),
                );
            }
            grid_rows.push(
                div()
                    .grid()
                    .grid_cols(7)
                    .gap(px(4.))
                    .children(cells)
                    .into_any_element(),
            );
        }

        let mut reminder_rows: Vec<AnyElement> = Vec::new();
        if self.data.reminders.is_empty() {
            reminder_rows.push(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr(
                        "还没有提醒。输入“明天 9:30 开会”或“茶 5分钟后”后按 Enter。",
                    ))
                    .into_any_element(),
            );
        }
        for reminder in self.data.reminders.iter().rev().take(4) {
            let (_, _, _, h, m) = stamp_parts(reminder.due);
            let id = reminder.id;
            reminder_rows.push(
                div()
                    .id(format!("reminder-{id}"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(8.))
                    .bg(rgb(C_BG_SOFT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(C_WARN))
                                    .child(format!("{:02}:{:02}", h, m)),
                            )
                            .child(div().text_size(px(13.)).child(reminder.text.clone())),
                    )
                    .child(
                        div()
                            .id(format!("reminder-del-{id}"))
                            .px(px(6.))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(rgb(C_MUTED))
                            .hover(|s| s.text_color(rgb(C_DANGER)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.close_reminder(id);
                                cx.notify();
                            }))
                            .child(win_locale::tr("删除")),
                    )
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_row()
            .gap(px(18.))
            .child(
                div()
                    .w(px(330.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(win_locale::tr_format!(
                                        "{} 年 {} 月",
                                        self.cal_year,
                                        self.cal_month
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .child(action_button(
                                        "cal-prev".into(),
                                        win_locale::tr("上月").into(),
                                        false,
                                        cx,
                                        |this, cx| {
                                            let (y, m) =
                                                calendar::prev_month(this.cal_year, this.cal_month);
                                            this.cal_year = y;
                                            this.cal_month = m;
                                            cx.notify();
                                        },
                                    ))
                                    .child(action_button(
                                        "cal-next".into(),
                                        win_locale::tr("下月").into(),
                                        false,
                                        cx,
                                        |this, cx| {
                                            let (y, m) =
                                                calendar::next_month(this.cal_year, this.cal_month);
                                            this.cal_year = y;
                                            this.cal_month = m;
                                            cx.notify();
                                        },
                                    )),
                            ),
                    )
                    .children(grid_rows),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(win_locale::tr("提醒")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .h(px(36.))
                            .rounded(px(9.))
                            .bg(rgb(C_BG_SOFT))
                            .border_1()
                            .border_color(rgb(C_BORDER))
                            .child(
                                Input::new(&self.reminder_input)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .w_full(),
                            ),
                    )
                    .child(action_button(
                        "reminder-add".into(),
                        win_locale::t("添加提醒（回车）", "Add reminder (Enter)").into(),
                        true,
                        cx,
                        |this, cx| {
                            let raw = this.reminder_input.read(cx).value().to_string();
                            this.add_reminder(&raw);
                            cx.notify();
                        },
                    ))
                    .children(reminder_rows),
            )
            .into_any_element()
    }

    fn notes_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let chars = self.data.notes.chars().count();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr_format!(
                        "便签 · {chars} 字 · 自动保存到 {}",
                        self.data_dir.join("data.json").display()
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(rgb(C_BG_SOFT))
                    .border_1()
                    .border_color(rgb(C_BORDER))
                    .child(
                        Input::new(&self.note_input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full()
                            .h_full(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(C_MUTED))
                            .child(win_locale::tr("内容仅保存在本机，不会上传。")),
                    )
                    .child(action_button(
                        "note-clear".into(),
                        win_locale::t("清空便签", "Clear note").into(),
                        false,
                        cx,
                        |this, cx| {
                            this.data.notes.clear();
                            this.save();
                            this.pending_clear_note = true;
                            cx.notify();
                        },
                    )),
            )
            .into_any_element()
    }

    fn shelf_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.data.shelf.is_empty() {
            rows.push(
                div()
                    .p(px(18.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(rgb(C_BORDER))
                    .bg(rgb(C_BG_SOFT))
                    .text_size(px(13.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr("把文件拖到灵动岛上松手即可暂存；也可以点下方“添加文件…”。原文件位置不变，暂存架只记住路径。"))
                    .into_any_element(),
            );
        }
        for (idx, item) in self.data.shelf.iter().enumerate() {
            let path = PathBuf::from(&item.path);
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(win_locale::tr("文件"))
                .to_string();
            let parent = path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let path_text = item.path.clone();
            let mode_move = !self.data.shelf_copy;
            rows.push(
                div()
                    .id(format!("shelf-row-{idx}"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(rgb(C_BG_SOFT))
                    .child(
                        div()
                            .flex_col()
                            .min_w_0()
                            .child(div().text_size(px(13.)).child(name))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(rgb(C_MUTED))
                                    .child(parent),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(action_button(
                                format!("shelf-copy-{idx}").into(),
                                win_locale::tr("复制文件").into(),
                                false,
                                cx,
                                move |this, cx| {
                                    match platform::write_clipboard_files(std::slice::from_ref(
                                        &path_text,
                                    )) {
                                        Ok(()) => {
                                            this.status = win_locale::tr(
                                                "已把文件放到剪贴板，可在目标文件夹 Ctrl+V",
                                            )
                                            .into();
                                            log_line(&format!(
                                                "shelf_clipboard_files path=\"{path_text}\""
                                            ));
                                        }
                                        Err(err) => {
                                            this.status =
                                                win_locale::tr_format!("写剪贴板失败：{err}")
                                        }
                                    }
                                    cx.notify();
                                },
                            ))
                            .child(action_button(
                                format!("shelf-export-{idx}").into(),
                                if mode_move {
                                    win_locale::tr("移到桌面").into()
                                } else {
                                    win_locale::tr("复制到桌面").into()
                                },
                                true,
                                cx,
                                move |this, cx| {
                                    let desktop = std::env::var("USERPROFILE")
                                        .map(|p| PathBuf::from(p).join("Desktop"))
                                        .unwrap_or_else(|_| PathBuf::from("."));
                                    if let Some(item) = this.data.shelf.get(idx).cloned() {
                                        match export_shelf_item(
                                            &item,
                                            &desktop,
                                            !this.data.shelf_copy,
                                        ) {
                                            Ok(dest) => {
                                                this.status = win_locale::tr_format!(
                                                    "已导出到 {}",
                                                    dest.display()
                                                );
                                                if !this.data.shelf_copy {
                                                    this.data.shelf.retain(|s| s.path != item.path);
                                                }
                                                this.save();
                                                log_line(&format!(
                                                    "shelf_export idx={idx} dest=\"{}\"",
                                                    dest.display()
                                                ));
                                            }
                                            Err(err) => {
                                                this.status =
                                                    win_locale::tr_format!("导出失败：{err}")
                                            }
                                        }
                                    }
                                    cx.notify();
                                },
                            ))
                            .child(action_button(
                                format!("shelf-remove-{idx}").into(),
                                win_locale::tr("移除").into(),
                                false,
                                cx,
                                move |this, cx| {
                                    this.data.shelf.remove(idx);
                                    this.save();
                                    cx.notify();
                                },
                            )),
                    )
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(win_locale::tr_format!(
                                        "文件暂存架（{}）",
                                        self.data.shelf.len()
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(C_MUTED))
                                    .child(win_locale::tr("拖到卵上松手即可添加")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(action_button(
                                "shelf-mode".into(),
                                if self.data.shelf_copy {
                                    win_locale::tr("模式：复制").into()
                                } else {
                                    win_locale::tr("模式：移动").into()
                                },
                                false,
                                cx,
                                |this, cx| {
                                    this.data.shelf_copy = !this.data.shelf_copy;
                                    this.save();
                                    cx.notify();
                                },
                            ))
                            .child(action_button(
                                "shelf-add".into(),
                                win_locale::tr("添加文件…").into(),
                                true,
                                cx,
                                |this, cx| {
                                    let hwnd = own_hwnd();
                                    let paths = platform::pick_files(hwnd);
                                    let added = add_shelf_paths(&mut this.data, &paths);
                                    this.status =
                                        win_locale::tr_format!("已添加 {added} 个文件到暂存架");
                                    this.save();
                                    log_line(&format!("shelf_add count={added}"));
                                    cx.notify();
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .overflow_hidden()
                    .children(rows),
            )
            .into_any_element()
    }

    fn controls_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let volume_label = self
            .volume
            .map(|v| format!("{v}%"))
            .unwrap_or_else(|| win_locale::tr("不可用").into());
        let bright_label = self
            .brightness
            .map(|v| format!("{v}%"))
            .unwrap_or_else(|| win_locale::tr("不可用").into());
        let wifi_label = self
            .wifi
            .map(|on| {
                if on {
                    win_locale::tr("已开启")
                } else {
                    win_locale::tr("已关闭")
                }
            })
            .unwrap_or(win_locale::tr("不可用"));
        let bt_label = self
            .bt
            .map(|on| {
                if on {
                    win_locale::tr("已开启")
                } else {
                    win_locale::tr("已关闭")
                }
            })
            .unwrap_or(win_locale::tr("不可用"));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                row_card(
                    win_locale::tr("音量与静音"),
                    format!("{volume_label}{}", if self.muted { win_locale::tr(" · 已静音") } else { "" }),
                    vec![
                        action_button("vol-down".into(), "－10".into(), false, cx, |this, cx| { this.adjust_volume(-10); cx.notify(); }),
                        action_button("vol-mute".into(), if self.muted { win_locale::tr("取消静音").into() } else { win_locale::tr("静音").into() }, false, cx, |this, cx| { this.toggle_mute(); cx.notify(); }),
                        action_button("vol-up".into(), "＋10".into(), false, cx, |this, cx| { this.adjust_volume(10); cx.notify(); }),
                    ],
                ),
            )
            .child(
                row_card(
                    win_locale::tr("屏幕亮度"),
                    bright_label,
                    vec![
                        action_button("br-down".into(), "－10".into(), false, cx, |this, cx| { this.adjust_brightness(-10); cx.notify(); }),
                        action_button("br-up".into(), "＋10".into(), false, cx, |this, cx| { this.adjust_brightness(10); cx.notify(); }),
                    ],
                ),
            )
            .child(
                row_card(
                    win_locale::tr("无线开关"),
                    win_locale::tr_format!("Wi-Fi：{wifi_label}    蓝牙：{bt_label}"),
                    vec![
                        action_button("wifi-toggle".into(), if self.wifi == Some(true) { win_locale::tr("关闭 Wi-Fi").into() } else { win_locale::tr("开启 Wi-Fi").into() }, false, cx, |this, cx| { this.toggle_radio(true); cx.notify(); }),
                        action_button("bt-toggle".into(), if self.bt == Some(true) { win_locale::tr("关闭蓝牙").into() } else { win_locale::tr("开启蓝牙").into() }, false, cx, |this, cx| { this.toggle_radio(false); cx.notify(); }),
                    ],
                ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr("控制项读取系统真实状态：主音量、主显示器亮度、Wi-Fi/蓝牙开关（部分无线网卡可能拒绝切换）。")),
            )
            .into_any_element()
    }

    fn tasks_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        for (idx, task) in self.tasks.iter().enumerate() {
            let pid = task.pid;
            rows.push(
                div()
                    .id(format!("task-row-{idx}"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(rgb(C_BG_SOFT))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .child(
                                div()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(13.))
                                    .child(task.name.clone()),
                            )
                            .child(
                                div()
                                    .w(px(60.))
                                    .text_size(px(11.))
                                    .text_color(rgb(C_MUTED))
                                    .child(format!("PID {pid}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .w(px(72.))
                                    .text_size(px(12.))
                                    .text_color(rgb(C_ACCENT))
                                    .child(format!("{:4.1}% CPU", task.cpu)),
                            )
                            .child(
                                div()
                                    .w(px(76.))
                                    .text_size(px(12.))
                                    .text_color(rgb(C_MUTED))
                                    .child(format!("{} MB", task.mem_mb)),
                            )
                            .child(action_button(
                                format!("task-kill-{idx}").into(),
                                win_locale::tr("结束").into(),
                                false,
                                cx,
                                move |this, cx| {
                                    if let Err(code) = win_sysinfo::terminate_process(pid) {
                                        this.status =
                                            win_locale::tr_format!("结束失败 error={code}");
                                    } else {
                                        this.status = win_locale::tr_format!("已结束 PID {pid}");
                                        log_line(&format!("task_kill pid={pid}"));
                                    }
                                    this.refresh_tasks();
                                    cx.notify();
                                },
                            )),
                    )
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(win_locale::t("轻量任务管理器", "Compact Task Manager")),
                    )
                    .child(div().text_size(px(12.)).text_color(rgb(C_ACCENT)).child(
                        win_locale::tr_format!(
                            "CPU {:.1}%    内存 {}%",
                            self.cpu_percent,
                            self.mem_percent
                        ),
                    )),
            )
            .child(div().flex().flex_col().gap(px(4.)).children(rows))
            .into_any_element()
    }

    fn tools_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let cb = self.data.clipboard_enabled;
        let hf = self.data.hide_fullscreen;
        let sc = self.data.shelf_copy;
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .bg(rgb(C_BG_SOFT))
                    .border_1()
                    .border_color(rgb(C_BORDER))
                    .child(
                        div()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(14.)).child(win_locale::t("剪切板历史", "Clipboard history")))
                            .child(div().text_size(px(11.)).text_color(rgb(C_MUTED)).child(win_locale::tr("仅当剪贴板内容变化时读取文本并保存最近 60 条，仅保存在本机。"))),
                    )
                    .child(action_button("tool-clipboard".into(), if cb { win_locale::tr("已开启").into() } else { win_locale::tr("已关闭").into() }, cb, cx, |this, cx| {
                        this.data.clipboard_enabled = !this.data.clipboard_enabled;
                        // Force one fresh read of the current clipboard next tick.
                        this.last_clipboard_seq = None;
                        this.save();
                        log_line(&format!("setting clipboard_enabled={}", this.data.clipboard_enabled));
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .bg(rgb(C_BG_SOFT))
                    .border_1()
                    .border_color(rgb(C_BORDER))
                    .child(
                        div()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(14.)).child(win_locale::t("全屏应用时自动隐藏", "Auto-hide in fullscreen apps")))
                            .child(div().text_size(px(11.)).text_color(rgb(C_MUTED)).child(win_locale::tr("游戏或全屏视频时隐藏灵动岛，退出后自动恢复。"))),
                    )
                    .child(action_button("tool-fullscreen".into(), if hf { win_locale::tr("已开启").into() } else { win_locale::tr("已关闭").into() }, hf, cx, |this, cx| {
                        this.data.hide_fullscreen = !this.data.hide_fullscreen;
                        this.save();
                        log_line(&format!("setting hide_fullscreen={}", this.data.hide_fullscreen));
                        cx.notify();
                    })),
            )
            .child(
                row_card(
                    win_locale::tr("快捷工具"),
                    win_locale::tr_format!("暂存架模式：{}", if sc { win_locale::tr("复制") } else { win_locale::tr("移动") }),
                    vec![
                        action_button("tool-shot".into(), win_locale::tr("截取全屏").into(), true, cx, |this, cx| {
                            this.take_screenshot();
                            cx.notify();
                        }),
                        action_button("tool-data".into(), win_locale::tr("打开数据目录").into(), false, cx, |this, cx| {
                            let dir = this.data_dir.clone();
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = win_sysinfo::open_path(&dir);
                            cx.notify();
                        }),
                        action_button("tool-rescan".into(), win_locale::tr("重建应用索引").into(), false, cx, |this, cx| {
                            this.index = build_search_index();
                            this.update_results();
                            this.status = win_locale::tr_format!("已索引 {} 个入口", this.index.len());
                            cx.notify();
                        }),
                    ],
                ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(C_MUTED))
                    .child(win_locale::tr("全局快捷键：Alt+Space（被系统占用时自动回退 Ctrl+Alt+Space）展开搜索；Ctrl+PrintScreen 截取全屏到数据目录 screenshots。")),
            )
            .into_any_element()
    }
}

fn row_card(title: &str, detail: String, actions: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(12.))
        .bg(rgb(C_BG_SOFT))
        .border_1()
        .border_color(rgb(C_BORDER))
        .child(
            div()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(div().text_size(px(14.)).child(title.to_string()))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(C_MUTED))
                        .child(detail),
                ),
        )
        .child(div().flex().items_center().gap(px(6.)).children(actions))
        .into_any_element()
}

fn action_button(
    id: SharedString,
    label: String,
    accent: bool,
    cx: &mut Context<IslandApp>,
    action: impl Fn(&mut IslandApp, &mut Context<IslandApp>) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(11.))
        .py(px(5.))
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(12.))
        .when(accent, |d| {
            d.bg(rgb(C_ACCENT_BG))
                .text_color(rgb(C_ACCENT))
                .border_1()
                .border_color(rgb(C_ACCENT))
        })
        .when(!accent, |d| d.bg(rgb(C_BG_HOVER)).text_color(rgb(C_TEXT)))
        .hover(|s| s.opacity(0.82))
        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
            action(this, cx);
        }))
        .child(label)
        .into_any_element()
}

impl Render for IslandApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_clear_reminder {
            self.pending_clear_reminder = false;
            self.reminder_input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        }
        if self.pending_clear_note {
            self.pending_clear_note = false;
            self.note_input
                .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        }
        if self.tab == Tab::Notes && self.note_input.read(cx).value() != self.data.notes {
            // Keep external edits (e.g. restored data) in sync with the visible editor.
            let notes = self.data.notes.clone();
            self.note_input
                .update(cx, |input, cx| input.set_value(notes, window, cx));
        }
        let card = if self.open {
            self.render_open(cx)
        } else {
            self.render_collapsed(cx)
        };
        div()
            .id("island-root")
            .relative()
            .font(winui_core::native_ui_font())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(4.))
            .on_hover(cx.listener(|this, hovered: &bool, _window, cx| {
                this.set_hovered(*hovered, cx);
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                let added = add_shelf_paths(&mut this.data, paths.paths());
                this.status = win_locale::tr_format!("已添加 {added} 个文件到暂存架");
                this.pinned = true;
                this.tab = Tab::Shelf;
                this.save();
                log_line(&format!(
                    "drop added={added} total={}",
                    this.data.shelf.len()
                ));
                cx.notify();
            }))
            .child(card)
    }
}

pub fn run() {
    let args: Vec<String> = win_sysinfo::app_args().into_iter().skip(1).collect();
    let mut initial_tab = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--tab" {
            if let Some(value) = args.get(i + 1) {
                initial_tab = Tab::from_name(value);
            }
            i += 2;
            continue;
        }
        if args[i] == "--help" || args[i] == "-h" {
            println!("{}", win_locale::tr_format!("WinShell Island — 顶部灵动岛"));
            println!(
                "{}",
                win_locale::tr_format!(
                    "用法: win-shell.exe island [--tab music|search|calendar|notes|shelf|controls|tasks|tools]"
                )
            );
            return;
        }
        i += 1;
    }
    log_line(&format!("start pid={} args={:?}", std::process::id(), args));
    platform::spawn_hotkey_thread();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let theme = gpui_kit::component::Theme::global_mut(cx);
            let clear = gpui_kit::hsla(0.0, 0.0, 0.0, 0.0);
            theme.tokens.background = clear.into();
            theme.background = clear;
            theme.foreground = gpui_kit::hsla(0.61, 0.4, 0.94, 1.0);
            theme.muted_foreground = gpui_kit::hsla(0.61, 0.2, 0.68, 1.0);
            let (sw, _sh, _scale) = primary_screen_logical();
            let left = ((sw - 320.0) / 2.0).max(0.0);
            let bounds = Bounds {
                origin: point(px(left), px(4.)),
                size: size(px(320.), px(48.)),
            };
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_background: WindowBackgroundAppearance::Blurred,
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
                    window.set_window_title("WinShellIsland");
                    cx.new(|cx| IslandApp::new(window, cx, initial_tab))
                },
            )
            .detach_and_log_err(cx);
        });
}
