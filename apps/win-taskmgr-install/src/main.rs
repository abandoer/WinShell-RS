//! Task Manager IFEO takeover helper (P1).
//!
//! Replaces `taskmgr.exe` (including the Ctrl+Shift+Esc entry point) with our
//! `win-shell.exe taskmgr` mode via the documented Image File Execution Options
//! `Debugger` value, while saving the previous state so `uninstall` can restore it.
//!
//! Usage:
//!   win-taskmgr-install status
//!   win-taskmgr-install install [path\to\win-shell.exe]
//!   win-taskmgr-install uninstall
//!
//! `install`/`uninstall` need an elevated prompt (HKLM write). `status` is read-only.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_CREATE_SUB_KEY, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteValueW,
    RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW, RegSetValueExW,
};

const IFEO_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
const VALUE_NAME: &str = "Debugger";

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_debugger_from(root: HKEY, subkey: &str) -> Result<Option<String>, u32> {
    let subkey_w = wide(subkey);
    let mut key = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(rc.0 as u32);
    }
    let key = RegKey(key);
    let name_w = wide(VALUE_NAME);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut buf = [0u8; 4096];
    let mut size = buf.len() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != ERROR_SUCCESS {
        return Err(rc.0 as u32);
    }
    if value_type != REG_SZ && value_type != windows::Win32::System::Registry::REG_EXPAND_SZ {
        return Err(13); // ERROR_INVALID_DATA
    }
    let u16_len = (size as usize / 2).min(buf.len() / 2);
    let mut units: Vec<u16> = buf[..u16_len * 2]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    Ok(Some(String::from_utf16_lossy(&units)))
}

/// Opens (or creates) the key with write access without changing any value,
/// so permission failures are detected before the backup or live value is touched.
fn ensure_writable_key(root: HKEY, subkey: &str) -> Result<RegKey, u32> {
    let subkey_w = wide(subkey);
    let mut raw_key = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            root,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            windows::core::PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_CREATE_SUB_KEY,
            None,
            &mut raw_key,
            None,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(RegKey(raw_key))
    } else {
        Err(rc.0 as u32)
    }
}

fn write_debugger_to(root: HKEY, subkey: &str, value: &str) -> Result<(), u32> {
    let key = ensure_writable_key(root, subkey)?;
    let name_w = wide(VALUE_NAME);
    let value_w = wide(value);
    let bytes =
        unsafe { std::slice::from_raw_parts(value_w.as_ptr() as *const u8, value_w.len() * 2) };
    let rc: WIN32_ERROR = unsafe {
        RegSetValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
            None,
            REG_SZ,
            Some(bytes),
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(rc.0 as u32)
    }
}

/// Returns Ok(true) if a value was deleted, Ok(false) if it did not exist.
fn delete_debugger_from(root: HKEY, subkey: &str) -> Result<bool, u32> {
    let subkey_w = wide(subkey);
    let mut raw_key = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut raw_key,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if rc != ERROR_SUCCESS {
        return Err(rc.0 as u32);
    }
    let key = RegKey(raw_key);
    let name_w = wide(VALUE_NAME);
    let rc = unsafe { RegDeleteValueW(key.0, windows::core::PCWSTR(name_w.as_ptr())) };
    if rc == ERROR_SUCCESS {
        Ok(true)
    } else if rc == ERROR_FILE_NOT_FOUND {
        Ok(false)
    } else {
        Err(rc.0 as u32)
    }
}

/// Deletes `subkey` only when it has no subkeys and no values left.
/// `RegDeleteKeyW` alone would delete sibling IFEO values (GlobalFlag, etc.)
/// together with the key, so check counts first.
fn delete_if_empty(root: HKEY, subkey: &str) {
    let subkey_w = wide(subkey);
    let mut raw_key = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            windows::core::PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_READ,
            &mut raw_key,
        )
    };
    if rc != ERROR_SUCCESS {
        return;
    }
    let key = RegKey(raw_key);
    let mut subkeys = 0u32;
    let mut values = 0u32;
    let rc = unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut subkeys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    };
    drop(key);
    if rc == ERROR_SUCCESS && subkeys == 0 && values == 0 {
        unsafe {
            let _ = RegDeleteKeyW(root, windows::core::PCWSTR(subkey_w.as_ptr()));
        }
    }
}

fn backup_path() -> PathBuf {
    if let Some(override_path) = std::env::var_os("WIN_SHELL_TASKMGR_IFEO_BACKUP")
        && !override_path.is_empty()
    {
        return PathBuf::from(override_path);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("win-shell-rs").join("taskmgr-ifeo-backup.txt")
}

#[derive(Debug, PartialEq, Eq)]
struct Backup {
    existed: bool,
    debugger: String,
}

fn encode_backup(existed: bool, debugger: &str) -> String {
    format!(
        "debugger_existed={}\ndebugger={}\n",
        if existed { 1 } else { 0 },
        debugger
    )
}

/// Strict parser for the backup file. A corrupted file must never be mistaken
/// for "no previous Debugger" (which would delete a third-party setting).
fn parse_backup(text: &str) -> Option<Backup> {
    let mut existed: Option<bool> = None;
    let mut debugger: Option<String> = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("debugger_existed=") {
            if existed.is_some() {
                return None;
            }
            existed = match v {
                "1" => Some(true),
                "0" => Some(false),
                _ => return None,
            };
        } else {
            let v = line.strip_prefix("debugger=")?;
            if debugger.is_some() {
                return None;
            }
            debugger = Some(v.to_string());
        }
    }
    let existed = existed?;
    let debugger = debugger?;
    if !existed && !debugger.is_empty() {
        return None;
    }
    Some(Backup { existed, debugger })
}

/// Atomically creates a brand-new backup file. Refuses to overwrite an existing
/// file so a repeated `install` can never replace the original Windows state
/// with the path of our own `win-taskmgr.exe`.
fn create_backup_to(path: &Path, previous: Option<&str>) -> std::io::Result<()> {
    if let Some(value) = previous
        && (value.contains('\n') || value.contains('\r'))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "原 Debugger 值包含换行符，无法安全编码到备份文件",
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let text = match previous {
        Some(value) => encode_backup(true, value),
        None => encode_backup(false, ""),
    };
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(err) = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(err);
    }
    Ok(())
}

/// Reads an optional backup: `Ok(None)` only when the file really does not
/// exist. Unreadable or corrupted existing files are an error and must abort
/// `uninstall` without touching the registry or deleting the backup.
fn read_backup_state(path: &Path) -> Result<Option<Backup>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => match parse_backup(&text) {
            Some(backup) => Ok(Some(backup)),
            None => Err(format!(
                "备份文件存在但内容已损坏或格式不符（{}）；已中止，未修改注册表，也未删除备份文件。",
                path.display()
            )),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!(
            "无法读取备份文件（{}）：{}；已中止，未修改注册表，也未删除备份文件。",
            path.display(),
            err
        )),
    }
}

fn ensure_backup_absent(path: &Path) -> Result<(), OpError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(OpError::Refused(format!(
            "备份文件已存在（{}）。可能已经安装过，或上次恢复未完成；为避免覆盖原始备份，已中止安装，未修改系统设置。请先运行 uninstall 恢复。",
            path.display()
        ))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(OpError::Refused(format!(
            "无法检查备份文件（{}）：{}；已中止安装，未修改系统设置。",
            path.display(),
            err
        ))),
    }
}

fn debugger_points_to_taskmgr(value: &str) -> bool {
    let trimmed = value.trim_start();
    let (exe, rest) = if let Some(rest) = trimmed.strip_prefix('"') {
        let Some(end) = rest.find('"') else {
            return false;
        };
        (&rest[..end], &rest[end + 1..])
    } else {
        match trimmed.split_once(char::is_whitespace) {
            Some((exe, rest)) => (exe, rest),
            None => (trimmed, ""),
        }
    };
    if exe.is_empty() {
        return false;
    }
    let Some(name) = Path::new(exe).file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name.eq_ignore_ascii_case("win-taskmgr.exe") {
        return true;
    }
    name.eq_ignore_ascii_case("win-shell.exe")
        && rest
            .split_whitespace()
            .next()
            .is_some_and(|mode| mode.eq_ignore_ascii_case("taskmgr"))
}

fn debugger_command_for_target(target: &Path) -> String {
    let quoted = quote_path(target);
    let is_multi = target
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("win-shell.exe"));
    if is_multi {
        format!("{quoted} taskmgr")
    } else {
        quoted
    }
}

fn default_target_exe() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("win-shell.exe")))
        .unwrap_or_else(|| PathBuf::from("win-shell.exe"))
}

fn quote_path(path: &Path) -> String {
    let text = path.display().to_string();
    if text.starts_with('"') && text.ends_with('"') {
        text
    } else {
        format!("\"{}\"", text)
    }
}

fn print_status() {
    println!("IFEO 注册表路径: HKLM\\{}", IFEO_SUBKEY);
    let mut points_to_ours = false;
    match read_debugger_from(HKEY_LOCAL_MACHINE, IFEO_SUBKEY) {
        Ok(Some(value)) => {
            println!("当前 Debugger: {}", value);
            points_to_ours = debugger_points_to_taskmgr(&value);
            println!(
                "是否指向 win-taskmgr: {}",
                if points_to_ours {
                    "是"
                } else {
                    "否（可能是其他调试器）"
                }
            );
        }
        Ok(None) => println!("当前 Debugger: （未设置，taskmgr.exe 仍为系统原版）"),
        Err(code) => println!("读取失败: Win32 错误 {}", code),
    }
    let backup = backup_path();
    match read_backup_state(&backup) {
        Ok(Some(b)) if b.existed => {
            println!(
                "备份文件: {}（原 Debugger = {}）",
                backup.display(),
                b.debugger
            );
        }
        Ok(Some(_)) => {
            println!("备份文件: {}（原状态：未设置 Debugger）", backup.display());
        }
        Ok(None) => {
            println!("备份文件: {}（不存在）", backup.display());
            if points_to_ours {
                println!(
                    "警告：当前 Debugger 指向 win-taskmgr，但原始备份不存在；uninstall 将拒绝自动删除无法确认来源的值。"
                );
            }
        }
        Err(message) => {
            println!("备份文件: {}（不可用：{}）", backup.display(), message);
        }
    }
    let target = default_target_exe();
    println!(
        "默认目标 exe: {}（{}）",
        target.display(),
        if target.exists() {
            "存在"
        } else {
            "不存在"
        }
    );
}

fn print_admin_hint(code: u32) {
    if code == 5 {
        println!("错误 5（拒绝访问）：请以管理员身份运行本工具（右键 → 以管理员身份运行）。");
    } else {
        println!("失败：Win32 错误 {}", code);
    }
}

#[derive(Debug)]
enum OpError {
    Win32 { code: u32, note: Option<String> },
    Refused(String),
}

impl OpError {
    fn win32(code: u32) -> Self {
        Self::Win32 { code, note: None }
    }
}

fn print_op_error(err: &OpError) {
    match err {
        OpError::Win32 { code, note } => {
            print_admin_hint(*code);
            if let Some(note) = note {
                println!("{}", note);
            }
        }
        OpError::Refused(message) => println!("{}", message),
    }
}

/// Shared install routine (generic over registry root so tests can exercise it
/// against a throwaway HKCU key). Assumes the target path was validated by the
/// caller. Never overwrites an existing backup and rolls the new backup back if
/// writing the live IFEO value fails.
fn do_install(root: HKEY, subkey: &str, target: &Path, backup: &Path) -> Result<(), OpError> {
    ensure_backup_absent(backup)?;
    // Verify we can write before saving the backup or touching the live value.
    ensure_writable_key(root, subkey).map_err(OpError::win32)?;
    let previous = match read_debugger_from(root, subkey) {
        Ok(v) => v,
        Err(code) => {
            delete_if_empty(root, subkey);
            return Err(OpError::win32(code));
        }
    };
    if previous.as_deref().is_some_and(debugger_points_to_taskmgr) {
        delete_if_empty(root, subkey);
        return Err(OpError::Refused(
            "当前 Debugger 已指向 win-taskmgr，但原始备份不存在，无法确认更早的系统状态；为避免把接管路径写入备份、导致以后无法恢复，已中止安装，未修改系统设置。".to_string(),
        ));
    }
    if let Err(err) = create_backup_to(backup, previous.as_deref()) {
        delete_if_empty(root, subkey);
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(OpError::Refused(format!(
                "备份文件已存在（{}）。可能已经安装过，或上次恢复未完成；为避免覆盖原始备份，已中止安装，未修改系统设置。请先运行 uninstall 恢复。",
                backup.display()
            )));
        }
        return Err(OpError::Refused(format!(
            "无法写入备份文件（{}）：{}；已中止安装，未修改系统设置。",
            backup.display(),
            err
        )));
    }
    if let Err(code) = write_debugger_to(root, subkey, &debugger_command_for_target(target)) {
        let cleanup_note = match std::fs::remove_file(backup) {
            Ok(()) => Some("已清理刚生成的备份文件，系统设置未变。".to_string()),
            Err(err) => Some(format!(
                "警告：注册表写入失败且清理备份文件失败（{}），请手动检查并删除 {} 后再重试。",
                err,
                backup.display()
            )),
        };
        delete_if_empty(root, subkey);
        return Err(OpError::Win32 {
            code,
            note: cleanup_note,
        });
    }
    Ok(())
}

/// Shared uninstall routine. A corrupted backup, or a missing backup with a
/// Debugger value pointing to a third-party program, aborts without changing
/// the registry or deleting the backup file.
fn do_uninstall(root: HKEY, subkey: &str, backup: &Path) -> Result<String, OpError> {
    let saved = read_backup_state(backup).map_err(OpError::Refused)?;
    let restored_desc;
    if let Some(saved) = saved {
        if saved.existed {
            write_debugger_to(root, subkey, &saved.debugger).map_err(OpError::win32)?;
            restored_desc = format!("已恢复原 Debugger 值: {}", saved.debugger);
        } else {
            delete_debugger_from(root, subkey).map_err(OpError::win32)?;
            restored_desc = "已删除 Debugger 值（原状态：未设置）。".to_string();
        }
    } else {
        let current = read_debugger_from(root, subkey).map_err(OpError::win32)?;
        match current {
            None => {
                delete_if_empty(root, subkey);
                return Ok(
                    "未找到备份文件，当前也未设置 Debugger；无需恢复，taskmgr.exe 保持系统原版。"
                        .to_string(),
                );
            }
            Some(value) if debugger_points_to_taskmgr(&value) => {
                delete_debugger_from(root, subkey).map_err(OpError::win32)?;
                restored_desc = format!(
                    "未找到备份文件；当前 Debugger 指向 win-taskmgr（{}），已删除该接管值。",
                    value
                );
            }
            Some(value) => {
                return Err(OpError::Refused(format!(
                    "未找到备份文件，且当前 Debugger 指向其他程序（{}）；为避免误删第三方调试器设置，已中止，注册表和备份均未修改。",
                    value
                )));
            }
        }
    }
    delete_if_empty(root, subkey);
    match std::fs::remove_file(backup) {
        Ok(()) => Ok(format!(
            "{}\n已移除备份文件；taskmgr.exe 与 Ctrl+Shift+Esc 将回到系统原版。",
            restored_desc
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(format!(
            "{}\n备份文件本来就不存在；taskmgr.exe 与 Ctrl+Shift+Esc 将回到系统原版。",
            restored_desc
        )),
        Err(err) => Err(OpError::Refused(format!(
            "{}\n注册表已恢复，但备份文件删除失败（{}）：{}。请重试 uninstall 或手动删除该备份文件。",
            restored_desc,
            backup.display(),
            err
        ))),
    }
}

fn install(exe_arg: Option<String>) -> i32 {
    let target = exe_arg
        .map(PathBuf::from)
        .unwrap_or_else(default_target_exe);
    if !target.exists() {
        println!("目标 win-shell.exe 不存在: {}", target.display());
        return 1;
    }
    if !target.is_file() {
        println!("目标不是可执行文件: {}", target.display());
        return 1;
    }
    let target = std::fs::canonicalize(&target).unwrap_or(target);
    let backup = backup_path();
    match do_install(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, &target, &backup) {
        Ok(()) => {
            println!("已保存原状态备份: {}", backup.display());
            println!(
                "已设置 IFEO Debugger = {}",
                debugger_command_for_target(&target)
            );
            println!(
                "现在 taskmgr.exe 与 Ctrl+Shift+Esc 将启动 {}。",
                target.display()
            );
            println!("恢复原版：以管理员身份运行 `win-taskmgr-install uninstall`。");
            0
        }
        Err(err) => {
            print_op_error(&err);
            1
        }
    }
}

fn uninstall() -> i32 {
    match do_uninstall(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, &backup_path()) {
        Ok(message) => {
            println!("{}", message);
            0
        }
        Err(err) => {
            print_op_error(&err);
            1
        }
    }
}

fn print_usage() {
    println!("用法:");
    println!("  win-taskmgr-install status");
    println!("  win-taskmgr-install install [path\\to\\win-shell.exe]");
    println!("  win-taskmgr-install uninstall");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None | Some("status") => {
            print_status();
            0
        }
        Some("install") => install(args.get(1).cloned()),
        Some("uninstall") => uninstall(),
        Some("-h") | Some("--help") | Some("help") => {
            print_usage();
            0
        }
        Some(other) => {
            println!("未知子命令: {}", other);
            print_usage();
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    #[test]
    fn backup_text_round_trips() {
        let encoded = encode_backup(true, r#""C:\Program Files\x\old debugger.exe" --flag"#);
        assert_eq!(
            parse_backup(&encoded),
            Some(Backup {
                existed: true,
                debugger: r#""C:\Program Files\x\old debugger.exe" --flag"#.to_string()
            })
        );
        let encoded = encode_backup(false, "");
        assert_eq!(
            parse_backup(&encoded),
            Some(Backup {
                existed: false,
                debugger: String::new()
            })
        );
        // Corrupted backups must be rejected rather than treated as "not existed".
        assert_eq!(parse_backup("garbage"), None);
        assert_eq!(parse_backup("debugger_existed=2\ndebugger=\n"), None);
        assert_eq!(
            parse_backup("debugger_existed=0\ndebugger=unexpected\n"),
            None
        );
        assert_eq!(parse_backup("debugger_existed=1\n"), None);
        assert_eq!(
            parse_backup("debugger_existed=1\ndebugger=x\nextra=1\n"),
            None
        );
        assert_eq!(
            parse_backup("debugger_existed=1\ndebugger_existed=1\ndebugger=x\n"),
            None
        );
    }

    #[test]
    fn registry_round_trip_under_hkcu_test_key() {
        // Exercise the same registry helpers against a throwaway HKCU key so no
        // system settings are touched.
        let subkey = format!(r"Software\win-shell-rs-selftest-{}", std::process::id());
        assert!(
            read_debugger_from(HKEY_CURRENT_USER, &subkey)
                .unwrap()
                .is_none()
        );

        write_debugger_to(HKEY_CURRENT_USER, &subkey, r#""C:\demo\win-taskmgr.exe""#).unwrap();
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &subkey)
                .unwrap()
                .as_deref(),
            Some(r#""C:\demo\win-taskmgr.exe""#)
        );

        write_debugger_to(HKEY_CURRENT_USER, &subkey, r#""C:\other.exe""#).unwrap();
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &subkey)
                .unwrap()
                .as_deref(),
            Some(r#""C:\other.exe""#)
        );

        assert_eq!(delete_debugger_from(HKEY_CURRENT_USER, &subkey), Ok(true));
        assert_eq!(delete_debugger_from(HKEY_CURRENT_USER, &subkey), Ok(false));
        assert!(
            read_debugger_from(HKEY_CURRENT_USER, &subkey)
                .unwrap()
                .is_none()
        );

        // Sibling values must keep the IFEO key alive: RegDeleteKeyW alone
        // would remove the whole key and any other flags stored there.
        write_debugger_to(HKEY_CURRENT_USER, &subkey, r#""C:\demo\win-taskmgr.exe""#).unwrap();
        {
            let key = ensure_writable_key(HKEY_CURRENT_USER, &subkey).unwrap();
            let flag_name = wide("GlobalFlag");
            let flag_bytes = 0u32.to_le_bytes();
            let rc = unsafe {
                RegSetValueExW(
                    key.0,
                    windows::core::PCWSTR(flag_name.as_ptr()),
                    None,
                    windows::Win32::System::Registry::REG_DWORD,
                    Some(&flag_bytes),
                )
            };
            assert_eq!(rc, ERROR_SUCCESS);
        }
        assert_eq!(delete_debugger_from(HKEY_CURRENT_USER, &subkey), Ok(true));
        delete_if_empty(HKEY_CURRENT_USER, &subkey);
        let mut reopened = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                windows::core::PCWSTR(wide(&subkey).as_ptr()),
                None,
                KEY_READ | KEY_SET_VALUE,
                &mut reopened,
            )
        };
        assert_eq!(
            rc, ERROR_SUCCESS,
            "key with sibling value must not be deleted"
        );
        let key = RegKey(reopened);
        let flag_name = wide("GlobalFlag");
        assert_eq!(
            unsafe { RegDeleteValueW(key.0, windows::core::PCWSTR(flag_name.as_ptr())) },
            ERROR_SUCCESS
        );
        drop(key);
        delete_if_empty(HKEY_CURRENT_USER, &subkey);
        delete_if_empty(HKEY_CURRENT_USER, &subkey);
    }

    #[test]
    fn quotes_paths_with_spaces() {
        let target = r"C:\Program Files\win-shell\target\win-taskmgr.exe";
        assert_eq!(
            quote_path(Path::new(target)),
            r#""C:\Program Files\win-shell\target\win-taskmgr.exe""#
        );
        let already = r#""C:\a b\win-taskmgr.exe""#;
        assert_eq!(quote_path(Path::new(already)), already);
    }

    struct TestEnv {
        subkey: String,
        dir: PathBuf,
        backup: PathBuf,
    }

    impl TestEnv {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("win-shell-rs-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self {
                subkey: format!(r"Software\win-shell-rs-{}-{}", name, std::process::id()),
                backup: dir.join("taskmgr-ifeo-backup.txt"),
                dir,
            }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            let _ = delete_debugger_from(HKEY_CURRENT_USER, &self.subkey);
            // Remove other test values (e.g. GlobalFlag) before deleting the key.
            let subkey_w = wide(&self.subkey);
            unsafe {
                let _ = windows::Win32::System::Registry::RegDeleteTreeW(
                    HKEY_CURRENT_USER,
                    windows::core::PCWSTR(subkey_w.as_ptr()),
                );
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, windows::core::PCWSTR(subkey_w.as_ptr()));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn backup_creation_refuses_overwrite_and_debugger_detection_is_strict() {
        let env = TestEnv::new("backupguard");
        let old = r#""C:\Old Tools\old-debugger.exe" --keep"#;
        create_backup_to(&env.backup, Some(old)).unwrap();
        let first = std::fs::read_to_string(&env.backup).unwrap();
        let err = create_backup_to(&env.backup, Some(r#""C:\demo\win-taskmgr.exe""#))
            .expect_err("existing backup must not be overwritten");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), first);
        assert_eq!(
            read_backup_state(&env.backup).unwrap(),
            Some(Backup {
                existed: true,
                debugger: old.to_string()
            })
        );

        assert!(debugger_points_to_taskmgr(
            r#""C:\Program Files\x\win-taskmgr.exe""#
        ));
        assert!(debugger_points_to_taskmgr(
            r#""C:\x\win-taskmgr.exe" --flag"#
        ));
        assert!(debugger_points_to_taskmgr(r"C:\x\WIN-TASKMGR.EXE --flag"));
        assert!(!debugger_points_to_taskmgr(
            r#""C:\x\dbg.exe" --marker win-taskmgr.exe"#
        ));
        assert!(!debugger_points_to_taskmgr(r#""C:\x\mywin-taskmgr.exe""#));
        assert!(debugger_points_to_taskmgr(
            r#""C:\Program Files\Win Shell\win-shell.exe" taskmgr"#
        ));
        assert!(debugger_points_to_taskmgr(
            r#""C:\Program Files\Win Shell\win-shell.exe" taskmgr "C:\Windows\System32\taskmgr.exe""#
        ));
        assert!(!debugger_points_to_taskmgr(
            r#""C:\Program Files\Win Shell\win-shell.exe" files"#
        ));
        assert!(!debugger_points_to_taskmgr(
            r#""C:\Program Files\Win Shell\win-shell.exe" --marker taskmgr"#
        ));
        assert!(!debugger_points_to_taskmgr(""));
        assert!(!debugger_points_to_taskmgr("\"unterminated"));
    }

    #[test]
    fn full_install_uninstall_flow_restores_previous_state_under_hkcu() {
        // End-to-end install → uninstall flow against a throwaway HKCU key and
        // backup file, covering both "no previous debugger" and "previous
        // debugger existed" restore branches without touching HKLM.
        let env = TestEnv::new("flow");
        let target = Path::new(r"C:\demo\win-taskmgr.exe");
        let target_quoted = quote_path(target);

        // Branch 1: no previous value.
        assert!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .is_none()
        );
        do_install(HKEY_CURRENT_USER, &env.subkey, target, &env.backup).unwrap();
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(target_quoted.as_str())
        );
        assert_eq!(
            read_backup_state(&env.backup).unwrap(),
            Some(Backup {
                existed: false,
                debugger: String::new()
            })
        );
        // Repeating install while the backup exists must refuse and keep the
        // original backup content untouched.
        let backup_before = std::fs::read_to_string(&env.backup).unwrap();
        let err = do_install(HKEY_CURRENT_USER, &env.subkey, target, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("备份文件已存在")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), backup_before);
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(target_quoted.as_str())
        );
        do_uninstall(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap();
        assert!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .is_none()
        );
        assert!(!env.backup.exists());

        // Branch 2: a previous debugger existed and must be restored verbatim.
        let old = r#""C:\Old Tools\old-debugger.exe" --keep"#;
        write_debugger_to(HKEY_CURRENT_USER, &env.subkey, old).unwrap();
        do_install(HKEY_CURRENT_USER, &env.subkey, target, &env.backup).unwrap();
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(target_quoted.as_str())
        );
        assert_eq!(
            read_backup_state(&env.backup).unwrap(),
            Some(Backup {
                existed: true,
                debugger: old.to_string()
            })
        );
        do_uninstall(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap();
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(old)
        );
        assert!(!env.backup.exists());
    }

    #[test]
    fn uninstall_and_install_refuse_unsafe_states_under_hkcu() {
        let env = TestEnv::new("guards");
        let target = Path::new(r"C:\demo\win-taskmgr.exe");
        let foreign = r#""C:\ThirdParty\debugger.exe" --watch"#;
        write_debugger_to(HKEY_CURRENT_USER, &env.subkey, foreign).unwrap();

        // Corrupted backup: abort, preserve both registry and backup file.
        let corrupted = "debugger_existed=2\ndebugger=\n";
        std::fs::write(&env.backup, corrupted).unwrap();
        let err = do_uninstall(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("损坏")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), corrupted);
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(foreign)
        );

        // Missing backup + third-party Debugger: must not delete it. Also
        // install must not overwrite that third-party state with our target.
        std::fs::remove_file(&env.backup).unwrap();
        let err = do_uninstall(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("其他程序")),
            "{err:?}"
        );
        assert!(!env.backup.exists());
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(foreign)
        );

        // Install with a corrupted existing backup must refuse before writing.
        std::fs::write(&env.backup, corrupted).unwrap();
        let err = do_install(HKEY_CURRENT_USER, &env.subkey, target, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("备份文件已存在")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), corrupted);
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(foreign)
        );

        // Missing backup + Debugger already pointing to win-taskmgr: install
        // must refuse (otherwise it would save our own path as the "original"
        // backup); uninstall may safely remove the takeover value.
        std::fs::remove_file(&env.backup).unwrap();
        write_debugger_to(
            HKEY_CURRENT_USER,
            &env.subkey,
            r#""C:\Old\win-taskmgr.exe""#,
        )
        .unwrap();
        let err = do_install(HKEY_CURRENT_USER, &env.subkey, target, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("原始备份不存在")),
            "{err:?}"
        );
        assert!(!env.backup.exists());
        assert_eq!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .as_deref(),
            Some(r#""C:\Old\win-taskmgr.exe""#)
        );
        let message = do_uninstall(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap();
        assert!(message.contains("已删除该接管值"), "{message}");
        assert!(
            read_debugger_from(HKEY_CURRENT_USER, &env.subkey)
                .unwrap()
                .is_none()
        );
        assert!(!env.backup.exists());
    }
}
