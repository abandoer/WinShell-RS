//! Wi-Fi / Bluetooth radio state through the documented WinRT Radio API.
//! Enumeration works without elevation; toggling may be denied by the OS for
//! some radio kinds (callers surface the error and fall back to Settings).

#![cfg(windows)]

use windows::Devices::Radios::{Radio, RadioKind, RadioState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RadioKindId {
    Wifi,
    Bluetooth,
    MobileBroadband,
    Other,
}

impl RadioKindId {
    pub fn label(self) -> &'static str {
        match self {
            RadioKindId::Wifi => "Wi-Fi",
            RadioKindId::Bluetooth => win_locale::tr("蓝牙"),
            RadioKindId::MobileBroadband => win_locale::tr("移动宽带"),
            RadioKindId::Other => win_locale::tr("无线设备"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RadioInfo {
    pub name: String,
    pub kind: RadioKindId,
    pub on: bool,
    pub state_label: &'static str,
}

fn map_kind(kind: RadioKind) -> RadioKindId {
    if kind == RadioKind::WiFi {
        RadioKindId::Wifi
    } else if kind == RadioKind::Bluetooth {
        RadioKindId::Bluetooth
    } else if kind == RadioKind::MobileBroadband {
        RadioKindId::MobileBroadband
    } else {
        RadioKindId::Other
    }
}

fn map_state(state: RadioState) -> (bool, &'static str) {
    match state {
        RadioState::On => (true, win_locale::tr("已开启")),
        RadioState::Off => (false, win_locale::tr("已关闭")),
        RadioState::Disabled => (false, win_locale::tr("已禁用")),
        _ => (false, win_locale::tr("未知")),
    }
}

fn win_kind(kind: RadioKindId) -> RadioKind {
    match kind {
        RadioKindId::Wifi => RadioKind::WiFi,
        RadioKindId::Bluetooth => RadioKind::Bluetooth,
        RadioKindId::MobileBroadband => RadioKind::MobileBroadband,
        RadioKindId::Other => RadioKind::Other,
    }
}

pub fn radios() -> Result<Vec<RadioInfo>, String> {
    let operation = Radio::GetRadiosAsync().map_err(|err| err.to_string())?;
    let list = operation.join().map_err(|err| err.to_string())?;
    let size = list.Size().map_err(|err| err.to_string())?;
    let mut out = Vec::new();
    for index in 0..size {
        let radio = list.GetAt(index).map_err(|err| err.to_string())?;
        let name = radio
            .Name()
            .map(|value| value.to_string_lossy())
            .unwrap_or_else(|_| String::from(win_locale::tr("无线设备")));
        let kind = map_kind(radio.Kind().unwrap_or(RadioKind::Other));
        let (on, state_label) = map_state(radio.State().unwrap_or(RadioState::Unknown));
        out.push(RadioInfo {
            name,
            kind,
            on,
            state_label,
        });
    }
    Ok(out)
}

/// Enables or disables every radio of `kind`. Returns the resulting state.
pub fn set_radio_enabled(kind: RadioKindId, enabled: bool) -> Result<bool, String> {
    let operation = Radio::GetRadiosAsync().map_err(|err| err.to_string())?;
    let list = operation.join().map_err(|err| err.to_string())?;
    let size = list.Size().map_err(|err| err.to_string())?;
    let mut found = false;
    let target_kind = win_kind(kind);
    for index in 0..size {
        let radio = list.GetAt(index).map_err(|err| err.to_string())?;
        if radio.Kind().unwrap_or(RadioKind::Other) != target_kind {
            continue;
        }
        found = true;
        let target = if enabled {
            RadioState::On
        } else {
            RadioState::Off
        };
        let change = radio.SetStateAsync(target).map_err(|err| err.to_string())?;
        let access = change.join().map_err(|err| err.to_string())?;
        if access != windows::Devices::Radios::RadioAccessStatus::Allowed {
            return Err(win_locale::tr_format!(
                "系统拒绝切换无线设备状态：{access:?}"
            ));
        }
    }
    if !found {
        return Err(win_locale::tr("未找到对应无线设备").to_string());
    }
    Ok(enabled)
}
