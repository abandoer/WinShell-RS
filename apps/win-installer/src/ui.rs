//! Fluent 2 / Windows 11 inspired visual layer for the WinShell-RS installer.
//!
//! The UI keeps every automation-facing control (IDs 1001–1405) as hidden
//! native Win32 controls so the existing silent/GUI verification scripts keep
//! working, while the visible installer is painted as a modern card-based
//! surface with anti-aliased GDI+ shapes and ClearType GDI text.

use std::ptr::null_mut;

use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, DRAW_TEXT_FORMAT,
    DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, HBITMAP, HDC, HFONT, HGDIOBJ, PAINTSTRUCT, SRCCOPY,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::Graphics::GdiPlus::{
    FillModeWinding, GdipAddPathArc, GdipAddPathEllipse, GdipAddPathLine, GdipAddPathRectangle,
    GdipClosePathFigure, GdipCreateFromHDC, GdipCreateLineBrushFromRect, GdipCreatePath,
    GdipCreatePathGradientFromPath, GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush,
    GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawPath, GdipFillEllipse, GdipFillPath,
    GdipFillPolygon2, GdipFlush, GdipRestoreGraphics, GdipRotateWorldTransform, GdipSaveGraphics,
    GdipScaleWorldTransform, GdipSetClipPath, GdipSetPathGradientCenterColor,
    GdipSetPathGradientCenterPoint, GdipSetPathGradientSurroundColorsWithCount, GdipSetPenEndCap,
    GdipSetPenLineJoin, GdipSetPenStartCap, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipTranslateWorldTransform, GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics,
    GpLineGradient, GpPath, GpPathGradient, GpPen, GpSolidFill, LineCapRound, LineJoinRound,
    LinearGradientModeForwardDiagonal, MatrixOrderAppend, PixelOffsetModeHighQuality, PointF,
    RectF, SmoothingModeAntiAlias, UnitPixel, WrapModeTile,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetDlgItem, SendMessageW};

// Automation-compatible control IDs (hidden native controls back the visuals).
pub const ID_TITLE: i32 = 1001;
pub const ID_SUBTITLE: i32 = 1002;
pub const ID_DIR_LABEL: i32 = 1003;
pub const ID_DIR_NOTE: i32 = 1004;
pub const ID_DIR_EDIT: i32 = 1010;
pub const ID_BROWSE: i32 = 1011;
#[allow(dead_code)]
pub const ID_GROUP_COMPONENTS: i32 = 1020;
#[allow(dead_code)]
pub const ID_GROUP_SHORTCUTS: i32 = 1030;
pub const ID_STATUS: i32 = 1300;
#[allow(dead_code)]
pub const ID_PROGRESS: i32 = 1301;
pub const ID_BTN_ALL: i32 = 1401;
pub const ID_BTN_CLEAR: i32 = 1402;
pub const ID_BTN_INSTALL: i32 = 1403;
pub const ID_BTN_CLOSE: i32 = 1404;
pub const ID_BTN_UNINSTALL: i32 = 1405;
pub const ID_TAKEOVER_SHELL: i32 = 1501;
pub const ID_TAKEOVER_FILES: i32 = 1502;
pub const ID_TAKEOVER_TASKMGR: i32 = 1503;
pub const ID_SERVICE_WSEARCH: i32 = 1511;
pub const ID_SERVICE_SYSMAIN: i32 = 1512;
pub const ID_SERVICE_DIAGTRACK: i32 = 1513;
pub const ID_SERVICE_WERSVC: i32 = 1514;

pub const COMPONENT_CHECK_IDS: [i32; 5] = [1101, 1102, 1103, 1104, 1105];
pub const COMPONENT_DESC_IDS: [i32; 5] = [1111, 1112, 1113, 1114, 1115];
pub const SERVICE_CHECK_IDS: [i32; 4] = [
    ID_SERVICE_WSEARCH,
    ID_SERVICE_SYSMAIN,
    ID_SERVICE_DIAGTRACK,
    ID_SERVICE_WERSVC,
];
pub const TAKEOVER_ROW_IDS: [i32; 7] = [
    ID_TAKEOVER_SHELL,
    ID_TAKEOVER_FILES,
    ID_TAKEOVER_TASKMGR,
    ID_SERVICE_WSEARCH,
    ID_SERVICE_SYSMAIN,
    ID_SERVICE_DIAGTRACK,
    ID_SERVICE_WERSVC,
];
pub const FOCUS_ORDER: [i32; 18] = [
    ID_BROWSE,
    1101,
    1102,
    1103,
    1104,
    1105,
    ID_TAKEOVER_SHELL,
    ID_TAKEOVER_FILES,
    ID_TAKEOVER_TASKMGR,
    ID_SERVICE_WSEARCH,
    ID_SERVICE_SYSMAIN,
    ID_SERVICE_DIAGTRACK,
    ID_SERVICE_WERSVC,
    ID_BTN_ALL,
    ID_BTN_CLEAR,
    ID_BTN_UNINSTALL,
    ID_BTN_INSTALL,
    ID_BTN_CLOSE,
];

const BM_GETCHECK_MSG: u32 = 0x00F0;
const BST_CHECKED: isize = 1;

pub const APP_TITLE_DISPLAY: &str = concat!("WinShell-RS 安装器 v", env!("CARGO_PKG_VERSION"));

fn component_title_en(tag: &str) -> &'static str {
    match tag {
        "files" => "File Explorer",
        "taskmgr" => "Task Manager",
        "start" => "Start menu",
        "host" => "Desktop & taskbar shell",
        _ => "Advanced takeover & recovery tools",
    }
}
fn component_desc_en(tag: &str) -> &'static str {
    match tag {
        "files" => "This PC, Recycle Bin, tabs, details pane and full file operations",
        "taskmgr" => "8 pages including processes, performance, startup apps, users and services",
        "start" => "Search, pinned tiles, recommended, all apps and Win key launch",
        "host" => "Includes File Explorer, Start menu and shell helper/recovery tools",
        _ => {
            "Task Manager takeover, shell routing and one-click recovery scripts (does not change the system automatically)"
        }
    }
}

pub fn initial_status() -> &'static str {
    win_locale::t(
        "勾选组件后点击“开始安装”；下方系统接管项默认全选，可逐项调整，卸载时自动恢复。",
        "Select components and click Install now; takeover items below are all selected by default and can be toggled individually, and are restored on uninstall.",
    )
}
pub struct ComponentCopy {
    pub title: &'static str,
    pub desc: &'static str,
    pub tag: &'static str,
}

pub const COMPONENT_COPY: [ComponentCopy; 5] = [
    ComponentCopy {
        title: "文件资源管理器",
        desc: "此电脑、回收站、多标签、详细信息与完整文件操作",
        tag: "files",
    },
    ComponentCopy {
        title: "任务管理器",
        desc: "进程、性能、启动应用、用户、服务等 8 个页面",
        tag: "taskmgr",
    },
    ComponentCopy {
        title: "开始菜单",
        desc: "搜索、固定磁贴、推荐、全部应用、Win 键唤起",
        tag: "start",
    },
    ComponentCopy {
        title: "桌面与任务栏外壳",
        desc: "包含文件资源管理器、开始菜单与 Shell 辅助/恢复工具",
        tag: "host",
    },
    ComponentCopy {
        title: "高级接管与恢复工具",
        desc: "任务管理器接管、Shell 分流与一键恢复脚本（不自动改系统）",
        tag: "tools",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Success,
    Error,
}

pub struct UiState {
    pub status: String,
    pub status_kind: StatusKind,
    pub progress: f32,
    pub hover: Option<i32>,
    pub pressed: Option<i32>,
    pub focus: Option<i32>,
    pub scale: f32,
    pub busy: bool,
    pub mouse_tracked: bool,
    pub edit_font: HFONT,
    pub frame_cache: Option<FrameCache>,
    pub fonts: Option<Fonts>,
}

/// Cached off-screen rendering of all state-independent shapes (background
/// glows, cards, shadows, header icon, static badges). Hover/focus repaints
/// blit this layer and only draw dynamic controls on top, keeping a frame well
/// under the 60 fps budget on modest hardware.
pub struct FrameCache {
    dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    w: i32,
    h: i32,
    scale: f32,
}

impl Drop for FrameCache {
    fn drop(&mut self) {
        if !self.dc.is_invalid() {
            unsafe {
                if !self.old_bmp.is_invalid() {
                    let _ = SelectObject(self.dc, self.old_bmp);
                }
                if !self.bmp.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(self.bmp.0));
                }
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    fn right(self) -> f32 {
        self.x + self.w
    }

    fn bottom(self) -> f32 {
        self.y + self.h
    }
}

pub struct Layout {
    pub lw: f32,
    pub lh: f32,
    pub dir_card: Rect,
    pub dir_label: Rect,
    pub dir_hint: Rect,
    pub dir_field: Rect,
    pub dir_edit: Rect,
    pub browse_btn: Rect,
    pub comp_card: Rect,
    pub comp_rows: [Rect; 5],
    pub shortcut_card: Rect,
    pub desktop_row: Rect,
    pub start_row: Rect,
    pub info_card: Rect,
    pub takeover_card: Rect,
    pub takeover_rows: [Rect; 7],
    pub status_card: Rect,
    pub progress_track: Rect,
    pub all_btn: Rect,
    pub clear_btn: Rect,
    pub uninstall_btn: Rect,
    pub install_btn: Rect,
    pub close_btn: Rect,
}

pub fn layout(lw: f32, lh: f32) -> Layout {
    let m = 24.0;
    let cw = (lw - 2.0 * m).max(520.0);
    let dir_card = Rect::new(m, 82.0, cw, 82.0);
    let inner_x = m + 18.0;
    let inner_w = cw - 36.0;
    let field_w = (inner_w - 78.0 - 8.0).max(120.0);
    // Field row sits 36px below the card top (title row ends at +29px) and
    // keeps a 12px bottom padding inside the 82px card. Previously y=133
    // overflowed the card bottom by 3px and made the input/browse row look
    // misaligned against the card edge.
    let dir_field = Rect::new(inner_x, dir_card.y + 36.0, field_w, 34.0);
    let dir_edit = Rect::new(
        dir_field.x + 3.0,
        dir_field.y + 3.0,
        dir_field.w - 6.0,
        dir_field.h - 6.0,
    );
    let browse_btn = Rect::new(inner_x + field_w + 8.0, dir_field.y, 78.0, dir_field.h);

    let main_top = 176.0;
    let btn_y = lh - 18.0 - 36.0;
    let status_card = Rect::new(m, btn_y - 12.0 - 64.0, cw, 64.0);
    let list_bottom = status_card.y - 14.0;
    let takeover_h = 220.0;
    let takeover_card = Rect::new(m, list_bottom - takeover_h, cw, takeover_h);
    let takeover_x = takeover_card.x + 14.0;
    let takeover_w = takeover_card.w - 28.0;
    let takeover_top = takeover_card.y + 38.0;
    let takeover_row_h = 24.0;
    let takeover_row_gap = 1.0;
    let mut takeover_rows = [Rect::default(); 7];
    for (i, slot) in takeover_rows.iter_mut().enumerate() {
        *slot = Rect::new(
            takeover_x,
            takeover_top + i as f32 * (takeover_row_h + takeover_row_gap),
            takeover_w,
            takeover_row_h,
        );
    }
    let main_bottom = takeover_card.y - 12.0;
    let main_h = (main_bottom - main_top).max(286.0);

    let right_w = 230.0;
    let gap = 14.0;
    let left_w = cw - right_w - gap;
    let right_x = m + left_w + gap;
    let comp_card = Rect::new(m, main_top, left_w, main_h);

    let row_gap = 4.0;
    let row_x = comp_card.x + 14.0;
    let row_w = comp_card.w - 28.0;
    let rows_top = comp_card.y + 44.0;
    let row_h = ((comp_card.bottom() - rows_top - 10.0 - 4.0 * row_gap) / 5.0).clamp(44.0, 54.0);
    let mut comp_rows = [Rect::default(); 5];
    for (i, slot) in comp_rows.iter_mut().enumerate() {
        *slot = Rect::new(row_x, rows_top + i as f32 * (row_h + row_gap), row_w, row_h);
    }

    let shortcut_card = Rect::new(right_x, main_top, right_w, 140.0);
    let desktop_row = Rect::new(right_x + 10.0, shortcut_card.y + 44.0, right_w - 20.0, 38.0);
    let start_row = Rect::new(right_x + 10.0, shortcut_card.y + 84.0, right_w - 20.0, 38.0);
    let info_y = shortcut_card.bottom() + 12.0;
    let info_card = Rect::new(right_x, info_y, right_w, (main_bottom - info_y).max(110.0));

    let progress_track = Rect::new(
        status_card.x + 18.0,
        status_card.y + status_card.h - 15.0,
        status_card.w - 36.0,
        6.0,
    );

    let close_btn = Rect::new(lw - m - 68.0, btn_y, 68.0, 36.0);
    let install_btn = Rect::new(close_btn.x - 10.0 - 116.0, btn_y, 116.0, 36.0);
    let uninstall_btn = Rect::new(install_btn.x - 10.0 - 128.0, btn_y, 128.0, 36.0);
    let all_btn = Rect::new(m, btn_y, 68.0, 36.0);
    let clear_btn = Rect::new(m + 74.0, btn_y, 86.0, 36.0);

    Layout {
        lw,
        lh,
        dir_card,
        dir_label: Rect::new(inner_x, dir_card.y + 9.0, 220.0, 20.0),
        dir_hint: Rect::new(dir_card.right() - 226.0, dir_card.y + 10.0, 208.0, 18.0),
        dir_field,
        dir_edit,
        browse_btn,
        comp_card,
        comp_rows,
        shortcut_card,
        desktop_row,
        start_row,
        info_card,
        takeover_card,
        takeover_rows,
        status_card,
        progress_track,
        all_btn,
        clear_btn,
        uninstall_btn,
        install_btn,
        close_btn,
    }
}

pub fn layout_for_window(hwnd: HWND, scale: f32) -> (Layout, f32, f32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let pw = (rc.right - rc.left).max(1) as f32;
    let ph = (rc.bottom - rc.top).max(1) as f32;
    let s = scale.max(1.0);
    (layout(pw / s, ph / s), pw, ph)
}

pub fn make_edit_font(scale: f32) -> HFONT {
    let face: Vec<u16> = win_locale::ui_font_family()
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        CreateFontW(
            -((12.5 * scale).round() as i32),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
            0,
            windows::core::PCWSTR(face.as_ptr()),
        )
    }
}

pub fn control_enabled(hwnd: HWND, id: i32) -> bool {
    unsafe {
        match GetDlgItem(Some(hwnd), id) {
            Ok(h) if !h.0.is_null() => IsWindowEnabled(h).as_bool(),
            _ => false,
        }
    }
}

fn control_checked(hwnd: HWND, id: i32) -> bool {
    unsafe {
        match GetDlgItem(Some(hwnd), id) {
            Ok(h) if !h.0.is_null() => {
                SendMessageW(h, BM_GETCHECK_MSG, None, None).0 == BST_CHECKED
            }
            _ => false,
        }
    }
}

pub fn hit_test(hwnd: HWND, lw: f32, lh: f32, px: f32, py: f32) -> Option<i32> {
    let l = layout(lw, lh);
    for (i, rect) in l.comp_rows.iter().enumerate() {
        if rect.contains(px, py) {
            return Some(COMPONENT_CHECK_IDS[i]);
        }
    }
    if l.browse_btn.contains(px, py) {
        return Some(ID_BROWSE);
    }
    for (i, rect) in l.takeover_rows.iter().enumerate() {
        if rect.contains(px, py) {
            return Some(TAKEOVER_ROW_IDS[i]);
        }
    }
    for (id, rect) in [
        (ID_BTN_ALL, l.all_btn),
        (ID_BTN_CLEAR, l.clear_btn),
        (ID_BTN_UNINSTALL, l.uninstall_btn),
        (ID_BTN_INSTALL, l.install_btn),
        (ID_BTN_CLOSE, l.close_btn),
    ] {
        if rect.contains(px, py) {
            return Some(id);
        }
    }
    if l.dir_field.contains(px, py) {
        return Some(ID_DIR_EDIT);
    }
    let _ = hwnd;
    None
}

// ---------------------------------------------------------------------------
// Colour and GDI+ helpers
// ---------------------------------------------------------------------------

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | rgb(r, g, b)
}

fn gdip_create_path() -> *mut GpPath {
    let mut p: *mut GpPath = null_mut();
    unsafe {
        let _ = GdipCreatePath(FillModeWinding, &mut p);
    }
    p
}

fn round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let p = gdip_create_path();
    let w = w.max(0.5);
    let h = h.max(0.5);
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    unsafe {
        if r <= 0.05 {
            let _ = GdipAddPathRectangle(p, x, y, w, h);
            return p;
        }
        let _ = GdipAddPathLine(p, x + r, y, x + w - r, y);
        let _ = GdipAddPathArc(p, x + w - 2.0 * r, y, 2.0 * r, 2.0 * r, -90.0, 90.0);
        let _ = GdipAddPathLine(p, x + w, y + r, x + w, y + h - r);
        let _ = GdipAddPathArc(
            p,
            x + w - 2.0 * r,
            y + h - 2.0 * r,
            2.0 * r,
            2.0 * r,
            0.0,
            90.0,
        );
        let _ = GdipAddPathLine(p, x + w - r, y + h, x + r, y + h);
        let _ = GdipAddPathArc(p, x, y + h - 2.0 * r, 2.0 * r, 2.0 * r, 90.0, 90.0);
        let _ = GdipAddPathLine(p, x, y + h - r, x, y + r);
        let _ = GdipAddPathArc(p, x, y, 2.0 * r, 2.0 * r, 180.0, 90.0);
        let _ = GdipClosePathFigure(p);
    }
    p
}

fn fill_path(g: *mut GpGraphics, p: *mut GpPath, color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    unsafe {
        let _ = GdipCreateSolidFill(color, &mut brush);
        if !brush.is_null() {
            let _ = GdipFillPath(g, brush as *mut GpBrush, p);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
    }
}

fn stroke_path(g: *mut GpGraphics, p: *mut GpPath, color: u32, width: f32) {
    let mut pen: *mut GpPen = null_mut();
    unsafe {
        let _ = GdipCreatePen1(color, width, UnitPixel, &mut pen);
        if !pen.is_null() {
            let _ = GdipSetPenStartCap(pen, LineCapRound);
            let _ = GdipSetPenEndCap(pen, LineCapRound);
            let _ = GdipSetPenLineJoin(pen, LineJoinRound);
            let _ = GdipDrawPath(g, pen, p);
            let _ = GdipDeletePen(pen);
        }
    }
}

fn fill_round_rect(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
    let p = round_rect_path(x, y, w, h, r);
    fill_path(g, p, color);
    unsafe {
        let _ = GdipDeletePath(p);
    }
}

#[allow(clippy::too_many_arguments)]
fn stroke_round_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
    width: f32,
) {
    let p = round_rect_path(x, y, w, h, r);
    stroke_path(g, p, color, width);
    unsafe {
        let _ = GdipDeletePath(p);
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_round_rect_gradient(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    c1: u32,
    c2: u32,
    mode: windows::Win32::Graphics::GdiPlus::LinearGradientMode,
) {
    let p = round_rect_path(x, y, w, h, r);
    let rect = RectF {
        X: x,
        Y: y,
        Width: w,
        Height: h,
    };
    let mut brush: *mut GpLineGradient = null_mut();
    unsafe {
        let _ = GdipCreateLineBrushFromRect(&rect, c1, c2, mode, WrapModeTile, &mut brush);
        if !brush.is_null() {
            let _ = GdipFillPath(g, brush as *mut GpBrush, p);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
        let _ = GdipDeletePath(p);
    }
}

fn fill_circle(g: *mut GpGraphics, x: f32, y: f32, d: f32, color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    unsafe {
        let _ = GdipCreateSolidFill(color, &mut brush);
        if !brush.is_null() {
            let _ = GdipFillEllipse(g, brush as *mut GpBrush, x, y, d, d);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
    }
}

fn fill_radial_glow(
    g: *mut GpGraphics,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    center: u32,
    edge: u32,
) {
    let p = gdip_create_path();
    unsafe {
        let _ = GdipAddPathEllipse(p, cx - rx, cy - ry, 2.0 * rx, 2.0 * ry);
    }
    let mut brush: *mut GpPathGradient = null_mut();
    unsafe {
        let _ = GdipCreatePathGradientFromPath(p, &mut brush);
        if !brush.is_null() {
            let point = PointF { X: cx, Y: cy };
            let _ = GdipSetPathGradientCenterPoint(brush, &point);
            let _ = GdipSetPathGradientCenterColor(brush, center);
            let colors = [edge];
            let mut count = 1i32;
            let _ = GdipSetPathGradientSurroundColorsWithCount(brush, colors.as_ptr(), &mut count);
            let _ = GdipFillPath(g, brush as *mut GpBrush, p);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
        let _ = GdipDeletePath(p);
    }
}

fn stroke_line(g: *mut GpGraphics, color: u32, width: f32, x1: f32, y1: f32, x2: f32, y2: f32) {
    let p = gdip_create_path();
    unsafe {
        let _ = GdipAddPathLine(p, x1, y1, x2, y2);
    }
    stroke_path(g, p, color, width);
    unsafe {
        let _ = GdipDeletePath(p);
    }
}

fn fill_polygon(g: *mut GpGraphics, pts: &[PointF], color: u32) {
    let mut brush: *mut GpSolidFill = null_mut();
    unsafe {
        let _ = GdipCreateSolidFill(color, &mut brush);
        if !brush.is_null() {
            let _ = GdipFillPolygon2(g, brush as *mut GpBrush, pts.as_ptr(), pts.len() as i32);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
    }
}

fn soft_shadow(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32) {
    for (grow, dy, alpha) in [(5.0, 3.0, 9u8), (3.0, 2.0, 12u8), (1.5, 1.0, 14u8)] {
        fill_round_rect(
            g,
            x - grow,
            y + dy,
            w + grow * 2.0,
            h + grow * 2.0,
            r + grow,
            argb(alpha, 20, 42, 78),
        );
    }
}

fn card(g: *mut GpGraphics, rect: Rect, r: f32) {
    soft_shadow(g, rect.x, rect.y, rect.w, rect.h, r);
    fill_round_rect(
        g,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        r,
        argb(255, 255, 255, 255),
    );
    stroke_round_rect(
        g,
        rect.x + 0.5,
        rect.y + 0.5,
        rect.w - 1.0,
        rect.h - 1.0,
        r,
        argb(255, 223, 231, 241),
        1.0,
    );
}

// ---------------------------------------------------------------------------
// Original app icon drawn as vector (matches assets/winshell-installer.ico)
// ---------------------------------------------------------------------------

fn draw_app_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32) {
    let tile = round_rect_path(x, y, size, size, size * 0.225);
    let rect = RectF {
        X: x,
        Y: y,
        Width: size,
        Height: size,
    };
    let mut brush: *mut GpLineGradient = null_mut();
    unsafe {
        let _ = GdipCreateLineBrushFromRect(
            &rect,
            argb(255, 37, 121, 231),
            argb(255, 10, 55, 150),
            LinearGradientModeForwardDiagonal,
            WrapModeTile,
            &mut brush,
        );
        if !brush.is_null() {
            let _ = GdipFillPath(g, brush as *mut GpBrush, tile);
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
        let mut state = 0u32;
        let _ = GdipSaveGraphics(g, &mut state);
        let _ = GdipSetClipPath(
            g,
            tile,
            windows::Win32::Graphics::GdiPlus::CombineModeReplace,
        );
        fill_radial_glow(
            g,
            x + size * 0.25,
            y + size * 0.22,
            size * 0.55,
            size * 0.55,
            argb(110, 96, 212, 255),
            argb(0, 96, 212, 255),
        );
        let _ = GdipRestoreGraphics(g, state);
        let _ = GdipDeletePath(tile);
    }

    let pane = |g: *mut GpGraphics,
                cx: f32,
                cy: f32,
                w: f32,
                h: f32,
                angle: f32,
                fill: u32,
                stroke: u32| {
        let mut st = 0u32;
        unsafe {
            let _ = GdipSaveGraphics(g, &mut st);
            let _ = GdipTranslateWorldTransform(g, cx, cy, MatrixOrderAppend);
            let _ = GdipRotateWorldTransform(g, angle, MatrixOrderAppend);
        }
        fill_round_rect(g, -w * 0.5, -h * 0.5, w, h, w * 0.21, fill);
        stroke_round_rect(
            g,
            -w * 0.5,
            -h * 0.5,
            w,
            h,
            w * 0.21,
            stroke,
            (size * 0.018).max(0.7),
        );
        unsafe {
            let _ = GdipRestoreGraphics(g, st);
        }
    };
    pane(
        g,
        x + size * 0.42,
        y + size * 0.54,
        size * 0.36,
        size * 0.45,
        14.0,
        argb(42, 255, 255, 255),
        argb(95, 255, 255, 255),
    );
    pane(
        g,
        x + size * 0.49,
        y + size * 0.525,
        size * 0.38,
        size * 0.46,
        4.5,
        argb(96, 255, 255, 255),
        argb(150, 255, 255, 255),
    );

    // Front pane (solid, slightly tilted) with a minimal Fluent accent glyph.
    let mut st = 0u32;
    unsafe {
        let _ = GdipSaveGraphics(g, &mut st);
        let _ =
            GdipTranslateWorldTransform(g, x + size * 0.57, y + size * 0.565, MatrixOrderAppend);
        let _ = GdipRotateWorldTransform(g, -7.0, MatrixOrderAppend);
    }
    let fw = size * 0.385;
    let fh = size * 0.455;
    fill_round_rect(
        g,
        -fw * 0.5 + 1.3,
        -fh * 0.5 + 2.2,
        fw,
        fh,
        fw * 0.21,
        argb(52, 2, 22, 72),
    );
    fill_round_rect(
        g,
        -fw * 0.5,
        -fh * 0.5,
        fw,
        fh,
        fw * 0.21,
        argb(255, 250, 253, 255),
    );
    stroke_round_rect(
        g,
        -fw * 0.5,
        -fh * 0.5,
        fw,
        fh,
        fw * 0.21,
        argb(170, 255, 255, 255),
        (size * 0.014).max(0.6),
    );
    fill_round_rect_gradient(
        g,
        -fw * 0.29,
        -fh * 0.29,
        fw * 0.43,
        fh * 0.085,
        fh * 0.042,
        argb(255, 34, 120, 232),
        argb(255, 13, 86, 194),
        LinearGradientModeForwardDiagonal,
    );
    fill_round_rect(
        g,
        -fw * 0.29,
        -fh * 0.10,
        fw * 0.54,
        fh * 0.048,
        fh * 0.024,
        argb(255, 201, 219, 242),
    );
    fill_round_rect(
        g,
        -fw * 0.29,
        fh * 0.01,
        fw * 0.39,
        fh * 0.048,
        fh * 0.024,
        argb(255, 218, 231, 247),
    );
    unsafe {
        let _ = GdipRestoreGraphics(g, st);
    }

    // Warm four-point spark at the upper-right.
    let cx = x + size * 0.735;
    let cy = y + size * 0.29;
    let r = size * 0.115;
    let k = r * 0.22;
    let pts = [
        PointF { X: cx, Y: cy - r },
        PointF {
            X: cx + k,
            Y: cy - k,
        },
        PointF { X: cx + r, Y: cy },
        PointF {
            X: cx + k,
            Y: cy + k,
        },
        PointF { X: cx, Y: cy + r },
        PointF {
            X: cx - k,
            Y: cy + k,
        },
        PointF { X: cx - r, Y: cy },
        PointF {
            X: cx - k,
            Y: cy - k,
        },
    ];
    fill_polygon(g, &pts, argb(255, 252, 155, 53));
    fill_polygon(
        g,
        &[
            PointF { X: cx, Y: cy - r },
            PointF {
                X: cx + k,
                Y: cy - k,
            },
            PointF { X: cx + r, Y: cy },
            PointF {
                X: cx + k,
                Y: cy + k,
            },
            PointF { X: cx, Y: cy + r },
            PointF {
                X: cx - r * 0.32,
                Y: cy,
            },
            PointF {
                X: cx - k,
                Y: cy - k,
            },
        ],
        argb(255, 255, 200, 92),
    );
    fill_circle(
        g,
        cx - r * 0.63,
        cy - r * 0.92,
        r * 0.25,
        argb(215, 255, 255, 255),
    );
}

fn draw_shield_badge(g: *mut GpGraphics, x: f32, y: f32, size: f32) {
    fill_round_rect_gradient(
        g,
        x,
        y,
        size,
        size,
        size * 0.3,
        argb(255, 47, 132, 236),
        argb(255, 13, 83, 190),
        LinearGradientModeForwardDiagonal,
    );
    let pts = [
        PointF {
            X: x + size * 0.50,
            Y: y + size * 0.15,
        },
        PointF {
            X: x + size * 0.77,
            Y: y + size * 0.24,
        },
        PointF {
            X: x + size * 0.74,
            Y: y + size * 0.58,
        },
        PointF {
            X: x + size * 0.50,
            Y: y + size * 0.86,
        },
        PointF {
            X: x + size * 0.26,
            Y: y + size * 0.58,
        },
        PointF {
            X: x + size * 0.23,
            Y: y + size * 0.24,
        },
    ];
    fill_polygon(g, &pts, argb(245, 255, 255, 255));
    let check = gdip_create_path();
    unsafe {
        let _ = GdipAddPathLine(
            check,
            x + size * 0.36,
            y + size * 0.50,
            x + size * 0.47,
            y + size * 0.61,
        );
        let _ = GdipAddPathLine(
            check,
            x + size * 0.47,
            y + size * 0.61,
            x + size * 0.66,
            y + size * 0.39,
        );
    }
    stroke_path(g, check, argb(255, 14, 89, 196), (size * 0.095).max(1.2));
    unsafe {
        let _ = GdipDeletePath(check);
    }
}

fn draw_check_mark(g: *mut GpGraphics, x: f32, y: f32, size: f32, color: u32, width: f32) {
    let p = gdip_create_path();
    unsafe {
        let _ = GdipAddPathLine(
            p,
            x + size * 0.22,
            y + size * 0.52,
            x + size * 0.42,
            y + size * 0.72,
        );
        let _ = GdipAddPathLine(
            p,
            x + size * 0.42,
            y + size * 0.72,
            x + size * 0.79,
            y + size * 0.29,
        );
    }
    stroke_path(g, p, color, width);
    unsafe {
        let _ = GdipDeletePath(p);
    }
}

// ---------------------------------------------------------------------------
// Fonts and text helpers
// ---------------------------------------------------------------------------

pub struct Fonts {
    scale: f32,
    title: HFONT,
    subtitle: HFONT,
    section: HFONT,
    row_title: HFONT,
    row_desc: HFONT,
    button: HFONT,
    button_bold: HFONT,
    small: HFONT,
    small_bold: HFONT,
    status: HFONT,
    info_title: HFONT,
    info_body: HFONT,
    pill: HFONT,
}

impl Fonts {
    fn create(scale: f32) -> Self {
        let make = |px: f32, weight: i32, display: bool| -> HFONT {
            let _ = display;
            let face: Vec<u16> = win_locale::ui_font_family()
                .encode_utf16()
                .chain(Some(0))
                .collect();
            unsafe {
                CreateFontW(
                    -((px * scale).round() as i32),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    FONT_CHARSET(1),
                    FONT_OUTPUT_PRECISION(0),
                    FONT_CLIP_PRECISION(0),
                    FONT_QUALITY(5),
                    0,
                    windows::core::PCWSTR(face.as_ptr()),
                )
            }
        };
        Self {
            scale,
            title: make(25.0, 700, true),
            subtitle: make(12.0, 400, false),
            section: make(12.5, 600, false),
            row_title: make(12.5, 600, false),
            row_desc: make(10.5, 400, false),
            button: make(12.0, 600, false),
            button_bold: make(12.5, 700, false),
            small: make(10.0, 400, false),
            small_bold: make(10.0, 600, false),
            status: make(10.5, 400, false),
            info_title: make(11.0, 600, false),
            info_body: make(10.0, 400, false),
            pill: make(9.5, 600, false),
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [
            self.title,
            self.subtitle,
            self.section,
            self.row_title,
            self.row_desc,
            self.button,
            self.button_bold,
            self.small,
            self.small_bold,
            self.status,
            self.info_title,
            self.info_body,
            self.pill,
        ] {
            if !font.0.is_null() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
        }
    }
}

const TF_LEFT: u32 = 0;
const TF_CENTER: u32 = DT_CENTER.0;
const TF_RIGHT: u32 = DT_RIGHT.0;
const TF_VCENTER: u32 = DT_VCENTER.0;
const TF_SINGLE: u32 = DT_SINGLELINE.0;
const TF_WRAP: u32 = DT_WORDBREAK.0;
const TF_ELLIPSIS: u32 = DT_END_ELLIPSIS.0;
const TF_NOPREFIX: u32 = DT_NOPREFIX.0;

#[allow(clippy::too_many_arguments)]
fn text(
    hdc: HDC,
    scale: f32,
    font: HFONT,
    value: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: (u8, u8, u8),
    flags: u32,
) {
    let mut wide: Vec<u16> = value.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    unsafe {
        SelectObject(hdc, HGDIOBJ(font.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, COLORREF(rgb(color.0, color.1, color.2)));
        let mut rc = RECT {
            left: (x * scale).round() as i32,
            top: (y * scale).round() as i32,
            right: ((x + w) * scale).round() as i32,
            bottom: ((y + h) * scale).round() as i32,
        };
        let _ = DrawTextW(
            hdc,
            &mut wide,
            &mut rc,
            DRAW_TEXT_FORMAT(flags | TF_NOPREFIX),
        );
    }
}

// ---------------------------------------------------------------------------
// Startup / shutdown + full paint
// ---------------------------------------------------------------------------

pub fn gdiplus_startup() -> usize {
    let input = GdiplusStartupInput {
        GdiplusVersion: 1,
        DebugEventCallback: 0,
        SuppressBackgroundThread: false.into(),
        SuppressExternalCodecs: false.into(),
    };
    let mut token = 0usize;
    unsafe {
        let _ = GdiplusStartup(&mut token, &input, null_mut());
    }
    token
}

pub fn gdiplus_shutdown(token: usize) {
    if token != 0 {
        unsafe {
            windows::Win32::Graphics::GdiPlus::GdiplusShutdown(token);
        }
    }
}

pub fn scale_from_dpi(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    }
}

pub fn current_scale(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    scale_from_dpi(dpi)
}

/// Physical-pixel rectangle for the borderless directory EDIT at a given DPI scale.
pub fn scaled_edit_rect(layout: &Layout, scale: f32) -> (i32, i32, i32, i32) {
    let scale = scale.clamp(1.0, 3.0);
    let x = (layout.dir_edit.x * scale).round() as i32;
    let y = (layout.dir_edit.y * scale).round() as i32;
    let w = (layout.dir_edit.w * scale).round() as i32;
    let h = (layout.dir_edit.h * scale).round() as i32;
    (x, y, w.max(10), h.max(10))
}

pub fn paint(hwnd: HWND, state: &mut UiState) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let cw = (rc.right - rc.left).max(0);
        let ch = (rc.bottom - rc.top).max(0);
        if cw == 0 || ch == 0 {
            let _ = EndPaint(hwnd, &ps);
            return;
        }
        let pw = cw as f32;
        let ph = ch as f32;
        let scale = state.scale.max(1.0);
        let lw = pw / scale;
        let lh = ph / scale;
        let l = layout(lw, lh);

        let checked = [
            control_checked(hwnd, COMPONENT_CHECK_IDS[0]),
            control_checked(hwnd, COMPONENT_CHECK_IDS[1]),
            control_checked(hwnd, COMPONENT_CHECK_IDS[2]),
            control_checked(hwnd, COMPONENT_CHECK_IDS[3]),
            control_checked(hwnd, COMPONENT_CHECK_IDS[4]),
        ];
        let mut takeover_checked = [false; 7];
        for (index, id) in TAKEOVER_ROW_IDS.iter().enumerate() {
            takeover_checked[index] = control_checked(hwnd, *id);
        }
        let enabled = |id: i32| control_enabled(hwnd, id);
        let focused_window = GetFocus();
        let focus_parent = focused_window == hwnd || focused_window.0.is_null();
        let focus_id = if focus_parent { state.focus } else { None };
        let edit_hwnd = GetDlgItem(Some(hwnd), ID_DIR_EDIT).unwrap_or_default();
        let edit_focused = !edit_hwnd.0.is_null() && focused_window == edit_hwnd;
        let edit_enabled = !edit_hwnd.0.is_null() && IsWindowEnabled(edit_hwnd).as_bool();
        let kind = state.status_kind;

        // Compose the whole frame off-screen and present it in one BitBlt.
        // Drawing the many GDI+ shapes directly to the window DC meant even a
        // single hover/focus invalidation visibly flashed and appeared to
        // reload the interface.
        let mem_dc = CreateCompatibleDC(Some(hdc));
        let mem_bmp = if !mem_dc.is_invalid() {
            CreateCompatibleBitmap(hdc, cw, ch)
        } else {
            HBITMAP::default()
        };
        let buffered = !mem_dc.is_invalid() && !mem_bmp.is_invalid();
        let old_bmp = if buffered {
            SelectObject(mem_dc, HGDIOBJ(mem_bmp.0))
        } else {
            HGDIOBJ::default()
        };
        let target = if buffered { mem_dc } else { hdc };

        let cache_dc = ensure_static_cache(state, hdc, cw, ch, scale);
        if !cache_dc.is_invalid() {
            let _ = BitBlt(target, 0, 0, cw, ch, Some(cache_dc), 0, 0, SRCCOPY);
        }

        let mut g: *mut GpGraphics = null_mut();
        let _ = GdipCreateFromHDC(target, &mut g);
        if !g.is_null() {
            let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            let _ = GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
            let _ = GdipScaleWorldTransform(g, scale, scale, MatrixOrderAppend);
            if cache_dc.is_invalid() {
                paint_static_shapes(g, &l);
            }
            paint_dynamic_shapes(
                g,
                state,
                &l,
                &checked,
                &takeover_checked,
                focus_id,
                edit_focused,
                edit_enabled,
                &enabled,
            );
            let _ = GdipFlush(g, windows::Win32::Graphics::GdiPlus::FlushIntentionSync);
            let _ = GdipDeleteGraphics(g);
        }

        let rebuild_fonts = match state.fonts.as_ref() {
            Some(cached) => (cached.scale - scale).abs() > 0.001,
            None => true,
        };
        if rebuild_fonts {
            state.fonts = Some(Fonts::create(scale));
        }
        let Some(fonts) = state.fonts.as_ref() else {
            let _ = EndPaint(hwnd, &ps);
            return;
        };
        paint_text(
            target,
            state,
            &l,
            fonts,
            scale,
            &checked,
            &takeover_checked,
            focus_id,
            edit_focused,
            edit_enabled,
            &enabled,
            kind,
        );
        if buffered {
            let _ = BitBlt(hdc, 0, 0, cw, ch, Some(mem_dc), 0, 0, SRCCOPY);
            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(HGDIOBJ(mem_bmp.0));
        }
        if !mem_dc.is_invalid() {
            let _ = DeleteDC(mem_dc);
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

fn ensure_static_cache(state: &mut UiState, ref_hdc: HDC, cw: i32, ch: i32, scale: f32) -> HDC {
    if let Some(cache) = state.frame_cache.as_ref()
        && cache.w == cw
        && cache.h == ch
        && (cache.scale - scale).abs() < 0.001
    {
        return cache.dc;
    }
    state.frame_cache = None;
    let dc = unsafe { CreateCompatibleDC(Some(ref_hdc)) };
    if dc.is_invalid() {
        return HDC::default();
    }
    let bmp = unsafe { CreateCompatibleBitmap(ref_hdc, cw, ch) };
    if bmp.is_invalid() {
        let _ = unsafe { DeleteDC(dc) };
        return HDC::default();
    }
    let old_bmp = unsafe { SelectObject(dc, HGDIOBJ(bmp.0)) };
    let l = layout(cw as f32 / scale, ch as f32 / scale);
    let mut g: *mut GpGraphics = null_mut();
    let _ = unsafe { GdipCreateFromHDC(dc, &mut g) };
    if g.is_null() {
        unsafe {
            let _ = SelectObject(dc, old_bmp);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(dc);
        }
        return HDC::default();
    }
    unsafe {
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let _ = GdipSetPixelOffsetMode(g, PixelOffsetModeHighQuality);
        let _ = GdipScaleWorldTransform(g, scale, scale, MatrixOrderAppend);
        paint_static_shapes(g, &l);
        let _ = GdipFlush(g, windows::Win32::Graphics::GdiPlus::FlushIntentionSync);
        let _ = GdipDeleteGraphics(g);
    }
    state.frame_cache = Some(FrameCache {
        dc,
        bmp,
        old_bmp,
        w: cw,
        h: ch,
        scale,
    });
    dc
}

fn paint_static_shapes(g: *mut GpGraphics, l: &Layout) {
    // Background: calm light neutral with gentle ambient Fluent glows.
    let bg = gdip_create_path();
    unsafe {
        let _ = GdipAddPathRectangle(bg, 0.0, 0.0, l.lw, l.lh);
    }
    fill_path(g, bg, argb(255, 243, 247, 252));
    unsafe {
        let _ = GdipDeletePath(bg);
    }
    fill_radial_glow(
        g,
        l.lw * 0.12,
        30.0,
        330.0,
        220.0,
        argb(95, 196, 224, 255),
        argb(0, 196, 224, 255),
    );
    fill_radial_glow(
        g,
        l.lw * 0.95,
        l.lh * 0.08,
        300.0,
        240.0,
        argb(85, 214, 205, 255),
        argb(0, 214, 205, 255),
    );
    fill_radial_glow(
        g,
        l.lw * 0.08,
        l.lh * 0.96,
        260.0,
        200.0,
        argb(65, 186, 240, 232),
        argb(0, 186, 240, 232),
    );

    // Header icon + subtle brand pill.
    draw_app_icon(g, 24.0, 16.0, 50.0);
    let pill_w = 118.0;
    let pill = Rect::new(l.lw - 24.0 - pill_w, 28.0, pill_w, 26.0);
    fill_round_rect(
        g,
        pill.x,
        pill.y,
        pill.w,
        pill.h,
        13.0,
        argb(205, 255, 255, 255),
    );
    stroke_round_rect(
        g,
        pill.x + 0.5,
        pill.y + 0.5,
        pill.w - 1.0,
        pill.h - 1.0,
        13.0,
        argb(235, 208, 222, 240),
        1.0,
    );
    fill_circle(
        g,
        pill.x + 12.0,
        pill.y + 10.0,
        6.0,
        argb(255, 32, 157, 102),
    );

    // Directory card (field, focus halo, and Browse button are dynamic).
    card(g, l.dir_card, 12.0);

    // Components card + rows.
    card(g, l.comp_card, 14.0);
    stroke_line(
        g,
        argb(255, 236, 241, 247),
        1.0,
        l.comp_card.x + 18.0,
        l.comp_card.y + 38.0,
        l.comp_card.right() - 18.0,
        l.comp_card.y + 38.0,
    );

    // Shortcuts card.
    card(g, l.shortcut_card, 14.0);
    stroke_line(
        g,
        argb(255, 236, 241, 247),
        1.0,
        l.shortcut_card.x + 18.0,
        l.shortcut_card.y + 38.0,
        l.shortcut_card.right() - 18.0,
        l.shortcut_card.y + 38.0,
    );

    // Restore point info card (soft blue gradient).
    soft_shadow(
        g,
        l.info_card.x,
        l.info_card.y,
        l.info_card.w,
        l.info_card.h,
        14.0,
    );
    fill_round_rect_gradient(
        g,
        l.info_card.x,
        l.info_card.y,
        l.info_card.w,
        l.info_card.h,
        14.0,
        argb(255, 232, 243, 255),
        argb(255, 244, 249, 255),
        LinearGradientModeForwardDiagonal,
    );
    stroke_round_rect(
        g,
        l.info_card.x + 0.5,
        l.info_card.y + 0.5,
        l.info_card.w - 1.0,
        l.info_card.h - 1.0,
        14.0,
        argb(255, 193, 219, 249),
        1.0,
    );
    draw_shield_badge(g, l.info_card.x + 16.0, l.info_card.y + 16.0, 30.0);
    let badge = Rect::new(
        l.info_card.x + 16.0,
        l.info_card.bottom() - 42.0,
        l.info_card.w - 32.0,
        26.0,
    );
    fill_round_rect(
        g,
        badge.x,
        badge.y,
        badge.w,
        badge.h,
        13.0,
        argb(120, 255, 255, 255),
    );

    // System takeover card (checkbox rows are dynamic).
    card(g, l.takeover_card, 14.0);
    stroke_line(
        g,
        argb(255, 236, 241, 247),
        1.0,
        l.takeover_card.x + 18.0,
        l.takeover_card.y + 34.0,
        l.takeover_card.right() - 18.0,
        l.takeover_card.y + 34.0,
    );

    // Status card + progress track (dot and progress fill are dynamic).
    card(g, l.status_card, 14.0);
    fill_round_rect(
        g,
        l.progress_track.x,
        l.progress_track.y,
        l.progress_track.w,
        l.progress_track.h,
        3.0,
        argb(255, 232, 238, 246),
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_dynamic_shapes(
    g: *mut GpGraphics,
    state: &UiState,
    l: &Layout,
    checked: &[bool; 5],
    takeover_checked: &[bool; 7],
    focus_id: Option<i32>,
    edit_focused: bool,
    edit_enabled: bool,
    enabled: &dyn Fn(i32) -> bool,
) {
    let kind = state.status_kind;

    // Directory field + Browse button.
    let field_border = if !edit_enabled {
        argb(255, 226, 232, 240)
    } else if edit_focused {
        argb(255, 24, 111, 210)
    } else {
        argb(255, 212, 223, 236)
    };
    let field_fill = if edit_enabled {
        argb(255, 255, 255, 255)
    } else {
        argb(255, 244, 247, 250)
    };
    if edit_focused && edit_enabled {
        for (grow, alpha) in [(5.0, 24u8), (3.0, 38u8)] {
            stroke_round_rect(
                g,
                l.dir_field.x - grow * 0.5,
                l.dir_field.y - grow * 0.5,
                l.dir_field.w + grow,
                l.dir_field.h + grow,
                8.0 + grow * 0.5,
                argb(alpha, 24, 111, 210),
                1.5,
            );
        }
    }
    fill_round_rect(
        g,
        l.dir_field.x,
        l.dir_field.y,
        l.dir_field.w,
        l.dir_field.h,
        8.0,
        field_fill,
    );
    stroke_round_rect(
        g,
        l.dir_field.x + 0.5,
        l.dir_field.y + 0.5,
        l.dir_field.w - 1.0,
        l.dir_field.h - 1.0,
        8.0,
        field_border,
        if edit_focused { 1.8 } else { 1.1 },
    );
    paint_button_shape(
        g,
        l.browse_btn,
        8.0,
        ButtonStyle::Secondary,
        enabled(ID_BROWSE),
        state.hover == Some(ID_BROWSE),
        state.pressed == Some(ID_BROWSE),
        focus_id == Some(ID_BROWSE),
    );

    // Component rows.
    for i in 0..5 {
        let row = l.comp_rows[i];
        let id = COMPONENT_CHECK_IDS[i];
        let on = enabled(id);
        let hot = on && state.hover == Some(id);
        let pressed = hot && state.pressed == Some(id);
        let is_checked = checked[i];
        let fill = if !on {
            argb(255, 245, 247, 250)
        } else if is_checked {
            if pressed {
                argb(255, 228, 241, 254)
            } else if hot {
                argb(255, 238, 247, 255)
            } else {
                argb(255, 242, 248, 255)
            }
        } else if pressed {
            argb(255, 235, 243, 252)
        } else if hot {
            argb(255, 246, 250, 255)
        } else {
            argb(255, 249, 250, 252)
        };
        let border = if !on {
            argb(255, 234, 238, 244)
        } else if is_checked {
            argb(255, 186, 215, 247)
        } else if hot {
            argb(255, 205, 224, 245)
        } else {
            argb(255, 232, 238, 246)
        };
        fill_round_rect(g, row.x, row.y, row.w, row.h, 9.0, fill);
        stroke_round_rect(
            g,
            row.x + 0.5,
            row.y + 0.5,
            row.w - 1.0,
            row.h - 1.0,
            9.0,
            border,
            1.0,
        );

        // Checkbox.
        let cb = 20.0;
        let cbx = row.x + 13.0;
        let cby = row.y + (row.h - cb) * 0.5;
        if is_checked {
            let (c1, c2) = if on {
                (argb(255, 35, 122, 233), argb(255, 13, 88, 196))
            } else {
                (argb(255, 175, 192, 214), argb(255, 154, 172, 196))
            };
            fill_round_rect_gradient(
                g,
                cbx,
                cby,
                cb,
                cb,
                6.0,
                c1,
                c2,
                LinearGradientModeForwardDiagonal,
            );
            draw_check_mark(g, cbx, cby, cb, argb(255, 255, 255, 255), 2.2);
        } else {
            let fill = if on {
                argb(255, 255, 255, 255)
            } else {
                argb(255, 244, 246, 249)
            };
            let border = if !on {
                argb(255, 216, 223, 232)
            } else if hot {
                argb(255, 33, 118, 225)
            } else {
                argb(255, 167, 182, 201)
            };
            fill_round_rect(g, cbx, cby, cb, cb, 6.0, fill);
            stroke_round_rect(
                g,
                cbx + 0.75,
                cby + 0.75,
                cb - 1.5,
                cb - 1.5,
                5.5,
                border,
                1.5,
            );
        }

        // Tag pill on the right.
        let tag_w = 58.0;
        let tag = Rect::new(
            row.right() - tag_w - 10.0,
            row.y + (row.h - 20.0) * 0.5,
            tag_w,
            20.0,
        );
        let tag_fill = if is_checked && on {
            argb(255, 226, 240, 254)
        } else {
            argb(255, 238, 242, 248)
        };
        fill_round_rect(g, tag.x, tag.y, tag.w, tag.h, 10.0, tag_fill);

        if focus_id == Some(id) {
            stroke_round_rect(
                g,
                row.x + 1.0,
                row.y + 1.0,
                row.w - 2.0,
                row.h - 2.0,
                8.5,
                argb(200, 24, 111, 210),
                2.0,
            );
        }
    }

    // Takeover and optional-service checkbox rows.
    for i in 0..7 {
        let row = l.takeover_rows[i];
        let id = TAKEOVER_ROW_IDS[i];
        let on = enabled(id);
        let hot = on && state.hover == Some(id);
        let pressed = hot && state.pressed == Some(id);
        let is_checked = takeover_checked[i];
        let fill = if !on {
            argb(255, 246, 248, 251)
        } else if is_checked {
            if pressed {
                argb(255, 227, 240, 254)
            } else if hot {
                argb(255, 237, 246, 255)
            } else {
                argb(255, 242, 248, 255)
            }
        } else if pressed {
            argb(255, 235, 243, 252)
        } else if hot {
            argb(255, 246, 250, 255)
        } else {
            argb(255, 249, 250, 252)
        };
        let border = if !on {
            argb(255, 235, 239, 245)
        } else if is_checked {
            argb(255, 193, 219, 248)
        } else if hot {
            argb(255, 208, 226, 246)
        } else {
            argb(255, 233, 239, 246)
        };
        fill_round_rect(g, row.x, row.y, row.w, row.h, 7.0, fill);
        stroke_round_rect(
            g,
            row.x + 0.5,
            row.y + 0.5,
            row.w - 1.0,
            row.h - 1.0,
            7.0,
            border,
            1.0,
        );

        let cb = 16.0;
        let cbx = row.x + 9.0;
        let cby = row.y + (row.h - cb) * 0.5;
        if is_checked {
            let (c1, c2) = if on {
                (argb(255, 35, 122, 233), argb(255, 13, 88, 196))
            } else {
                (argb(255, 175, 192, 214), argb(255, 154, 172, 196))
            };
            fill_round_rect_gradient(
                g,
                cbx,
                cby,
                cb,
                cb,
                5.0,
                c1,
                c2,
                LinearGradientModeForwardDiagonal,
            );
            draw_check_mark(g, cbx, cby, cb, argb(255, 255, 255, 255), 1.9);
        } else {
            let fill = if on {
                argb(255, 255, 255, 255)
            } else {
                argb(255, 244, 246, 249)
            };
            let border = if !on {
                argb(255, 216, 223, 232)
            } else if hot {
                argb(255, 33, 118, 225)
            } else {
                argb(255, 167, 182, 201)
            };
            fill_round_rect(g, cbx, cby, cb, cb, 5.0, fill);
            stroke_round_rect(
                g,
                cbx + 0.75,
                cby + 0.75,
                cb - 1.5,
                cb - 1.5,
                4.5,
                border,
                1.4,
            );
        }

        let tag_w = 52.0;
        let tag = Rect::new(
            row.right() - tag_w - 8.0,
            row.y + (row.h - 18.0) * 0.5,
            tag_w,
            18.0,
        );
        let tag_fill = if is_checked && on {
            if i < 3 {
                argb(255, 222, 238, 254)
            } else {
                argb(255, 255, 236, 220)
            }
        } else {
            argb(255, 238, 242, 248)
        };
        fill_round_rect(g, tag.x, tag.y, tag.w, tag.h, 9.0, tag_fill);

        if focus_id == Some(id) {
            stroke_round_rect(
                g,
                row.x + 1.0,
                row.y + 1.0,
                row.w - 2.0,
                row.h - 2.0,
                6.5,
                argb(200, 24, 111, 210),
                1.8,
            );
        }
    }

    // Status dot + progress fill.
    let (dot_r, dot_g, dot_b, halo_a) = match kind {
        StatusKind::Info => (15u8, 108u8, 189u8, 34u8),
        StatusKind::Success => (24u8, 146u8, 92u8, 34u8),
        StatusKind::Error => (190u8, 42u8, 32u8, 34u8),
    };
    fill_circle(
        g,
        l.status_card.x + 18.0,
        l.status_card.y + 15.0,
        16.0,
        argb(halo_a, dot_r, dot_g, dot_b),
    );
    fill_circle(
        g,
        l.status_card.x + 22.0,
        l.status_card.y + 19.0,
        8.0,
        argb(255, dot_r, dot_g, dot_b),
    );
    let frac = state.progress.clamp(0.0, 1.0);
    if frac > 0.005 {
        let w = (l.progress_track.w * frac).max(6.0);
        let (c1, c2) = if kind == StatusKind::Success {
            (argb(255, 45, 176, 118), argb(255, 20, 137, 86))
        } else if kind == StatusKind::Error {
            (argb(255, 220, 82, 70), argb(255, 184, 38, 28))
        } else {
            (argb(255, 56, 148, 244), argb(255, 15, 104, 192))
        };
        fill_round_rect_gradient(
            g,
            l.progress_track.x,
            l.progress_track.y,
            w,
            l.progress_track.h,
            3.0,
            c1,
            c2,
            LinearGradientModeForwardDiagonal,
        );
    }

    // Bottom action buttons.
    paint_button_shape(
        g,
        l.all_btn,
        8.0,
        ButtonStyle::Link,
        enabled(ID_BTN_ALL),
        state.hover == Some(ID_BTN_ALL),
        state.pressed == Some(ID_BTN_ALL),
        focus_id == Some(ID_BTN_ALL),
    );
    paint_button_shape(
        g,
        l.clear_btn,
        8.0,
        ButtonStyle::Link,
        enabled(ID_BTN_CLEAR),
        state.hover == Some(ID_BTN_CLEAR),
        state.pressed == Some(ID_BTN_CLEAR),
        focus_id == Some(ID_BTN_CLEAR),
    );
    paint_button_shape(
        g,
        l.uninstall_btn,
        8.0,
        ButtonStyle::Destructive,
        enabled(ID_BTN_UNINSTALL),
        state.hover == Some(ID_BTN_UNINSTALL),
        state.pressed == Some(ID_BTN_UNINSTALL),
        focus_id == Some(ID_BTN_UNINSTALL),
    );
    paint_button_shape(
        g,
        l.install_btn,
        8.0,
        ButtonStyle::Primary,
        enabled(ID_BTN_INSTALL),
        state.hover == Some(ID_BTN_INSTALL),
        state.pressed == Some(ID_BTN_INSTALL),
        focus_id == Some(ID_BTN_INSTALL),
    );
    paint_button_shape(
        g,
        l.close_btn,
        8.0,
        ButtonStyle::Secondary,
        enabled(ID_BTN_CLOSE),
        state.hover == Some(ID_BTN_CLOSE),
        state.pressed == Some(ID_BTN_CLOSE),
        focus_id == Some(ID_BTN_CLOSE),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonStyle {
    Primary,
    Secondary,
    Link,
    Destructive,
}

#[allow(clippy::too_many_arguments)]
fn paint_button_shape(
    g: *mut GpGraphics,
    rect: Rect,
    radius: f32,
    style: ButtonStyle,
    on: bool,
    hover: bool,
    pressed: bool,
    focused: bool,
) {
    let hot = on && hover;
    let down = hot && pressed;
    match style {
        ButtonStyle::Primary => {
            if !on {
                fill_round_rect(
                    g,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    radius,
                    argb(255, 231, 236, 243),
                );
                stroke_round_rect(
                    g,
                    rect.x + 0.5,
                    rect.y + 0.5,
                    rect.w - 1.0,
                    rect.h - 1.0,
                    radius,
                    argb(255, 221, 228, 238),
                    1.0,
                );
            } else {
                let (c1, c2) = if down {
                    (argb(255, 11, 82, 168), argb(255, 9, 70, 148))
                } else if hot {
                    (argb(255, 42, 132, 238), argb(255, 18, 101, 207))
                } else {
                    (argb(255, 30, 118, 226), argb(255, 13, 88, 193))
                };
                fill_round_rect(
                    g,
                    rect.x,
                    rect.y + 1.0,
                    rect.w,
                    rect.h,
                    radius,
                    argb(34, 10, 66, 150),
                );
                fill_round_rect_gradient(
                    g,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    radius,
                    c1,
                    c2,
                    LinearGradientModeForwardDiagonal,
                );
                stroke_round_rect(
                    g,
                    rect.x + 0.5,
                    rect.y + 0.5,
                    rect.w - 1.0,
                    rect.h - 1.0,
                    radius,
                    argb(120, 10, 62, 140),
                    1.0,
                );
            }
        }
        ButtonStyle::Secondary => {
            let fill = if !on {
                argb(255, 246, 248, 251)
            } else if down {
                argb(255, 233, 242, 252)
            } else if hot {
                argb(255, 246, 250, 255)
            } else {
                argb(255, 255, 255, 255)
            };
            let border = if !on {
                argb(255, 228, 234, 242)
            } else if hot {
                argb(255, 179, 207, 240)
            } else {
                argb(255, 210, 221, 234)
            };
            fill_round_rect(g, rect.x, rect.y, rect.w, rect.h, radius, fill);
            stroke_round_rect(
                g,
                rect.x + 0.5,
                rect.y + 0.5,
                rect.w - 1.0,
                rect.h - 1.0,
                radius,
                border,
                1.0,
            );
        }
        ButtonStyle::Link => {
            if down {
                fill_round_rect(
                    g,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    radius,
                    argb(255, 219, 236, 253),
                );
            } else if hot {
                fill_round_rect(
                    g,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    radius,
                    argb(255, 233, 244, 254),
                );
            }
        }
        ButtonStyle::Destructive => {
            let fill = if !on {
                argb(255, 246, 248, 251)
            } else if down {
                argb(255, 250, 230, 227)
            } else if hot {
                argb(255, 254, 245, 243)
            } else {
                argb(255, 255, 255, 255)
            };
            let border = if !on {
                argb(255, 228, 234, 242)
            } else if hot {
                argb(255, 222, 170, 164)
            } else {
                argb(255, 230, 208, 204)
            };
            fill_round_rect(g, rect.x, rect.y, rect.w, rect.h, radius, fill);
            stroke_round_rect(
                g,
                rect.x + 0.5,
                rect.y + 0.5,
                rect.w - 1.0,
                rect.h - 1.0,
                radius,
                border,
                1.0,
            );
        }
    }
    if focused && on {
        let grow = 3.0;
        stroke_round_rect(
            g,
            rect.x - grow * 0.5,
            rect.y - grow * 0.5,
            rect.w + grow,
            rect.h + grow,
            radius + grow * 0.5,
            argb(185, 24, 111, 210),
            1.8,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_text(
    hdc: HDC,
    state: &UiState,
    l: &Layout,
    fonts: &Fonts,
    scale: f32,
    checked: &[bool; 5],
    takeover_checked: &[bool; 7],
    focus_id: Option<i32>,
    edit_focused: bool,
    edit_enabled: bool,
    enabled: &dyn Fn(i32) -> bool,
    kind: StatusKind,
) {
    let t = |font: HFONT,
             value: &str,
             x: f32,
             y: f32,
             w: f32,
             h: f32,
             color: (u8, u8, u8),
             flags: u32| {
        text(hdc, scale, font, value, x, y, w, h, color, flags);
    };

    // Header.
    t(
        fonts.title,
        APP_TITLE_DISPLAY,
        86.0,
        11.0,
        420.0,
        34.0,
        (23, 32, 43),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    let subtitle_w = (l.lw - 86.0 - 154.0 - 12.0).max(220.0);
    t(
        fonts.subtitle,
        win_locale::t(
            "选择组件 · 安装后立即接管系统 · 安装前自动创建还原点",
            "Choose components · Take over the system after install · Restore point created first",
        ),
        86.0,
        43.0,
        subtitle_w,
        20.0,
        (88, 102, 120),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    let pill_w = 118.0;
    let pill_x = l.lw - 24.0 - pill_w;
    t(
        fonts.small_bold,
        win_locale::t("离线安装包", "Offline installer"),
        pill_x + 22.0,
        28.0,
        pill_w - 26.0,
        26.0,
        (28, 83, 62),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );

    // Directory card labels (edit control is a real child window on top).
    t(
        fonts.section,
        win_locale::t("安装位置", "Install location"),
        l.dir_label.x,
        l.dir_label.y,
        l.dir_label.w,
        l.dir_label.h,
        (26, 36, 49),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    t(
        fonts.small,
        win_locale::t(
            "组件将复制到此文件夹，可自定义路径",
            "Components are copied into this folder; the path can be customized",
        ),
        l.dir_hint.x,
        l.dir_hint.y,
        l.dir_hint.w,
        l.dir_hint.h,
        (112, 125, 142),
        TF_RIGHT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    let browse_on = enabled(ID_BROWSE);
    t(
        fonts.button,
        win_locale::t("浏览…", "Browse…"),
        l.browse_btn.x,
        l.browse_btn.y,
        l.browse_btn.w,
        l.browse_btn.h,
        if browse_on {
            (32, 48, 68)
        } else {
            (158, 169, 183)
        },
        TF_CENTER | TF_VCENTER | TF_SINGLE,
    );

    // Components header.
    t(
        fonts.section,
        win_locale::t("选择要安装的组件", "Choose components to install"),
        l.comp_card.x + 18.0,
        l.comp_card.y + 11.0,
        220.0,
        22.0,
        (26, 36, 49),
        TF_LEFT | TF_VCENTER | TF_SINGLE,
    );
    let selected_count = checked.iter().filter(|c| **c).count();
    t(
        fonts.small_bold,
        &win_locale::tf(
            "已选 {} / 5",
            "{} selected / 5",
            &[&selected_count.to_string()],
        ),
        l.comp_card.right() - 130.0,
        l.comp_card.y + 11.0,
        112.0,
        22.0,
        if selected_count > 0 {
            (15, 108, 189)
        } else {
            (126, 139, 155)
        },
        TF_RIGHT | TF_VCENTER | TF_SINGLE,
    );
    // Component rows.
    for i in 0..5 {
        let row = l.comp_rows[i];
        let id = COMPONENT_CHECK_IDS[i];
        let on = enabled(id);
        let copy = &COMPONENT_COPY[i];
        let title_color = if on { (27, 37, 50) } else { (152, 163, 177) };
        let desc_color = if on { (98, 112, 130) } else { (171, 180, 191) };
        let tag_right = row.right() - 10.0;
        let tag_w = 58.0;
        t(
            fonts.row_title,
            win_locale::t(copy.title, component_title_en(copy.tag)),
            row.x + 44.0,
            row.y + 6.0,
            row.w - 44.0 - tag_w - 20.0,
            20.0,
            title_color,
            TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
        t(
            fonts.row_desc,
            win_locale::t(copy.desc, component_desc_en(copy.tag)),
            row.x + 44.0,
            row.y + 25.0,
            row.w - 44.0 - tag_w - 20.0,
            18.0,
            desc_color,
            TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
        let tag_color = if checked[i] && on {
            (15, 92, 180)
        } else {
            (90, 104, 122)
        };
        t(
            fonts.pill,
            copy.tag,
            tag_right - tag_w,
            row.y + (row.h - 20.0) * 0.5,
            tag_w,
            20.0,
            tag_color,
            TF_CENTER | TF_VCENTER | TF_SINGLE,
        );
    }

    // Integration policy card (informational, not a user toggle).
    t(
        fonts.section,
        win_locale::t("集成方式", "Integration"),
        l.shortcut_card.x + 18.0,
        l.shortcut_card.y + 11.0,
        160.0,
        22.0,
        (26, 36, 49),
        TF_LEFT | TF_VCENTER | TF_SINGLE,
    );
    for (row, title, sub) in [
        (
            l.desktop_row,
            win_locale::t("不创建桌面快捷方式", "No desktop shortcuts"),
            win_locale::t(
                "安装后直接接管系统，不生成额外图标",
                "Takes over the shell directly after install; no extra icons",
            ),
        ),
        (
            l.start_row,
            win_locale::t("不添加额外应用入口", "No extra app entries"),
            win_locale::t(
                "不列入开始菜单/任务管理器应用列表",
                "Not listed in Start or Task Manager app lists",
            ),
        ),
    ] {
        t(
            fonts.small_bold,
            title,
            row.x + 8.0,
            row.y + 1.0,
            row.w - 16.0,
            20.0,
            (34, 46, 61),
            TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
        t(
            fonts.small,
            sub,
            row.x + 8.0,
            row.y + 18.0,
            row.w - 16.0,
            18.0,
            (122, 134, 150),
            TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
    }

    // Restore point info card.
    t(
        fonts.info_title,
        win_locale::t(
            "安装前自动创建还原点",
            "System restore point is created automatically before install",
        ),
        l.info_card.x + 54.0,
        l.info_card.y + 14.0,
        l.info_card.w - 66.0,
        22.0,
        (13, 76, 158),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    t(
        fonts.small,
        win_locale::t(
            "需要管理员授权（UAC）",
            "Administrator authorization (UAC) required",
        ),
        l.info_card.x + 54.0,
        l.info_card.y + 33.0,
        l.info_card.w - 66.0,
        18.0,
        (68, 105, 150),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    t(
        fonts.info_body,
        win_locale::t(
            "还原点创建失败时会询问继续或取消安装。接管需 UAC 授权，失败自动回滚；卸载自动恢复原系统设置。",
            "If restore-point creation fails, you will be asked whether to continue or cancel. Takeover requires UAC and rolls back on failure; uninstall restores the original system settings.",
        ),
        l.info_card.x + 18.0,
        l.info_card.y + 58.0,
        l.info_card.w - 36.0,
        (l.info_card.h - 58.0 - 46.0).max(24.0),
        (48, 84, 126),
        TF_LEFT | TF_WRAP,
    );
    let badge = Rect::new(
        l.info_card.x + 16.0,
        l.info_card.bottom() - 42.0,
        l.info_card.w - 32.0,
        26.0,
    );
    t(
        fonts.small_bold,
        win_locale::t("卸载自动恢复接管项", "Uninstall restores takeover entries"),
        badge.x,
        badge.y,
        badge.w,
        badge.h,
        (24, 84, 160),
        TF_CENTER | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );

    // System takeover card.
    t(
        fonts.section,
        win_locale::t(
            "安装后立即接管 Windows 功能",
            "Take over Windows features immediately after install",
        ),
        l.takeover_card.x + 18.0,
        l.takeover_card.y + 7.0,
        280.0,
        22.0,
        (26, 36, 49),
        TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    t(
        fonts.small,
        win_locale::t(
            "默认全选 · 可逐项关闭 · UAC 授权失败自动回滚",
            "All selected by default · Toggle individually · Rolls back on UAC failure",
        ),
        l.takeover_card.right() - 360.0,
        l.takeover_card.y + 7.0,
        342.0,
        22.0,
        (104, 119, 138),
        TF_RIGHT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
    );
    for i in 0..7 {
        let row = l.takeover_rows[i];
        let id = TAKEOVER_ROW_IDS[i];
        let on = enabled(id);
        let is_checked = takeover_checked[i];
        let (title, desc, tag_text) = if i < 3 {
            let feature = [
                crate::takeover::TakeoverFeature::Shell,
                crate::takeover::TakeoverFeature::FileManager,
                crate::takeover::TakeoverFeature::TaskManager,
            ][i];
            (
                feature.title(),
                feature.description(),
                win_locale::t("接管", "Takeover"),
            )
        } else {
            let service = [
                crate::takeover::OptionalService::WSearch,
                crate::takeover::OptionalService::SysMain,
                crate::takeover::OptionalService::DiagTrack,
                crate::takeover::OptionalService::WerSvc,
            ][i - 3];
            (
                service.title(),
                service.description(),
                win_locale::t("停用", "Disable"),
            )
        };
        let title_color = if on { (27, 37, 50) } else { (152, 163, 177) };
        let desc_color = if on { (98, 112, 130) } else { (171, 180, 191) };
        let tag_w = 52.0;
        let tag_x = row.right() - tag_w - 8.0;
        let text_x = row.x + 32.0;
        let text_right = tag_x - 8.0;
        let title_w = 190.0;
        let desc_x = text_x + title_w + 8.0;
        let desc_w = (text_right - desc_x).max(80.0);
        t(
            fonts.small_bold,
            title,
            text_x,
            row.y,
            title_w,
            row.h,
            title_color,
            TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
        t(
            fonts.row_desc,
            desc,
            desc_x,
            row.y,
            desc_w,
            row.h,
            desc_color,
            TF_LEFT | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
        let tag_color = if is_checked && on {
            if i < 3 { (15, 92, 180) } else { (166, 74, 16) }
        } else {
            (120, 132, 148)
        };
        t(
            fonts.pill,
            tag_text,
            tag_x + tag_w - 52.0,
            row.y,
            52.0,
            row.h,
            tag_color,
            TF_CENTER | TF_VCENTER | TF_SINGLE,
        );
    }

    // Status.
    let status_color = match kind {
        StatusKind::Info => (42, 55, 72),
        StatusKind::Success => (22, 111, 70),
        StatusKind::Error => (166, 34, 26),
    };
    t(
        fonts.status,
        &state.status,
        l.status_card.x + 40.0,
        l.status_card.y + 7.0,
        l.status_card.w - 56.0,
        38.0,
        status_color,
        TF_LEFT | TF_WRAP | TF_ELLIPSIS,
    );

    // Bottom buttons.
    let draw_btn_text = |id: i32,
                         rect: Rect,
                         label: &str,
                         font: HFONT,
                         color: (u8, u8, u8),
                         color_off: (u8, u8, u8)| {
        let on = enabled(id);
        t(
            font,
            label,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            if on { color } else { color_off },
            TF_CENTER | TF_VCENTER | TF_SINGLE | TF_ELLIPSIS,
        );
    };
    draw_btn_text(
        ID_BTN_ALL,
        l.all_btn,
        win_locale::t("全选", "Select all"),
        fonts.button,
        (15, 108, 189),
        (158, 169, 183),
    );
    draw_btn_text(
        ID_BTN_CLEAR,
        l.clear_btn,
        win_locale::t("清空选择", "Clear selection"),
        fonts.button,
        (15, 108, 189),
        (158, 169, 183),
    );
    draw_btn_text(
        ID_BTN_UNINSTALL,
        l.uninstall_btn,
        win_locale::t("卸载所选组件", "Uninstall selected"),
        fonts.button,
        (172, 38, 28),
        (158, 169, 183),
    );
    let install_label = if state.busy {
        win_locale::t("正在处理…", "Working…")
    } else {
        win_locale::t("开始安装", "Install now")
    };
    draw_btn_text(
        ID_BTN_INSTALL,
        l.install_btn,
        install_label,
        fonts.button_bold,
        (255, 255, 255),
        (160, 170, 184),
    );
    draw_btn_text(
        ID_BTN_CLOSE,
        l.close_btn,
        win_locale::t("关闭", "Close"),
        fonts.button,
        (34, 48, 66),
        (158, 169, 183),
    );

    // Keep unused parameters explicit for future focus-ring tweaks.
    let _ = (focus_id, edit_focused, edit_enabled);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_scale_mapping_covers_common_factors() {
        assert_eq!(scale_from_dpi(0), 1.0);
        assert_eq!(scale_from_dpi(96), 1.0);
        assert_eq!(scale_from_dpi(120), 1.25);
        assert_eq!(scale_from_dpi(144), 1.5);
        assert_eq!(scale_from_dpi(168), 1.75);
        assert_eq!(scale_from_dpi(192), 2.0);
        assert_eq!(scale_from_dpi(240), 2.5);
        assert_eq!(scale_from_dpi(288), 3.0);
        assert_eq!(scale_from_dpi(480), 3.0);
    }

    fn assert_layout_fits(lw: f32, lh: f32) {
        let l = layout(lw, lh);
        assert!(l.dir_card.x >= 0.0 && l.dir_card.right() <= lw + 0.01);
        assert!(l.dir_edit.x > l.dir_field.x && l.dir_edit.right() < l.dir_field.right());
        assert!(l.dir_edit.y > l.dir_field.y && l.dir_edit.bottom() < l.dir_field.bottom());
        assert!(l.browse_btn.x >= l.dir_field.right());
        // Directory label/hint row and field/browse row must stay inside the
        // card with balanced top/bottom padding, and the field + browse
        // button must share exactly the same baseline box.
        assert!(l.dir_field.y >= l.dir_label.bottom() + 4.0);
        assert!(l.dir_field.bottom() <= l.dir_card.bottom() - 10.0);
        assert_eq!(l.browse_btn.y, l.dir_field.y);
        assert_eq!(l.browse_btn.h, l.dir_field.h);
        assert_eq!(l.browse_btn.bottom(), l.dir_field.bottom());
        assert!(l.dir_hint.y >= l.dir_card.y && l.dir_hint.bottom() <= l.dir_label.bottom());
        assert!(l.comp_card.bottom() <= l.status_card.y);
        assert!(l.status_card.bottom() < l.all_btn.y);
        assert!(l.all_btn.bottom() <= lh && l.close_btn.right() <= lw + 0.01);
        assert!(l.progress_track.x > l.status_card.x);
        assert!(l.progress_track.right() < l.status_card.right());
        assert!(
            l.progress_track.y > l.status_card.y
                && l.progress_track.bottom() < l.status_card.bottom()
        );
        let mut prev_bottom = l.comp_card.y;
        for row in &l.comp_rows {
            assert!(row.x >= l.comp_card.x && row.right() <= l.comp_card.right());
            assert!(row.y >= prev_bottom);
            assert!(row.bottom() <= l.comp_card.bottom());
            prev_bottom = row.bottom();
        }
        let buttons = [
            l.all_btn,
            l.clear_btn,
            l.uninstall_btn,
            l.install_btn,
            l.close_btn,
        ];
        for (i, a) in buttons.iter().enumerate() {
            for b in buttons.iter().skip(i + 1) {
                assert!(
                    a.right() <= b.x || b.right() <= a.x,
                    "buttons overlap: {a:?} vs {b:?}"
                );
            }
        }
        assert!(l.shortcut_card.right() <= lw && l.info_card.right() <= lw);
        assert!(l.info_card.bottom() <= l.status_card.y);
        assert!(l.comp_card.bottom() <= l.takeover_card.y);
        assert!(l.takeover_card.bottom() <= l.status_card.y);
        assert!(l.takeover_card.right() <= lw + 0.01);
        let mut prev_row_bottom = l.takeover_card.y + 34.0;
        for row in &l.takeover_rows {
            assert!(row.x >= l.takeover_card.x && row.right() <= l.takeover_card.right());
            assert!(row.y >= prev_row_bottom);
            assert!(row.bottom() <= l.takeover_card.bottom());
            prev_row_bottom = row.bottom();
        }
    }

    #[test]
    fn layout_fits_common_window_sizes() {
        for (lw, lh) in [
            (804.0, 861.0),
            (794.0, 851.0),
            (820.0, 870.0),
            (960.0, 920.0),
            (1184.0, 971.0),
        ] {
            assert_layout_fits(lw, lh);
        }
    }

    #[test]
    fn hit_test_maps_painted_controls() {
        let hwnd = HWND(std::ptr::null_mut());
        let (lw, lh) = (804.0, 861.0);
        let l = layout(lw, lh);
        for (i, row) in l.comp_rows.iter().enumerate() {
            let hit = hit_test(hwnd, lw, lh, row.x + row.w * 0.5, row.y + row.h * 0.5);
            assert_eq!(hit, Some(COMPONENT_CHECK_IDS[i]));
        }
        assert_eq!(
            hit_test(hwnd, lw, lh, l.dir_field.x + 10.0, l.dir_field.y + 10.0),
            Some(ID_DIR_EDIT)
        );
        assert_eq!(
            hit_test(hwnd, lw, lh, l.browse_btn.x + 5.0, l.browse_btn.y + 5.0),
            Some(ID_BROWSE)
        );
        assert_eq!(
            hit_test(hwnd, lw, lh, l.desktop_row.x + 5.0, l.desktop_row.y + 5.0),
            None
        );
        assert_eq!(
            hit_test(hwnd, lw, lh, l.start_row.x + 5.0, l.start_row.y + 5.0),
            None
        );
        for (i, row) in l.takeover_rows.iter().enumerate() {
            assert_eq!(
                hit_test(hwnd, lw, lh, row.x + 20.0, row.y + row.h * 0.5),
                Some(TAKEOVER_ROW_IDS[i])
            );
        }
        for (id, rect) in [
            (ID_BTN_ALL, l.all_btn),
            (ID_BTN_CLEAR, l.clear_btn),
            (ID_BTN_UNINSTALL, l.uninstall_btn),
            (ID_BTN_INSTALL, l.install_btn),
            (ID_BTN_CLOSE, l.close_btn),
        ] {
            assert_eq!(hit_test(hwnd, lw, lh, rect.x + 2.0, rect.y + 2.0), Some(id));
        }
        assert_eq!(
            hit_test(hwnd, lw, lh, l.status_card.x + 10.0, l.status_card.y + 10.0),
            None
        );
    }

    #[test]
    fn scaled_edit_rect_tracks_layout_inset() {
        let l = layout(804.0, 861.0);
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            let (x, y, w, h) = scaled_edit_rect(&l, scale);
            let left = (l.dir_field.x * scale).round() as i32;
            let top = (l.dir_field.y * scale).round() as i32;
            let right = ((l.dir_field.x + l.dir_field.w) * scale).round() as i32;
            let bottom = ((l.dir_field.y + l.dir_field.h) * scale).round() as i32;
            assert!(
                x > left && x + w < right,
                "scale {scale}: edit x/w {x}/{w} outside field {left}..{right}"
            );
            assert!(
                y > top && y + h < bottom,
                "scale {scale}: edit y/h {y}/{h} outside field {top}..{bottom}"
            );
            let expected_inset = (3.0 * scale).round() as i32;
            assert!((x - left - expected_inset).abs() <= 1);
            assert!((y - top - expected_inset).abs() <= 1);
        }
    }
}
