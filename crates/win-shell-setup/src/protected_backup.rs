//! Resolves the ACL-protected shell backup written by the installer.
//!
//! The installer migrates `%LOCALAPPDATA%\win-shell-rs\shell-backup.txt` to
//! `%ProgramData%\WinShell-RS\backups\<hash-of-state-dir>\shell-backup.txt`
//! with an admin-owned protected DACL and removes the legacy copy. Consumers
//! that restore in production (`win-shell-install uninstall` and the watchdog)
//! must therefore prefer the protected copy, while still accepting the legacy
//! layout left by older versions.

use std::ffi::c_void;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramData, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
};
use windows::core::{GUID, PCWSTR, PWSTR};

const BACKUP_DIR_NAME: &str = "WinShell-RS";
const BACKUPS_SUBDIR: &str = "backups";
const SHELL_BACKUP_FILE: &str = "shell-backup.txt";
const MAX_BACKUP_FILE_BYTES: u64 = 1024 * 1024;

fn known_folder(folder_id: &GUID) -> Option<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(folder_id, KNOWN_FOLDER_FLAG(0), None) }.ok()?;
    let text = unsafe { raw.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(raw.0 as *const c_void)) };
    text.map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn known_local_app_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData)
}

fn known_program_data() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_ProgramData).ok_or_else(|| {
        win_locale::tr("无法确定系统 ProgramData 目录：KnownFolder 不可用").to_string()
    })
}

/// Must match the installer's `default_state_dir()` so the scope hash matches.
pub fn default_state_dir() -> PathBuf {
    known_local_app_data()
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir)
        .join("win-shell-rs")
}

/// Same SHA-256 scope key algorithm as the installer's `backup_scope_key`.
pub fn backup_scope_key(state_dir: &Path) -> String {
    let normalized = std::path::absolute(state_dir)
        .unwrap_or_else(|_| state_dir.to_path_buf())
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let mut key = String::with_capacity(16);
    for byte in &digest[..8] {
        key.push_str(&format!("{byte:02x}"));
    }
    key
}

pub fn protected_shell_backup_path_for_state_dir(state_dir: &Path, program_data: &Path) -> PathBuf {
    program_data
        .join(BACKUP_DIR_NAME)
        .join(BACKUPS_SUBDIR)
        .join(backup_scope_key(state_dir))
        .join(SHELL_BACKUP_FILE)
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn path_owner_sid_string(path: &Path) -> Result<String, String> {
    let path_w = wide_path(path);
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let rc = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            &mut descriptor,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(win_locale::tr_format!(
            "读取备份目录所有者失败（Win32 错误 {}）：{}",
            rc.0,
            path.display()
        ));
    }
    let mut text = PWSTR::null();
    let converted = unsafe { ConvertSidToStringSidW(owner, &mut text) };
    let result = match converted {
        Ok(()) => unsafe { text.to_string() }
            .map_err(|err| win_locale::tr_format!("解析备份目录所有者 SID 失败：{err}")),
        Err(err) => Err(win_locale::tr_format!("转换备份目录所有者 SID 失败：{err}")),
    };
    if !text.0.is_null() {
        unsafe { CoTaskMemFree(Some(text.0 as *const c_void)) };
    }
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    result
}

fn owner_is_trusted(sid: &str) -> bool {
    sid == "S-1-5-18" || sid == "S-1-5-32-544"
}

fn check_existing_dir(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || !meta.is_dir() {
                return Err(win_locale::tr_format!(
                    "保护备份路径不是普通目录（可能是符号链接或重解析点），已拒绝：{}",
                    path.display()
                ));
            }
            let owner = path_owner_sid_string(path)?;
            if !owner_is_trusted(&owner) {
                return Err(win_locale::tr_format!(
                    "保护备份目录 {} 的所有者不是管理员（{owner}），可能被预先创建，已拒绝使用",
                    path.display()
                ));
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(win_locale::tr_format!(
            "检查保护备份目录 {} 失败：{err}",
            path.display()
        )),
    }
}

fn check_existing_backup_file(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || !meta.is_file() {
                return Err(win_locale::tr_format!(
                    "备份路径不是普通文件（可能是符号链接或重解析点），已拒绝：{}",
                    path.display()
                ));
            }
            if meta.len() > MAX_BACKUP_FILE_BYTES {
                return Err(win_locale::tr_format!(
                    "备份文件大小异常（{} 字节），已拒绝：{}",
                    meta.len(),
                    path.display()
                ));
            }
            let owner = path_owner_sid_string(path)?;
            if !owner_is_trusted(&owner) {
                return Err(win_locale::tr_format!(
                    "保护备份目录 {} 的所有者不是管理员（{owner}），可能被预先创建，已拒绝使用",
                    path.display()
                ));
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(win_locale::tr_format!(
            "检查旧版备份文件 {} 失败：{err}",
            path.display()
        )),
    }
}

/// Resolves the backup used for a real production restore without `--backup`:
/// a valid ACL-protected ProgramData backup wins; if no protected layout
/// exists yet (pre-migration installs), returns the legacy LOCALAPPDATA path.
/// Existing but untrusted/tampered protected paths fail closed.
pub fn resolve_production_restore_backup_path() -> Result<PathBuf, String> {
    let program_data = known_program_data()?;
    let state_dir = default_state_dir();
    resolve_production_restore_backup_path_in(&program_data, &state_dir)
}

fn resolve_production_restore_backup_path_in(
    program_data: &Path,
    state_dir: &Path,
) -> Result<PathBuf, String> {
    let legacy = state_dir.join(SHELL_BACKUP_FILE);
    let base = program_data.join(BACKUP_DIR_NAME);
    if !check_existing_dir(&base)? {
        return Ok(legacy);
    }
    let backups = base.join(BACKUPS_SUBDIR);
    if !check_existing_dir(&backups)? {
        return Ok(legacy);
    }
    let scope_dir = backups.join(backup_scope_key(state_dir));
    if !check_existing_dir(&scope_dir)? {
        return Ok(legacy);
    }
    let protected = scope_dir.join(SHELL_BACKUP_FILE);
    if check_existing_backup_file(&protected)? {
        Ok(protected)
    } else {
        Ok(legacy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_key_and_path_match_installer_layout() {
        let state = Path::new(r"C:\Users\Example\AppData\Local\win-shell-rs");
        let program_data = Path::new(r"C:\ProgramData");
        let key = backup_scope_key(state);
        assert_eq!(key.len(), 16);
        assert!(
            key.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(
            protected_shell_backup_path_for_state_dir(state, program_data),
            program_data
                .join("WinShell-RS")
                .join("backups")
                .join(&key)
                .join("shell-backup.txt")
        );
        assert_eq!(backup_scope_key(state), backup_scope_key(state));
    }

    #[test]
    fn only_administrators_and_system_owners_are_trusted() {
        assert!(owner_is_trusted("S-1-5-18"));
        assert!(owner_is_trusted("S-1-5-32-544"));
        assert!(!owner_is_trusted("S-1-5-21-1000-1001"));
        assert!(!owner_is_trusted(""));
    }

    #[test]
    fn missing_protected_tree_falls_back_to_legacy_path() {
        let root = std::env::temp_dir().join(format!(
            "winshell-protected-backup-missing-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let program_data = root.join("program-data");
        let state_dir = root.join("state");
        fs::create_dir_all(&program_data).unwrap();
        fs::create_dir_all(&state_dir).unwrap();
        assert_eq!(
            resolve_production_restore_backup_path_in(&program_data, &state_dir).unwrap(),
            state_dir.join(SHELL_BACKUP_FILE)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn untrusted_precreated_backup_directory_is_rejected() {
        let root = std::env::temp_dir().join(format!(
            "winshell-protected-backup-tamper-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let program_data = root.join("program-data");
        let state_dir = root.join("state");
        let scope_dir = program_data
            .join(BACKUP_DIR_NAME)
            .join(BACKUPS_SUBDIR)
            .join(backup_scope_key(&state_dir));
        fs::create_dir_all(&scope_dir).unwrap();
        let created_owner = path_owner_sid_string(&scope_dir).unwrap();
        if !owner_is_trusted(&created_owner) {
            // A directory pre-created by the current non-elevated user must be
            // refused instead of silently falling back to a weaker path.
            let error =
                resolve_production_restore_backup_path_in(&program_data, &state_dir).unwrap_err();
            assert!(error.contains("所有者不是管理员"));
        }
        let _ = fs::remove_dir_all(&root);
    }
}
