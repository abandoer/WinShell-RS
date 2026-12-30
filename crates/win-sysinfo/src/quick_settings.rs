//! Quick Settings data layer (P4a): documented read-only system state and
//! settings-page action metadata for the taskbar flyout.
//!
//! Radio toggles (Wi-Fi/Bluetooth/airplane mode) are intentionally delegated
//! to the corresponding Windows Settings pages instead of flipping hardware
//! state from an unprivileged preview host; the flyout only reads connection
//! and power status through documented Win32 APIs.

#![cfg(windows)]

use windows::Win32::Networking::WinInet::{INTERNET_CONNECTION, InternetGetConnectedState};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// Read-only status shown in the Quick Settings flyout header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct QuickSettingsState {
    pub internet_connected: bool,
    pub on_ac_power: bool,
    /// `None` when the firmware/battery reports the unknown sentinel (255).
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
}

/// Reads connectivity and power state without changing any system setting.
pub fn read_quick_settings_state() -> QuickSettingsState {
    let mut flags = INTERNET_CONNECTION::default();
    let internet_connected = unsafe { InternetGetConnectedState(&mut flags, None) }.is_ok();
    let mut status = SYSTEM_POWER_STATUS::default();
    let power_ok = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    let on_ac_power = power_ok && status.ACLineStatus == 1;
    let battery_percent = if power_ok && status.BatteryLifePercent <= 100 {
        Some(status.BatteryLifePercent)
    } else {
        None
    };
    // BATTERY_FLAG_CHARGING = 0x08
    let battery_charging = power_ok && (status.BatteryFlag & 0x08) != 0;
    QuickSettingsState {
        internet_connected,
        on_ac_power,
        battery_percent,
        battery_charging,
    }
}

/// Quick-action tiles rendered in the flyout. Each action opens the official
/// Windows Settings page for that subsystem (or runs in dry-run mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickAction {
    Wifi,
    Bluetooth,
    Airplane,
    Sound,
    Display,
    Accessibility,
}

impl QuickAction {
    pub const ALL: [QuickAction; 6] = [
        QuickAction::Wifi,
        QuickAction::Bluetooth,
        QuickAction::Airplane,
        QuickAction::Sound,
        QuickAction::Display,
        QuickAction::Accessibility,
    ];

    pub fn id(self) -> &'static str {
        match self {
            QuickAction::Wifi => "wifi",
            QuickAction::Bluetooth => "bluetooth",
            QuickAction::Airplane => "airplane",
            QuickAction::Sound => "sound",
            QuickAction::Display => "display",
            QuickAction::Accessibility => "accessibility",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            QuickAction::Wifi => "WLAN",
            QuickAction::Bluetooth => win_locale::t("蓝牙", "Bluetooth"),
            QuickAction::Airplane => win_locale::t("飞行模式", "Airplane mode"),
            QuickAction::Sound => win_locale::t("音量", "Volume"),
            QuickAction::Display => win_locale::t("显示", "Display"),
            QuickAction::Accessibility => win_locale::t("辅助功能", "Accessibility"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            QuickAction::Wifi => win_locale::t("网络设置", "Network settings"),
            QuickAction::Bluetooth => win_locale::t("设备设置", "Device settings"),
            QuickAction::Airplane => win_locale::t("无线设置", "Wireless settings"),
            QuickAction::Sound => win_locale::t("声音设置", "Sound settings"),
            QuickAction::Display => win_locale::t("屏幕设置", "Display settings"),
            QuickAction::Accessibility => win_locale::t("无障碍设置", "Accessibility settings"),
        }
    }

    /// Official `ms-settings:` URI opened by `ShellExecuteExW`.
    pub fn settings_uri(self) -> &'static str {
        match self {
            QuickAction::Wifi => "ms-settings:network-wifi",
            QuickAction::Bluetooth => "ms-settings:bluetooth",
            QuickAction::Airplane => "ms-settings:network-airplanemode",
            QuickAction::Sound => "ms-settings:sound",
            QuickAction::Display => "ms-settings:display",
            QuickAction::Accessibility => "ms-settings:easeofaccess",
        }
    }
}

/// Compact Chinese summary of connectivity/power for the flyout footer.
pub fn state_summary(state: &QuickSettingsState) -> String {
    let mut parts = Vec::new();
    parts.push(if state.internet_connected {
        win_locale::t("网络已连接", "Network connected").to_string()
    } else {
        win_locale::t("网络未连接", "Network disconnected").to_string()
    });
    if let Some(percent) = state.battery_percent {
        if state.battery_charging {
            parts.push(win_locale::tr_format!("电池 {percent}% · 充电中"));
        } else {
            parts.push(win_locale::tr_format!("电池 {percent}%"));
        }
    } else if state.on_ac_power {
        parts.push(win_locale::t("交流电源", "AC power").to_string());
    } else {
        parts.push(win_locale::t("电源状态未知", "Power status unknown").to_string());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_actions_have_unique_labels_and_settings_uris() {
        let mut labels = std::collections::HashSet::new();
        let mut uris = std::collections::HashSet::new();
        for action in QuickAction::ALL {
            assert!(!action.label().is_empty());
            assert!(!action.description().is_empty());
            assert!(action.settings_uri().starts_with("ms-settings:"));
            assert!(
                labels.insert(action.label()),
                "duplicate label {}",
                action.label()
            );
            assert!(
                uris.insert(action.settings_uri()),
                "duplicate uri {}",
                action.settings_uri()
            );
        }
    }

    #[test]
    fn read_quick_settings_state_is_plausible() {
        let state = read_quick_settings_state();
        if let Some(percent) = state.battery_percent {
            assert!(percent <= 100);
        }
        let summary = state_summary(&state);
        assert!(summary.contains("网络"));
        assert!(summary.contains("电"));
    }

    #[test]
    fn state_summary_formats_battery_and_ac_power() {
        let battery = QuickSettingsState {
            internet_connected: true,
            on_ac_power: false,
            battery_percent: Some(86),
            battery_charging: true,
        };
        assert_eq!(state_summary(&battery), "网络已连接 · 电池 86% · 充电中");
        let ac = QuickSettingsState {
            internet_connected: false,
            on_ac_power: true,
            battery_percent: None,
            battery_charging: false,
        };
        assert_eq!(state_summary(&ac), "网络未连接 · 交流电源");
    }
}
