//! Shell integration installer / restorer CLI (P4b/P4c).
//!
//! Commands:
//!   win-shell-install status  [--exe-dir <dir>] [--drill-root <id>] [--backup <path>]
//!   win-shell-install plan    [--exe-dir <dir>] [--drill-root <id>] [--backup <path>]
//!   win-shell-install install [--dry-run] [--confirm-production] [--exe-dir <dir>] [--drill-root <id>] [--backup <path>]
//!   win-shell-install uninstall [--dry-run] [--confirm-production] [--drill-root <id>] [--backup <path>]
//!   win-shell-install cleanup-drill [--dry-run] --drill-root <id>
//!
//! Safety: default production install/uninstall without `--dry-run` is blocked;
//! real production writes require the explicit `--confirm-production` flag.
//! `--dry-run` prints the exact plan; `--drill-root <id>` performs the same
//! writes under `HKCU\Software\win-shell-rs-drill\<id>` with mandatory
//! backup/restore.

use std::path::PathBuf;

use win_shell_setup::{
    EngineError, HiveRouting, cleanup_drill, default_backup_path, default_restore_backup_path,
    install, install_confirmed_production, restore, restore_confirmed_production, status,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct CliArgs {
    command: String,
    dry_run: bool,
    confirm_production: bool,
    exe_dir: Option<PathBuf>,
    drill_root: Option<String>,
    backup: Option<PathBuf>,
}

const USAGE: &str = "\
用法:
  win-shell-install status  [--exe-dir <dir>] [--drill-root <id>] [--backup <path>]
  win-shell-install plan    [--exe-dir <dir>] [--drill-root <id>] [--backup <path>]
  win-shell-install install [--dry-run] [--confirm-production] [--exe-dir <dir>] [--drill-root <id>] [--backup <path>]
  win-shell-install uninstall [--dry-run] [--confirm-production] [--drill-root <id>] [--backup <path>]
  win-shell-install cleanup-drill [--dry-run] --drill-root <id>
说明:
  --dry-run             只打印将执行的注册表改动，不写入任何内容
  --confirm-production  显式允许真实生产写入（仅 install/uninstall 非 dry-run 且未指定 --drill-root）
  --drill-root <id>     演练模式：把全部逻辑键映射到 HKCU\\Software\\win-shell-rs-drill\\<id>
  --backup <path>       覆盖备份文件路径（默认 %LOCALAPPDATA%\\win-shell-rs\\shell-backup.txt）
  --exe-dir <dir>       目标 exe 所在目录（默认当前可执行文件所在目录）
安全说明:
  未指定 --confirm-production 时，真实生产安装/恢复会被拒绝；生产 install/restore 需要管理员权限（旧版备份恢复仍可能包含 HKLM 项）。
  生产 install 前会检查 win-shell.exe / win-shell-launcher.exe 均存在，并先写完整备份。";

fn usage_error(message: &str) -> i32 {
    eprintln!("{}", win_locale::tr_format!("错误：{message}"));
    eprintln!("{USAGE}");
    2
}

fn parse_args(args: &[String]) -> Result<CliArgs, String> {
    let mut command: Option<String> = None;
    let mut parsed = CliArgs {
        command: String::new(),
        dry_run: false,
        confirm_production: false,
        exe_dir: None,
        drill_root: None,
        backup: None,
    };
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--dry-run" => parsed.dry_run = true,
            "--confirm-production" => parsed.confirm_production = true,
            "--help" | "-h" => {
                parsed.command = "help".to_string();
                return Ok(parsed);
            }
            "--exe-dir" | "--drill-root" | "--backup" => {
                let Some(value) = args.get(index + 1) else {
                    return Err(win_locale::tr_format!("{arg} 缺少参数值"));
                };
                if value.is_empty() {
                    return Err(win_locale::tr_format!("{arg} 参数值不能为空"));
                }
                match arg.as_str() {
                    "--exe-dir" => parsed.exe_dir = Some(PathBuf::from(value)),
                    "--drill-root" => parsed.drill_root = Some(value.clone()),
                    "--backup" => parsed.backup = Some(PathBuf::from(value)),
                    _ => unreachable!(),
                }
                index += 1;
            }
            other if other.starts_with('-') => {
                return Err(win_locale::tr_format!("未知参数：{other}"));
            }
            other => {
                if command.is_some() {
                    return Err(win_locale::tr_format!("多余的参数：{other}"));
                }
                command = Some(other.to_string());
            }
        }
        index += 1;
    }
    parsed.command = command.unwrap_or_else(|| "status".to_string());
    Ok(parsed)
}

fn default_exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn routing_for(parsed: &CliArgs) -> Result<HiveRouting, EngineError> {
    match &parsed.drill_root {
        Some(id) => {
            // Validate the id up front so every command gets the same clear error.
            win_shell_setup::RegistryBase::hkcu_drill(id).map_err(EngineError)?;
            Ok(HiveRouting::Drill { id: id.clone() })
        }
        None => Ok(HiveRouting::Production),
    }
}

fn print_lines(lines: &[String]) {
    for line in lines {
        println!("{line}");
    }
}

fn run(parsed: &CliArgs) -> Result<i32, String> {
    if parsed.confirm_production
        && (parsed.drill_root.is_some()
            || parsed.dry_run
            || !matches!(parsed.command.as_str(), "install" | "uninstall"))
    {
        return Err(win_locale::tr(
            "--confirm-production 仅可用于不带 --drill-root/--dry-run 的 install 或 uninstall",
        )
        .to_string());
    }
    let exe_dir = parsed.exe_dir.clone().unwrap_or_else(default_exe_dir);
    // Registry entries (Shell value, folder verbs, App Paths) need an absolute path:
    // a relative --exe-dir would otherwise be resolved against an unpredictable
    // working directory at login / Explorer invocation time.
    let exe_dir = if exe_dir.is_relative() {
        std::path::absolute(&exe_dir).unwrap_or(exe_dir)
    } else {
        exe_dir
    };
    let routing = routing_for(parsed).map_err(|error| error.to_string())?;
    let backup = match parsed.backup.clone() {
        Some(path) => path,
        None if parsed.command == "uninstall" => default_restore_backup_path(&routing)?,
        None => default_backup_path(&routing),
    };
    match parsed.command.as_str() {
        "help" => {
            println!("{USAGE}");
            Ok(0)
        }
        "status" => {
            let lines = status(&exe_dir, &routing, &backup).map_err(|error| error.to_string())?;
            print_lines(&lines);
            Ok(0)
        }
        "plan" => {
            let outcome =
                install(&exe_dir, &routing, &backup, true).map_err(|error| error.to_string())?;
            print_lines(&outcome.lines);
            Ok(0)
        }
        "install" => {
            let outcome = if parsed.confirm_production {
                install_confirmed_production(&exe_dir, &backup)
            } else {
                install(&exe_dir, &routing, &backup, parsed.dry_run)
            }
            .map_err(|error| error.to_string())?;
            print_lines(&outcome.lines);
            Ok(0)
        }
        "uninstall" => {
            let outcome = if parsed.confirm_production {
                restore_confirmed_production(&backup)
            } else {
                restore(&routing, &backup, parsed.dry_run)
            }
            .map_err(|error| error.to_string())?;
            print_lines(&outcome.lines);
            Ok(0)
        }
        "cleanup-drill" => {
            if parsed.dry_run {
                let Some(base) = routing.drill_base() else {
                    return Err(win_locale::tr("仅演练模式允许清理演练注册表容器").to_string());
                };
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "[计划] 将清理演练容器 HKCU\\{} 及其全部子键（未执行，--dry-run）",
                        base.prefix
                    )
                );
                Ok(0)
            } else {
                let lines = cleanup_drill(&routing).map_err(|error| error.to_string())?;
                print_lines(&lines);
                Ok(0)
            }
        }
        other => Err(win_locale::tr_format!("未知子命令：{other}")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(message) => std::process::exit(usage_error(&message)),
    };
    if parsed.command == "help" {
        println!("{USAGE}");
        std::process::exit(0);
    }
    let unknown_command = !matches!(
        parsed.command.as_str(),
        "help" | "status" | "plan" | "install" | "uninstall" | "cleanup-drill"
    );
    match run(&parsed) {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            eprintln!("{}", win_locale::tr_format!("错误：{message}"));
            if unknown_command {
                eprintln!("{USAGE}");
                std::process::exit(2);
            }
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands_and_flags_in_any_order() {
        let args = vec![
            "install".to_string(),
            "--drill-root".to_string(),
            "abc-1".to_string(),
            "--dry-run".to_string(),
            "--backup".to_string(),
            r"C:\temp\b.bak".to_string(),
        ];
        let parsed = parse_args(&args).unwrap();
        assert_eq!(parsed.command, "install");
        assert!(parsed.dry_run);
        assert_eq!(parsed.drill_root.as_deref(), Some("abc-1"));
        assert_eq!(parsed.backup, Some(PathBuf::from(r"C:\temp\b.bak")));

        assert_eq!(parse_args(&[]).unwrap().command, "status");
        assert_eq!(parse_args(&["help".to_string()]).unwrap().command, "help");
        let cleanup = parse_args(&s(&["cleanup-drill", "--dry-run", "--drill-root", "x"]));
        assert!(cleanup.unwrap().dry_run);

        let prod = parse_args(&s(&["install", "--confirm-production"])).unwrap();
        assert!(prod.confirm_production);
        assert!(!parse_args(&s(&["install"])).unwrap().confirm_production);
        assert!(
            run(&parse_args(&s(&["install", "--confirm-production", "--dry-run"])).unwrap())
                .is_err()
        );
        assert!(
            run(&parse_args(&s(&[
                "install",
                "--confirm-production",
                "--drill-root",
                "x"
            ]))
            .unwrap())
            .is_err()
        );
        assert!(run(&parse_args(&s(&["status", "--confirm-production"])).unwrap()).is_err());
    }

    fn s(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn rejects_missing_values_and_unknown_flags() {
        assert!(parse_args(&["--drill-root".to_string()]).is_err());
        assert!(parse_args(&["--bogus".to_string()]).is_err());
        assert!(parse_args(&["install".to_string(), "extra".to_string()]).is_err());
    }

    #[test]
    fn invalid_drill_root_is_rejected_before_db_or_registry_access() {
        let parsed = CliArgs {
            command: "plan".to_string(),
            dry_run: true,
            confirm_production: false,
            exe_dir: None,
            drill_root: Some(r"..\escape".to_string()),
            backup: None,
        };
        let error = routing_for(&parsed).unwrap_err();
        assert!(error.0.contains("演练标识"));
    }
}
