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
pub const OPENER_WIN_SHELL: &str = "win-shell.exe";
pub const OPENER_WIN_FILES: &str = OPENER_WIN_SHELL;
pub const OPENER_HOST: &str = OPENER_WIN_SHELL;
pub const OPENER_LAUNCHER: &str = "win-shell-launcher.exe";
/// Per-user `App Paths` key that redirects ShellExecute-based `explorer.exe`
/// invocations (`Run` dialog, "Show in folder", "Open file location") to the
/// launcher for the current user only.
pub const EXPLORER_APP_PATH_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\App Paths\explorer.exe";
/// Per-user `shell\open\command` overrides for the two visible shell namespace
/// desktops. ShellExecute on `::{CLSID}` / `shell:MyComputerFolder` /
/// `shell:RecycleBinFolder` otherwise activates `explorer.exe` directly through
/// DCOM (bypassing App Paths); the per-user command routes those to WinShell.
pub const THIS_PC_CLSID_OPEN_COMMAND_SUBKEY: &str =
    r"Software\Classes\CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell\open\command";
pub const RECYCLE_BIN_CLSID_OPEN_COMMAND_SUBKEY: &str =
    r"Software\Classes\CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell\open\command";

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
/// The shell takeover (per-user Shell policy + per-user explorer routing) and
/// the folder default-verb takeover can be installed independently by the
/// guided installer, while the legacy `win-shell-install` CLI still applies
/// both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanFeatures {
    pub shell: bool,
    pub file_manager: bool,
    /// Whether shell takeover also redirects `explorer.exe` command lines to
    /// `win-shell-launcher.exe` via the per-user
    /// `HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\explorer.exe`
    /// key. Set false to skip that entry (for example when security software
    /// blocks the write): the HKCU `Shell` logon policy still applies.
    pub explorer_routing: bool,
}

impl PlanFeatures {
    pub const fn all() -> Self {
        Self {
            shell: true,
            file_manager: true,
            explorer_routing: true,
        }
    }

    pub const fn shell_only() -> Self {
        Self {
            shell: true,
            file_manager: false,
            explorer_routing: true,
        }
    }

    pub const fn shell_policy_only() -> Self {
        Self {
            shell: true,
            file_manager: false,
            explorer_routing: false,
        }
    }

    pub const fn file_manager_only() -> Self {
        Self {
            shell: false,
            file_manager: true,
            explorer_routing: true,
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
            win_locale::tr("(默认)").to_string()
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
///    `win-shell.exe files --path "%1"`.
/// 2. `HKCU\Software\Classes\Directory\Background\shell\OpenInWinShell`:
///    right-click in a folder background launches `win-shell.exe files --path "%V"`.
/// 3. `HKCU\Software\Microsoft\Windows\CurrentVersion\Policies\System\Shell`:
///    per-user shell host executable (`win-shell.exe`, default host mode).
///    `Winlogon\Shell` is deliberately not written: it is machine-wide and
///    points into one user's profile, so other Windows accounts could not
///    start their shell (0.3.3 wrote it; 0.3.4 dropped it, while backups made
///    by 0.3.3 stay restorable through [`is_planned_target`]).
/// 4. `HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\explorer.exe`:
///    default value points to `win-shell-launcher.exe`, which dispatches
///    ShellExecute-based `explorer.exe` invocations (folder opens to
///    `win-shell.exe files`, bare/shell invocations to `win-shell.exe host`).
///    A per-user key is used instead of the machine-wide HKLM
///    `IFEO\explorer.exe\Debugger` hook that 0.3.4 and earlier wrote, so other
///    Windows accounts keep their native `explorer.exe` untouched (legacy
///    backups carrying the IFEO entry stay restorable through
///    [`is_planned_target`]).
/// 5. `HKCU\Software\Classes\CLSID\{20D04FE0-...}\shell\open\command` and
///    `{645FF040-...}\shell\open\command` (This PC / Recycle Bin): route
///    ShellExecute namespace activations to `win-shell.exe files --this-pc` /
///    `--recycle-bin` instead of letting DCOM launch native `explorer.exe`
///    directly.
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
                description: win_locale::tr_format!(
                    "{class} 文件夹默认打开动词切换为 {FOLDER_VERB_KEY}"
                ),
            });
            let verb_key = format!(r"{shell_key}\{FOLDER_VERB_KEY}");
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: verb_key.clone(),
                name: String::new(),
                data: RegValueData::Sz(win_locale::tr(FOLDER_VERB_LABEL).to_string()),
                description: win_locale::tr_format!("{class} 右键菜单显示“{FOLDER_VERB_LABEL}”"),
            });
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: format!(r"{verb_key}\command"),
                name: String::new(),
                data: RegValueData::Sz(format!("{files} files --path \"%1\"")),
                description: win_locale::tr_format!(
                    "{class} 文件夹打开路由到 win-shell files --path"
                ),
            });
        }

        let background_verb =
            format!(r"Software\Classes\Directory\Background\shell\{FOLDER_VERB_KEY}");
        plan.push(PlannedValue {
            hive: Hive::Hkcu,
            subkey: background_verb.clone(),
            name: String::new(),
            data: RegValueData::Sz(win_locale::tr(FOLDER_VERB_LABEL).to_string()),
            description: win_locale::tr("文件夹空白处右键菜单显示“在 WinShell 中打开”").to_string(),
        });
        plan.push(PlannedValue {
            hive: Hive::Hkcu,
            subkey: format!(r"{background_verb}\command"),
            name: String::new(),
            data: RegValueData::Sz(format!("{files} files --path \"%V\"")),
            description: win_locale::tr("文件夹空白处右键打开路由到 win-shell files --path")
                .to_string(),
        });
    }

    if features.shell {
        // Only the per-user policy is written; `Winlogon\Shell` stays on the
        // original `explorer.exe` so other Windows accounts keep a working shell.
        plan.push(PlannedValue {
            hive: Hive::Hkcu,
            subkey: r"Software\Microsoft\Windows\CurrentVersion\Policies\System".to_string(),
            name: "Shell".to_string(),
            data: RegValueData::Sz(host.clone()),
            description: win_locale::tr(
                "当前用户登录 Shell 切换为 win-shell.exe（默认 host 模式）",
            )
            .to_string(),
        });

        if features.explorer_routing {
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: EXPLORER_APP_PATH_SUBKEY.to_string(),
                name: String::new(),
                data: RegValueData::Sz(launcher.clone()),
                description:
                    win_locale::tr("当前用户的 explorer.exe 命令行（ShellExecute/运行）重定向到 win-shell-launcher.exe")
                        .to_string(),
            });
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: THIS_PC_CLSID_OPEN_COMMAND_SUBKEY.to_string(),
                name: String::new(),
                data: RegValueData::Sz(format!("{files} files --this-pc")),
                description:
                    win_locale::tr("当前用户 ShellExecute 打开“此电脑”（::{20D04FE0-…}）路由到 win-shell files --this-pc")
                        .to_string(),
            });
            plan.push(PlannedValue {
                hive: Hive::Hkcu,
                subkey: RECYCLE_BIN_CLSID_OPEN_COMMAND_SUBKEY.to_string(),
                name: String::new(),
                data: RegValueData::Sz(format!("{files} files --recycle-bin")),
                description:
                    win_locale::tr("当前用户 ShellExecute 打开回收站（::{645FF040-…}）路由到 win-shell files --recycle-bin")
                        .to_string(),
            });
        }
    }

    plan
}

/// Machine-wide shell entries written by 0.3.3/0.3.4 only. Backups made by
/// those versions still carry them; restore must accept the entries to put the
/// original values back (see [`is_planned_target`]).
const LEGACY_WINLOGON_SHELL_SUBKEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
const LEGACY_EXPLORER_IFEO_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe";

/// Returns whether `(hive, subkey, name)` is one of the fixed shell
/// integration targets in the plan (values/paths depend on `exe_dir`, the
/// target list itself does not), or a legacy machine-wide target kept only so
/// backups written by 0.3.3/0.3.4 remain restorable.
pub fn is_planned_target(hive: Hive, subkey: &str, name: &str) -> bool {
    let legacy_winlogon = hive == Hive::Hklm
        && name.eq_ignore_ascii_case("Shell")
        && subkey.eq_ignore_ascii_case(LEGACY_WINLOGON_SHELL_SUBKEY);
    let legacy_explorer_ifeo = hive == Hive::Hklm
        && name.eq_ignore_ascii_case("Debugger")
        && subkey.eq_ignore_ascii_case(LEGACY_EXPLORER_IFEO_SUBKEY);
    if legacy_winlogon || legacy_explorer_ifeo {
        return true;
    }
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
        // All GUI modes now share win-shell.exe; the launcher only routes
        // explorer.exe invocations into that single binary.
        let candidates: &[&str] = if features.explorer_routing {
            &[OPENER_WIN_SHELL, OPENER_LAUNCHER]
        } else {
            &[OPENER_WIN_SHELL]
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
            warnings.push(win_locale::tr_format!(
                "缺少目标可执行文件：{}",
                path.display()
            ));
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
    fn plan_covers_folder_routing_shell_and_per_user_explorer_routing() {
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
                r#""C:\Program Files\Win Shell\win-shell.exe" files --path "%1""#.to_string()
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
            RegValueData::Sz(r#""C:\Program Files\Win Shell\win-shell.exe""#.to_string())
        );
        let app_path = find(Hive::Hkcu, EXPLORER_APP_PATH_SUBKEY, "");
        assert_eq!(
            app_path.data,
            RegValueData::Sz(r#""C:\Program Files\Win Shell\win-shell-launcher.exe""#.to_string())
        );
        let this_pc = find(Hive::Hkcu, THIS_PC_CLSID_OPEN_COMMAND_SUBKEY, "");
        assert_eq!(
            this_pc.data,
            RegValueData::Sz(
                r#""C:\Program Files\Win Shell\win-shell.exe" files --this-pc"#.to_string()
            )
        );
        let recycle = find(Hive::Hkcu, RECYCLE_BIN_CLSID_OPEN_COMMAND_SUBKEY, "");
        assert_eq!(
            recycle.data,
            RegValueData::Sz(
                r#""C:\Program Files\Win Shell\win-shell.exe" files --recycle-bin"#.to_string()
            )
        );
        assert_eq!(plan.len(), 12);
        // No machine-wide HKLM value may be written: other Windows accounts
        // keep their native shell and explorer.exe.
        assert!(plan.iter().all(|entry| entry.hive == Hive::Hkcu));
        assert!(
            !plan
                .iter()
                .any(|entry| entry.subkey.contains("Image File Execution Options"))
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
        assert_eq!(shell.len(), 4);
        let host = RegValueData::Sz(r#""C:\WinShell\win-shell.exe""#.to_string());
        let launcher = RegValueData::Sz(r#""C:\WinShell\win-shell-launcher.exe""#.to_string());
        assert!(
            shell.iter().any(|entry| entry.name == "Shell"
                && entry.hive == Hive::Hkcu
                && entry.data == host)
        );
        assert!(
            shell
                .iter()
                .any(|entry| entry.subkey == EXPLORER_APP_PATH_SUBKEY
                    && entry.hive == Hive::Hkcu
                    && entry.name.is_empty()
                    && entry.data == launcher)
        );
        assert!(
            shell
                .iter()
                .any(|entry| entry.subkey == THIS_PC_CLSID_OPEN_COMMAND_SUBKEY
                    && entry.data
                        == RegValueData::Sz(
                            r#""C:\WinShell\win-shell.exe" files --this-pc"#.to_string()
                        ))
        );
        assert!(shell.iter().any(
            |entry| entry.subkey == RECYCLE_BIN_CLSID_OPEN_COMMAND_SUBKEY
                && entry.data
                    == RegValueData::Sz(
                        r#""C:\WinShell\win-shell.exe" files --recycle-bin"#.to_string()
                    )
        ));
        assert!(shell.iter().all(|entry| entry.hive == Hive::Hkcu));

        let policy_shell = build_plan_for(&options, PlanFeatures::shell_policy_only());
        assert_eq!(policy_shell.len(), 1);
        assert_eq!(policy_shell[0].hive, Hive::Hkcu);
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
    fn machine_wide_legacy_entries_are_no_longer_planned_but_stay_restorable() {
        let plan = build_plan(&PlanOptions::new(r"C:\WinShell"));
        let winlogon = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
        let explorer_ifeo = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe";
        assert!(
            !plan
                .iter()
                .any(|entry| entry.subkey.eq_ignore_ascii_case(winlogon))
        );
        assert!(
            !plan
                .iter()
                .any(|entry| entry.subkey.eq_ignore_ascii_case(explorer_ifeo))
        );
        // 0.3.3 backups carry Winlogon\Shell; 0.3.4 backups carry the explorer
        // IFEO entry; both must stay restorable.
        assert!(is_planned_target(Hive::Hklm, winlogon, "Shell"));
        assert!(is_planned_target(Hive::Hklm, explorer_ifeo, "Debugger"));
        assert!(is_planned_target(Hive::Hklm, explorer_ifeo, "debugger"));
        assert!(!is_planned_target(Hive::Hklm, winlogon, "AutoRestartShell"));
        assert!(!is_planned_target(
            Hive::Hklm,
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe",
            "Debugger"
        ));
        assert!(!is_planned_target(
            Hive::Hkcu,
            r"Software\Classes\ForeignTarget",
            "Evil"
        ));
    }

    #[test]
    fn warnings_flag_missing_executables() {
        let options = PlanOptions::new(r"C:\definitely-missing-win-shell-rs-dir");
        let warnings = plan_warnings(&options);
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("win-shell.exe"));
        assert!(
            warnings
                .iter()
                .any(|line| line.contains("win-shell-launcher.exe"))
        );
        // File-manager-only takeover must not demand shell/launcher files.
        let files_only = plan_warnings_for(&options, PlanFeatures::file_manager_only());
        assert_eq!(files_only.len(), 1);
        assert!(files_only[0].contains("win-shell.exe"));
    }
}
