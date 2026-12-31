//! Safe component uninstall driven by the install manifest.
//!
//! Only files explicitly recorded by the installer whose SHA-256 and size still
//! match are removed. Modified/replaced files and shortcuts whose target no
//! longer matches are preserved and reported.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::UI::Shell::{CSIDL_DESKTOPDIRECTORY, CSIDL_PROGRAMS};

use crate::components::ComponentId;
use crate::install::{
    find_running_processes, known_folder, resolve_install_dir, shortcut_matches_target,
};
use crate::manifest::{
    InstallManifest, InstalledShortcut, ShortcutRootKind, load_manifest, manifest_path,
    plan_uninstall, save_manifest, sha256_file,
};
use crate::takeover::{self, RestoreAction};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallSummary {
    pub install_dir: PathBuf,
    pub target_components: Vec<ComponentId>,
    pub remaining_components: Vec<ComponentId>,
    pub removed_files: Vec<String>,
    pub skipped_files: Vec<String>,
    pub removed_shortcuts: Vec<String>,
    pub skipped_shortcuts: Vec<String>,
    pub manifest_removed: bool,
    pub dir_removed: bool,
    pub takeover_restored: Vec<RestoreAction>,
    pub takeover_message: String,
}

pub(crate) fn shortcut_root_path(root: ShortcutRootKind) -> Result<PathBuf, String> {
    let csidl = match root {
        ShortcutRootKind::Desktop => CSIDL_DESKTOPDIRECTORY,
        ShortcutRootKind::StartMenu => CSIDL_PROGRAMS,
    };
    known_folder(csidl)
}

fn remove_manifest(install_dir: &Path) -> Result<bool, String> {
    let path = manifest_path(install_dir);
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(win_locale::tr_format!(
            "移除安装清单 {} 失败：{err}",
            path.display()
        )),
    }
}

/// Stops the host/watchdog only after the shell registration has been restored.
/// `win_shellhook.dll` is a system-wide WH_SHELL hook module that Windows maps
/// into every other GUI process; when the host dies those mappings are only
/// released when each process next handles hook cleanup messages, so the DLL
/// can stay locked for a short while after the stop. Retry transient sharing /
/// access errors instead of reporting the file as a leftover.
fn remove_file_with_lock_retry(path: &Path, timeout: Duration) -> std::io::Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(err)
                if matches!(err.raw_os_error(), Some(5 | 32 | 33)) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Uninstalls `requested` components (or every installed component when
/// `remove_all` is true) from `install_dir_raw`.
pub fn uninstall_selected<F>(
    install_dir_raw: &str,
    requested: &[ComponentId],
    remove_all: bool,
    progress: F,
) -> Result<UninstallSummary, String>
where
    F: FnMut(&str, usize, usize),
{
    uninstall_selected_impl(install_dir_raw, requested, remove_all, true, progress)
}

/// Shared implementation; unit tests pass `enforce_running_guard = false` so
/// they do not fail when the developer's live WinShell session is running.
fn uninstall_selected_impl<F>(
    install_dir_raw: &str,
    requested: &[ComponentId],
    remove_all: bool,
    enforce_running_guard: bool,
    mut progress: F,
) -> Result<UninstallSummary, String>
where
    F: FnMut(&str, usize, usize),
{
    let install_dir = resolve_install_dir(install_dir_raw)?;
    let Some(manifest) = load_manifest(&install_dir)? else {
        return Err(win_locale::tr_format!(
            "目录中没有 WinShell 安装清单（{}），无法确定已安装组件；为避免误删，已中止卸载",
            manifest_path(&install_dir).display()
        ));
    };
    let plan = plan_uninstall(&manifest, requested, remove_all)?;
    let actions = plan.takeover_plan.actions.clone();
    let shell_action = actions.contains(&RestoreAction::Shell);

    // The elevated restore helper stops our host/watchdog only after the
    // original Shell registration has been restored, so those two process
    // names must not block uninstall up front (UI apps were already stopped
    // above to unlock their binaries). Everything else is still checked
    // before elevation so we never stop UI processes for a doomed uninstall.
    let file_names: Vec<&str> = plan
        .files_to_remove
        .iter()
        .map(|file| file.name.as_str())
        .filter(|name| {
            !(shell_action
                && matches!(
                    *name,
                    "win-shell.exe"
                        | "win-shell-host.exe"
                        | "win-shell-watchdog.exe"
                        | "win-shellhook32.exe"
                ))
        })
        .collect();
    // Resolve shortcut folders before deleting anything so a folder lookup
    // error cannot leave a half-uninstalled directory.
    let mut shortcut_paths: Vec<(InstalledShortcut, PathBuf)> = Vec::new();
    for shortcut in plan.shortcuts_to_remove {
        let root = shortcut_root_path(shortcut.root)?;
        shortcut_paths.push((shortcut, root));
    }

    let total =
        plan.files_to_remove.len() + shortcut_paths.len() + 2 + usize::from(!actions.is_empty());
    let mut step = 0usize;
    let mut takeover_message = String::new();
    let state_dir = takeover::state_dir();

    // Force-stop WinShell executables before touching files or restoring the
    // shell. When Shell takeover must be restored through the elevated helper,
    // keep host/watchdog alive until the helper has restored the original
    // Shell registration (only UI apps are stopped now so their binaries are
    // unlocked). That way cancelling UAC or a restore failure leaves the
    // WinShell desktop running instead of killing the user's shell first.
    progress(
        win_locale::tr("正在停止正在运行的 WinShell 程序..."),
        step,
        total,
    );
    let (stopped_procs, failed_stops) = if shell_action {
        takeover::force_stop_ui_processes(&install_dir)
    } else {
        takeover::force_stop_shell_processes(&install_dir)
    };
    if !stopped_procs.is_empty() {
        progress(
            &win_locale::tr_format!("已停止 {} 个正在运行的程序", stopped_procs.len()),
            step,
            total,
        );
    }
    if !failed_stops.is_empty() {
        progress(
            &win_locale::tr_format!("部分程序未能停止：{}", failed_stops.join("；")),
            step,
            total,
        );
    }
    step += 1;
    let running = if enforce_running_guard {
        find_running_processes(&install_dir, &file_names)
    } else {
        Vec::new()
    };
    if !running.is_empty() {
        return Err(win_locale::tr_format!(
            "以下程序正在运行，请先关闭后再卸载（或右键以管理员身份运行安装器强制停止）：{}",
            running.join("、")
        ));
    }

    if !actions.is_empty() {
        progress(
            win_locale::tr("正在恢复原系统接管设置（如弹出“用户账户控制”窗口，请选择“是”）..."),
            step,
            total,
        );
        match takeover::restore_takeover(&state_dir, &install_dir, &actions) {
            Ok(message) => {
                // Persist the updated takeover record immediately: from this
                // point on the system settings are restored even if later file
                // removal is interrupted by an open file or an error.
                let interim = InstallManifest {
                    takeover: plan.takeover_plan.updated_record.clone(),
                    ..manifest.clone()
                };
                save_manifest(&install_dir, &interim).map_err(|err| {
                    win_locale::tr_format!(
                        "原系统接管设置已恢复（{message}），但更新安装清单失败：{err}；请重新运行卸载器完成剩余清理，切勿再次执行接管"
                    )
                })?;
                takeover::clear_restore_markers(&state_dir);
                takeover_message = message;
                if shell_action {
                    progress(
                        win_locale::tr("正在恢复 Windows 资源管理器桌面..."),
                        step,
                        total,
                    );
                    if !takeover::native_explorer_running()
                        && let Err(err) = takeover::launch_native_explorer()
                    {
                        return Err(win_locale::tr_format!(
                            "原系统接管设置已恢复、安装清单已更新，但启动 Windows 资源管理器失败：{err}；请手动启动 explorer.exe 后重新运行卸载器完成剩余清理"
                        ));
                    }
                    if !takeover::wait_native_explorer(Duration::from_secs(8)) {
                        return Err(
                            win_locale::tr("原系统接管设置已恢复、安装清单已更新，但 Windows 资源管理器未在 8 秒内启动；请手动启动 explorer.exe 后重新运行卸载器完成剩余清理").to_string(),
                        );
                    }
                }
            }
            Err(err) => {
                // The helper restores settings before stopping host/watchdog; if the
                // restore itself failed the WinShell host is still alive. If a
                // partial force-stop after a successful restore left neither
                // shell running, start Explorer so the user keeps a desktop.
                if shell_action
                    && !takeover::shell_host_running(&install_dir)
                    && !takeover::native_explorer_running()
                {
                    let _ = takeover::launch_native_explorer();
                    let _ = takeover::wait_native_explorer(Duration::from_secs(6));
                }
                return Err(win_locale::tr_format!("{err}；卸载已中止，安装文件未删除"));
            }
        }
        step += 1;
    }

    let mut removed_files = Vec::new();
    let mut skipped_files = Vec::new();

    for file in &plan.files_to_remove {
        progress(
            &win_locale::tr_format!("正在移除文件：{}", file.name),
            step,
            total,
        );
        let path = install_dir.join(&file.name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    skipped_files.push(win_locale::tr_format!(
                        "{}（不是普通文件，已保留）",
                        file.name
                    ));
                    step += 1;
                    continue;
                }
                match sha256_file(&path) {
                    Ok((sha256, size)) if sha256 == file.sha256 && size == file.size => {
                        match remove_file_with_lock_retry(&path, Duration::from_secs(6)) {
                            Ok(()) => removed_files.push(file.name.clone()),
                            Err(err) => skipped_files.push(win_locale::tr_format!(
                                "{}（删除失败：{err}，已保留）",
                                file.name
                            )),
                        }
                    }
                    Ok(_) => skipped_files.push(win_locale::tr_format!(
                        "{}（文件已被修改或替换，已保留）",
                        file.name
                    )),
                    Err(err) => skipped_files.push(win_locale::tr_format!(
                        "{}（无法校验：{err}，已保留）",
                        file.name
                    )),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Already absent: nothing to remove.
            }
            Err(err) => skipped_files.push(win_locale::tr_format!(
                "{}（无法访问：{err}，已保留）",
                file.name
            )),
        }
        step += 1;
    }

    let mut removed_shortcuts = Vec::new();
    let mut skipped_shortcuts = Vec::new();
    for (shortcut, root_dir) in &shortcut_paths {
        let label = format!("{}（{}）", shortcut.root.label(), shortcut.name);
        progress(
            &win_locale::tr_format!("正在移除快捷方式：{}", shortcut.name),
            step,
            total,
        );
        let path = root_dir.join(&shortcut.name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    skipped_shortcuts.push(win_locale::tr_format!(
                        "{label}（不是普通快捷方式文件，已保留）"
                    ));
                } else if !shortcut_matches_target(&path, &install_dir.join(&shortcut.target)) {
                    skipped_shortcuts.push(win_locale::tr_format!(
                        "{label}（目标不匹配或无法读取，已保留）"
                    ));
                } else {
                    match fs::remove_file(&path) {
                        Ok(()) => removed_shortcuts.push(label),
                        Err(err) => skipped_shortcuts
                            .push(win_locale::tr_format!("{label}（删除失败：{err}，已保留）")),
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                skipped_shortcuts.push(win_locale::tr_format!("{label}（无法访问：{err}，已保留）"))
            }
        }
        step += 1;
    }

    progress(win_locale::tr("正在更新安装清单"), step, total);
    let manifest_removed = if let Some(updated) = &plan.updated_manifest {
        save_manifest(&install_dir, updated)?;
        false
    } else {
        remove_manifest(&install_dir)?
    };

    let mut dir_removed = false;
    if plan.remaining_components.is_empty() {
        // Non-recursive: only removes the directory when it is empty, keeping
        // any user-created files untouched.
        if fs::remove_dir(&install_dir).is_ok() {
            dir_removed = true;
        }
    }

    step += 1;
    progress(win_locale::tr("卸载完成"), step, total);
    Ok(UninstallSummary {
        install_dir,
        target_components: plan.target_components,
        remaining_components: plan.remaining_components,
        removed_files,
        skipped_files,
        removed_shortcuts,
        skipped_shortcuts,
        manifest_removed,
        dir_removed,
        takeover_restored: actions,
        takeover_message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{InstallManifest, build_after_install};
    use crate::takeover::TakeoverRecord;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("winshell-uninstall-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn uninstall_without_manifest_fails_closed() {
        let dir = temp_dir("no-manifest");
        let err = uninstall_selected_impl(
            dir.to_string_lossy().as_ref(),
            &[],
            true,
            false,
            |_, _, _| {},
        )
        .unwrap_err();
        assert!(err.contains("没有 WinShell 安装清单"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn uninstall_removes_only_matching_recorded_files_and_manifest() {
        let dir = temp_dir("basic");
        let file = dir.join("win-shell.exe");
        fs::write(&file, b"payload").unwrap();
        let manifest: InstallManifest = build_after_install(
            &dir,
            None,
            &[ComponentId::Files],
            &["win-shell.exe".to_string()],
            TakeoverRecord::default(),
        )
        .unwrap();
        save_manifest(&dir, &manifest).unwrap();
        // No shortcut was created in this synthetic test, so uninstall only
        // touches the manifest-listed file and manifest.
        let summary = uninstall_selected_impl(
            dir.to_string_lossy().as_ref(),
            &[],
            true,
            false,
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(summary.removed_files, vec!["win-shell.exe"]);
        assert!(summary.skipped_files.is_empty());
        assert!(summary.manifest_removed);
        assert!(summary.dir_removed);
        assert!(!dir.exists());
    }

    #[test]
    fn uninstall_preserves_modified_file() {
        let dir = temp_dir("modified");
        let file = dir.join("win-shell.exe");
        fs::write(&file, b"payload").unwrap();
        let manifest = build_after_install(
            &dir,
            None,
            &[ComponentId::Files],
            &["win-shell.exe".to_string()],
            TakeoverRecord::default(),
        )
        .unwrap();
        save_manifest(&dir, &manifest).unwrap();
        fs::write(&file, b"user changed this").unwrap();
        let summary = uninstall_selected_impl(
            dir.to_string_lossy().as_ref(),
            &[],
            true,
            false,
            |_, _, _| {},
        )
        .unwrap();
        assert!(summary.removed_files.is_empty());
        assert_eq!(summary.skipped_files.len(), 1);
        assert!(summary.skipped_files[0].contains("已被修改"));
        assert!(file.exists(), "modified file must be preserved");
        assert!(summary.manifest_removed);
        assert!(!summary.dir_removed);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_file_retries_until_a_transient_lock_is_released() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp_dir("lock-retry");
        let file = dir.join("win_shellhook.dll");
        fs::write(&file, b"locked").unwrap();
        let holder = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let released = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            drop(holder);
        });
        remove_file_with_lock_retry(&file, Duration::from_secs(3)).unwrap();
        assert!(!file.exists(), "file must be removed once the lock is gone");
        released.join().unwrap();

        // A file locked past the timeout is still reported instead of retried forever.
        fs::write(&file, b"still locked").unwrap();
        let holder = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        let started = Instant::now();
        let err = remove_file_with_lock_retry(&file, Duration::from_millis(300)).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(32));
        assert!(started.elapsed() >= Duration::from_millis(250));
        drop(holder);
        let _ = fs::remove_dir_all(&dir);
    }
}
