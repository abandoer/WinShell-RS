//! Windows 11 Win+X (right-click Start) menu: model, native popup rendering
//! and stable command-id mapping. Rendering uses the same documented Win32
//! `TrackPopupMenuEx` path as the taskbar pinned-app menu, so the popup is a
//! real top-level system menu (dark-themed and rounded by Windows 11).

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_NULL,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WinXAction {
    InstalledApps,
    Terminal,
    TerminalAdmin,
    Settings,
    FileExplorer,
    Search,
    Run,
    SignOut,
    Sleep,
    Shutdown,
    Restart,
    Desktop,
    Lock,
    TaskManager,
    DeviceManager,
    NetworkConnections,
    DiskManagement,
    ComputerManagement,
    PowerOptions,
    SystemAbout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinXEntryKind {
    Item(WinXAction),
    Separator,
    /// Submenu header "关机或注销"; its children follow immediately.
    PowerSubmenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinXEntry {
    pub id: u32,
    pub label: &'static str,
    pub kind: WinXEntryKind,
}

pub const WM_X_POWER_SUBMENU_ID: u32 = 1100;

/// Complete Win+X menu in Windows 11 order (modern shell destinations first,
/// classic administrative tools below the separator).
pub const WIN_X_ENTRIES: &[WinXEntry] = &[
    WinXEntry {
        id: 1001,
        label: "已安装的应用",
        kind: WinXEntryKind::Item(WinXAction::InstalledApps),
    },
    WinXEntry {
        id: 1002,
        label: "终端",
        kind: WinXEntryKind::Item(WinXAction::Terminal),
    },
    WinXEntry {
        id: 1003,
        label: "终端(管理员)",
        kind: WinXEntryKind::Item(WinXAction::TerminalAdmin),
    },
    WinXEntry {
        id: 1004,
        label: "设置",
        kind: WinXEntryKind::Item(WinXAction::Settings),
    },
    WinXEntry {
        id: 1005,
        label: "文件资源管理器",
        kind: WinXEntryKind::Item(WinXAction::FileExplorer),
    },
    WinXEntry {
        id: 1006,
        label: "搜索",
        kind: WinXEntryKind::Item(WinXAction::Search),
    },
    WinXEntry {
        id: 1007,
        label: "运行",
        kind: WinXEntryKind::Item(WinXAction::Run),
    },
    WinXEntry {
        id: WM_X_POWER_SUBMENU_ID,
        label: "关机或注销",
        kind: WinXEntryKind::PowerSubmenu,
    },
    WinXEntry {
        id: 1008,
        label: "桌面",
        kind: WinXEntryKind::Item(WinXAction::Desktop),
    },
    WinXEntry {
        id: 1009,
        label: "锁定",
        kind: WinXEntryKind::Item(WinXAction::Lock),
    },
    WinXEntry {
        id: 0,
        label: "",
        kind: WinXEntryKind::Separator,
    },
    WinXEntry {
        id: 1010,
        label: "任务管理器",
        kind: WinXEntryKind::Item(WinXAction::TaskManager),
    },
    WinXEntry {
        id: 1011,
        label: "设备管理器",
        kind: WinXEntryKind::Item(WinXAction::DeviceManager),
    },
    WinXEntry {
        id: 1012,
        label: "网络连接",
        kind: WinXEntryKind::Item(WinXAction::NetworkConnections),
    },
    WinXEntry {
        id: 1013,
        label: "磁盘管理",
        kind: WinXEntryKind::Item(WinXAction::DiskManagement),
    },
    WinXEntry {
        id: 1014,
        label: "计算机管理",
        kind: WinXEntryKind::Item(WinXAction::ComputerManagement),
    },
    WinXEntry {
        id: 1015,
        label: "电源选项",
        kind: WinXEntryKind::Item(WinXAction::PowerOptions),
    },
    WinXEntry {
        id: 1016,
        label: "系统",
        kind: WinXEntryKind::Item(WinXAction::SystemAbout),
    },
];

/// Children of the "关机或注销" submenu.
pub const WIN_X_POWER_ENTRIES: &[WinXEntry] = &[
    WinXEntry {
        id: 1101,
        label: "注销",
        kind: WinXEntryKind::Item(WinXAction::SignOut),
    },
    WinXEntry {
        id: 1102,
        label: "睡眠",
        kind: WinXEntryKind::Item(WinXAction::Sleep),
    },
    WinXEntry {
        id: 1103,
        label: "关机",
        kind: WinXEntryKind::Item(WinXAction::Shutdown),
    },
    WinXEntry {
        id: 1104,
        label: "重启",
        kind: WinXEntryKind::Item(WinXAction::Restart),
    },
];

/// Maps a `TrackPopupMenuEx(TPM_RETURNCMD)` command id to its Win+X action.
pub fn winx_action_for_command(command: u32) -> Option<WinXAction> {
    if command == 0 {
        return None;
    }
    WIN_X_ENTRIES
        .iter()
        .chain(WIN_X_POWER_ENTRIES.iter())
        .find(|entry| entry.id == command)
        .and_then(|entry| match entry.kind {
            WinXEntryKind::Item(action) => Some(action),
            _ => None,
        })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Shows the native Win+X menu above the taskbar at physical screen
/// coordinates `screen_x, screen_y` (the anchor is the bottom-left corner of
/// the popup) and blocks until the user picks an item or dismisses it. Returns
/// `None` when cancelled.
///
/// The menu is hosted by a hidden owner window created on the calling thread;
/// call this from a background thread, never from a GPUI input callback.
pub fn show_win_x_menu(screen_x: i32, screen_y: i32) -> Option<WinXAction> {
    let owner_window = super::popup_owner::PopupMenuOwner::create(screen_x, screen_y)?;
    let owner = owner_window.hwnd();
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    let power_menu = unsafe { CreatePopupMenu() }.ok()?;
    unsafe {
        for entry in WIN_X_POWER_ENTRIES {
            let label = wide(entry.label);
            let _ = AppendMenuW(
                power_menu,
                MF_STRING,
                entry.id as usize,
                PCWSTR(label.as_ptr()),
            );
        }
        for entry in WIN_X_ENTRIES {
            match entry.kind {
                WinXEntryKind::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                WinXEntryKind::PowerSubmenu => {
                    let label = wide(entry.label);
                    let _ = AppendMenuW(
                        menu,
                        MF_POPUP,
                        power_menu.0 as usize,
                        PCWSTR(label.as_ptr()),
                    );
                }
                WinXEntryKind::Item(_) => {
                    let label = wide(entry.label);
                    let _ = AppendMenuW(menu, MF_STRING, entry.id as usize, PCWSTR(label.as_ptr()));
                }
            }
        }
        let _ = SetForegroundWindow(owner);
        let command = TrackPopupMenuEx(
            menu,
            TPM_RIGHTBUTTON.0
                | TPM_RETURNCMD.0
                | TPM_NONOTIFY.0
                | TPM_BOTTOMALIGN.0
                | TPM_LEFTALIGN.0,
            screen_x,
            screen_y,
            owner,
            None,
        );
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
        winx_action_for_command(command.0 as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_x_menu_contains_native_modern_and_admin_entries() {
        let labels: Vec<&str> = WIN_X_ENTRIES
            .iter()
            .filter(|entry| !matches!(entry.kind, WinXEntryKind::Separator))
            .map(|entry| entry.label)
            .collect();
        for required in [
            "已安装的应用",
            "终端",
            "终端(管理员)",
            "设置",
            "文件资源管理器",
            "搜索",
            "运行",
            "关机或注销",
            "桌面",
            "锁定",
            "任务管理器",
            "设备管理器",
            "网络连接",
            "磁盘管理",
            "计算机管理",
            "电源选项",
            "系统",
        ] {
            assert!(
                labels.contains(&required),
                "missing Win+X entry: {required}"
            );
        }
        let power_labels: Vec<&str> = WIN_X_POWER_ENTRIES
            .iter()
            .map(|entry| entry.label)
            .collect();
        assert_eq!(power_labels, vec!["注销", "睡眠", "关机", "重启"]);
    }

    #[test]
    fn win_x_command_ids_are_unique_and_map_to_actions() {
        let mut ids = std::collections::HashSet::new();
        for entry in WIN_X_ENTRIES.iter().chain(WIN_X_POWER_ENTRIES.iter()) {
            if !matches!(entry.kind, WinXEntryKind::Separator) {
                assert!(ids.insert(entry.id), "duplicate menu id {}", entry.id);
            }
        }
        assert_eq!(
            winx_action_for_command(1001),
            Some(WinXAction::InstalledApps)
        );
        assert_eq!(winx_action_for_command(1004), Some(WinXAction::Settings));
        assert_eq!(winx_action_for_command(1008), Some(WinXAction::Desktop));
        assert_eq!(winx_action_for_command(1103), Some(WinXAction::Shutdown));
        assert_eq!(winx_action_for_command(1104), Some(WinXAction::Restart));
        assert_eq!(winx_action_for_command(0), None);
        assert_eq!(winx_action_for_command(WM_X_POWER_SUBMENU_ID), None);
        assert_eq!(winx_action_for_command(9999), None);
    }
}
