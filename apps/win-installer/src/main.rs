//! WinShell-RS component-selecting installer.
//!
//! Run without arguments for the native Win32 GUI. Run with `--silent` for
//! scripted installs (used by the release/verification pipeline).

mod components;
mod install;
mod manifest;
mod operations;
mod payload;
mod restore_point;
mod takeover;
mod ui;
mod uninstall;

use std::ffi::c_void;
use std::mem::transmute;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};

use components::{ALL_COMPONENTS, ComponentId, selected_from_csv};
use install::default_install_dir;
use operations::{RestorePointSkipReason, install_with_restore_point};
use takeover::{OptionalService, TakeoverFeature, TakeoverSelection};
use ui::{
    APP_TITLE_DISPLAY, COMPONENT_CHECK_IDS, COMPONENT_DESC_IDS, FOCUS_ORDER, ID_BROWSE, ID_BTN_ALL,
    ID_BTN_CLEAR, ID_BTN_CLOSE, ID_BTN_INSTALL, ID_BTN_UNINSTALL, ID_DIR_EDIT, ID_DIR_LABEL,
    ID_DIR_NOTE, ID_STATUS, ID_SUBTITLE, ID_TAKEOVER_FILES, ID_TAKEOVER_SHELL, ID_TAKEOVER_TASKMGR,
    ID_TITLE, SERVICE_CHECK_IDS, TAKEOVER_ROW_IDS, UiState,
};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DEFAULT_GUI_FONT, DeleteObject, GetStockObject, HBRUSH, HDC, HFONT, HGDIOBJ, InvalidateRect,
    ScreenToClient, SetBkColor, SetTextColor, UpdateWindow, WHITE_BRUSH,
};
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus,
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GWLP_WNDPROC, GetCursorPos, GetDlgItem, GetMessageW,
    GetParent, GetWindowLongPtrW, GetWindowTextW, HMENU, IDC_ARROW, IDC_HAND, IDYES, LoadCursorW,
    LoadIconW, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MSG, MessageBoxW, MoveWindow, PostMessageW,
    PostQuitMessage, RegisterClassW, SW_HIDE, SW_SHOW, SendMessageW, SetCursor, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SETFOCUS, WM_SIZE, WNDCLASS_STYLES,
    WNDCLASSW, WNDPROC,
};
use windows::core::PCWSTR;

const APP_TITLE: &str = APP_TITLE_DISPLAY;
const WINDOW_CLASS: &str = "WinShellRsInstallerWindow";

const WM_SETFONT_MSG: u32 = 0x0030;
const WM_COMMAND_MSG: u32 = 0x0111;
const WM_CLOSE_MSG: u32 = 0x0010;
const WM_DESTROY_MSG: u32 = 0x0002;
const WM_CTLCOLORSTATIC_MSG: u32 = 0x0138;
const WM_CTLCOLOREDIT_MSG: u32 = 0x0133;
const WM_APP_EDIT_KEY: u32 = 0x8001;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const BN_CLICKED: u32 = 0;
const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;
const BM_GETCHECK_MSG: u32 = 0x00F0;
const BM_SETCHECK_MSG: u32 = 0x00F1;
const BM_CLICK_MSG: u32 = 0x00F5;
const BST_UNCHECKED: isize = 0;
const BST_CHECKED: isize = 1;
const EM_SETMARGINS_MSG: u32 = 0x00D3;

const CHILD: u32 = 0x4000_0000;
const VISIBLE: u32 = 0x1000_0000;
const TABSTOP: u32 = 0x0001_0000;
const STATIC_STYLE: u32 = CHILD | 0x0000_0080; // SS_NOPREFIX
const EDIT_STYLE: u32 = CHILD | VISIBLE | TABSTOP | 0x0000_0080; // ES_AUTOHSCROLL, borderless
const CHECKBOX_STYLE: u32 = CHILD | 0x0000_0003; // BS_AUTOCHECKBOX
const BUTTON_STYLE: u32 = CHILD;

const COMPONENT_IDS: [ComponentId; 5] = [
    ComponentId::Files,
    ComponentId::Taskmgr,
    ComponentId::Start,
    ComponentId::Host,
    ComponentId::Tools,
];

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn usage() -> String {
    let mut text = win_locale::tr_format!(
        "{APP_TITLE}\n\n\
用法：\n  \
win-installer.exe                                     打开图形界面按需勾选组件（安装/卸载）\n  \
win-installer.exe --silent --components <列表> [选项]  静默安装指定组件（安装前自动创建系统还原点）\n  \
win-installer.exe --uninstall [--components <列表>] [--dir <目录>]\n                                                        静默卸载已安装组件（省略 --components 或 all 表示全部已安装组件）\n  \
win-installer.exe --list                              列出可用组件与嵌入状态\n  \
win-installer.exe --help                              显示本帮助\n\n\
组件列表（用英文逗号分隔，也可用 all）：\n\
  files     文件资源管理器（win-shell.exe files）\n\
  taskmgr   任务管理器（win-shell.exe taskmgr）\n\
  start     开始菜单（win-shell.exe start）\n\
  host      桌面与任务栏外壳（win-shell.exe host，自动包含文件资源管理器和开始菜单）\n\
  tools     高级接管与恢复工具（仅复制文件，不修改系统设置）\n\n\
安装选项：\n\
  --dir <目录>            安装目录（默认 %LOCALAPPDATA%\\Programs\\WinShell-RS）\n\
                          安装后不创建桌面或开始菜单快捷方式，并自动清理指向该目录的旧版快捷方式\n\
  --takeover <列表|all>   安装完成后立即接管（默认 none；图形界面默认全选）\n\
                          shell=桌面/任务栏/开始菜单, files=文件管理器, taskmgr=任务管理器\n\
  --disable-services <列表|all>\n\
                          停用并记录原状态（默认 none；图形界面默认全选）：\n\
                          WSearch, SysMain, DiagTrack, WerSvc\n\
  --shell-no-ifeo        Shell 接管时跳过 explorer 命令行重定向（兼容安全软件拦截）\n\n\
接管说明：\n\
  图形界面默认勾选全部接管项，安装成功后立即接管（如弹出 UAC 请选择“是”）。\n\
  接管失败会自动回滚本次系统修改；停用的服务均记录原启动类型与运行状态。\n\
  卸载时自动恢复 Shell、文件夹关联、任务管理器与服务原状态，再安全删除文件。\n\n\
卸载说明：\n\
  卸载需要安装目录中存在安装清单（.winshell-install-manifest.tsv）。\n\
  只删除清单记录且 SHA-256 未被修改的文件，以及目标匹配的快捷方式；\n\
  被修改的文件和非本安装器创建的快捷方式会保留并提示。\n"
    );
    text.push_str(&win_locale::tr_format!(
        "\n静默安装还原点选项：\n  --allow-no-restore-point  无法创建系统还原点时仍继续静默安装（默认取消安装，不写入任何文件）\n"
    ));
    text
}

fn components_text(components: &[ComponentId]) -> String {
    if components.is_empty() {
        win_locale::tr("无").to_string()
    } else {
        components
            .iter()
            .map(|id| id.id())
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn run_uninstall_cli(dir: &str, requested: &[ComponentId], remove_all: bool) -> i32 {
    let summary =
        match uninstall::uninstall_selected(dir, requested, remove_all, |msg, step, total| {
            if total > 0 {
                println!("[{step}/{total}] {msg}");
            } else {
                println!("{msg}");
            }
        }) {
            Ok(summary) => summary,
            Err(err) => {
                eprintln!("{}", win_locale::tr_format!("卸载失败：{err}"));
                return 1;
            }
        };
    println!(
        "{}",
        win_locale::tr_format!("卸载完成：{}", summary.install_dir.display())
    );
    println!(
        "{}",
        win_locale::tr_format!(
            "已移除组件：{}",
            components_text(&summary.target_components)
        )
    );
    println!(
        "{}",
        win_locale::tr_format!(
            "剩余组件：{}",
            components_text(&summary.remaining_components)
        )
    );
    println!(
        "{}",
        win_locale::tr_format!(
            "已移除文件（{}）：{}",
            summary.removed_files.len(),
            if summary.removed_files.is_empty() {
                win_locale::tr("无").to_string()
            } else {
                summary.removed_files.join(", ")
            }
        )
    );
    println!(
        "{}",
        win_locale::tr_format!(
            "已移除快捷方式（{}）：{}",
            summary.removed_shortcuts.len(),
            if summary.removed_shortcuts.is_empty() {
                win_locale::tr("无").to_string()
            } else {
                summary.removed_shortcuts.join("；")
            }
        )
    );
    if !summary.skipped_files.is_empty() {
        println!(
            "{}",
            win_locale::tr_format!(
                "已保留文件（{}）：{}",
                summary.skipped_files.len(),
                summary.skipped_files.join("；")
            )
        );
    }
    if !summary.skipped_shortcuts.is_empty() {
        println!(
            "{}",
            win_locale::tr_format!(
                "已保留快捷方式（{}）：{}",
                summary.skipped_shortcuts.len(),
                summary.skipped_shortcuts.join("；")
            )
        );
    }
    if summary.manifest_removed {
        println!("{}", win_locale::tr_format!("安装清单已删除"));
    }
    if summary.dir_removed {
        println!("{}", win_locale::tr_format!("空安装目录已删除"));
    }
    if !summary.takeover_restored.is_empty() {
        println!(
            "{}",
            win_locale::tr_format!(
                "已恢复原系统设置：{}（{}）",
                summary
                    .takeover_restored
                    .iter()
                    .map(|action| action.label())
                    .collect::<Vec<_>>()
                    .join("、"),
                summary.takeover_message
            )
        );
    }
    0
}

fn run_cli(args: &[String]) -> Option<i32> {
    if args.is_empty() {
        return None;
    }
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", usage());
        return Some(0);
    }
    if args.iter().any(|arg| arg == "--list") {
        let expected_files: std::collections::BTreeSet<&str> = ALL_COMPONENTS
            .iter()
            .flat_map(|id| id.files().iter().copied())
            .collect();
        println!(
            "{}",
            win_locale::tr_format!(
                "嵌入 payload：{}/{} 个文件",
                payload::payload_count(),
                expected_files.len()
            )
        );
        for id in ALL_COMPONENTS {
            let mark = if payload::has_payload(id.files()[0]) {
                win_locale::tr("已嵌入")
            } else {
                win_locale::tr("未嵌入")
            };
            println!("  {:<8} {}（{mark}）", id.id(), id.title());
        }
        return Some(0);
    }

    let mut silent = false;
    let mut uninstall_mode = false;
    let mut components_csv: Option<String> = None;
    let mut dir: Option<String> = None;
    let mut takeover_csv: Option<String> = None;
    let mut services_csv: Option<String> = None;
    let mut shell_no_ifeo = false;
    let mut allow_no_restore_point = false;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--silent" => silent = true,
            "--uninstall" => uninstall_mode = true,
            "--shell-no-ifeo" => shell_no_ifeo = true,
            "--allow-no-restore-point" => allow_no_restore_point = true,
            // Kept as accepted no-op flags for scripts written for older
            // versions: installing never creates shortcuts now.
            "--no-desktop" | "--desktop" | "--no-startmenu" | "--startmenu" => {}
            "--components" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!(
                        "{}",
                        win_locale::tr_format!("错误：--components 缺少参数值")
                    );
                    return Some(2);
                };
                components_csv = Some(value.clone());
            }
            "--dir" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("{}", win_locale::tr_format!("错误：--dir 缺少参数值"));
                    return Some(2);
                };
                dir = Some(value.clone());
            }
            "--takeover" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!("{}", win_locale::tr_format!("错误：--takeover 缺少参数值"));
                    return Some(2);
                };
                takeover_csv = Some(value.clone());
            }
            "--disable-services" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    eprintln!(
                        "{}",
                        win_locale::tr_format!("错误：--disable-services 缺少参数值")
                    );
                    return Some(2);
                };
                services_csv = Some(value.clone());
            }
            other => {
                eprintln!("{}", win_locale::tr_format!("错误：未知参数 {other}\n"));
                eprintln!("{}", usage());
                return Some(2);
            }
        }
        index += 1;
    }
    if shell_no_ifeo {
        // Inherited by the elevated `--takeover-helper` process (ShellExecuteEx
        // passes NULL lpEnvironment), which forwards it to the apply logic.
        unsafe { std::env::set_var(takeover::SHELL_NO_IFEO_ENV, "1") };
    }
    let dir = dir.unwrap_or_else(|| default_install_dir().to_string_lossy().into_owned());
    if uninstall_mode {
        let (requested, remove_all) = match components_csv.as_deref() {
            None => (Vec::new(), true),
            Some(csv) if csv.trim().eq_ignore_ascii_case("all") => (Vec::new(), true),
            Some(csv) => match selected_from_csv(csv) {
                Ok(selected) if !selected.is_empty() => (selected, false),
                Ok(_) => {
                    eprintln!(
                        "{}",
                        win_locale::tr_format!(
                            "错误：至少需要指定一个要卸载的组件（或省略 --components 表示全部已安装组件）"
                        )
                    );
                    return Some(2);
                }
                Err(err) => {
                    eprintln!("{}", win_locale::tr_format!("错误：{err}"));
                    return Some(2);
                }
            },
        };
        return Some(run_uninstall_cli(&dir, &requested, remove_all));
    }
    if !silent {
        eprintln!(
            "{}",
            win_locale::tr_format!("错误：命令行安装模式需要显式指定 --silent\n")
        );
        eprintln!("{}", usage());
        return Some(2);
    }
    let Some(csv) = components_csv else {
        eprintln!(
            "{}",
            win_locale::tr_format!("错误：--silent 模式需要 --components <列表>")
        );
        return Some(2);
    };
    let selected = match selected_from_csv(&csv) {
        Ok(selected) if !selected.is_empty() => selected,
        Ok(_) => {
            eprintln!("{}", win_locale::tr_format!("错误：至少需要选择一个组件"));
            return Some(2);
        }
        Err(err) => {
            eprintln!("{}", win_locale::tr_format!("错误：{err}"));
            return Some(2);
        }
    };
    let takeover_selection =
        match TakeoverSelection::from_cli_csv(takeover_csv.as_deref(), services_csv.as_deref()) {
            Ok(selection) => selection,
            Err(err) => {
                eprintln!("{}", win_locale::tr_format!("错误：{err}"));
                return Some(2);
            }
        };
    let outcome = match install_with_restore_point(
        &selected,
        &dir,
        &takeover_selection,
        |msg, step, total| {
            if total > 0 {
                println!("[{step}/{total}] {msg}");
            } else {
                println!("{msg}");
            }
        },
        |reason| {
            if allow_no_restore_point {
                true
            } else {
                eprintln!(
                    "{}",
                    win_locale::tr_format!(
                        "未能创建系统还原点：{reason}；已取消安装，未写入任何文件。如确认无需还原点，可在命令行添加 --allow-no-restore-point 后重试，或在图形界面中选择继续安装。"
                    )
                );
                false
            }
        },
    ) {
        Ok(outcome) => outcome,
        Err(err) => {
            eprintln!("{}", win_locale::tr_format!("安装失败：{err}"));
            return Some(1);
        }
    };
    match outcome.restore_point_skip {
        Some(RestorePointSkipReason::TestMode) => {
            println!(
                "{}",
                win_locale::tr_format!("系统还原点：测试模式已跳过（仅用于自动化验证）")
            );
        }
        Some(RestorePointSkipReason::SystemRestoreUnavailable) => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "系统还原点：{}（此系统未提供 Windows 系统还原，安装已继续）",
                    outcome.restore_point.description
                )
            );
        }
        Some(RestorePointSkipReason::CreationFailed) => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "系统还原点：未创建（已选择继续安装）{}",
                    outcome.restore_point.description
                )
            );
            if let Some(warning) = &outcome.restore_point.warning {
                println!("{}", win_locale::tr_format!("还原点提示：{warning}"));
            }
        }
        None => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "系统还原点：#{} {}",
                    outcome.restore_point.sequence_number,
                    outcome.restore_point.description
                )
            );
            if let Some(warning) = &outcome.restore_point.warning {
                println!("{}", win_locale::tr_format!("还原点提示：{warning}"));
            }
        }
    }
    let summary = &outcome.summary;
    println!(
        "{}",
        win_locale::tr_format!("安装完成：{}", summary.install_dir.display())
    );
    println!(
        "{}",
        win_locale::tr_format!("组件：{}", components_text(&outcome.manifest.components))
    );
    println!(
        "{}",
        win_locale::tr_format!("文件：{}", summary.files.join(", "))
    );
    if summary.removed_legacy_shortcuts > 0 {
        println!(
            "{}",
            win_locale::tr_format!(
                "快捷方式：不创建（已清理旧版快捷方式 {} 个）",
                summary.removed_legacy_shortcuts
            )
        );
    } else {
        println!(
            "{}",
            win_locale::tr_format!("快捷方式：不创建（组件作为系统功能直接接管使用）")
        );
    }
    if let Some(takeover_summary) = &outcome.takeover_summary {
        println!("{}", win_locale::tr_format!("系统接管：{takeover_summary}"));
    }
    Some(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = takeover::try_run_helper(&args) {
        std::process::exit(code);
    }
    if let Some(code) = restore_point::try_run_helper(&args) {
        std::process::exit(code);
    }
    if let Some(code) = run_cli(&args) {
        std::process::exit(code);
    }
    let code = run_gui();
    std::process::exit(code);
}

// ---------------------------------------------------------------------------
// Native Win32 GUI (Fluent card surface + automation-compatible controls)
// ---------------------------------------------------------------------------

static EDIT_OLD_PROC: AtomicIsize = AtomicIsize::new(0);

fn int_resource(id: usize) -> windows::core::PCWSTR {
    windows::core::PCWSTR(id as *const u16)
}

unsafe fn send_msg(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

unsafe fn set_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    let _ = unsafe { SetWindowTextW(hwnd, windows::core::PCWSTR(text.as_ptr())) };
}

unsafe fn get_item(hwnd: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), id) }.unwrap_or_default()
}

unsafe fn get_text(hwnd: HWND) -> String {
    let mut buffer = [0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buffer[..usize::try_from(len).unwrap_or(0)])
}

unsafe fn is_checked(hwnd: HWND, id: i32) -> bool {
    (unsafe { send_msg(get_item(hwnd, id), BM_GETCHECK_MSG, 0, 0) }) == BST_CHECKED
}

unsafe fn set_checked(hwnd: HWND, id: i32, checked: bool) {
    let state = if checked { BST_CHECKED } else { BST_UNCHECKED };
    unsafe { send_msg(get_item(hwnd, id), BM_SETCHECK_MSG, state as usize, 0) };
}

unsafe fn state_ptr(hwnd: HWND) -> *mut UiState {
    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut UiState }
}

unsafe fn set_status(hwnd: HWND, text: &str) {
    unsafe { set_status_kind(hwnd, text, ui::StatusKind::Info) }
}

unsafe fn set_status_kind(hwnd: HWND, text: &str, kind: ui::StatusKind) {
    unsafe { set_text(get_item(hwnd, ID_STATUS), text) };
    let ptr = unsafe { state_ptr(hwnd) };
    if !ptr.is_null() {
        unsafe {
            (*ptr).status = text.to_string();
            (*ptr).status_kind = kind;
        }
    }
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

unsafe fn set_progress(hwnd: HWND, pos: usize, max: usize) {
    let max = max.max(1);
    let frac = (pos.min(max) as f32) / (max as f32);
    let ptr = unsafe { state_ptr(hwnd) };
    if !ptr.is_null() {
        unsafe { (*ptr).progress = frac };
    }
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

unsafe fn set_controls_enabled(hwnd: HWND, enabled: bool) {
    let mut ids = vec![
        ID_DIR_EDIT,
        ID_BROWSE,
        ID_BTN_ALL,
        ID_BTN_CLEAR,
        ID_BTN_INSTALL,
        ID_BTN_UNINSTALL,
        ID_BTN_CLOSE,
    ];
    ids.extend_from_slice(&COMPONENT_CHECK_IDS);
    ids.extend_from_slice(&TAKEOVER_ROW_IDS);
    for id in ids {
        unsafe {
            let _ = EnableWindow(get_item(hwnd, id), enabled);
        }
    }
    let ptr = unsafe { state_ptr(hwnd) };
    if !ptr.is_null() {
        let state = unsafe { &mut *ptr };
        state.busy = !enabled;
        state.hover = None;
        state.pressed = None;
        if !enabled {
            state.focus = None;
            let edit = unsafe { get_item(hwnd, ID_DIR_EDIT) };
            if unsafe { GetFocus() } == edit {
                let _ = unsafe { SetFocus(Some(hwnd)) };
            }
        }
    }
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

unsafe fn apply_edit_layout(hwnd: HWND) {
    let ptr = unsafe { state_ptr(hwnd) };
    if ptr.is_null() {
        return;
    }
    let edit = unsafe { get_item(hwnd, ID_DIR_EDIT) };
    if edit.0.is_null() {
        return;
    }
    let scale = ui::current_scale(hwnd);
    let (layout, _, _) = ui::layout_for_window(hwnd, scale);
    let new_font = ui::make_edit_font(scale);
    let old_font = unsafe { (*ptr).edit_font };
    unsafe {
        (*ptr).scale = scale;
        (*ptr).edit_font = new_font;
    }
    if !old_font.0.is_null() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(old_font.0));
        }
    }
    unsafe {
        send_msg(edit, WM_SETFONT_MSG, new_font.0 as usize, 1);
    }
    let (x, y, w, h) = ui::scaled_edit_rect(&layout, scale);
    let _ = unsafe { MoveWindow(edit, x, y, w, h, true) };
    let margin = (10.0 * scale).round() as isize;
    let _ = unsafe {
        SendMessageW(
            edit,
            EM_SETMARGINS_MSG,
            Some(WPARAM(3)), // EC_LEFTMARGIN | EC_RIGHTMARGIN
            Some(LPARAM(margin | (margin << 16))),
        )
    };
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_control(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: i32,
    font_raw: *mut c_void,
    hinstance: HINSTANCE,
) -> HWND {
    let class = wide(class);
    let text = wide(text);
    let menu = HMENU(id as isize as *mut c_void);
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::PCWSTR(class.as_ptr()),
            windows::core::PCWSTR(text.as_ptr()),
            WINDOW_STYLE(style),
            x,
            y,
            width,
            height,
            Some(parent),
            Some(menu),
            Some(hinstance),
            None,
        )
    };
    match hwnd {
        Ok(hwnd) => {
            unsafe {
                send_msg(hwnd, WM_SETFONT_MSG, font_raw as usize, 1);
            }
            hwnd
        }
        Err(err) => {
            eprintln!(
                "{}",
                win_locale::tr_format!("创建控件失败：{class:?} / {text:?}: {err}")
            );
            HWND::default()
        }
    }
}

unsafe fn build_ui(parent: HWND, hinstance: HINSTANCE) {
    let stock_font = unsafe { GetStockObject(DEFAULT_GUI_FONT).0 };
    let add = |class: &str, text: &str, style: u32, id: i32| -> HWND {
        unsafe {
            add_control(
                parent,
                class,
                text,
                style | VISIBLE,
                -400,
                -400,
                10,
                10,
                id,
                stock_font,
                hinstance,
            )
        }
    };

    // Offscreen native controls preserve every automation ID and message path;
    // the visible interface is painted by ui::paint().
    add(
        "STATIC",
        win_locale::t("安装 WinShell-RS 组件", "Install WinShell-RS components"),
        STATIC_STYLE,
        ID_TITLE,
    );
    add(
        "STATIC",
        win_locale::t(
            "按需勾选要安装的组件，安装前自动创建系统还原点；安装后默认立即接管 Shell/文件管理器/任务管理器与可选服务，卸载时自动恢复。",
            "Select only the components you need; a system restore point is created before install; Shell/File Explorer/Task Manager and optional services are taken over immediately by default and restored on uninstall.",
        ),
        STATIC_STYLE,
        ID_SUBTITLE,
    );
    add(
        "STATIC",
        win_locale::t("安装目录：", "Install folder:"),
        STATIC_STYLE,
        ID_DIR_LABEL,
    );
    add(
        "STATIC",
        win_locale::t(
            "说明：安装前自动创建系统还原点（需管理员授权）；安装后可立即接管系统功能，卸载自动恢复原设置并仅移除未修改文件。",
            "Note: a system restore point is created before install (requires administrator authorization); system features can be taken over immediately after install, and uninstall restores original settings and removes only unmodified files.",
        ),
        STATIC_STYLE,
        ID_DIR_NOTE,
    );
    add(
        "BUTTON",
        win_locale::t("浏览…", "Browse…"),
        BUTTON_STYLE,
        ID_BROWSE,
    );
    for (index, id) in COMPONENT_IDS.iter().enumerate() {
        let check = add(
            "BUTTON",
            id.title(),
            CHECKBOX_STYLE,
            COMPONENT_CHECK_IDS[index],
        );
        if id.default_selected() {
            unsafe { send_msg(check, BM_SETCHECK_MSG, BST_CHECKED as usize, 0) };
        }
        add(
            "STATIC",
            id.description(),
            STATIC_STYLE,
            COMPONENT_DESC_IDS[index],
        );
    }
    for (index, id) in TAKEOVER_ROW_IDS.iter().enumerate() {
        let label = if index < 3 {
            TakeoverFeature::ALL[index].title()
        } else {
            OptionalService::ALL[index - 3].title()
        };
        let check = add("BUTTON", label, CHECKBOX_STYLE, *id);
        unsafe { send_msg(check, BM_SETCHECK_MSG, BST_CHECKED as usize, 0) };
    }
    add(
        "BUTTON",
        win_locale::t("全选", "Select all"),
        BUTTON_STYLE,
        ID_BTN_ALL,
    );
    add(
        "BUTTON",
        win_locale::t("清空选择", "Clear selection"),
        BUTTON_STYLE,
        ID_BTN_CLEAR,
    );
    add(
        "BUTTON",
        win_locale::t("开始安装", "Install now"),
        BUTTON_STYLE,
        ID_BTN_INSTALL,
    );
    add(
        "BUTTON",
        win_locale::t("关闭", "Close"),
        BUTTON_STYLE,
        ID_BTN_CLOSE,
    );
    add(
        "BUTTON",
        win_locale::t("卸载所选组件", "Uninstall selected"),
        BUTTON_STYLE,
        ID_BTN_UNINSTALL,
    );
    add("STATIC", ui::initial_status(), STATIC_STYLE, ID_STATUS);

    // The only visible native child: a borderless edit placed inside the
    // custom-painted rounded path field.
    let default_dir = default_install_dir().to_string_lossy().into_owned();
    let edit = unsafe {
        add_control(
            parent,
            "EDIT",
            &default_dir,
            EDIT_STYLE,
            50,
            140,
            400,
            30,
            ID_DIR_EDIT,
            stock_font,
            hinstance,
        )
    };
    if !edit.0.is_null() {
        let edit_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            edit_subclass_proc;
        let old = unsafe { SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as usize as isize) };
        EDIT_OLD_PROC.store(old, Ordering::Relaxed);
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == 0x0100 {
        // WM_KEYDOWN: route Tab / Enter / Escape back to the owner window.
        let vk = wparam.0 as u32;
        if vk == 0x09 || vk == 0x0D || vk == 0x1B {
            let shift = (unsafe { GetKeyState(0x10) } as u16 & 0x8000) != 0;
            if let Ok(parent) = unsafe { GetParent(hwnd) } {
                let _ = unsafe {
                    PostMessageW(
                        Some(parent),
                        WM_APP_EDIT_KEY,
                        WPARAM(vk as usize),
                        LPARAM(if shift { 1 } else { 0 }),
                    )
                };
            }
            return LRESULT(0);
        }
    }
    let old = EDIT_OLD_PROC.load(Ordering::Relaxed);
    if old != 0 {
        let proc: WNDPROC = unsafe { transmute(old) };
        unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) }
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

unsafe fn move_focus(hwnd: HWND, shift: bool, from_edit: bool) {
    let ptr = unsafe { state_ptr(hwnd) };
    if ptr.is_null() {
        return;
    }
    let state = unsafe { &mut *ptr };
    let edit = unsafe { get_item(hwnd, ID_DIR_EDIT) };
    let edit_ok = !edit.0.is_null() && unsafe { IsWindowEnabled(edit).as_bool() };
    let ordered: Vec<i32> = if shift {
        FOCUS_ORDER.iter().rev().copied().collect()
    } else {
        FOCUS_ORDER.to_vec()
    };
    let mut target: Option<i32> = None;

    if from_edit {
        target = ordered
            .into_iter()
            .find(|id| ui::control_enabled(hwnd, *id));
    } else if let Some(current) = state.focus {
        if let Some(idx) = FOCUS_ORDER.iter().position(|id| *id == current) {
            let len = FOCUS_ORDER.len();
            for step in 1..len {
                let ni = if shift {
                    (idx + len - step) % len
                } else {
                    (idx + step) % len
                };
                let candidate = FOCUS_ORDER[ni];
                if ui::control_enabled(hwnd, candidate) {
                    target = Some(candidate);
                    break;
                }
            }
        }
        if target.is_none() {
            if edit_ok {
                state.focus = None;
                let _ = unsafe { SetFocus(Some(edit)) };
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                return;
            }
            target = ordered
                .into_iter()
                .find(|id| ui::control_enabled(hwnd, *id));
        }
    } else {
        target = ordered
            .into_iter()
            .find(|id| ui::control_enabled(hwnd, *id));
    }

    if let Some(id) = target {
        state.focus = Some(id);
        let _ = unsafe { SetFocus(Some(hwnd)) };
    } else if edit_ok {
        state.focus = None;
        let _ = unsafe { SetFocus(Some(edit)) };
    }
    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
}

unsafe fn trigger_control(hwnd: HWND, id: i32) {
    if !ui::control_enabled(hwnd, id) {
        return;
    }
    if id == ID_DIR_EDIT {
        let edit = unsafe { get_item(hwnd, ID_DIR_EDIT) };
        if !edit.0.is_null() {
            let _ = unsafe { SetFocus(Some(edit)) };
        }
        return;
    }
    if COMPONENT_CHECK_IDS.contains(&id) || TAKEOVER_ROW_IDS.contains(&id) {
        let control = unsafe { get_item(hwnd, id) };
        let current = unsafe { send_msg(control, BM_GETCHECK_MSG, 0, 0) } == BST_CHECKED;
        unsafe {
            send_msg(
                control,
                BM_SETCHECK_MSG,
                if current { BST_UNCHECKED } else { BST_CHECKED } as usize,
                0,
            );
            let _ = SendMessageW(
                hwnd,
                WM_COMMAND_MSG,
                Some(WPARAM(id as usize)),
                Some(LPARAM(control.0 as isize)),
            );
        }
        return;
    }
    let control = unsafe { get_item(hwnd, id) };
    if !control.0.is_null() {
        unsafe {
            let _ = SendMessageW(control, BM_CLICK_MSG, None, None);
        }
    } else {
        unsafe { handle_command(hwnd, WPARAM(id as usize)) };
    }
}

unsafe fn confirm_continue_without_restore_point(hwnd: HWND, reason: &str) -> bool {
    let text = win_locale::tr_format!(
        "无法创建系统还原点：\n{reason}\n\n是否仍要继续安装？\n选择“是”继续安装；选择“否”取消安装（不会写入任何文件）。"
    );
    let text_w = wide(&text);
    let title_w = wide(win_locale::tr("系统还原点"));
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

unsafe fn do_install(hwnd: HWND) {
    let mut selected = Vec::new();
    for (index, id) in COMPONENT_IDS.iter().enumerate() {
        if unsafe { is_checked(hwnd, COMPONENT_CHECK_IDS[index]) } {
            selected.push(*id);
        }
    }
    if selected.is_empty() {
        unsafe {
            set_status_kind(
                hwnd,
                win_locale::tr("请至少选择一个要安装的组件。"),
                ui::StatusKind::Error,
            )
        };
        return;
    }
    let dir = unsafe { get_text(get_item(hwnd, ID_DIR_EDIT)) };
    let takeover_selection = TakeoverSelection {
        shell: unsafe { is_checked(hwnd, ID_TAKEOVER_SHELL) },
        file_manager: unsafe { is_checked(hwnd, ID_TAKEOVER_FILES) },
        task_manager: unsafe { is_checked(hwnd, ID_TAKEOVER_TASKMGR) },
        services: OptionalService::ALL
            .iter()
            .enumerate()
            .filter(|(index, _)| unsafe { is_checked(hwnd, SERVICE_CHECK_IDS[*index]) })
            .map(|(_, service)| *service)
            .collect(),
    };
    unsafe {
        set_controls_enabled(hwnd, false);
        set_status(
            hwnd,
            win_locale::t("正在准备安装...", "Preparing to install..."),
        );
        set_progress(hwnd, 0, 100);
    }
    let result = install_with_restore_point(
        &selected,
        &dir,
        &takeover_selection,
        |message, step, total| unsafe {
            set_status(hwnd, message);
            let pos = (step * 100).checked_div(total).unwrap_or(0);
            set_progress(hwnd, pos, 100);
        },
        |reason| unsafe { confirm_continue_without_restore_point(hwnd, reason) },
    );
    unsafe {
        set_controls_enabled(hwnd, true);
        match result {
            Ok(outcome) => {
                set_progress(hwnd, 100, 100);
                let summary = &outcome.summary;
                let mut status = win_locale::tf(
                    "安装完成：已安装 {} 个组件，复制 {} 个文件。",
                    "Install complete: {} components installed, {} files copied.",
                    &[
                        &summary.components.len().to_string(),
                        &summary.files.len().to_string(),
                    ],
                );
                if summary.removed_legacy_shortcuts > 0 {
                    status.push_str(&win_locale::tr_format!(
                        " 已清理旧版快捷方式 {} 个。",
                        summary.removed_legacy_shortcuts
                    ));
                }
                match outcome.restore_point_skip {
                    Some(RestorePointSkipReason::TestMode) => {
                        status.push_str(win_locale::tr(" 测试模式已跳过还原点。"));
                    }
                    Some(RestorePointSkipReason::SystemRestoreUnavailable) => {
                        status.push_str(win_locale::tr(
                            " 此系统未安装“系统还原”组件，已选择继续安装且未创建还原点。",
                        ));
                    }
                    Some(RestorePointSkipReason::CreationFailed) => {
                        status.push_str(win_locale::tr(" 系统还原点未创建（已选择继续安装）。"));
                    }
                    None => {
                        status.push_str(&win_locale::tr_format!(
                            " 系统还原点 #{}。",
                            outcome.restore_point.sequence_number
                        ));
                    }
                }
                if let Some(warning) = &outcome.restore_point.warning {
                    status.push_str(&win_locale::tr_format!(" 还原点提示：{warning}"));
                }
                if let Some(takeover) = &outcome.takeover_summary {
                    status.push_str(&format!(" {takeover}。"));
                }
                set_status_kind(hwnd, &status, ui::StatusKind::Success);
            }
            Err(err) => {
                set_progress(hwnd, 0, 100);
                set_status_kind(
                    hwnd,
                    &win_locale::tr_format!("安装失败：{err}"),
                    ui::StatusKind::Error,
                );
            }
        }
    }
}

unsafe fn do_uninstall(hwnd: HWND) {
    let mut selected = Vec::new();
    for (index, id) in COMPONENT_IDS.iter().enumerate() {
        if unsafe { is_checked(hwnd, COMPONENT_CHECK_IDS[index]) } {
            selected.push(*id);
        }
    }
    if selected.is_empty() {
        unsafe {
            set_status_kind(
                hwnd,
                win_locale::t(
                    "请至少勾选一个要卸载的已安装组件。",
                    "Select at least one installed component to uninstall.",
                ),
                ui::StatusKind::Error,
            )
        };
        return;
    }
    let all_selected = selected.len() == COMPONENT_IDS.len();
    let dir = unsafe { get_text(get_item(hwnd, ID_DIR_EDIT)) };
    unsafe {
        set_controls_enabled(hwnd, false);
        set_status(
            hwnd,
            win_locale::t("正在读取安装清单...", "Reading installed manifest..."),
        );
        set_progress(hwnd, 0, 100);
    }
    let result = uninstall::uninstall_selected(
        &dir,
        if all_selected { &[] } else { &selected },
        all_selected,
        |message, step, total| unsafe {
            set_status(hwnd, message);
            let pos = (step * 100).checked_div(total).unwrap_or(0);
            set_progress(hwnd, pos, 100);
        },
    );
    unsafe {
        set_controls_enabled(hwnd, true);
        match result {
            Ok(summary) => {
                set_progress(hwnd, 100, 100);
                let mut status = win_locale::tr_format!(
                    "卸载完成：移除 {} 个文件、{} 个快捷方式；剩余组件：{}。",
                    summary.removed_files.len(),
                    summary.removed_shortcuts.len(),
                    components_text(&summary.remaining_components)
                );
                let skipped = summary.skipped_files.len() + summary.skipped_shortcuts.len();
                if skipped > 0 {
                    let mut items: Vec<&str> = summary
                        .skipped_files
                        .iter()
                        .chain(summary.skipped_shortcuts.iter())
                        .map(String::as_str)
                        .collect();
                    let extra = items.len().saturating_sub(3);
                    items.truncate(3);
                    status.push_str(&win_locale::tr_format!(
                        " 已保留 {skipped} 项：{}",
                        items.join("；")
                    ));
                    if extra > 0 {
                        status.push_str(&win_locale::tr_format!(" 等 {extra} 项"));
                    }
                    status.push('。');
                }
                if summary.dir_removed {
                    status.push_str(win_locale::tr(" 空安装目录已删除。"));
                }
                if !summary.takeover_restored.is_empty() {
                    status.push_str(&win_locale::tr_format!(
                        " 已恢复原系统设置：{}。",
                        summary.takeover_message
                    ));
                }
                set_status_kind(hwnd, &status, ui::StatusKind::Success);
            }
            Err(err) => {
                set_progress(hwnd, 0, 100);
                set_status_kind(
                    hwnd,
                    &win_locale::tr_format!("卸载失败：{err}"),
                    ui::StatusKind::Error,
                );
            }
        }
    }
}

unsafe fn handle_command(hwnd: HWND, wparam: WPARAM) {
    let control_id = (wparam.0 & 0xFFFF) as i32;
    let notification = ((wparam.0 >> 16) & 0xFFFF) as u32;
    if notification != BN_CLICKED && notification != 0 {
        return;
    }
    match control_id {
        ID_BTN_CLOSE => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        ID_BROWSE => {
            let current = unsafe { get_text(get_item(hwnd, ID_DIR_EDIT)) };
            if let Some(folder) = install::browse_for_folder(hwnd, &current) {
                unsafe { set_text(get_item(hwnd, ID_DIR_EDIT), &folder) };
            }
        }
        ID_BTN_ALL => unsafe {
            for id in COMPONENT_CHECK_IDS {
                set_checked(hwnd, id, true);
            }
            for id in TAKEOVER_ROW_IDS {
                set_checked(hwnd, id, true);
            }
            set_status(
                hwnd,
                win_locale::t(
                    "已全选所有组件与系统接管项；可自行取消不需要的项目。",
                    "All components and takeover items selected; you can uncheck anything you do not need.",
                ),
            );
        },
        ID_BTN_CLEAR => unsafe {
            for id in COMPONENT_CHECK_IDS {
                set_checked(hwnd, id, false);
            }
            for id in TAKEOVER_ROW_IDS {
                set_checked(hwnd, id, false);
            }
            set_status(
                hwnd,
                win_locale::tr("已清空组件与系统接管项选择；请勾选至少一个要安装的组件。"),
            );
        },
        ID_BTN_INSTALL => unsafe { do_install(hwnd) },
        ID_BTN_UNINSTALL => unsafe { do_uninstall(hwnd) },
        id if COMPONENT_CHECK_IDS.contains(&id) || TAKEOVER_ROW_IDS.contains(&id) => unsafe {
            set_status(
                hwnd,
                win_locale::tr(
                    "选择已更新：点击“开始安装”安装并接管所选功能，或点击“卸载所选组件”恢复原系统并卸载。",
                ),
            );
        },
        _ => {}
    }
}

unsafe fn set_window_icon(hwnd: HWND, hinstance: HINSTANCE) {
    if let Ok(icon) = unsafe { LoadIconW(Some(hinstance), int_resource(1)) }
        && !icon.0.is_null()
    {
        unsafe {
            send_msg(hwnd, 0x0080, 1, icon.0 as isize); // ICON_BIG
            send_msg(hwnd, 0x0080, 0, icon.0 as isize); // ICON_SMALL
        }
    }
}

unsafe fn update_hover(hwnd: HWND, lparam: LPARAM) {
    let ptr = unsafe { state_ptr(hwnd) };
    if ptr.is_null() {
        return;
    }
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let scale = unsafe { (*ptr).scale.max(1.0) };
    let (layout, _, _) = ui::layout_for_window(hwnd, scale);
    let hit = ui::hit_test(hwnd, layout.lw, layout.lh, x / scale, y / scale)
        .filter(|id| *id != ID_DIR_EDIT && ui::control_enabled(hwnd, *id));
    let state = unsafe { &mut *ptr };
    if state.hover != hit {
        state.hover = hit;
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { state_ptr(hwnd) };
    match msg {
        WM_PAINT => {
            if ptr.is_null() {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            unsafe { ui::paint(hwnd, &mut *ptr) };
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_COMMAND_MSG => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let notif = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_DIR_EDIT {
                // EN_CHANGE fires for every typed character; the native EDIT
                // repaints itself, so only focus transitions need a parent repaint.
                if notif == EN_SETFOCUS || notif == EN_KILLFOCUS {
                    if notif == EN_SETFOCUS && !ptr.is_null() {
                        unsafe { (*ptr).focus = None };
                    }
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                return LRESULT(0);
            }
            unsafe { handle_command(hwnd, wparam) };
            LRESULT(0)
        }
        WM_CTLCOLOREDIT_MSG => {
            let hdc = HDC(wparam.0 as *mut c_void);
            unsafe {
                let _ = SetBkColor(hdc, COLORREF(0x00FF_FFFF));
                let _ = SetTextColor(hdc, COLORREF(0x0030_241B));
            }
            let brush = unsafe { HBRUSH(GetStockObject(WHITE_BRUSH).0) };
            LRESULT(brush.0 as isize)
        }
        WM_CTLCOLORSTATIC_MSG => {
            let brush = unsafe { HBRUSH(GetStockObject(WHITE_BRUSH).0) };
            LRESULT(brush.0 as isize)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let scale = if ptr.is_null() {
                1.0
            } else {
                unsafe { (*ptr).scale.max(1.0) }
            };
            let (layout, _, _) = ui::layout_for_window(hwnd, scale);
            let hit = ui::hit_test(hwnd, layout.lw, layout.lh, x / scale, y / scale);
            if let Some(id) = hit {
                if id == ID_DIR_EDIT {
                    if !ptr.is_null() {
                        unsafe { (*ptr).focus = None };
                    }
                    let edit = unsafe { get_item(hwnd, ID_DIR_EDIT) };
                    let _ = unsafe { SetFocus(Some(edit)) };
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                    return LRESULT(0);
                }
                if ui::control_enabled(hwnd, id) {
                    let _ = unsafe { SetFocus(Some(hwnd)) };
                    if !ptr.is_null() {
                        let state = unsafe { &mut *ptr };
                        state.focus = Some(id);
                        state.pressed = Some(id);
                        state.hover = Some(id);
                    }
                    unsafe {
                        SetCapture(hwnd);
                    }
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
            } else {
                let _ = unsafe { SetFocus(Some(hwnd)) };
                if !ptr.is_null() {
                    unsafe { (*ptr).focus = None };
                }
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            unsafe { update_hover(hwnd, lparam) };
            if !ptr.is_null() {
                let need_track = unsafe { !(*ptr).mouse_tracked };
                if need_track {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let ok = unsafe { TrackMouseEvent(&mut tme) }.is_ok();
                    unsafe { (*ptr).mouse_tracked = ok };
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            let changed = if ptr.is_null() {
                false
            } else {
                unsafe {
                    let state = &mut *ptr;
                    state.mouse_tracked = false;
                    let changed = state.hover.is_some() || state.pressed.is_some();
                    state.hover = None;
                    state.pressed = None;
                    changed
                }
            };
            if changed {
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let scale = if ptr.is_null() {
                1.0
            } else {
                unsafe { (*ptr).scale.max(1.0) }
            };
            let (layout, _, _) = ui::layout_for_window(hwnd, scale);
            let hit = ui::hit_test(hwnd, layout.lw, layout.lh, x / scale, y / scale);
            let pressed = if ptr.is_null() {
                None
            } else {
                unsafe { (*ptr).pressed.take() }
            };
            let _ = unsafe { ReleaseCapture() };
            if pressed.is_some() {
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            if let Some(id) = pressed
                && hit == Some(id)
                && ui::control_enabled(hwnd, id)
            {
                unsafe { trigger_control(hwnd, id) };
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hit_code = (lparam.0 & 0xFFFF) as u32;
            if hit_code == 1 && !ptr.is_null() {
                let mut pt = windows::Win32::Foundation::POINT::default();
                let ok = unsafe { GetCursorPos(&mut pt).is_ok() };
                if ok {
                    let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                    let scale = unsafe { (*ptr).scale.max(1.0) };
                    let (layout, _, _) = ui::layout_for_window(hwnd, scale);
                    if let Some(id) = ui::hit_test(
                        hwnd,
                        layout.lw,
                        layout.lh,
                        pt.x as f32 / scale,
                        pt.y as f32 / scale,
                    ) && id != ID_DIR_EDIT
                        && ui::control_enabled(hwnd, id)
                        && let Ok(cursor) = unsafe { LoadCursorW(None, IDC_HAND) }
                    {
                        unsafe {
                            SetCursor(Some(cursor));
                        }
                        return LRESULT(1);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            match vk {
                0x09 => {
                    let shift = (unsafe { GetKeyState(0x10) } as u16 & 0x8000) != 0;
                    unsafe { move_focus(hwnd, shift, false) };
                    LRESULT(0)
                }
                0x20 | 0x0D => {
                    if !ptr.is_null()
                        && let Some(id) = unsafe { (*ptr).focus }
                    {
                        unsafe { trigger_control(hwnd, id) };
                    }
                    LRESULT(0)
                }
                0x1B => {
                    let busy = !ptr.is_null() && unsafe { (*ptr).busy };
                    if !busy {
                        let _ = unsafe { DestroyWindow(hwnd) };
                    }
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_APP_EDIT_KEY => {
            let vk = wparam.0 as u32;
            let shift = lparam.0 != 0;
            match vk {
                0x09 => unsafe { move_focus(hwnd, shift, true) },
                0x0D => {
                    if ui::control_enabled(hwnd, ID_BTN_INSTALL) {
                        unsafe { trigger_control(hwnd, ID_BTN_INSTALL) };
                    }
                }
                0x1B => {
                    let busy = !ptr.is_null() && unsafe { (*ptr).busy };
                    if !busy {
                        let _ = unsafe { DestroyWindow(hwnd) };
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_SETFOCUS => {
            // Focus reveals only via keyboard navigation or explicit clicks;
            // regaining window activation keeps whatever control had focus.
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_SIZE => {
            unsafe { apply_edit_layout(hwnd) };
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if !ptr.is_null() && dpi > 0 {
                unsafe {
                    (*ptr).scale = ui::scale_from_dpi(dpi);
                }
            }
            if lparam.0 != 0 {
                let suggested = unsafe { *(lparam.0 as *const RECT) };
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                            | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
                    )
                };
            }
            unsafe { apply_edit_layout(hwnd) };
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            LRESULT(0)
        }
        WM_CLOSE_MSG => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY_MSG => {
            if !ptr.is_null() {
                unsafe {
                    if !(*ptr).edit_font.0.is_null() {
                        let _ = DeleteObject(HGDIOBJ((*ptr).edit_font.0));
                        (*ptr).edit_font = HFONT::default();
                    }
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ptr));
                }
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn run_gui() -> i32 {
    unsafe {
        let console = GetConsoleWindow();
        if !console.0.is_null() {
            let _ = ShowWindow(console, SW_HIDE);
        }

        let token = ui::gdiplus_startup();
        if token == 0 {
            eprintln!(
                "{}",
                win_locale::tr_format!("初始化 GDI+ 失败，无法绘制安装器界面。")
            );
            return 1;
        }

        let controls = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&controls);

        let hmodule = match GetModuleHandleW(None) {
            Ok(module) => module,
            Err(err) => {
                eprintln!("{}", win_locale::tr_format!("获取模块句柄失败：{err}"));
                ui::gdiplus_shutdown(token);
                return 1;
            }
        };
        let hinstance = HINSTANCE(hmodule.0);
        let class_name = wide(WINDOW_CLASS);
        let class_icon = LoadIconW(Some(hinstance), int_resource(1)).unwrap_or_default();
        let wndclass = WNDCLASSW {
            style: WNDCLASS_STYLES(0x0003), // CS_HREDRAW | CS_VREDRAW
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hIcon: class_icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH(null_mut()),
            lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassW(&wndclass);

        let init_scale = ui::scale_from_dpi(GetDpiForSystem());
        let width = (820.0 * init_scale).round() as i32;
        let height = (900.0 * init_scale).round() as i32;
        let title = wide(&format!(
            "WinShell-RS {} v{}",
            win_locale::t("安装器", "Installer"),
            env!("CARGO_PKG_VERSION")
        ));
        let style = 0x02CA_0000u32; // WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::PCWSTR(class_name.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
            WINDOW_STYLE(style),
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            None,
            None,
            Some(hinstance),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(err) => {
                eprintln!("{}", win_locale::tr_format!("创建安装器窗口失败：{err}"));
                ui::gdiplus_shutdown(token);
                return 1;
            }
        };

        let scale = ui::current_scale(hwnd);
        let state = Box::new(UiState {
            status: ui::initial_status().to_string(),
            status_kind: ui::StatusKind::Info,
            progress: 0.0,
            hover: None,
            pressed: None,
            focus: None,
            scale,
            busy: false,
            mouse_tracked: false,
            edit_font: HFONT::default(),
            frame_cache: None,
            fonts: None,
        });
        let ptr = Box::into_raw(state);
        let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        set_window_icon(hwnd, hinstance);
        build_ui(hwnd, hinstance);
        apply_edit_layout(hwnd);

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }

        ui::gdiplus_shutdown(token);
        0
    }
}
