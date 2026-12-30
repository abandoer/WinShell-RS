//! Real Start-menu power actions (lock / sleep / shut down / restart).
//!
//! Uses documented Win32 APIs: `LockWorkStation`, `SetSuspendState` and
//! `ExitWindowsEx`. Shutdown and sleep require `SeShutdownPrivilege`; the
//! process enables it on its own token before calling (standard users have the
//! privilege available but disabled by default).
//!
//! Test/dry-run switches:
//! - `WIN_START_POWER_DRY_RUN=1` records the requested action without calling
//!   any power API.
//! - `WIN_START_POWER_LOG=<path>` appends one line per action attempt
//!   (`action=... dry_run=... ok=... error=...`).

use std::fs::OpenOptions;
use std::io::Write;

use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, EWX_SHUTDOWN, ExitWindowsEx, LockWorkStation,
    SHTDN_REASON_MAJOR_OPERATINGSYSTEM, SHUTDOWN_REASON,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    SignOut,
    Sleep,
    ShutDown,
    Restart,
}

impl PowerAction {
    #[allow(dead_code)]
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "锁定" => Some(Self::Lock),
            "注销" => Some(Self::SignOut),
            "睡眠" => Some(Self::Sleep),
            "关机" => Some(Self::ShutDown),
            "重启" => Some(Self::Restart),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Lock => "lock",
            Self::SignOut => "signout",
            Self::Sleep => "sleep",
            Self::ShutDown => "shutdown",
            Self::Restart => "restart",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lock => win_locale::tr("锁定"),
            Self::SignOut => win_locale::tr("注销"),
            Self::Sleep => win_locale::tr("睡眠"),
            Self::ShutDown => win_locale::tr("关机"),
            Self::Restart => win_locale::tr("重启"),
        }
    }

    /// Executes the action. Returns `Ok(())` once Windows accepted the request.
    pub fn execute(self) -> Result<(), String> {
        match self {
            Self::Lock => unsafe { LockWorkStation() }.map_err(|error| {
                win_locale::tr_format!("LockWorkStation 失败：{}", error.code().0)
            }),
            Self::SignOut => {
                enable_shutdown_privilege()?;
                shdn_flags(EWX_LOGOFF)
            }
            Self::Sleep => {
                enable_shutdown_privilege()?;
                let ok = unsafe { SetSuspendState(0, 0, 0) };
                if ok != 0 {
                    Ok(())
                } else {
                    let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
                    Err(win_locale::tr_format!(
                        "SetSuspendState 失败（Win32 错误 {code}）"
                    ))
                }
            }
            Self::ShutDown => {
                enable_shutdown_privilege()?;
                shdn_flags(EWX_POWEROFF | EWX_SHUTDOWN)
            }
            Self::Restart => {
                enable_shutdown_privilege()?;
                shdn_flags(EWX_REBOOT)
            }
        }
    }
}

fn shdn_flags(flags: windows::Win32::System::Shutdown::EXIT_WINDOWS_FLAGS) -> Result<(), String> {
    unsafe {
        ExitWindowsEx(
            flags,
            SHUTDOWN_REASON(SHTDN_REASON_MAJOR_OPERATINGSYSTEM.0 & 0xFFFF_0000),
        )
    }
    .map_err(|error| win_locale::tr_format!("ExitWindowsEx 失败：{}", error.code().0))
}

fn enable_shutdown_privilege() -> Result<(), String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .map_err(|error| win_locale::tr_format!("OpenProcessToken 失败：{}", error.code().0))?;
        let result = (|| -> Result<(), String> {
            let mut luid = LUID::default();
            LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid).map_err(
                |error| win_locale::tr_format!("LookupPrivilegeValueW 失败：{}", error.code().0),
            )?;
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None).map_err(
                |error| win_locale::tr_format!("AdjustTokenPrivileges 失败：{}", error.code().0),
            )?;
            let code = windows::Win32::Foundation::GetLastError().0;
            if code != 0 {
                return Err(win_locale::tr_format!(
                    "SE_SHUTDOWN_NAME 未授予（Win32 错误 {code}）"
                ));
            }
            Ok(())
        })();
        let _ = CloseHandle(token);
        result
    }
}

pub fn dry_run_enabled() -> bool {
    std::env::var("WIN_START_POWER_DRY_RUN")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

pub fn log_power_event(action: PowerAction, dry_run: bool, result: &Result<(), String>) {
    let Ok(path) = std::env::var("WIN_START_POWER_LOG") else {
        return;
    };
    if path.is_empty() {
        return;
    }
    if let Some(parent) = std::path::Path::new(&path).parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let line = match result {
        Ok(()) => format!("action={} dry_run={} ok=true", action.key(), dry_run),
        Err(error) => format!(
            "action={} dry_run={} ok=false error=\"{}\"",
            action.key(),
            dry_run,
            error.replace(['"', '\r', '\n'], " ")
        ),
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_map_to_actions() {
        assert_eq!(PowerAction::from_label("锁定"), Some(PowerAction::Lock));
        assert_eq!(PowerAction::from_label("注销"), Some(PowerAction::SignOut));
        assert_eq!(PowerAction::from_label("睡眠"), Some(PowerAction::Sleep));
        assert_eq!(PowerAction::from_label("关机"), Some(PowerAction::ShutDown));
        assert_eq!(PowerAction::from_label("重启"), Some(PowerAction::Restart));
        assert_eq!(PowerAction::from_label("账户设置"), None);
        assert_eq!(PowerAction::from_label("更改账户设置"), None);
        assert_eq!(PowerAction::Lock.key(), "lock");
        assert_eq!(PowerAction::SignOut.key(), "signout");
        assert_eq!(PowerAction::Restart.label(), "重启");
    }

    #[test]
    fn shutdown_reason_is_valid_major_code() {
        let reason = SHTDN_REASON_MAJOR_OPERATINGSYSTEM.0 & 0xFFFF_0000;
        assert_eq!(reason, 0x0002_0000);
    }
}
