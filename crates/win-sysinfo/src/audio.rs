//! Default render endpoint volume / mute control.
//!
//! Uses the documented Core Audio endpoint interface (`IAudioEndpointVolume`)
//! on the default console render device. All calls are short COM operations;
//! callers that update a UI on rapid drags should throttle requests.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};

/// Snapshot of the default render endpoint's scalar volume and mute state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioState {
    /// Master volume percentage in `0..=100`.
    pub volume_percent: u8,
    pub muted: bool,
}

fn scalar_to_percent(scalar: f32) -> u8 {
    if !scalar.is_finite() {
        return 0;
    }
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

fn with_endpoint<T>(
    operation: impl FnOnce(&IAudioEndpointVolume) -> windows::core::Result<T>,
) -> Result<T, String> {
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let initialized = init.is_ok();
        let result = (|| -> windows::core::Result<T> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            operation(&endpoint)
        })();
        if initialized {
            CoUninitialize();
        }
        result.map_err(|err| format!("{err}"))
    }
}

fn snapshot(endpoint: &IAudioEndpointVolume) -> windows::core::Result<AudioState> {
    let scalar = unsafe { endpoint.GetMasterVolumeLevelScalar()? };
    let muted = unsafe { endpoint.GetMute()? }.as_bool();
    Ok(AudioState {
        volume_percent: scalar_to_percent(scalar),
        muted,
    })
}

/// Reads the current default render endpoint state. Returns `None` when there
/// is no active output device or the endpoint cannot be opened.
pub fn default_render_state() -> Option<AudioState> {
    with_endpoint(snapshot).ok()
}

/// Sets the default render endpoint's master volume to an integer percentage.
pub fn set_default_render_volume(percent: u8) -> Result<AudioState, String> {
    let clamped = percent.min(100);
    let scalar = clamped as f32 / 100.0;
    with_endpoint(|endpoint| unsafe {
        endpoint.SetMasterVolumeLevelScalar(scalar, std::ptr::null())?;
        snapshot(endpoint)
    })
}

/// Sets or clears mute on the default render endpoint.
pub fn set_default_render_muted(muted: bool) -> Result<AudioState, String> {
    with_endpoint(|endpoint| unsafe {
        endpoint.SetMute(muted, std::ptr::null())?;
        snapshot(endpoint)
    })
}

/// Flips the default render endpoint's mute state.
pub fn toggle_default_render_mute() -> Result<AudioState, String> {
    with_endpoint(|endpoint| unsafe {
        let current = snapshot(endpoint)?;
        endpoint.SetMute(!current.muted, std::ptr::null())?;
        snapshot(endpoint)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_to_percent_rounds_and_clamps() {
        assert_eq!(scalar_to_percent(0.0), 0);
        assert_eq!(scalar_to_percent(0.505), 51);
        assert_eq!(scalar_to_percent(1.2), 100);
        assert_eq!(scalar_to_percent(-0.5), 0);
        assert_eq!(scalar_to_percent(f32::NAN), 0);
    }
}
