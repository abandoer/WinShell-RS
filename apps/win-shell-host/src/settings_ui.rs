//! Built-in Windows 11-style Settings window for WinShell.
//!
//! Windows 11 Pro cannot host UWP activation for `windows.immersivecontrolpanel`
//! without Explorer (`ShellExecuteExW("ms-settings:")` and
//! `IApplicationActivationManager` both fail with `0x80040900` after ~45 s;
//! Shell Launcher v2 is Enterprise/Edu/IoT only). WinShell therefore routes
//! every `ms-settings:` entry point to this native GPUI window, aligned with
//! the Windows 11 Settings layout and wired to real Win32/WinRT APIs for safe
//! controls while launching the original Windows Control Panel applets for
//! deeper pages.

use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::io::Write as _;
use std::os::windows::process::CommandExt;
use std::sync::Arc;
use win_sysinfo::appbar::DockEdge;
use win_sysinfo::desktop_style::{
    MultiMonitorTaskbarAppMode, TaskbarButtonCombineMode, TaskbarIconSizePreference,
};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use winui_core::themed_rgba;
use winui_core::{BackdropMode, ShellPalette, ShellTheme};

const IC_BACK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></svg>"#;
const IC_HOME: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 10.5 12 3l9 7.5"/><path d="M5 9.5V21h14V9.5"/></svg>"#;
const IC_SYSTEM: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>"#;
const IC_BLUETOOTH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="m7 7 10 10-5 4V3l5 4L7 17"/></svg>"#;
const IC_NETWORK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><path d="M4 9a13 13 0 0 1 16 0M7 12.5a8 8 0 0 1 10 0M10 16a3 3 0 0 1 4 0"/><circle cx="12" cy="19" r="1"/></svg>"#;
const IC_PERSONALIZATION: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3a9 9 0 1 0 0 18h1.5a2 2 0 0 0 0-4H12a2 2 0 0 1 0-4h2a7 7 0 0 0 7-7 3 3 0 0 0-3-3Z"/><circle cx="7.5" cy="10" r="1"/><circle cx="10" cy="6.5" r="1"/><circle cx="14.5" cy="6.5" r="1"/></svg>"#;
const IC_APPS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="4" width="6" height="6" rx="1"/><rect x="14" y="4" width="6" height="6" rx="1"/><rect x="4" y="14" width="6" height="6" rx="1"/><rect x="14" y="14" width="6" height="6" rx="1"/></svg>"#;
const IC_ACCOUNT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/></svg>"#;
const IC_TIME: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.5 2"/></svg>"#;
const IC_GAMING: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M7 8h10a4 4 0 0 1 3.8 5.2l-1 3a2.5 2.5 0 0 1-4.4.8L14 15h-4l-1.4 2a2.5 2.5 0 0 1-4.4-.8l-1-3A4 4 0 0 1 7 8Z"/><path d="M8 11v2M7 12h2"/><circle cx="15.5" cy="11.5" r=".8"/><circle cx="17.5" cy="13" r=".8"/></svg>"#;
const IC_ACCESSIBILITY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><circle cx="12" cy="4" r="2"/><path d="M4 8h16M12 8v6M12 14l-4 7M12 14l4 7"/></svg>"#;
const IC_PRIVACY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3 4.5 6v5.5c0 4.6 3 8 7.5 9.5 4.5-1.5 7.5-4.9 7.5-9.5V6L12 3Z"/><path d="m9 12 2 2 4-4"/></svg>"#;
const IC_UPDATE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12a8 8 0 0 1 14-5.3L20 9"/><path d="M20 4v5h-5"/><path d="M20 12a8 8 0 0 1-14 5.3L4 15"/><path d="M4 20v-5h5"/></svg>"#;
const IC_SEARCH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="10.5" cy="10.5" r="6.5"/><path d="m15.5 15.5 4.5 4.5"/></svg>"#;
const IC_CHEVRON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6"/></svg>"#;
const IC_CHEVRON_DOWN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#;
const IC_TASKVIEW: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="6" width="12" height="14" rx="1.5"/><path d="M8 3h11a2 2 0 0 1 2 2v12"/></svg>"#;
const IC_DISPLAY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/></svg>"#;
const IC_SOUND: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9v6h4l5 4V5L8 9H4Z"/><path d="M16.5 8.5a5 5 0 0 1 0 7"/><path d="M19 6a9 9 0 0 1 0 12"/></svg>"#;
const IC_POWER: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M18.4 6.6a9 9 0 1 1-12.8 0"/><path d="M12 2v10"/></svg>"#;
const IC_STORAGE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="6" rx="7" ry="3"/><path d="M5 6v6c0 1.7 3.1 3 7 3s7-1.3 7-3V6"/><path d="M5 12v6c0 1.7 3.1 3 7 3s7-1.3 7-3v-6"/></svg>"#;
const IC_INFO: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M12 11v6"/><circle cx="12" cy="7.5" r=".8"/></svg>"#;
const IC_BRIGHTNESS: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"/></svg>"#;
const IC_EDIT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20h4l10.5-10.5a2.1 2.1 0 0 0-3-3L5 17v3Z"/><path d="m13.5 7.5 3 3"/></svg>"#;
const IC_WIFI: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><path d="M4 9a13 13 0 0 1 16 0M7 12.5a8 8 0 0 1 10 0M10 16a3 3 0 0 1 4 0"/><circle cx="12" cy="19" r="1"/></svg>"#;
const IC_CHECK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12 4.5 4.5L19 7"/></svg>"#;
const IC_LOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="10" width="14" height="11" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/></svg>"#;
const IC_GLOBE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c2.5 2.5 3.8 5.5 3.8 9S14.5 18.5 12 21c-2.5-2.5-3.8-5.5-3.8-9S9.5 5.5 12 3Z"/></svg>"#;

/// Windows 11 accent colour palette (name, RGB) shown on Personalization.
const ACCENT_SWATCHES: &[(&str, [u8; 3])] = &[
    ("Windows 蓝", [0x00, 0x78, 0xD4]),
    ("青蓝", [0x00, 0x99, 0xBC]),
    ("青色", [0x00, 0xB2, 0x94]),
    ("绿色", [0x49, 0x82, 0x05]),
    ("橙色", [0xCA, 0x50, 0x10]),
    ("红色", [0xE8, 0x11, 0x23]),
    ("洋红", [0xE3, 0x00, 0x8C]),
    ("紫色", [0xB1, 0x46, 0xC2]),
    ("蓝紫", [0x88, 0x6C, 0xE4]),
    ("金色", [0xFF, 0xB9, 0x00]),
];

const SIDEBAR_W: f32 = 300.0;
const CONTENT_PX: f32 = 26.0;
const CARD_PX: f32 = 16.0;
/// Slider track width and its fixed inset from the window's right edge
/// (content padding + card padding + trailing percent label + gaps).
const SLIDER_TRACK_WIDTH: f32 = 260.0;
const SLIDER_TRACK_RIGHT_INSET: f32 = 26.0 + 16.0 + 44.0 + 12.0;
const SETTINGS_WINDOW_W: f32 = 1244.0;
const SETTINGS_WINDOW_H: f32 = 960.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsPage {
    Home,
    System,
    Bluetooth,
    Network,
    Personalization,
    Apps,
    Accounts,
    TimeLanguage,
    Gaming,
    Accessibility,
    Privacy,
    Update,
    Display,
    Sound,
    Taskbar,
    OtherTrayIcons,
    About,
    Storage,
}

impl SettingsPage {
    fn from_id(raw: &str) -> Self {
        let raw = raw.trim().to_ascii_lowercase();
        match raw.as_str() {
            "system" => Self::System,
            "bluetooth" | "devices" | "printers" | "devices-bluetooth" => Self::Bluetooth,
            "network" | "network-status" | "wifi" | "network-wifi" | "network-ethernet"
            | "proxy" | "vpn" => Self::Network,
            "personalization"
            | "themes"
            | "colors"
            | "background"
            | "lockscreen"
            | "personalization-colors"
            | "personalization-background" => Self::Personalization,
            "apps" | "installedapps" | "appsfeatures" | "defaultapps" | "startupapps"
            | "optionalfeatures" => Self::Apps,
            "account" | "accounts" | "yourinfo" | "signinoptions" => Self::Accounts,
            "timelanguage" | "time" | "language" | "dateandtime" | "region" | "keyboard"
            | "speech" | "time-language" => Self::TimeLanguage,
            "gaming" | "gamebar" => Self::Gaming,
            "accessibility" | "easeofaccess" | "easeofaccess-display" => Self::Accessibility,
            "privacy" | "privacy-general" | "security" => Self::Privacy,
            "update" | "windowsupdate" => Self::Update,
            "display" | "display-advanced" | "advanceddisplay" => Self::Display,
            "sound" | "sound-devices" => Self::Sound,
            "taskbar" | "taskbar-other" => Self::Taskbar,
            "othertrayicons" | "trayicons" | "taskbar-other-tray-icons" | "systemtrayicons" => {
                Self::OtherTrayIcons
            }
            "about" | "systemabout" => Self::About,
            "storage" | "storagesense" => Self::Storage,
            _ => Self::Home,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Home => "主页",
            Self::System => "系统",
            Self::Bluetooth => "蓝牙和其他设备",
            Self::Network => "网络和 Internet",
            Self::Personalization => "个性化",
            Self::Apps => "应用",
            Self::Accounts => "账户",
            Self::TimeLanguage => "时间和语言",
            Self::Gaming => "游戏",
            Self::Accessibility => "辅助功能",
            Self::Privacy => "隐私和安全性",
            Self::Update => "Windows 更新",
            Self::Display => "屏幕",
            Self::Sound => "声音",
            Self::Taskbar => "任务栏",
            Self::OtherTrayIcons => "其他系统托盘图标",
            Self::About => "系统信息",
            Self::Storage => "存储",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Home => IC_HOME,
            Self::System => IC_SYSTEM,
            Self::Display => IC_DISPLAY,
            Self::Sound => IC_SOUND,
            Self::About => IC_INFO,
            Self::Bluetooth => IC_BLUETOOTH,
            Self::Network => IC_NETWORK,
            Self::Personalization => IC_PERSONALIZATION,
            Self::Taskbar => IC_PERSONALIZATION,
            Self::OtherTrayIcons => IC_TASKVIEW,
            Self::Apps => IC_APPS,
            Self::Accounts => IC_ACCOUNT,
            Self::TimeLanguage => IC_TIME,
            Self::Gaming => IC_GAMING,
            Self::Accessibility => IC_ACCESSIBILITY,
            Self::Privacy => IC_PRIVACY,
            Self::Update => IC_UPDATE,
            Self::Storage => IC_STORAGE,
        }
    }

    /// Top-level sidebar entry that owns this page (sub-pages highlight their parent).
    fn nav_parent(self) -> Self {
        match self {
            Self::About | Self::Display | Self::Sound | Self::Storage => Self::System,
            Self::Taskbar | Self::OtherTrayIcons => Self::Personalization,
            other => other,
        }
    }

    fn breadcrumb(self) -> Vec<(Option<SettingsPage>, &'static str)> {
        match self {
            Self::Home => vec![(None, "主页")],
            Self::System => vec![(None, "系统")],
            Self::About => vec![(Some(Self::System), "系统"), (None, "系统信息")],
            Self::Display => vec![(Some(Self::System), "系统"), (None, "屏幕")],
            Self::Sound => vec![(Some(Self::System), "系统"), (None, "声音")],
            Self::Storage => vec![(Some(Self::System), "系统"), (None, "存储")],
            Self::Taskbar => vec![(Some(Self::Personalization), "个性化"), (None, "任务栏")],
            Self::OtherTrayIcons => vec![
                (Some(Self::Personalization), "个性化"),
                (Some(Self::Taskbar), "任务栏"),
                (None, "其他系统托盘图标"),
            ],
            other => vec![(None, other.title())],
        }
    }
}

const NAV_PAGES: &[SettingsPage] = &[
    SettingsPage::Home,
    SettingsPage::System,
    SettingsPage::Bluetooth,
    SettingsPage::Network,
    SettingsPage::Personalization,
    SettingsPage::Apps,
    SettingsPage::Accounts,
    SettingsPage::TimeLanguage,
    SettingsPage::Gaming,
    SettingsPage::Accessibility,
    SettingsPage::Privacy,
    SettingsPage::Update,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Page(SettingsPage),
    /// Run a Win32 command line on a detached thread (`CreateProcessW`).
    Cmd(&'static str),
    /// Shell-execute a document / URI on a detached thread.
    Open(&'static str),
    /// Start a sibling WinShell executable beside this host binary.
    Sibling(&'static str, &'static [&'static str]),
}

impl Act {
    fn run(self) {
        settings_log(&format!("act={self:?}"));
        match self {
            Self::Page(_) => {}
            Self::Cmd(command) => {
                std::thread::spawn(move || {
                    if let Err(code) = win_sysinfo::launch_background_task(command) {
                        settings_log(&format!("cmd-failed command={command} err={code}"));
                    }
                });
            }
            Self::Open(target) => {
                std::thread::spawn(move || {
                    if let Err(code) = win_sysinfo::open_path(std::path::Path::new(target)) {
                        settings_log(&format!("open-failed target={target} err={code}"));
                    }
                });
            }
            Self::Sibling(name, args) => {
                std::thread::spawn(move || {
                    if let Ok(current) = std::env::current_exe()
                        && let Some(dir) = current.parent()
                    {
                        let _ = std::process::Command::new(dir.join(name))
                            .args(args)
                            .creation_flags(0x0800_0000)
                            .spawn();
                    }
                });
            }
        }
    }
}

#[derive(Clone, Copy)]
struct RowSpec {
    title: &'static str,
    desc: &'static str,
    icon: &'static str,
    act: Act,
}

const SYSTEM_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "屏幕",
        desc: "显示器、亮度、分辨率与缩放",
        icon: IC_DISPLAY,
        act: Act::Page(SettingsPage::Display),
    },
    RowSpec {
        title: "声音",
        desc: "主音量、输出设备与声音设置",
        icon: IC_SOUND,
        act: Act::Page(SettingsPage::Sound),
    },
    RowSpec {
        title: "电源和电池",
        desc: "电源计划、屏幕和睡眠设置",
        icon: IC_POWER,
        act: Act::Cmd("control.exe powercfg.cpl"),
    },
    RowSpec {
        title: "存储",
        desc: "查看磁盘空间、清理临时文件和磁盘管理",
        icon: IC_STORAGE,
        act: Act::Page(SettingsPage::Storage),
    },
    RowSpec {
        title: "系统信息",
        desc: "设备名称、处理器、内存和 Windows 版本",
        icon: IC_INFO,
        act: Act::Page(SettingsPage::About),
    },
];

const BLUETOOTH_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "蓝牙和其他设备",
        desc: "添加设备、管理配对设备（经典设备管理器）",
        icon: IC_BLUETOOTH,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL bthprops.cpl"),
    },
    RowSpec {
        title: "打印机和扫描仪",
        desc: "管理打印机、扫描仪和相关设备",
        icon: IC_APPS,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL printers"),
    },
    RowSpec {
        title: "设备管理器",
        desc: "查看硬件设备并更新驱动程序",
        icon: IC_SYSTEM,
        act: Act::Cmd("devmgmt.msc"),
    },
];

const NETWORK_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "网络和共享中心",
        desc: "查看网络适配器、IP 地址和连接状态",
        icon: IC_NETWORK,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL ncpa.cpl"),
    },
    RowSpec {
        title: "Internet 选项",
        desc: "主页、代理和 Internet 连接设置",
        icon: IC_GLOBE,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL inetcpl.cpl"),
    },
    RowSpec {
        title: "Windows 防火墙",
        desc: "管理防火墙和网络保护规则",
        icon: IC_PRIVACY,
        act: Act::Cmd("control.exe firewall.cpl"),
    },
];

const PERSONALIZATION_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "背景",
        desc: "桌面背景图片、纯色和幻灯片放映",
        icon: IC_PERSONALIZATION,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL desk.cpl"),
    },
    RowSpec {
        title: "颜色和主题",
        desc: "主题、强调色和窗口外观（Windows 经典个性化）",
        icon: IC_EDIT,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL desk.cpl"),
    },
    RowSpec {
        title: "任务栏",
        desc: "任务栏时钟和 WinShell 任务栏设置",
        icon: IC_DISPLAY,
        act: Act::Page(SettingsPage::Taskbar),
    },
    RowSpec {
        title: "字体",
        desc: "预览、添加和管理已安装的字体",
        icon: IC_APPS,
        act: Act::Cmd("control.exe fonts"),
    },
];

const APPS_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "已安装的应用",
        desc: "卸载或更改已安装的程序（Windows 程序和功能）",
        icon: IC_APPS,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL appwiz.cpl"),
    },
    RowSpec {
        title: "可选功能",
        desc: "管理 Windows 可选功能",
        icon: IC_STORAGE,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL appwiz.cpl,,2"),
    },
    RowSpec {
        title: "默认应用",
        desc: "按文件类型和协议选择默认应用",
        icon: IC_CHECK,
        act: Act::Cmd("control.exe /name Microsoft.DefaultPrograms"),
    },
    RowSpec {
        title: "启动应用",
        desc: "查看并启用或禁用登录时自动启动的应用",
        icon: IC_POWER,
        act: Act::Sibling("win-taskmgr.exe", &["--page", "startup"]),
    },
];

const ACCOUNT_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "用户账户",
        desc: "管理本地账户、用户名和账户类型",
        icon: IC_ACCOUNT,
        act: Act::Cmd("netplwiz.exe"),
    },
    RowSpec {
        title: "用户账户控制",
        desc: "更改应用尝试更改电脑时的通知方式",
        icon: IC_PRIVACY,
        act: Act::Cmd("UserAccountControlSettings.exe"),
    },
    RowSpec {
        title: "系统属性",
        desc: "计算机名、工作组成员身份和远程设置",
        icon: IC_SYSTEM,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL sysdm.cpl"),
    },
];

const TIME_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "日期和时间",
        desc: "设置系统时间、时区和自动校时",
        icon: IC_TIME,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL timedate.cpl"),
    },
    RowSpec {
        title: "语言和区域",
        desc: "更改日期、时间和数字的显示格式",
        icon: IC_GLOBE,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL intl.cpl"),
    },
    RowSpec {
        title: "语言和键盘",
        desc: "管理输入法、键盘布局和显示语言",
        icon: IC_APPS,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL input.dll"),
    },
];

const GAMING_ROWS: &[RowSpec] = &[RowSpec {
    title: "游戏控制器",
    desc: "查看和校准游戏控制器、手柄设备",
    icon: IC_GAMING,
    act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL joy.cpl"),
}];

const ACCESSIBILITY_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "放大镜",
        desc: "放大屏幕内容，便于阅读",
        icon: IC_ACCESSIBILITY,
        act: Act::Cmd("magnify.exe"),
    },
    RowSpec {
        title: "屏幕键盘",
        desc: "使用屏幕上的虚拟键盘输入",
        icon: IC_APPS,
        act: Act::Cmd("osk.exe"),
    },
    RowSpec {
        title: "讲述人",
        desc: "朗读屏幕文字和界面控件",
        icon: IC_SOUND,
        act: Act::Cmd("narrator.exe"),
    },
    RowSpec {
        title: "辅助功能中心",
        desc: "显示、鼠标、键盘和高对比度辅助选项",
        icon: IC_SYSTEM,
        act: Act::Cmd("control.exe /name Microsoft.EaseOfAccessCenter"),
    },
];

const PRIVACY_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "Windows 安全中心",
        desc: "病毒和威胁防护、账户保护和防火墙状态",
        icon: IC_PRIVACY,
        act: Act::Open("windowsdefender://threat"),
    },
    RowSpec {
        title: "用户账户控制",
        desc: "更改应用尝试更改电脑时的通知方式",
        icon: IC_LOCK,
        act: Act::Cmd("UserAccountControlSettings.exe"),
    },
    RowSpec {
        title: "凭据管理器",
        desc: "查看和管理保存的 Windows 凭据",
        icon: IC_LOCK,
        act: Act::Cmd("control.exe /name Microsoft.CredentialManager"),
    },
];

const UPDATE_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "更新历史记录",
        desc: "查看已安装的 Windows 更新（经典程序和功能视图）",
        icon: IC_UPDATE,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL appwiz.cpl,,3"),
    },
    RowSpec {
        title: "Windows 更新服务",
        desc: "查看 Windows Update 服务状态和管理服务",
        icon: IC_SYSTEM,
        act: Act::Cmd("services.msc"),
    },
    RowSpec {
        title: "系统信息",
        desc: "查看 Windows 版本、版本号和安装日期",
        icon: IC_INFO,
        act: Act::Page(SettingsPage::About),
    },
];

const DISPLAY_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "显示属性",
        desc: "分辨率、方向和多显示器排列（Windows 经典显示属性）",
        icon: IC_DISPLAY,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL desk.cpl"),
    },
    RowSpec {
        title: "高级显示设置",
        desc: "刷新率、颜色深度和显示适配器属性",
        icon: IC_EDIT,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL desk.cpl,,3"),
    },
    RowSpec {
        title: "颜色管理",
        desc: "管理显示器的颜色配置文件",
        icon: IC_PERSONALIZATION,
        act: Act::Cmd("colorcpl.exe"),
    },
];

const SOUND_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "声音控制面板",
        desc: "播放和录制设备、音量、声音方案",
        icon: IC_SOUND,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL mmsys.cpl"),
    },
    RowSpec {
        title: "音量合成器",
        desc: "按应用调整系统音量",
        icon: IC_SOUND,
        act: Act::Cmd("sndvol.exe"),
    },
];

const TASKBAR_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "其他系统托盘图标",
        desc: "选择在任务栏或溢出区显示的后台应用图标",
        icon: IC_TASKVIEW,
        act: Act::Page(SettingsPage::OtherTrayIcons),
    },
    RowSpec {
        title: "显示设置",
        desc: "任务栏所在屏幕的分辨率、缩放与显示设置",
        icon: IC_DISPLAY,
        act: Act::Page(SettingsPage::Display),
    },
    RowSpec {
        title: "个性化",
        desc: "桌面背景、主题与颜色模式",
        icon: IC_PERSONALIZATION,
        act: Act::Page(SettingsPage::Personalization),
    },
    RowSpec {
        title: "任务管理器",
        desc: "查看进程、性能、启动应用和服务",
        icon: IC_SYSTEM,
        act: Act::Sibling("win-taskmgr.exe", &[]),
    },
];

const STORAGE_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "临时文件",
        desc: "扫描并清理临时文件、回收站和系统缓存",
        icon: IC_STORAGE,
        act: Act::Cmd("cleanmgr.exe"),
    },
    RowSpec {
        title: "磁盘管理",
        desc: "查看磁盘分区、卷和驱动器号",
        icon: IC_SYSTEM,
        act: Act::Cmd("diskmgmt.msc"),
    },
    RowSpec {
        title: "系统保护",
        desc: "配置系统还原点和磁盘保护",
        icon: IC_UPDATE,
        act: Act::Cmd("SystemPropertiesProtection.exe"),
    },
];

const ABOUT_ROWS: &[RowSpec] = &[
    RowSpec {
        title: "设备管理器",
        desc: "查看硬件设备并更新驱动程序",
        icon: IC_SYSTEM,
        act: Act::Cmd("devmgmt.msc"),
    },
    RowSpec {
        title: "系统属性",
        desc: "计算机名、性能选项和远程设置",
        icon: IC_EDIT,
        act: Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL sysdm.cpl"),
    },
    RowSpec {
        title: "系统保护",
        desc: "系统还原点和保护设置",
        icon: IC_UPDATE,
        act: Act::Cmd("SystemPropertiesProtection.exe"),
    },
    RowSpec {
        title: "高级系统设置",
        desc: "性能、用户配置文件、启动和故障恢复",
        icon: IC_SYSTEM,
        act: Act::Cmd("SystemPropertiesAdvanced.exe"),
    },
    RowSpec {
        title: "任务管理器",
        desc: "查看进程、性能和启动项",
        icon: IC_ACTIVITY,
        act: Act::Sibling("win-taskmgr.exe", &[]),
    },
];

const IC_ACTIVITY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12h4l2.5-6 4 12 2.5-6h5"/></svg>"#;

fn rows_for(page: SettingsPage) -> &'static [RowSpec] {
    match page {
        SettingsPage::System => SYSTEM_ROWS,
        SettingsPage::Bluetooth => BLUETOOTH_ROWS,
        SettingsPage::Network => NETWORK_ROWS,
        SettingsPage::Personalization => PERSONALIZATION_ROWS,
        SettingsPage::Apps => APPS_ROWS,
        SettingsPage::Accounts => ACCOUNT_ROWS,
        SettingsPage::TimeLanguage => TIME_ROWS,
        SettingsPage::Gaming => GAMING_ROWS,
        SettingsPage::Accessibility => ACCESSIBILITY_ROWS,
        SettingsPage::Privacy => PRIVACY_ROWS,
        SettingsPage::Update => UPDATE_ROWS,
        SettingsPage::Display => DISPLAY_ROWS,
        SettingsPage::Sound => SOUND_ROWS,
        SettingsPage::Taskbar => TASKBAR_ROWS,
        SettingsPage::OtherTrayIcons => &[],
        SettingsPage::About => ABOUT_ROWS,
        SettingsPage::Storage => STORAGE_ROWS,
        SettingsPage::Home => &[],
    }
}

fn settings_log(message: &str) {
    let line = format!("{message}\n");
    if let Some(path) = std::env::var_os("WIN_SHELL_SETTINGS_LOG") {
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(line.as_bytes());
        }
        return;
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = std::path::PathBuf::from(local).join("win-shell-rs");
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("settings.log"))
        {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn reg_sz_in(
    root: HKEY,
    path: windows::core::PCWSTR,
    value: windows::core::PCWSTR,
) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut size = (buffer.len() * std::mem::size_of::<u16>()) as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            path,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if result.is_err() {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let end = buffer[..units]
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units);
    Some(String::from_utf16_lossy(&buffer[..end]).trim().to_string())
}

fn reg_sz(path: windows::core::PCWSTR, value: windows::core::PCWSTR) -> Option<String> {
    reg_sz_in(HKEY_LOCAL_MACHINE, path, value)
}

fn reg_dword_in(
    root: HKEY,
    path: windows::core::PCWSTR,
    value: windows::core::PCWSTR,
) -> Option<u32> {
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            path,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    if result.is_err() { None } else { Some(data) }
}

fn write_hkcu_dword(path_text: &str, value_name: &str, value: u32) -> bool {
    let path: Vec<u16> = path_text.encode_utf16().chain(std::iter::once(0)).collect();
    let name: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(path.as_ptr()),
            Some(0),
            windows::core::PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if rc.0 != 0 {
        return false;
    }
    let bytes = value.to_le_bytes();
    let rc = unsafe {
        RegSetValueExW(
            key,
            windows::core::PCWSTR(name.as_ptr()),
            Some(0),
            REG_DWORD,
            Some(&bytes),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    rc.0 == 0
}

fn write_hkcu_sz(path_text: &str, value_name: &str, value: &str) -> bool {
    let path: Vec<u16> = path_text.encode_utf16().chain(std::iter::once(0)).collect();
    let name: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(path.as_ptr()),
            Some(0),
            windows::core::PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if rc.0 != 0 {
        return false;
    }
    let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = unsafe {
        std::slice::from_raw_parts(
            wide.as_ptr() as *const u8,
            wide.len() * std::mem::size_of::<u16>(),
        )
    };
    let rc = unsafe {
        RegSetValueExW(
            key,
            windows::core::PCWSTR(name.as_ptr()),
            Some(0),
            REG_SZ,
            Some(bytes),
        )
    };
    let _ = unsafe { RegCloseKey(key) };
    rc.0 == 0
}

fn broadcast_setting_change(param: &str) {
    let wide: Vec<u16> = param.encode_utf16().chain(std::iter::once(0)).collect();
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            250,
            Some(&mut result),
        );
    }
}

// ---- System / account facts -------------------------------------------------

#[derive(Clone, Default)]
struct WindowsInfo {
    product_name: String,
    display_version: String,
    build: String,
    ubr: String,
    install_date: String,
    machine_guid: String,
    product_id: String,
}

impl WindowsInfo {
    fn read() -> Self {
        let key = windows::core::w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        let product =
            reg_sz(key, windows::core::w!("ProductName")).unwrap_or_else(|| "Windows".into());
        let display = reg_sz(key, windows::core::w!("DisplayVersion")).unwrap_or_default();
        let build = reg_sz(key, windows::core::w!("CurrentBuildNumber")).unwrap_or_default();
        let ubr = reg_sz(key, windows::core::w!("UBR")).unwrap_or_default();
        let edition = reg_sz(key, windows::core::w!("EditionID")).unwrap_or_default();
        let product_id = reg_sz(key, windows::core::w!("ProductId")).unwrap_or_default();
        let install_raw =
            reg_dword_in(HKEY_LOCAL_MACHINE, key, windows::core::w!("InstallDate")).unwrap_or(0);
        let machine_guid = reg_sz(
            windows::core::w!("SOFTWARE\\Microsoft\\Cryptography"),
            windows::core::w!("MachineGuid"),
        )
        .unwrap_or_default();
        let build_num = build.parse::<u32>().unwrap_or(0);
        let mut product_name = product;
        if build_num >= 22000 && product_name.starts_with("Windows 10") {
            product_name = product_name.replacen("Windows 10", "Windows 11", 1);
        }
        if product_name.starts_with("Windows 10") || product_name.starts_with("Windows 11") {
            let label = match edition.as_str() {
                "Professional" => "专业版",
                "ProfessionalEducation" => "专业教育版",
                "ProfessionalWorkstation" => "专业工作站版",
                "Core" => "家庭版",
                "CoreSingleLanguage" => "家庭中文版",
                "Enterprise" => "企业版",
                "Education" => "教育版",
                _ => "",
            };
            if !label.is_empty() {
                product_name = format!(
                    "{} {label}",
                    if build_num >= 22000 {
                        "Windows 11"
                    } else {
                        "Windows 10"
                    }
                );
            }
        }
        Self {
            product_name,
            display_version: display,
            build,
            ubr,
            install_date: format_epoch_date(install_raw),
            machine_guid,
            product_id,
        }
    }

    fn version_line(&self) -> String {
        if self.build.is_empty() {
            return "未知".into();
        }
        if self.ubr.is_empty() {
            self.build.clone()
        } else {
            format!("{}.{}", self.build, self.ubr)
        }
    }
}

fn format_epoch_date(epoch_secs: u32) -> String {
    if epoch_secs == 0 {
        return "未知".into();
    }
    // Civil date from Unix days (Howard Hinnant's algorithm).
    let z = (epoch_secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year}/{m}/{d}")
}

#[derive(Clone, Default)]
struct DriveSummary {
    letter: char,
    display_name: String,
    kind: String,
    total_bytes: u64,
    free_bytes: u64,
}

#[derive(Clone, Default)]
struct AdapterSummary {
    name: String,
    kind: String,
    ipv4: String,
    ipv6: String,
    link_speed_bps: u64,
}

#[derive(Clone, Default)]
struct ThemePreset {
    key: String,
    name: String,
    base: u32,
    hill: u32,
    accent: u32,
    file: std::path::PathBuf,
    light: bool,
}

#[derive(Clone, Default)]
struct HardwareSnapshot {
    cpu_name: String,
    cpu_base_mhz: u32,
    cpu_cores: u32,
    cpu_logical: u32,
    memory_total: u64,
    memory_speed: u32,
    memory_slots_used: u32,
    memory_slots_total: u32,
    memory_form_factor: String,
    gpu_names: Vec<String>,
    gpu_total_bytes: u64,
    drives: Vec<DriveSummary>,
    adapters: Vec<AdapterSummary>,
}

impl HardwareSnapshot {
    fn quick() -> Self {
        let cpu_key = windows::core::w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0");
        let cpu_name =
            reg_sz(cpu_key, windows::core::w!("ProcessorNameString")).unwrap_or_else(|| {
                std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "未知处理器".into())
            });
        let cpu_base_mhz =
            reg_dword_in(HKEY_LOCAL_MACHINE, cpu_key, windows::core::w!("~MHz")).unwrap_or(0);
        let memory_total = win_sysinfo::read_memory().total_bytes;
        let drives = read_drives();
        Self {
            cpu_name,
            cpu_base_mhz,
            memory_total,
            drives,
            ..Default::default()
        }
    }

    fn storage_total(&self) -> u64 {
        self.drives.iter().map(|drive| drive.total_bytes).sum()
    }

    fn storage_free(&self) -> u64 {
        self.drives.iter().map(|drive| drive.free_bytes).sum()
    }

    fn primary_gpu(&self) -> String {
        self.gpu_names
            .first()
            .cloned()
            .unwrap_or_else(|| "正在检测…".into())
    }

    fn cpu_short(&self) -> String {
        let cleaned = self
            .cpu_name
            .replace("(R)", "")
            .replace("(TM)", "")
            .replace("CPU ", "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if cleaned.chars().count() > 42 {
            let truncated: String = cleaned.chars().take(40).collect();
            format!("{truncated}…")
        } else {
            cleaned
        }
    }
}

fn read_drives() -> Vec<DriveSummary> {
    win_fs::logical_drives()
        .into_iter()
        .filter(|drive| drive.total_bytes > 0)
        .map(|drive| DriveSummary {
            letter: drive.letter,
            display_name: drive.display_name,
            kind: drive.kind.to_string(),
            total_bytes: drive.total_bytes,
            free_bytes: drive.free_bytes,
        })
        .collect()
}

fn collect_hardware_snapshot() -> HardwareSnapshot {
    let mut snapshot = HardwareSnapshot::quick();
    let mut sampler = win_sysinfo::perf::PerfSampler::new();
    let perf = sampler.sample();
    snapshot.cpu_name = perf.cpu.name.clone();
    snapshot.cpu_base_mhz = perf.cpu.base_mhz;
    snapshot.cpu_cores = perf.cpu.cores;
    snapshot.cpu_logical = perf.cpu.logical;
    if perf.memory.total_bytes > 0 {
        snapshot.memory_total = perf.memory.total_bytes;
    }
    snapshot.memory_speed = perf.memory.speed_mts;
    snapshot.memory_slots_used = perf.memory.slots_used;
    snapshot.memory_slots_total = perf.memory.slots_total;
    snapshot.memory_form_factor = perf.memory.form_factor.clone();
    snapshot.gpu_names = perf
        .gpus
        .iter()
        .map(|gpu| gpu.name.clone())
        .filter(|name| !name.is_empty())
        .collect();
    snapshot.gpu_total_bytes = perf
        .gpus
        .iter()
        .map(|gpu| gpu.dedicated_total_bytes)
        .max()
        .unwrap_or(0);
    snapshot.drives = read_drives();
    snapshot.adapters = perf
        .adapters
        .iter()
        .filter(|adapter| !adapter.name.trim().is_empty())
        .map(|adapter| AdapterSummary {
            name: adapter.name.clone(),
            kind: adapter.kind.clone(),
            ipv4: adapter.ipv4.clone(),
            ipv6: adapter.ipv6.clone(),
            link_speed_bps: adapter.link_speed_bps,
        })
        .collect();
    snapshot
}

fn read_account_identity() -> (String, String) {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "用户".into());
    let mut email: Option<String> = None;
    let mut key = HKEY::default();
    let path: Vec<u16> = "Software\\Microsoft\\IdentityCRL\\UserExtendedProperties"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(path.as_ptr()),
            Some(0),
            KEY_READ,
            &mut key,
        )
    };
    if opened.0 == 0 {
        for index in 0..32u32 {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let rc = unsafe {
                windows::Win32::System::Registry::RegEnumKeyExW(
                    key,
                    index,
                    Some(windows::core::PWSTR(name.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if rc.0 != 0 {
                break;
            }
            let candidate = String::from_utf16_lossy(&name[..len as usize]);
            if candidate.contains('@') {
                email = Some(candidate);
                break;
            }
        }
        let _ = unsafe { RegCloseKey(key) };
    }
    match email {
        Some(mail) => (user, mail),
        None => (user, "本地帐户".into()),
    }
}

fn detect_wallpaper_format(bytes: &[u8], path: &std::path::Path) -> Option<ImageFormat> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(b"BM") {
        Some(ImageFormat::Bmp)
    } else if bytes.starts_with(b"GIF8") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("jpg") | Some("jpeg") => Some(ImageFormat::Jpeg),
            Some("png") => Some(ImageFormat::Png),
            Some("bmp") => Some(ImageFormat::Bmp),
            Some("gif") => Some(ImageFormat::Gif),
            Some("webp") => Some(ImageFormat::Webp),
            _ => None,
        }
    }
}

fn load_wallpaper_image() -> Option<Arc<Image>> {
    let path = win_sysinfo::desktop_style::desktop_wallpaper_path()?;
    let bytes = std::fs::read(&path).ok()?;
    let format = detect_wallpaper_format(&bytes, &path)?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

fn format_gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
}

fn format_capacity(bytes: u64) -> String {
    if bytes == 0 {
        return "未知".into();
    }
    win_fs::format_size(bytes)
}

fn format_link_speed(bps: u64) -> String {
    if bps == 0 {
        return "未知速率".into();
    }
    if bps >= 1_000_000_000 {
        let gbps = bps as f64 / 1_000_000_000.0;
        if (gbps - gbps.round()).abs() < 0.05 {
            format!("{:.0} Gbps", gbps.round())
        } else {
            format!("{gbps:.1} Gbps")
        }
    } else if bps >= 1_000_000 {
        format!("{:.0} Mbps", (bps as f64 / 1_000_000.0).round())
    } else if bps >= 1_000 {
        format!("{:.0} Kbps", (bps as f64 / 1_000.0).round())
    } else {
        format!("{bps} bps")
    }
}

/// Formats the Windows timezone UTC offset from `TIME_ZONE_INFORMATION.Bias`
/// minutes (Windows stores UTC = local + bias, so the display offset is negated).
fn format_tz_offset(bias_minutes: i32) -> String {
    let offset = -bias_minutes;
    let sign = if offset >= 0 { '+' } else { '-' };
    let abs = offset.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60)
}

fn windows_timezone_summary() -> String {
    let mut tz = TIME_ZONE_INFORMATION::default();
    let state = unsafe { GetTimeZoneInformation(&mut tz) };
    // TIME_ZONE_ID_DAYLIGHT == 2.
    let is_daylight = state == 2;
    let raw_name: &[u16] = if is_daylight {
        &tz.DaylightName
    } else {
        &tz.StandardName
    };
    let end = raw_name
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(raw_name.len());
    let name = String::from_utf16_lossy(&raw_name[..end])
        .trim()
        .to_string();
    let name = if name.is_empty() {
        "本地时区".to_string()
    } else {
        name
    };
    let bias = if is_daylight {
        tz.Bias + tz.DaylightBias
    } else {
        tz.Bias + tz.StandardBias
    };
    format!("{name}（{}）", format_tz_offset(bias))
}

fn resolve_theme_display_name(raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with('@') {
        let wide: Vec<u16> = raw.encode_utf16().chain(std::iter::once(0)).collect();
        let mut out = [0u16; 512];
        if unsafe { SHLoadIndirectString(windows::core::PCWSTR(wide.as_ptr()), &mut out, None) }
            .is_ok()
        {
            let end = out.iter().position(|&u| u == 0).unwrap_or(out.len());
            let resolved = String::from_utf16_lossy(&out[..end]).trim().to_string();
            if !resolved.is_empty() {
                return resolved;
            }
        }
    }
    raw.to_string()
}

fn blend_rgb(color: u32, mix: u32, amount: f32) -> u32 {
    let lerp = |a: u32, b: u32| -> u32 {
        (a as f32 + (b as f32 - a as f32) * amount.clamp(0.0, 1.0)).round() as u32
    };
    let r = lerp((color >> 16) & 0xFF, (mix >> 16) & 0xFF);
    let g = lerp((color >> 8) & 0xFF, (mix >> 8) & 0xFF);
    let b = lerp(color & 0xFF, mix & 0xFF);
    ((r & 0xFF) << 16) | ((g & 0xFF) << 8) | (b & 0xFF)
}

fn read_system_themes() -> Vec<ThemePreset> {
    let root = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
        .join("Resources")
        .join("Themes");
    let order = [
        "aero",
        "dark",
        "spotlight",
        "themeA",
        "themeB",
        "themeC",
        "themeD",
    ];
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    for stem in order {
        let path = root.join(format!("{stem}.theme"));
        if path.is_file() {
            files.push(path);
        }
    }
    let mut extra: Vec<std::path::PathBuf> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("theme"))
                && !files.contains(path)
        })
        .collect();
    extra.sort();
    files.extend(extra);

    files
        .into_iter()
        .take(9)
        .filter_map(|file| {
            let content = std::fs::read(&file).ok()?;
            // Windows ships some `.theme` files (notably `aero.theme`) with a
            // legacy ANSI copyright byte, so decode lossily instead of
            // dropping the whole file via `read_to_string`.
            let content = String::from_utf8_lossy(&content);
            let mut display_name = String::new();
            let mut colorization = 0u32;
            let mut light = false;
            for line in content.lines() {
                if let Some(value) = line.strip_prefix("DisplayName=") {
                    if display_name.is_empty() {
                        display_name = resolve_theme_display_name(value);
                    }
                } else if let Some(value) = line.strip_prefix("ColorizationColor=") {
                    let hex = value
                        .trim()
                        .trim_start_matches("0X")
                        .trim_start_matches("0x");
                    if let Ok(parsed) = u32::from_str_radix(hex, 16) {
                        colorization = parsed & 0x00FF_FFFF;
                    }
                } else if let Some(value) = line.strip_prefix("SystemMode=") {
                    light = value.trim().eq_ignore_ascii_case("light");
                }
            }
            let key = file
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_default();
            if display_name.is_empty() {
                display_name = match key.as_str() {
                    "aero" => "Windows（浅色主题）".into(),
                    "dark" => "Windows（深色）".into(),
                    "spotlight" => "Windows 聚焦".into(),
                    other => other.to_string(),
                };
            }
            let accent = if colorization == 0 {
                0x0078D4
            } else {
                colorization
            };
            let (base, hill, tile) = if light {
                (
                    blend_rgb(accent, 0xFFFFFF, 0.58),
                    blend_rgb(accent, 0xFFFFFF, 0.30),
                    0xFFFFFF,
                )
            } else {
                (
                    blend_rgb(accent, 0x121820, 0.72),
                    blend_rgb(accent, 0x121820, 0.38),
                    blend_rgb(accent, 0xFFFFFF, 0.42),
                )
            };
            Some(ThemePreset {
                key,
                name: display_name,
                base,
                hill,
                accent: tile,
                file,
                light,
            })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderKind {
    Volume,
    Brightness,
}

pub fn settings_page_from_args() -> Option<String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let index = args.iter().position(|arg| arg == "--settings")?;
    Some(
        args.get(index + 1)
            .cloned()
            .unwrap_or_else(|| "home".to_string()),
    )
}

pub fn run(page: String) {
    let initial_page = SettingsPage::from_id(&page);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let theme = ShellTheme::detect_for(BackdropMode::Acrylic);
            let policy = theme.policy;
            let palette = theme.palette;
            winui_core::apply_theme_with(cx, &theme);
            let bounds =
                Bounds::centered(None, size(px(SETTINGS_WINDOW_W), px(SETTINGS_WINDOW_H)), cx);
            let window_background = policy.window_background();
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1000.0), px(640.0))),
                    window_background,
                    titlebar: Some(TitlebarOptions {
                        title: Some("设置".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| SettingsApp::new(window, cx, palette, initial_page)),
            )
            .detach_and_log_err(cx);
        });
}

struct SettingsApp {
    palette: ShellPalette,
    page: SettingsPage,
    history: Vec<SettingsPage>,
    search: Entity<InputState>,
    query: String,
    _search_sub: Subscription,
    _refresh_task: Task<()>,
    _clock_task: Task<()>,
    account_name: String,
    account_detail: String,
    computer_name: String,
    model_name: String,
    windows: WindowsInfo,
    hardware: HardwareSnapshot,
    monitors: Vec<win_sysinfo::shell_windows::MonitorInfo>,
    selected_monitor: usize,
    radios: Vec<win_sysinfo::radio::RadioInfo>,
    audio: Option<win_sysinfo::audio::AudioState>,
    brightness: Option<win_sysinfo::brightness::BrightnessState>,
    theme_light: bool,
    /// Windows mode (`SystemUsesLightTheme`), separate from app mode on
    /// Windows 10 / Server builds before 22000.
    system_light: bool,
    /// Current user accent RGB from `HKCU\Software\Microsoft\Windows\DWM\AccentColor`.
    accent_rgb: [u8; 3],
    /// `Themes\Personalize\EnableTransparency` (Windows "Transparency effects").
    transparency_enabled: bool,
    /// `Themes\Personalize\ColorPrevalence` ("Show accent colour on Start and taskbar").
    accent_on_taskbar: bool,
    /// `StorageSense\Parameters\StoragePolicy\01`.
    storage_sense_enabled: bool,
    /// Temporary-file cleanup threshold (`StoragePolicy\256`, days).
    storage_cleanup_days: u32,
    /// Recycle Bin retention (`StoragePolicy\128`, days).
    storage_recycle_days: u32,
    /// `GameDVR\AppCaptureEnabled`.
    game_capture: bool,
    /// `AdvertisingInfo\Enabled` (advertising ID allowed).
    privacy_ad_id: bool,
    /// `International\User Profile\HttpAcceptLanguageOptOut == 0`.
    privacy_language_access: bool,
    /// `Explorer\Advanced\Start_TrackProgs` (app launch tracking).
    privacy_track_progs: bool,
    /// `Explorer\Advanced\TaskbarSn`: 1 all apps, 2 communication apps,
    /// 3 chat agent apps, 0 none ("Share any window from my taskbar").
    taskbar_share_mode: u32,
    show_seconds: bool,
    taskbar_dock: DockEdge,
    taskbar_align_left: bool,
    show_search_button: bool,
    show_task_view_button: bool,
    show_flashing: bool,
    show_desktop_on_click: bool,
    taskbar_size_small: bool,
    auto_hide: bool,
    show_badges: bool,
    show_on_all_monitors: bool,
    multi_monitor_taskbar_app_mode: MultiMonitorTaskbarAppMode,
    taskbar_icon_size_preference: TaskbarIconSizePreference,
    taskbar_combine_primary: TaskbarButtonCombineMode,
    taskbar_combine_secondary: TaskbarButtonCombineMode,
    tray_snapshot: Vec<crate::library::TrayIconSnapshotEntry>,
    tray_visible_keys: HashSet<String>,
    game_mode: bool,
    wallpaper: Option<Arc<Image>>,
    themes: Vec<ThemePreset>,
    clock_text: String,
    status: Option<String>,
    dragging_slider: Option<SliderKind>,
    slider_last_sent: Option<u8>,
}

impl SettingsApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        palette: ShellPalette,
        page: SettingsPage,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("查找设置"));
        let _search_sub = cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.query = input.read(cx).value().to_string();
                cx.notify();
            }
        });
        let (account_name, account_detail) = read_account_identity();
        let windows = WindowsInfo::read();
        let monitors = win_sysinfo::shell_windows::enumerate_monitors();
        let selected_monitor = monitors
            .iter()
            .position(|monitor| monitor.primary)
            .unwrap_or(0);
        let computer_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "此电脑".into());
        let model_name = {
            let bios = windows::core::w!("HARDWARE\\DESCRIPTION\\System\\BIOS");
            reg_sz(bios, windows::core::w!("SystemProductName"))
                .or_else(|| reg_sz(bios, windows::core::w!("BaseBoardProduct")))
                .unwrap_or_else(|| "未知设备".into())
        };
        let theme_light = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows::core::w!("AppsUseLightTheme"),
        )
        .map(|value| value != 0)
        .unwrap_or(false);
        let system_light = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows::core::w!("SystemUsesLightTheme"),
        )
        .map(|value| value != 0)
        .unwrap_or(theme_light);
        let accent_rgb = win_sysinfo::desktop_style::system_accent_rgb();
        let transparency_enabled = win_sysinfo::desktop_style::enable_transparency();
        let accent_on_taskbar = win_sysinfo::desktop_style::color_prevalence();
        let storage_sense_enabled = win_sysinfo::desktop_style::storage_sense_enabled();
        let storage_cleanup_days = win_sysinfo::desktop_style::storage_cleanup_days();
        let storage_recycle_days = win_sysinfo::desktop_style::storage_recycle_days();
        let game_capture = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR"),
            windows::core::w!("AppCaptureEnabled"),
        )
        .map(|value| value != 0)
        .unwrap_or(false);
        let privacy_ad_id = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo"),
            windows::core::w!("Enabled"),
        )
        .map(|value| value != 0)
        .unwrap_or(true);
        let privacy_language_access = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Control Panel\\International\\User Profile"),
            windows::core::w!("HttpAcceptLanguageOptOut"),
        )
        .map(|value| value == 0)
        .unwrap_or(true);
        let privacy_track_progs = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            windows::core::w!("Start_TrackProgs"),
        )
        .map(|value| value != 0)
        .unwrap_or(true);
        let taskbar_share_mode = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            windows::core::w!("TaskbarSn"),
        )
        .unwrap_or(1);
        let show_seconds = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            windows::core::w!("ShowSecondsInSystemClock"),
        )
        .map(|value| value != 0)
        .unwrap_or(false);
        let taskbar_dock = win_sysinfo::desktop_style::taskbar_dock_edge();
        let taskbar_align_left = win_sysinfo::desktop_style::taskbar_aligned_left();
        let show_search_button = win_sysinfo::desktop_style::taskbar_search_visible();
        let show_task_view_button = win_sysinfo::desktop_style::taskbar_task_view_visible();
        let show_flashing = win_sysinfo::desktop_style::taskbar_flashing_enabled();
        let show_desktop_on_click = win_sysinfo::desktop_style::taskbar_show_desktop_on_click();
        let taskbar_size_small = win_sysinfo::desktop_style::taskbar_size_small();
        let auto_hide = win_sysinfo::desktop_style::taskbar_auto_hide_enabled();
        let show_badges = win_sysinfo::desktop_style::taskbar_badges_enabled();
        let show_on_all_monitors = win_sysinfo::desktop_style::taskbar_show_on_all_monitors();
        let multi_monitor_taskbar_app_mode =
            win_sysinfo::desktop_style::multi_monitor_taskbar_app_mode();
        let taskbar_icon_size_preference =
            win_sysinfo::desktop_style::taskbar_icon_size_preference();
        let taskbar_combine_primary = win_sysinfo::desktop_style::taskbar_button_combine_mode(true);
        let taskbar_combine_secondary =
            win_sysinfo::desktop_style::taskbar_button_combine_mode(false);
        let game_mode = reg_dword_in(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\GameBar"),
            windows::core::w!("AutoGameModeEnabled"),
        )
        .map(|value| value != 0)
        .unwrap_or(true);
        let quick_hw = HardwareSnapshot::quick();
        let themes = read_system_themes();
        let clock_text = Self::format_local_now();
        let tray_snapshot = crate::library::load_tray_snapshot();
        let tray_visible_keys = crate::library::load_tray_visible();
        let _clock_task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let text = Self::format_local_now();
                let alive = this.update(cx, |this, cx| {
                    let mut changed = this.clock_text != text;
                    this.clock_text = text;
                    if this.page == SettingsPage::TimeLanguage && changed {
                        cx.notify();
                    }
                    if this.page == SettingsPage::OtherTrayIcons {
                        let snapshot = crate::library::load_tray_snapshot();
                        let visible = crate::library::load_tray_visible();
                        if snapshot != this.tray_snapshot || visible != this.tray_visible_keys {
                            this.tray_snapshot = snapshot;
                            this.tray_visible_keys = visible;
                            changed = true;
                        }
                        if changed {
                            cx.notify();
                        }
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let _refresh_task = cx.spawn(async move |this, cx| {
            let hardware = cx
                .background_spawn(async move { collect_hardware_snapshot() })
                .await;
            let media = cx
                .background_spawn(async move {
                    let radios = win_sysinfo::radio::radios().unwrap_or_default();
                    let audio = win_sysinfo::audio::default_render_state();
                    let brightness = win_sysinfo::brightness::default_brightness_state();
                    (radios, audio, brightness)
                })
                .await;
            let wallpaper = cx
                .background_spawn(async move { load_wallpaper_image() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.hardware = hardware;
                this.radios = media.0;
                this.audio = media.1;
                this.brightness = media.2;
                this.wallpaper = wallpaper;
                cx.notify();
            });
        });
        settings_log(&format!(
            "open page={} size=1244x960 user={} detail={}",
            page.title(),
            account_name,
            account_detail
        ));
        Self {
            palette,
            page,
            history: Vec::new(),
            search,
            query: String::new(),
            _search_sub,
            _refresh_task,
            _clock_task,
            account_name,
            account_detail,
            computer_name,
            model_name,
            windows,
            hardware: quick_hw,
            monitors,
            selected_monitor,
            radios: Vec::new(),
            audio: None,
            brightness: None,
            theme_light,
            system_light,
            accent_rgb,
            transparency_enabled,
            accent_on_taskbar,
            storage_sense_enabled,
            storage_cleanup_days,
            storage_recycle_days,
            game_capture,
            privacy_ad_id,
            privacy_language_access,
            privacy_track_progs,
            taskbar_share_mode,
            show_seconds,
            taskbar_dock,
            taskbar_align_left,
            show_search_button,
            show_task_view_button,
            show_flashing,
            show_desktop_on_click,
            taskbar_size_small,
            auto_hide,
            show_badges,
            show_on_all_monitors,
            multi_monitor_taskbar_app_mode,
            taskbar_icon_size_preference,
            taskbar_combine_primary,
            taskbar_combine_secondary,
            tray_snapshot,
            tray_visible_keys,
            game_mode,
            wallpaper: None,
            themes,
            clock_text,
            status: None,
            dragging_slider: None,
            slider_last_sent: None,
        }
    }

    fn log_page(&self, reason: &str) {
        settings_log(&format!("page={} reason={reason}", self.page.title()));
    }

    fn go_page(&mut self, page: SettingsPage, window: &mut Window, cx: &mut Context<Self>) {
        if page != self.page {
            self.history.push(self.page);
            if self.history.len() > 32 {
                self.history.remove(0);
            }
        }
        self.page = page;
        if !self.query.is_empty() {
            self.query.clear();
            self.search.update(cx, |input, cx| {
                input.set_value(String::new(), window, cx);
            });
        }
        self.status = None;
        self.log_page("navigate");
        cx.notify();
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.query.clear();
            self.search.update(cx, |input, cx| {
                input.set_value(String::new(), window, cx);
            });
            settings_log("search=cleared");
            cx.notify();
            return;
        }
        if let Some(previous) = self.history.pop() {
            self.page = previous;
            self.status = None;
            self.log_page("back");
            cx.notify();
        } else {
            let _ = window;
        }
    }
}

impl SettingsApp {
    fn root_bg(&self) -> Rgba {
        if self.theme_light {
            rgb(0xf3f3f3)
        } else {
            rgb(0x202020)
        }
    }

    fn hover_bg(&self) -> Rgba {
        if self.theme_light {
            rgba(0x0000000d)
        } else {
            rgba(0xffffff12)
        }
    }

    fn selected_bg(&self) -> Rgba {
        if self.theme_light {
            rgba(0x00000010)
        } else {
            rgba(0xffffff0d)
        }
    }

    fn card_bg(&self) -> Rgba {
        if self.theme_light {
            rgb(0xfbfbfb)
        } else {
            rgb(0x2b2b2b)
        }
    }

    fn card_bg_hover(&self) -> Rgba {
        if self.theme_light {
            rgb(0xf0f0f0)
        } else {
            rgb(0x333333)
        }
    }

    fn card_border(&self) -> Rgba {
        if self.theme_light {
            rgba(0x00000014)
        } else {
            rgba(0xffffff10)
        }
    }

    fn input_bg(&self) -> Rgba {
        if self.theme_light {
            rgb(0xffffff)
        } else {
            rgb(0x2d2d2d)
        }
    }

    fn text_color(&self) -> Rgba {
        if self.theme_light {
            rgb(0x1a1a1a)
        } else {
            rgb(0xffffff)
        }
    }

    fn muted_color(&self) -> Rgba {
        if self.theme_light {
            rgb(0x5f5f5f)
        } else {
            rgb(0xb0b0b0)
        }
    }

    fn accent_color(&self) -> Rgba {
        rgb(self.palette.accent)
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let active_parent = self.page.nav_parent();
        let text = self.text_color();
        let muted = self.muted_color();
        let accent = self.accent_color();
        let hover = self.hover_bg();
        let selected = self.selected_bg();
        let mut sidebar = v_flex()
            .id("settings-sidebar")
            .w(px(SIDEBAR_W))
            .h_full()
            .flex_none()
            .pt(px(12.0))
            .px(px(10.0))
            .gap(px(2.0))
            .bg(self.root_bg())
            .overflow_y_scroll();

        let user_name = self.account_name.clone();
        let detail = self.account_detail.clone();
        let initial = user_name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().collect::<String>())
            .unwrap_or_else(|| "U".into());
        sidebar = sidebar.child(
            h_flex()
                .id("settings-account-card")
                .w_full()
                .h(px(68.0))
                .px(px(8.0))
                .gap(px(12.0))
                .items_center()
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.go_page(SettingsPage::Accounts, window, cx);
                }))
                .child(
                    div()
                        .size(px(56.0))
                        .rounded(px(28.0))
                        .bg(rgb(0x3d6fd8))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(22.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xffffff))
                        .child(initial),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text)
                                .child(user_name),
                        )
                        .child(div().text_size(px(11.5)).text_color(muted).child(detail)),
                ),
        );

        for &page in NAV_PAGES {
            let is_active = page == active_parent;
            let icon_color = if is_active { text } else { muted };
            let label_color = if is_active { text } else { muted };
            let mut item = h_flex()
                .id(format!("settings-nav-{}", page.title()))
                .relative()
                .w_full()
                .h(px(36.0))
                .px(px(12.0))
                .gap(px(12.0))
                .items_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .when(is_active, move |style| style.bg(selected))
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.go_page(page, window, cx);
                }));
            if is_active {
                item = item.child(
                    div()
                        .absolute()
                        .left(px(2.0))
                        .top(px(10.0))
                        .w(px(3.0))
                        .h(px(16.0))
                        .rounded(px(2.0))
                        .bg(accent),
                );
            }
            item = item
                .child(
                    Icon::default()
                        .data(page.icon().as_bytes())
                        .with_size(px(18.0))
                        .text_color(icon_color),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(label_color)
                        .child(page.title()),
                );
            sidebar = sidebar.child(item);
        }
        sidebar.into_any_element()
    }

    fn render_top_bar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let hover = self.hover_bg();
        let can_back = self.page != SettingsPage::Home || !self.query.is_empty();
        let back = h_flex()
            .id("settings-back")
            .absolute()
            .left(px(8.0))
            .top(px(6.0))
            .h(px(36.0))
            .gap(px(4.0))
            .items_center()
            .rounded(px(5.0));
        let back_muted = if self.theme_light {
            rgba(0x00000030)
        } else {
            rgba(0xffffff30)
        };
        let back = if can_back {
            back.cursor_pointer()
                .px(px(6.0))
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.go_back(window, cx);
                }))
                .child(
                    Icon::default()
                        .data(IC_BACK.as_bytes())
                        .with_size(px(17.0))
                        .text_color(text),
                )
                .child(div().text_size(px(12.5)).text_color(text).child("设置"))
        } else {
            back.px(px(6.0))
                .child(
                    Icon::default()
                        .data(IC_BACK.as_bytes())
                        .with_size(px(17.0))
                        .text_color(back_muted),
                )
                .child(div().text_size(px(12.5)).text_color(muted).child("设置"))
        };

        div()
            .id("settings-topbar")
            .relative()
            .w_full()
            .h(px(48.0))
            .flex_none()
            .bg(self.root_bg())
            .child(back)
            .child(
                div()
                    .absolute()
                    .left(px(SIDEBAR_W + CONTENT_PX))
                    .top(px(8.0))
                    .child(
                        h_flex()
                            .w(px(500.0))
                            .h(px(32.0))
                            .px(px(12.0))
                            .gap(px(8.0))
                            .items_center()
                            .rounded(px(4.0))
                            .bg(self.input_bg())
                            .border_1()
                            .border_color(self.card_border())
                            .child(
                                Icon::default()
                                    .data(IC_SEARCH.as_bytes())
                                    .with_size(px(14.0))
                                    .text_color(muted),
                            )
                            .child(
                                Input::new(&self.search)
                                    .small()
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .w_full()
                                    .aria_label("查找设置"),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let hover = self.hover_bg();
        let crumbs = self.page.breadcrumb();
        let mut row = h_flex()
            .w_full()
            .min_h(px(40.0))
            .items_center()
            .gap(px(8.0));
        for (index, (parent, label)) in crumbs.into_iter().enumerate() {
            if let Some(parent_page) = parent {
                row = row
                    .child(
                        div()
                            .id(format!("settings-crumb-{index}"))
                            .px(px(2.0))
                            .h(px(34.0))
                            .flex()
                            .items_center()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .text_size(px(24.0))
                            .text_color(muted)
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.go_page(parent_page, window, cx);
                            }))
                            .child(label),
                    )
                    .child(div().text_size(px(20.0)).text_color(muted).child("›"));
            } else {
                row = row.child(
                    div()
                        .text_size(px(26.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text)
                        .child(label),
                );
            }
        }
        row.into_any_element()
    }

    fn render_row(&self, cx: &mut Context<Self>, id: String, row: RowSpec) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        let act = row.act;
        let icon_color = if self.theme_light {
            rgb(0x404040)
        } else {
            rgb(0xd6d6d6)
        };
        h_flex()
            .id(id)
            .w_full()
            .min_h(px(64.0))
            .px(px(CARD_PX))
            .py(px(10.0))
            .gap(px(14.0))
            .items_center()
            .rounded(px(6.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |style| style.bg(card_hover))
            .on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| match act {
                    Act::Page(target) => this.go_page(target, window, cx),
                    other => other.run(),
                }),
            )
            .child(
                Icon::default()
                    .data(row.icon.as_bytes())
                    .with_size(px(20.0))
                    .text_color(icon_color),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(div().text_size(px(13.5)).text_color(text).child(row.title))
                    .child(div().text_size(px(11.5)).text_color(muted).child(row.desc)),
            )
            .child(
                Icon::default()
                    .data(IC_CHEVRON.as_bytes())
                    .with_size(px(14.0))
                    .text_color(muted),
            )
            .into_any_element()
    }

    fn render_rows_list(&self, page: SettingsPage, cx: &mut Context<Self>) -> AnyElement {
        let rows = rows_for(page);
        let mut list = v_flex().w_full().gap(px(2.0));
        for (index, row) in rows.iter().enumerate() {
            list = list.child(self.render_row(
                cx,
                format!("settings-row-{}-{index}", page.title()),
                *row,
            ));
        }
        list.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_toggle_row<F>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        icon: &'static str,
        title: &'static str,
        desc: String,
        on: bool,
        handler: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut Context<Self>) + 'static,
    {
        self.render_toggle_row_enabled(cx, id, icon, title, desc, on, true, handler)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_toggle_row_enabled<F>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        icon: &'static str,
        title: &'static str,
        desc: String,
        on: bool,
        enabled: bool,
        handler: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut Context<Self>) + 'static,
    {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        let accent = self.accent_color();
        let off = if self.theme_light {
            rgb(0x9a9a9a)
        } else {
            rgb(0x6b6b6b)
        };
        let icon_color = if self.theme_light {
            rgb(0x404040)
        } else {
            rgb(0xd6d6d6)
        };
        h_flex()
            .id(id)
            .w_full()
            .min_h(px(64.0))
            .px(px(CARD_PX))
            .py(px(10.0))
            .gap(px(14.0))
            .items_center()
            .rounded(px(6.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .when(enabled, move |row| {
                row.hover(move |style| style.bg(card_hover))
            })
            .when(!enabled, |row| row.opacity(0.55))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                handler(this, cx);
                cx.notify();
            }))
            .child(
                Icon::default()
                    .data(icon.as_bytes())
                    .with_size(px(20.0))
                    .text_color(icon_color),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(div().text_size(px(13.5)).text_color(text).child(title))
                    .child(div().text_size(px(11.5)).text_color(muted).child(desc)),
            )
            .child(
                h_flex()
                    .w(px(40.0))
                    .h(px(20.0))
                    .rounded(px(10.0))
                    .items_center()
                    .when(on, |track| track.justify_end().bg(accent))
                    .when(!on, move |track| track.justify_start().bg(off))
                    .child(
                        div()
                            .size(px(14.0))
                            .m(px(3.0))
                            .rounded(px(7.0))
                            .bg(rgb(0xffffff)),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_pill_row<F>(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        icon: &'static str,
        title: &'static str,
        desc: String,
        value: String,
        handler: F,
    ) -> AnyElement
    where
        F: Fn(&mut Self, &mut Context<Self>) + 'static,
    {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        let icon_color = if self.theme_light {
            rgb(0x404040)
        } else {
            rgb(0xd6d6d6)
        };
        h_flex()
            .id(id)
            .w_full()
            .min_h(px(64.0))
            .px(px(CARD_PX))
            .py(px(10.0))
            .gap(px(14.0))
            .items_center()
            .rounded(px(6.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |style| style.bg(card_hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                handler(this, cx);
                cx.notify();
            }))
            .child(
                Icon::default()
                    .data(icon.as_bytes())
                    .with_size(px(20.0))
                    .text_color(icon_color),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(div().text_size(px(13.5)).text_color(text).child(title))
                    .child(div().text_size(px(11.5)).text_color(muted).child(desc)),
            )
            .child(
                h_flex()
                    .h(px(28.0))
                    .px(px(10.0))
                    .gap(px(5.0))
                    .items_center()
                    .rounded(px(4.0))
                    .bg(self.selected_bg())
                    .border_1()
                    .border_color(border)
                    .child(div().text_size(px(12.0)).text_color(text).child(value))
                    .child(
                        Icon::default()
                            .data(IC_CHEVRON_DOWN.as_bytes())
                            .with_size(px(12.0))
                            .text_color(muted),
                    ),
            )
            .into_any_element()
    }

    fn render_info_tile(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        value: String,
        sub: String,
        act: Act,
    ) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        v_flex()
            .id(id)
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(96.0))
            .px(px(14.0))
            .py(px(12.0))
            .gap(px(4.0))
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |style| style.bg(card_hover))
            .on_click(
                cx.listener(move |this, _: &ClickEvent, window, cx| match act {
                    Act::Page(target) => this.go_page(target, window, cx),
                    other => other.run(),
                }),
            )
            .child(div().text_size(px(11.5)).text_color(muted).child(label))
            .child(
                div()
                    .text_size(px(14.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text)
                    .child(value),
            )
            .child(div().text_size(px(11.5)).text_color(muted).child(sub))
            .into_any_element()
    }

    fn hardware_tiles(&self, cx: &mut Context<Self>) -> AnyElement {
        let cpu_sub = {
            let ghz = self.hardware.cpu_base_mhz as f64 / 1000.0;
            if ghz > 0.0 {
                format!(
                    "{ghz:.2} GHz · {} 核 {} 线程",
                    self.hardware.cpu_cores, self.hardware.cpu_logical
                )
            } else {
                "处理器".into()
            }
        };
        let memory_sub = if self.hardware.memory_speed > 0 {
            let slots = if self.hardware.memory_slots_total > 0 {
                format!(
                    " · {}/{} 插槽",
                    self.hardware.memory_slots_used, self.hardware.memory_slots_total
                )
            } else {
                String::new()
            };
            format!("{} MT/s{slots}", self.hardware.memory_speed)
        } else {
            "机带 RAM".into()
        };
        let gpu_sub = if self.hardware.gpu_names.len() > 1 {
            format!("已安装 {} 个 GPU", self.hardware.gpu_names.len())
        } else if self.hardware.gpu_names.is_empty() {
            "正在读取图形适配器".into()
        } else {
            "图形卡".into()
        };
        let storage_sub = if self.hardware.storage_total() > 0 {
            format!(
                "{} 可用，共 {}",
                format_capacity(self.hardware.storage_free()),
                format_capacity(self.hardware.storage_total())
            )
        } else {
            "存储".into()
        };
        h_flex()
            .w_full()
            .gap(px(10.0))
            .items_stretch()
            .child(self.render_info_tile(
                cx,
                "settings-tile-cpu",
                "处理器",
                self.hardware.cpu_short(),
                cpu_sub,
                Act::Page(SettingsPage::About),
            ))
            .child(self.render_info_tile(
                cx,
                "settings-tile-ram",
                "机带 RAM",
                format_gib(self.hardware.memory_total),
                memory_sub,
                Act::Page(SettingsPage::About),
            ))
            .child(self.render_info_tile(
                cx,
                "settings-tile-gpu",
                "图形卡",
                self.hardware.primary_gpu(),
                gpu_sub,
                Act::Page(SettingsPage::About),
            ))
            .child(self.render_info_tile(
                cx,
                "settings-tile-storage",
                "存储",
                if self.hardware.storage_total() > 0 {
                    format_capacity(self.hardware.storage_total())
                } else {
                    "未知".into()
                },
                storage_sub,
                Act::Page(SettingsPage::Storage),
            ))
            .into_any_element()
    }

    fn render_theme_tiles(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent = self.accent_color();
        let border = self.card_border();
        if self.themes.is_empty() {
            return div()
                .text_size(px(12.0))
                .text_color(self.muted_color())
                .child("未找到系统主题文件，可在“打开经典个性化”中管理主题。")
                .into_any_element();
        }
        let mut grid = v_flex().w_full().gap(px(8.0));
        for (row_index, chunk) in self.themes.chunks(3).enumerate() {
            let mut line = h_flex().w_full().gap(px(8.0));
            for col in 0..3 {
                let Some(theme) = chunk.get(col) else {
                    line = line.child(div().flex_1());
                    continue;
                };
                let index = row_index * 3 + col;
                let selected = (theme.key == "aero" && self.theme_light)
                    || (theme.key == "dark" && !self.theme_light);
                let id = format!("settings-theme-tile-{index}");
                let click_key = theme.key.clone();
                let click_name = theme.name.clone();
                let click_file = theme.file.clone();
                let click_light = theme.light;
                line = line.child(
                    v_flex()
                        .id(id)
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(5.0))
                        .child(
                            div()
                                .id(format!("settings-theme-tile-view-{index}"))
                                .relative()
                                .w_full()
                                .h(px(64.0))
                                .rounded(px(5.0))
                                .overflow_hidden()
                                .bg(rgb(theme.base))
                                .border_2()
                                .border_color(if selected { accent } else { border })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                    if click_key == "aero" {
                                        this.apply_theme_mode(true, cx);
                                    } else if click_key == "dark" {
                                        this.apply_theme_mode(false, cx);
                                    } else {
                                        settings_log(&format!(
                                            "theme=apply key={} file={}",
                                            click_key,
                                            click_file.display()
                                        ));
                                        if let Err(code) = win_sysinfo::open_path(&click_file) {
                                            settings_log(&format!("theme=apply-failed err={code}"));
                                            this.status =
                                                Some(format!("无法应用主题（错误 {code}）"));
                                        } else {
                                            this.status =
                                                Some(format!("正在应用主题：{click_name}"));
                                            if click_light {
                                                this.theme_light = true;
                                            }
                                        }
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .absolute()
                                        .right(px(-18.0))
                                        .bottom(px(-22.0))
                                        .size(px(82.0))
                                        .rounded(px(41.0))
                                        .bg(rgb(theme.hill)),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(10.0))
                                        .top(px(10.0))
                                        .w(px(38.0))
                                        .h(px(25.0))
                                        .rounded(px(3.0))
                                        .bg(rgb(theme.accent))
                                        .border_1()
                                        .border_color(rgba(0xffffff40)),
                                )
                                .when(selected, |tile| {
                                    tile.child(
                                        div()
                                            .absolute()
                                            .right(px(5.0))
                                            .top(px(5.0))
                                            .size(px(17.0))
                                            .rounded(px(9.0))
                                            .bg(accent)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                Icon::default()
                                                    .data(IC_CHECK.as_bytes())
                                                    .with_size(px(11.0))
                                                    .text_color(rgb(0xffffff)),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(self.muted_color())
                                .child(theme.name.clone()),
                        ),
                );
            }
            grid = grid.child(line);
        }
        grid.into_any_element()
    }
    fn render_home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        let accent = self.accent_color();

        let preview = div()
            .w(px(104.0))
            .h(px(60.0))
            .rounded(px(6.0))
            .overflow_hidden()
            .flex_none()
            .bg(rgb(0x243a5c));
        let preview = if let Some(wallpaper) = self.wallpaper.clone() {
            preview.child(
                img(wallpaper)
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .w(px(104.0))
                    .h(px(60.0))
                    .object_fit(ObjectFit::Cover),
            )
        } else {
            preview
                .relative()
                .child(
                    div()
                        .absolute()
                        .right(px(-14.0))
                        .bottom(px(-20.0))
                        .size(px(72.0))
                        .rounded_full()
                        .bg(rgb(0x42618f)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(12.0))
                        .top(px(12.0))
                        .w(px(34.0))
                        .h(px(22.0))
                        .rounded(px(3.0))
                        .bg(rgba(0xffffff28)),
                )
        };

        let wifi_on = self
            .radios
            .iter()
            .filter(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Wifi)
            .any(|radio| radio.on);
        let wifi_desc = if self
            .radios
            .iter()
            .any(|r| r.kind == win_sysinfo::radio::RadioKindId::Wifi)
        {
            if wifi_on {
                "Wi-Fi 已开启"
            } else {
                "Wi-Fi 已关闭"
            }
        } else {
            "管理网络连接"
        };
        let version_desc = if self.windows.display_version.is_empty() {
            self.windows.product_name.clone()
        } else {
            format!(
                "{} · {}",
                self.windows.display_version,
                self.windows.version_line()
            )
        };
        let wireless_name =
            std::env::var("WIN_SHELL_NETWORK_SSID").unwrap_or_else(|_| "网络和 Internet".into());

        let hero = h_flex()
            .w_full()
            .gap(px(14.0))
            .items_center()
            .child(preview)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child(self.computer_name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .child(self.model_name.clone()),
                    )
                    .child(
                        div()
                            .id("settings-rename-pc")
                            .mt(px(2.0))
                            .text_size(px(12.0))
                            .text_color(accent)
                            .cursor_pointer()
                            .hover(move |style| style.underline())
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                settings_log("home=rename-pc cmd=sysdm.cpl");
                                Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL sysdm.cpl").run();
                                this.status = Some("已打开系统属性以重命名这台电脑".into());
                                cx.notify();
                            }))
                            .child("重命名"),
                    ),
            )
            .child(
                h_flex()
                    .id("settings-charm-network")
                    .w(px(156.0))
                    .h(px(52.0))
                    .px(px(12.0))
                    .gap(px(10.0))
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(card_hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.go_page(SettingsPage::Network, window, cx);
                    }))
                    .child(
                        Icon::default()
                            .data(IC_WIFI.as_bytes())
                            .with_size(px(18.0))
                            .text_color(accent),
                    )
                    .child(
                        v_flex()
                            .min_w(px(0.0))
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text)
                                    .child(wireless_name),
                            )
                            .child(div().text_size(px(10.5)).text_color(muted).child(wifi_desc)),
                    ),
            )
            .child(
                h_flex()
                    .id("settings-charm-update")
                    .w(px(156.0))
                    .h(px(52.0))
                    .px(px(12.0))
                    .gap(px(10.0))
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(card_hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.go_page(SettingsPage::Update, window, cx);
                    }))
                    .child(
                        Icon::default()
                            .data(IC_UPDATE.as_bytes())
                            .with_size(px(18.0))
                            .text_color(accent),
                    )
                    .child(
                        v_flex()
                            .min_w(px(0.0))
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(text)
                                    .child("Windows 更新"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(muted)
                                    .child(version_desc),
                            ),
                    ),
            );

        // Left column: recommended settings + personalization preview.
        let recommended = [
            (
                "settings-reco-apps",
                IC_APPS,
                "安装的应用",
                "已安装的应用和可选功能",
                Act::Page(SettingsPage::Apps),
            ),
            (
                "settings-reco-storage",
                IC_STORAGE,
                "存储",
                "磁盘空间和清理建议",
                Act::Cmd("cleanmgr.exe"),
            ),
            (
                "settings-reco-time",
                IC_TIME,
                "日期和时间",
                "当前时间、时区和时钟",
                Act::Page(SettingsPage::TimeLanguage),
            ),
        ];
        let mut reco_card = v_flex()
            .w_full()
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(
                v_flex()
                    .px(px(CARD_PX))
                    .pt(px(14.0))
                    .pb(px(10.0))
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("推荐设置"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("常用的 Windows 设置"),
                    ),
            );
        for (index, (id, icon, title, desc, act)) in recommended.into_iter().enumerate() {
            let icon_color = if self.theme_light {
                rgb(0x404040)
            } else {
                rgb(0xd6d6d6)
            };
            let mut row = h_flex()
                .id(id)
                .w_full()
                .h(px(54.0))
                .px(px(CARD_PX))
                .gap(px(12.0))
                .items_center()
                .cursor_pointer()
                .hover(move |style| style.bg(card_hover))
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, window, cx| match act {
                        Act::Page(target) => this.go_page(target, window, cx),
                        other => other.run(),
                    }),
                )
                .child(
                    Icon::default()
                        .data(icon.as_bytes())
                        .with_size(px(18.0))
                        .text_color(icon_color),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(1.0))
                        .child(div().text_size(px(13.0)).text_color(text).child(title))
                        .child(div().text_size(px(11.0)).text_color(muted).child(desc)),
                )
                .child(
                    Icon::default()
                        .data(IC_CHEVRON.as_bytes())
                        .with_size(px(13.0))
                        .text_color(muted),
                );
            if index + 1 < 3 {
                row = row.border_b_1().border_color(border);
            }
            reco_card = reco_card.child(row);
        }

        let current_mode = if self.theme_light { "浅色" } else { "深色" };
        let color_mode_row = if self.uses_split_theme_modes() {
            // Windows 10 has independent Windows / app color modes; keep both
            // real registry values visible and independently switchable.
            v_flex()
                .w_full()
                .gap(px(2.0))
                .child(self.render_mode_choice_row(
                    cx,
                    "settings-windows-mode-row",
                    "Windows 模式",
                    "更改任务栏、开始菜单和通知区域的颜色",
                    self.system_light,
                    true,
                ))
                .child(self.render_mode_choice_row(
                    cx,
                    "settings-app-mode-row",
                    "应用模式",
                    "更改应用的颜色模式",
                    self.theme_light,
                    false,
                ))
                .into_any_element()
        } else {
            h_flex()
                .id("settings-color-mode-row")
                .w_full()
                .h(px(46.0))
                .px(px(4.0))
                .gap(px(10.0))
                .items_center()
                .rounded(px(5.0))
                .cursor_pointer()
                .hover(move |style| style.bg(card_hover))
                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                    let light = !this.theme_light;
                    this.apply_theme_mode(light, cx);
                }))
                .child(
                    Icon::default()
                        .data(IC_BRIGHTNESS.as_bytes())
                        .with_size(px(18.0))
                        .text_color(icon_color_for(self.theme_light)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(1.0))
                        .child(div().text_size(px(13.0)).text_color(text).child("选择模式"))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(muted)
                                .child("更改 Windows 和应用的颜色模式"),
                        ),
                )
                .child(
                    div()
                        .px(px(10.0))
                        .h(px(28.0))
                        .rounded(px(4.0))
                        .bg(self.selected_bg())
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .text_size(px(12.0))
                        .text_color(text)
                        .child(current_mode),
                )
                .into_any_element()
        };
        let personalization_card = v_flex()
            .w_full()
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .p(px(CARD_PX))
            .gap(px(12.0))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("个性化"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("主题、背景和颜色模式"),
                    ),
            )
            .child(self.render_theme_tiles(cx))
            .child(color_mode_row)
            .child(
                h_flex()
                    .id("settings-browse-themes")
                    .w_full()
                    .h(px(38.0))
                    .px(px(4.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(card_hover))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.go_page(SettingsPage::Personalization, window, cx);
                    }))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(accent)
                            .child("浏览更多主题和背景"),
                    )
                    .child(
                        Icon::default()
                            .data(IC_CHEVRON.as_bytes())
                            .with_size(px(12.0))
                            .text_color(accent),
                    ),
            );

        let left_col = v_flex()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(10.0))
            .child(reco_card)
            .child(personalization_card);

        // Right column: device summary + Bluetooth devices.
        let mut device_rows = v_flex().w_full().gap(px(0.0));
        let specs: [(&'static str, String); 4] = [
            ("处理器", self.hardware.cpu_short()),
            ("机带 RAM", format_gib(self.hardware.memory_total)),
            ("图形卡", self.hardware.primary_gpu()),
            (
                "存储",
                if self.hardware.storage_total() > 0 {
                    format_capacity(self.hardware.storage_total())
                } else {
                    "未知".into()
                },
            ),
        ];
        for (index, (label, value)) in specs.into_iter().enumerate() {
            let mut row = h_flex()
                .w_full()
                .h(px(36.0))
                .gap(px(10.0))
                .items_center()
                .child(
                    div()
                        .w(px(68.0))
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(12.5))
                        .text_color(text)
                        .child(value),
                );
            if index + 1 < 4 {
                row = row.border_b_1().border_color(border);
            }
            device_rows = device_rows.child(row);
        }
        let device_card = v_flex()
            .id("settings-home-device-card")
            .w_full()
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .p(px(CARD_PX))
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |style| style.bg(card_hover))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.go_page(SettingsPage::About, window, cx);
            }))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("设备信息"),
                    )
                    .child(div().text_size(px(11.5)).text_color(muted).child(format!(
                        "{} · {}",
                        self.windows.product_name,
                        self.windows.version_line()
                    ))),
            )
            .child(device_rows);

        let bt_on = self
            .radios
            .iter()
            .filter(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Bluetooth)
            .any(|radio| radio.on);
        let has_bt = self
            .radios
            .iter()
            .any(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Bluetooth);
        let bt_desc = if has_bt {
            if bt_on {
                "蓝牙已开启，可发现为“此电脑”".into()
            } else {
                "蓝牙已关闭".into()
            }
        } else {
            "未检测到蓝牙无线电".into()
        };
        let mut bt_card = v_flex()
            .w_full()
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .p(px(CARD_PX))
            .gap(px(8.0))
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("蓝牙设备"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("管理蓝牙开关和配对设备"),
                    ),
            );
        if has_bt {
            bt_card = bt_card.child(self.render_toggle_row(
                cx,
                "settings-home-bluetooth-toggle",
                IC_BLUETOOTH,
                "蓝牙",
                bt_desc,
                bt_on,
                |this, cx| this.toggle_radio(win_sysinfo::radio::RadioKindId::Bluetooth, cx),
            ));
        } else {
            bt_card = bt_card.child(div().text_size(px(12.0)).text_color(muted).child(bt_desc));
        }
        let right_col = v_flex()
            .flex_1()
            .min_w(px(0.0))
            .gap(px(10.0))
            .child(device_card)
            .child(bt_card);

        v_flex()
            .id("settings-home")
            .w_full()
            .gap(px(14.0))
            .child(hero)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(12.0))
                    .items_start()
                    .child(left_col)
                    .child(right_col),
            )
            .into_any_element()
    }
}

fn icon_color_for(light: bool) -> Rgba {
    if light { rgb(0x404040) } else { rgb(0xd6d6d6) }
}

impl SettingsApp {
    /// Windows 10 / Server 2019/2022 expose separate Windows mode and app
    /// mode choices; Windows 11 26H2 uses one combined choice.
    fn uses_split_theme_modes(&self) -> bool {
        Self::split_theme_modes_for_build(&self.windows.build)
    }

    /// Windows 10 exposes independent "Windows mode" (`SystemUsesLightTheme`)
    /// and "app mode" (`AppsUseLightTheme`) choices; Windows 11 merged them
    /// into a single color mode, so only builds before 22000 use split rows.
    fn split_theme_modes_for_build(build: &str) -> bool {
        build
            .parse::<u32>()
            .map(|build| build < 22000)
            .unwrap_or(false)
    }

    fn render_mode_choice_row(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        title: &'static str,
        desc: &'static str,
        light: bool,
        windows_scope: bool,
    ) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let border = self.card_border();
        let card_hover = self.card_bg_hover();
        h_flex()
            .id(id)
            .w_full()
            .h(px(46.0))
            .px(px(4.0))
            .gap(px(10.0))
            .items_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(move |style| style.bg(card_hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                let next = if windows_scope {
                    !this.system_light
                } else {
                    !this.theme_light
                };
                this.apply_theme_scope(windows_scope, next, cx);
            }))
            .child(
                Icon::default()
                    .data(IC_BRIGHTNESS.as_bytes())
                    .with_size(px(18.0))
                    .text_color(icon_color_for(light)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(1.0))
                    .child(div().text_size(px(13.0)).text_color(text).child(title))
                    .child(div().text_size(px(11.0)).text_color(muted).child(desc)),
            )
            .child(
                div()
                    .px(px(10.0))
                    .h(px(28.0))
                    .rounded(px(4.0))
                    .bg(self.selected_bg())
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .text_color(text)
                    .child(if light { "浅色" } else { "深色" }),
            )
            .into_any_element()
    }

    fn apply_theme_scope(&mut self, windows_scope: bool, light: bool, cx: &mut Context<Self>) {
        let path = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
        let value_name = if windows_scope {
            "SystemUsesLightTheme"
        } else {
            "AppsUseLightTheme"
        };
        let ok = write_hkcu_dword(path, value_name, light as u32);
        if ok {
            if windows_scope {
                self.system_light = light;
            } else {
                self.theme_light = light;
                let theme = ShellTheme::detect_for(BackdropMode::Acrylic);
                self.palette = theme.palette;
            }
            broadcast_setting_change("ImmersiveColorSet");
        }
        let scope_label = if windows_scope {
            "Windows 模式"
        } else {
            "应用模式"
        };
        let mode_label = if light { "浅色" } else { "深色" };
        settings_log(&format!(
            "toggle=theme-scope value={value_name} mode={} ok={ok}",
            if light { "light" } else { "dark" }
        ));
        self.status = Some(if ok {
            format!("{scope_label}已切换到{mode_label}")
        } else {
            format!("无法写入{scope_label}设置")
        });
        cx.notify();
    }

    fn apply_theme_mode(&mut self, light: bool, cx: &mut Context<Self>) {
        let path = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
        let apps_ok = write_hkcu_dword(path, "AppsUseLightTheme", light as u32);
        let system_ok = write_hkcu_dword(path, "SystemUsesLightTheme", light as u32);
        broadcast_setting_change("ImmersiveColorSet");
        self.theme_light = light;
        self.system_light = light;
        let theme = ShellTheme::detect_for(BackdropMode::Acrylic);
        self.palette = theme.palette;
        settings_log(&format!(
            "toggle=theme mode={} apps_ok={} system_ok={}",
            if light { "light" } else { "dark" },
            apps_ok,
            system_ok
        ));
        self.status = Some(format!(
            "已切换到{}模式",
            if light { "浅色" } else { "深色" }
        ));
        cx.notify();
    }

    fn apply_accent_color(&mut self, color: [u8; 3], cx: &mut Context<Self>) {
        let encoded = win_sysinfo::desktop_style::encode_accent_color(color);
        let accent_ok =
            write_hkcu_dword("Software\\Microsoft\\Windows\\DWM", "AccentColor", encoded);
        let colorization_ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\DWM",
            "ColorizationColor",
            0xC000_0000 | (encoded & 0x00FF_FFFF),
        );
        if accent_ok || colorization_ok {
            self.accent_rgb = color;
            self.palette.accent =
                ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32;
            broadcast_setting_change("ImmersiveColorSet");
            settings_log(&format!(
                "accent=set rgb=#{:02X}{:02X}{:02X} accent_ok={} colorization_ok={}",
                color[0], color[1], color[2], accent_ok, colorization_ok
            ));
            self.status = Some(format!(
                "强调色已更新为 #{:02X}{:02X}{:02X}",
                color[0], color[1], color[2]
            ));
        } else {
            settings_log("accent=set error=registry-write-failed");
            self.status = Some("无法写入强调色设置".into());
        }
        cx.notify();
    }

    fn toggle_transparency(&mut self, cx: &mut Context<Self>) {
        let next = !self.transparency_enabled;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "EnableTransparency",
            next as u32,
        );
        if ok {
            self.transparency_enabled = next;
            broadcast_setting_change("ImmersiveColorSet");
            settings_log(&format!("toggle=transparency value={next}"));
            self.status = Some(if next {
                "透明效果已开启；任务栏将在宿主下次启动时使用亚克力材质".into()
            } else {
                "透明效果已关闭；任务栏将在宿主下次启动时使用不透明纯色".into()
            });
        } else {
            settings_log("toggle=transparency error=registry-write-failed");
            self.status = Some("无法写入透明效果设置".into());
        }
        cx.notify();
    }

    fn toggle_accent_on_taskbar(&mut self, cx: &mut Context<Self>) {
        let next = !self.accent_on_taskbar;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            "ColorPrevalence",
            next as u32,
        );
        if ok {
            self.accent_on_taskbar = next;
            broadcast_setting_change("ImmersiveColorSet");
            settings_log(&format!("toggle=color-prevalence value={next}"));
            self.status = Some(if next {
                "已在“开始”和任务栏上启用强调色".into()
            } else {
                "已关闭“开始”和任务栏上的强调色".into()
            });
        } else {
            settings_log("toggle=color-prevalence error=registry-write-failed");
            self.status = Some("无法写入任务栏强调色设置".into());
        }
        cx.notify();
    }

    fn cycle_taskbar_share_mode(&mut self, cx: &mut Context<Self>) {
        let next = match self.taskbar_share_mode {
            1 => 2,
            2 => 3,
            3 => 0,
            _ => 1,
        };
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarSn",
            next,
        );
        if ok {
            self.taskbar_share_mode = next;
            broadcast_setting_change("TraySettings");
            let label = taskbar_share_mode_label(next);
            settings_log(&format!("taskbar=share-mode value={next}"));
            self.status = Some(format!("从任务栏共享任何窗口：{label}"));
        } else {
            settings_log("taskbar=share-mode error=registry-write-failed");
            self.status = Some("无法写入任务栏共享设置".into());
        }
        cx.notify();
    }

    fn toggle_game_capture(&mut self, cx: &mut Context<Self>) {
        let next = !self.game_capture;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\GameDVR",
            "AppCaptureEnabled",
            next as u32,
        );
        if ok {
            self.game_capture = next;
            settings_log(&format!("toggle=game-capture value={next}"));
            self.status = Some(if next {
                "游戏捕获已开启".into()
            } else {
                "游戏捕获已关闭".into()
            });
        } else {
            settings_log("toggle=game-capture error=registry-write-failed");
            self.status = Some("无法写入游戏捕获设置".into());
        }
        cx.notify();
    }

    fn toggle_privacy_ad_id(&mut self, cx: &mut Context<Self>) {
        let next = !self.privacy_ad_id;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo",
            "Enabled",
            next as u32,
        );
        if ok {
            self.privacy_ad_id = next;
            settings_log(&format!("toggle=privacy-ad-id value={next}"));
            self.status = Some(if next {
                "广告 ID 已开启".into()
            } else {
                "广告 ID 已关闭".into()
            });
        } else {
            settings_log("toggle=privacy-ad-id error=registry-write-failed");
            self.status = Some("无法写入广告 ID 设置".into());
        }
        cx.notify();
    }

    fn toggle_privacy_language_access(&mut self, cx: &mut Context<Self>) {
        let next = !self.privacy_language_access;
        let ok = write_hkcu_dword(
            "Control Panel\\International\\User Profile",
            "HttpAcceptLanguageOptOut",
            (!next) as u32,
        );
        if ok {
            self.privacy_language_access = next;
            settings_log(&format!("toggle=privacy-language-access value={next}"));
            self.status = Some(if next {
                "允许网站访问语言列表".into()
            } else {
                "已禁止网站访问语言列表".into()
            });
        } else {
            settings_log("toggle=privacy-language-access error=registry-write-failed");
            self.status = Some("无法写入语言列表访问设置".into());
        }
        cx.notify();
    }

    fn toggle_privacy_track_progs(&mut self, cx: &mut Context<Self>) {
        let next = !self.privacy_track_progs;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "Start_TrackProgs",
            next as u32,
        );
        if ok {
            self.privacy_track_progs = next;
            settings_log(&format!("toggle=privacy-track-progs value={next}"));
            self.status = Some(if next {
                "已允许 Windows 跟踪应用启动".into()
            } else {
                "已禁止 Windows 跟踪应用启动".into()
            });
        } else {
            settings_log("toggle=privacy-track-progs error=registry-write-failed");
            self.status = Some("无法写入应用启动跟踪设置".into());
        }
        cx.notify();
    }

    fn toggle_storage_sense(&mut self, cx: &mut Context<Self>) {
        let next = !self.storage_sense_enabled;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\StorageSense\\Parameters\\StoragePolicy",
            "01",
            next as u32,
        );
        if ok {
            self.storage_sense_enabled = next;
            settings_log(&format!("toggle=storage-sense value={next}"));
            self.status = Some(if next {
                "存储感知已开启".into()
            } else {
                "存储感知已关闭".into()
            });
        } else {
            settings_log("toggle=storage-sense error=registry-write-failed");
            self.status = Some("无法写入存储感知设置".into());
        }
        cx.notify();
    }

    fn cycle_storage_cleanup_days(&mut self, cx: &mut Context<Self>) {
        let next = win_sysinfo::desktop_style::next_storage_days(self.storage_cleanup_days);
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\StorageSense\\Parameters\\StoragePolicy",
            "256",
            next,
        );
        if ok {
            self.storage_cleanup_days = next;
            settings_log(&format!("storage-sense=cleanup-days value={next}"));
            self.status = Some(format!("存储感知将在临时文件超过 {next} 天后清理"));
        } else {
            settings_log("storage-sense=cleanup-days error=registry-write-failed");
            self.status = Some("无法写入存储感知清理计划".into());
        }
        cx.notify();
    }

    fn cycle_storage_recycle_days(&mut self, cx: &mut Context<Self>) {
        let next = win_sysinfo::desktop_style::next_storage_days(self.storage_recycle_days);
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\StorageSense\\Parameters\\StoragePolicy",
            "128",
            next,
        );
        if ok {
            self.storage_recycle_days = next;
            settings_log(&format!("storage-sense=recycle-days value={next}"));
            self.status = Some(format!("回收站中的项目将在 {next} 天后清理"));
        } else {
            settings_log("storage-sense=recycle-days error=registry-write-failed");
            self.status = Some("无法写入回收站清理计划".into());
        }
        cx.notify();
    }

    fn toggle_show_seconds(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_seconds;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "ShowSecondsInSystemClock",
            next as u32,
        );
        if ok {
            self.show_seconds = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=show-seconds value={next}"));
            self.status = Some(format!(
                "系统时钟显示秒：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=show-seconds error=registry-write-failed");
            self.status = Some("无法写入系统时钟设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_alignment(&mut self, cx: &mut Context<Self>) {
        let next_left = !self.taskbar_align_left;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarAl",
            if next_left { 0 } else { 1 },
        );
        if ok {
            self.taskbar_align_left = next_left;
            broadcast_setting_change("TraySettings");
            let label = if next_left { "左对齐" } else { "居中" };
            settings_log(&format!("toggle=taskbar-align value={label}"));
            self.status = Some(format!("任务栏对齐方式：{label}"));
        } else {
            settings_log("toggle=taskbar-align error=registry-write-failed");
            self.status = Some("无法写入任务栏对齐方式".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_search(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_search_button;
        let ok = write_hkcu_dword(
            "Software\\WinShell-RS\\Taskbar",
            "SearchVisible",
            u32::from(next),
        );
        if ok {
            self.show_search_button = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-search visible={next}"));
            self.status = Some(format!(
                "任务栏搜索：{}",
                if next {
                    "仅显示搜索图标"
                } else {
                    "已隐藏"
                }
            ));
        } else {
            settings_log("toggle=taskbar-search error=registry-write-failed");
            self.status = Some("无法写入任务栏搜索设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_task_view(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_task_view_button;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "ShowTaskViewButton",
            u32::from(next),
        );
        if ok {
            self.show_task_view_button = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-taskview visible={next}"));
            self.status = Some(format!(
                "任务视图：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=taskbar-taskview error=registry-write-failed");
            self.status = Some("无法写入任务视图设置".into());
        }
        cx.notify();
    }

    fn set_taskbar_position(&mut self, edge: DockEdge, cx: &mut Context<Self>) {
        if self.taskbar_dock == edge {
            return;
        }
        let value = win_sysinfo::desktop_style::taskbar_position_registry_value(edge);
        let label = win_sysinfo::desktop_style::taskbar_position_label(edge);
        let ok = write_hkcu_sz("Software\\WinShell-RS\\Taskbar", "Position", value);
        if ok {
            self.taskbar_dock = edge;
            if !win_sysinfo::desktop_style::taskbar_auto_hide_available(edge) && self.auto_hide {
                let cleared = write_hkcu_dword("Software\\WinShell-RS\\Taskbar", "AutoHide", 0);
                if cleared {
                    self.auto_hide = false;
                    settings_log("set=taskbar-auto-hide enabled=false reason=dock-not-bottom");
                }
            }
            broadcast_setting_change("TraySettings");
            settings_log(&format!("set=taskbar-position value={value} label={label}"));
            self.status = Some(format!("任务栏位置：{label}"));
        } else {
            settings_log("set=taskbar-position error=registry-write-failed");
            self.status = Some("无法写入任务栏位置设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_flashing(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_flashing;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarFlashing",
            u32::from(next),
        );
        if ok {
            self.show_flashing = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-flashing visible={next}"));
            self.status = Some(format!(
                "任务栏应用闪烁：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=taskbar-flashing error=registry-write-failed");
            self.status = Some("无法写入任务栏闪烁设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_show_desktop(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_desktop_on_click;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarSd",
            u32::from(next),
        );
        if ok {
            self.show_desktop_on_click = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-show-desktop visible={next}"));
            self.status = Some(format!(
                "单击任务栏角显示桌面：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=taskbar-show-desktop error=registry-write-failed");
            self.status = Some("无法写入显示桌面设置".into());
        }
        cx.notify();
    }

    /// Persists the same tray-visible keys the host reads every second and uses
    /// for both the taskbar tray and the overflow flyout. Inserting a key pins the
    /// icon to the taskbar; removing it moves the icon back into overflow.
    fn toggle_other_tray_icon(&mut self, key: String, label: String, cx: &mut Context<Self>) {
        let mut visible = crate::library::load_tray_visible();
        let now_visible = if visible.contains(&key) {
            visible.remove(&key);
            false
        } else {
            visible.insert(key.clone());
            true
        };
        let saved = crate::library::save_tray_visible(&visible);
        self.tray_visible_keys = visible;
        settings_log(&format!(
            "toggle=tray-icon key={key} visible={now_visible} saved={saved}"
        ));
        self.status = Some(format!(
            "{label}：{}",
            if now_visible {
                "已显示在任务栏"
            } else {
                "已移到溢出区"
            }
        ));
        cx.notify();
    }

    fn toggle_taskbar_size(&mut self, cx: &mut Context<Self>) {
        let next = !self.taskbar_size_small;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarSize",
            win_sysinfo::desktop_style::taskbar_size_registry_value(next),
        );
        if ok {
            self.taskbar_size_small = next;
            broadcast_setting_change("TraySettings");
            let label = win_sysinfo::desktop_style::taskbar_size_label(next);
            settings_log(&format!("toggle=taskbar-size small={next} label={label}"));
            self.status = Some(format!("任务栏大小：{label}"));
        } else {
            settings_log("toggle=taskbar-size error=registry-write-failed");
            self.status = Some("无法写入任务栏大小设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_auto_hide(&mut self, cx: &mut Context<Self>) {
        if !win_sysinfo::desktop_style::taskbar_auto_hide_available(self.taskbar_dock) {
            settings_log("toggle=taskbar-auto-hide disabled=dock-not-bottom");
            self.status = Some("此设置仅在任务栏位于底部时可用。".into());
            cx.notify();
            return;
        }
        let next = !self.auto_hide;
        let ok = write_hkcu_dword(
            "Software\\WinShell-RS\\Taskbar",
            "AutoHide",
            win_sysinfo::desktop_style::taskbar_auto_hide_registry_value(next),
        );
        if ok {
            self.auto_hide = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-auto-hide enabled={next}"));
            self.status = Some(if next {
                "自动隐藏任务栏：已开启".into()
            } else {
                "自动隐藏任务栏：已关闭".into()
            });
        } else {
            settings_log("toggle=taskbar-auto-hide error=registry-write-failed");
            self.status = Some("无法写入自动隐藏任务栏设置".into());
        }
        cx.notify();
    }

    fn cycle_taskbar_combine_mode(&mut self, primary: bool, cx: &mut Context<Self>) {
        let current = if primary {
            self.taskbar_combine_primary
        } else {
            self.taskbar_combine_secondary
        };
        let next = current.next();
        let key = win_sysinfo::desktop_style::taskbar_button_combine_registry_name(primary);
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            key,
            next.registry_value(),
        );
        if ok {
            if primary {
                self.taskbar_combine_primary = next;
            } else {
                self.taskbar_combine_secondary = next;
            }
            broadcast_setting_change("TraySettings");
            settings_log(&format!(
                "cycle=taskbar-combine primary={primary} value={} label={}",
                next.registry_value(),
                next.label()
            ));
            self.status = Some(format!(
                "{}：{}",
                if primary {
                    "合并任务栏按钮并隐藏标签"
                } else {
                    "合并其他任务栏上的按钮并隐藏标签"
                },
                next.label()
            ));
        } else {
            settings_log(&format!(
                "cycle=taskbar-combine primary={primary} error=registry-write-failed"
            ));
            self.status = Some("无法写入任务栏按钮合并设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_badges(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_badges;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "TaskbarBadges",
            u32::from(next),
        );
        if ok {
            self.show_badges = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-badges visible={next}"));
            self.status = Some(format!(
                "任务栏应用徽章：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=taskbar-badges error=registry-write-failed");
            self.status = Some("无法写入任务栏徽章设置".into());
        }
        cx.notify();
    }

    fn toggle_taskbar_all_monitors(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_on_all_monitors;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "MMTaskbarEnabled",
            u32::from(next),
        );
        if ok {
            self.show_on_all_monitors = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!("toggle=taskbar-all-monitors enabled={next}"));
            self.status = Some(format!(
                "在所有显示器上显示任务栏：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=taskbar-all-monitors error=registry-write-failed");
            self.status = Some("无法写入多显示器任务栏设置".into());
        }
        cx.notify();
    }

    fn cycle_multi_monitor_taskbar_app_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.multi_monitor_taskbar_app_mode.next();
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "MMTaskbarMode",
            next.registry_value(),
        );
        if ok {
            self.multi_monitor_taskbar_app_mode = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!(
                "cycle=multi-monitor-taskbar-apps value={} label={}",
                next.registry_value(),
                next.label()
            ));
            self.status = Some(format!("多个显示器上的任务栏应用：{}", next.label()));
        } else {
            settings_log("cycle=multi-monitor-taskbar-apps error=registry-write-failed");
            self.status = Some("无法写入多显示器任务栏应用设置".into());
        }
        cx.notify();
    }

    fn cycle_taskbar_icon_size(&mut self, cx: &mut Context<Self>) {
        let next = self.taskbar_icon_size_preference.next();
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced",
            "IconSizePreference",
            next.registry_value(),
        );
        if ok {
            self.taskbar_icon_size_preference = next;
            broadcast_setting_change("TraySettings");
            settings_log(&format!(
                "cycle=taskbar-icon-size preference={} value={}",
                next.label(),
                next.registry_value()
            ));
            self.status = Some(format!("显示更小的应用图标：{}", next.label()));
        } else {
            settings_log("cycle=taskbar-icon-size error=registry-write-failed");
            self.status = Some("无法写入任务栏图标大小设置".into());
        }
        cx.notify();
    }

    fn toggle_game_mode(&mut self, cx: &mut Context<Self>) {
        let next = !self.game_mode;
        let ok = write_hkcu_dword(
            "Software\\Microsoft\\GameBar",
            "AutoGameModeEnabled",
            next as u32,
        );
        if ok {
            self.game_mode = next;
            broadcast_setting_change("ImmersiveColorSet");
            settings_log(&format!("toggle=game-mode value={next}"));
            self.status = Some(format!(
                "游戏模式：{}",
                if next { "已开启" } else { "已关闭" }
            ));
        } else {
            settings_log("toggle=game-mode error=registry-write-failed");
            self.status = Some("无法写入游戏模式设置".into());
        }
        cx.notify();
    }

    fn toggle_radio(&mut self, kind: win_sysinfo::radio::RadioKindId, cx: &mut Context<Self>) {
        let Some(current) = self.radios.iter().find(|radio| radio.kind == kind) else {
            settings_log(&format!(
                "radio=toggle kind={} error=not_found",
                kind.label()
            ));
            self.status = Some(format!("未找到{}设备", kind.label()));
            cx.notify();
            return;
        };
        let target = !current.on;
        match win_sysinfo::radio::set_radio_enabled(kind, target) {
            Ok(on) => {
                self.radios = win_sysinfo::radio::radios().unwrap_or_default();
                settings_log(&format!("radio=toggle kind={} on={on}", kind.label()));
                self.status = Some(format!(
                    "{}已{}",
                    kind.label(),
                    if on { "开启" } else { "关闭" }
                ));
            }
            Err(err) => {
                self.radios = win_sysinfo::radio::radios().unwrap_or_default();
                settings_log(&format!(
                    "radio=toggle kind={} error={}",
                    kind.label(),
                    err.replace(['\n', '\r'], " ")
                ));
                self.status = Some(format!("切换{}失败：{err}", kind.label()));
            }
        }
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        match win_sysinfo::audio::toggle_default_render_mute() {
            Ok(state) => {
                self.audio = Some(state);
                settings_log(&format!(
                    "toggle=mute muted={} volume={}",
                    state.muted, state.volume_percent
                ));
                self.status = Some(if state.muted {
                    "已静音".into()
                } else {
                    "已取消静音".into()
                });
            }
            Err(err) => {
                settings_log(&format!(
                    "toggle=mute error={}",
                    err.replace(['\n', '\r'], " ")
                ));
                self.status = Some(format!("切换静音失败：{err}"));
            }
        }
        cx.notify();
    }

    fn apply_volume_percent(&mut self, percent: u8, cx: &mut Context<Self>) {
        if self.slider_last_sent == Some(percent) {
            return;
        }
        self.slider_last_sent = Some(percent);
        match win_sysinfo::audio::set_default_render_volume(percent) {
            Ok(state) => {
                self.audio = Some(state);
                settings_log(&format!(
                    "slider=volume percent={percent} actual={}",
                    state.volume_percent
                ));
            }
            Err(err) => {
                settings_log(&format!(
                    "slider=volume percent={percent} error={}",
                    err.replace(['\n', '\r'], " ")
                ));
            }
        }
        cx.notify();
    }

    fn apply_brightness_percent(&mut self, percent: u8, cx: &mut Context<Self>) {
        if self.slider_last_sent == Some(percent) {
            return;
        }
        self.slider_last_sent = Some(percent);
        match win_sysinfo::brightness::set_default_brightness_percent(percent) {
            Ok(state) => {
                self.brightness = Some(state);
                settings_log(&format!(
                    "slider=brightness percent={percent} actual={}",
                    state.percent
                ));
            }
            Err(code) => {
                settings_log(&format!("slider=brightness percent={percent} error={code}"));
            }
        }
        cx.notify();
    }

    fn format_scale_percent(dpi: u32) -> u32 {
        (dpi as f32 * 100.0 / 96.0).round() as u32
    }

    fn slider_percent_from_x(x: f32, window_width: f32) -> u8 {
        let track_left = window_width - SLIDER_TRACK_RIGHT_INSET - SLIDER_TRACK_WIDTH;
        (((x - track_left) / SLIDER_TRACK_WIDTH).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    fn apply_slider_percent(&mut self, kind: SliderKind, percent: u8, cx: &mut Context<Self>) {
        match kind {
            SliderKind::Volume => self.apply_volume_percent(percent, cx),
            SliderKind::Brightness => self.apply_brightness_percent(percent, cx),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn slider_row(
        &self,
        cx: &mut Context<Self>,
        kind: SliderKind,
        id: &'static str,
        icon: &'static str,
        title: &'static str,
        desc: String,
        percent: u8,
        enabled: bool,
    ) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let track_bg = if self.theme_light {
            rgba(0x00000022)
        } else {
            rgba(0xffffff30)
        };
        let width = SLIDER_TRACK_WIDTH;
        let fill = (percent as f32 / 100.0 * width).clamp(0.0, width);
        let thumb = (fill - 8.0).clamp(0.0, width - 16.0);
        let down = cx.listener(
            move |this: &mut Self,
                  event: &MouseDownEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                if event.button == MouseButton::Left && enabled {
                    this.dragging_slider = Some(kind);
                    this.slider_last_sent = None;
                    let x: f32 = event.position.x.into();
                    let percent =
                        Self::slider_percent_from_x(x, window.viewport_size().width.as_f32());
                    this.apply_slider_percent(kind, percent, cx);
                }
            },
        );
        let moved = cx.listener(
            move |this: &mut Self,
                  event: &MouseMoveEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| {
                if this.dragging_slider == Some(kind) {
                    let x: f32 = event.position.x.into();
                    let percent =
                        Self::slider_percent_from_x(x, window.viewport_size().width.as_f32());
                    this.apply_slider_percent(kind, percent, cx);
                }
            },
        );
        let up = cx.listener(
            move |this: &mut Self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                if this.dragging_slider == Some(kind) {
                    this.dragging_slider = None;
                    this.slider_last_sent = None;
                    cx.notify();
                }
            },
        );
        h_flex()
            .id(id)
            .w_full()
            .h(px(66.0))
            .px(px(CARD_PX))
            .gap(px(12.0))
            .items_center()
            .rounded(px(6.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(
                Icon::default()
                    .data(icon.as_bytes())
                    .with_size(px(20.0))
                    .text_color(icon_color_for(self.theme_light)),
            )
            .child(
                v_flex()
                    .w(px(200.0))
                    .min_w(px(0.0))
                    .gap(px(2.0))
                    .child(div().text_size(px(13.5)).text_color(text).child(title))
                    .child(div().text_size(px(11.5)).text_color(muted).child(desc)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id(format!("{id}-track"))
                    .relative()
                    .w(px(width))
                    .h(px(24.0))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, down)
                    .on_mouse_move(moved)
                    .on_mouse_up(MouseButton::Left, up)
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(10.0))
                            .w(px(width))
                            .h(px(4.0))
                            .rounded(px(2.0))
                            .bg(track_bg),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(0.0))
                            .top(px(10.0))
                            .w(px(fill))
                            .h(px(4.0))
                            .rounded(px(2.0))
                            .bg(accent),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(thumb))
                            .top(px(6.0))
                            .size(px(12.0))
                            .rounded(px(6.0))
                            .bg(accent)
                            .border_2()
                            .border_color(rgb(0xffffff)),
                    ),
            )
            .child(
                div()
                    .w(px(44.0))
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(text)
                    .child(format!("{percent}%")),
            )
            .into_any_element()
    }

    fn info_line(&self, label: &str, value: String) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let border = self.card_border();
        h_flex()
            .w_full()
            .min_h(px(40.0))
            .py(px(6.0))
            .gap(px(12.0))
            .items_center()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .w(px(150.0))
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .text_color(text)
                    .child(value),
            )
            .into_any_element()
    }

    fn card_title(&self, title: &str) -> AnyElement {
        let text = self.text_color();
        div()
            .text_size(px(15.5))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(text)
            .child(title.to_string())
            .into_any_element()
    }

    fn action_button(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: &'static str,
        act: Act,
    ) -> AnyElement {
        let text = self.text_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        h_flex()
            .id(id)
            .h(px(36.0))
            .px(px(14.0))
            .items_center()
            .rounded(px(4.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |style| style.bg(card_hover))
            .on_click(cx.listener(move |_this, _: &ClickEvent, _window, _cx| {
                act.run();
            }))
            .text_size(px(12.0))
            .text_color(text)
            .child(label)
            .into_any_element()
    }

    fn render_system_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.muted_color();
        v_flex()
            .id("settings-page-system")
            .w_full()
            .gap(px(12.0))
            .child(self.hardware_tiles(cx))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("管理显示、声音、电源、存储和设备信息。"),
            )
            .child(self.render_rows_list(SettingsPage::System, cx))
            .into_any_element()
    }

    fn render_about_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        let accent = self.accent_color();
        let windows = self.windows.clone();
        let hardware = self.hardware.clone();
        let gpus = if hardware.gpu_names.is_empty() {
            "正在检测…".to_string()
        } else {
            hardware.gpu_names.join(" / ")
        };
        let memory_line = if hardware.memory_speed > 0 {
            format!(
                "{}（{} MT/s）",
                format_gib(hardware.memory_total),
                hardware.memory_speed
            )
        } else {
            format_gib(hardware.memory_total)
        };
        let arch = std::env::var("PROCESSOR_ARCHITECTURE").unwrap_or_default();
        let arch_label = match arch.as_str() {
            "AMD64" => "64 位操作系统，基于 x64 的处理器",
            "ARM64" => "64 位操作系统，基于 ARM64 的处理器",
            "x86" => "32 位操作系统，基于 x86 的处理器",
            _ => "64 位操作系统",
        };

        let mut device_info = v_flex().w_full();
        let device_lines = [
            ("设备名称", self.computer_name.clone()),
            ("处理器", hardware.cpu_name.clone()),
            ("机带 RAM", memory_line),
            ("图形卡", gpus),
            (
                "存储",
                if hardware.storage_total() > 0 {
                    format!(
                        "{}（可用 {}）",
                        format_capacity(hardware.storage_total()),
                        format_capacity(hardware.storage_free())
                    )
                } else {
                    "未知".into()
                },
            ),
            ("设备 ID", windows.machine_guid.clone()),
            ("产品 ID", windows.product_id.clone()),
            ("系统类型", arch_label.to_string()),
            ("笔和触控", "没有笔或触控输入".to_string()),
        ];
        for (label, value) in device_lines {
            device_info = device_info.child(self.info_line(label, value));
        }
        let mut windows_info = v_flex().w_full();
        for (label, value) in [
            ("版本", windows.product_name.clone()),
            (
                "版本",
                if windows.display_version.is_empty() {
                    "未知".into()
                } else {
                    windows.display_version.clone()
                },
            ),
            ("安装日期", windows.install_date.clone()),
            ("操作系统版本", windows.version_line()),
        ] {
            windows_info = windows_info.child(self.info_line(label, value));
        }

        v_flex()
            .id("settings-page-about")
            .w_full()
            .gap(px(12.0))
            .child(self.hardware_tiles(cx))
            .child(
                h_flex()
                    .w_full()
                    .p(px(CARD_PX))
                    .gap(px(14.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded(px(8.0))
                            .bg(rgb(0x2f5f8f))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::default()
                                    .data(IC_SYSTEM.as_bytes())
                                    .with_size(px(24.0))
                                    .text_color(rgb(0xffffff)),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text)
                                    .child(self.computer_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(muted)
                                    .child(self.model_name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-rename-device")
                            .h(px(32.0))
                            .px(px(14.0))
                            .rounded(px(4.0))
                            .bg(self.selected_bg())
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |style| style.bg(card_hover))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL sysdm.cpl").run();
                                this.status = Some("已打开系统属性以重命名这台电脑".into());
                                cx.notify();
                            }))
                            .text_size(px(12.0))
                            .text_color(text)
                            .child("重命名这台电脑"),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .px(px(CARD_PX))
                    .pt(px(12.0))
                    .pb(px(4.0))
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .gap(px(2.0))
                    .child(self.card_title("设备信息"))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("此电脑的硬件和系统标识"),
                    )
                    .child(device_info),
            )
            .child(
                v_flex()
                    .w_full()
                    .px(px(CARD_PX))
                    .pt(px(12.0))
                    .pb(px(4.0))
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .gap(px(2.0))
                    .child(self.card_title("Windows 信息"))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("有关这台电脑上 Windows 的详细信息"),
                    )
                    .child(windows_info),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(self.action_button(
                        cx,
                        "settings-link-domain",
                        "域或工作组",
                        Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL sysdm.cpl"),
                    ))
                    .child(self.action_button(
                        cx,
                        "settings-link-protection",
                        "系统保护",
                        Act::Cmd("SystemPropertiesProtection.exe"),
                    ))
                    .child(self.action_button(
                        cx,
                        "settings-link-advanced",
                        "高级系统设置",
                        Act::Cmd("SystemPropertiesAdvanced.exe"),
                    )),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(accent)
                    .child("相关链接"),
            )
            .child(self.render_rows_list(SettingsPage::About, cx))
            .into_any_element()
    }

    fn render_display_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let monitors = self.monitors.clone();
        let selected = self.selected_monitor.min(monitors.len().saturating_sub(1));
        let min_x = monitors.iter().map(|m| m.rect.left).min().unwrap_or(0);
        let min_y = monitors.iter().map(|m| m.rect.top).min().unwrap_or(0);
        let max_x = monitors
            .iter()
            .map(|m| m.rect.left + m.rect.width())
            .max()
            .unwrap_or(1);
        let max_y = monitors
            .iter()
            .map(|m| m.rect.top + m.rect.height())
            .max()
            .unwrap_or(1);
        let span_x = (max_x - min_x).max(1) as f32;
        let span_y = (max_y - min_y).max(1) as f32;
        let canvas_w = 860.0f32;
        let canvas_h = 196.0f32;
        let scale = ((canvas_w - 72.0) / span_x).min((canvas_h - 40.0) / span_y);
        let off_x = (canvas_w - span_x * scale) / 2.0;
        let off_y = (canvas_h - span_y * scale) / 2.0;

        let mut canvas = div()
            .id("settings-monitor-canvas")
            .relative()
            .w_full()
            .h(px(canvas_h))
            .rounded(px(6.0))
            .bg(if self.theme_light {
                rgb(0xebebeb)
            } else {
                rgb(0x1b1b1b)
            })
            .border_1()
            .border_color(border)
            .overflow_hidden();
        for (index, monitor) in monitors.iter().enumerate() {
            let left = off_x + (monitor.rect.left - min_x) as f32 * scale;
            let top = off_y + (monitor.rect.top - min_y) as f32 * scale;
            let width = (monitor.rect.width() as f32 * scale).max(48.0);
            let height = (monitor.rect.height() as f32 * scale).max(30.0);
            let is_selected = index == selected;
            let id = format!("settings-monitor-{index}");
            let mut el = div()
                .id(id)
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .rounded(px(4.0))
                .bg(if is_selected {
                    rgb(0x3a5d8f)
                } else {
                    rgb(0x30343b)
                })
                .border_2()
                .border_color(if is_selected { accent } else { border })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.selected_monitor = index;
                    settings_log(&format!("monitor=selected index={}", index + 1));
                    cx.notify();
                }))
                .child(
                    div()
                        .absolute()
                        .left(px(8.0))
                        .top(px(6.0))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xffffff))
                        .child(format!("{}", index + 1)),
                );
            if monitor.primary {
                el = el.child(
                    div()
                        .absolute()
                        .right(px(8.0))
                        .bottom(px(6.0))
                        .text_size(px(10.5))
                        .text_color(rgba(0xffffffb0))
                        .child("主显示器"),
                );
            }
            canvas = canvas.child(el);
        }

        let selected_info = if let Some(monitor) = monitors.get(selected) {
            let scale_percent = Self::format_scale_percent(monitor.dpi);
            format!(
                "显示器 {}：{} × {}，缩放 {}%（{} dpi）{}",
                selected + 1,
                monitor.rect.width(),
                monitor.rect.height(),
                scale_percent,
                monitor.dpi,
                if monitor.primary {
                    "，主显示器"
                } else {
                    ""
                }
            )
        } else {
            "未检测到显示器".into()
        };

        let mut page = v_flex()
            .id("settings-page-display")
            .w_full()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("选择显示器以查看其分辨率、缩放比例和排列方式。"),
            )
            .child(
                v_flex()
                    .w_full()
                    .p(px(CARD_PX))
                    .gap(px(10.0))
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(self.card_title("显示器布局"))
                    .child(canvas)
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(text)
                            .child(selected_info),
                    ),
            );
        if let Some(brightness) = self.brightness {
            page = page.child(self.slider_row(
                cx,
                SliderKind::Brightness,
                "settings-brightness-row",
                IC_BRIGHTNESS,
                "亮度",
                "调整主显示器亮度".into(),
                brightness.percent,
                true,
            ));
        }
        page.child(self.render_rows_list(SettingsPage::Display, cx))
            .into_any_element()
    }

    fn render_sound_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let audio = self.audio;
        let volume = audio.map(|state| state.volume_percent).unwrap_or(0);
        let muted_state = audio.map(|state| state.muted).unwrap_or(false);
        let desc = if audio.is_some() {
            if muted_state {
                "主音量（已静音）".to_string()
            } else {
                "主音量".to_string()
            }
        } else {
            "未检测到音频输出设备".to_string()
        };
        let mut page = v_flex()
            .id("settings-page-sound")
            .w_full()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("调整系统主音量和静音状态；设备与声音方案可在经典声音控制面板中管理。"),
            );
        if audio.is_some() {
            page = page
                .child(self.slider_row(
                    cx,
                    SliderKind::Volume,
                    "settings-volume-row",
                    IC_SOUND,
                    "主音量",
                    desc,
                    volume,
                    true,
                ))
                .child(self.render_toggle_row(
                    cx,
                    "settings-mute-row",
                    IC_SOUND,
                    "静音",
                    if muted_state {
                        "当前已静音，点击取消静音".into()
                    } else {
                        "关闭系统主音量输出".into()
                    },
                    muted_state,
                    |this, cx| this.toggle_mute(cx),
                ));
        } else {
            page = page.child(
                h_flex()
                    .w_full()
                    .min_h(px(64.0))
                    .px(px(CARD_PX))
                    .items_center()
                    .rounded(px(6.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .text_size(px(12.5))
                    .text_color(text)
                    .child("未检测到默认音频输出设备，请在声音控制面板中选择播放设备。"),
            );
        }
        page.child(self.render_rows_list(SettingsPage::Sound, cx))
            .into_any_element()
    }

    fn render_accent_color_picker(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let hover_bg = self.selected_bg();
        let mut swatches = h_flex().gap(px(8.0)).items_center().flex_wrap();
        for (index, (_name, color)) in ACCENT_SWATCHES.iter().enumerate() {
            let selected = self.accent_rgb == *color;
            let color = *color;
            let ring = if selected { accent } else { rgba(0x00000000) };
            swatches = swatches.child(
                div()
                    .id(format!("settings-accent-{index}"))
                    .size(px(36.0))
                    .rounded(px(18.0))
                    .border_2()
                    .border_color(ring)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.apply_accent_color(color, cx);
                    }))
                    .child(
                        div()
                            .size(px(26.0))
                            .rounded(px(13.0))
                            .bg(rgb(((color[0] as u32) << 16)
                                | ((color[1] as u32) << 8)
                                | color[2] as u32))
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |dot| {
                                dot.child(
                                    Icon::default()
                                        .data(IC_CHECK.as_bytes())
                                        .with_size(px(14.0))
                                        .text_color(rgb(0xffffff)),
                                )
                            }),
                    ),
            );
        }
        v_flex()
            .id("settings-accent-card")
            .w_full()
            .p(px(CARD_P16))
            .gap(px(10.0))
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(self.card_title("强调色"))
            .child(div().text_size(px(11.5)).text_color(muted).child(format!(
                "选择 Windows 强调色并立即写入 DWM 设置（当前 #{:02X}{:02X}{:02X}）。",
                self.accent_rgb[0], self.accent_rgb[1], self.accent_rgb[2]
            )))
            .child(swatches)
            .into_any_element()
    }

    fn render_personalization_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let preview = div()
            .w(px(286.0))
            .h(px(160.0))
            .rounded(px(6.0))
            .overflow_hidden()
            .flex_none()
            .bg(if self.theme_light {
                rgb(0x8fb6e8)
            } else {
                rgb(0x1f3352)
            })
            .relative();
        let preview = if let Some(wallpaper) = self.wallpaper.clone() {
            preview.child(
                img(wallpaper)
                    .absolute()
                    .left(px(0.0))
                    .top(px(0.0))
                    .w(px(286.0))
                    .h(px(160.0))
                    .object_fit(ObjectFit::Cover),
            )
        } else {
            preview
                .child(
                    div()
                        .absolute()
                        .right(px(16.0))
                        .bottom(px(16.0))
                        .w(px(170.0))
                        .h(px(88.0))
                        .rounded(px(6.0))
                        .bg(rgba(0xffffff20))
                        .border_1()
                        .border_color(rgba(0xffffff30)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(18.0))
                        .top(px(20.0))
                        .w(px(86.0))
                        .h(px(52.0))
                        .rounded(px(4.0))
                        .bg(rgba(0xffffff28)),
                )
        };
        let current_theme = if self.theme_light {
            "Windows（浅色）"
        } else {
            "Windows（深色）"
        };
        let split_modes = self.uses_split_theme_modes();
        v_flex()
            .id("settings-page-personalization")
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .p(px(CARD_P16))
                    .gap(px(18.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(preview)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(8.0))
                            .child(self.card_title("背景和主题"))
                            .child(div().text_size(px(12.0)).text_color(muted).child(format!("当前主题：{current_theme}；背景图片和配色由 Windows 个性化管理。")))
                            .child(
                                h_flex()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("settings-open-classic-personalization")
                                            .h(px(32.0))
                                            .px(px(14.0))
                                            .rounded(px(4.0))
                                            .bg(self.selected_bg())
                                            .border_1()
                                            .border_color(border)
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(12.0))
                                            .text_color(text)
                                            .on_click(cx.listener(|_this, _: &ClickEvent, _window, _cx| {
                                                Act::Cmd("rundll32.exe shell32.dll,Control_RunDLL desk.cpl").run();
                                            }))
                                            .child("打开经典个性化"),
                                    )
                                    .when(!split_modes, |row| {
                                        row.child(
                                            div()
                                                .id("settings-toggle-mode-personalization")
                                                .h(px(32.0))
                                                .px(px(14.0))
                                                .rounded(px(4.0))
                                                .bg(accent)
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .text_size(px(12.0))
                                                .text_color(rgb(0xffffff))
                                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                                    let light = !this.theme_light;
                                                    this.apply_theme_mode(light, cx);
                                                }))
                                                .child(if self.theme_light { "切换到深色模式" } else { "切换到浅色模式" }),
                                        )
                                    }),
                            ),
                    ),
            )
            .when(split_modes, |page| {
                page.child(
                    v_flex()
                        .w_full()
                        .p(px(CARD_P16))
                        .gap(px(8.0))
                        .rounded(px(8.0))
                        .bg(card)
                        .border_1()
                        .border_color(border)
                        .child(self.card_title("选择颜色模式"))
                        .child(self.render_mode_choice_row(
                            cx,
                            "settings-personalization-windows-mode",
                            "Windows 模式",
                            "更改任务栏、开始菜单和通知区域的颜色",
                            self.system_light,
                            true,
                        ))
                        .child(self.render_mode_choice_row(
                            cx,
                            "settings-personalization-app-mode",
                            "应用模式",
                            "更改应用的颜色模式",
                            self.theme_light,
                            false,
                        )),
                )
            })
            .child(self.render_accent_color_picker(cx))
            .child(self.render_toggle_row(
                cx,
                "settings-transparency-toggle",
                IC_PERSONALIZATION,
                "透明效果",
                if self.transparency_enabled {
                    "已开启：Windows 和任务栏使用透明/亚克力效果（宿主重启后刷新材质）".into()
                } else {
                    "已关闭：Windows 和任务栏使用不透明纯色（宿主重启后刷新材质）".into()
                },
                self.transparency_enabled,
                |this, cx| this.toggle_transparency(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-color-prevalence-toggle",
                IC_PERSONALIZATION,
                "在“开始”和任务栏上显示强调色",
                if self.accent_on_taskbar {
                    "已开启：开始菜单与任务栏采用当前强调色".into()
                } else {
                    "已关闭：开始菜单与任务栏使用默认主题配色".into()
                },
                self.accent_on_taskbar,
                |this, cx| this.toggle_accent_on_taskbar(cx),
            ))
            .child(
                v_flex()
                    .w_full()
                    .p(px(CARD_P16))
                    .gap(px(12.0))
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(self.card_title("选择主题"))
                    .child(div().text_size(px(11.5)).text_color(muted).child("浅色/深色主题会立即应用到 Windows 应用；其余卡片对应系统真实主题文件，点击即可切换主题与壁纸。"))
                    .child(self.render_theme_tiles(cx)),
            )
            .child(self.render_rows_list(SettingsPage::Personalization, cx))
            .into_any_element()
    }

    fn render_network_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let wifi = self
            .radios
            .iter()
            .find(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Wifi)
            .cloned();
        let connected_adapter = self
            .hardware
            .adapters
            .iter()
            .find(|adapter| !adapter.ipv4.is_empty())
            .or_else(|| {
                self.hardware
                    .adapters
                    .iter()
                    .find(|adapter| !adapter.ipv6.is_empty())
            });
        let header_desc = if let Some(adapter) = connected_adapter {
            format!(
                "{} · {} · 已连接",
                adapter.name,
                if adapter.ipv4.is_empty() {
                    adapter.ipv6.as_str()
                } else {
                    adapter.ipv4.as_str()
                }
            )
        } else {
            match &wifi {
                Some(radio) if radio.on => "Wi-Fi 已开启，网络适配器由 Windows 管理".into(),
                Some(_) => "Wi-Fi 已关闭，开启后连接无线网络".into(),
                None => "未检测到已连接的网络适配器".into(),
            }
        };
        let mut page = v_flex()
            .id("settings-page-network")
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .p(px(CARD_P16))
                    .gap(px(14.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded(px(10.0))
                            .bg(rgb(0x2d5f8f))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::default()
                                    .data(IC_WIFI.as_bytes())
                                    .with_size(px(22.0))
                                    .text_color(rgb(0xffffff)),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text)
                                    .child("网络和 Internet"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(muted)
                                    .child(header_desc),
                            ),
                    )
                    .child(div().text_size(px(12.0)).text_color(accent).child(
                        if connected_adapter.is_some() {
                            "已连接"
                        } else {
                            "网络状态"
                        },
                    )),
            );
        if !self.hardware.adapters.is_empty() {
            let mut adapter_card = v_flex()
                .w_full()
                .p(px(CARD_P16))
                .gap(px(10.0))
                .rounded(px(8.0))
                .bg(card)
                .border_1()
                .border_color(border)
                .child(self.card_title("网络适配器"));
            for adapter in &self.hardware.adapters {
                let connected = !adapter.ipv4.is_empty() || !adapter.ipv6.is_empty();
                let address = if !adapter.ipv4.is_empty() {
                    adapter.ipv4.as_str()
                } else if !adapter.ipv6.is_empty() {
                    adapter.ipv6.as_str()
                } else {
                    "未分配 IP 地址"
                };
                let kind = if adapter.kind.trim().is_empty() {
                    "网络适配器"
                } else {
                    adapter.kind.as_str()
                };
                let detail = format!(
                    "{kind} · {} · {address}",
                    format_link_speed(adapter.link_speed_bps)
                );
                adapter_card = adapter_card.child(
                    h_flex()
                        .w_full()
                        .gap(px(12.0))
                        .items_center()
                        .child(
                            Icon::default()
                                .data(IC_NETWORK.as_bytes())
                                .with_size(px(18.0))
                                .text_color(icon_color_for(self.theme_light)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(text)
                                        .child(adapter.name.clone()),
                                )
                                .child(div().text_size(px(11.5)).text_color(muted).child(detail)),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(if connected { accent } else { muted })
                                .child(if connected { "已连接" } else { "未连接" }),
                        ),
                );
            }
            page = page.child(adapter_card);
        }
        if wifi.is_some() {
            let wifi_on = wifi.as_ref().map(|r| r.on).unwrap_or(false);
            page = page.child(self.render_toggle_row(
                cx,
                "settings-wifi-toggle",
                IC_WIFI,
                "Wi-Fi",
                if wifi_on {
                    "已开启，点击关闭无线网络".into()
                } else {
                    "已关闭，点击开启无线网络".into()
                },
                wifi_on,
                |this, cx| this.toggle_radio(win_sysinfo::radio::RadioKindId::Wifi, cx),
            ));
        }
        page.child(self.render_rows_list(SettingsPage::Network, cx))
            .into_any_element()
    }

    fn render_bluetooth_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.muted_color();
        let bt = self
            .radios
            .iter()
            .find(|radio| radio.kind == win_sysinfo::radio::RadioKindId::Bluetooth)
            .cloned();
        let mut page = v_flex()
            .id("settings-page-bluetooth")
            .w_full()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("管理蓝牙开关、配对设备和打印机；关闭蓝牙后其他设备将无法发现此电脑。"),
            );
        if let Some(radio) = bt {
            let on = radio.on;
            let desc = if on {
                format!("{} · 可发现为“{}”", radio.name, self.computer_name)
            } else {
                format!("{} · 已关闭", radio.name)
            };
            page = page.child(self.render_toggle_row(
                cx,
                "settings-bluetooth-toggle",
                IC_BLUETOOTH,
                "蓝牙",
                desc,
                on,
                |this, cx| this.toggle_radio(win_sysinfo::radio::RadioKindId::Bluetooth, cx),
            ));
        } else {
            page = page.child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("未检测到蓝牙无线电；仍可通过设备管理器查看蓝牙适配器。"),
            );
        }
        page.child(self.render_rows_list(SettingsPage::Bluetooth, cx))
            .into_any_element()
    }

    fn render_taskbar_position_row(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let selected_bg = self.selected_bg();
        let accent = self.accent_color();
        let mut options = h_flex().w_full().gap(px(8.0));
        for (idx, edge) in [
            DockEdge::Bottom,
            DockEdge::Top,
            DockEdge::Left,
            DockEdge::Right,
        ]
        .into_iter()
        .enumerate()
        {
            let selected = self.taskbar_dock == edge;
            let label = win_sysinfo::desktop_style::taskbar_position_label(edge);
            let bar_color = if selected { accent } else { muted };
            let mut bar = if edge.is_horizontal() {
                h_flex()
            } else {
                v_flex()
            };
            bar = bar
                .absolute()
                .rounded(px(1.0))
                .bg(bar_color)
                .items_center()
                .justify_center()
                .gap(px(3.0));
            bar = match edge {
                DockEdge::Bottom => bar.bottom(px(0.0)).left(px(0.0)).right(px(0.0)).h(px(7.0)),
                DockEdge::Top => bar.top(px(0.0)).left(px(0.0)).right(px(0.0)).h(px(7.0)),
                DockEdge::Left => bar.left(px(0.0)).top(px(0.0)).bottom(px(0.0)).w(px(7.0)),
                DockEdge::Right => bar.right(px(0.0)).top(px(0.0)).bottom(px(0.0)).w(px(7.0)),
            };
            for _ in 0..3 {
                bar = bar.child(
                    div()
                        .size(px(3.0))
                        .rounded_full()
                        .bg(themed_rgba(0xffffffcc)),
                );
            }
            let preview = div()
                .relative()
                .w_full()
                .h(px(46.0))
                .rounded(px(4.0))
                .bg(selected_bg)
                .border_1()
                .border_color(if selected { accent } else { border })
                .overflow_hidden()
                .child(bar);
            options = options.child(
                v_flex()
                    .id(("settings-taskbar-position", idx))
                    .flex_1()
                    .gap(px(6.0))
                    .p(px(8.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .border_1()
                    .border_color(if selected { accent } else { border })
                    .bg(if selected { selected_bg } else { card })
                    .hover(|s| s.border_color(accent))
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _: &mut Window, cx| {
                            this.set_taskbar_position(edge, cx);
                        }),
                    )
                    .child(preview)
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_size(px(11.5))
                            .text_color(if selected { text } else { muted })
                            .child(label),
                    ),
            );
        }
        v_flex()
            .w_full()
            .p(px(16.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(
                h_flex().w_full().items_center().child(
                    v_flex()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text)
                                .child("任务栏位置"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(muted)
                                .child("选择任务栏停靠屏幕边缘；切换后任务栏和开始菜单随位置更新"),
                        ),
                ),
            )
            .child(options)
            .into_any_element()
    }

    fn render_other_tray_icons_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let mut rows = v_flex().w_full().gap(px(0.0));
        if self.tray_snapshot.is_empty() {
            rows = rows.child(
                div()
                    .w_full()
                    .py(px(18.0))
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("当前没有第三方后台应用在通知区域注册图标。启动带托盘图标的应用后，会在这里与任务栏溢出区实时同步。"),
            );
        } else {
            for (index, entry) in self.tray_snapshot.iter().enumerate() {
                let visible = self.tray_visible_keys.contains(&entry.key);
                let owner_name = std::path::Path::new(&entry.owner)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("")
                    .to_string();
                let label = if entry.title.trim().is_empty() {
                    if owner_name.is_empty() {
                        "后台应用".to_string()
                    } else {
                        owner_name.clone()
                    }
                } else {
                    entry.title.clone()
                };
                let description = if owner_name.is_empty() {
                    "通知区域图标".to_string()
                } else {
                    owner_name
                };
                let key = entry.key.clone();
                let click_label = label.clone();
                let mut row = h_flex()
                    .id(format!("settings-tray-icon-{index}"))
                    .w_full()
                    .h(px(56.0))
                    .gap(px(12.0))
                    .items_center()
                    .child(
                        Icon::default()
                            .data(IC_TASKVIEW.as_bytes())
                            .with_size(px(18.0))
                            .text_color(icon_color_for(self.theme_light)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(1.0))
                            .child(div().text_size(px(13.0)).text_color(text).child(label))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(muted)
                                    .child(description),
                            ),
                    )
                    .child(
                        div()
                            .id(format!("settings-tray-icon-toggle-{index}"))
                            .w(px(44.0))
                            .h(px(24.0))
                            .rounded(px(12.0))
                            .bg(if visible { accent } else { self.selected_bg() })
                            .border_1()
                            .border_color(if visible { accent } else { border })
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_size(px(11.0))
                            .text_color(if visible { rgb(0xffffff) } else { text })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.toggle_other_tray_icon(key.clone(), click_label.clone(), cx);
                            }))
                            .child(if visible { "开" } else { "关" }),
                    );
                if index + 1 < self.tray_snapshot.len() {
                    row = row.border_b_1().border_color(border);
                }
                rows = rows.child(row);
            }
        }
        v_flex()
            .id("settings-page-other-tray-icons")
            .w_full()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("选择显示在任务栏上的后台应用图标；关闭后图标保留在通知区域并移入任务栏溢出区（^）。"),
            )
            .child(
                v_flex()
                    .w_full()
                    .p(px(CARD_P16))
                    .gap(px(4.0))
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(self.card_title("其他系统托盘图标"))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child(format!(
                                "当前检测到 {} 个第三方通知区域图标；更改会即时同步到运行中的任务栏。",
                                self.tray_snapshot.len()
                            )),
                    )
                    .child(rows),
            )
            .into_any_element()
    }

    fn render_taskbar_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let align_label = if self.taskbar_align_left {
            "左对齐"
        } else {
            "居中"
        };
        let search_label = if self.show_search_button {
            "仅搜索图标"
        } else {
            "隐藏"
        };
        let taskbar_size_label =
            win_sysinfo::desktop_style::taskbar_size_label(self.taskbar_size_small);
        let icon_size_label = self.taskbar_icon_size_preference.label();
        let auto_hide_available =
            win_sysinfo::desktop_style::taskbar_auto_hide_available(self.taskbar_dock);
        let auto_hide_on = self.auto_hide && auto_hide_available;
        let combine_primary_label = self.taskbar_combine_primary.label();
        let combine_primary_desc = format!(
            "主任务栏：{}；点击切换",
            self.taskbar_combine_primary.description()
        );
        let combine_secondary_label = self.taskbar_combine_secondary.label();
        let combine_secondary_desc = format!(
            "其他任务栏：{}；点击切换",
            self.taskbar_combine_secondary.description()
        );
        let multi_display_apps_label = self.multi_monitor_taskbar_app_mode.label();
        let multi_display_apps_desc = self.multi_monitor_taskbar_app_mode.description();
        v_flex()
            .id("settings-page-taskbar")
            .w_full()
            .gap(px(10.0))
            .child(
                v_flex()
                    .gap(px(1.0))
                    .pt(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("任务栏项"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("显示或隐藏显示在任务栏上的按钮"),
                    ),
            )
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-search",
                IC_SEARCH,
                "搜索",
                if self.show_search_button {
                    "在任务栏上显示搜索图标".into()
                } else {
                    "搜索按钮已从任务栏隐藏".into()
                },
                search_label.into(),
                |this, cx| this.toggle_taskbar_search(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-taskbar-taskview-toggle",
                IC_TASKVIEW,
                "任务视图",
                if self.show_task_view_button {
                    "已开启：点击任务栏按钮查看虚拟桌面和窗口".into()
                } else {
                    "已关闭：任务视图按钮不在任务栏上显示".into()
                },
                self.show_task_view_button,
                |this, cx| this.toggle_taskbar_task_view(cx),
            ))
            .child(
                v_flex()
                    .gap(px(1.0))
                    .pt(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .child("任务栏行为"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child("任务栏对齐方式、位置、闪烁与系统托盘"),
                    ),
            )
            .child(self.render_taskbar_position_row(cx))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-align",
                IC_DISPLAY,
                "任务栏对齐方式",
                "更改任务栏图标在屏幕上的对齐方式".into(),
                align_label.into(),
                |this, cx| this.toggle_taskbar_alignment(cx),
            ))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-size",
                IC_DISPLAY,
                "任务栏大小",
                "选择任务栏高度：默认 48px 或小 40px".into(),
                taskbar_size_label.into(),
                |this, cx| this.toggle_taskbar_size(cx),
            ))
            .child(self.render_toggle_row_enabled(
                cx,
                "settings-taskbar-autohide-toggle",
                IC_DISPLAY,
                "自动隐藏任务栏",
                if !auto_hide_available {
                    "此设置仅在任务栏位于底部时可用。".into()
                } else if auto_hide_on {
                    "已开启：任务栏自动隐藏，将鼠标移到屏幕底部边缘时显示".into()
                } else {
                    "已关闭：任务栏始终显示".into()
                },
                auto_hide_on,
                auto_hide_available,
                |this, cx| this.toggle_taskbar_auto_hide(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-taskbar-badges-toggle",
                IC_TASKVIEW,
                "在任务栏应用上显示徽章",
                if self.show_badges {
                    "已开启：应用推送通知时在任务栏按钮上显示通知徽章".into()
                } else {
                    "已关闭：任务栏按钮不显示通知徽章".into()
                },
                self.show_badges,
                |this, cx| this.toggle_taskbar_badges(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-taskbar-flashing-toggle",
                IC_TASKVIEW,
                "显示任务栏应用上的闪烁",
                if self.show_flashing {
                    "已开启：应用请求注意时高亮任务栏按钮和托盘图标".into()
                } else {
                    "已关闭：应用请求注意时任务栏按钮不闪烁".into()
                },
                self.show_flashing,
                |this, cx| this.toggle_taskbar_flashing(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-taskbar-all-monitors-toggle",
                IC_DISPLAY,
                "在所有显示器上显示任务栏",
                if self.show_on_all_monitors {
                    "已开启：每个显示器都显示任务栏".into()
                } else {
                    "已关闭：仅在主显示器上显示任务栏".into()
                },
                self.show_on_all_monitors,
                |this, cx| this.toggle_taskbar_all_monitors(cx),
            ))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-multi-display-apps",
                IC_DISPLAY,
                "在多个显示器上显示我的任务栏应用",
                multi_display_apps_desc.into(),
                multi_display_apps_label.into(),
                |this, cx| this.cycle_multi_monitor_taskbar_app_mode(cx),
            ))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-combine-primary",
                IC_DISPLAY,
                "合并任务栏按钮并隐藏标签",
                combine_primary_desc,
                combine_primary_label.into(),
                |this, cx| this.cycle_taskbar_combine_mode(true, cx),
            ))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-combine-secondary",
                IC_DISPLAY,
                "合并任务栏按钮并隐藏其他任务栏上的标签",
                combine_secondary_desc,
                combine_secondary_label.into(),
                |this, cx| this.cycle_taskbar_combine_mode(false, cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-taskbar-show-desktop-toggle",
                IC_DISPLAY,
                "单击任务栏右下角以显示桌面",
                if self.show_desktop_on_click {
                    "已开启：点击任务栏角落可最小化或还原所有窗口".into()
                } else {
                    "已关闭：点击任务栏角落不会显示桌面".into()
                },
                self.show_desktop_on_click,
                |this, cx| this.toggle_taskbar_show_desktop(cx),
            ))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-share-mode",
                IC_TASKVIEW,
                "从任务栏共享任何窗口",
                "选择哪些应用可显示任务栏共享按钮（所有应用/通信应用/聊天代理应用/无）；点击切换".into(),
                taskbar_share_mode_label(self.taskbar_share_mode).to_string(),
                |this, cx| this.cycle_taskbar_share_mode(cx),
            ))
            .child(self.render_pill_row(
                cx,
                "settings-taskbar-icon-size",
                IC_DISPLAY,
                "显示更小的应用图标",
                "选择任务栏按钮何时使用更小的应用图标；点击切换".into(),
                icon_size_label.into(),
                |this, cx| this.cycle_taskbar_icon_size(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-show-seconds-toggle",
                IC_TIME,
                "在系统时钟中显示秒",
                if self.show_seconds {
                    "系统时钟当前显示秒".into()
                } else {
                    "系统时钟当前仅显示时和分".into()
                },
                self.show_seconds,
                |this, cx| this.toggle_show_seconds(cx),
            ))
            .child(
                div()
                    .pt(px(8.0))
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text)
                    .child("相关设置"),
            )
            .child(self.render_rows_list(SettingsPage::Taskbar, cx))
            .into_any_element()
    }

    fn render_privacy_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.muted_color();
        v_flex()
            .id("settings-page-privacy")
            .w_full()
            .gap(px(12.0))
            .child(div().text_size(px(12.5)).text_color(muted).child(
                "管理 Windows 隐私常规选项；安全中心、防火墙与其他权限由 Windows 原版组件提供。",
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-privacy-ad-id-toggle",
                IC_PRIVACY,
                "允许应用使用广告 ID",
                if self.privacy_ad_id {
                    "已开启：应用可以使用此设备的广告 ID 提供个性化广告".into()
                } else {
                    "已关闭：应用无法使用此设备的广告 ID".into()
                },
                self.privacy_ad_id,
                |this, cx| this.toggle_privacy_ad_id(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-privacy-language-toggle",
                IC_PRIVACY,
                "允许网站访问语言列表",
                if self.privacy_language_access {
                    "已开启：网站可读取我的首选语言以显示本地化内容".into()
                } else {
                    "已关闭：网站无法通过 HTTP 请求读取语言列表".into()
                },
                self.privacy_language_access,
                |this, cx| this.toggle_privacy_language_access(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-privacy-track-progs-toggle",
                IC_PRIVACY,
                "允许 Windows 跟踪应用启动",
                if self.privacy_track_progs {
                    "已开启：Windows 会跟踪应用启动以改进“开始”和搜索结果".into()
                } else {
                    "已关闭：Windows 不跟踪应用启动".into()
                },
                self.privacy_track_progs,
                |this, cx| this.toggle_privacy_track_progs(cx),
            ))
            .child(self.render_rows_list(SettingsPage::Privacy, cx))
            .into_any_element()
    }

    fn render_gaming_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = self.muted_color();
        v_flex()
            .id("settings-page-gaming")
            .w_full()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .child("管理游戏模式和游戏控制器；Xbox Game Bar 由原 Windows 游戏服务提供。"),
            )
            .child(self.render_toggle_row(
                cx,
                "settings-game-mode-toggle",
                IC_GAMING,
                "游戏模式",
                if self.game_mode {
                    "已开启：优先为游戏分配 CPU 和 GPU 资源".into()
                } else {
                    "已关闭".into()
                },
                self.game_mode,
                |this, cx| this.toggle_game_mode(cx),
            ))
            .child(self.render_toggle_row(
                cx,
                "settings-game-capture-toggle",
                IC_GAMING,
                "录制游戏片段（游戏捕获）",
                if self.game_capture {
                    "已开启：允许通过 Xbox Game Bar 在后台录制游戏片段".into()
                } else {
                    "已关闭：不允许后台录制游戏片段".into()
                },
                self.game_capture,
                |this, cx| this.toggle_game_capture(cx),
            ))
            .child(self.render_rows_list(SettingsPage::Gaming, cx))
            .into_any_element()
    }

    fn render_accounts_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let initial = self
            .account_name
            .chars()
            .next()
            .map(|ch| ch.to_uppercase().collect::<String>())
            .unwrap_or_else(|| "U".into());
        v_flex()
            .id("settings-page-accounts")
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .p(px(CARD_P16))
                    .gap(px(16.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .size(px(72.0))
                            .rounded(px(36.0))
                            .bg(rgb(0x3d6fd8))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(28.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xffffff))
                            .child(initial),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(17.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(text)
                                    .child(self.account_name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(muted)
                                    .child(self.account_detail.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(muted)
                                    .child(format!("{} · {}", self.computer_name, self.model_name)),
                            ),
                    )
                    .child(
                        div()
                            .id("settings-account-manage")
                            .h(px(34.0))
                            .px(px(16.0))
                            .rounded(px(4.0))
                            .bg(self.selected_bg())
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .text_color(text)
                            .on_click(cx.listener(|_this, _: &ClickEvent, _window, _cx| {
                                Act::Cmd("netplwiz.exe").run();
                            }))
                            .child("管理我的账户"),
                    ),
            )
            .child(self.render_rows_list(SettingsPage::Accounts, cx))
            .into_any_element()
    }

    fn render_update_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        v_flex()
            .id("settings-page-update")
            .w_full()
            .gap(px(12.0))
            .child(
                h_flex()
                    .w_full()
                    .p(px(CARD_P16))
                    .gap(px(14.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded(px(10.0))
                            .bg(rgb(0x2e6b4f))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::default().data(IC_UPDATE.as_bytes()).with_size(px(22.0)).text_color(rgb(0xffffff))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).text_color(text).child("Windows 更新"))
                            .child(div().text_size(px(12.0)).text_color(muted).child(format!("{} · 内部版本 {}", self.windows.product_name, self.windows.version_line())))
                            .child(div().text_size(px(11.5)).text_color(muted).child("Windows 更新服务由系统自动运行；WinShell 接管桌面期间不阻止系统更新。")),
                    )
                    .child(div().text_size(px(12.0)).text_color(accent).child("系统管理")),
            )
            .child(self.render_rows_list(SettingsPage::Update, cx))
            .into_any_element()
    }

    fn render_storage_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let accent = self.accent_color();
        let total = self.hardware.storage_total();
        let free = self.hardware.storage_free();
        let used = total.saturating_sub(free);
        let summary = if total > 0 {
            format!(
                "磁盘总容量 {}，已使用 {}，可用 {}",
                format_capacity(total),
                format_capacity(used),
                format_capacity(free)
            )
        } else {
            "无法读取磁盘容量".to_string()
        };
        let mut page = v_flex()
            .id("settings-page-storage")
            .w_full()
            .gap(px(12.0))
            .child(div().text_size(px(12.5)).text_color(muted).child(summary));
        if self.hardware.drives.is_empty() {
            page = page.child(
                div()
                    .p(px(CARD_P16))
                    .rounded(px(8.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .text_size(px(12.5))
                    .text_color(text)
                    .child("未检测到可用的本地磁盘。"),
            );
        } else {
            let mut drives_card = v_flex()
                .w_full()
                .p(px(CARD_P16))
                .gap(px(14.0))
                .rounded(px(8.0))
                .bg(card)
                .border_1()
                .border_color(border)
                .child(self.card_title("本地磁盘"));
            for drive in &self.hardware.drives {
                let used = drive.total_bytes.saturating_sub(drive.free_bytes);
                let pct = if drive.total_bytes > 0 {
                    (used as f32 / drive.total_bytes as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let display = drive.display_name.trim();
                let letter_tag = format!("({}:)", drive.letter);
                let title = if display.is_empty() {
                    format!("{} {letter_tag}", drive.kind)
                } else if display.contains(&letter_tag) {
                    display.to_string()
                } else {
                    format!("{display} {letter_tag}")
                };
                let detail = format!(
                    "{} · 已使用 {} / {} · 可用 {}",
                    drive.kind,
                    format_capacity(used),
                    format_capacity(drive.total_bytes),
                    format_capacity(drive.free_bytes)
                );
                drives_card = drives_card.child(
                    h_flex()
                        .w_full()
                        .gap(px(14.0))
                        .items_center()
                        .child(
                            Icon::default()
                                .data(IC_STORAGE.as_bytes())
                                .with_size(px(22.0))
                                .text_color(icon_color_for(self.theme_light)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(5.0))
                                .child(div().text_size(px(13.0)).text_color(text).child(title))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(6.0))
                                        .rounded(px(3.0))
                                        .bg(if self.theme_light {
                                            rgb(0xdedede)
                                        } else {
                                            rgb(0x3d3d3d)
                                        })
                                        .child(
                                            div().h_full().w(px(620.0 * pct)).rounded(px(3.0)).bg(
                                                if pct >= 0.9 { rgb(0xd9534f) } else { accent },
                                            ),
                                        ),
                                )
                                .child(div().text_size(px(11.5)).text_color(muted).child(detail)),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(muted)
                                .child(format!("{:.0}% 已用", pct * 100.0)),
                        ),
                );
            }
            page = page.child(drives_card);
        }
        page.child(self.render_toggle_row(
            cx,
            "settings-storage-sense-toggle",
            IC_STORAGE,
            "存储感知",
            if self.storage_sense_enabled {
                "已开启：Windows 会在磁盘空间不足或按计划自动清理临时文件与回收站过期项目".into()
            } else {
                "已关闭：不会自动清理临时文件与回收站过期项目".into()
            },
            self.storage_sense_enabled,
            |this, cx| this.toggle_storage_sense(cx),
        ))
        .child(self.render_pill_row(
            cx,
            "settings-storage-cleanup-days",
            IC_STORAGE,
            "临时文件清理期限",
            "Windows 自动清理临时文件前保留的天数；点击切换（1/7/14/30/60/90 天）".into(),
            format!("{} 天", self.storage_cleanup_days),
            |this, cx| this.cycle_storage_cleanup_days(cx),
        ))
        .child(self.render_pill_row(
            cx,
            "settings-storage-recycle-days",
            IC_STORAGE,
            "回收站保留期限",
            "回收站中的项目自动清理前保留的天数；点击切换（1/7/14/30/60/90 天）".into(),
            format!("{} 天", self.storage_recycle_days),
            |this, cx| this.cycle_storage_recycle_days(cx),
        ))
        .child(self.render_rows_list(SettingsPage::Storage, cx))
        .into_any_element()
    }

    fn render_simple_rows_page(
        &mut self,
        page: SettingsPage,
        intro: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = self.muted_color();
        let mut container = v_flex()
            .id(format!("settings-page-{}", page.title()))
            .w_full()
            .gap(px(12.0));
        if !intro.is_empty() {
            container = container.child(div().text_size(px(12.5)).text_color(muted).child(intro));
        }
        container
            .child(self.render_rows_list(page, cx))
            .into_any_element()
    }

    fn format_local_now() -> String {
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        const WEEKDAYS: [&str; 7] = [
            "星期日",
            "星期一",
            "星期二",
            "星期三",
            "星期四",
            "星期五",
            "星期六",
        ];
        let weekday = WEEKDAYS.get(st.wDayOfWeek as usize).copied().unwrap_or("");
        format!(
            "{}/{}/{} {:02}:{:02}:{:02} {}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, weekday
        )
    }

    fn render_time_summary(&self) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let border = self.card_border();
        let tz = windows_timezone_summary();
        let now_text = self.clock_text.clone();
        h_flex()
            .w_full()
            .p(px(CARD_P16))
            .gap(px(14.0))
            .items_center()
            .rounded(px(8.0))
            .bg(card)
            .border_1()
            .border_color(border)
            .child(
                Icon::default()
                    .data(IC_TIME.as_bytes())
                    .with_size(px(22.0))
                    .text_color(icon_color_for(self.theme_light)),
            )
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .text_color(text)
                            .child("当前系统时间"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(muted)
                            .child(format!("{now_text} · {tz}")),
                    ),
            )
            .into_any_element()
    }

    fn render_page_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let header = self.render_header(cx);
        let body = match self.page {
            SettingsPage::Home => self.render_home(cx),
            SettingsPage::System => self.render_system_page(cx),
            SettingsPage::About => self.render_about_page(cx),
            SettingsPage::Storage => self.render_storage_page(cx),
            SettingsPage::Display => self.render_display_page(cx),
            SettingsPage::Sound => self.render_sound_page(cx),
            SettingsPage::Personalization => self.render_personalization_page(cx),
            SettingsPage::Network => self.render_network_page(cx),
            SettingsPage::Bluetooth => self.render_bluetooth_page(cx),
            SettingsPage::Taskbar => self.render_taskbar_page(cx),
            SettingsPage::OtherTrayIcons => self.render_other_tray_icons_page(cx),
            SettingsPage::Gaming => self.render_gaming_page(cx),
            SettingsPage::Accounts => self.render_accounts_page(cx),
            SettingsPage::Update => self.render_update_page(cx),
            SettingsPage::Apps => self.render_simple_rows_page(
                SettingsPage::Apps,
                "管理已安装的应用、可选功能、默认应用和启动项。",
                cx,
            ),
            SettingsPage::TimeLanguage => {
                let summary = if self.page == SettingsPage::TimeLanguage {
                    self.render_time_summary()
                } else {
                    div().into_any_element()
                };
                let rows = self.render_rows_list(SettingsPage::TimeLanguage, cx);
                let muted = self.muted_color();
                v_flex()
                    .id("settings-page-time")
                    .w_full()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(muted)
                            .child("管理日期和时间、区域格式、输入法和键盘布局。"),
                    )
                    .child(summary)
                    .child(rows)
                    .into_any_element()
            }
            SettingsPage::Accessibility => self.render_simple_rows_page(
                SettingsPage::Accessibility,
                "辅助功能工具由 Windows 原版程序和经典辅助功能中心提供。",
                cx,
            ),
            SettingsPage::Privacy => self.render_privacy_page(cx),
        };
        let container = v_flex()
            .id("settings-page-container")
            .w_full()
            .gap(px(12.0))
            .child(header);
        container.child(body).into_any_element()
    }

    fn render_search(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let text = self.text_color();
        let muted = self.muted_color();
        let card = self.card_bg();
        let card_hover = self.card_bg_hover();
        let border = self.card_border();
        let query = self.query.clone();
        let hits = search_hits(&query);
        let mut content = v_flex()
            .id("settings-search-results")
            .w_full()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(24.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text)
                    .child(format!("“{}”的搜索结果", query.trim())),
            );
        if hits.is_empty() {
            content = content.child(
                div()
                    .text_size(px(13.0))
                    .text_color(muted)
                    .child("没有找到匹配的设置。"),
            );
        }
        for (index, (title, subtitle, act)) in hits.into_iter().enumerate() {
            content = content.child(
                h_flex()
                    .id(format!("settings-search-hit-{index}"))
                    .w_full()
                    .px(px(14.0))
                    .min_h(px(56.0))
                    .gap(px(12.0))
                    .items_center()
                    .rounded(px(6.0))
                    .bg(card)
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(move |style| style.bg(card_hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        settings_log(&format!("search-hit title={title}"));
                        match act {
                            Act::Page(target) => this.go_page(target, window, cx),
                            other => other.run(),
                        }
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(2.0))
                            .child(div().text_size(px(13.0)).text_color(text).child(title))
                            .child(div().text_size(px(11.5)).text_color(muted).child(subtitle)),
                    )
                    .child(
                        Icon::default()
                            .data(IC_CHEVRON.as_bytes())
                            .with_size(px(13.0))
                            .text_color(muted),
                    ),
            );
        }
        content.into_any_element()
    }
}

fn taskbar_share_mode_label(mode: u32) -> &'static str {
    match mode {
        1 => "所有应用",
        2 => "通信应用",
        3 => "聊天代理应用",
        _ => "无",
    }
}

fn normalize_search(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn page_keywords(page: SettingsPage) -> &'static str {
    match page {
        SettingsPage::Home => "home 主页 首页",
        SettingsPage::System => "system 系统 设备",
        SettingsPage::Display => "display screen resolution 屏幕 显示 分辨率 缩放 亮度",
        SettingsPage::Sound => "sound audio volume speaker 声音 音量 声音输出 静音",
        SettingsPage::Taskbar => {
            "taskbar 任务栏 时钟 显示秒 对齐方式 左对齐 居中 搜索 任务视图 位置 底部 顶部 左侧 右侧 闪烁 显示桌面 任务栏大小 自动隐藏 隐藏任务栏 徽章 小图标 多显示器 所有显示器 多个显示器上的任务栏应用 多显示器应用 所有任务栏 主任务栏和窗口所在的任务栏 仅窗口所在的任务栏 合并 任务栏按钮 隐藏标签 标签 从不 已满时 主屏 其他任务栏 托盘 通知区域 图标 共享任何窗口 共享窗口 share"
        }
        SettingsPage::OtherTrayIcons => {
            "other tray icons 其他系统托盘图标 托盘图标 通知区域 后台应用 溢出区 隐藏图标"
        }
        SettingsPage::About => "about system info 系统信息 关于 设备信息",
        SettingsPage::Storage => {
            "storage disk drive space cleanup storage sense 存储 磁盘 空间 清理 临时文件 存储感知 自动清理"
        }
        SettingsPage::Bluetooth => "bluetooth device devices 蓝牙 设备 打印机",
        SettingsPage::Network => {
            "network internet wifi wlan ethernet 网络 网络和internet 无线 无线网 互联网 wi-fi"
        }
        SettingsPage::Personalization => {
            "personalization theme background color accent transparency 个性化 主题 背景 颜色 壁纸 强调色 透明效果 透明"
        }
        SettingsPage::Apps => "apps applications programs 应用 软件 安装 卸载 启动",
        SettingsPage::Accounts => "account accounts user profile 账户 账号 用户 你的信息",
        SettingsPage::TimeLanguage => "time language date region keyboard 时间 语言 日期 区域 键盘",
        SettingsPage::Gaming => "gaming game mode controller 游戏 游戏模式",
        SettingsPage::Accessibility => "accessibility ease 辅助 辅助功能",
        SettingsPage::Privacy => "privacy security defender firewall 隐私 安全 安全中心",
        SettingsPage::Update => "update windowsupdate 更新 系统更新",
    }
}

fn search_hits(query: &str) -> Vec<(&'static str, &'static str, Act)> {
    let needle = normalize_search(query);
    if needle.is_empty() {
        return Vec::new();
    }
    let matches = |haystack: &str| normalize_search(haystack).contains(&needle);
    let mut hits: Vec<(&'static str, &'static str, Act)> = Vec::new();
    let extra_pages = [
        SettingsPage::Display,
        SettingsPage::Sound,
        SettingsPage::Taskbar,
        SettingsPage::OtherTrayIcons,
        SettingsPage::About,
        SettingsPage::Storage,
    ];
    for page in NAV_PAGES.iter().chain(extra_pages.iter()) {
        if matches(page.title()) || matches(page_keywords(*page)) {
            hits.push((page.title(), "设置页面", Act::Page(*page)));
        }
    }
    for &page in NAV_PAGES.iter().chain(extra_pages.iter()) {
        for row in rows_for(page) {
            if matches(row.title) || matches(row.desc) {
                hits.push((row.title, page.title(), row.act));
            }
        }
    }
    let quick: &[(&str, &str, Act)] = &[
        (
            "Wi-Fi 开关",
            "网络和 Internet",
            Act::Page(SettingsPage::Network),
        ),
        (
            "蓝牙开关",
            "蓝牙和其他设备",
            Act::Page(SettingsPage::Bluetooth),
        ),
        (
            "深色模式",
            "个性化",
            Act::Page(SettingsPage::Personalization),
        ),
        (
            "浅色模式",
            "个性化",
            Act::Page(SettingsPage::Personalization),
        ),
        ("主音量", "系统 · 声音", Act::Page(SettingsPage::Sound)),
        ("亮度", "系统 · 屏幕", Act::Page(SettingsPage::Display)),
        (
            "系统时钟显示秒",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "任务栏对齐方式",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "任务栏位置",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "任务栏搜索",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "任务视图",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "任务栏闪烁",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "显示桌面",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::Taskbar),
        ),
        (
            "其他系统托盘图标",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::OtherTrayIcons),
        ),
        (
            "托盘图标",
            "个性化 · 任务栏",
            Act::Page(SettingsPage::OtherTrayIcons),
        ),
        ("游戏模式", "游戏", Act::Page(SettingsPage::Gaming)),
        (
            "设备信息",
            "系统 · 系统信息",
            Act::Page(SettingsPage::About),
        ),
    ];
    for (title, subtitle, act) in quick {
        if matches(title) {
            hits.push((title, subtitle, *act));
        }
    }
    hits.truncate(30);
    hits
}

impl Render for SettingsApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if !self.query.trim().is_empty() {
            self.render_search(cx)
        } else {
            self.render_page_body(cx)
        };
        let main = v_flex()
            .id("settings-main")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .px(px(CONTENT_PX))
            .pt(px(8.0))
            .pb(px(24.0))
            .overflow_y_scroll()
            .bg(self.root_bg())
            .child(body);
        let toast = self.status.clone();
        let toast_bg = self.card_bg();
        let toast_border = self.card_border();
        let toast_text = self.text_color();
        let mut root = v_flex()
            .id("settings-root")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(self.root_bg())
            .child(self.render_top_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(self.render_sidebar(cx))
                    .child(main),
            );
        if let Some(text) = toast {
            root = root.child(
                div()
                    .absolute()
                    .right(px(24.0))
                    .bottom(px(20.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(5.0))
                    .bg(toast_bg)
                    .border_1()
                    .border_color(toast_border)
                    .text_size(px(12.0))
                    .text_color(toast_text)
                    .child(text),
            );
        }
        root
    }
}

const CARD_P16: f32 = 16.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[::std::prelude::v1::test]
    fn page_ids_cover_native_settings_uris() {
        assert_eq!(SettingsPage::from_id("home"), SettingsPage::Home);
        assert_eq!(SettingsPage::from_id("system"), SettingsPage::System);
        assert_eq!(SettingsPage::from_id("bluetooth"), SettingsPage::Bluetooth);
        assert_eq!(
            SettingsPage::from_id("network-status"),
            SettingsPage::Network
        );
        assert_eq!(
            SettingsPage::from_id("themes"),
            SettingsPage::Personalization
        );
        assert_eq!(SettingsPage::from_id("appsfeatures"), SettingsPage::Apps);
        assert_eq!(SettingsPage::from_id("yourinfo"), SettingsPage::Accounts);
        assert_eq!(
            SettingsPage::from_id("dateandtime"),
            SettingsPage::TimeLanguage
        );
        assert_eq!(
            SettingsPage::from_id("easeofaccess"),
            SettingsPage::Accessibility
        );
        assert_eq!(SettingsPage::from_id("privacy"), SettingsPage::Privacy);
        assert_eq!(SettingsPage::from_id("windowsupdate"), SettingsPage::Update);
        assert_eq!(SettingsPage::from_id("display"), SettingsPage::Display);
        assert_eq!(SettingsPage::from_id("sound"), SettingsPage::Sound);
        assert_eq!(SettingsPage::from_id("taskbar"), SettingsPage::Taskbar);
        assert_eq!(SettingsPage::from_id("about"), SettingsPage::About);
        assert_eq!(SettingsPage::from_id("unknown-slug"), SettingsPage::Home);
    }

    #[::std::prelude::v1::test]
    fn breadcrumbs_follow_windows_settings_hierarchy() {
        assert_eq!(SettingsPage::Display.breadcrumb().len(), 2);
        assert_eq!(
            SettingsPage::Display.breadcrumb()[0].0,
            Some(SettingsPage::System)
        );
        assert_eq!(SettingsPage::Display.breadcrumb()[1].1, "屏幕");
        assert_eq!(
            SettingsPage::Taskbar.breadcrumb()[0].0,
            Some(SettingsPage::Personalization)
        );
        assert_eq!(SettingsPage::System.breadcrumb().len(), 1);
        assert_eq!(SettingsPage::Display.nav_parent(), SettingsPage::System);
        assert_eq!(
            SettingsPage::Taskbar.nav_parent(),
            SettingsPage::Personalization
        );
    }

    #[::std::prelude::v1::test]
    fn epoch_date_and_capacity_formatting() {
        assert_eq!(format_epoch_date(0), "未知");
        assert_eq!(format_epoch_date(1_700_000_000), "2023/11/14");
        assert_eq!(format_gib(8 * 1024 * 1024 * 1024), "8.0 GB");
    }

    #[::std::prelude::v1::test]
    fn search_normalizes_case_punctuation_and_aliases() {
        assert!(
            search_hits("wifi")
                .iter()
                .any(|(title, _, _)| *title == "Wi-Fi 开关")
        );
        assert!(
            search_hits("Wi-Fi")
                .iter()
                .any(|(title, _, _)| *title == "Wi-Fi 开关")
        );
        assert!(
            search_hits("音量")
                .iter()
                .any(|(title, _, _)| *title == "主音量")
        );
        assert!(
            search_hits("蓝牙")
                .iter()
                .any(|(title, _, _)| *title == "蓝牙和其他设备")
        );
        assert!(
            search_hits("display")
                .iter()
                .any(|(title, _, _)| *title == "屏幕")
        );
        assert!(
            search_hits("任务栏对齐")
                .iter()
                .any(|(title, _, _)| *title == "任务栏对齐方式")
        );
        assert!(
            search_hits("任务视图")
                .iter()
                .any(|(title, _, _)| *title == "任务视图")
        );
        assert!(
            search_hits("搜索")
                .iter()
                .any(|(title, _, _)| *title == "任务栏搜索")
        );
        assert!(
            search_hits("任务栏位置")
                .iter()
                .any(|(title, _, _)| *title == "任务栏位置")
        );
        assert!(
            search_hits("任务栏闪烁")
                .iter()
                .any(|(title, _, _)| *title == "任务栏闪烁")
        );
        assert!(
            search_hits("显示桌面")
                .iter()
                .any(|(title, _, _)| *title == "显示桌面")
        );
        assert!(
            search_hits("托盘图标")
                .iter()
                .any(|(title, _, _)| *title == "其他系统托盘图标")
        );
        assert!(
            search_hits("other tray")
                .iter()
                .any(|(title, _, _)| *title == "其他系统托盘图标")
        );
        assert_eq!(
            SettingsPage::from_id("othertrayicons"),
            SettingsPage::OtherTrayIcons
        );
        assert_eq!(
            SettingsPage::OtherTrayIcons.nav_parent(),
            SettingsPage::Personalization
        );
        assert_eq!(
            SettingsPage::OtherTrayIcons.breadcrumb()[1].0,
            Some(SettingsPage::Taskbar)
        );
        assert!(search_hits("zzzz-no-such-setting").is_empty());
        assert!(search_hits("   ").is_empty());
    }

    #[::std::prelude::v1::test]
    fn storage_page_and_new_formatters() {
        assert_eq!(SettingsPage::from_id("storagesense"), SettingsPage::Storage);
        assert_eq!(
            SettingsPage::Storage.breadcrumb()[0].0,
            Some(SettingsPage::System)
        );
        assert_eq!(format_link_speed(0), "未知速率");
        assert_eq!(format_link_speed(1_000_000_000), "1 Gbps");
        assert_eq!(format_link_speed(2_500_000_000), "2.5 Gbps");
        assert_eq!(format_link_speed(100_000_000), "100 Mbps");
        assert_eq!(format_tz_offset(-480), "UTC+08:00");
        assert_eq!(format_tz_offset(330), "UTC-05:30");
        assert_eq!(format_tz_offset(0), "UTC+00:00");
    }

    #[::std::prelude::v1::test]
    fn slider_and_scale_math_matches_layout() {
        let window_width = SETTINGS_WINDOW_W;
        let track_left = window_width - SLIDER_TRACK_RIGHT_INSET - SLIDER_TRACK_WIDTH;
        assert_eq!(
            SettingsApp::slider_percent_from_x(track_left, window_width),
            0
        );
        assert_eq!(
            SettingsApp::slider_percent_from_x(track_left + SLIDER_TRACK_WIDTH / 2.0, window_width),
            50
        );
        assert_eq!(
            SettingsApp::slider_percent_from_x(track_left + SLIDER_TRACK_WIDTH, window_width),
            100
        );
        assert_eq!(
            SettingsApp::slider_percent_from_x(track_left - 50.0, window_width),
            0
        );
        assert_eq!(SettingsApp::format_scale_percent(96), 100);
        assert_eq!(SettingsApp::format_scale_percent(120), 125);
        assert_eq!(SettingsApp::format_scale_percent(144), 150);
    }

    #[::std::prelude::v1::test]
    fn split_theme_modes_only_before_windows_11_build_22000() {
        assert!(SettingsApp::split_theme_modes_for_build("19045"));
        assert!(SettingsApp::split_theme_modes_for_build("20348"));
        assert!(!SettingsApp::split_theme_modes_for_build("22000"));
        assert!(!SettingsApp::split_theme_modes_for_build("26300"));
        assert!(!SettingsApp::split_theme_modes_for_build(""));
        assert!(!SettingsApp::split_theme_modes_for_build("unknown"));
    }
}
