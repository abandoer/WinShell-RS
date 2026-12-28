//! WinShell single multi-mode GUI executable.
//!
//! One static GPUI link serves five entry modes selected by the first argument
//! (or from the executable name when launched through a legacy copy/alias):
//! `host` (default), `files`, `taskmgr`, `start`, `island`.

#![cfg_attr(not(test), windows_subsystem = "windows")]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Host,
    Files,
    Taskmgr,
    Start,
    Island,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Invocation {
    Run(Mode),
    Help,
    Version,
}

fn executable_mode() -> Option<Mode> {
    let name = std::env::current_exe().ok()?;
    match name.file_stem()?.to_str()?.to_ascii_lowercase().as_str() {
        "win-files" => Some(Mode::Files),
        "win-taskmgr" => Some(Mode::Taskmgr),
        "win-start" => Some(Mode::Start),
        "win-island" => Some(Mode::Island),
        "win-shell-host" => Some(Mode::Host),
        _ => None,
    }
}

fn invocation_for(first: Option<&str>, by_exe_name: Option<Mode>) -> Invocation {
    let token = first.map(str::to_ascii_lowercase);
    match token.as_deref() {
        Some("--help") | Some("-h") => Invocation::Help,
        Some("--version") => Invocation::Version,
        Some("files") => Invocation::Run(Mode::Files),
        Some("taskmgr") => Invocation::Run(Mode::Taskmgr),
        Some("start") => Invocation::Run(Mode::Start),
        Some("island") => Invocation::Run(Mode::Island),
        Some("host") => Invocation::Run(Mode::Host),
        // Legacy `win-shell-host.exe --settings` / `--dock` invocations and
        // Shell startup without arguments both default to the host mode.
        _ => Invocation::Run(by_exe_name.unwrap_or(Mode::Host)),
    }
}

fn print_help() {
    println!("win-shell — WinShell 多模式图形界面");
    println!("用法: win-shell [host|files|taskmgr|start|island] [模式参数...]");
    println!("  host     桌面与任务栏外壳（默认）");
    println!("  files    文件资源管理器");
    println!("  taskmgr  任务管理器");
    println!("  start    开始菜单");
    println!("  island   灵动岛");
    println!("各模式参数请附加 --help 查看，例如: win-shell files --help");
}

fn main() {
    let first = std::env::args().nth(1);
    match invocation_for(first.as_deref(), executable_mode()) {
        Invocation::Help => print_help(),
        Invocation::Version => println!("win-shell {}", env!("CARGO_PKG_VERSION")),
        Invocation::Run(mode) => match mode {
            Mode::Host => win_shell_host::run(),
            Mode::Files => win_files::run(),
            Mode::Taskmgr => win_taskmgr::run(),
            Mode::Start => win_start::run(),
            Mode::Island => win_island::run(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatches_every_mode_and_defaults_legacy_flags_to_host() {
        assert_eq!(invocation_for(None, None), Invocation::Run(Mode::Host));
        for (arg, mode) in [
            ("host", Mode::Host),
            ("files", Mode::Files),
            ("taskmgr", Mode::Taskmgr),
            ("start", Mode::Start),
            ("island", Mode::Island),
        ] {
            assert_eq!(invocation_for(Some(arg), None), Invocation::Run(mode));
        }
        assert_eq!(
            invocation_for(Some("--settings"), None),
            Invocation::Run(Mode::Host)
        );
        assert_eq!(
            invocation_for(Some("--help"), None),
            Invocation::Help
        );
        assert_eq!(
            invocation_for(Some("--version"), None),
            Invocation::Version
        );
        assert_eq!(
            invocation_for(Some("--this-pc"), Some(Mode::Files)),
            Invocation::Run(Mode::Files)
        );
    }

    #[test]
    fn strips_only_known_leading_mode_tokens() {
        assert_eq!(
            win_sysinfo::app_args_from(vec![
                "win-shell.exe".into(),
                "files".into(),
                "--path".into(),
                "C:\\demo".into()
            ]),
            vec![
                "win-shell.exe".to_string(),
                "files".to_string(),
                "--path".to_string(),
                "C:\\demo".to_string()
            ]
            .into_iter()
            .enumerate()
            .filter(|(index, _)| *index != 1)
            .map(|(_, value)| value)
            .collect::<Vec<_>>()
        );
        assert_eq!(
            win_sysinfo::app_args_from(vec![
                "win-shell.exe".into(),
                "--settings".into(),
                "home".into()
            ]),
            vec!["win-shell.exe", "--settings", "home"]
        );
    }
}