//! Performance page rendering — mirrors the Windows 11 26H2 Task Manager layout:
//! a resource column with per-resource sparklines, a compact top page bar, and a
//! detail pane with either the 8×4 logical-processor grid (CPU) or a 60-second
//! chart, followed by the headline metrics and spec columns.

use std::collections::VecDeque;

use gpui_kit::base::StyledExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use win_sysinfo::perf::{PerfAdapter, PerfDisk, PerfGpu, PerfMemory, PerfSnapshot};
use winui_core::{ShellPalette, SurfaceMode, themed_rgb, themed_rgba};

use crate::format::{format_bytes, format_cpu, format_rate};
use crate::{HISTORY_LEN, TaskManagerApp};

const CPU_COLOR: u32 = 0x4cc2ff;
const MEMORY_COLOR: u32 = 0xb48cff;
const DISK_COLOR: u32 = 0x5fd38d;
const NET_SEND_COLOR: u32 = 0xf0a23a;
const NET_RECV_COLOR: u32 = 0x4cc2ff;
const GPU_COLOR: u32 = 0x5fd38d;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum PerfSelection {
    Cpu,
    Memory,
    Disk(u32),
    Network(String),
    Gpu(u32),
}

pub(crate) fn push_capped(history: &mut VecDeque<f32>, value: f32) {
    history.push_back(value);
    while history.len() > HISTORY_LEN {
        history.pop_front();
    }
}

fn zero_history() -> VecDeque<f32> {
    let mut h = VecDeque::with_capacity(HISTORY_LEN);
    for _ in 0..HISTORY_LEN {
        h.push_back(0.0);
    }
    h
}

fn history_vec(history: &VecDeque<f32>) -> Vec<f32> {
    history.iter().copied().collect()
}

fn format_mhz(mhz: u32) -> String {
    if mhz == 0 {
        "—".to_string()
    } else {
        format!("{:.2} GHz", mhz as f32 / 1000.0)
    }
}

fn format_memory_speed(mts: u32) -> String {
    if mts == 0 {
        "—".to_string()
    } else {
        format!("{} MT/s", mts)
    }
}

fn format_memory_slots(used: u32, total: u32) -> String {
    if total == 0 {
        "—".to_string()
    } else {
        format!("{}/{}", used.min(total), total)
    }
}

fn format_memory_form_factor(form_factor: &str) -> String {
    let trimmed = form_factor.trim();
    if trimmed.is_empty() {
        "—".to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_hardware_reserved(bytes: Option<u64>) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = MB * 1024.0;
    match bytes {
        None => "—".to_string(),
        Some(b) if b as f64 >= GB => format!("{:.1} GB", b as f64 / GB),
        Some(b) => format!("{:.0} MB", b as f64 / MB),
    }
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let h = (secs % 86_400) / 3_600;
    let m = (secs % 3_600) / 60;
    let s = secs % 60;
    if days > 0 {
        win_locale::tr_format!("{} 天 {:02}:{:02}:{:02}", days, h, m, s)
    } else {
        format!("{:02}:{:02}:{:02}", h, m, s)
    }
}

/// Network rates use decimal bits per second, matching Task Manager.
fn format_net_rate(bytes_per_sec: f64) -> String {
    let mbps = bytes_per_sec * 8.0 / 1_000_000.0;
    if mbps >= 100.0 {
        format!("{:.0} Mbps", mbps)
    } else if mbps >= 0.05 {
        format!("{:.1} Mbps", mbps)
    } else {
        "0 Mbps".to_string()
    }
}

fn format_net_rate_compact(bytes_per_sec: u64) -> String {
    if bytes_per_sec >= 1_000_000 {
        format!("{:.1} M", bytes_per_sec as f64 / 1_000_000.0)
    } else if bytes_per_sec >= 1_000 {
        format!("{:.1} K", bytes_per_sec as f64 / 1_000.0)
    } else {
        format!("{}", bytes_per_sec)
    }
}

fn format_link_speed(bps: u64) -> String {
    if bps >= 1_000_000_000 {
        format!("{:.1} Gbps", bps as f64 / 1_000_000_000.0)
    } else if bps >= 1_000_000 {
        format!("{:.0} Mbps", bps as f64 / 1_000_000.0)
    } else if bps == 0 {
        "—".to_string()
    } else {
        format!("{} Kbps", bps / 1_000)
    }
}

fn format_memory_pair(used: u64, total: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    format!("{:.1}/{:.1} GB", used as f64 / GB, total as f64 / GB)
}

fn dynamic_net_max(histories: &[&VecDeque<f32>]) -> f32 {
    let mut peak = 0.0f32;
    for h in histories {
        for v in h.iter() {
            peak = peak.max(*v);
        }
    }
    (peak * 1.25).max(1_000_000.0)
}

// ---------------------------------------------------------------------------
// Canvas charts
// ---------------------------------------------------------------------------

fn chart_element(
    primary: Vec<f32>,
    secondary: Option<(Vec<f32>, u32)>,
    primary_color: u32,
    max: f32,
    show_grid: bool,
    grid: Rgba,
) -> AnyElement {
    let max = max.max(0.001);
    canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds, _inner_bounds, window, _cx| {
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            if w <= 4.0 || h <= 4.0 {
                return;
            }
            let left = bounds.origin.x.as_f32() + 1.0;
            let right = bounds.origin.x.as_f32() + w - 1.0;
            let top = bounds.origin.y.as_f32() + 1.0;
            let bottom = bounds.origin.y.as_f32() + h - 1.0;
            let plot_w = (right - left).max(1.0);
            let plot_h = (bottom - top).max(1.0);

            if show_grid {
                for i in 1..4 {
                    let y = top + plot_h * i as f32 / 4.0;
                    let line = Bounds {
                        origin: point(px(left), px(y)),
                        size: size(px(plot_w), px(1.0)),
                    };
                    window.paint_quad(fill(line, grid));
                }
                for i in 1..6 {
                    let x = left + plot_w * i as f32 / 6.0;
                    let line = Bounds {
                        origin: point(px(x), px(top)),
                        size: size(px(1.0), px(plot_h)),
                    };
                    window.paint_quad(fill(line, grid));
                }
            }

            let plot_series = |values: &[f32], color: u32, window: &mut Window| {
                let n = values.len();
                if n == 0 {
                    return;
                }
                let offset = HISTORY_LEN.saturating_sub(n) as f32;
                let denom = (HISTORY_LEN.saturating_sub(1)).max(1) as f32;
                let mut pts: Vec<(f32, f32)> = Vec::with_capacity(n + 1);
                for (i, v) in values.iter().enumerate() {
                    let slot = offset + i as f32;
                    let x = left + (slot / denom).clamp(0.0, 1.0) * plot_w;
                    let pct = (*v / max).clamp(0.0, 1.0);
                    let y = bottom - pct * plot_h;
                    pts.push((x, y));
                }
                if pts.len() == 1 {
                    let (x, y) = pts[0];
                    pts.push((x + 0.75, y));
                }

                let mut area = PathBuilder::fill();
                area.move_to(point(px(pts[0].0), px(bottom)));
                for (x, y) in &pts {
                    area.line_to(point(px(*x), px(*y)));
                }
                area.line_to(point(px(pts[pts.len() - 1].0), px(bottom)));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, rgba((color << 8) | 0x2c));
                }

                let mut line = PathBuilder::stroke(px(1.5));
                line.move_to(point(px(pts[0].0), px(pts[0].1)));
                for (x, y) in pts.iter().skip(1) {
                    line.line_to(point(px(*x), px(*y)));
                }
                if let Ok(path) = line.build() {
                    window.paint_path(path, rgb(color));
                }
            };

            plot_series(&primary, primary_color, window);
            if let Some((values, color)) = &secondary {
                plot_series(values, *color, window);
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// Compact sparkline used in resource tiles and per-core cells.
fn mini_chart(values: Vec<f32>, color: u32, max: f32, show_grid: bool, grid: Rgba) -> AnyElement {
    let max = max.max(0.001);
    canvas(
        move |bounds, _window, _cx| bounds,
        move |bounds, _inner_bounds, window, _cx| {
            let w = bounds.size.width.as_f32();
            let h = bounds.size.height.as_f32();
            if w <= 2.0 || h <= 2.0 {
                return;
            }
            let left = bounds.origin.x.as_f32() + 0.5;
            let right = bounds.origin.x.as_f32() + w - 0.5;
            let top = bounds.origin.y.as_f32() + 1.0;
            let bottom = bounds.origin.y.as_f32() + h - 1.0;
            let plot_w = (right - left).max(1.0);
            let plot_h = (bottom - top).max(1.0);
            if show_grid {
                for i in 1..4 {
                    let y = top + plot_h * i as f32 / 4.0;
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(px(left), px(y)),
                            size: size(px(plot_w), px(1.0)),
                        },
                        grid,
                    ));
                }
                for i in 1..6 {
                    let x = left + plot_w * i as f32 / 6.0;
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(px(x), px(top)),
                            size: size(px(1.0), px(plot_h)),
                        },
                        grid,
                    ));
                }
            }
            let n = values.len();
            if n == 0 {
                return;
            }
            let offset = HISTORY_LEN.saturating_sub(n) as f32;
            let denom = (HISTORY_LEN.saturating_sub(1)).max(1) as f32;
            let mut pts: Vec<(f32, f32)> = Vec::with_capacity(n);
            for (i, v) in values.iter().enumerate() {
                let slot = offset + i as f32;
                let x = left + (slot / denom).clamp(0.0, 1.0) * plot_w;
                let pct = (*v / max).clamp(0.0, 1.0);
                let y = bottom - pct * plot_h;
                pts.push((x, y));
            }
            if pts.len() == 1 {
                let (x, y) = pts[0];
                pts.push((x + 0.6, y));
            }
            let mut area = PathBuilder::fill();
            area.move_to(point(px(pts[0].0), px(bottom)));
            for (x, y) in &pts {
                area.line_to(point(px(*x), px(*y)));
            }
            area.line_to(point(px(pts[pts.len() - 1].0), px(bottom)));
            area.close();
            if let Ok(path) = area.build() {
                window.paint_path(path, rgba((color << 8) | 0x33));
            }
            let mut line = PathBuilder::stroke(px(1.2));
            line.move_to(point(px(pts[0].0), px(pts[0].1)));
            for (x, y) in pts.iter().skip(1) {
                line.line_to(point(px(*x), px(*y)));
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, rgb(color));
            }
        },
    )
    .size_full()
    .into_any_element()
}

// ---------------------------------------------------------------------------
// History recording (called from `apply_snapshot`)
// ---------------------------------------------------------------------------

impl TaskManagerApp {
    pub(crate) fn record_perf_history(&mut self, perf: &PerfSnapshot) {
        let logical = perf.cpu.logical.max(1) as usize;
        while self.core_histories.len() < logical {
            self.core_histories.push(zero_history());
        }
        self.core_histories.truncate(logical);
        for (i, h) in self.core_histories.iter_mut().enumerate() {
            let v = perf
                .cpu
                .per_core_percent
                .get(i)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, 100.0);
            push_capped(h, v);
        }
        // Perf page history stays on the same data source as the displayed values.
        push_capped(&mut self.cpu_history, perf.cpu.percent.clamp(0.0, 100.0));
        push_capped(
            &mut self.mem_history,
            perf.memory.load_percent.min(100) as f32,
        );

        for disk in &perf.disks {
            let h = self
                .disk_histories
                .entry(disk.index)
                .or_insert_with(zero_history);
            push_capped(h, disk.active_percent.clamp(0.0, 100.0));
        }
        for adapter in &perf.adapters {
            let entry = self
                .net_histories
                .entry(adapter.name.clone())
                .or_insert_with(|| (zero_history(), zero_history()));
            push_capped(&mut entry.0, adapter.send_bytes_per_sec as f32);
            push_capped(&mut entry.1, adapter.receive_bytes_per_sec as f32);
        }
        for gpu in &perf.gpus {
            let h = self
                .gpu_histories
                .entry(gpu.index)
                .or_insert_with(zero_history);
            push_capped(h, gpu.utilization_percent.clamp(0.0, 100.0));
        }
    }
}

// ---------------------------------------------------------------------------
// Page rendering
// ---------------------------------------------------------------------------

impl TaskManagerApp {
    pub(crate) fn render_performance_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .h_full()
            .child(
                h_flex()
                    .w_full()
                    .h(px(40.))
                    .flex_shrink_0()
                    .px_5()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(win_locale::tr("性能")),
                    )
                    .child(
                        Button::new("perf-new-task")
                            .compact()
                            .ghost()
                            .label(win_locale::tr("运行新任务"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active = crate::Page::Processes;
                                this.new_task_open = true;
                                this.action_message = None;
                                this.new_task
                                    .update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_perf_resource_list(cx))
                    .child(self.render_perf_detail(p, cx)),
            )
            .into_any_element()
    }

    fn render_perf_resource_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let perf = self.perf.clone();
        let mut rows: Vec<AnyElement> = Vec::new();

        match &perf {
            Some(perf) => {
                rows.push(self.render_resource_row(
                    PerfSelection::Cpu,
                    "CPU",
                    format_cpu(perf.cpu.percent),
                    Some(format_mhz(perf.cpu.current_mhz)),
                    String::new(),
                    history_vec(&self.cpu_history),
                    100.0,
                    CPU_COLOR,
                    rows.len(),
                    cx,
                ));

                rows.push(self.render_resource_row(
                    PerfSelection::Memory,
                    win_locale::tr("内存"),
                    format!(
                        "{} ({}%)",
                        format_memory_pair(perf.memory.used_bytes, perf.memory.total_bytes),
                        perf.memory.load_percent.min(100)
                    ),
                    None,
                    String::new(),
                    history_vec(&self.mem_history),
                    100.0,
                    MEMORY_COLOR,
                    rows.len(),
                    cx,
                ));

                for (i, disk) in perf.disks.iter().enumerate() {
                    let history = self
                        .disk_histories
                        .get(&disk.index)
                        .map(history_vec)
                        .unwrap_or_else(|| vec![0.0; HISTORY_LEN]);
                    rows.push(self.render_resource_row(
                        PerfSelection::Disk(disk.index),
                        &disk.name,
                        disk.media.clone(),
                        None,
                        format!("{:.0}%", disk.active_percent.clamp(0.0, 100.0)),
                        history,
                        100.0,
                        DISK_COLOR,
                        2 + i,
                        cx,
                    ));
                }

                for (i, adapter) in perf.adapters.iter().enumerate() {
                    let recv_hist = self
                        .net_histories
                        .get(&adapter.name)
                        .map(|(_, r)| history_vec(r))
                        .unwrap_or_else(|| vec![0.0; HISTORY_LEN]);
                    let max_net = dynamic_net_max(&[
                        self.net_histories
                            .get(&adapter.name)
                            .map(|e| &e.0)
                            .unwrap_or(&self.mem_history),
                        self.net_histories
                            .get(&adapter.name)
                            .map(|e| &e.1)
                            .unwrap_or(&self.mem_history),
                    ]);
                    let sub = if adapter.kind == "Wi-Fi" {
                        "WLAN".to_string()
                    } else {
                        win_sysinfo::perf::localize_adapter_kind(&adapter.kind)
                    };
                    rows.push(self.render_resource_row(
                        PerfSelection::Network(adapter.name.clone()),
                        &adapter.name,
                        sub,
                        None,
                        win_locale::tr_format!(
                            "发送: {}  接收: {}",
                            format_net_rate_compact(adapter.send_bytes_per_sec),
                            format_net_rate_compact(adapter.receive_bytes_per_sec)
                        ),
                        recv_hist,
                        max_net,
                        NET_RECV_COLOR,
                        2 + perf.disks.len() + i,
                        cx,
                    ));
                }

                for (i, gpu) in perf.gpus.iter().enumerate() {
                    let history = self
                        .gpu_histories
                        .get(&gpu.index)
                        .map(history_vec)
                        .unwrap_or_else(|| vec![0.0; HISTORY_LEN]);
                    rows.push(self.render_resource_row(
                        PerfSelection::Gpu(gpu.index),
                        &format!("GPU {}", gpu.index),
                        gpu.name.clone(),
                        None,
                        format!("{:.0}%", gpu.utilization_percent.clamp(0.0, 100.0)),
                        history,
                        100.0,
                        GPU_COLOR,
                        2 + perf.disks.len() + perf.adapters.len() + i,
                        cx,
                    ));
                }
            }
            None => {
                rows.push(self.render_resource_row(
                    PerfSelection::Cpu,
                    "CPU",
                    format_cpu(self.cpu_percent),
                    Some(win_locale::tr_format!(
                        "{} 个逻辑处理器",
                        self.logical_processors
                    )),
                    String::new(),
                    history_vec(&self.cpu_history),
                    100.0,
                    CPU_COLOR,
                    0,
                    cx,
                ));
                rows.push(self.render_resource_row(
                    PerfSelection::Memory,
                    win_locale::tr("内存"),
                    format!(
                        "{} ({}%)",
                        format_memory_pair(self.mem_used, self.mem_total),
                        self.mem_load.min(100)
                    ),
                    None,
                    String::new(),
                    history_vec(&self.mem_history),
                    100.0,
                    MEMORY_COLOR,
                    1,
                    cx,
                ));
            }
        }

        v_flex()
            .w(px(248.))
            .h_full()
            .flex_shrink_0()
            .py_2()
            .px_2()
            .gap_1()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.border)
            .overflow_hidden()
            .children(rows)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_resource_row(
        &self,
        selection: PerfSelection,
        title: &str,
        line2: String,
        line2_extra: Option<String>,
        line3: String,
        history: Vec<f32>,
        max: f32,
        color: u32,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = self.palette;
        let selected = self.perf_selection == selection;
        let chart_bg = match p.mode {
            SurfaceMode::Solid => themed_rgb(0x191919),
            SurfaceMode::Translucent => themed_rgba(0x00000026),
        };
        let target = selection.clone();

        let mut second_line = h_flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(div().text_size(px(12.5)).truncate().child(line2));
        if let Some(extra) = line2_extra {
            second_line = second_line.child(
                div()
                    .text_size(px(12.))
                    .flex_shrink_0()
                    .text_color(rgb(p.text))
                    .child(extra),
            );
        }

        let mut text_col = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0()
            .child(
                div()
                    .text_size(px(12.5))
                    .truncate()
                    .text_color(rgb(p.text))
                    .child(title.to_string()),
            )
            .child(second_line);
        if !line3.is_empty() {
            text_col = text_col.child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(p.text_muted))
                    .truncate()
                    .child(line3),
            );
        }

        h_flex()
            .id(("perf-resource", index))
            .w_full()
            .h(px(62.))
            .px_2()
            .gap_2()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .when(selected, |d| d.bg(p.card_strong))
            .hover(|s| s.bg(themed_rgba(0xffffff14)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.perf_selection = target.clone();
                cx.notify();
            }))
            .child(
                div()
                    .w(px(56.))
                    .h(px(42.))
                    .flex_shrink_0()
                    .rounded_sm()
                    .bg(chart_bg)
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(mini_chart(history, color, max, false, p.border)),
            )
            .child(text_col)
            .into_any_element()
    }

    fn render_perf_detail(&self, p: ShellPalette, _cx: &mut Context<Self>) -> AnyElement {
        let Some(perf) = &self.perf else {
            return v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .justify_center()
                .text_color(rgb(p.text_muted))
                .child(win_locale::tr("正在采集性能数据…"))
                .into_any_element();
        };

        let selection = self.perf_selection.clone();
        match selection {
            PerfSelection::Cpu => self.render_cpu_detail(p, perf),
            PerfSelection::Memory => self.render_memory_detail(p, perf),
            PerfSelection::Disk(index) => {
                if let Some(disk) = perf.disks.iter().find(|d| d.index == index) {
                    self.render_disk_detail(p, disk)
                } else {
                    self.render_cpu_detail(p, perf)
                }
            }
            PerfSelection::Network(name) => {
                if let Some(adapter) = perf.adapters.iter().find(|a| a.name == name) {
                    self.render_network_detail(p, adapter)
                } else {
                    self.render_cpu_detail(p, perf)
                }
            }
            PerfSelection::Gpu(index) => {
                if let Some(gpu) = perf.gpus.iter().find(|g| g.index == index) {
                    self.render_gpu_detail(p, gpu)
                } else {
                    self.render_cpu_detail(p, perf)
                }
            }
        }
    }

    fn chart_bg(&self, p: ShellPalette) -> Rgba {
        match p.mode {
            SurfaceMode::Solid => themed_rgb(0x191919),
            SurfaceMode::Translucent => themed_rgba(0x00000026),
        }
    }

    fn detail_header(&self, p: ShellPalette, title: String, right_text: String) -> AnyElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_4()
            .child(div().text_3xl().font_semibold().child(title))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.))
                    .text_color(rgb(p.text))
                    .child(right_text),
            )
            .into_any_element()
    }

    fn metric_value(
        &self,
        p: ShellPalette,
        label: &'static str,
        value: String,
        large: bool,
    ) -> AnyElement {
        v_flex()
            .gap_0()
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(p.text_muted))
                    .child(label),
            )
            .child(
                div()
                    .text_size(px(if large { 21. } else { 14. }))
                    .font_semibold()
                    .child(value),
            )
            .into_any_element()
    }

    fn metric_row(
        &self,
        p: ShellPalette,
        items: Vec<(&'static str, String)>,
        large: bool,
    ) -> AnyElement {
        h_flex()
            .w_full()
            .items_start()
            .gap(px(26.))
            .children(
                items
                    .into_iter()
                    .map(|(label, value)| self.metric_value(p, label, value, large)),
            )
            .into_any_element()
    }

    fn spec_rows(&self, p: ShellPalette, items: Vec<(&'static str, String)>) -> AnyElement {
        v_flex()
            .w(px(340.))
            .flex_shrink_0()
            .gap(px(2.))
            .children(items.into_iter().map(|(label, value)| {
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .w(px(108.))
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(rgb(p.text_muted))
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .child(value),
                    )
            }))
            .into_any_element()
    }

    fn detail_bottom(&self, left_rows: Vec<AnyElement>, right_specs: AnyElement) -> AnyElement {
        h_flex()
            .w_full()
            .items_start()
            .justify_between()
            .gap_6()
            .child(v_flex().flex_1().min_w_0().gap(px(10.)).children(left_rows))
            .child(right_specs)
            .into_any_element()
    }

    fn single_chart_area(
        &self,
        p: ShellPalette,
        header_label: &str,
        max_label: String,
        chart: AnyElement,
        legend: Option<Vec<(&'static str, u32)>>,
    ) -> AnyElement {
        let mut header = h_flex().w_full().items_center().justify_between().child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(p.text_muted))
                .child(header_label.to_string()),
        );
        if let Some(items) = legend {
            header = header.child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .children(items.into_iter().map(|(label, color)| {
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(div().w(px(10.)).h(px(2.)).bg(rgb(color)))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(p.text_muted))
                                    .child(label),
                            )
                    })),
            );
        }
        header = header.child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(p.text_muted))
                .child(max_label),
        );

        v_flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .min_w_0()
            .gap_1()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded_sm()
                    .bg(self.chart_bg(p))
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(chart),
            )
            .into_any_element()
    }

    fn render_cpu_detail(&self, p: ShellPalette, perf: &PerfSnapshot) -> AnyElement {
        let cpu = &perf.cpu;
        let title = self.detail_header(p, "CPU".to_string(), cpu.name.clone());

        let logical = cpu.logical.max(1) as usize;
        let cells_per_row = if logical >= 8 { 8 } else { logical };
        let mut cells: Vec<AnyElement> = Vec::with_capacity(logical);
        for core in 0..logical {
            let history = self
                .core_histories
                .get(core)
                .map(history_vec)
                .unwrap_or_else(|| vec![0.0; HISTORY_LEN]);
            cells.push(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .rounded(px(1.))
                    .bg(self.chart_bg(p))
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(mini_chart(history, CPU_COLOR, 100.0, true, p.border))
                    .into_any_element(),
            );
        }
        let mut grid_rows: Vec<AnyElement> = Vec::new();
        let mut iter = cells.into_iter();
        loop {
            let mut row: Vec<AnyElement> = Vec::with_capacity(cells_per_row);
            for _ in 0..cells_per_row {
                match iter.next() {
                    Some(cell) => row.push(cell),
                    None => break,
                }
            }
            if row.is_empty() {
                break;
            }
            while row.len() < cells_per_row {
                row.push(div().flex_1().min_w_0().h_full().into_any_element());
            }
            grid_rows.push(
                h_flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .gap(px(2.))
                    .children(row)
                    .into_any_element(),
            );
        }

        let grid = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(p.text_muted))
                            .child(win_locale::tr("60 秒内的利用率 %")),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(p.text_muted))
                            .child("100%"),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .gap(px(2.))
                    .children(grid_rows),
            );

        let left_rows = vec![
            self.metric_row(
                p,
                vec![
                    (win_locale::tr("利用率"), format_cpu(cpu.percent)),
                    (win_locale::tr("速度"), format_mhz(cpu.current_mhz)),
                ],
                true,
            ),
            self.metric_row(
                p,
                vec![
                    (win_locale::tr("进程"), cpu.processes.to_string()),
                    (win_locale::tr("线程"), cpu.threads.to_string()),
                    (win_locale::tr("句柄"), cpu.handles.to_string()),
                ],
                false,
            ),
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("正常运行时间"),
                    format_uptime(cpu.uptime_secs),
                )],
                false,
            ),
        ];
        let specs = self.spec_rows(
            p,
            vec![
                (win_locale::tr("基准速度"), format_mhz(cpu.base_mhz)),
                (win_locale::tr("插槽"), cpu.sockets.to_string()),
                (win_locale::tr("内核"), cpu.cores.to_string()),
                (win_locale::tr("逻辑处理器"), cpu.logical.to_string()),
                (
                    win_locale::tr("虚拟化"),
                    if cpu.virtualization {
                        win_locale::tr("已启用").to_string()
                    } else {
                        win_locale::tr("未启用").to_string()
                    },
                ),
                (win_locale::tr("L1 缓存"), format_bytes(cpu.l1_cache_bytes)),
                (win_locale::tr("L2 缓存"), format_bytes(cpu.l2_cache_bytes)),
                (win_locale::tr("L3 缓存"), format_bytes(cpu.l3_cache_bytes)),
            ],
        );

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .px_5()
            .py_4()
            .gap_3()
            .overflow_hidden()
            .child(title)
            .child(grid)
            .child(self.detail_bottom(left_rows, specs))
            .into_any_element()
    }

    fn render_memory_detail(&self, p: ShellPalette, perf: &PerfSnapshot) -> AnyElement {
        let mem: &PerfMemory = &perf.memory;
        let title = self.detail_header(
            p,
            win_locale::tr("内存").to_string(),
            format!(
                "{} ({}%)",
                format_memory_pair(mem.used_bytes, mem.total_bytes),
                mem.load_percent.min(100)
            ),
        );
        let graph = self.single_chart_area(
            p,
            win_locale::tr("60 秒内的内存使用率 %"),
            "100%".to_string(),
            chart_element(
                history_vec(&self.mem_history),
                None,
                MEMORY_COLOR,
                100.0,
                true,
                p.border,
            ),
            None,
        );
        let left_rows = vec![
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("使用中"),
                    format!("{}%", mem.load_percent.min(100)),
                )],
                true,
            ),
            self.metric_row(
                p,
                vec![
                    (win_locale::tr("使用中"), format_bytes(mem.used_bytes)),
                    (win_locale::tr("可用"), format_bytes(mem.available_bytes)),
                    (
                        win_locale::tr("已提交"),
                        format!(
                            "{} / {}",
                            format_bytes(mem.committed_bytes),
                            format_bytes(mem.commit_limit_bytes)
                        ),
                    ),
                ],
                false,
            ),
            self.metric_row(
                p,
                vec![
                    (win_locale::tr("已缓存"), format_bytes(mem.cached_bytes)),
                    (
                        win_locale::tr("分页缓冲池"),
                        format_bytes(mem.paged_pool_bytes),
                    ),
                    (
                        win_locale::tr("非分页缓冲池"),
                        format_bytes(mem.nonpaged_pool_bytes),
                    ),
                ],
                false,
            ),
        ];
        let specs = self.spec_rows(
            p,
            vec![
                (win_locale::tr("速度"), format_memory_speed(mem.speed_mts)),
                (
                    win_locale::tr("已使用的插槽"),
                    format_memory_slots(mem.slots_used, mem.slots_total),
                ),
                (
                    win_locale::tr("外形规格"),
                    format_memory_form_factor(&mem.form_factor),
                ),
                (
                    win_locale::tr("为硬件保留的内存"),
                    format_hardware_reserved(mem.hardware_reserved_bytes),
                ),
            ],
        );

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .px_5()
            .py_4()
            .gap_3()
            .overflow_hidden()
            .child(title)
            .child(graph)
            .child(self.detail_bottom(left_rows, specs))
            .into_any_element()
    }

    fn render_disk_detail(&self, p: ShellPalette, disk: &PerfDisk) -> AnyElement {
        let title = self.detail_header(
            p,
            disk.name.clone(),
            format!("{} · {}", disk.model, disk.media),
        );
        let history = self
            .disk_histories
            .get(&disk.index)
            .map(history_vec)
            .unwrap_or_else(|| vec![0.0; HISTORY_LEN]);
        let graph = self.single_chart_area(
            p,
            win_locale::tr("60 秒内的活动时间 %"),
            "100%".to_string(),
            chart_element(history, None, DISK_COLOR, 100.0, true, p.border),
            None,
        );
        let left_rows = vec![
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("活动时间"),
                    format!("{:.0}%", disk.active_percent.clamp(0.0, 100.0)),
                )],
                true,
            ),
            self.metric_row(
                p,
                vec![
                    (
                        win_locale::tr("平均响应时间"),
                        format!("{:.1} ms", disk.avg_response_ms.max(0.0)),
                    ),
                    (
                        win_locale::tr("读取速度"),
                        format_rate(disk.read_bytes_per_sec),
                    ),
                    (
                        win_locale::tr("写入速度"),
                        format_rate(disk.write_bytes_per_sec),
                    ),
                ],
                false,
            ),
            self.metric_row(
                p,
                vec![(win_locale::tr("容量"), format_bytes(disk.capacity_bytes))],
                false,
            ),
        ];
        let system_disk = if disk.drive_letter.eq_ignore_ascii_case("C:") {
            win_locale::tr("是")
        } else {
            win_locale::tr("否")
        };
        let specs = self.spec_rows(
            p,
            vec![
                (win_locale::tr("型号"), disk.model.clone()),
                (win_locale::tr("介质"), disk.media.clone()),
                (win_locale::tr("盘符"), disk.drive_letter.clone()),
                (win_locale::tr("磁盘编号"), disk.index.to_string()),
                (win_locale::tr("容量"), format_bytes(disk.capacity_bytes)),
                (
                    win_locale::tr("已格式化"),
                    format_bytes(disk.capacity_bytes),
                ),
                (win_locale::tr("系统磁盘"), system_disk.to_string()),
                (
                    win_locale::tr("页面文件"),
                    if disk.page_file {
                        win_locale::tr("是")
                    } else {
                        win_locale::tr("否")
                    }
                    .to_string(),
                ),
            ],
        );

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .px_5()
            .py_4()
            .gap_3()
            .overflow_hidden()
            .child(title)
            .child(graph)
            .child(self.detail_bottom(left_rows, specs))
            .into_any_element()
    }

    fn render_network_detail(&self, p: ShellPalette, adapter: &PerfAdapter) -> AnyElement {
        let title = self.detail_header(p, adapter.name.clone(), adapter.description.clone());
        let (send_hist, recv_hist) = self
            .net_histories
            .get(&adapter.name)
            .map(|(s, r)| (history_vec(s), history_vec(r)))
            .unwrap_or_else(|| (vec![0.0; HISTORY_LEN], vec![0.0; HISTORY_LEN]));
        let max = dynamic_net_max(&[
            self.net_histories
                .get(&adapter.name)
                .map(|e| &e.0)
                .unwrap_or(&self.mem_history),
            self.net_histories
                .get(&adapter.name)
                .map(|e| &e.1)
                .unwrap_or(&self.mem_history),
        ]);
        let graph = self.single_chart_area(
            p,
            win_locale::tr("60 秒内的吞吐量"),
            format_net_rate_compact(max as u64),
            chart_element(
                send_hist,
                Some((recv_hist, NET_RECV_COLOR)),
                NET_SEND_COLOR,
                max,
                true,
                p.border,
            ),
            Some(vec![
                (win_locale::tr("发送"), NET_SEND_COLOR),
                (win_locale::tr("接收"), NET_RECV_COLOR),
            ]),
        );
        let left_rows = vec![
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("吞吐量"),
                    format_net_rate(
                        (adapter.send_bytes_per_sec + adapter.receive_bytes_per_sec) as f64,
                    ),
                )],
                true,
            ),
            self.metric_row(
                p,
                vec![
                    (
                        win_locale::tr("发送"),
                        format_net_rate(adapter.send_bytes_per_sec as f64),
                    ),
                    (
                        win_locale::tr("接收"),
                        format_net_rate(adapter.receive_bytes_per_sec as f64),
                    ),
                    (
                        win_locale::tr("链接速度"),
                        format_link_speed(adapter.link_speed_bps),
                    ),
                ],
                false,
            ),
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("连接类型"),
                    win_sysinfo::perf::localize_adapter_kind(&adapter.kind),
                )],
                false,
            ),
        ];
        let specs = self.spec_rows(
            p,
            vec![
                (win_locale::tr("适配器名称"), adapter.description.clone()),
                (
                    win_locale::tr("连接类型"),
                    win_sysinfo::perf::localize_adapter_kind(&adapter.kind),
                ),
                (
                    win_locale::tr("IPv4 地址"),
                    if adapter.ipv4.is_empty() {
                        "—".to_string()
                    } else {
                        adapter.ipv4.clone()
                    },
                ),
                (
                    win_locale::tr("IPv6 地址"),
                    if adapter.ipv6.is_empty() {
                        "—".to_string()
                    } else {
                        adapter.ipv6.clone()
                    },
                ),
                (
                    win_locale::tr("链接速度"),
                    format_link_speed(adapter.link_speed_bps),
                ),
                (win_locale::tr("状态"), win_locale::tr("已连接").to_string()),
            ],
        );

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .px_5()
            .py_4()
            .gap_3()
            .overflow_hidden()
            .child(title)
            .child(graph)
            .child(self.detail_bottom(left_rows, specs))
            .into_any_element()
    }

    fn render_gpu_detail(&self, p: ShellPalette, gpu: &PerfGpu) -> AnyElement {
        let title = self.detail_header(p, format!("GPU {}", gpu.index), gpu.name.clone());
        let history = self
            .gpu_histories
            .get(&gpu.index)
            .map(history_vec)
            .unwrap_or_else(|| vec![0.0; HISTORY_LEN]);
        let graph = self.single_chart_area(
            p,
            win_locale::tr("60 秒内的利用率 %"),
            "100%".to_string(),
            chart_element(history, None, GPU_COLOR, 100.0, true, p.border),
            None,
        );

        let engines: Vec<AnyElement> = gpu
            .engines
            .iter()
            .map(|(name, pct)| {
                let pct = pct.clamp(0.0, 100.0);
                let bar_w = (pct / 100.0 * 150.0).max(if pct > 0.0 { 2.0 } else { 0.0 });
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(112.)).text_size(px(12.)).child(name.clone()))
                    .child(
                        div()
                            .w(px(150.))
                            .h(px(5.))
                            .rounded_full()
                            .bg(p.border)
                            .child(
                                div()
                                    .w(px(bar_w))
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(GPU_COLOR)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_semibold()
                            .child(format!("{:.0}%", pct)),
                    )
                    .into_any_element()
            })
            .collect();
        let engine_card = v_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_1()
            .rounded_sm()
            .bg(self.chart_bg(p))
            .border_1()
            .border_color(p.border)
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(p.text_muted))
                    .child(win_locale::tr("引擎")),
            )
            .children(engines);

        let total_used = gpu
            .dedicated_used_bytes
            .saturating_add(gpu.shared_used_bytes);
        let left_rows = vec![
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("利用率"),
                    format!("{:.0}%", gpu.utilization_percent.clamp(0.0, 100.0)),
                )],
                true,
            ),
            self.metric_row(
                p,
                vec![
                    (
                        win_locale::tr("专用 GPU 内存"),
                        format_bytes(gpu.dedicated_used_bytes),
                    ),
                    (
                        win_locale::tr("共享 GPU 内存"),
                        format_bytes(gpu.shared_used_bytes),
                    ),
                    (win_locale::tr("GPU 内存使用量"), format_bytes(total_used)),
                ],
                false,
            ),
            self.metric_row(
                p,
                vec![(
                    win_locale::tr("专用 GPU 内存总量"),
                    format_bytes(gpu.dedicated_total_bytes),
                )],
                false,
            ),
        ];
        let specs = self.spec_rows(
            p,
            vec![
                (win_locale::tr("适配器名称"), gpu.name.clone()),
                (
                    win_locale::tr("专用 GPU 内存"),
                    format!(
                        "{} / {}",
                        format_bytes(gpu.dedicated_used_bytes),
                        format_bytes(gpu.dedicated_total_bytes)
                    ),
                ),
                (
                    win_locale::tr("共享 GPU 内存"),
                    format!(
                        "{} / {}",
                        format_bytes(gpu.shared_used_bytes),
                        format_bytes(gpu.shared_total_bytes)
                    ),
                ),
                (
                    "LUID",
                    format!("0x{:04x}:0x{:04x}", gpu.luid_high, gpu.luid_low),
                ),
                (win_locale::tr("引擎数"), gpu.engines.len().to_string()),
            ],
        );

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .px_5()
            .py_4()
            .gap_3()
            .overflow_hidden()
            .child(title)
            .child(graph)
            .child(engine_card)
            .child(self.detail_bottom(left_rows, specs))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        dynamic_net_max, format_hardware_reserved, format_link_speed, format_memory_form_factor,
        format_memory_pair, format_memory_slots, format_memory_speed, format_mhz, format_net_rate,
        format_net_rate_compact, format_uptime, push_capped, zero_history,
    };

    #[test]
    fn formats_perf_units_like_task_manager() {
        assert_eq!(format_mhz(2500), "2.50 GHz");
        assert_eq!(format_mhz(0), "—");
        assert_eq!(format_uptime(3725), "01:02:05");
        assert_eq!(format_uptime(90_061), "1 天 01:01:01");
        assert_eq!(
            format_memory_pair(14 * 1024 * 1024 * 1024, 64 * 1024 * 1024 * 1024),
            "14.0/64.0 GB"
        );
        assert_eq!(format_net_rate(1_000_000.0 / 8.0), "1.0 Mbps");
        assert_eq!(format_net_rate(0.0), "0 Mbps");
        assert_eq!(format_net_rate_compact(1500), "1.5 K");
        assert_eq!(format_net_rate_compact(2_500_000), "2.5 M");
        assert_eq!(format_net_rate_compact(512), "512");
        assert_eq!(format_link_speed(1_200_000_000), "1.2 Gbps");
        assert_eq!(format_link_speed(0), "—");
    }

    #[test]
    fn formats_memory_hardware_specs_like_task_manager() {
        assert_eq!(format_memory_speed(5600), "5600 MT/s");
        assert_eq!(format_memory_speed(0), "—");
        assert_eq!(format_memory_slots(2, 2), "2/2");
        assert_eq!(format_memory_slots(3, 2), "2/2");
        assert_eq!(format_memory_slots(0, 0), "—");
        assert_eq!(format_memory_form_factor("SODIMM"), "SODIMM");
        assert_eq!(format_memory_form_factor("  "), "—");
        assert_eq!(format_hardware_reserved(None), "—");
        assert_eq!(format_hardware_reserved(Some(884_969_472)), "844 MB");
        assert_eq!(format_hardware_reserved(Some(0)), "0 MB");
        assert_eq!(
            format_hardware_reserved(Some(2 * 1024 * 1024 * 1024)),
            "2.0 GB"
        );
    }

    #[test]
    fn network_chart_range_has_sane_floor_and_headroom() {
        let mut a = zero_history();
        let b = zero_history();
        assert_eq!(dynamic_net_max(&[&a, &b]), 1_000_000.0);
        push_capped(&mut a, 2_000_000.0);
        assert!(dynamic_net_max(&[&a, &b]) >= 2_500_000.0);
    }
}
