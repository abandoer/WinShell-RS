//! Command-line dispatcher for `explorer.exe` (registered per-user under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\explorer.exe` and
//! previously via IFEO): routes command-line invocations without ever
//! spawning a second `explorer.exe`.
//!
//! * Bare `explorer.exe` / shell-only switches open the WinShell host desktop
//!   (`win-shell.exe host`), matching the production Shell entry.
//! * Folder paths open `win-shell.exe files --path <dir>`.
//! * Known namespace folders (`shell:RecycleBinFolder`, This PC) open the
//!   matching `win-shell.exe files` special view.
//! * URLs (`http:`, `https:`, `microsoft-edge:`, `ms-settings:`, ...), files
//!   (`.html`, `.url`, `.lnk`, documents, executables) and other shell namespace
//!   items (`shell:AppsFolder`, `shell:AppsFolder\<AUMID>`, `::{CLSID}`) are
//!   opened through `ShellExecuteExW` with their **default** verb (`lpVerb=NULL`)
//!   and no DDEWAIT so Windows hands them to the registered default app (for
//!   example the user's default browser) instead of misrouting URLs into
//!   `win-shell.exe files --path` (which filtered non-directories out and opened This PC)
//!   or dropping `shell:` targets by passing no arguments to `win-shell.exe host`.

#![cfg(windows)]
#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const RECYCLE_BIN_FOLDER: &str = "shell:recyclebinfolder";
const MY_COMPUTER_FOLDER: &str = "shell:mycomputerfolder";
const THIS_PC_CLSID: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
const RECYCLE_BIN_CLSID: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Host {
        reason: &'static str,
    },
    Files {
        path: PathBuf,
    },
    FilesSpecial {
        flag: &'static str,
    },
    OpenDefault {
        target: String,
        reason: &'static str,
    },
    Ignore {
        reason: &'static str,
    },
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The installer copies this launcher to `win-taskmgr-launcher.exe` next to
/// `win-shell.exe` and points the per-user `App Paths\taskmgr.exe` entry at
/// it. The file name selects Task Manager mode without consuming any command
/// line arguments (Windows App Paths cannot append mode flags).
fn is_taskmgr_launcher_stem(stem: &str) -> bool {
    stem.eq_ignore_ascii_case("win-taskmgr-launcher")
}

fn current_exe_stem() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

fn hidden_debug_log(message: &str) {
    if let Some(path) = std::env::var_os("WIN_SHELL_LAUNCHER_DEBUG_LOG") {
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{}", message.replace(['\r', '\n'], " "));
        }
    }
}

fn looks_like_path(arg: &str) -> bool {
    let value = arg.trim();
    if value.starts_with(r"\\") || value.contains('\\') || value.contains('/') {
        return true;
    }
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// True when `value` begins with a URI scheme (`scheme:` with at least two
/// characters before `:`), so drive letters (`C:\...`) and drive-relative paths
/// (`C:foo`) are never mistaken for protocols.
fn is_uri_scheme(value: &str) -> bool {
    let Some(colon) = value.find(':') else {
        return false;
    };
    if colon < 2 {
        return false;
    }
    let scheme = &value[..colon];
    if scheme
        .as_bytes()
        .iter()
        .any(|ch| *ch == b'/' || *ch == b'\\')
    {
        return false;
    }
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}

fn trim_target(raw: &str) -> String {
    // Do not trim trailing commas here: a comma is a legal filename/URL
    // character. Switch arguments (`/select,`) strip their own prefix below.
    raw.trim().trim_matches('"').trim().to_string()
}

fn route_shell_target(trimmed: &str) -> Route {
    let lower = trimmed.to_ascii_lowercase();
    if lower == RECYCLE_BIN_FOLDER {
        return Route::FilesSpecial {
            flag: "--recycle-bin",
        };
    }
    if lower == MY_COMPUTER_FOLDER {
        return Route::FilesSpecial { flag: "--this-pc" };
    }
    if trimmed.eq_ignore_ascii_case(THIS_PC_CLSID) {
        return Route::FilesSpecial { flag: "--this-pc" };
    }
    if trimmed.eq_ignore_ascii_case(RECYCLE_BIN_CLSID) {
        return Route::FilesSpecial {
            flag: "--recycle-bin",
        };
    }
    if lower.starts_with("shell:") {
        let rest = &trimmed[6..];
        if !rest.trim().is_empty() {
            return Route::OpenDefault {
                target: format!("shell:{}", rest.trim()),
                reason: "shell_namespace_passthrough",
            };
        }
        return Route::Host {
            reason: "shell_namespace_empty",
        };
    }
    if trimmed.starts_with("::") {
        // `explorer.exe ::{CLSID}` is equivalent to the `shell:::{CLSID}` moniker.
        return Route::OpenDefault {
            target: format!("shell:{trimmed}"),
            reason: "shell_clsid_passthrough",
        };
    }
    Route::Host {
        reason: "shell_namespace",
    }
}

fn route_path(raw: &str) -> Route {
    let trimmed = trim_target(raw);
    if trimmed.is_empty() {
        return Route::Host {
            reason: "empty_path_argument",
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("shell:") || trimmed.starts_with("::") {
        return route_shell_target(&trimmed);
    }
    if is_uri_scheme(&trimmed) {
        return Route::OpenDefault {
            target: trimmed,
            reason: "url_protocol",
        };
    }
    let path = PathBuf::from(&trimmed);
    if path.is_dir() {
        return Route::Files { path };
    }
    if path.is_file() {
        // Native `explorer.exe "file.html"` opens the file in its associated app
        // (browser for HTML/URL shortcuts), not just its parent directory.
        return Route::OpenDefault {
            target: trimmed,
            reason: "open_file_default_verb",
        };
    }
    if looks_like_path(&trimmed) {
        Route::Files { path }
    } else {
        Route::OpenDefault {
            target: trimmed,
            reason: "non_folder_target_default_verb",
        }
    }
}

fn route_select_target(raw: &str) -> Route {
    let trimmed = trim_target(raw);
    if trimmed.is_empty() {
        return Route::Files {
            path: PathBuf::from("."),
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    if is_uri_scheme(&trimmed) || lower.starts_with("shell:") || trimmed.starts_with("::") {
        return route_path(&trimmed);
    }
    let path = PathBuf::from(&trimmed);
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path.as_path()).to_path_buf()
    };
    Route::Files { path: dir }
}

fn is_com_activation_arg(lower: &str) -> bool {
    matches!(lower, "-embedding" | "/embedding")
        || lower.starts_with("/factory,")
        || lower.starts_with("/activatableclassid")
}

fn decide_route(args: &[String]) -> Route {
    // Skip a leading `explorer.exe` image name if the OS passed it as argv[0].
    let mut rest_args: Vec<&str> = args
        .iter()
        .map(|arg| arg.as_str())
        .filter(|arg| !arg.trim().is_empty())
        .collect();
    if let Some(first) = rest_args.first() {
        let clean = trim_target(first);
        let name = Path::new(&clean)
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if name == "explorer.exe" {
            rest_args.remove(0);
        }
    }
    if rest_args.is_empty() {
        return Route::Host {
            reason: "no_path_argument",
        };
    }

    // COM activation flags can appear in any position (`explorer.exe -Embedding`).
    for arg in &rest_args {
        let lower = trim_target(arg).to_ascii_lowercase();
        if is_com_activation_arg(&lower) {
            return Route::Ignore {
                reason: "com_activation",
            };
        }
    }

    // Find the first non-generic-switch argument (skipping `/separate`, `/e`, `/n`).
    let mut index = 0usize;
    while index < rest_args.len() {
        let raw = rest_args[index];
        let trimmed = trim_target(raw);
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "/select" {
            if let Some(next) = rest_args.get(index + 1) {
                return route_select_target(next);
            }
            return Route::Files {
                path: PathBuf::from("."),
            };
        }
        if let Some(rest) = lower.strip_prefix("/select,") {
            if trim_target(rest).is_empty()
                && let Some(next) = rest_args.get(index + 1)
            {
                return route_select_target(next);
            }
            // Recover original casing from `trimmed` rather than lowercase copy.
            let orig_rest = trimmed[8..].to_string();
            return route_select_target(&orig_rest);
        }
        if lower.starts_with("/root,") || lower.starts_with("/e,") {
            let skip_len = if lower.starts_with("/root,") { 6 } else { 3 };
            let orig_rest = &trimmed[skip_len..];
            if !trim_target(orig_rest).is_empty() {
                return route_folder_switch_arg(orig_rest);
            }
            if let Some(next) = rest_args.get(index + 1) {
                return route_folder_switch_arg(next);
            }
            return Route::Host {
                reason: "no_path_argument",
            };
        }
        // Bare `shell:` / `::{CLSID}` / URI arguments (before `/` switch handling).
        if lower.starts_with("shell:") || trimmed.starts_with("::") || is_uri_scheme(&trimmed) {
            return route_path(&trimmed);
        }
        if lower.starts_with('/') || lower.starts_with('-') {
            // Generic switch (`/e`, `/separate`, `/n`, ...) with no folder target.
            index += 1;
            continue;
        }
        return route_path(&trimmed);
    }
    Route::Host {
        reason: "no_path_argument",
    }
}

fn route_folder_switch_arg(raw: &str) -> Route {
    let trimmed = trim_target(raw);
    if trimmed.is_empty() {
        return Route::Host {
            reason: "no_path_argument",
        };
    }
    let path = PathBuf::from(&trimmed);
    if path.is_file() || is_uri_scheme(&trimmed) {
        route_path(&trimmed)
    } else if looks_like_path(&trimmed) {
        Route::Files { path }
    } else {
        route_path(&trimmed)
    }
}

fn quote_arg(arg: &OsStr) -> String {
    let text = arg.to_string_lossy();
    if text.is_empty() {
        return "\"\"".to_string();
    }
    if !text.contains(' ') && !text.contains('"') && !text.contains('\t') {
        return text.into_owned();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in text.chars() {
        if ch == '\\' {
            backslashes += 1;
            out.push('\\');
        } else if ch == '"' {
            for _ in 0..backslashes {
                out.push('\\');
            }
            out.push('\\');
            out.push('"');
            backslashes = 0;
        } else {
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..backslashes {
        out.push('\\');
    }
    out.push('"');
    out
}

fn build_command_line(exe: &Path, extra_args: &[String]) -> String {
    let mut parts = vec![quote_arg(exe.as_os_str())];
    parts.extend(extra_args.iter().map(|arg| quote_arg(OsStr::new(arg))));
    parts.join(" ")
}

fn spawn_hidden(exe: &Path, extra_args: &[String]) -> Result<u32, std::io::Error> {
    let mut command = Command::new(exe);
    command
        .args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Same desktop/session, normal priority (not CREATE_NO_WINDOW: these are GUI apps).
    let child = command.spawn()?;
    Ok(child.id())
}

fn open_default_target(target: &str) -> Result<(), u32> {
    let wide: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows::core::PCWSTR::null(),
        lpFile: windows::core::PCWSTR(wide.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => {
            if !info.hProcess.0.is_null() {
                unsafe {
                    let _ = CloseHandle(info.hProcess);
                }
            }
            Ok(())
        }
        Err(err) => Err(err.code().0 as u32),
    }
}

fn resolve_exe(dir: &Path, name: &str) -> PathBuf {
    // Always resolve next to the launcher: a bare `win-shell.exe` fallback would
    // be searched in the current directory / PATH and could run a planted exe.
    dir.join(name)
}

fn parse_cli_args(args: &[String]) -> (bool, Option<PathBuf>, Vec<String>) {
    let mut dry_run = false;
    let mut override_dir: Option<PathBuf> = None;
    let mut filtered = Vec::new();
    let mut index = 0usize;
    while index < args.len() {
        let arg = args[index].as_str();
        if arg == "--dry-run" {
            dry_run = true;
        } else if arg == "--exe-dir" {
            if let Some(value) = args.get(index + 1) {
                override_dir = Some(PathBuf::from(value));
                index += 1;
            }
        } else if let Some(value) = arg.strip_prefix("--exe-dir=") {
            override_dir = Some(PathBuf::from(value));
        } else if arg != "--" {
            filtered.push(args[index].clone());
        }
        index += 1;
    }
    (dry_run, override_dir, filtered)
}

/// Attaches to the caller's console (when one exists) so `--dry-run` output is
/// visible from cmd/PowerShell terminals. As a GUI-subsystem binary the
/// launcher no longer allocates a black console window when Windows starts it
/// as the per-user `explorer.exe` dispatcher, and AttachConsole never creates a new
/// console window when there is no parent console.
#[cfg(not(test))]
fn attach_parent_console() {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };
    use windows::core::PCWSTR;

    let valid = |handle: windows::core::Result<HANDLE>| {
        handle
            .ok()
            .map(|h| h.0 as isize)
            .is_some_and(|value| value != 0 && value != -1)
    };
    if valid(unsafe { GetStdHandle(STD_OUTPUT_HANDLE) })
        && valid(unsafe { GetStdHandle(STD_ERROR_HANDLE) })
    {
        return;
    }
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return;
    }
    let name: Vec<u16> = "CONOUT$\0".encode_utf16().collect();
    let access = FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0;
    if let Ok(handle) = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    } {
        unsafe {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, handle);
            let _ = SetStdHandle(STD_ERROR_HANDLE, handle);
        }
    }
}

fn main() {
    const APP_EXE: &str = "win-shell.exe";
    #[cfg(not(test))]
    attach_parent_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dry_run, override_dir, filtered) = parse_cli_args(&args);
    let dir = override_dir.unwrap_or_else(exe_dir);
    if is_taskmgr_launcher_stem(&current_exe_stem()) {
        let exe = resolve_exe(&dir, APP_EXE);
        if dry_run {
            println!(
                "route=taskmgr reason=taskmgr_launcher exe=\"{}\" mode=taskmgr dry_run=true",
                exe.display()
            );
            return;
        }
        hidden_debug_log("launcher invoked as taskmgr launcher: spawning win-shell.exe taskmgr");
        let extra = vec!["taskmgr".to_string()];
        if let Err(err) = spawn_hidden(&exe, &extra) {
            hidden_debug_log(&format!("taskmgr spawn failed: {err}"));
        }
        return;
    }
    let route = decide_route(&filtered);

    if dry_run {
        match &route {
            Route::Host { reason } => {
                let exe = resolve_exe(&dir, APP_EXE);
                println!(
                    "route=host reason={reason} exe=\"{}\" mode=host dry_run=true",
                    exe.display()
                );
            }
            Route::Files { path } => {
                let exe = resolve_exe(&dir, APP_EXE);
                let extra = vec![
                    "files".to_string(),
                    "--path".to_string(),
                    path.display().to_string(),
                ];
                println!(
                    "route=files reason=folder_target exe=\"{}\" cmd=\"{}\" dry_run=true",
                    exe.display(),
                    build_command_line(&exe, &extra)
                );
            }
            Route::FilesSpecial { flag } => {
                let exe = resolve_exe(&dir, APP_EXE);
                println!(
                    "route=files_special flag={flag} exe=\"{}\" mode=files dry_run=true",
                    exe.display()
                );
            }
            Route::OpenDefault { target, reason } => {
                println!(
                    "route=open_default reason={reason} target=\"{}\" dry_run=true",
                    target.replace('"', "\\\"")
                );
            }
            Route::Ignore { reason } => {
                println!("route=ignore reason={reason} dry_run=true");
            }
        }
        return;
    }

    hidden_debug_log(&format!(
        "launcher invoked: args_len={} route={route:?}",
        filtered.len()
    ));
    match &route {
        Route::Host { .. } => {
            let exe = resolve_exe(&dir, APP_EXE);
            let args = vec!["host".to_string()];
            let _ = spawn_hidden(&exe, &args);
        }
        Route::Files { path } => {
            let exe = resolve_exe(&dir, APP_EXE);
            let extra = vec![
                "files".to_string(),
                "--path".to_string(),
                path.display().to_string(),
            ];
            let _ = spawn_hidden(&exe, &extra);
        }
        Route::FilesSpecial { flag } => {
            let exe = resolve_exe(&dir, APP_EXE);
            let extra = vec!["files".to_string(), (*flag).to_string()];
            let _ = spawn_hidden(&exe, &extra);
        }
        Route::OpenDefault { target, reason } => {
            if let Err(code) = open_default_target(target) {
                hidden_debug_log(&format!(
                    "open_default failed reason={reason} code={code} target={target}"
                ));
            }
        }
        Route::Ignore { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn taskmgr_launcher_stem_matches_only_our_alias() {
        assert!(is_taskmgr_launcher_stem("win-taskmgr-launcher"));
        assert!(is_taskmgr_launcher_stem("WIN-TASKMGR-LAUNCHER"));
        assert!(!is_taskmgr_launcher_stem("win-shell-launcher"));
        assert!(!is_taskmgr_launcher_stem("win-shell"));
        assert!(!is_taskmgr_launcher_stem(""));
    }

    #[test]
    fn bare_args_and_plain_switches_route_to_host() {
        assert_eq!(
            decide_route(&[]),
            Route::Host {
                reason: "no_path_argument"
            }
        );
        assert_eq!(
            decide_route(&s(&["explorer.exe", "/e", "/separate"])),
            Route::Host {
                reason: "no_path_argument"
            }
        );
    }

    #[test]
    fn urls_and_protocols_open_default_verb_not_files() {
        for url in [
            "https://www.bing.com/search?q=win11",
            "http://example.com/page,",
            "microsoft-edge:https://example.com",
            "ms-settings:network",
            "mailto:test@example.com",
        ] {
            assert_eq!(
                decide_route(&s(&["explorer.exe", url])),
                Route::OpenDefault {
                    target: url.to_string(),
                    reason: "url_protocol",
                },
                "url={url}"
            );
        }
    }

    #[test]
    fn shell_namespaces_and_clsid_targets_are_preserved_not_dropped() {
        // Bare Recycle Bin / This PC map to native win-files special views.
        assert_eq!(
            decide_route(&s(&["explorer.exe", "shell:RecycleBinFolder"])),
            Route::FilesSpecial {
                flag: "--recycle-bin"
            }
        );
        assert_eq!(
            decide_route(&s(&["explorer.exe", THIS_PC_CLSID])),
            Route::FilesSpecial { flag: "--this-pc" }
        );
        // UWP app activation inside shell:AppsFolder must NOT drop the target
        // and spawn a bare win-shell host process.
        assert_eq!(
            decide_route(&s(&[
                "explorer.exe",
                "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
            ])),
            Route::OpenDefault {
                target: "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
                    .to_string(),
                reason: "shell_namespace_passthrough",
            }
        );
        assert_eq!(
            decide_route(&s(&["explorer.exe", "shell:AppsFolder"])),
            Route::OpenDefault {
                target: "shell:AppsFolder".to_string(),
                reason: "shell_namespace_passthrough",
            }
        );
        assert_eq!(
            decide_route(&s(&[
                "C:\\Windows\\explorer.exe",
                "::{6D809377-6AF0-444B-8957-A3773F02200E}"
            ])),
            Route::OpenDefault {
                target: "shell:::{6D809377-6AF0-444B-8957-A3773F02200E}".to_string(),
                reason: "shell_clsid_passthrough",
            }
        );
        // Forward-slash shell form also preserved.
        assert_eq!(
            decide_route(&s(&["explorer.exe", "shell:AppsFolder/"])),
            Route::OpenDefault {
                target: "shell:AppsFolder/".to_string(),
                reason: "shell_namespace_passthrough",
            }
        );
    }

    #[test]
    fn cli_arg_parser_consumes_exe_dir_value_and_dry_run() {
        let raw = s(&[
            "--dry-run",
            "--exe-dir",
            r"D:\tools dir",
            "--",
            "explorer.exe",
            "https://example.com/",
        ]);
        let (dry, dir, rest) = parse_cli_args(&raw);
        assert!(dry);
        assert_eq!(dir, Some(std::path::PathBuf::from(r"D:\tools dir")));
        assert_eq!(rest, s(&["explorer.exe", "https://example.com/"]));
        assert_eq!(
            decide_route(&rest),
            Route::OpenDefault {
                target: "https://example.com/".to_string(),
                reason: "url_protocol"
            }
        );
        // Without `--`, launcher flags interleaved with explorer args still pair.
        let raw2 = s(&["--exe-dir", r"E:\x", "/e,", r"C:\Windows"]);
        let (_, dir2, rest2) = parse_cli_args(&raw2);
        assert_eq!(dir2, Some(std::path::PathBuf::from(r"E:\x")));
        assert_eq!(rest2, s(&["/e,", r"C:\Windows"]));
    }

    #[test]
    fn com_activation_arguments_are_ignored() {
        for args in [
            vec!["explorer.exe", "-Embedding"],
            vec!["explorer.exe", "-embedding"],
            vec![
                "explorer.exe",
                "/factory,{75dff2b7-6936-4c06-a8bb-676a7ce24b89}",
            ],
            vec!["explorer.exe", "/Embedding"],
            vec![
                "explorer.exe",
                "/activatableClassId,Microsoft.Windows.Explorer",
            ],
            vec!["-Embedding"],
        ] {
            assert_eq!(
                decide_route(&s(&args)),
                Route::Ignore {
                    reason: "com_activation"
                },
                "args={args:?}"
            );
        }
    }

    #[test]
    fn directories_route_to_files_and_files_open_default_app() {
        let dir = std::env::temp_dir();
        let dir_text = dir.display().to_string();
        assert_eq!(
            decide_route(&s(&["explorer.exe", &dir_text])),
            Route::Files { path: dir.clone() }
        );
        assert_eq!(
            decide_route(&s(&["/e,", &dir_text])),
            Route::Files { path: dir.clone() }
        );

        let file = std::env::temp_dir().join(format!(
            "win-shell-launcher-ut-page-{}.html",
            std::process::id()
        ));
        std::fs::write(&file, b"<html><title>t</title></html>").unwrap();
        let file_text = file.display().to_string();
        // Plain file path opens the file itself (e.g. browser for .html), not
        // the parent folder.
        assert_eq!(
            decide_route(&s(&["explorer.exe", &file_text])),
            Route::OpenDefault {
                target: file_text.clone(),
                reason: "open_file_default_verb",
            }
        );
        // `/select` still opens the containing folder in win-files.
        let select_arg = format!("/select,{}", file.display());
        assert_eq!(
            decide_route(&s(&["explorer.exe", &select_arg])),
            Route::Files {
                path: file.parent().unwrap().to_path_buf()
            }
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn drive_paths_are_not_mistaken_for_url_schemes() {
        assert!(is_uri_scheme("https://example.com"));
        assert!(is_uri_scheme("ms-settings:network"));
        assert!(!is_uri_scheme("C:\\Windows\\System32"));
        assert!(!is_uri_scheme("C:relative"));
        assert!(!is_uri_scheme(r"\\server\share\folder"));
        let dir = std::env::temp_dir();
        let root_arg = format!("/root,{}", dir.display());
        assert_eq!(
            decide_route(&s(&["explorer.exe", &root_arg])),
            Route::Files { path: dir }
        );
    }

    #[test]
    fn quoted_paths_and_select_separate_argument_are_handled() {
        let dir = std::env::temp_dir();
        let quoted = format!("\"{}\"", dir.display());
        assert_eq!(
            decide_route(&s(&["explorer.exe", &quoted])),
            Route::Files { path: dir }
        );
        let file = std::env::temp_dir().join(format!(
            "win-shell-launcher-ut-sep-{}.txt",
            std::process::id()
        ));
        std::fs::write(&file, b"x").unwrap();
        let file_text = file.display().to_string();
        assert_eq!(
            decide_route(&s(&["explorer.exe", "/select,", &file_text])),
            Route::Files {
                path: file.parent().unwrap().to_path_buf()
            }
        );
        assert_eq!(
            decide_route(&s(&["explorer.exe", "/select", &file_text])),
            Route::Files {
                path: file.parent().unwrap().to_path_buf()
            }
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn resolve_exe_never_falls_back_to_a_bare_name() {
        let dir = Path::new(r"C:\nonexistent-winshell-launcher-dir");
        let resolved = resolve_exe(dir, "win-shell.exe");
        assert_eq!(resolved, dir.join("win-shell.exe"));
        assert!(resolved.is_absolute());
    }
}
