//! Install / restore engine for shell integration.
//!
//! Safety model:
//! - `install` / `restore` block production writes by default; callers must use
//!   the explicit `*_confirmed_production` entry points (CLI
//!   `--confirm-production`) after all preflight checks pass.
//! - Drill mode (`HiveRouting::Drill { id }`) remaps every logical target to
//!   `HKCU\Software\win-shell-rs-drill\<id>` so the full backup → write →
//!   restore → cleanup cycle can be exercised without touching real folder
//!   associations or the per-user Shell value.
//! - A backup file is mandatory before any write and is written atomically. If
//!   writing any value fails midway, already-written values are rolled back from
//!   the in-memory snapshot; the backup is removed only when every rollback
//!   succeeded.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::backup::{
    BackupSnapshot, LoadBackupError, SavedValue, load_snapshot, save_snapshot,
    validate_shell_snapshot_safety,
};
use crate::plan::{
    PlanFeatures, PlanOptions, PlannedValue, build_plan, build_plan_for, is_planned_target,
    plan_warnings_for,
};
use crate::registry::{Hive, RegistryBase};

fn win32_code(error: &windows::core::Error) -> u32 {
    let raw = error.code().0 as u32;
    if (raw >> 16) == 0x8007 {
        raw & 0xFFFF
    } else {
        raw
    }
}

/// Returns whether the current process token is elevated. Errors are Win32
/// error codes from `OpenProcessToken` / `GetTokenInformation`.
fn process_is_elevated() -> Result<bool, u32> {
    let mut token = HANDLE::default();
    if let Err(error) = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } {
        return Err(win32_code(&error));
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    unsafe {
        let _ = CloseHandle(token);
    }
    if let Err(error) = result {
        return Err(win32_code(&error));
    }
    Ok(returned as usize == std::mem::size_of::<TOKEN_ELEVATION>()
        && elevation.TokenIsElevated != 0)
}

fn elevation_gate_result(result: Result<bool, u32>, action: &str) -> Result<(), EngineError> {
    match result {
        Ok(true) => Ok(()),
        Ok(false) => err(win_locale::tr_format!(
            "生产{action}需要管理员权限（当前进程未提升）：为避免只写入部分 HKCU 项，未做任何修改。"
        )),
        Err(code) => err(win_locale::tr_format!(
            "无法检查管理员权限（Win32 错误 {code}）：为避免只写入部分 HKCU 项，未做任何修改。"
        )),
    }
}

fn ensure_elevated_for(action: &str) -> Result<(), EngineError> {
    elevation_gate_result(process_is_elevated(), action)
}

/// Where logical registry writes go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HiveRouting {
    /// Real HKCU/HKLM targets. Mutating calls are blocked in this phase.
    Production,
    /// Remap every logical target under `HKCU\Software\win-shell-rs-drill\<id>`.
    Drill { id: String },
}

impl HiveRouting {
    pub fn is_drill(&self) -> bool {
        matches!(self, HiveRouting::Drill { .. })
    }

    /// Base used for a logical hive in this routing.
    pub fn base_for(&self, logical: Hive) -> Result<RegistryBase, String> {
        match self {
            HiveRouting::Production => Ok(match logical {
                Hive::Hkcu => RegistryBase::hkcu(),
                Hive::Hklm => RegistryBase::hklm(),
            }),
            HiveRouting::Drill { id } => RegistryBase::hkcu_drill(id),
        }
    }

    /// The single drill base (for cleanup), if this is a drill routing.
    pub fn drill_base(&self) -> Option<RegistryBase> {
        match self {
            HiveRouting::Production => None,
            HiveRouting::Drill { id } => RegistryBase::hkcu_drill(id).ok(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineError(pub String);

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

fn err<T>(message: impl Into<String>) -> Result<T, EngineError> {
    Err(EngineError(message.into()))
}

/// Result of a dry-run/apply operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub dry_run: bool,
    pub backup_path: PathBuf,
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

/// Default backup location:
/// - `WIN_SHELL_INSTALL_BACKUP` overrides everything (used by tests/drills).
/// - Otherwise `%LOCALAPPDATA%\win-shell-rs\shell-backup.txt` (production) or
///   `shell-backup-<id>.txt` (drill, keeping the production backup untouched).
pub fn default_backup_path(routing: &HiveRouting) -> PathBuf {
    if let Some(override_path) = std::env::var_os("WIN_SHELL_INSTALL_BACKUP")
        && !override_path.is_empty()
    {
        return PathBuf::from(override_path);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("win-shell-rs");
    match routing {
        HiveRouting::Production => base.join("shell-backup.txt"),
        HiveRouting::Drill { id } => base.join(format!("shell-backup-{id}.txt")),
    }
}

/// Default backup resolved for a restore:
/// - `WIN_SHELL_INSTALL_BACKUP` still overrides everything;
/// - production prefers the ACL-protected ProgramData copy when present and
///   falls back to the legacy `%LOCALAPPDATA%` path for pre-migration installs;
/// - drill restores keep using the isolated drill backup.
pub fn default_restore_backup_path(routing: &HiveRouting) -> Result<PathBuf, String> {
    if std::env::var_os("WIN_SHELL_INSTALL_BACKUP").is_some_and(|value| !value.is_empty()) {
        return Ok(default_backup_path(routing));
    }
    match routing {
        HiveRouting::Production => {
            crate::protected_backup::resolve_production_restore_backup_path()
        }
        HiveRouting::Drill { .. } => Ok(default_backup_path(routing)),
    }
}

fn display_name(name: &str) -> &str {
    if name.is_empty() {
        win_locale::tr("(默认)")
    } else {
        name
    }
}

fn effective_location(routing: &HiveRouting, entry: &PlannedValue) -> String {
    match routing {
        HiveRouting::Production => entry.location(),
        HiveRouting::Drill { id } => RegistryBase::hkcu_drill(id)
            .map(|base| {
                format!(
                    r"HKCU\{}\{}",
                    base.full(&entry.subkey),
                    display_name(&entry.name)
                )
            })
            .unwrap_or_else(|_| entry.location()),
    }
}

fn block_real_apply<T>() -> Result<T, EngineError> {
    err(win_locale::tr(
        "真实整壳安装/恢复在本阶段已被安全锁定：请使用演练模式（--drill-root <id>），或加 --dry-run 查看计划。",
    ))
}

fn prune_empty_install_parents(routing: &HiveRouting) {
    // The install plan writes several nested keys below paths that may not
    // exist before installation. Restoring values deletes the leaf keys via
    // reverse-order entries, but intermediate parents such as
    // `Directory\Background\shell` (created only to host `OpenInWinShell`) are
    // not plan targets themselves and must be pruned explicitly when empty.
    if let Ok(base) = routing.base_for(Hive::Hkcu) {
        for subkey in [
            r"Software\Classes\Directory\Background\shell\OpenInWinShell\command",
            r"Software\Classes\Directory\Background\shell\OpenInWinShell",
            r"Software\Classes\Directory\Background\shell",
        ] {
            base.delete_key_if_empty(subkey);
        }
    }
}

fn timestamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format!("unix:{seconds}")
}

/// Runs the install plan.
///
/// `dry_run` only prints what would change. Production routing is blocked here;
/// use [`install_confirmed_production`] for a real production apply.
pub fn install(
    exe_dir: &Path,
    routing: &HiveRouting,
    backup_path: &Path,
    dry_run: bool,
) -> Result<ApplyOutcome, EngineError> {
    install_impl(
        exe_dir,
        routing,
        backup_path,
        dry_run,
        false,
        PlanFeatures::all(),
    )
}

/// Real production install, gated behind an explicit CLI confirmation flag.
/// Preflight rejects missing target executables before touching the registry.
pub fn install_confirmed_production(
    exe_dir: &Path,
    backup_path: &Path,
) -> Result<ApplyOutcome, EngineError> {
    install_confirmed_production_for(exe_dir, backup_path, PlanFeatures::all())
}

/// Real production install for a subset of shell integration features.
/// Returns actionable guidance when an IFEO `Debugger` write fails with
/// `ERROR_ACCESS_DENIED` (5) despite an elevated token. HIPS security suites
/// such as Huorong (`HipsDaemon`) hook registry writes to IFEO and return 5 even
/// though `Administrators` has FullControl in the ACL.
fn ifeo_block_hint(subkey: &str, code: u32) -> &'static str {
    if code == 5 && subkey.contains("Image File Execution Options") {
        win_locale::tr(
            "（检测到 IFEO 写入被拒绝：可能是火绒 HipsDaemon、360 等安全软件的 HIPS 主动防御在拦截 Image File Execution Options 修改。请在安全软件中将本安装器/WinShell 目录加入信任或临时关闭注册表/IFEO 防护后重试；若仅 Shell 接管受阻，也可使用安装器 `--shell-no-ifeo` 跳过 explorer IFEO 的策略接管模式）",
        )
    } else {
        ""
    }
}

pub fn install_confirmed_production_for(
    exe_dir: &Path,
    backup_path: &Path,
    features: PlanFeatures,
) -> Result<ApplyOutcome, EngineError> {
    install_impl(
        exe_dir,
        &HiveRouting::Production,
        backup_path,
        false,
        true,
        features,
    )
}

fn install_impl(
    exe_dir: &Path,
    routing: &HiveRouting,
    backup_path: &Path,
    dry_run: bool,
    allow_production: bool,
    features: PlanFeatures,
) -> Result<ApplyOutcome, EngineError> {
    let options = PlanOptions::new(exe_dir);
    let plan = if features == PlanFeatures::all() {
        build_plan(&options)
    } else {
        build_plan_for(&options, features)
    };
    let warnings = plan_warnings_for(&options, features);
    if dry_run {
        let mut lines = vec![win_locale::tr_format!(
            "[计划] 整壳安装（未写入任何注册表），模式={}，共 {} 项",
            if routing.is_drill() {
                win_locale::tr("演练")
            } else {
                win_locale::tr("生产-只读")
            },
            plan.len()
        )];
        for entry in &plan {
            lines.push(win_locale::tr_format!(
                "[计划] {} -> {}  ({})",
                effective_location(routing, entry),
                entry.data.display(),
                entry.description
            ));
        }
        lines.push(win_locale::tr_format!(
            "[计划] 备份文件: {}",
            backup_path.display()
        ));
        for warning in &warnings {
            lines.push(win_locale::tr_format!("[警告] {warning}"));
        }
        return Ok(ApplyOutcome {
            dry_run: true,
            backup_path: backup_path.to_path_buf(),
            lines,
            warnings,
        });
    }

    if !routing.is_drill() {
        if !allow_production {
            return block_real_apply();
        }
        // Fail closed before creating a backup or writing any registry value:
        // production applies go through the elevated installer helper, and
        // legacy backups (0.3.3/0.3.4) still contain HKLM entries on restore.
        ensure_elevated_for("安装")?;
        if !warnings.is_empty() {
            return err(win_locale::tr_format!(
                "生产安装前检查失败：{}；未做任何修改。",
                warnings.join("；")
            ));
        }
    }
    if backup_path.exists() {
        return err(win_locale::tr_format!(
            "备份文件已存在，已中止安装（未修改注册表）：{}。请先恢复/卸载，或指定新的备份路径。",
            backup_path.display()
        ));
    }

    // Capture every prior value before changing anything.
    let mut snapshot = BackupSnapshot::default();
    for entry in &plan {
        let base = routing.base_for(entry.hive).map_err(EngineError)?;
        let previous = base.read(&entry.subkey, &entry.name).map_err(|code| {
            EngineError(win_locale::tr_format!(
                "读取原值失败（Win32 错误 {code}）：{}",
                effective_location(routing, entry)
            ))
        })?;
        snapshot.entries.push(SavedValue::capture_with_key_state(
            entry.hive,
            &entry.subkey,
            &entry.name,
            base.key_exists(&entry.subkey),
            previous,
        ));
    }
    if let Err(error) = save_snapshot(backup_path, &snapshot) {
        return err(win_locale::tr_format!(
            "无法写入备份文件（{}），已中止安装，未修改注册表。",
            error
        ));
    }

    let mut applied: Vec<usize> = Vec::new();
    for (index, entry) in plan.iter().enumerate() {
        let base = routing.base_for(entry.hive).map_err(EngineError)?;
        match base.write(&entry.subkey, &entry.name, &entry.data) {
            Ok(()) => applied.push(index),
            Err(code) => {
                // Automatic rollback of everything already written.
                let mut rollback_failures = 0usize;
                for &done_index in applied.iter().rev() {
                    let done_entry = &plan[done_index];
                    let saved = &snapshot.entries[done_index];
                    if let Ok(base) = routing.base_for(done_entry.hive) {
                        let result = match (&saved.existed, &saved.value) {
                            (true, Some(value)) => {
                                base.write(&done_entry.subkey, &done_entry.name, value)
                            }
                            _ => base
                                .delete_value(&done_entry.subkey, &done_entry.name)
                                .map(|_| ()),
                        };
                        if result.is_ok() && !saved.existed {
                            if saved.key_existed {
                                let _ = base.ensure_key(&done_entry.subkey);
                            } else {
                                base.delete_key_if_empty(&done_entry.subkey);
                            }
                        }
                        if result.is_err() {
                            rollback_failures += 1;
                        }
                    } else {
                        rollback_failures += 1;
                    }
                }
                prune_empty_install_parents(routing);
                if rollback_failures == 0 {
                    let _ = std::fs::remove_file(backup_path);
                    return err(win_locale::tr_format!(
                        "写入失败（Win32 错误 {code}）：{}{}；已回滚 {} 项，备份文件已移除。",
                        effective_location(routing, entry),
                        ifeo_block_hint(&entry.subkey, code),
                        applied.len()
                    ));
                }
                return err(win_locale::tr_format!(
                    "写入失败（Win32 错误 {code}）：{}{}；已回滚 {} 项但其中 {rollback_failures} 项回滚失败，备份文件已保留以便人工恢复：{}",
                    effective_location(routing, entry),
                    ifeo_block_hint(&entry.subkey, code),
                    applied.len(),
                    backup_path.display()
                ));
            }
        }
    }

    let label = if routing.is_drill() {
        win_locale::tr("[演练]")
    } else {
        win_locale::tr("[生产]")
    };
    let mut lines = vec![win_locale::tr_format!(
        "{label} 整壳安装完成：写入 {} 项，备份 {} 项原值到 {}（time={}）",
        plan.len(),
        snapshot.existing_count(),
        backup_path.display(),
        timestamp()
    )];
    for entry in &plan {
        lines.push(win_locale::tr_format!(
            "{label} 已写入 {} -> {}",
            effective_location(routing, entry),
            entry.data.display()
        ));
    }
    for warning in &warnings {
        lines.push(win_locale::tr_format!("[警告] {warning}"));
    }
    Ok(ApplyOutcome {
        dry_run: false,
        backup_path: backup_path.to_path_buf(),
        lines,
        warnings,
    })
}

/// Restores values from a backup snapshot.
///
/// Production restore requires [`restore_confirmed_production`]; `dry_run`
/// only prints the plan in either routing.
pub fn restore(
    routing: &HiveRouting,
    backup_path: &Path,
    dry_run: bool,
) -> Result<ApplyOutcome, EngineError> {
    restore_impl(routing, backup_path, dry_run, false)
}

/// Real production restore, gated behind an explicit CLI confirmation flag.
pub fn restore_confirmed_production(backup_path: &Path) -> Result<ApplyOutcome, EngineError> {
    restore_impl(&HiveRouting::Production, backup_path, false, true)
}

fn restore_impl(
    routing: &HiveRouting,
    backup_path: &Path,
    dry_run: bool,
    allow_production: bool,
) -> Result<ApplyOutcome, EngineError> {
    if !dry_run && !routing.is_drill() && !allow_production {
        return block_real_apply();
    }
    if !dry_run && !routing.is_drill() {
        // Refuse before touching any HKCU value or deleting the backup: legacy
        // backups (0.3.3/0.3.4) still contain HKLM entries whose restore would
        // fail without elevation and leave a partial restore behind.
        ensure_elevated_for(win_locale::tr("恢复"))?;
    }
    let snapshot = match load_snapshot(backup_path) {
        Ok(snapshot) => snapshot,
        Err(LoadBackupError::NotFound) => {
            return err(win_locale::tr_format!(
                "未找到备份文件：{}。为避免误删系统设置，未做任何修改。",
                backup_path.display()
            ));
        }
        Err(error) => return err(win_locale::tr_format!("{error}；未做任何修改。")),
    };
    for entry in &snapshot.entries {
        if !is_planned_target(entry.hive, &entry.subkey, &entry.name) {
            let name = display_name(&entry.name);
            return err(win_locale::tr_format!(
                "备份文件损坏：包含不在整壳计划内的目标 {}（{}），未做任何修改。",
                entry.subkey,
                name
            ));
        }
    }
    validate_shell_snapshot_safety(&snapshot).map_err(EngineError)?;

    if dry_run {
        let mut lines = vec![win_locale::tr_format!(
            "[计划] 恢复整壳设置（未写入任何注册表），模式={}，备份 {} 项",
            if routing.is_drill() {
                win_locale::tr("演练")
            } else {
                win_locale::tr("生产-只读")
            },
            snapshot.entries.len()
        )];
        for entry in snapshot.entries.iter().rev() {
            let action = match (&entry.existed, &entry.value) {
                (true, Some(value)) => win_locale::tr_format!("恢复为 {}", value.display()),
                _ => win_locale::tr("删除（原来不存在）").to_string(),
            };
            lines.push(win_locale::tr_format!(
                "[计划] {} -> {action}",
                logical_location(routing, &entry.hive, &entry.subkey, &entry.name)
            ));
        }
        lines.push(win_locale::tr_format!(
            "[计划] 删除备份文件: {}",
            backup_path.display()
        ));
        return Ok(ApplyOutcome {
            dry_run: true,
            backup_path: backup_path.to_path_buf(),
            lines,
            warnings: Vec::new(),
        });
    }

    let label = if routing.is_drill() {
        win_locale::tr("[演练]")
    } else {
        win_locale::tr("[生产]")
    };
    let mut lines = vec![win_locale::tr_format!(
        "{label} 开始恢复 {} 项注册表原值（time={}）",
        snapshot.entries.len(),
        timestamp()
    )];
    let mut failures: Vec<String> = Vec::new();
    for entry in snapshot.entries.iter().rev() {
        let base = match routing.base_for(entry.hive) {
            Ok(base) => base,
            Err(message) => {
                failures.push(message);
                continue;
            }
        };
        let location = logical_location_from_base(&base, &entry.subkey, &entry.name);
        let result = match (&entry.existed, &entry.value) {
            (true, Some(value)) => base.write(&entry.subkey, &entry.name, value).map(|_| ()),
            _ => base.delete_value(&entry.subkey, &entry.name).map(|_| ()),
        };
        match result {
            Ok(()) => {
                if !entry.existed {
                    if entry.key_existed {
                        if let Err(code) = base.ensure_key(&entry.subkey) {
                            failures.push(win_locale::tr_format!(
                                "{location} 恢复空键失败（Win32 错误 {code}）"
                            ));
                            continue;
                        }
                    } else {
                        base.delete_key_if_empty(&entry.subkey);
                    }
                }
                lines.push(format!(
                    "{label} {} -> {}",
                    location,
                    if entry.existed {
                        win_locale::tr("已恢复原值")
                    } else {
                        win_locale::tr("已删除（原不存在）")
                    }
                ));
            }
            Err(code) => failures.push(win_locale::tr_format!(
                "{location} 恢复失败（Win32 错误 {code}）"
            )),
        }
    }
    if !failures.is_empty() {
        return err(win_locale::tr_format!(
            "恢复失败（{} 项）：{}；备份文件已保留以便重试。",
            failures.len(),
            failures.join("；")
        ));
    }

    prune_empty_install_parents(routing);
    // The drill container is intentionally left in its restored (prior) state
    // so the drill can inspect it; callers remove it with `cleanup_drill`.
    match std::fs::remove_file(backup_path) {
        Ok(()) => lines.push(win_locale::tr_format!(
            "{label} 已删除备份文件: {}",
            backup_path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            lines.push(win_locale::tr_format!("{label} 备份文件已不存在"));
        }
        Err(error) => {
            return err(win_locale::tr_format!(
                "注册表已恢复，但删除备份文件失败（{error}）：{}",
                backup_path.display()
            ));
        }
    }
    Ok(ApplyOutcome {
        dry_run: false,
        backup_path: backup_path.to_path_buf(),
        lines,
        warnings: Vec::new(),
    })
}

fn logical_location(routing: &HiveRouting, hive: &Hive, subkey: &str, name: &str) -> String {
    match routing.base_for(*hive) {
        Ok(base) => logical_location_from_base(&base, subkey, name),
        Err(_) => format!(r"{}\{}\{}", hive.label(), subkey, display_name(name)),
    }
}

fn logical_location_from_base(base: &RegistryBase, subkey: &str, name: &str) -> String {
    format!(
        r"{}\{}\{}",
        base.hive.label(),
        base.full(subkey),
        display_name(name)
    )
}

/// Removes the throwaway drill registry container (drill routing only).
pub fn cleanup_drill(routing: &HiveRouting) -> Result<Vec<String>, EngineError> {
    let Some(base) = routing.drill_base() else {
        return err(win_locale::tr("仅演练模式允许清理演练注册表容器"));
    };
    base.cleanup_drill_tree().map_err(|code| {
        EngineError(win_locale::tr_format!(
            "清理演练容器 HKCU\\{} 失败（Win32 错误 {code}）",
            base.prefix
        ))
    })?;
    Ok(vec![win_locale::tr_format!(
        "[演练] 已清理演练容器 HKCU\\{}",
        base.prefix
    )])
}

/// Read-only status of every planned target plus backup health.
pub fn status(
    exe_dir: &Path,
    routing: &HiveRouting,
    backup_path: &Path,
) -> Result<Vec<String>, EngineError> {
    let options = PlanOptions::new(exe_dir);
    let plan = build_plan(&options);
    let mut lines = vec![win_locale::tr_format!(
        "整壳设置状态（模式={}）",
        if routing.is_drill() {
            win_locale::tr("演练")
        } else {
            win_locale::tr("生产-只读")
        }
    )];
    for entry in &plan {
        let base = routing.base_for(entry.hive).map_err(EngineError)?;
        let location = effective_location(routing, entry);
        match base.read(&entry.subkey, &entry.name) {
            Ok(Some(value)) => lines.push(format!("{location} = {}", value.display())),
            Ok(None) => lines.push(win_locale::tr_format!("{location} = （未设置）")),
            Err(code) => lines.push(win_locale::tr_format!(
                "{location} = （读取失败，Win32 错误 {code}）"
            )),
        }
    }
    match load_snapshot(backup_path) {
        Ok(snapshot) => lines.push(win_locale::tr_format!(
            "备份文件: {}（{} 项，其中 {} 项原有值）",
            backup_path.display(),
            snapshot.entries.len(),
            snapshot.existing_count()
        )),
        Err(LoadBackupError::NotFound) => {
            lines.push(win_locale::tr_format!(
                "备份文件: {}（不存在）",
                backup_path.display()
            ));
        }
        Err(error) => lines.push(win_locale::tr_format!(
            "备份文件: {}（{error}）",
            backup_path.display()
        )),
    }
    for warning in plan_warnings_for(&options, PlanFeatures::all()) {
        lines.push(win_locale::tr_format!("[警告] {warning}"));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::RegValueData;

    fn unique_id(tag: &str) -> String {
        format!("eng-{tag}-{}", std::process::id())
    }

    fn temp_backup(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("win-shell-setup-{tag}-{}.bak", std::process::id()))
    }

    fn exe_dir() -> PathBuf {
        PathBuf::from(r"C:\Program Files\Win Shell")
    }

    #[test]
    fn dry_run_plan_touches_nothing() {
        let id = unique_id("dry");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("dry");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();

        let outcome = install(&exe_dir(), &routing, &backup, true).unwrap();
        assert!(outcome.dry_run);
        assert!(
            outcome
                .lines
                .iter()
                .any(|line| line.contains("Directory\\shell"))
        );
        assert!(
            outcome
                .lines
                .iter()
                .any(|line| line.contains("--path \"%1\""))
        );
        assert!(
            outcome
                .lines
                .iter()
                .any(|line| line.contains("App Paths\\explorer.exe"))
        );
        assert!(
            outcome
                .lines
                .iter()
                .all(|line| !line.contains("Image File Execution Options"))
        );
        assert!(
            outcome
                .lines
                .iter()
                .any(|line| line.contains("Policies\\System\\Shell"))
        );
        assert!(!backup.exists());
        assert_eq!(
            base.read(r"Software\Classes\Directory\shell", "").unwrap(),
            None
        );
    }

    #[test]
    fn production_real_apply_is_blocked() {
        let backup = temp_backup("prod");
        let _ = std::fs::remove_file(&backup);
        let error = install(&exe_dir(), &HiveRouting::Production, &backup, false).unwrap_err();
        assert!(error.0.contains("安全锁定"));
        assert!(!backup.exists());
        let error = restore(&HiveRouting::Production, &backup, false).unwrap_err();
        assert!(error.0.contains("安全锁定"));
    }

    #[test]
    fn elevation_gate_rejects_non_elevated_and_token_errors() {
        let error = elevation_gate_result(Ok(false), "恢复").unwrap_err();
        assert!(error.0.contains("管理员权限"));
        assert!(error.0.contains("未做任何修改"));
        let error = elevation_gate_result(Err(5), "安装").unwrap_err();
        assert!(error.0.contains("Win32 错误 5"));
        assert!(error.0.contains("未做任何修改"));
        assert!(elevation_gate_result(Ok(true), "恢复").is_ok());
        // The runtime token probe itself must succeed on Windows.
        assert!(process_is_elevated().is_ok());
    }

    #[test]
    fn drill_install_and_restore_round_trip_restores_previous_values() {
        let id = unique_id("flow");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("flow");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();

        // Pre-seed a couple of existing values to prove verbatim restoration.
        let old_dir = RegValueData::Sz(r#""C:\Windows\explorer.exe" "%1""#.into());
        base.write(r"Software\Classes\Directory\shell", "", &old_dir)
            .unwrap();
        let old_shell = RegValueData::Sz(r"C:\Windows\explorer.exe".into());
        base.write(
            r"Software\Microsoft\Windows\CurrentVersion\Policies\System",
            "Shell",
            &old_shell,
        )
        .unwrap();
        let old_ifeo = RegValueData::Sz(r#""C:\old\debug.exe""#.into());
        base.write(
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
            "Debugger",
            &old_ifeo,
        )
        .unwrap();
        let old_app_path = RegValueData::Sz(r#""C:\old\explorer.exe""#.into());
        base.write(crate::plan::EXPLORER_APP_PATH_SUBKEY, "", &old_app_path)
            .unwrap();
        let old_this_pc = RegValueData::Sz(r#""C:\old\open.exe" %1"#.into());
        base.write(
            crate::plan::THIS_PC_CLSID_OPEN_COMMAND_SUBKEY,
            "",
            &old_this_pc,
        )
        .unwrap();

        // Pre-seed a pre-existing empty key (no default value) to verify V2 backup
        // restores key existence as well as values.
        base.ensure_key(r"Software\Classes\Folder\shell").unwrap();

        let outcome = install(&exe_dir(), &routing, &backup, false).unwrap();
        assert!(!outcome.dry_run);
        assert!(backup.exists());
        let installed_dir = base.read(r"Software\Classes\Directory\shell", "").unwrap();
        assert_eq!(
            installed_dir,
            Some(RegValueData::Sz("OpenInWinShell".into()))
        );
        let installed_cmd = base
            .read(
                r"Software\Classes\Directory\shell\OpenInWinShell\command",
                "",
            )
            .unwrap()
            .unwrap();
        assert!(installed_cmd.display().contains(r#"--path "%1""#));
        let installed_app_path = base
            .read(crate::plan::EXPLORER_APP_PATH_SUBKEY, "")
            .unwrap()
            .unwrap();
        assert!(
            installed_app_path
                .display()
                .contains("win-shell-launcher.exe")
        );
        let installed_this_pc = base
            .read(crate::plan::THIS_PC_CLSID_OPEN_COMMAND_SUBKEY, "")
            .unwrap()
            .unwrap();
        assert!(installed_this_pc.display().contains("files --this-pc"));
        let installed_ifeo = base
            .read(
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
                "Debugger",
            )
            .unwrap();
        // The per-user plan must not overwrite the legacy machine-wide IFEO
        // value; only the restore of an old backup removes it.
        assert_eq!(installed_ifeo, Some(old_ifeo.clone()));
        let snapshot = load_snapshot(&backup).unwrap();
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.hive == Hive::Hkcu),
            "new install plan must contain only per-user HKCU entries"
        );

        // Second install must refuse to overwrite an existing backup.
        let second = install(&exe_dir(), &routing, &backup, false).unwrap_err();
        assert!(second.0.contains("备份文件已存在"));

        let restored = restore(&routing, &backup, false).unwrap();
        assert!(!restored.dry_run);
        assert!(!backup.exists());
        assert_eq!(
            base.read(r"Software\Classes\Directory\shell", "").unwrap(),
            Some(old_dir)
        );
        assert_eq!(
            base.read(
                r"Software\Microsoft\Windows\CurrentVersion\Policies\System",
                "Shell"
            )
            .unwrap(),
            Some(old_shell)
        );
        assert_eq!(
            base.read(
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
                "Debugger"
            )
            .unwrap(),
            Some(old_ifeo)
        );
        assert_eq!(
            base.read(crate::plan::EXPLORER_APP_PATH_SUBKEY, "")
                .unwrap(),
            Some(old_app_path)
        );
        assert_eq!(
            base.read(crate::plan::THIS_PC_CLSID_OPEN_COMMAND_SUBKEY, "")
                .unwrap(),
            Some(old_this_pc)
        );
        // Pre-existing empty Folder\shell key must still exist (without a value).
        assert!(
            base.key_exists(r"Software\Classes\Folder\shell"),
            "pre-existing empty Folder\\shell key was deleted"
        );
        assert_eq!(
            base.read(r"Software\Classes\Folder\shell", "").unwrap(),
            None
        );
        assert!(!base.key_exists(r"Software\Classes\Directory\Background\shell"),);
        // Empty keys created by the drill install were pruned; prior values stay.
        assert_eq!(
            base.read(r"Software\Classes\Directory\shell\OpenInWinShell", "")
                .unwrap(),
            None
        );
        assert!(
            !base.key_exists(r"Software\Classes\Directory\Background\shell"),
            "empty Background\\shell parent left behind"
        );
        assert!(cleanup_drill(&routing).is_ok());
        assert_eq!(
            base.read(r"Software\Classes\Directory\shell", "").unwrap(),
            None
        );
    }

    #[test]
    fn restore_refuses_missing_or_corrupt_backup() {
        let id = unique_id("badbackup");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("badbackup");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();

        let missing = restore(&routing, &backup, false).unwrap_err();
        assert!(missing.0.contains("未找到备份文件"));

        std::fs::write(&backup, "CORRUPT").unwrap();
        base.write(
            r"Software\Classes\Directory\shell",
            "",
            &RegValueData::Sz("OpenInWinShell".into()),
        )
        .unwrap();
        let corrupt = restore(&routing, &backup, false).unwrap_err();
        assert!(corrupt.0.contains("备份文件损坏"));
        // Nothing was modified by the refused restore.
        assert_eq!(
            base.read(r"Software\Classes\Directory\shell", "").unwrap(),
            Some(RegValueData::Sz("OpenInWinShell".into()))
        );
        let _ = std::fs::remove_file(&backup);
        let _ = base.cleanup_drill_tree();
    }

    #[test]
    fn dry_run_restore_lists_actions_without_writing() {
        let id = unique_id("dryrestore");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("dryrestore");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();
        install(&exe_dir(), &routing, &backup, false).unwrap();
        let outcome = restore(&routing, &backup, true).unwrap();
        assert!(outcome.dry_run);
        assert!(
            outcome
                .lines
                .iter()
                .any(|line| line.contains("删除备份文件"))
        );
        assert!(backup.exists());
        assert_eq!(
            base.read(r"Software\Classes\Directory\shell", "").unwrap(),
            Some(RegValueData::Sz("OpenInWinShell".into()))
        );
        restore(&routing, &backup, false).unwrap();
        cleanup_drill(&routing).unwrap();
    }

    #[test]
    fn restore_refuses_backup_with_unknown_target_before_writing() {
        let id = unique_id("foreign");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("foreign");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();

        let snapshot = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hkcu,
                r"Software\Classes\ForeignTarget",
                "Evil",
                Some(RegValueData::Sz("x".into())),
            )],
        };
        save_snapshot(&backup, &snapshot).unwrap();
        let error = restore(&routing, &backup, false).unwrap_err();
        assert!(error.0.contains("不在整壳计划内"));
        assert!(backup.exists());
        assert_eq!(
            base.read(r"Software\Classes\ForeignTarget", "Evil")
                .unwrap(),
            None
        );
        let _ = std::fs::remove_file(&backup);
        cleanup_drill(&routing).unwrap();
    }

    #[test]
    fn legacy_winlogon_shell_backup_entry_is_restored() {
        let id = unique_id("legacywinlogon");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("legacywinlogon");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();

        // 0.3.3 wrote HKLM Winlogon\Shell; its backups must still restore the
        // original explorer.exe after 0.3.4 stopped writing that value.
        let winlogon_key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
        let original = RegValueData::Sz("explorer.exe".into());
        let snapshot = BackupSnapshot {
            entries: vec![SavedValue::capture(
                Hive::Hklm,
                winlogon_key,
                "Shell",
                Some(original.clone()),
            )],
        };
        save_snapshot(&backup, &snapshot).unwrap();
        base.write(
            winlogon_key,
            "Shell",
            &RegValueData::Sz(r#""C:\old\win-shell.exe""#.into()),
        )
        .unwrap();

        restore(&routing, &backup, false).unwrap();
        assert_eq!(base.read(winlogon_key, "Shell").unwrap(), Some(original));
        assert!(!backup.exists());
        cleanup_drill(&routing).unwrap();
    }

    #[test]
    fn legacy_explorer_ifeo_backup_entry_is_restored_and_key_removed() {
        let id = unique_id("legacyifeo");
        let routing = HiveRouting::Drill { id: id.clone() };
        let backup = temp_backup("legacyifeo");
        let _ = std::fs::remove_file(&backup);
        let base = RegistryBase::hkcu_drill(&id).unwrap();
        let _ = base.cleanup_drill_tree();

        // 0.3.4 backups carry HKLM IFEO\explorer.exe Debugger; restoring them
        // must delete the value (original absent) and the now-empty key.
        let ifeo_key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe";
        let snapshot = BackupSnapshot {
            entries: vec![SavedValue::capture(Hive::Hklm, ifeo_key, "Debugger", None)],
        };
        save_snapshot(&backup, &snapshot).unwrap();
        base.write(
            ifeo_key,
            "Debugger",
            &RegValueData::Sz(r#""C:\old\win-shell-launcher.exe""#.into()),
        )
        .unwrap();

        restore(&routing, &backup, false).unwrap();
        assert_eq!(base.read(ifeo_key, "Debugger").unwrap(), None);
        assert!(!base.key_exists(ifeo_key));
        assert!(!backup.exists());
        cleanup_drill(&routing).unwrap();
    }

    #[test]
    fn ifeo_access_denied_hint_explains_hips_block_and_policy_mode() {
        let hint = ifeo_block_hint(
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
            5,
        );
        assert!(hint.contains("HIPS"));
        assert!(hint.contains("--shell-no-ifeo"));
        assert!(ifeo_block_hint("Software\\Classes\\Directory\\shell", 5).is_empty());
        assert!(ifeo_block_hint(
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
            2
        )
        .is_empty());
    }
}
