//! Shell host watchdog (P4c).
//!
//! Watches a `win-shell.exe host` process with `OpenProcess` +
//! `WaitForSingleObject`. When the host exits:
//! * while the crash budget (`--max-restarts`, default 3 within
//!   `--window-sec`, default 30 s) is not exhausted and `--host-exe` is given,
//!   it relaunches the host;
//! * otherwise it runs the restore path. In drill mode (`--drill-root`) this
//!   invokes `win-shell-install.exe uninstall --drill-root <id> --backup <path>`
//!   and logs that `explorer.exe` would be launched (it never actually starts
//!   explorer in drill mode).
//! * Production restore is opt-in and requires `--confirm-production-restore`:
//!   it runs `win-shell-install.exe uninstall --confirm-production [--backup]`,
//!   then relaunches `explorer.exe` only when no system shell window is
//!   running (or logs `already_running`). Without that explicit flag the
//!   production branch remains read-only and only runs `uninstall --dry-run`.
//!
//! `--max-restarts 0` makes the first exit go straight to restore, which the
//! hidden-desktop drill uses to exercise the recovery path deterministically.

#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::fs::OpenOptions;
use std::io::Write;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// Internal helper spawns run without a console window; this watchdog itself is
/// a GUI-subsystem binary launched at logon alongside the shell host.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

use win_shell_setup::{
    CrashPolicy, HiveRouting, RegistryBase, WatchdogAction, default_backup_path,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, HANDLE, WAIT_FAILED, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_NO_CONSOLE, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetShellWindow, GetWindowThreadProcessId, SW_HIDE,
};
use windows::core::{Error as WinError, PCWSTR, PWSTR};

const USAGE: &str = "\
用法:
  win-shell-watchdog --pid <pid> [选项]
选项:
  --pid <pid>            要监视的 win-shell.exe host 进程 PID（必填）
  --log <path>           日志文件（默认取 WIN_SHELL_WATCHDOG_LOG；都没有则输出到 stdout）
  --exe-dir <dir>        工具所在目录（默认当前 exe 目录）
  --installer <path>     win-shell-install.exe 路径（默认同目录）
  --drill-root <id>      演练模式：崩溃后调用 installer uninstall --drill-root <id>
  --backup <path>        备份文件（演练默认按演练标识推导；生产默认安装器默认路径）
  --confirm-production-restore
                         显式允许生产模式真实恢复：崩溃预算耗尽后调用
                         installer uninstall --confirm-production（仅非演练模式）
  --no-launch-explorer   恢复成功后不启动资源管理器
  --max-restarts <n>     30 秒窗口内最多重启次数（默认 3；0 表示首次退出即恢复）
  --window-sec <sec>     崩溃统计窗口秒数（默认 30）
  --host-exe <path>      预算内重启时再次启动的 win-shell.exe
  --host-arg <arg>       追加给重启 host 的参数（可重复）
说明:
  演练模式不会启动真实 explorer.exe。
  生产模式默认只读（仅执行 uninstall --dry-run 计划）；真实恢复必须显式传入
  --confirm-production-restore，且不得与 --drill-root 同时使用。";

#[derive(Clone, Debug, PartialEq, Eq)]
struct WdArgs {
    pid: u32,
    log: Option<PathBuf>,
    exe_dir: Option<PathBuf>,
    installer: Option<PathBuf>,
    drill_root: Option<String>,
    backup: Option<PathBuf>,
    max_restarts: usize,
    window_sec: u64,
    host_exe: Option<PathBuf>,
    host_args: Vec<String>,
    confirm_production_restore: bool,
    no_launch_explorer: bool,
}

struct Logger {
    path: Option<PathBuf>,
}

impl Logger {
    fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    fn log(&self, line: &str) {
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{line}");
            }
        } else {
            println!("{line}");
        }
    }
}

fn parse_args(args: &[String]) -> Result<WdArgs, String> {
    let mut parsed = WdArgs {
        pid: 0,
        log: std::env::var_os("WIN_SHELL_WATCHDOG_LOG")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
        exe_dir: None,
        installer: None,
        drill_root: None,
        backup: None,
        max_restarts: 3,
        window_sec: 30,
        host_exe: None,
        host_args: Vec::new(),
        confirm_production_restore: false,
        no_launch_explorer: false,
    };
    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].as_str();
        let take_value = |index: &mut usize, name: &str| -> Result<String, String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| win_locale::tr_format!("{name} 缺少参数值"))
        };
        match arg {
            "--help" | "-h" => return Err(String::new()),
            "--pid" => {
                let value = take_value(&mut index, "--pid")?;
                parsed.pid = value
                    .parse::<u32>()
                    .map_err(|_| win_locale::tr_format!("--pid 不是有效数字：{value}"))?;
                if parsed.pid == 0 {
                    return Err(win_locale::tr("--pid 不能为 0").to_string());
                }
            }
            "--log" => parsed.log = Some(PathBuf::from(take_value(&mut index, "--log")?)),
            "--exe-dir" => {
                parsed.exe_dir = Some(PathBuf::from(take_value(&mut index, "--exe-dir")?))
            }
            "--installer" => {
                parsed.installer = Some(PathBuf::from(take_value(&mut index, "--installer")?))
            }
            "--drill-root" => parsed.drill_root = Some(take_value(&mut index, "--drill-root")?),
            "--backup" => parsed.backup = Some(PathBuf::from(take_value(&mut index, "--backup")?)),
            "--max-restarts" => {
                let value = take_value(&mut index, "--max-restarts")?;
                parsed.max_restarts = value
                    .parse::<usize>()
                    .map_err(|_| win_locale::tr_format!("--max-restarts 不是有效数字：{value}"))?;
            }
            "--window-sec" => {
                let value = take_value(&mut index, "--window-sec")?;
                parsed.window_sec = value
                    .parse::<u64>()
                    .map_err(|_| win_locale::tr_format!("--window-sec 不是有效数字：{value}"))?;
            }
            "--host-exe" => {
                parsed.host_exe = Some(PathBuf::from(take_value(&mut index, "--host-exe")?))
            }
            "--host-arg" => parsed.host_args.push(take_value(&mut index, "--host-arg")?),
            "--confirm-production-restore" => parsed.confirm_production_restore = true,
            "--no-launch-explorer" => parsed.no_launch_explorer = true,
            other => return Err(win_locale::tr_format!("未知参数：{other}")),
        }
        index += 1;
    }
    if parsed.pid == 0 {
        return Err(win_locale::tr("缺少必填参数 --pid <pid>").to_string());
    }
    if parsed.window_sec == 0 {
        return Err(
            win_locale::tr("--window-sec 必须大于 0（0 秒窗口会导致无限重启）").to_string(),
        );
    }
    if let Some(root) = &parsed.drill_root {
        RegistryBase::hkcu_drill(root)
            .map_err(|message| win_locale::tr_format!("--drill-root 非法：{message}"))?;
        if parsed.confirm_production_restore {
            return Err(win_locale::tr(
                "--confirm-production-restore 不能与 --drill-root 同时使用",
            )
            .to_string());
        }
    }
    Ok(parsed)
}

fn production_restore_args(backup: Option<&PathBuf>) -> Vec<String> {
    let mut args = vec!["uninstall".to_string(), "--confirm-production".to_string()];
    if let Some(backup) = backup {
        args.push("--backup".to_string());
        args.push(backup.to_string_lossy().into_owned());
    }
    args
}

fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                if backslashes > 0 {
                    out.push_str(&"\\".repeat(backslashes));
                    backslashes = 0;
                }
                out.push(ch);
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// Runs `win-shell-install.exe uninstall --confirm-production` elevated via the
/// `runas` verb (UAC consent when the watchdog itself is not elevated; no
/// prompt when it already is). The installer refuses to restore from a
/// non-elevated token, so the auto-spawned non-elevated watchdog must ask for
/// elevation here or production recovery could never succeed.
fn run_installer_elevated(installer: &std::path::Path, args: &[String]) -> Result<i32, String> {
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = installer
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let params_text = args
        .iter()
        .map(|arg| quote_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let params: Vec<u16> = params_text
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|err| err.to_string())?;
    if info.hProcess.is_invalid() {
        return Err("ShellExecuteExW returned no process handle".to_string());
    }
    let wait = unsafe { WaitForSingleObject(info.hProcess, u32::MAX) };
    let mut code = 0u32;
    let exit = unsafe { GetExitCodeProcess(info.hProcess, &mut code) };
    unsafe {
        let _ = CloseHandle(info.hProcess);
    }
    if wait != WAIT_OBJECT_0 {
        return Err(format!("WaitForSingleObject failed: {}", wait.0));
    }
    exit.map_err(|err| err.to_string())?;
    Ok(code as i32)
}

/// Called after a *confirmed* production restore succeeded. If the system
/// shell (explorer.exe) already owns the tray window we do nothing; otherwise
/// start explorer.exe so the user gets the stock shell back.
fn finish_production_restore(args: &WdArgs, logger: &Logger) -> i32 {
    if args.no_launch_explorer {
        logger.log("explorer action=skipped reason=no-launch-explorer launched=false");
        return 0;
    }
    // Test-only hook: lets the automated real-production test exercise the
    // "no shell window" launch branch on a live desktop without terminating the
    // user's explorer.exe. Production behavior never sets this variable.
    let force_no_shell = std::env::var("WIN_SHELL_WATCHDOG_TEST_FORCE_NO_SHELL")
        .map(|value| value == "1")
        .unwrap_or(false);
    let shell_running = !force_no_shell && !unsafe { GetShellWindow() }.0.is_null();
    if shell_running {
        logger.log("explorer action=already_running launched=false");
        return 0;
    }
    let explorer = match std::env::var_os("SystemRoot").filter(|value| !value.is_empty()) {
        Some(root) => PathBuf::from(root).join("explorer.exe"),
        None => {
            logger.log(win_locale::tr(
                "explorer action=launch_failed launched=false error=\"SystemRoot 缺失\"",
            ));
            return 1;
        }
    };
    let mut command = Command::new(&explorer);
    command.creation_flags(CREATE_NO_WINDOW);
    match command.spawn() {
        Ok(child) => {
            logger.log(&format!(
                "explorer action=launched launched=true pid={} target=\"{}\"",
                child.id(),
                sanitize(&explorer.display().to_string())
            ));
            0
        }
        Err(error) => {
            logger.log(&format!(
                "explorer action=launch_failed launched=false target=\"{}\" error=\"{}\"",
                sanitize(&explorer.display().to_string()),
                sanitize(&error.to_string())
            ));
            1
        }
    }
}

fn default_exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn sanitize(text: &str) -> String {
    text.replace(['"', '\r', '\n'], " ")
}

fn win32_code_from_error(error: &WinError) -> u32 {
    let raw = error.code().0 as u32;
    // windows_core wraps Win32 errors as HRESULT_FROM_WIN32 (0x8007xxxx);
    // unwrap the low 16 bits when present so logs/comparisons use real codes.
    if (raw >> 16) == 0x8007 {
        raw & 0xFFFF
    } else {
        raw
    }
}

/// PID of the process currently owning `Shell_TrayWnd`, if any. Used in
/// production to re-attach to a replacement host started by Winlogon/userinit
/// instead of miscounting it as a crash.
fn process_image_name(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = vec![0u16; 1024];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(process);
        if !ok || size == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        path.rsplit('\\').next().map(|name| name.to_string())
    }
}

fn active_shell_host_pid() -> Option<u32> {
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    let hwnd = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }.ok()?;
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    // Make sure the window belongs to a replacement WinShell host, not to
    // native Explorer (which can own Shell_TrayWnd after a failed takeover).
    let image = process_image_name(pid)?;
    if image.eq_ignore_ascii_case("win-shell.exe")
        || image.eq_ignore_ascii_case("win-shell-host.exe")
    {
        Some(pid)
    } else {
        None
    }
}

fn wait_for_replacement_host(old_pid: u32, timeout: Duration) -> Option<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(pid) = active_shell_host_pid()
            && pid != old_pid
        {
            return Some(pid);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn wait_for_handle(handle: HANDLE, pid: u32, logger: &Logger) -> Result<(), u32> {
    logger.log(&format!("watchdog=waiting pid={pid}"));
    let wait = unsafe { WaitForSingleObject(handle, u32::MAX) };
    if wait == WAIT_OBJECT_0 {
        Ok(())
    } else if wait == WAIT_FAILED {
        Err(unsafe { GetLastError().0 })
    } else {
        Err(wait.0)
    }
}

fn wait_for_pid(pid: u32, logger: &Logger) -> Result<(), u32> {
    let result: Result<HANDLE, WinError> = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
    };
    match result {
        Ok(handle) => {
            let outcome = wait_for_handle(handle, pid, logger);
            unsafe {
                let _ = CloseHandle(handle);
            }
            outcome
        }
        Err(error) => {
            let code = win32_code_from_error(&error);
            if code == ERROR_INVALID_PARAMETER.0 {
                // Documented OpenProcess behaviour when the PID does not exist.
                logger.log(&format!(
                    "watchdog=open_failed pid={pid} error={code} assume_exited=true"
                ));
                Ok(())
            } else {
                // Access denied / unknown failure: never assume the host is dead.
                Err(code)
            }
        }
    }
}

fn wait_for_child(child: &Child, logger: &Logger) -> Result<(), u32> {
    let handle = HANDLE(child.as_raw_handle());
    wait_for_handle(handle, child.id(), logger)
}

fn log_installer_output(logger: &Logger, label: &str, output: &std::process::Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    for line in stdout.lines().chain(stderr.lines()) {
        if !line.trim().is_empty() {
            logger.log(&format!("installer[{label}]: {line}"));
        }
    }
}

fn run_restore(args: &WdArgs, installer: &PathBuf, logger: &Logger) -> i32 {
    if let Some(root) = &args.drill_root {
        if let Err(message) = RegistryBase::hkcu_drill(root) {
            logger.log(&format!(
                "watchdog=restore_invalid_drill_root error=\"{}\"",
                sanitize(&message)
            ));
            return 1;
        }
        let routing = HiveRouting::Drill { id: root.clone() };
        let backup = args
            .backup
            .clone()
            .unwrap_or_else(|| default_backup_path(&routing));
        let mut command = Command::new(installer);
        command.creation_flags(CREATE_NO_WINDOW);
        command
            .arg("uninstall")
            .arg("--drill-root")
            .arg(root)
            .arg("--backup")
            .arg(&backup);
        logger.log(&format!(
            "watchdog=restore_start drill=true installer=\"{}\" drill_root={root} backup=\"{}\"",
            sanitize(&installer.display().to_string()),
            sanitize(&backup.display().to_string())
        ));
        match command.output() {
            Ok(output) => {
                log_installer_output(logger, "restore", &output);
                let code = output.status.code().unwrap_or(-1);
                if output.status.success() {
                    logger.log(&format!("watchdog=restore_ok exit={code}"));
                    logger.log("watchdog=explorer action=would_launch drill=true launched=false");
                    0
                } else {
                    logger.log(&format!("watchdog=restore_failed exit={code}"));
                    1
                }
            }
            Err(error) => {
                logger.log(&format!(
                    "watchdog=restore_spawn_failed error=\"{}\"",
                    sanitize(&error.to_string())
                ));
                1
            }
        }
    } else if args.confirm_production_restore {
        logger.log(&format!(
            "watchdog=restore_start production=true confirmed=true installer=\"{}\" backup=\"{}\"",
            sanitize(&installer.display().to_string()),
            args.backup
                .as_ref()
                .map(|path| sanitize(&path.display().to_string()))
                .unwrap_or_else(|| "<default>".to_string())
        ));
        match run_installer_elevated(installer, &production_restore_args(args.backup.as_ref())) {
            Ok(0) => {
                logger.log("watchdog=restore_ok exit=0");
                finish_production_restore(args, logger)
            }
            Ok(code) => {
                logger.log(&format!("watchdog=restore_failed exit={code}"));
                1
            }
            Err(message) => {
                logger.log(&format!(
                    "watchdog=restore_elevation_failed error=\"{}\"",
                    sanitize(&message)
                ));
                // UAC was declined or elevation failed: still give the user a
                // usable desktop; the registry restore remains pending.
                let fallback = finish_production_restore(args, logger);
                logger.log(&format!(
                    "watchdog=restore_fallback_explorer result={fallback} registry_restored=false"
                ));
                1
            }
        }
    } else {
        // Production restore is opt-in: without --confirm-production-restore
        // only print the installer plan and never touch the registry.
        let mut command = Command::new(installer);
        command.creation_flags(CREATE_NO_WINDOW);
        command.arg("uninstall").arg("--dry-run");
        if let Some(backup) = &args.backup {
            command.arg("--backup").arg(backup);
        }
        logger.log("watchdog=restore_blocked reason=confirm-production-restore-required");
        match command.output() {
            Ok(output) => {
                log_installer_output(logger, "plan", &output);
                let code = output.status.code().unwrap_or(-1);
                if output.status.success() {
                    logger.log("watchdog=explorer action=not_launched reason=production-restore-not-confirmed");
                    0
                } else {
                    logger.log(&format!("watchdog=restore_plan_failed exit={code}"));
                    1
                }
            }
            Err(error) => {
                logger.log(&format!(
                    "watchdog=restore_plan_spawn_failed error=\"{}\"",
                    sanitize(&error.to_string())
                ));
                1
            }
        }
    }
}

fn real_main(args: WdArgs) -> i32 {
    let logger = Logger::new(args.log.clone());
    let exe_dir = args.exe_dir.clone().unwrap_or_else(default_exe_dir);
    let installer = args
        .installer
        .clone()
        .unwrap_or_else(|| exe_dir.join("win-shell-install.exe"));
    let mut policy = CrashPolicy::new(args.max_restarts, Duration::from_secs(args.window_sec));
    let mut pid = args.pid;
    let mut child: Option<Child> = None;
    let mode = if args.drill_root.is_some() {
        "drill"
    } else if args.confirm_production_restore {
        "production-confirmed"
    } else {
        "production-readonly"
    };
    logger.log(&format!(
        "watchdog=started pid={pid} max_restarts={} window_sec={} drill={} mode={}",
        args.max_restarts,
        args.window_sec,
        args.drill_root.is_some(),
        mode
    ));
    loop {
        let waited_pid = child.as_ref().map(Child::id).unwrap_or(pid);
        let wait_result = match child.as_ref() {
            Some(current) => wait_for_child(current, &logger),
            None => wait_for_pid(pid, &logger),
        };
        if let Err(code) = wait_result {
            logger.log(&format!(
                "watchdog=wait_failed pid={waited_pid} error={code} action=abort"
            ));
            drop(child.take());
            return 1;
        }
        logger.log(&format!("watchdog=host_exited pid={waited_pid}"));
        // Close the previous child handle before deciding the next step.
        drop(child.take());
        // If Windows already relaunched the shell host (Winlogon/userinit or
        // the startup race with a second instance), monitor that new host
        // instead of counting the handoff as a crash and restoring Explorer.
        if args.drill_root.is_none()
            && args.confirm_production_restore
            && let Some(new_pid) = wait_for_replacement_host(waited_pid, Duration::from_secs(6))
        {
            logger.log(&format!(
                "watchdog=reattach old_pid={waited_pid} new_pid={new_pid}"
            ));
            pid = new_pid;
            child = None;
            continue;
        }
        let action = policy.record_crash(Instant::now());
        logger.log(&format!(
            "watchdog=policy action={} recent_crashes={}",
            match action {
                WatchdogAction::RestartHost => "restart",
                WatchdogAction::RestoreSystemShell => "restore",
            },
            policy.recent_crash_count(Instant::now())
        ));
        if action == WatchdogAction::RestartHost {
            if let Some(host_exe) = &args.host_exe {
                let mut command = Command::new(host_exe);
                command.creation_flags(CREATE_NO_WINDOW);
                command.args(&args.host_args);
                // The watchdog itself keeps monitoring the restarted child, so
                // the new host must not spawn a second watchdog or replay
                // logon startup entries.
                command.env("WIN_SHELL_NO_WATCHDOG", "1");
                command.env("WIN_SHELL_NO_STARTUP_APPS", "1");
                match command.spawn() {
                    Ok(new_child) => {
                        pid = new_child.id();
                        logger.log(&format!(
                            "watchdog=restart target=\"{}\" new_pid={pid}",
                            sanitize(&host_exe.display().to_string())
                        ));
                        child = Some(new_child);
                        continue;
                    }
                    Err(error) => {
                        logger.log(&format!(
                            "watchdog=restart_failed error=\"{}\"",
                            sanitize(&error.to_string())
                        ));
                    }
                }
            } else {
                logger.log("watchdog=restart_unavailable reason=no_host_exe");
            }
        }
        return run_restore(&args, &installer, &logger);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_args(&args) {
        Ok(parsed) => std::process::exit(real_main(parsed)),
        Err(message) => {
            if message.is_empty() {
                println!("{USAGE}");
                std::process::exit(0);
            }
            eprintln!("{}", win_locale::tr_format!("错误：{message}"));
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parses_pid_policy_and_drill_flags() {
        let parsed = parse_args(&s(&[
            "--pid",
            "4321",
            "--drill-root",
            "p4-drill",
            "--backup",
            r"C:\temp\b.bak",
            "--max-restarts",
            "0",
            "--window-sec",
            "12",
            "--host-arg",
            "--dry-run-open",
        ]))
        .unwrap();
        assert_eq!(parsed.pid, 4321);
        assert_eq!(parsed.drill_root.as_deref(), Some("p4-drill"));
        assert_eq!(parsed.backup, Some(PathBuf::from(r"C:\temp\b.bak")));
        assert_eq!(parsed.max_restarts, 0);
        assert_eq!(parsed.window_sec, 12);
        assert_eq!(parsed.host_args, vec!["--dry-run-open".to_string()]);
    }

    #[test]
    fn production_restore_requires_explicit_confirmation_and_builds_args() {
        // Default production mode stays read-only.
        let locked = parse_args(&s(&["--pid", "12"])).unwrap();
        assert!(!locked.confirm_production_restore);
        assert!(locked.drill_root.is_none());
        assert!(locked.backup.is_none());
        assert_eq!(
            production_restore_args(locked.backup.as_ref()),
            vec!["uninstall", "--confirm-production"]
        );

        let confirmed = parse_args(&s(&[
            "--pid",
            "12",
            "--confirm-production-restore",
            "--no-launch-explorer",
            "--backup",
            r"C:\temp\shell.bak",
        ]))
        .unwrap();
        assert!(confirmed.confirm_production_restore);
        assert!(confirmed.no_launch_explorer);
        assert_eq!(
            production_restore_args(confirmed.backup.as_ref()),
            vec![
                "uninstall",
                "--confirm-production",
                "--backup",
                r"C:\temp\shell.bak"
            ]
        );
        // Never allow the confirmed production flag to accidentally apply to
        // the isolated drill registry prefix.
        assert!(
            parse_args(&s(&[
                "--pid",
                "12",
                "--confirm-production-restore",
                "--drill-root",
                "abc"
            ]))
            .is_err()
        );
    }

    #[test]
    fn rejects_missing_or_zero_pid_and_bad_numbers() {
        assert!(parse_args(&[]).is_err());
        assert!(parse_args(&s(&["--pid", "0"])).is_err());
        assert!(parse_args(&s(&["--pid", "abc"])).is_err());
        assert!(parse_args(&s(&["--pid", "12", "--max-restarts", "-1"])).is_err());
        assert!(parse_args(&s(&["--pid", "12", "--window-sec", "0"])).is_err());
        assert!(parse_args(&s(&["--pid", "12", "--drill-root", r"..\escape"])).is_err());
        assert!(parse_args(&s(&["--pid", "12", "--drill-root", "ok_id-1"])).is_ok());
    }

    #[test]
    fn quote_arg_preserves_spaces_and_trailing_backslashes() {
        assert_eq!(quote_arg("uninstall"), "uninstall");
        assert_eq!(quote_arg("--confirm-production"), "--confirm-production");
        assert_eq!(quote_arg(r"C:\a b\c"), r#""C:\a b\c""#);
        assert_eq!(quote_arg(r"C:\a b\"), r#""C:\a b\\""#);
        assert_eq!(quote_arg(""), r#""""#);
        assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
    }
}
