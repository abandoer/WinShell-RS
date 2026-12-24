//! Declarative plan for shell integration (P4b/P4c).
//!
//! The plan is pure data: it never touches the registry. Both dry-run output
//! and the drill/production engine consume exactly the same list, so what a
//! user previews is what would be written.

use std::path::{Path, PathBuf};

use crate::registry::{Hive, RegValueData};

/// Per-user folder verb key name under `Directory\shell` / `Folder\shell`.
pub const FOLDER_VERB_KEY: &str = "OpenInWinShell";
/// Menu label shown for the folder verb.
pub const FOLDER_VERB_LABEL: &str = "在 WinShell 中打开";
pub const OPENER_WIN_FILES: &str = "win-files.exe";
pub const OPENER_HOST: &str = "win-shell-host.exe";
pub const OPENER_LAUNCHER: &str = "win-shell-launcher.exe";

/// Options controlling executable paths embedded in the plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanOptions {
    pub exe_dir: PathBuf,
}

impl PlanOptions {
    pub fn new(exe_dir: impl Into<PathBuf>) -> Self {
        Self {
            exe_dir: exe_dir.into(),
        }
    }
}

/// Which integration areas are included in a selective plan.
///
/// The shell takeover (per-user Shell policy + explorer IFEO) and the folder
/// default-verb takeover can be installed independently by the guided
/// installer, while the legacy `win-shell-install` CLI still applies both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanFeatures {
    pub shell: bool,
    pub file_manager: bool,
    /// Whether shell takeover also writes `HKLM\...\IFEO\explorer.exe\Debugger`.
    /// Set false on machines where security HIPS (e.g. Huorong) blocks IFEO
    /// writes: the HKCU `Shell` logon policy still applies and the installer
    /// launches/stops host+explorer directly without the IFEO hook.
    pub explorer_ifeo: bool,
}

impl PlanFeatures {
    pub const fn all() -> Self {
        Self {
            shell: true,
            file_manager: true,
            explorer_ifeo: true,
        }
    }

    pub const fn shell_only() -> Self {
        Self {
            shell: true,
            file_manager: false,
            explorer_ifeo: true,
        }
    }

    pub const fn shell_policy_only() -> Self {
        Self {
            shell: true,
            file_manager: false,
            explorer_ifeo: false,
        }
    }

    pub const fn file_manager_only() -> Self {
        Self {
            shell: false,
            file_manager: true,
            explorer_ifeo: true,
        }
    }
}

/// One registry value to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedValue {
    pub hive: Hive,
    pub subkey: String,
    pub name: String,
    pub data: RegValueData,
    pub description: String,
}

impl PlannedValue {
    /// `HKCU\Software\... -> (默认)` style location for log output.
    pub fn location(&self) -> String {
        let name = if self.name.is_empty() {
            "(默认)".to_string()
        } else {
            self.name.clone()
        };
        format!(r"{}\{}\{}", self.hive.label(), self.subkey, name)
    }
}

/// Quotes an executable path for a command line (always wraps in quotes).
pub fn quote_exe(path: &Path) -> String {
    let text = path.display().to_string();
    let trimmed = text.trim_matches('"');
    format!("\"{trimmed}\"")
}

/// Human-readable value rendering used by dry-run and status output.
pub fn format_value(value: &RegValueData) -> String {
    value.display()
}

/// Builds the complete planned value list.
///
/// Targets:
/// 1. `HKCU\Software\Classes\Directory\shell` + `Folder\shell`: default verb
///    switched to `OpenInWinShell` with label and `command` launching
///    `win-files.exe --path "%1"`.
/// 2. `HKCU\Software\Classes\Directory\Background\shell\OpenInWinShell`:
///    right-click in a folder background launches `win-files.exe --path "%V"`.
/// 3. `HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\System\Shell`:
///    per-user shell host executable.
/// 4. `HKLM\...\Image File Execution Options\explorer.exe\Debugger`:
///    `win-shell-launcher.exe` dispatches folder opens to `win-files.exe` and
///    no-argument/shell invocations to `win-shell-host.exe`.
pub fn build_plan(options: &PlanOptions) -> Vec<PlannedValue> {
    build_plan_for(options, PlanFeatures::all())
}

/// Builds a selective plan containing only the requested takeover areas.
pub fn build_plan_for(options: &PlanOptions, features: PlanFeatures) -> Vec<PlannedValue> {
    let files = quote_exe(&options.exe_dir.join(OPENER_WIN_FILES));
    let host = quote_exe(&options.exe_dir.join(OPENER_HOST));
    let launcher = quote_exe(&options.exe_dir.join(OPENER_LAUNCHER));
    let mut plan = Vec::new();

    if features.file_manager {
        for class in ["Directory", "Folder"] {
            let shell_key = format!(r"Software\Classes\{class}\shell");
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: shell_key.clone(),
                name: String::new(),
                data: RegValueData::Sz(FOLDER_VERB_KEY.to_string()),
                description: format!("{class} 文件夹默认打开动词切换为 {FOLDER_VERB_KEY}"),
            });
            let verb_key = format!(r"{shell_key}\{FOLDER_VERB_KEY}");
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: verb_key.clone(),
                name: String::new(),
                data: RegValueData::Sz(FOLDER_VERB_LABEL.to_string()),
                description: format!("{class} 右键菜单显示“{FOLDER_VERB_LABEL}”"),
            });
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: format!(r"{verb_key}\command"),
                name: String::new(),
                data: RegValueData::Sz(format!("{files} --path \"%1\"")),
                description: format!("{class} 文件夹打开路由到 win-files --path"),
            });
        }

        let background_verb =
            format!(r"Software\Classes\Directory\Background\shell\{FOLDER_VERB_KEY}");
        plan.push(PlannedValue {
            hive: Hive::Hkcu,
            subkey: background_verb.clone(),
            name: String::new(),
            data: RegValueData::Sz(FOLDER_VERB_LABEL.to_string()),
            description: "文件夹空白处右键菜单显示“在 WinShell 中打开”".to_string(),
        });
        plan.push(PlannedValue {
            hive: Hive::Hkcu,
            subkey: format!(r"{background_verb}\command"),
            name: String::new(),
            data: RegValueData::Sz(format!("{files} --path \"%V\"")),
            description: "文件夹空白处右键打开路由到 win-files --path".to_string(),
        });
    }

    if features.shell {
        plan.push(PlannedValue {
            hive: Hive::Hkcu,
            subkey: r"Software\Microsoft\Windows\CurrentVersion\Policies\System".to_string(),
            name: "Shell".to_string(),
            data: RegValueData::Sz(host),
            description: "当前用户登录 Shell 切换为 win-shell-host.exe".to_string(),
        });

        if features.explorer_ifeo {
            plan.push(PlannedValue {
                hive: Hive::Hklm,
                subkey: r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe"
                    .to_string(),
                name: "Debugger".to_string(),
                data: RegValueData::Sz(launcher),
                description:
                    "explorer.exe 的 IFEO 调试器切换为 win-shell-launcher.exe（按参数分流）"
                        .to_string(),
            });
        }
    }

    plan
}

/// Returns whether `(hive, subkey, name)` is one of the fixed shell
/// integration targets in the plan (values/paths depend on `exe_dir`, the
/// target list itself does not).
pub fn is_planned_target(hive: Hive, subkey: &str, name: &str) -> bool {
    let baseline = build_plan(&PlanOptions::new(PathBuf::new()));
    baseline
        .iter()
        .any(|entry| entry.hive == hive && entry.subkey == subkey && entry.name == name)
}

/// Checks that all executables needed by a selective plan exist in `options.exe_dir`.
pub fn plan_warnings_for(options: &PlanOptions, features: PlanFeatures) -> Vec<String> {
    let mut names: Vec<&'static str> = Vec::new();
    if features.file_manager {
        names.push(OPENER_WIN_FILES);
    }
    if features.shell {
        // The launcher routes folder opens to win-files and shell starts to
        // win-shell-host, and the host in turn starts win-start. Without the
        // explorer IFEO entry the launcher is not required for shell startup.
        let candidates: &[&str] = if features.explorer_ifeo {
            &[
                OPENER_WIN_FILES,
                OPENER_HOST,
                OPENER_LAUNCHER,
                "win-start.exe",
            ]
        } else {
            &[OPENER_WIN_FILES, OPENER_HOST, "win-start.exe"]
        };
        for &name in candidates {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut warnings = Vec::new();
    for name in names {
        let path = options.exe_dir.join(name);
        if !path.is_file() {
            warnings.push(format!("缺少目标可执行文件：{}", path.display()));
        }
    }
    warnings
}

/// Checks that all referenced executables exist in `options.exe_dir`.
pub fn plan_warnings(options: &PlanOptions) -> Vec<String> {
    plan_warnings_for(options, PlanFeatures::all())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_covers_folder_routing_shell_and_ifeo() {
        let options = PlanOptions::new(r"C:\Program Files\Win Shell");
        let plan = build_plan(&options);
        let find = |hive: Hive, subkey: &str, name: &str| {
            plan.iter()
                .find(|entry| entry.hive == hive && entry.subkey == subkey && entry.name == name)
                .unwrap_or_else(|| panic!("missing {hive:?}\\{subkey}\\{name}"))
        };

        let dir_command = find(
            Hive::Hkcu,
            r"Software\Classes\Directory\shell\OpenInWinShell\command",
            "",
        );
        assert_eq!(
            dir_command.data,
            RegValueData::Sz(
                r#""C:\Program Files\Win Shell\win-files.exe" --path "%1""#.to_string()
            )
        );
        let folder_command = find(
            Hive::Hkcu,
            r"Software\Classes\Folder\shell\OpenInWinShell\command",
            "",
        );
        assert_eq!(folder_command.data, dir_command.data);
        let background = find(
            Hive::Hkcu,
            r"Software\Classes\Directory\Background\shell\OpenInWinShell\command",
            "",
        );
        assert!(background.data.display().contains(r#"--path "%V""#));

        let shell = find(
            Hive::Hkcu,
            r"Software\Microsoft\Windows\CurrentVersion\Policies\System",
            "Shell",
        );
        assert_eq!(
            shell.data,
            RegValueData::Sz(r#""C:\Program Files\Win Shell\win-shell-host.exe""#.to_string())
        );
        let ifeo = find(
            Hive::Hklm,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
            "Debugger",
        );
        assert_eq!(
            ifeo.data,
            RegValueData::Sz(r#""C:\Program Files\Win Shell\win-shell-launcher.exe""#.to_string())
        );
        // All locations in the plan are unique (backup/restore assume that).
        let mut locations: Vec<String> = plan.iter().map(PlannedValue::location).collect();
        locations.sort();
        let count = locations.len();
        locations.dedup();
        assert_eq!(locations.len(), count, "duplicate plan locations");
    }

    #[test]
    fn selective_plans_contain_only_requested_features() {
        let options = PlanOptions::new(r"C:\WinShell");
        let shell = build_plan_for(&options, PlanFeatures::shell_only());
        assert_eq!(shell.len(), 2);
        assert!(shell.iter().any(|entry| entry.name == "Shell"));
        assert!(shell.iter().all(|entry| !entry.name.is_empty()));

        let policy_shell = build_plan_for(&options, PlanFeatures::shell_policy_only());
        assert_eq!(policy_shell.len(), 1);
        assert!(policy_shell.iter().all(|entry| entry.hive == Hive::Hkcu));
        assert_eq!(policy_shell[0].name, "Shell");

        let files = build_plan_for(&options, PlanFeatures::file_manager_only());
        assert_eq!(files.len(), 8);
        assert!(files.iter().all(|entry| entry.hive == Hive::Hkcu));
        assert!(!files.iter().any(|entry| entry.name == "Shell"));
        for entry in &files {
            assert!(is_planned_target(entry.hive, &entry.subkey, &entry.name));
        }
        assert_eq!(
            build_plan_for(&options, PlanFeatures::all()).len(),
            build_plan(&options).len()
        );
    }

    #[test]
    fn warnings_flag_missing_executables() {
        let options = PlanOptions::new(r"C:\definitely-missing-win-shell-rs-dir");
        let warnings = plan_warnings(&options);
        assert_eq!(warnings.len(), 4);
        assert!(warnings[0].contains("win-files.exe"));
        assert!(warnings.iter().any(|line| line.contains("win-start.exe")));
        // File-manager-only takeover must not demand shell host/launcher files.
        let files_only = plan_warnings_for(&options, PlanFeatures::file_manager_only());
        assert_eq!(files_only.len(), 1);
        assert!(files_only[0].contains("win-files.exe"));
    }
}
