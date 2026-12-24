//! Display brightness control for the primary monitor using the documented
//! high-level monitor configuration API (`GetPhysicalMonitorsFromHMONITOR`,
//! `GetMonitorBrightness`, `SetMonitorBrightness` in `dxva2.dll`).

#![cfg(windows)]

use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{HANDLE, POINT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrightnessState {
    pub percent: u8,
    pub min: u32,
    pub current: u32,
    pub max: u32,
}

fn open_primary_monitors() -> Result<Vec<PHYSICAL_MONITOR>, u32> {
    unsafe {
        let hmonitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if hmonitor.0.is_null() {
            return Err(1168);
        }
        let mut count = 0u32;
        GetNumberOfPhysicalMonitorsFromHMONITOR(hmonitor, &mut count)
            .map_err(|err| err.code().0 as u32)?;
        if count == 0 {
            return Err(1168);
        }
        let mut monitors = vec![
            PHYSICAL_MONITOR {
                hPhysicalMonitor: HANDLE(std::ptr::null_mut()),
                szPhysicalMonitorDescription: [0u16; 128],
            };
            count as usize
        ];
        GetPhysicalMonitorsFromHMONITOR(hmonitor, &mut monitors)
            .map_err(|err| err.code().0 as u32)?;
        Ok(monitors)
    }
}

fn state_of(handle: HANDLE) -> Option<BrightnessState> {
    unsafe {
        let mut min = 0u32;
        let mut current = 0u32;
        let mut max = 0u32;
        if GetMonitorBrightness(handle, &mut min, &mut current, &mut max) == 0 || max <= min {
            return None;
        }
        let percent = (((current.saturating_sub(min)) as f64 / (max - min) as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        Some(BrightnessState {
            percent,
            min,
            current,
            max,
        })
    }
}

/// Reads the primary monitor brightness, if the monitor exposes it.
pub fn default_brightness_state() -> Option<BrightnessState> {
    let monitors = open_primary_monitors().ok()?;
    let state = monitors
        .iter()
        .find_map(|monitor| state_of(monitor.hPhysicalMonitor));
    unsafe {
        let _ = DestroyPhysicalMonitors(&monitors);
    }
    state
}

/// Sets the primary monitor brightness to `percent` (0..=100), returning the
/// state read back from the monitor. Errors are Win32/HRESULT-derived codes;
/// `87` (ERROR_INVALID_PARAMETER) indicates the monitor lacks brightness control.
pub fn set_default_brightness_percent(percent: u8) -> Result<BrightnessState, u32> {
    let monitors = open_primary_monitors()?;
    let mut outcome: Result<BrightnessState, u32> = Err(87);
    for monitor in &monitors {
        let Some(before) = state_of(monitor.hPhysicalMonitor) else {
            continue;
        };
        let target = before.min
            + ((percent.min(100) as f64 / 100.0) * (before.max - before.min) as f64).round() as u32;
        let ok = unsafe { SetMonitorBrightness(monitor.hPhysicalMonitor, target) };
        if ok == 0 {
            outcome = Err(87);
            continue;
        }
        outcome = state_of(monitor.hPhysicalMonitor).map_or(
            Ok(BrightnessState {
                percent: percent.min(100),
                current: target,
                ..before
            }),
            Ok,
        );
        break;
    }
    unsafe {
        let _ = DestroyPhysicalMonitors(&monitors);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brightness_state_is_plausible() {
        let state = default_brightness_state();
        eprintln!("brightness state: {state:?}");
        if let Some(state) = state {
            assert!(state.percent <= 100);
            assert!(state.max > state.min);
        }
    }
}
