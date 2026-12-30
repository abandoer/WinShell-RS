//! Per-user Task Manager takeover helper.
//!
//! Redirects the current user's `App Paths\taskmgr.exe` to a sibling
//! `win-taskmgr-launcher.exe` copy of `win-shell-launcher.exe` (the file name
//! selects `win-shell.exe taskmgr` without needing command-line flags), while
//! saving the previous per-user value so `uninstall` can restore it. Legacy
//! HKLM Image File Execution Options backups from older versions are still
//! restored on `uninstall`, and a stale WinShell-owned global IFEO value is
//! cleaned up instead of being recreated.
//!
//! Usage:
//!   win-taskmgr-install status
//!   win-taskmgr-install install [path\to\win-shell.exe]
//!   win-taskmgr-install uninstall
//!
//! Only legacy IFEO cleanup may require elevation; normal per-user takeover
//! writes only HKCU and files next to `win-shell.exe`.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_CREATE_SUB_KEY, KEY_READ, KEY_SET_VALUE,
    REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW,
    RegSetValueExW,
};

const IFEO_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
const APP_PATH_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\taskmgr.exe";
const IFEO_VALUE_NAME: &str = "Debugger";
const TASKMGR_BACKUP_HEADER_V2: &str = "WINSHELL_TASKMGR_BACKUP_V2";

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

fn read_sz_from(root: HKEY, subkey: &str, value_name: &str) -> Result<Option<String>, u32> {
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
    let name_w = wide(value_name);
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
    if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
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

fn write_sz_to(root: HKEY, subkey: &str, value_name: &str, value: &str) -> Result<(), u32> {
    let key = ensure_writable_key(root, subkey)?;
    let name_w = wide(value_name);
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
fn delete_value_from(root: HKEY, subkey: &str, value_name: &str) -> Result<bool, u32> {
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
    let name_w = wide(value_name);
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
/// `RegDeleteKeyW` alone would delete sibling values together with the key, so
/// check counts first.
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
enum Backup {
    Legacy { existed: bool, debugger: String },
    PerUser { existed: bool, app_path: String },
}

fn encode_backup(backup: &Backup) -> String {
    match backup {
        Backup::Legacy { existed, debugger } => format!(
            "debugger_existed={}\ndebugger={debugger}\n",
            if *existed { 1 } else { 0 }
        ),
        Backup::PerUser { existed, app_path } => format!(
            "{TASKMGR_BACKUP_HEADER_V2}\napp_path_existed={}\napp_path={app_path}\n",
            if *existed { 1 } else { 0 }
        ),
    }
}

/// Strict parser for the backup file. A corrupted file must never be mistaken
/// for "no previous setting" (which would delete a third-party value).
fn parse_backup(text: &str) -> Option<Backup> {
    let lines: Vec<&str> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.is_empty())
        .collect();
    if lines.first().copied() == Some(TASKMGR_BACKUP_HEADER_V2) {
        if lines.len() != 3 {
            return None;
        }
        let existed = match lines[1] {
            "app_path_existed=1" => true,
            "app_path_existed=0" => false,
            _ => return None,
        };
        let app_path = lines[2].strip_prefix("app_path=")?;
        if existed && app_path.is_empty() {
            return None;
        }
        if !existed && !app_path.is_empty() {
            return None;
        }
        return Some(Backup::PerUser {
            existed,
            app_path: app_path.to_string(),
        });
    }
    let mut existed: Option<bool> = None;
    let mut debugger: Option<String> = None;
    for line in lines {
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
    if existed && debugger.is_empty() {
        return None;
    }
    if !existed && !debugger.is_empty() {
        return None;
    }
    Some(Backup::Legacy { existed, debugger })
}

/// Atomically creates a brand-new backup file. Refuses to overwrite an existing
/// file so a repeated `install` can never replace the original Windows state
/// with the path of our own takeover.
fn create_backup_to(path: &Path, backup: &Backup) -> std::io::Result<()> {
    let saved_value = match backup {
        Backup::Legacy { debugger, .. } => debugger,
        Backup::PerUser { app_path, .. } => app_path,
    };
    if saved_value.contains('\n') || saved_value.contains('\r') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            win_locale::tr("原注册表值包含换行符，无法安全编码到备份文件"),
        ));
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let text = encode_backup(backup);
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
            None => Err(win_locale::tr_format!(
                "备份文件存在但内容已损坏或格式不符（{}）；已中止，未修改注册表，也未删除备份文件。",
                path.display()
            )),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(win_locale::tr_format!(
            "无法读取备份文件（{}）：{}；已中止，未修改注册表，也未删除备份文件。",
            path.display(),
            err
        )),
    }
}

fn ensure_backup_absent(path: &Path) -> Result<(), OpError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(OpError::Refused(win_locale::tr_format!(
            "备份文件已存在（{}）。可能已经安装过，或上次恢复未完成；为避免覆盖原始备份，已中止安装，未修改系统设置。请先运行 uninstall 恢复。",
            path.display()
        ))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(OpError::Refused(win_locale::tr_format!(
            "无法检查备份文件（{}）：{}；已中止安装，未修改系统设置。",
            path.display(),
            err
        ))),
    }
}

fn app_path_points_to_launcher(value: &str) -> bool {
    let trimmed = value.trim().trim_matches('"');
    Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("win-taskmgr-launcher.exe"))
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

fn default_target_exe() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|dir| dir.join("win-shell.exe")))
        .unwrap_or_else(|| PathBuf::from("win-shell.exe"))
}

fn launcher_path_for(target_exe: &Path) -> PathBuf {
    target_exe
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("win-taskmgr-launcher.exe")
}

fn files_identical(left: &Path, right: &Path) -> Result<bool, String> {
    let left_meta = std::fs::metadata(left)
        .map_err(|err| win_locale::tr_format!("读取 {} 元数据失败：{err}", left.display()))?;
    let right_meta = std::fs::metadata(right)
        .map_err(|err| win_locale::tr_format!("读取 {} 元数据失败：{err}", right.display()))?;
    if left_meta.len() != right_meta.len() {
        return Ok(false);
    }
    let left_bytes = std::fs::read(left)
        .map_err(|err| win_locale::tr_format!("读取 {} 失败：{err}", left.display()))?;
    let right_bytes = std::fs::read(right)
        .map_err(|err| win_locale::tr_format!("读取 {} 失败：{err}", right.display()))?;
    Ok(left_bytes == right_bytes)
}

/// Copies `win-shell-launcher.exe` next to `win-shell.exe` as
/// `win-taskmgr-launcher.exe`, refusing to overwrite an unrelated file.
fn install_launcher_copy(target_exe: &Path) -> Result<PathBuf, String> {
    let dir = target_exe.parent().unwrap_or_else(|| Path::new("."));
    let source = dir.join("win-shell-launcher.exe");
    let source_meta = std::fs::metadata(&source).map_err(|err| {
        win_locale::tr_format!(
            "缺少 win-shell-launcher.exe（{}）：{err}；请先安装任务管理器或桌面外壳组件",
            source.display()
        )
    })?;
    if !source_meta.is_file() {
        return Err(win_locale::tr_format!(
            "任务管理器入口来源不是普通文件：{}",
            source.display()
        ));
    }
    let dest = launcher_path_for(target_exe);
    match std::fs::metadata(&dest) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(win_locale::tr_format!(
                    "任务管理器入口目标已存在且不是普通文件：{}",
                    dest.display()
                ));
            }
            if files_identical(&source, &dest)? {
                return Ok(dest);
            }
            return Err(win_locale::tr_format!(
                "目标目录已存在内容不同的 {}，无法安全写入任务管理器入口；请先移除该文件后重试",
                dest.display()
            ));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(win_locale::tr_format!(
                "检查任务管理器入口目标 {} 失败：{err}",
                dest.display()
            ));
        }
    }
    let temp = dir.join(format!(
        ".win-taskmgr-launcher.exe.{}.tmp",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&temp);
    if let Err(err) = std::fs::copy(&source, &temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(win_locale::tr_format!("复制任务管理器入口失败：{err}"));
    }
    if let Err(err) = std::fs::rename(&temp, &dest) {
        let _ = std::fs::remove_file(&temp);
        return Err(win_locale::tr_format!(
            "写入任务管理器入口 {} 失败：{err}",
            dest.display()
        ));
    }
    Ok(dest)
}

fn remove_launcher_copy_from_value(value: &str) -> Result<bool, String> {
    if !app_path_points_to_launcher(value) {
        return Ok(false);
    }
    let path = PathBuf::from(value.trim().trim_matches('"'));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(err) => Err(win_locale::tr_format!(
            "注册表已恢复，但删除旧任务管理器入口 {} 失败：{err}",
            path.display()
        )),
    }
}

/// Removes a leftover WinShell-owned HKLM IFEO `Debugger` value from older
/// versions. Foreign debuggers are left untouched and reported as Ok(false).
fn cleanup_stale_global_ifeo() -> Result<bool, String> {
    let value = match read_sz_from(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, IFEO_VALUE_NAME) {
        Ok(Some(value)) => value,
        Ok(None) => return Ok(false),
        Err(13) => return Ok(false),
        Err(code) => {
            return Err(win_locale::tr_format!(
                "读取旧版任务管理器全机 IFEO 设置失败（Win32 错误 {code}）"
            ));
        }
    };
    if !debugger_points_to_taskmgr(&value) {
        return Ok(false);
    }
    delete_value_from(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, IFEO_VALUE_NAME).map_err(|code| {
        win_locale::tr_format!("清理旧版任务管理器全机 IFEO 失败（Win32 错误 {code}）")
    })?;
    delete_if_empty(HKEY_LOCAL_MACHINE, IFEO_SUBKEY);
    Ok(true)
}

fn print_status() {
    println!(
        "{}",
        win_locale::tr_format!("按用户 App Paths 注册表路径: HKCU\\{}", APP_PATH_SUBKEY)
    );
    let mut points_to_ours = false;
    match read_sz_from(HKEY_CURRENT_USER, APP_PATH_SUBKEY, "") {
        Ok(Some(value)) => {
            println!("{}", win_locale::tr_format!("当前 App Paths: {}", value));
            points_to_ours = app_path_points_to_launcher(&value);
            println!(
                "{}",
                win_locale::tr_format!(
                    "是否指向 win-taskmgr-launcher: {}",
                    if points_to_ours {
                        win_locale::tr("是")
                    } else {
                        win_locale::tr("否（可能是其他程序）")
                    }
                )
            );
        }
        Ok(None) => println!(
            "{}",
            win_locale::tr_format!("当前 App Paths: （未设置，taskmgr.exe 使用系统默认）")
        ),
        Err(code) => println!(
            "{}",
            win_locale::tr_format!("读取 App Paths 失败: Win32 错误 {}", code)
        ),
    }
    println!(
        "{}",
        win_locale::tr_format!("旧版全机 IFEO 注册表路径: HKLM\\{}", IFEO_SUBKEY)
    );
    match read_sz_from(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, IFEO_VALUE_NAME) {
        Ok(Some(value)) => {
            println!("{}", win_locale::tr_format!("当前旧版 Debugger: {}", value));
            if debugger_points_to_taskmgr(&value) {
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "警告：仍存在指向 WinShell 的旧版全机 IFEO，运行 install/uninstall 可清理。"
                    )
                );
            }
        }
        Ok(None) => println!(
            "{}",
            win_locale::tr_format!("当前旧版 Debugger: （未设置）")
        ),
        Err(13) => println!(
            "{}",
            win_locale::tr_format!("当前旧版 Debugger: （非字符串值，已忽略）")
        ),
        Err(code) => println!(
            "{}",
            win_locale::tr_format!("读取旧版 Debugger 失败: Win32 错误 {}", code)
        ),
    }
    let backup = backup_path();
    match read_backup_state(&backup) {
        Ok(Some(Backup::PerUser { existed, app_path })) if existed => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "备份文件: {}（原 App Paths = {}）",
                    backup.display(),
                    app_path
                )
            );
        }
        Ok(Some(Backup::PerUser { .. })) => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "备份文件: {}（原状态：未设置 App Paths）",
                    backup.display()
                )
            );
        }
        Ok(Some(Backup::Legacy { existed, debugger })) if existed => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "备份文件: {}（旧版 IFEO 备份，原 Debugger = {}）",
                    backup.display(),
                    debugger
                )
            );
        }
        Ok(Some(Backup::Legacy { .. })) => {
            println!(
                "{}",
                win_locale::tr_format!(
                    "备份文件: {}（旧版 IFEO 备份，原状态：未设置 Debugger）",
                    backup.display()
                )
            );
        }
        Ok(None) => {
            println!(
                "{}",
                win_locale::tr_format!("备份文件: {}（不存在）", backup.display())
            );
            if points_to_ours {
                println!(
                    "{}",
                    win_locale::tr_format!(
                        "警告：当前 App Paths 指向 win-taskmgr-launcher，但原始备份不存在；uninstall 将拒绝自动删除无法确认来源的值。"
                    )
                );
            }
        }
        Err(message) => {
            println!(
                "{}",
                win_locale::tr_format!("备份文件: {}（不可用：{}）", backup.display(), message)
            );
        }
    }
    let target = default_target_exe();
    let launcher_source = target
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("win-shell-launcher.exe");
    println!(
        "{}",
        win_locale::tr_format!(
            "默认目标 exe: {}（{}），launcher: {}（{}）",
            target.display(),
            if target.exists() {
                win_locale::tr("存在")
            } else {
                win_locale::tr("不存在")
            },
            launcher_source.display(),
            if launcher_source.exists() {
                win_locale::tr("存在")
            } else {
                win_locale::tr("不存在")
            }
        )
    );
}

fn print_admin_hint(code: u32) {
    if code == 5 {
        println!(
            "{}",
            win_locale::tr_format!(
                "错误 5（拒绝访问）：请以管理员身份运行本工具（右键 → 以管理员身份运行）。"
            )
        );
    } else {
        println!("{}", win_locale::tr_format!("失败：Win32 错误 {}", code));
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

/// Generic per-user install routine (generic over registry root so tests can
/// exercise it against a throwaway HKCU key). Never overwrites an existing
/// backup and rolls the new backup/launcher back if writing App Paths fails.
fn do_install(root: HKEY, subkey: &str, target_exe: &Path, backup: &Path) -> Result<(), OpError> {
    ensure_backup_absent(backup)?;
    ensure_writable_key(root, subkey).map_err(OpError::win32)?;
    let previous = match read_sz_from(root, subkey, "") {
        Ok(v) => v,
        Err(code) => {
            delete_if_empty(root, subkey);
            return Err(OpError::win32(code));
        }
    };
    if previous.as_deref().is_some_and(app_path_points_to_launcher) {
        delete_if_empty(root, subkey);
        return Err(OpError::Refused(
            win_locale::tr("当前 App Paths 已指向 WinShell 任务管理器入口，但原始备份不存在，无法确认更早的系统状态；为避免把接管路径写入备份、导致以后无法恢复，已中止安装，未修改系统设置。").to_string(),
        ));
    }
    let saved = match previous {
        Some(value) => Backup::PerUser {
            existed: true,
            app_path: value,
        },
        None => Backup::PerUser {
            existed: false,
            app_path: String::new(),
        },
    };
    if let Err(err) = create_backup_to(backup, &saved) {
        delete_if_empty(root, subkey);
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(OpError::Refused(win_locale::tr_format!(
                "备份文件已存在（{}）。可能已经安装过，或上次恢复未完成；为避免覆盖原始备份，已中止安装，未修改系统设置。请先运行 uninstall 恢复。",
                backup.display()
            )));
        }
        return Err(OpError::Refused(win_locale::tr_format!(
            "无法写入备份文件（{}）：{}；已中止安装，未修改系统设置。",
            backup.display(),
            err
        )));
    }
    let dest = match install_launcher_copy(target_exe) {
        Ok(dest) => dest,
        Err(message) => {
            let _ = std::fs::remove_file(backup);
            return Err(OpError::Refused(win_locale::tr_format!(
                "{message}；已清理刚生成的备份文件，系统设置未变。"
            )));
        }
    };
    let dest_text = dest.to_string_lossy().into_owned();
    if let Err(code) = write_sz_to(root, subkey, "", &dest_text) {
        let _ = std::fs::remove_file(&dest);
        let cleanup_note = match std::fs::remove_file(backup) {
            Ok(()) => Some(win_locale::tr("已清理刚生成的备份文件，系统设置未变。").to_string()),
            Err(err) => Some(win_locale::tr_format!(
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

/// Generic per-user uninstall routine. A corrupted backup, or a missing backup
/// with App Paths pointing to a third-party program, aborts without changing
/// the registry or deleting the backup file.
fn do_uninstall_per_user(root: HKEY, subkey: &str, backup: &Path) -> Result<String, OpError> {
    let saved = match read_backup_state(backup).map_err(OpError::Refused)? {
        Some(Backup::PerUser { existed, app_path }) => Some((existed, app_path)),
        Some(Backup::Legacy { .. }) => {
            return Err(OpError::Refused(
                win_locale::tr("备份文件是旧版任务管理器 IFEO 格式；请运行 `win-taskmgr-install uninstall` 以恢复旧版全机设置。").to_string(),
            ));
        }
        None => None,
    };
    let current = read_sz_from(root, subkey, "").map_err(OpError::win32)?;
    let restored_desc;
    if let Some((existed, app_path)) = saved {
        if existed {
            write_sz_to(root, subkey, "", &app_path).map_err(OpError::win32)?;
            restored_desc = win_locale::tr_format!("已恢复原 App Paths 值: {}", app_path);
        } else {
            delete_value_from(root, subkey, "").map_err(OpError::win32)?;
            restored_desc = win_locale::tr("已删除 App Paths 值（原状态：未设置）。").to_string();
        }
        delete_if_empty(root, subkey);
    } else {
        match current.as_deref() {
            None => {
                delete_if_empty(root, subkey);
                return Ok(win_locale::tr(
                    "未找到备份文件，当前也未设置 App Paths；无需恢复，taskmgr.exe 保持系统默认。",
                )
                .to_string());
            }
            Some(value) if app_path_points_to_launcher(value) => {
                delete_value_from(root, subkey, "").map_err(OpError::win32)?;
                delete_if_empty(root, subkey);
                restored_desc = win_locale::tr_format!(
                    "未找到备份文件；当前 App Paths 指向 win-taskmgr-launcher（{}），已删除该接管值。",
                    value
                );
            }
            Some(value) => {
                return Err(OpError::Refused(win_locale::tr_format!(
                    "未找到备份文件，且当前 App Paths 指向其他程序（{}）；为避免误删第三方设置，已中止，注册表和备份均未修改。",
                    value
                )));
            }
        }
    }
    if let Some(value) = current.as_deref()
        && let Err(message) = remove_launcher_copy_from_value(value)
    {
        return Err(OpError::Refused(format!("{restored_desc}\n{message}")));
    }
    match std::fs::remove_file(backup) {
        Ok(()) => Ok(win_locale::tr_format!(
            "{}\n已移除备份文件；taskmgr.exe 将回到系统默认任务管理器。",
            restored_desc
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(win_locale::tr_format!(
            "{}\n备份文件本来就不存在；taskmgr.exe 将回到系统默认任务管理器。",
            restored_desc
        )),
        Err(err) => Err(OpError::Refused(win_locale::tr_format!(
            "{}\n注册表已恢复，但备份文件删除失败（{}）：{}。请重试 uninstall 或手动删除该备份文件。",
            restored_desc,
            backup.display(),
            err
        ))),
    }
}

/// Restores a legacy pre-0.3.6 `Debugger` backup (generic root so tests can
/// exercise restoration under a throwaway HKCU key).
fn do_uninstall_legacy(
    root: HKEY,
    subkey: &str,
    backup: &Path,
    existed: bool,
    debugger: &str,
) -> Result<String, OpError> {
    let restored_desc = if existed {
        write_sz_to(root, subkey, IFEO_VALUE_NAME, debugger).map_err(OpError::win32)?;
        win_locale::tr_format!("已恢复原 Debugger 值: {}", debugger)
    } else {
        delete_value_from(root, subkey, IFEO_VALUE_NAME).map_err(OpError::win32)?;
        win_locale::tr("已删除 Debugger 值（原状态：未设置）。").to_string()
    };
    delete_if_empty(root, subkey);
    match std::fs::remove_file(backup) {
        Ok(()) => Ok(win_locale::tr_format!(
            "{}\n已移除旧版 IFEO 备份文件；taskmgr.exe 回到系统原版。",
            restored_desc
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(win_locale::tr_format!(
            "{}\n旧版 IFEO 备份文件本来就不存在。",
            restored_desc
        )),
        Err(err) => Err(OpError::Refused(win_locale::tr_format!(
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
        println!(
            "{}",
            win_locale::tr_format!("目标 win-shell.exe 不存在: {}", target.display())
        );
        return 1;
    }
    if !target.is_file() {
        println!(
            "{}",
            win_locale::tr_format!("目标不是可执行文件: {}", target.display())
        );
        return 1;
    }
    let target = std::fs::canonicalize(&target).unwrap_or(target);
    if let Err(message) = cleanup_stale_global_ifeo() {
        println!(
            "{}",
            win_locale::tr_format!(
                "{}；请以管理员身份运行本工具清理旧版全机 IFEO 后重试。",
                message
            )
        );
        return 1;
    }
    let backup = backup_path();
    match do_install(HKEY_CURRENT_USER, APP_PATH_SUBKEY, &target, &backup) {
        Ok(()) => {
            println!(
                "{}",
                win_locale::tr_format!("已保存原状态备份: {}", backup.display())
            );
            println!(
                "{}",
                win_locale::tr_format!(
                    "已设置按用户 App Paths = {}",
                    launcher_path_for(&target).display()
                )
            );
            println!(
                "{}",
                win_locale::tr_format!(
                    "现在当前用户通过开始菜单、运行或 ShellExecute 打开 taskmgr.exe 将启动 {} taskmgr。",
                    target.display()
                )
            );
            println!(
                "{}",
                win_locale::tr_format!("恢复默认：运行 `win-taskmgr-install uninstall`。")
            );
            0
        }
        Err(err) => {
            print_op_error(&err);
            1
        }
    }
}

fn uninstall() -> i32 {
    let backup = backup_path();
    match read_backup_state(&backup) {
        Err(message) => {
            println!("{}", message);
            1
        }
        Ok(Some(Backup::Legacy { existed, debugger })) => {
            match do_uninstall_legacy(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, &backup, existed, &debugger)
            {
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
        Ok(Some(Backup::PerUser { .. })) => {
            match do_uninstall_per_user(HKEY_CURRENT_USER, APP_PATH_SUBKEY, &backup) {
                Ok(message) => {
                    println!("{}", message);
                    if let Err(err) = cleanup_stale_global_ifeo() {
                        println!(
                            "{}",
                            win_locale::tr_format!(
                                "提示：{}；请以管理员身份重试清理旧版全机 IFEO。",
                                err
                            )
                        );
                        return 1;
                    }
                    0
                }
                Err(err) => {
                    print_op_error(&err);
                    1
                }
            }
        }
        Ok(None) => {
            let app_path = match read_sz_from(HKEY_CURRENT_USER, APP_PATH_SUBKEY, "") {
                Ok(v) => v,
                Err(code) => {
                    print_admin_hint(code);
                    return 1;
                }
            };
            if app_path.is_some() {
                match do_uninstall_per_user(HKEY_CURRENT_USER, APP_PATH_SUBKEY, &backup) {
                    Ok(message) => {
                        println!("{}", message);
                        if let Err(err) = cleanup_stale_global_ifeo() {
                            println!(
                                "{}",
                                win_locale::tr_format!(
                                    "提示：{}；请以管理员身份重试清理旧版全机 IFEO。",
                                    err
                                )
                            );
                            return 1;
                        }
                        0
                    }
                    Err(err) => {
                        print_op_error(&err);
                        1
                    }
                }
            } else {
                // No per-user value and no backup: fall back to the old
                // no-backup legacy cleanup path for pre-0.3.6 installs.
                match read_sz_from(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, IFEO_VALUE_NAME) {
                    Ok(None) => {
                        println!(
                            "{}",
                            win_locale::tr_format!(
                                "未找到备份文件，当前也未设置 App Paths / 旧版 Debugger；无需恢复，taskmgr.exe 保持系统默认。"
                            )
                        );
                        0
                    }
                    Ok(Some(value)) if debugger_points_to_taskmgr(&value) => {
                        match delete_value_from(HKEY_LOCAL_MACHINE, IFEO_SUBKEY, IFEO_VALUE_NAME) {
                            Ok(_) => {
                                delete_if_empty(HKEY_LOCAL_MACHINE, IFEO_SUBKEY);
                                println!(
                                    "{}",
                                    win_locale::tr_format!(
                                        "未找到备份文件；当前旧版 Debugger 指向 WinShell（{}），已删除该接管值。",
                                        value
                                    )
                                );
                                0
                            }
                            Err(code) => {
                                print_admin_hint(code);
                                1
                            }
                        }
                    }
                    Ok(Some(value)) => {
                        println!(
                            "{}",
                            win_locale::tr_format!(
                                "未找到备份文件，且当前旧版 Debugger 指向其他程序（{}）；为避免误删第三方调试器设置，已中止，注册表和备份均未修改。",
                                value
                            )
                        );
                        1
                    }
                    Err(13) => {
                        println!(
                            "{}",
                            win_locale::tr_format!(
                                "未找到备份文件；旧版 Debugger 不是字符串值，已忽略。"
                            )
                        );
                        0
                    }
                    Err(code) => {
                        print_admin_hint(code);
                        1
                    }
                }
            }
        }
    }
}

fn print_usage() {
    println!("{}", win_locale::tr_format!("用法:"));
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
            println!("{}", win_locale::tr_format!("未知子命令: {}", other));
            print_usage();
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteTreeW;

    #[test]
    fn backup_text_round_trips() {
        let per_user = Backup::PerUser {
            existed: true,
            app_path: r#""C:\Program Files\Other\old-taskmgr.exe""#.to_string(),
        };
        assert_eq!(
            parse_backup(&encode_backup(&per_user)),
            Some(Backup::PerUser {
                existed: true,
                app_path: r#""C:\Program Files\Other\old-taskmgr.exe""#.to_string()
            })
        );
        let absent = Backup::PerUser {
            existed: false,
            app_path: String::new(),
        };
        assert_eq!(
            parse_backup(&encode_backup(&absent)),
            Some(Backup::PerUser {
                existed: false,
                app_path: String::new()
            })
        );
        let legacy = Backup::Legacy {
            existed: true,
            debugger: r#""C:\Old\debugger.exe" --flag"#.to_string(),
        };
        assert_eq!(
            parse_backup(&encode_backup(&legacy)),
            Some(Backup::Legacy {
                existed: true,
                debugger: r#""C:\Old\debugger.exe" --flag"#.to_string()
            })
        );
        let legacy_absent = Backup::Legacy {
            existed: false,
            debugger: String::new(),
        };
        assert_eq!(
            parse_backup(&encode_backup(&legacy_absent)),
            Some(Backup::Legacy {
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
        assert_eq!(parse_backup("debugger_existed=1\ndebugger=\n"), None);
        assert_eq!(
            parse_backup("debugger_existed=1\ndebugger=x\nextra=1\n"),
            None
        );
        assert_eq!(
            parse_backup("WINSHELL_TASKMGR_BACKUP_V2\napp_path_existed=0\napp_path=x\n"),
            None
        );
        assert_eq!(
            parse_backup("WINSHELL_TASKMGR_BACKUP_V2\napp_path_existed=1\napp_path=\n"),
            None
        );
        assert_eq!(
            parse_backup("WINSHELL_TASKMGR_BACKUP_V2\napp_path_existed=1\napp_path=x\nextra=1\n"),
            None
        );
        assert_eq!(parse_backup("WINSHELL_TASKMGR_BACKUP_V2\n"), None);
    }

    #[test]
    fn registry_round_trip_under_hkcu_test_key() {
        let subkey = format!(r"Software\win-shell-rs-selftest-{}", std::process::id());
        assert!(
            read_sz_from(HKEY_CURRENT_USER, &subkey, "")
                .unwrap()
                .is_none()
        );
        write_sz_to(
            HKEY_CURRENT_USER,
            &subkey,
            "",
            r"C:\demo\win-taskmgr-launcher.exe",
        )
        .unwrap();
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &subkey, "")
                .unwrap()
                .as_deref(),
            Some(r"C:\demo\win-taskmgr-launcher.exe")
        );
        write_sz_to(HKEY_CURRENT_USER, &subkey, "", r"C:\other.exe").unwrap();
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &subkey, "")
                .unwrap()
                .as_deref(),
            Some(r"C:\other.exe")
        );
        assert_eq!(delete_value_from(HKEY_CURRENT_USER, &subkey, ""), Ok(true));
        assert_eq!(delete_value_from(HKEY_CURRENT_USER, &subkey, ""), Ok(false));
        assert!(
            read_sz_from(HKEY_CURRENT_USER, &subkey, "")
                .unwrap()
                .is_none()
        );

        // Sibling values must keep the key alive: RegDeleteKeyW alone would
        // remove the whole key and any other values stored there.
        write_sz_to(HKEY_CURRENT_USER, &subkey, "", r"C:\x.exe").unwrap();
        {
            let key = ensure_writable_key(HKEY_CURRENT_USER, &subkey).unwrap();
            let flag_name = wide("Path");
            let value_w = wide("C:\\other");
            let flag_bytes = unsafe {
                std::slice::from_raw_parts(value_w.as_ptr() as *const u8, value_w.len() * 2)
            };
            let rc = unsafe {
                RegSetValueExW(
                    key.0,
                    windows::core::PCWSTR(flag_name.as_ptr()),
                    None,
                    REG_SZ,
                    Some(flag_bytes),
                )
            };
            assert_eq!(rc, ERROR_SUCCESS);
        }
        assert_eq!(delete_value_from(HKEY_CURRENT_USER, &subkey, ""), Ok(true));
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
        let path_name = wide("Path");
        assert_eq!(
            unsafe { RegDeleteValueW(key.0, windows::core::PCWSTR(path_name.as_ptr())) },
            ERROR_SUCCESS
        );
        drop(key);
        delete_if_empty(HKEY_CURRENT_USER, &subkey);
        delete_if_empty(HKEY_CURRENT_USER, &subkey);
    }

    #[test]
    fn launcher_and_debugger_detection_is_strict() {
        assert!(app_path_points_to_launcher(
            r"C:\Program Files\WinShell-RS\win-taskmgr-launcher.exe"
        ));
        assert!(app_path_points_to_launcher(
            "\"C:\\Win Shell\\WIN-TASKMGR-LAUNCHER.EXE\""
        ));
        assert!(!app_path_points_to_launcher(
            r"C:\Program Files\WinShell-RS\win-shell.exe"
        ));
        assert!(!app_path_points_to_launcher(""));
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
        assert_eq!(
            launcher_path_for(Path::new(r"C:\Program Files\WinShell-RS\win-shell.exe")),
            Path::new(r"C:\Program Files\WinShell-RS\win-taskmgr-launcher.exe")
        );
    }

    struct TestEnv {
        subkey: String,
        dir: PathBuf,
        target: PathBuf,
        backup: PathBuf,
    }

    impl TestEnv {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("win-shell-rs-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let target = dir.join("win-shell.exe");
            std::fs::write(&target, b"fake-shell").unwrap();
            std::fs::write(dir.join("win-shell-launcher.exe"), b"fake-launcher").unwrap();
            Self {
                subkey: format!(r"Software\win-shell-rs-{}-{}", name, std::process::id()),
                backup: dir.join("taskmgr-ifeo-backup.txt"),
                target,
                dir,
            }
        }
    }

    impl Drop for TestEnv {
        fn drop(&mut self) {
            let subkey_w = wide(&self.subkey);
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, windows::core::PCWSTR(subkey_w.as_ptr()));
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, windows::core::PCWSTR(subkey_w.as_ptr()));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn backup_creation_refuses_overwrite() {
        let env = TestEnv::new("backupguard");
        let old = Backup::PerUser {
            existed: true,
            app_path: r#""C:\Old Tools\old-taskmgr.exe""#.to_string(),
        };
        create_backup_to(&env.backup, &old).unwrap();
        let first = std::fs::read_to_string(&env.backup).unwrap();
        let newer = Backup::PerUser {
            existed: false,
            app_path: String::new(),
        };
        let err = create_backup_to(&env.backup, &newer)
            .expect_err("existing backup must not be overwritten");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), first);
        assert_eq!(read_backup_state(&env.backup).unwrap(), Some(old));
    }

    #[test]
    fn full_install_uninstall_flow_restores_previous_state_under_hkcu() {
        let env = TestEnv::new("flow");
        let launcher_alias = launcher_path_for(&env.target);
        let launcher_quoted = launcher_alias.to_string_lossy().into_owned();

        // Branch 1: no previous App Paths value.
        assert!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .is_none()
        );
        do_install(HKEY_CURRENT_USER, &env.subkey, &env.target, &env.backup).unwrap();
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(launcher_quoted.as_str())
        );
        assert!(launcher_alias.is_file());
        assert_eq!(std::fs::read(&launcher_alias).unwrap(), b"fake-launcher");
        assert_eq!(
            read_backup_state(&env.backup).unwrap(),
            Some(Backup::PerUser {
                existed: false,
                app_path: String::new()
            })
        );
        // Repeating install while the backup exists must refuse and keep the
        // original backup content untouched.
        let backup_before = std::fs::read_to_string(&env.backup).unwrap();
        let err = do_install(HKEY_CURRENT_USER, &env.subkey, &env.target, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("备份文件已存在")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), backup_before);
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(launcher_quoted.as_str())
        );
        do_uninstall_per_user(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap();
        assert!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .is_none()
        );
        assert!(!launcher_alias.exists());
        assert!(!env.backup.exists());

        // Branch 2: a previous App Paths value existed and must be restored verbatim.
        let old = r#""C:\Old Tools\old-taskmgr.exe""#;
        write_sz_to(HKEY_CURRENT_USER, &env.subkey, "", old).unwrap();
        do_install(HKEY_CURRENT_USER, &env.subkey, &env.target, &env.backup).unwrap();
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(launcher_quoted.as_str())
        );
        assert_eq!(
            read_backup_state(&env.backup).unwrap(),
            Some(Backup::PerUser {
                existed: true,
                app_path: old.to_string()
            })
        );
        do_uninstall_per_user(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap();
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(old)
        );
        assert!(!launcher_alias.exists());
        assert!(!env.backup.exists());
    }

    #[test]
    fn uninstall_and_install_refuse_unsafe_states_under_hkcu() {
        let env = TestEnv::new("guards");
        let foreign = r#""C:\ThirdParty\other-launcher.exe""#;
        write_sz_to(HKEY_CURRENT_USER, &env.subkey, "", foreign).unwrap();

        // Corrupted backup: abort, preserve both registry and backup file.
        let corrupted = "debugger_existed=2\ndebugger=\n";
        std::fs::write(&env.backup, corrupted).unwrap();
        let err = do_uninstall_per_user(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("损坏")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), corrupted);
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(foreign)
        );

        // Missing backup + third-party App Paths: must not delete it. Also
        // install must not overwrite that third-party state with our target.
        std::fs::remove_file(&env.backup).unwrap();
        let err = do_uninstall_per_user(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("其他程序")),
            "{err:?}"
        );
        assert!(!env.backup.exists());
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(foreign)
        );

        // Install with a corrupted existing backup must refuse before writing.
        std::fs::write(&env.backup, corrupted).unwrap();
        let err = do_install(HKEY_CURRENT_USER, &env.subkey, &env.target, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("备份文件已存在")),
            "{err:?}"
        );
        assert_eq!(std::fs::read_to_string(&env.backup).unwrap(), corrupted);
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(foreign)
        );

        // Missing backup + App Paths already pointing to our launcher: install
        // must refuse (otherwise it would save our own path as the "original"
        // backup); uninstall may safely remove the takeover value.
        std::fs::remove_file(&env.backup).unwrap();
        let launcher_alias = launcher_path_for(&env.target);
        std::fs::write(&launcher_alias, b"fake-launcher").unwrap();
        let own = launcher_alias.to_string_lossy().into_owned();
        write_sz_to(HKEY_CURRENT_USER, &env.subkey, "", &own).unwrap();
        let err = do_install(HKEY_CURRENT_USER, &env.subkey, &env.target, &env.backup).unwrap_err();
        assert!(
            matches!(err, OpError::Refused(ref m) if m.contains("原始备份不存在")),
            "{err:?}"
        );
        assert!(!env.backup.exists());
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .as_deref(),
            Some(own.as_str())
        );
        let message = do_uninstall_per_user(HKEY_CURRENT_USER, &env.subkey, &env.backup).unwrap();
        assert!(message.contains("已删除该接管值"), "{message}");
        assert!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, "")
                .unwrap()
                .is_none()
        );
        assert!(!launcher_alias.exists());
        assert!(!env.backup.exists());
    }

    #[test]
    fn legacy_backup_restores_debugger_and_rejects_per_user_format_under_hkcu() {
        let env = TestEnv::new("legacy");
        let old = r#""C:\Old Tools\old-debugger.exe" --keep"#;
        write_sz_to(HKEY_CURRENT_USER, &env.subkey, IFEO_VALUE_NAME, old).unwrap();
        match do_uninstall_legacy(HKEY_CURRENT_USER, &env.subkey, &env.backup, true, old) {
            Ok(message) => assert!(message.contains("已恢复原 Debugger"), "{message}"),
            Err(err) => panic!("unexpected legacy restore error: {err:?}"),
        }
        assert_eq!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, IFEO_VALUE_NAME)
                .unwrap()
                .as_deref(),
            Some(old)
        );
        write_sz_to(
            HKEY_CURRENT_USER,
            &env.subkey,
            IFEO_VALUE_NAME,
            r#""C:\Old\win-taskmgr.exe""#,
        )
        .unwrap();
        do_uninstall_legacy(HKEY_CURRENT_USER, &env.subkey, &env.backup, false, "").unwrap();
        assert!(
            read_sz_from(HKEY_CURRENT_USER, &env.subkey, IFEO_VALUE_NAME)
                .unwrap()
                .is_none()
        );
    }
}
