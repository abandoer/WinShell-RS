//! Native Windows 11 desktop / desktop-icon context menus.
//!
//! The desktop window lives at the bottom of the Z-order, so rendering a menu
//! inside that GPUI window made it invisible behind any open application. A
//! real topmost Win32 popup menu (`TrackPopupMenuEx` hosted by the shared
//! invisible owner in `popup_owner`) is always above applications, gets the
//! native Windows 11 dark Fluent menu styling, supports keyboard navigation
//! and closes automatically when clicking outside.

use std::path::PathBuf;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_DISABLED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_NULL,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopSortChoice {
    Name,
    Size,
    Type,
    Date,
}

impl DesktopSortChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => win_locale::tr("名称"),
            Self::Size => win_locale::tr("大小"),
            Self::Type => win_locale::tr("项目类型"),
            Self::Date => win_locale::tr("修改日期"),
        }
    }

    fn command(self) -> u32 {
        match self {
            Self::Name => 4001,
            Self::Size => 4002,
            Self::Type => 4003,
            Self::Date => 4004,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopMenuTarget {
    Background,
    RecycleBin {
        path: PathBuf,
        /// True when the Recycle Bin has no items; Windows renders
        /// “清空回收站” grayed out and non-clickable in that state.
        empty: bool,
    },
    ThisPc {
        path: PathBuf,
    },
    /// Other shell namespace items (e.g. Control Panel) that can be opened or
    /// inspected but must not be renamed or deleted.
    Other {
        path: PathBuf,
    },
    Entry {
        path: PathBuf,
        is_dir: bool,
        pinned_quick: bool,
    },
    /// Two or more selected desktop entries. Windows shows a single context
    /// menu for the whole selection (Open/Delete/Properties + "显示更多选项")
    /// instead of silently discarding the multi-selection.
    Multi {
        paths: Vec<PathBuf>,
        all_dirs: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopMenuAction {
    Open(PathBuf),
    ManageThisPc,
    EmptyRecycleBin,
    Rename(PathBuf),
    Delete(PathBuf),
    ToggleQuickAccess(PathBuf),
    Properties(PathBuf),
    OpenMany(Vec<PathBuf>),
    DeleteMany(Vec<PathBuf>),
    PropertiesMany(Vec<PathBuf>),
    /// Opens the real Shell `IContextMenu` for these paths; it contains the
    /// full classic Windows 10 menu and every registered third-party verb
    /// (7-Zip, TortoiseGit, VS Code, "打开方式", "发送到", ...).
    ShowShellMenu(Vec<PathBuf>),
    /// Opens the real Shell desktop background context menu.
    ShowShellBackgroundMenu,
    Refresh,
    NewFolder,
    NewTextDocument,
    NewShortcut,
    DisplaySettings,
    Personalize,
    Sort(DesktopSortChoice),
}

const MENU_REFRESH: u32 = 4010;
const MENU_NEW_FOLDER: u32 = 4020;
const MENU_NEW_TEXT: u32 = 4021;
const MENU_NEW_SHORTCUT: u32 = 4022;
const MENU_DISPLAY_SETTINGS: u32 = 4030;
const MENU_PERSONALIZE: u32 = 4031;
const MENU_BACKGROUND_MORE: u32 = 4040;

const MENU_ENTRY_OPEN: u32 = 4200;
const MENU_ENTRY_RENAME: u32 = 4201;
const MENU_ENTRY_DELETE: u32 = 4202;
const MENU_ENTRY_PIN: u32 = 4203;
const MENU_ENTRY_PROPERTIES: u32 = 4204;
const MENU_ENTRY_MORE: u32 = 4205;

const MENU_RECYCLE_OPEN: u32 = 4300;
const MENU_RECYCLE_EMPTY: u32 = 4301;
const MENU_RECYCLE_PROPERTIES: u32 = 4302;
const MENU_RECYCLE_MORE: u32 = 4303;

const MENU_THIS_PC_OPEN: u32 = 4400;
const MENU_THIS_PC_MANAGE: u32 = 4401;
const MENU_THIS_PC_PROPERTIES: u32 = 4402;
const MENU_THIS_PC_MORE: u32 = 4403;

const MENU_OTHER_OPEN: u32 = 4500;
const MENU_OTHER_PROPERTIES: u32 = 4501;
const MENU_OTHER_MORE: u32 = 4502;

const MENU_MULTI_OPEN: u32 = 4600;
const MENU_MULTI_DELETE: u32 = 4601;
const MENU_MULTI_PROPERTIES: u32 = 4602;
const MENU_MULTI_MORE: u32 = 4603;

/// Pure command-id → action mapping for the modern and classic desktop menus.
/// Exposed for unit tests and shared by the native menu loop below.
pub fn desktop_menu_action_for_command(
    command: u32,
    target: &DesktopMenuTarget,
) -> Option<DesktopMenuAction> {
    if command == 0 {
        return None;
    }
    match target {
        DesktopMenuTarget::Background => match command {
            4001 => Some(DesktopMenuAction::Sort(DesktopSortChoice::Name)),
            4002 => Some(DesktopMenuAction::Sort(DesktopSortChoice::Size)),
            4003 => Some(DesktopMenuAction::Sort(DesktopSortChoice::Type)),
            4004 => Some(DesktopMenuAction::Sort(DesktopSortChoice::Date)),
            MENU_REFRESH => Some(DesktopMenuAction::Refresh),
            MENU_NEW_FOLDER => Some(DesktopMenuAction::NewFolder),
            MENU_NEW_TEXT => Some(DesktopMenuAction::NewTextDocument),
            MENU_NEW_SHORTCUT => Some(DesktopMenuAction::NewShortcut),
            MENU_DISPLAY_SETTINGS => Some(DesktopMenuAction::DisplaySettings),
            MENU_PERSONALIZE => Some(DesktopMenuAction::Personalize),
            MENU_BACKGROUND_MORE => Some(DesktopMenuAction::ShowShellBackgroundMenu),
            _ => None,
        },
        DesktopMenuTarget::RecycleBin { path, .. } => match command {
            MENU_RECYCLE_OPEN => Some(DesktopMenuAction::Open(path.clone())),
            MENU_RECYCLE_EMPTY => Some(DesktopMenuAction::EmptyRecycleBin),
            MENU_RECYCLE_PROPERTIES => Some(DesktopMenuAction::Properties(path.clone())),
            _ => None,
        },
        DesktopMenuTarget::ThisPc { path } => match command {
            MENU_THIS_PC_OPEN => Some(DesktopMenuAction::Open(path.clone())),
            MENU_THIS_PC_MANAGE => Some(DesktopMenuAction::ManageThisPc),
            MENU_THIS_PC_PROPERTIES => Some(DesktopMenuAction::Properties(path.clone())),
            _ => None,
        },
        DesktopMenuTarget::Other { path } => match command {
            MENU_OTHER_OPEN => Some(DesktopMenuAction::Open(path.clone())),
            MENU_OTHER_PROPERTIES => Some(DesktopMenuAction::Properties(path.clone())),
            _ => None,
        },
        DesktopMenuTarget::Entry { path, .. } => match command {
            MENU_ENTRY_OPEN => Some(DesktopMenuAction::Open(path.clone())),
            MENU_ENTRY_RENAME => Some(DesktopMenuAction::Rename(path.clone())),
            MENU_ENTRY_DELETE => Some(DesktopMenuAction::Delete(path.clone())),
            MENU_ENTRY_PIN => Some(DesktopMenuAction::ToggleQuickAccess(path.clone())),
            MENU_ENTRY_PROPERTIES => Some(DesktopMenuAction::Properties(path.clone())),
            MENU_ENTRY_MORE => Some(DesktopMenuAction::ShowShellMenu(vec![path.clone()])),
            _ => None,
        },
        DesktopMenuTarget::Multi { paths, .. } => match command {
            MENU_MULTI_OPEN => Some(DesktopMenuAction::OpenMany(paths.clone())),
            MENU_MULTI_DELETE => Some(DesktopMenuAction::DeleteMany(paths.clone())),
            MENU_MULTI_PROPERTIES => Some(DesktopMenuAction::PropertiesMany(paths.clone())),
            MENU_MULTI_MORE => Some(DesktopMenuAction::ShowShellMenu(paths.clone())),
            _ => None,
        },
    }
}

fn show_more_command(target: &DesktopMenuTarget) -> u32 {
    match target {
        DesktopMenuTarget::Background => MENU_BACKGROUND_MORE,
        DesktopMenuTarget::RecycleBin { .. } => MENU_RECYCLE_MORE,
        DesktopMenuTarget::ThisPc { .. } => MENU_THIS_PC_MORE,
        DesktopMenuTarget::Other { .. } => MENU_OTHER_MORE,
        DesktopMenuTarget::Entry { .. } => MENU_ENTRY_MORE,
        DesktopMenuTarget::Multi { .. } => MENU_MULTI_MORE,
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn append_item(
    menu: HMENU,
    flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS,
    id: u32,
    label: &str,
) {
    let text = wide(label);
    let _ = unsafe { AppendMenuW(menu, flags, id as usize, PCWSTR(text.as_ptr())) };
}

unsafe fn append_sort_submenu(menu: HMENU, current: DesktopSortChoice) {
    let Ok(submenu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    for choice in [
        DesktopSortChoice::Name,
        DesktopSortChoice::Size,
        DesktopSortChoice::Type,
        DesktopSortChoice::Date,
    ] {
        let flags = if choice == current {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        unsafe { append_item(submenu, flags, choice.command(), choice.label()) };
    }
    let label = wide(win_locale::tr("排序方式"));
    let _ = unsafe { AppendMenuW(menu, MF_POPUP, submenu.0 as usize, PCWSTR(label.as_ptr())) };
}

unsafe fn append_new_submenu(menu: HMENU) {
    let Ok(submenu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    unsafe {
        append_item(
            submenu,
            MF_STRING,
            MENU_NEW_FOLDER,
            win_locale::tr("文件夹"),
        );
        append_item(
            submenu,
            MF_STRING,
            MENU_NEW_TEXT,
            win_locale::tr("文本文档"),
        );
        append_item(
            submenu,
            MF_STRING,
            MENU_NEW_SHORTCUT,
            win_locale::tr("快捷方式"),
        );
    }
    let label = wide(win_locale::tr("新建"));
    let _ = unsafe { AppendMenuW(menu, MF_POPUP, submenu.0 as usize, PCWSTR(label.as_ptr())) };
}

unsafe fn append_background_items(menu: HMENU, classic: bool, sort_choice: DesktopSortChoice) {
    unsafe {
        append_sort_submenu(menu, sort_choice);
        append_item(menu, MF_STRING, MENU_REFRESH, win_locale::tr("刷新"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_new_submenu(menu);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu,
            MF_STRING,
            MENU_DISPLAY_SETTINGS,
            win_locale::tr("显示设置"),
        );
        append_item(menu, MF_STRING, MENU_PERSONALIZE, win_locale::tr("个性化"));
        if !classic {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                MF_STRING,
                MENU_BACKGROUND_MORE,
                win_locale::tr("显示更多选项"),
            );
        }
    }
}

unsafe fn append_entry_items(menu: HMENU, classic: bool, pinned_quick: bool) {
    unsafe {
        append_item(menu, MF_STRING, MENU_ENTRY_OPEN, win_locale::tr("打开"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(menu, MF_STRING, MENU_ENTRY_RENAME, win_locale::tr("重命名"));
        append_item(menu, MF_STRING, MENU_ENTRY_DELETE, win_locale::tr("删除"));
        append_item(
            menu,
            MF_STRING,
            MENU_ENTRY_PIN,
            if pinned_quick {
                win_locale::tr("从快速访问取消固定")
            } else {
                win_locale::tr("固定到快速访问")
            },
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu,
            MF_STRING,
            MENU_ENTRY_PROPERTIES,
            win_locale::tr("属性"),
        );
        if !classic {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                MF_STRING,
                MENU_ENTRY_MORE,
                win_locale::tr("显示更多选项"),
            );
        }
    }
}

fn recycle_empty_item_flags(empty: bool) -> MENU_ITEM_FLAGS {
    if empty {
        MF_STRING | MF_GRAYED | MF_DISABLED
    } else {
        MF_STRING
    }
}

unsafe fn append_recycle_items(menu: HMENU, classic: bool, empty: bool) {
    unsafe {
        append_item(menu, MF_STRING, MENU_RECYCLE_OPEN, win_locale::tr("打开"));
        append_item(
            menu,
            recycle_empty_item_flags(empty),
            MENU_RECYCLE_EMPTY,
            win_locale::tr("清空回收站"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu,
            MF_STRING,
            MENU_RECYCLE_PROPERTIES,
            win_locale::tr("属性"),
        );
        if !classic {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                MF_STRING,
                MENU_RECYCLE_MORE,
                win_locale::tr("显示更多选项"),
            );
        }
    }
}

unsafe fn append_this_pc_items(menu: HMENU, classic: bool) {
    unsafe {
        append_item(menu, MF_STRING, MENU_THIS_PC_OPEN, win_locale::tr("打开"));
        append_item(menu, MF_STRING, MENU_THIS_PC_MANAGE, win_locale::tr("管理"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu,
            MF_STRING,
            MENU_THIS_PC_PROPERTIES,
            win_locale::tr("属性"),
        );
        if !classic {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                MF_STRING,
                MENU_THIS_PC_MORE,
                win_locale::tr("显示更多选项"),
            );
        }
    }
}

unsafe fn append_other_items(menu: HMENU, classic: bool) {
    unsafe {
        append_item(menu, MF_STRING, MENU_OTHER_OPEN, win_locale::tr("打开"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu,
            MF_STRING,
            MENU_OTHER_PROPERTIES,
            win_locale::tr("属性"),
        );
        if !classic {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                MF_STRING,
                MENU_OTHER_MORE,
                win_locale::tr("显示更多选项"),
            );
        }
    }
}

unsafe fn append_multi_items(menu: HMENU, classic: bool, all_dirs: bool, count: usize) {
    unsafe {
        append_item(menu, MF_STRING, MENU_MULTI_OPEN, win_locale::tr("打开"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_item(
            menu,
            MF_STRING,
            MENU_MULTI_DELETE,
            if all_dirs {
                win_locale::tr("删除文件夹")
            } else {
                win_locale::tr("删除")
            },
        );
        append_item(
            menu,
            MF_STRING,
            MENU_MULTI_PROPERTIES,
            &win_locale::tr_format!("属性（{count} 个项目）"),
        );
        if !classic {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            append_item(
                menu,
                MF_STRING,
                MENU_MULTI_MORE,
                win_locale::tr("显示更多选项"),
            );
        }
    }
}

fn build_menu(
    target: &DesktopMenuTarget,
    classic: bool,
    sort_choice: DesktopSortChoice,
) -> Option<HMENU> {
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    unsafe {
        match target {
            DesktopMenuTarget::Background => append_background_items(menu, classic, sort_choice),
            DesktopMenuTarget::RecycleBin { empty, .. } => {
                append_recycle_items(menu, classic, *empty)
            }
            DesktopMenuTarget::ThisPc { .. } => append_this_pc_items(menu, classic),
            DesktopMenuTarget::Other { .. } => append_other_items(menu, classic),
            DesktopMenuTarget::Entry { pinned_quick, .. } => {
                append_entry_items(menu, classic, *pinned_quick)
            }
            DesktopMenuTarget::Multi {
                paths, all_dirs, ..
            } => append_multi_items(menu, classic, *all_dirs, paths.len()),
        }
    }
    Some(menu)
}

/// Shows the native Windows 11 desktop context menu at physical screen
/// coordinates `(screen_x, screen_y)` and blocks until the user picks an item,
/// switches to "显示更多选项", or dismisses the menu. Must be called on a
/// worker thread like the taskbar menus because `TrackPopupMenuEx` runs a
/// modal message loop.
pub fn show_desktop_menu(
    screen_x: i32,
    screen_y: i32,
    target: &DesktopMenuTarget,
    sort_choice: DesktopSortChoice,
) -> Option<DesktopMenuAction> {
    let owner_window = super::popup_owner::PopupMenuOwner::create(screen_x, screen_y)?;
    let owner = owner_window.hwnd();
    unsafe { super::popup_owner::enable_dark_native_menus(owner) };
    let more_id = show_more_command(target);
    let mut classic = false;
    loop {
        let Some(menu) = build_menu(target, classic, sort_choice) else {
            break None;
        };
        let command = super::popup_owner::track_popup_menu_following_right_click(
            menu,
            TPM_RIGHTBUTTON.0 | TPM_RETURNCMD.0 | TPM_NONOTIFY.0,
            screen_x,
            screen_y,
            owner,
        );
        let _ = unsafe { DestroyMenu(menu) };
        let id = command as u32;
        if id == 0 {
            let _ = unsafe { PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0)) };
            break None;
        }
        let virtual_more = matches!(
            target,
            DesktopMenuTarget::RecycleBin { .. }
                | DesktopMenuTarget::ThisPc { .. }
                | DesktopMenuTarget::Other { .. }
        );
        if !classic && virtual_more && id == more_id {
            classic = true;
            continue;
        }
        let _ = unsafe { PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0)) };
        break desktop_menu_action_for_command(id, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> DesktopMenuTarget {
        DesktopMenuTarget::Entry {
            path: PathBuf::from(r"C:\Users\example\Desktop\demo.txt"),
            is_dir: false,
            pinned_quick: true,
        }
    }

    #[test]
    fn background_commands_map_to_aligned_actions() {
        for (command, action) in [
            (4001, DesktopMenuAction::Sort(DesktopSortChoice::Name)),
            (4002, DesktopMenuAction::Sort(DesktopSortChoice::Size)),
            (4003, DesktopMenuAction::Sort(DesktopSortChoice::Type)),
            (4004, DesktopMenuAction::Sort(DesktopSortChoice::Date)),
            (MENU_REFRESH, DesktopMenuAction::Refresh),
            (MENU_NEW_FOLDER, DesktopMenuAction::NewFolder),
            (MENU_NEW_TEXT, DesktopMenuAction::NewTextDocument),
            (MENU_NEW_SHORTCUT, DesktopMenuAction::NewShortcut),
            (MENU_DISPLAY_SETTINGS, DesktopMenuAction::DisplaySettings),
            (MENU_PERSONALIZE, DesktopMenuAction::Personalize),
        ] {
            assert_eq!(
                desktop_menu_action_for_command(command, &DesktopMenuTarget::Background),
                Some(action)
            );
        }
        assert_eq!(
            desktop_menu_action_for_command(MENU_BACKGROUND_MORE, &DesktopMenuTarget::Background),
            Some(DesktopMenuAction::ShowShellBackgroundMenu)
        );
    }

    #[test]
    fn multi_selection_menu_maps_to_batch_actions_and_full_shell_menu() {
        let paths = vec![
            PathBuf::from(r"C:\Users\example\Desktop\a.txt"),
            PathBuf::from(r"C:\Users\example\Desktop\b.txt"),
        ];
        let target = DesktopMenuTarget::Multi {
            paths: paths.clone(),
            all_dirs: false,
        };
        assert_eq!(
            desktop_menu_action_for_command(MENU_MULTI_OPEN, &target),
            Some(DesktopMenuAction::OpenMany(paths.clone()))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_MULTI_DELETE, &target),
            Some(DesktopMenuAction::DeleteMany(paths.clone()))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_MULTI_PROPERTIES, &target),
            Some(DesktopMenuAction::PropertiesMany(paths.clone()))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_MULTI_MORE, &target),
            Some(DesktopMenuAction::ShowShellMenu(paths.clone()))
        );
        assert_eq!(
            desktop_menu_action_for_command(
                MENU_ENTRY_MORE,
                &DesktopMenuTarget::Entry {
                    path: paths[0].clone(),
                    is_dir: false,
                    pinned_quick: false,
                }
            ),
            Some(DesktopMenuAction::ShowShellMenu(vec![paths[0].clone()]))
        );
    }

    #[test]
    fn icon_commands_map_to_open_rename_delete_pin_and_properties() {
        let target = entry();
        assert_eq!(
            desktop_menu_action_for_command(MENU_ENTRY_OPEN, &target),
            Some(DesktopMenuAction::Open(PathBuf::from(
                r"C:\Users\example\Desktop\demo.txt"
            )))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_ENTRY_RENAME, &target),
            Some(DesktopMenuAction::Rename(PathBuf::from(
                r"C:\Users\example\Desktop\demo.txt"
            )))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_ENTRY_DELETE, &target),
            Some(DesktopMenuAction::Delete(PathBuf::from(
                r"C:\Users\example\Desktop\demo.txt"
            )))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_ENTRY_PIN, &target),
            Some(DesktopMenuAction::ToggleQuickAccess(PathBuf::from(
                r"C:\Users\example\Desktop\demo.txt"
            )))
        );
        assert_eq!(
            desktop_menu_action_for_command(MENU_ENTRY_PROPERTIES, &target),
            Some(DesktopMenuAction::Properties(PathBuf::from(
                r"C:\Users\example\Desktop\demo.txt"
            )))
        );
    }

    #[test]
    fn recycle_bin_and_this_pc_include_primary_actions() {
        let recycle = DesktopMenuTarget::RecycleBin {
            path: PathBuf::from("shell:::{645FF040-5081-101B-9F08-00AA002F954E}"),
            empty: false,
        };
        assert!(matches!(
            desktop_menu_action_for_command(MENU_RECYCLE_OPEN, &recycle),
            Some(DesktopMenuAction::Open(_))
        ));
        assert_eq!(
            desktop_menu_action_for_command(MENU_RECYCLE_EMPTY, &recycle),
            Some(DesktopMenuAction::EmptyRecycleBin)
        );
        let this_pc = DesktopMenuTarget::ThisPc {
            path: PathBuf::from("shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
        };
        assert_eq!(
            desktop_menu_action_for_command(MENU_THIS_PC_MANAGE, &this_pc),
            Some(DesktopMenuAction::ManageThisPc)
        );
        assert!(matches!(
            desktop_menu_action_for_command(MENU_THIS_PC_OPEN, &this_pc),
            Some(DesktopMenuAction::Open(_))
        ));
    }

    #[test]
    fn empty_recycle_bin_menu_item_is_grayed_and_disabled() {
        let enabled = recycle_empty_item_flags(false);
        assert_eq!(enabled, MF_STRING);
        let empty = recycle_empty_item_flags(true);
        assert!(empty.contains(MF_GRAYED));
        assert!(empty.contains(MF_DISABLED));
        assert!(!empty.contains(MF_CHECKED));
    }
}
