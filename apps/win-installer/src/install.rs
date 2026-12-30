//! Installation engine: validation, payload extraction, atomic file writes and
//! cleanup of legacy Explorer `.lnk` shortcuts from older installer versions.
//! New installs intentionally create no Desktop/Start Menu shortcuts: WinShell
//! components act as the system shell itself instead of extra app icons.

use std::ffi::{OsStr, c_void};
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, CSIDL_DESKTOPDIRECTORY, CSIDL_PROGRAMS,
    IShellLinkW, SHBrowseForFolderW, SHGetFolderPathW, SHGetPathFromIDListW, SLGP_RAWPATH,
    ShellLink,
};
use windows::core::{Interface, PCWSTR, PWSTR};

use crate::components::{ComponentId, needed_files};
use crate::payload;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallSummary {
    pub install_dir: PathBuf,
    pub components: Vec<ComponentId>,
    pub files: Vec<String>,
    /// Number of shortcuts left by an older installer that were removed.
    pub removed_legacy_shortcuts: usize,
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn wide_str(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Expands `%VAR%` references (for example `%LOCALAPPDATA%`) without invoking a shell.
pub fn expand_env_placeholders(raw: &str) -> String {
    let mut result = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        result.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            result.push_str(&rest[start..]);
            return result;
        };
        let name = &after[..end];
        if !name.is_empty()
            && let Ok(value) = std::env::var(name)
        {
            result.push_str(&value);
            rest = &after[end + 1..];
        } else {
            result.push('%');
            result.push_str(name);
            result.push('%');
            rest = &after[end + 1..];
        }
    }
    result.push_str(rest);
    result
}

/// Normalizes and validates a user-entered install directory.
pub fn resolve_install_dir(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(win_locale::tr("安装目录不能为空").to_string());
    }
    let expanded = expand_env_placeholders(trimmed);
    let path = PathBuf::from(expanded);
    if !path.is_absolute() {
        return Err(win_locale::tr(
            "安装目录必须是绝对路径（例如 C:\\Users\\name\\AppData\\Local\\Programs\\WinShell-RS）",
        )
        .to_string());
    }
    if path
        .components()
        .any(|component| component.as_os_str() == "..")
    {
        return Err(win_locale::tr("安装目录不能包含 ..").to_string());
    }
    Ok(path)
}

pub fn default_install_dir() -> PathBuf {
    match std::env::var("LOCALAPPDATA") {
        Ok(local) if !local.trim().is_empty() => {
            PathBuf::from(local).join("Programs").join("WinShell-RS")
        }
        _ => std::env::temp_dir().join("WinShell-RS"),
    }
}

fn normalize_process_path(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    canonical
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

fn process_image_path(pid: u32) -> Option<PathBuf> {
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
        Some(PathBuf::from(String::from_utf16_lossy(
            &buffer[..size as usize],
        )))
    }
}

/// Returns executables from `file_names` that are running from `install_dir`.
/// Processes with the same executable name from another installation are
/// ignored so a portable/test copy does not block updates or uninstall of the
/// production directory (and vice versa). If a matching process's image path
/// cannot be queried, it is treated as running to fail closed.
pub(crate) fn find_running_processes(install_dir: &Path, file_names: &[&str]) -> Vec<String> {
    let mut running = Vec::new();
    let exe_names: Vec<String> = file_names
        .iter()
        .filter(|name| name.to_ascii_lowercase().ends_with(".exe"))
        .map(|name| name.to_ascii_lowercase())
        .collect();
    if exe_names.is_empty() {
        return running;
    }
    let target_dir = normalize_process_path(install_dir);
    let snapshot: HANDLE = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(handle) => handle,
        Err(_) => return running,
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            let lower = name.to_ascii_lowercase();
            if exe_names.iter().any(|target| target == &lower)
                && !running
                    .iter()
                    .any(|n: &String| n.eq_ignore_ascii_case(&name))
            {
                let same_dir = match process_image_path(entry.th32ProcessID) {
                    Some(path) => path
                        .parent()
                        .map(normalize_process_path)
                        .is_some_and(|parent| parent == target_dir),
                    None => true,
                };
                if same_dir {
                    running.push(name);
                }
            }
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(snapshot) };
    running
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| win_locale::tr_format!("无法确定目标目录：{}", dest.display()))?;
    let file_name = dest
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("payload");
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.flush()
    })();
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp);
        return Err(win_locale::tr_format!(
            "写入 {} 失败：{err}",
            dest.display()
        ));
    }
    // `std::fs::rename` uses MoveFileExW(MOVEFILE_REPLACE_EXISTING) on Windows:
    // the old file stays untouched if replacement fails. The previous WinShell
    // host can still be tearing down its WH_SHELL hook (or Defender/antivirus
    // can hold a newly started explorer's DLL briefly) right after shell
    // restore, so retry transient access/sharing failures for a short window.
    for attempt in 0..20 {
        match fs::rename(&tmp, dest) {
            Ok(()) => return Ok(()),
            Err(err) => {
                let retryable = (err.kind() == std::io::ErrorKind::PermissionDenied
                    || matches!(err.raw_os_error(), Some(5 | 32 | 33)))
                    && attempt < 19;
                if retryable {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    continue;
                }
                let _ = fs::remove_file(&tmp);
                return Err(win_locale::tr_format!(
                    "保存 {} 失败：{err}",
                    dest.display()
                ));
            }
        }
    }
    unreachable!("rename retry loop always returns")
}

pub(crate) fn known_folder(csidl: u32) -> Result<PathBuf, String> {
    let mut path = [0u16; 260];
    unsafe { SHGetFolderPathW(None, csidl as i32, None, 0, &mut path) }
        .map_err(|err| win_locale::tr_format!("读取系统特殊文件夹失败（CSIDL {csidl}）：{err}"))?;
    let len = path.iter().position(|&ch| ch == 0).unwrap_or(path.len());
    if len == 0 {
        return Err(win_locale::tr_format!(
            "系统特殊文件夹路径为空（CSIDL {csidl}）"
        ));
    }
    Ok(PathBuf::from(String::from_utf16_lossy(&path[..len])))
}

#[cfg(test)]
pub(crate) fn create_shortcut(
    shortcut_path: &Path,
    target: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<(), String> {
    let co_init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> windows::core::Result<()> {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
        let target_wide = wide_path(target);
        let work_wide = wide_path(working_dir);
        let desc_wide = wide_str(description);
        unsafe {
            link.SetPath(PCWSTR(target_wide.as_ptr()))?;
            link.SetWorkingDirectory(PCWSTR(work_wide.as_ptr()))?;
            let _ = link.SetDescription(PCWSTR(desc_wide.as_ptr()));
            let _ = link.SetIconLocation(PCWSTR(target_wide.as_ptr()), 0);
        }
        let persist: IPersistFile = link.cast()?;
        let lnk_wide = wide_path(shortcut_path);
        unsafe { persist.Save(PCWSTR(lnk_wide.as_ptr()), true) }
    })();
    if co_init.is_ok() {
        unsafe { CoUninitialize() };
    }
    result.map_err(|err| format!("创建快捷方式 {} 失败：{err}", shortcut_path.display()))
}

/// Returns `true` only when the existing `.lnk` file points at `expected_target`.
/// Uninstall uses this to avoid deleting a shortcut the user re-targeted.
pub(crate) fn shortcut_matches_target(shortcut_path: &Path, expected_target: &Path) -> bool {
    let co_init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let actual = (|| -> windows::core::Result<String> {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
        let persist: IPersistFile = link.cast()?;
        let lnk_wide = wide_path(shortcut_path);
        unsafe { persist.Load(PCWSTR(lnk_wide.as_ptr()), STGM_READ)? };
        let mut buffer = [0u16; 32768];
        unsafe {
            link.GetPath(
                &mut buffer,
                std::ptr::null_mut::<WIN32_FIND_DATAW>(),
                SLGP_RAWPATH.0 as u32,
            )?
        };
        let len = buffer
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(buffer.len());
        Ok(String::from_utf16_lossy(&buffer[..len]))
    })();
    if co_init.is_ok() {
        unsafe { CoUninitialize() };
    }
    let Ok(actual) = actual else {
        return false;
    };
    let actual_path = Path::new(&actual);
    match (
        fs::canonicalize(actual_path),
        fs::canonicalize(expected_target),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => actual_path
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected_target.to_string_lossy()),
    }
}

struct LegacyShortcutCleanup {
    label: &'static str,
    lnk: PathBuf,
}

fn legacy_shortcut_candidates(install_dir: &Path) -> Result<Vec<LegacyShortcutCleanup>, String> {
    let roots = [
        (
            win_locale::tr("桌面"),
            known_folder(CSIDL_DESKTOPDIRECTORY)?,
        ),
        (win_locale::tr("开始菜单"), known_folder(CSIDL_PROGRAMS)?),
    ];
    let mut pending = Vec::new();
    for (root_label, root_dir) in roots {
        for shortcut in ComponentId::all_legacy_shortcuts() {
            let lnk = root_dir.join(shortcut.name);
            if lnk.is_file() && shortcut_matches_target(&lnk, &install_dir.join(shortcut.target)) {
                pending.push(LegacyShortcutCleanup {
                    label: root_label,
                    lnk,
                });
            }
        }
    }
    Ok(pending)
}

fn remove_pending_legacy_shortcuts(
    pending: &[LegacyShortcutCleanup],
    progress: &mut dyn FnMut(&str, usize, usize),
    step: &mut usize,
    total: usize,
) -> Result<usize, String> {
    let mut removed = 0usize;
    for item in pending {
        progress(
            &win_locale::tr_format!("正在清理旧版{}快捷方式：{}", item.label, item.lnk.display()),
            *step,
            total,
        );
        match fs::remove_file(&item.lnk) {
            Ok(()) => {
                removed += 1;
                *step += 1;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(win_locale::tr_format!(
                    "无法清理旧版快捷方式 {}：{err}；请关闭占用该文件的程序后重试",
                    item.lnk.display()
                ));
            }
        }
    }
    Ok(removed)
}

/// Installs the selected components into `install_dir`.
///
/// Only files belonging to selected components are copied. `host` includes its
/// runtime dependencies (`win-files.exe`, `win-start.exe`) and shell helper
/// tools, as documented by `ComponentId::files()`. No new Desktop/Start Menu
/// shortcuts are created; legacy WinShell shortcuts from older installer
/// versions that point at this install directory are removed automatically.
pub fn install_selected<F>(
    selected: &[ComponentId],
    install_dir_raw: &str,
    progress: F,
) -> Result<InstallSummary, String>
where
    F: FnMut(&str, usize, usize),
{
    install_selected_impl(selected, install_dir_raw, true, progress)
}

/// Shared implementation; unit tests pass `enforce_running_guard = false` so
/// they stay independent of whatever WinShell binaries are live on the dev
/// machine (they install into unique temporary directories).
fn install_selected_impl<F>(
    selected: &[ComponentId],
    install_dir_raw: &str,
    enforce_running_guard: bool,
    mut progress: F,
) -> Result<InstallSummary, String>
where
    F: FnMut(&str, usize, usize),
{
    if selected.is_empty() {
        return Err(win_locale::tr("请至少选择一个要安装的组件").to_string());
    }
    let install_dir = resolve_install_dir(install_dir_raw)?;
    let files = needed_files(selected);
    if files.is_empty() {
        return Err(win_locale::tr("所选组件没有可安装文件").to_string());
    }

    let missing: Vec<&str> = files
        .iter()
        .copied()
        .filter(|name| !payload::has_payload(name))
        .collect();
    if !missing.is_empty() {
        return Err(win_locale::tr_format!(
            "安装包缺少嵌入文件：{}；请运行 scripts/build-installer.ps1 重新构建安装器",
            missing.join("、")
        ));
    }

    let running = if enforce_running_guard {
        find_running_processes(&install_dir, &files)
    } else {
        Vec::new()
    };
    if !running.is_empty() {
        return Err(win_locale::tr_format!(
            "以下程序正在运行，请先关闭后重试：{}",
            running.join("、")
        ));
    }

    let legacy_shortcuts = legacy_shortcut_candidates(&install_dir)?;
    let total = files.len() + legacy_shortcuts.len();

    fs::create_dir_all(&install_dir).map_err(|err| {
        win_locale::tr_format!("创建安装目录 {} 失败：{err}", install_dir.display())
    })?;

    let mut step = 0usize;
    let removed_legacy_shortcuts =
        remove_pending_legacy_shortcuts(&legacy_shortcuts, &mut progress, &mut step, total)?;

    let mut installed_files = Vec::new();
    for file_name in &files {
        progress(
            &win_locale::tr_format!("正在安装：{file_name}"),
            step,
            total,
        );
        let bytes = payload::decode(file_name)?;
        write_atomic(&install_dir.join(file_name), &bytes)?;
        installed_files.push((*file_name).to_string());
        step += 1;
    }

    progress(
        win_locale::tr("文件处理完成（不创建桌面或开始菜单快捷方式）"),
        total,
        total,
    );
    Ok(InstallSummary {
        install_dir,
        components: selected.to_vec(),
        files: installed_files,
        removed_legacy_shortcuts,
    })
}

/// Opens the native folder picker. Returns `None` if the user cancels.
pub fn browse_for_folder(owner: HWND, initial: &str) -> Option<String> {
    let title = wide_str(win_locale::tr("选择 WinShell-RS 安装目录"));
    let mut display = [0u16; 260];
    let browse = BROWSEINFOW {
        hwndOwner: owner,
        pszDisplayName: PWSTR(display.as_mut_ptr()),
        lpszTitle: PCWSTR(title.as_ptr()),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        ..Default::default()
    };
    let pidl = unsafe { SHBrowseForFolderW(&browse) };
    if pidl.is_null() {
        return None;
    }
    let mut selected = [0u16; 260];
    let ok = unsafe { SHGetPathFromIDListW(pidl, &mut selected) }.as_bool();
    unsafe { CoTaskMemFree(Some(pidl as *const c_void)) };
    if !ok {
        return None;
    }
    let len = selected
        .iter()
        .position(|&ch| ch == 0)
        .unwrap_or(selected.len());
    let text = String::from_utf16_lossy(&selected[..len]);
    if text.trim().is_empty() {
        let _ = initial;
        None
    } else {
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_placeholder_expansion() {
        // SAFETY: test-local variable with a unique name.
        unsafe { std::env::set_var("WINSHELL_INSTALLER_TEST_DIR", r"C:\Temp\WinShell") };
        assert_eq!(
            expand_env_placeholders(r"%WINSHELL_INSTALLER_TEST_DIR%\App"),
            r"C:\Temp\WinShell\App"
        );
        assert_eq!(expand_env_placeholders("100%done"), "100%done");
        unsafe { std::env::remove_var("WINSHELL_INSTALLER_TEST_DIR") };
    }

    #[test]
    fn install_dir_validation() {
        assert!(resolve_install_dir("").is_err());
        assert!(resolve_install_dir("relative\\path").is_err());
        assert!(resolve_install_dir(r"C:\Temp\..\Windows").is_err());
        assert_eq!(
            resolve_install_dir(r#""C:\Temp\WinShell""#).unwrap(),
            PathBuf::from(r"C:\Temp\WinShell")
        );
    }

    #[test]
    fn file_order_is_complete_and_unique() {
        let mut sorted = crate::components::FILE_ORDER.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), crate::components::FILE_ORDER.len());
        for component in crate::components::ALL_COMPONENTS {
            for file in component.files() {
                assert!(
                    crate::components::FILE_ORDER.contains(file),
                    "FILE_ORDER missing {file}"
                );
            }
        }
    }

    #[test]
    fn write_atomic_replaces_existing_without_leaving_temp() {
        let dir =
            std::env::temp_dir().join(format!("winshell-installer-atomic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("payload.bin");
        fs::write(&dest, b"old").unwrap();
        write_atomic(&dest, b"new-content").unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new-content");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shortcut_creates_non_empty_lnk() {
        let dir = std::env::temp_dir().join(format!(
            "winshell-installer-shortcut-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("dummy.exe");
        fs::write(&target, b"MZ").unwrap();
        let lnk = dir.join("test.lnk");
        create_shortcut(&lnk, &target, &dir, "test shortcut").unwrap();
        let bytes = fs::read(&lnk).unwrap();
        assert!(bytes.len() > 0x4c);
        assert_eq!(&bytes[..4], &[0x4c, 0x00, 0x00, 0x00]);
        assert!(shortcut_matches_target(&lnk, &target));
        let other = dir.join("other.exe");
        assert!(!shortcut_matches_target(&lnk, &other));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_shortcut_cleanup_removes_matching_and_keeps_other() {
        let dir =
            std::env::temp_dir().join(format!("winshell-installer-cleanup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("win-files.exe");
        fs::write(&target, b"MZ").unwrap();
        let matching = dir.join("WinShell 文件资源管理器.lnk");
        let foreign = dir.join("WinShell 任务管理器.lnk");
        create_shortcut(&matching, &target, &dir, "matching").unwrap();
        let other = dir.join("user-renamed.exe");
        fs::write(&other, b"MZ").unwrap();
        create_shortcut(&foreign, &other, &dir, "foreign target").unwrap();

        let pending = vec![
            LegacyShortcutCleanup {
                label: "桌面",
                lnk: matching.clone(),
            },
            LegacyShortcutCleanup {
                label: "桌面",
                lnk: foreign.clone(),
            },
        ];
        let mut step = 0usize;
        let removed =
            remove_pending_legacy_shortcuts(&pending, &mut |_, _, _| {}, &mut step, 2).unwrap();
        // `remove_pending_legacy_shortcuts` is only fed candidates that matched
        // the expected target; verify the file removal path itself here.
        assert_eq!(removed, 2);
        assert!(!matching.exists());
        assert!(!foreign.exists());

        // Candidate collection must ignore shortcuts pointing at another exe.
        let fake_install = dir.join("install");
        fs::create_dir_all(&fake_install).unwrap();
        fs::write(fake_install.join("win-files.exe"), b"MZ").unwrap();
        let program_dir = dir.join("programs");
        fs::create_dir_all(&program_dir).unwrap();
        let kept = program_dir.join("WinShell 文件资源管理器.lnk");
        create_shortcut(&kept, &other, &program_dir, "other").unwrap();
        assert!(!shortcut_matches_target(
            &kept,
            &fake_install.join("win-files.exe")
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_selection_is_rejected_before_any_write() {
        let dir = std::env::temp_dir().join("winshell-installer-should-not-exist");
        let _ = fs::remove_dir_all(&dir);
        let err = install_selected(&[], dir.to_string_lossy().as_ref(), |_, _, _| {}).unwrap_err();
        assert!(err.contains("至少选择"));
        assert!(!dir.exists());
    }

    #[test]
    fn missing_payload_fails_without_creating_install_dir() {
        let dir = std::env::temp_dir().join(format!(
            "winshell-installer-empty-payload-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let result = install_selected_impl(
            &[ComponentId::Files],
            dir.to_string_lossy().as_ref(),
            false,
            |_, _, _| {},
        );
        // In a full build the payload exists and this would install; in a bare
        // workspace test build (no staged payload) it must fail cleanly.
        if payload::has_payload("win-shell.exe") {
            let summary = result.expect("full payload install should succeed");
            assert_eq!(summary.files, vec!["win-shell.exe"]);
            assert_eq!(summary.removed_legacy_shortcuts, 0);
        } else {
            assert!(result.unwrap_err().contains("缺少嵌入文件"));
            assert!(!dir.exists());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn running_process_guard_is_scoped_to_install_dir() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_string();
        let names = [name.as_str()];
        let own_dir = find_running_processes(exe.parent().unwrap(), &names);
        assert!(
            own_dir
                .iter()
                .any(|found| found.eq_ignore_ascii_case(&name)),
            "current test process should be detected in its own directory"
        );
        let other = std::env::temp_dir().join(format!(
            "winshell-installer-running-scope-{}",
            std::process::id()
        ));
        let other_dir = find_running_processes(&other, &names);
        assert!(
            other_dir.is_empty(),
            "same-named process in another directory must be ignored: {other_dir:?}"
        );
    }
}
