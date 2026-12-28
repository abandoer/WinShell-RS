//! Routes `ms-settings:` activation to the in-box WinShell Settings window.
//!
//! Windows 11 Pro does not provide the Shell Launcher v2 UWP activation host
//! (`CustomShellHost.exe` provisioning is only available on Enterprise/Edu/IoT).
//! In a WinShell takeover session, calling `ShellExecuteExW("ms-settings:")`
//! therefore blocks for ~45 seconds and then times out without ever creating a
//! window. Every shell entry point (Start menu, Win+X, taskbar context menu,
//! quick settings, desktop context menu) used to funnel through that call,
//! which made the shell look hung and (together with the synchronous low-level
//! keyboard hook) dropped keyboard input.
//!
//! The launcher below maps the supported `ms-settings:` pages to
//! `win-shell.exe host --settings <page>` and spawns that window directly.
//! The spawn itself is non-blocking; callers never wait for the child. When the
//! shell host cannot be located (for example WinShell components were used as a
//! portable app beside native Explorer) the original URI is handed to a
//! detached worker thread so the UI thread still never blocks.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Maps an `ms-settings:` URI to a WinShell Settings page id.
pub fn settings_page_for_uri(uri: &str) -> &'static str {
    let normalized = uri.trim().to_ascii_lowercase();
    let tail = normalized
        .strip_prefix("ms-settings:")
        .unwrap_or(normalized.as_str());
    let page = tail.split(['?', '#']).next().unwrap_or_default();
    match page {
        "" => "home",
        "yourinfo" | "account" | "accounts" | "signinoptions" | "emailandaccounts" => "account",
        "apps" | "appsfeatures" | "defaultapps" | "startupapps" | "optionalfeatures"
        | "installedapps" => "apps",
        "about" | "systemabout" => "about",
        "display" | "display-advanced" | "advanceddisplay" => "display",
        "sound" | "sound-devices" => "sound",
        "taskbar" | "taskbar-other" => "taskbar",
        "personalization" | "themes" | "colors" | "background" | "lockscreen" => "personalization",
        "bluetooth" | "devices" | "printers" | "printers-scanners" => "bluetooth",
        "network"
        | "network-status"
        | "network-wifi"
        | "wifi"
        | "network-airplanemode"
        | "network-ethernet"
        | "network-vpn"
        | "vpn"
        | "proxy" => "network",
        "easeofaccess" | "accessibility" | "easeofaccess-display" => "accessibility",
        "windowsupdate" | "update" => "update",
        "system" => "system",
        "timelanguage" | "time-language" | "dateandtime" | "time" | "language" | "region"
        | "keyboard" | "speech" => "timelanguage",
        "gaming" | "gamebar" | "gamebar-gamefeeling" => "gaming",
        "privacy"
        | "privacy-general"
        | "security"
        | "windowsdefender"
        | "windowsdefender-firewall" => "privacy",
        other => {
            if other.starts_with("display") {
                "display"
            } else if other.starts_with("network") {
                "network"
            } else if other.starts_with("personalization") {
                "personalization"
            } else if other.starts_with("bluetooth") {
                "bluetooth"
            } else if other.starts_with("apps") {
                "apps"
            } else if other.starts_with("easeofaccess") {
                "accessibility"
            } else if other.starts_with("privacy") || other.starts_with("windowsdefender") {
                "privacy"
            } else if other.starts_with("gaming") || other.starts_with("gamebar") {
                "gaming"
            } else if other.starts_with("time") || other.starts_with("dateandtime") {
                "timelanguage"
            } else {
                "home"
            }
        }
    }
}

fn host_exe_path() -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os("WIN_SHELL_SETTINGS_EXE") {
        let path = PathBuf::from(override_path);
        if path.is_file() {
            return Some(path);
        }
    }
    let current = std::env::current_exe().ok()?;
    let name = current
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name == crate::WIN_SHELL_EXE || name == "win-shell-host.exe" {
        return Some(current);
    }
    let dir = current.parent()?;
    let multi = dir.join(crate::WIN_SHELL_EXE);
    if multi.is_file() {
        return Some(multi);
    }
    let legacy = dir.join("win-shell-host.exe");
    legacy.is_file().then_some(legacy)
}

/// Spawns the WinShell Settings window on `page` without waiting for it.
pub fn spawn_settings_app(page: &str) -> Result<(), u32> {
    let page = page.trim();
    let page = if page.is_empty() { "home" } else { page };
    let host = host_exe_path().ok_or(2u32)?;
    let mut command = Command::new(&host);
    let is_multi = host
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(crate::WIN_SHELL_EXE));
    if is_multi {
        command.arg("host");
    }
    command
        .arg("--settings")
        .arg(page)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|err| err.raw_os_error().unwrap_or(1) as u32)
}

/// Opens an `ms-settings:` URI without blocking the caller.
///
/// Preferred path: spawn `win-shell.exe host --settings <page>`.
/// Fallback (host not installed beside the caller): dispatch the original URI
/// on a detached thread so a 45 s UWP timeout can never freeze the UI or the
/// GPUI background executor.
pub fn open_settings_uri(uri: &str) -> Result<(), u32> {
    let page = settings_page_for_uri(uri);
    if let Ok(()) = spawn_settings_app(page) {
        return Ok(());
    }
    let uri_owned = uri.to_string();
    std::thread::spawn(move || {
        let _ = crate::open_path(std::path::Path::new(&uri_owned));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_known_settings_uris() {
        assert_eq!(settings_page_for_uri("ms-settings:"), "home");
        assert_eq!(settings_page_for_uri("ms-settings:yourinfo"), "account");
        assert_eq!(settings_page_for_uri("ms-settings:appsfeatures"), "apps");
        assert_eq!(settings_page_for_uri("ms-settings:about"), "about");
        assert_eq!(settings_page_for_uri("ms-settings:taskbar"), "taskbar");
        assert_eq!(settings_page_for_uri("ms-settings:display"), "display");
        assert_eq!(
            settings_page_for_uri("ms-settings:personalization"),
            "personalization"
        );
        assert_eq!(settings_page_for_uri("ms-settings:network-wifi"), "network");
        assert_eq!(settings_page_for_uri("ms-settings:bluetooth"), "bluetooth");
        assert_eq!(settings_page_for_uri("ms-settings:sound"), "sound");
        assert_eq!(
            settings_page_for_uri("ms-settings:easeofaccess"),
            "accessibility"
        );
        assert_eq!(settings_page_for_uri("ms-settings:system"), "system");
        assert_eq!(
            settings_page_for_uri("ms-settings:timelanguage"),
            "timelanguage"
        );
        assert_eq!(
            settings_page_for_uri("ms-settings:dateandtime"),
            "timelanguage"
        );
        assert_eq!(settings_page_for_uri("ms-settings:gaming"), "gaming");
        assert_eq!(settings_page_for_uri("ms-settings:privacy"), "privacy");
        assert_eq!(
            settings_page_for_uri("ms-settings:windowsdefender"),
            "privacy"
        );
        assert_eq!(settings_page_for_uri("ms-settings:devices"), "bluetooth");
        assert_eq!(settings_page_for_uri("ms-settings:unknown-page"), "home");
    }
}
