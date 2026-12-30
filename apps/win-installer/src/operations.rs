//! High-level installer operations: preflight checks, mandatory pre-install
//! Windows system restore point, install + manifest recording + optional
//! post-install system takeover.

use std::env;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::Path;
#[cfg(windows)]
use std::process::Command;

/// Captures the original Windows Start pinned layout while native Explorer is
/// still the active shell. The capture is non-intrusive: it only reads an
/// already-open native Start menu and never synthesizes Win/Esc key presses,
/// so installing cannot pop open the Windows Start menu or steal focus.
/// Best-effort: any failure or a non-native shell is ignored so installation
/// is never blocked; win-start then falls back to the native default layout.
const NATIVE_START_CAPTURE_TIMEOUT_MS: u64 = 6000;

fn capture_native_start_layout() {
    let state_dir = takeover::state_dir();
    if let Err(err) = std::fs::create_dir_all(&state_dir) {
        eprintln!(
            "{}",
            win_locale::tr_format!("[WinShell] 跳过原生开始布局快照（无法创建状态目录）：{err}")
        );
        return;
    }
    let script_path = state_dir.join("capture-native-start-layout.ps1");
    if let Err(err) = std::fs::write(
        &script_path,
        include_str!("../assets/capture-native-start-layout.ps1"),
    ) {
        eprintln!(
            "{}",
            win_locale::tr_format!("[WinShell] 跳过原生开始布局快照（无法写入脚本）：{err}")
        );
        return;
    }
    let output_path = env::var("WIN_SHELL_START_NATIVE_LAYOUT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| state_dir.join("start-native-layout.txt"));
    #[cfg(windows)]
    {
        use std::process::Stdio;
        use std::time::{Duration, Instant};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let child = Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script_path)
            .arg("-OutputPath")
            .arg(&output_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(err) => {
                eprintln!(
                    "{}",
                    win_locale::tr_format!("[WinShell] 原生开始布局快照执行失败：{err}")
                );
                return;
            }
        };
        let deadline = Instant::now() + Duration::from_millis(NATIVE_START_CAPTURE_TIMEOUT_MS);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    eprintln!(
                        "{}",
                        win_locale::tr_format!(
                            "[WinShell] 原生开始布局快照超时（{}ms），已终止并跳过，继续安装",
                            NATIVE_START_CAPTURE_TIMEOUT_MS
                        )
                    );
                    return;
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    eprintln!(
                        "{}",
                        win_locale::tr_format!(
                            "[WinShell] 原生开始布局快照等待失败，已跳过：{err}"
                        )
                    );
                    return;
                }
            }
        }
        match child.wait_with_output() {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                eprintln!(
                    "{}",
                    win_locale::tr_format!(
                        "[WinShell] 原生开始布局快照：status={} stdout={} stderr={}",
                        output.status,
                        stdout.trim(),
                        stderr.trim()
                    )
                );
            }
            Err(err) => eprintln!(
                "{}",
                win_locale::tr_format!("[WinShell] 原生开始布局快照读取结果失败：{err}")
            ),
        }
    }
    #[cfg(not(windows))]
    let _ = (&script_path, &output_path);
}

use crate::components::{ComponentId, LEGACY_GUI_FILES, needed_files};
use crate::install::{
    InstallSummary, find_running_processes, install_selected, resolve_install_dir,
};
use crate::manifest::{
    InstallManifest, ManifestLayout, build_after_install, canonical_components,
    legacy_gui_files_to_cleanup, load_manifest, save_manifest, sha256_file,
};
use crate::payload;
use crate::restore_point::{self, RestorePointInfo};
use crate::takeover::{
    self, RestoreAction, TakeoverRecord, TakeoverSelection, legacy_services_backup_path,
    legacy_shell_backup_path, legacy_taskmgr_backup_path, services_backup_path, shell_backup_path,
    taskmgr_backup_path,
};

/// Internal test hook: set to `1` only in automated verification scripts that
/// cannot click a UAC prompt. Production runs must leave this unset.
pub const TEST_SKIP_RESTORE_POINT_ENV: &str = "WINSHELL_INSTALLER_TEST_SKIP_RESTORE_POINT";

/// Why the pre-install restore point was not created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestorePointSkipReason {
    /// Automated verification hook (`WINSHELL_INSTALLER_TEST_SKIP_RESTORE_POINT=1`).
    TestMode,
    /// The OS lacks System Restore components (Server / stripped edition); user chose to continue.
    SystemRestoreUnavailable,
    /// Creation failed (UAC cancelled, System Protection off, timeout, ...); user chose to continue.
    CreationFailed,
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub summary: InstallSummary,
    pub manifest: InstallManifest,
    pub restore_point: RestorePointInfo,
    pub restore_point_skip: Option<RestorePointSkipReason>,
    pub takeover_summary: Option<String>,
}

fn preflight_install(
    selected: &[ComponentId],
    install_dir_raw: &str,
    takeover_selection: &TakeoverSelection,
) -> Result<Option<InstallManifest>, String> {
    if selected.is_empty() {
        return Err(win_locale::tr("请至少选择一个要安装的组件").to_string());
    }
    let install_dir = resolve_install_dir(install_dir_raw)?;
    let files = needed_files(selected);
    if files.is_empty() {
        return Err(win_locale::tr("所选组件没有可安装文件").to_string());
    }
    // Failing closed on a corrupt manifest before creating a restore point or
    // touching files prevents leaving files the uninstaller cannot track.
    // An existing manifest with active takeover is a supported upgrade case:
    // install_with_restore_point restores the old takeover first, updates the
    // binaries, then re-applies the selected takeover.
    let existing = load_manifest(&install_dir)?;
    let active_takeover = existing
        .as_ref()
        .map(|manifest| manifest.takeover.clone())
        .unwrap_or_default();
    let upgrade_active = !active_takeover.is_empty();

    let mut all_components: Vec<ComponentId> = existing
        .as_ref()
        .map(|m| m.components.clone())
        .unwrap_or_default();
    all_components.extend_from_slice(selected);
    let merged_components = canonical_components(&all_components);
    takeover_selection.validate_features(&merged_components)?;

    // Check the embedded payload last: manifest and selection errors are more
    // actionable and must not be shadowed by a bare workspace build that has
    // not staged `target/installer-payload` yet.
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

    if !takeover_selection.is_empty() {
        let state_dir = takeover::state_dir();
        if takeover_selection.shell || takeover_selection.file_manager {
            let already_active = active_takeover.has_feature(takeover::TakeoverFeature::Shell)
                || active_takeover.has_feature(takeover::TakeoverFeature::FileManager);
            let path = shell_backup_path(&state_dir);
            if !already_active && (path.exists() || legacy_shell_backup_path(&state_dir).exists()) {
                return Err(win_locale::tr_format!(
                    "检测到已有的 Shell/文件管理器接管备份：{}；请先卸载恢复原系统后再重新接管",
                    path.display()
                ));
            }
        }
        if takeover_selection.task_manager
            && !active_takeover.has_feature(takeover::TakeoverFeature::TaskManager)
        {
            let path = taskmgr_backup_path(&state_dir);
            if path.exists() || legacy_taskmgr_backup_path(&state_dir).exists() {
                return Err(win_locale::tr_format!(
                    "检测到已有的任务管理器接管备份：{}；请先卸载恢复原系统后再重新接管",
                    path.display()
                ));
            }
        }
        if !takeover_selection.services.is_empty() && active_takeover.services.is_empty() {
            let path = services_backup_path(&state_dir);
            if path.exists() || legacy_services_backup_path(&state_dir).exists() {
                return Err(win_locale::tr_format!(
                    "检测到已有的服务停用备份：{}；请先卸载恢复原系统后再重新接管",
                    path.display()
                ));
            }
        }
    }

    // During an active-takeover upgrade the elevated restore helper stops all
    // WinShell processes from the install directory before any file is written.
    if !upgrade_active {
        let mut guard_files: Vec<&str> = files.clone();
        if existing
            .as_ref()
            .is_some_and(|manifest| manifest.layout == ManifestLayout::Legacy)
            && files.contains(&"win-shell.exe")
        {
            guard_files.extend_from_slice(LEGACY_GUI_FILES);
        }
        let running = find_running_processes(&install_dir, &guard_files);
        if !running.is_empty() {
            return Err(win_locale::tr_format!(
                "以下程序正在运行，请先关闭后重试：{}",
                running.join("、")
            ));
        }
    }
    Ok(existing)
}

fn cleanup_legacy_gui_files(
    install_dir: &Path,
    existing: &InstallManifest,
) -> Result<usize, String> {
    let mut removed = 0usize;
    for recorded in legacy_gui_files_to_cleanup(existing) {
        let path = install_dir.join(&recorded.name);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                return Err(win_locale::tr_format!(
                    "检查旧版程序 {} 失败：{err}；旧版本接管已恢复，请关闭占用该文件的程序后重新运行安装器",
                    path.display()
                ));
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            continue;
        }
        let (sha256, size) = sha256_file(&path)?;
        if sha256 != recorded.sha256 || size != recorded.size {
            // User-modified or replaced file: leave it untouched.
            continue;
        }
        std::fs::remove_file(&path).map_err(|err| {
            win_locale::tr_format!(
                "删除旧版程序 {} 失败：{err}；旧版本接管已恢复，请关闭占用该文件的程序后重新运行安装器",
                path.display()
            )
        })?;
        removed += 1;
    }
    Ok(removed)
}

fn restore_point_disabled_for_test() -> bool {
    env::var(TEST_SKIP_RESTORE_POINT_ENV)
        .map(|value| value == "1")
        .unwrap_or(false)
}

/// Chooses whether restore-point creation must be skipped. Explicit test hook
/// wins; otherwise systems without System Restore components skip so setup can
/// proceed, while a normal Windows client still fails closed on real errors.
fn restore_point_skip_reason(
    test_skip: bool,
    components_available: bool,
) -> Option<RestorePointSkipReason> {
    if test_skip {
        Some(RestorePointSkipReason::TestMode)
    } else if !components_available {
        Some(RestorePointSkipReason::SystemRestoreUnavailable)
    } else {
        None
    }
}

fn ensure_explorer_after_rollback() {
    if !takeover::native_explorer_running() {
        match takeover::launch_native_explorer() {
            Ok(()) => {
                let _ = takeover::wait_native_explorer(std::time::Duration::from_secs(6));
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    win_locale::tr_format!("警告：恢复 Windows 资源管理器失败：{err}")
                );
            }
        }
    }
}

/// Builds a takeover record containing only the selected actions whose backup
/// files still exist (i.e. a failed helper rollback left system changes).
fn leftover_takeover_record(state_dir: &Path, selection: &TakeoverSelection) -> TakeoverRecord {
    let mut features = Vec::new();
    if shell_backup_path(state_dir).is_file() {
        if selection.shell {
            features.push(takeover::TakeoverFeature::Shell);
        }
        if selection.file_manager {
            features.push(takeover::TakeoverFeature::FileManager);
        }
    }
    if selection.task_manager && taskmgr_backup_path(state_dir).is_file() {
        features.push(takeover::TakeoverFeature::TaskManager);
    }
    let services = if services_backup_path(state_dir).is_file() {
        selection.services.clone()
    } else {
        Vec::new()
    };
    TakeoverRecord { features, services }.canonical()
}

/// Installs the selected components after attempting a Windows system restore
/// point. If System Restore is unavailable or creation fails, the caller is
/// asked whether to continue or cancel; cancelling aborting before any file is
/// written. Records the installed files in the install manifest so the same
/// components can be uninstalled later. When `takeover_selection` is non-empty,
/// asks for elevation once and applies the selected takeover items immediately;
/// failure rolls back system changes and leaves the files tracked (without
/// takeover flags) for clean uninstall.
pub fn install_with_restore_point<F, C>(
    selected: &[ComponentId],
    install_dir_raw: &str,
    takeover_selection: &TakeoverSelection,
    mut progress: F,
    mut confirm_without_restore_point: C,
) -> Result<InstallOutcome, String>
where
    F: FnMut(&str, usize, usize),
    C: FnMut(&str) -> bool,
{
    let mut existing = preflight_install(selected, install_dir_raw, takeover_selection)?;

    let skip_reason = restore_point_skip_reason(
        restore_point_disabled_for_test(),
        restore_point::restore_point_components_available(),
    );
    let (info, skipped) = match skip_reason {
        Some(RestorePointSkipReason::TestMode) => {
            progress(
                win_locale::tr("测试模式已启用：跳过系统还原点创建（仅用于自动化验证）"),
                0,
                100,
            );
            (
                RestorePointInfo {
                    sequence_number: 0,
                    description: win_locale::tr("（测试模式：跳过系统还原点创建）").to_string(),
                    warning: None,
                    pruned_old_points: 0,
                },
                Some(RestorePointSkipReason::TestMode),
            )
        }
        Some(RestorePointSkipReason::SystemRestoreUnavailable) => {
            let description = win_locale::tr(
                "系统未安装“系统还原”组件（rstrui.exe / srclient.dll 缺失），无法创建系统还原点",
            );
            if !confirm_without_restore_point(description) {
                return Err(win_locale::tr_format!(
                    "已取消安装：{description}；未写入任何文件"
                ));
            }
            progress(
                &win_locale::tr_format!("提示：{description}；已选择继续安装"),
                0,
                100,
            );
            (
                RestorePointInfo {
                    sequence_number: 0,
                    description: win_locale::tr("未创建系统还原点（已选择继续安装）").to_string(),
                    warning: Some(description.to_string()),
                    pruned_old_points: 0,
                },
                Some(RestorePointSkipReason::SystemRestoreUnavailable),
            )
        }
        Some(RestorePointSkipReason::CreationFailed) | None => {
            progress(
                win_locale::tr(
                    "正在创建 Windows 系统还原点（如弹出“用户账户控制”窗口，请选择“是”）...",
                ),
                0,
                100,
            );
            match restore_point::create_restore_point() {
                Ok(info) => {
                    progress(
                        &win_locale::tr_format!(
                            "已创建系统还原点 #{}：{}",
                            info.sequence_number,
                            info.description
                        ),
                        0,
                        100,
                    );
                    if info.pruned_old_points > 0 {
                        progress(
                            &win_locale::tr_format!(
                                "已清理 {} 个最早的旧还原点（上限 50 个）",
                                info.pruned_old_points
                            ),
                            0,
                            100,
                        );
                    }
                    if let Some(warning) = &info.warning {
                        progress(&win_locale::tr_format!("提示：{warning}"), 0, 100);
                    }
                    (info, None)
                }
                Err(err) => {
                    if !confirm_without_restore_point(&err) {
                        return Err(win_locale::tr_format!("已取消安装：{err}；未写入任何文件"));
                    }
                    progress(
                        &win_locale::tr_format!("提示：{err}；已选择继续安装"),
                        0,
                        100,
                    );
                    (
                        RestorePointInfo {
                            sequence_number: 0,
                            description: win_locale::tr("未创建系统还原点（已选择继续安装）")
                                .to_string(),
                            warning: Some(err),
                            pruned_old_points: 0,
                        },
                        Some(RestorePointSkipReason::CreationFailed),
                    )
                }
            }
        }
    };

    // Updating over an already-active installation: the old host/watchdog are
    // the active shell and lock their own binaries, and takeover backups from
    // the previous install must not be overwritten. Restore the old takeover
    // first (consuming backups, stopping old processes, bringing Explorer
    // back), persist the interim manifest, then update files and apply the
    // freshly selected takeover using the normal path below.
    let upgrade_restore_actions = existing
        .as_ref()
        .map(|manifest| manifest.takeover.restore_actions())
        .unwrap_or_default();
    if !upgrade_restore_actions.is_empty() {
        let old_manifest = existing.as_ref().expect("checked above").clone();
        let install_dir = resolve_install_dir(install_dir_raw)?;
        let state_dir = takeover::state_dir();
        progress(
            win_locale::tr(
                "检测到旧版本已接管系统，正在先恢复原系统设置以安全更新（如弹出“用户账户控制”窗口，请选择“是”）...",
            ),
            0,
            100,
        );
        match takeover::restore_takeover(&state_dir, &install_dir, &upgrade_restore_actions) {
            Ok(message) => {
                let interim = InstallManifest {
                    takeover: TakeoverRecord::default(),
                    ..old_manifest
                };
                save_manifest(&install_dir, &interim).map_err(|err| {
                    win_locale::tr_format!(
                        "旧版本系统接管已恢复（{message}），但写入升级中间安装清单失败：{err}；安装文件未修改，请保留状态目录并重新运行新安装器继续升级"
                    )
                })?;
                takeover::clear_restore_markers(&state_dir);
                if upgrade_restore_actions.contains(&RestoreAction::Shell) {
                    progress(win_locale::tr("正在恢复 Windows 资源管理器桌面..."), 0, 100);
                    if !takeover::native_explorer_running()
                        && let Err(err) = takeover::launch_native_explorer()
                    {
                        return Err(win_locale::tr_format!(
                            "旧版本系统接管已恢复、安装清单已更新，但启动 Windows 资源管理器失败：{err}；请手动启动 explorer.exe 后重新运行新安装器继续升级"
                        ));
                    }
                    if !takeover::wait_native_explorer(std::time::Duration::from_secs(8)) {
                        return Err(
                            win_locale::tr("旧版本系统接管已恢复、安装清单已更新，但 Windows 资源管理器未在 8 秒内启动；请手动启动 explorer.exe 后重新运行新安装器继续升级")
                                .to_string(),
                        );
                    }
                }
                progress(
                    win_locale::tr("旧版本接管已恢复，正在更新安装文件..."),
                    0,
                    100,
                );
                existing = Some(interim);
            }
            Err(err) => {
                // Mirror uninstall recovery: if a partial stop after restore
                // left neither shell running, bring Explorer back so the user
                // keeps a desktop.
                if upgrade_restore_actions.contains(&RestoreAction::Shell)
                    && !takeover::shell_host_running(&install_dir)
                    && !takeover::native_explorer_running()
                {
                    let _ = takeover::launch_native_explorer();
                    let _ = takeover::wait_native_explorer(std::time::Duration::from_secs(6));
                }
                return Err(win_locale::tr_format!(
                    "升级前恢复旧版本系统接管失败：{err}；安装文件未修改"
                ));
            }
        }
    }

    let summary = install_selected(selected, install_dir_raw, |message, step, total| {
        progress(message, step, total)
    })?;

    // Migrating from a legacy five-exe manifest to the single win-shell.exe
    // layout: remove old GUI binaries only after verifying their recorded
    // hash/size, and before rewriting the manifest drops those records.
    if summary.files.iter().any(|name| name == "win-shell.exe")
        && let Some(old) = existing.as_ref()
        && old.layout == ManifestLayout::Legacy
    {
        progress(win_locale::tr("正在清理旧版独立可执行文件"), 96, 100);
        let removed = cleanup_legacy_gui_files(&summary.install_dir, old)?;
        if removed > 0 {
            progress(
                &win_locale::tr_format!("已清理 {removed} 个旧版独立可执行文件"),
                96,
                100,
            );
        }
    }

    progress(win_locale::tr("正在校验并登记安装文件"), 97, 100);
    let manifest_without_takeover = build_after_install(
        &summary.install_dir,
        existing.as_ref(),
        selected,
        &summary.files,
        TakeoverRecord::default(),
    )?;
    // Persist the file record before touching the system so copied files are
    // always tracked for uninstall even if the takeover or final manifest
    // write fails afterwards.
    save_manifest(&summary.install_dir, &manifest_without_takeover).map_err(|save_err| {
        win_locale::tr_format!(
            "安装文件已复制，但写入安装清单失败：{save_err}；请重新运行安装器完成登记"
        )
    })?;

    let state_dir = takeover::state_dir();
    let mut takeover_summary = None;
    let takeover_record = if takeover_selection.is_empty() {
        TakeoverRecord::default()
    } else {
        if takeover_selection.shell && takeover::native_explorer_running() {
            progress(win_locale::tr("正在检查原版开始菜单固定布局..."), 98, 100);
            capture_native_start_layout();
        }
        progress(
            win_locale::tr("正在接管所选系统功能（如弹出“用户账户控制”窗口，请选择“是”）..."),
            98,
            100,
        );
        match takeover::apply_takeover(&state_dir, &summary.install_dir, takeover_selection) {
            Ok(message) => {
                takeover_summary = Some(message);
                TakeoverRecord::from_selection(takeover_selection)
            }
            Err(err) => {
                // Normally the elevated helper already rolled back every
                // change. If any backup survived a failed rollback, record
                // only those leftover actions so "uninstall" can restore them.
                let leftover = leftover_takeover_record(&state_dir, takeover_selection);
                if leftover.is_empty() {
                    return Err(win_locale::tr_format!(
                        "文件已安装并登记，但{err}。本次系统修改已回滚，可关闭相关程序后重新运行安装器，或卸载已安装组件。"
                    ));
                }
                let mut recover_manifest = manifest_without_takeover.clone();
                recover_manifest.takeover = leftover;
                return match save_manifest(&summary.install_dir, &recover_manifest) {
                    Ok(()) => Err(win_locale::tr_format!(
                        "文件已安装并登记，但{err}。检测到仍有未回滚的系统修改，已记录在安装清单中；请运行卸载器恢复原系统设置后再重试。"
                    )),
                    Err(manifest_err) => Err(win_locale::tr_format!(
                        "文件已安装并登记，但{err}；同时保存恢复用安装清单失败：{manifest_err}。备份文件仍保存在 {}，请勿手动删除该目录，并联系支持或手动恢复后再重试。",
                        takeover::backup_dir_display(&state_dir).display()
                    )),
                };
            }
        }
    };

    let mut manifest = manifest_without_takeover.clone();
    manifest.takeover = takeover_record;

    if !takeover_selection.is_empty() {
        progress(win_locale::tr("正在写入安装清单"), 99, 100);
        if let Err(save_err) = save_manifest(&summary.install_dir, &manifest) {
            let mut message = win_locale::tr_format!(
                "安装文件已复制并登记，但写入最终安装清单失败：{save_err}。正在回滚本次系统接管。"
            );
            let actions = takeover::selection_restore_actions(takeover_selection);
            match takeover::restore_takeover(&state_dir, &summary.install_dir, &actions) {
                Ok(_) => {
                    if actions.contains(&RestoreAction::Shell) {
                        ensure_explorer_after_rollback();
                    }
                    takeover::clear_restore_markers(&state_dir);
                    message.push_str(win_locale::tr("本次系统接管已完整回滚。"));
                }
                Err(rollback_err) => {
                    let leftover = leftover_takeover_record(&state_dir, takeover_selection);
                    let mut recovery = manifest_without_takeover.clone();
                    recovery.takeover = leftover.clone();
                    if !leftover.is_empty()
                        && save_manifest(&summary.install_dir, &recovery).is_ok()
                    {
                        message.push_str(&win_locale::tr_format!(
                            "回滚系统接管失败（{rollback_err}）；未回滚项已记录在安装清单中，请运行卸载器恢复原系统设置后再重试。"
                        ));
                    } else {
                        message.push_str(&win_locale::tr_format!(
                            "回滚系统接管失败（{rollback_err}）；请勿手动删除备份目录 {}，请立即运行安装器并选择卸载以恢复原系统。",
                            takeover::backup_dir_display(&state_dir).display()
                        ));
                    }
                }
            }
            return Err(message);
        }
    }
    progress(win_locale::tr("安装完成"), 100, 100);

    Ok(InstallOutcome {
        summary,
        manifest,
        restore_point: info,
        restore_point_skip: skipped,
        takeover_summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_start_capture_never_injects_keyboard_or_opens_start() {
        let script = include_str!("../assets/capture-native-start-layout.ps1");
        assert!(!script.contains("keybd_event"));
        assert!(!script.contains("SendKey"));
        assert!(!script.contains("SendInput"));
        assert!(!script.contains("SendKeys"));
        assert!(script.contains("SKIP=start_not_open"));
    }

    #[test]
    fn restore_point_skip_reason_prefers_test_hook_and_skips_missing_components() {
        assert_eq!(
            restore_point_skip_reason(true, true),
            Some(RestorePointSkipReason::TestMode)
        );
        assert_eq!(
            restore_point_skip_reason(true, false),
            Some(RestorePointSkipReason::TestMode)
        );
        assert_eq!(
            restore_point_skip_reason(false, false),
            Some(RestorePointSkipReason::SystemRestoreUnavailable)
        );
        assert_eq!(restore_point_skip_reason(false, true), None);
    }

    #[test]
    fn preflight_rejects_empty_selection_before_side_effects() {
        let dir = env::temp_dir().join("winshell-installer-preflight-empty");
        let _ = std::fs::remove_dir_all(&dir);
        let err = preflight_install(
            &[],
            dir.to_string_lossy().as_ref(),
            &TakeoverSelection::none(),
        )
        .unwrap_err();
        assert!(err.contains("至少选择"));
        assert!(!dir.exists());
    }

    #[test]
    fn preflight_rejects_corrupt_manifest_before_restore_point() {
        let dir = env::temp_dir().join(format!(
            "winshell-installer-preflight-manifest-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::manifest::MANIFEST_FILE_NAME), "corrupt").unwrap();
        let err = preflight_install(
            &[ComponentId::Files],
            dir.to_string_lossy().as_ref(),
            &TakeoverSelection::none(),
        )
        .unwrap_err();
        assert!(err.contains("清单"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preflight_requires_component_for_selected_takeover() {
        let dir = env::temp_dir().join(format!(
            "winshell-installer-preflight-takeover-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let selection = TakeoverSelection {
            shell: true,
            file_manager: false,
            task_manager: false,
            services: Vec::new(),
        };
        let err = preflight_install(
            &[ComponentId::Files],
            dir.to_string_lossy().as_ref(),
            &selection,
        )
        .unwrap_err();
        assert!(err.contains("桌面与任务栏外壳"), "unexpected: {err}");
        assert!(!dir.exists());
    }

    #[test]
    fn preflight_allows_upgrade_of_active_takeover_manifest() {
        let dir = env::temp_dir().join(format!(
            "winshell-installer-preflight-active-upgrade-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("win-shell.exe"), "payload").unwrap();
        let existing = build_after_install(
            &dir,
            None,
            &[ComponentId::Taskmgr],
            &["win-shell.exe".to_string()],
            TakeoverRecord {
                features: vec![takeover::TakeoverFeature::TaskManager],
                services: Vec::new(),
            },
        )
        .unwrap();
        save_manifest(&dir, &existing).unwrap();
        // A bare workspace test build (`cargo test` without a staged
        // `target/installer-payload`) cannot embed win-shell.exe; only assert
        // the payload guard in that case. Full upgrade behaviour is exercised
        // when the payload is present (as in scripts/build-installer.ps1 output).
        if !payload::has_payload("win-shell.exe") {
            let err = preflight_install(
                &[ComponentId::Taskmgr],
                dir.to_string_lossy().as_ref(),
                &TakeoverSelection::none(),
            )
            .unwrap_err();
            assert!(err.contains("缺少嵌入文件"), "unexpected: {err}");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        // The same directory with active takeover used to be rejected before
        // restore-point creation; it is now accepted as an upgrade and returns
        // the existing manifest so the caller can restore first.
        let loaded = preflight_install(
            &[ComponentId::Taskmgr],
            dir.to_string_lossy().as_ref(),
            &TakeoverSelection::none(),
        )
        .unwrap()
        .expect("existing manifest");
        assert_eq!(
            loaded.takeover.features,
            vec![takeover::TakeoverFeature::TaskManager]
        );
        assert_eq!(
            loaded.takeover.restore_actions(),
            vec![RestoreAction::TaskManager]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
