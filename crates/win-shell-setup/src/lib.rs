//! Shell integration setup core (P4b/P4c).
//!
//! Everything here is designed so the risky parts (folder associations, the
//! per-user Shell value, per-user explorer App Paths redirect) can be exercised in
//! **drill mode** first: all logical registry paths are remapped under a
//! throwaway `HKCU\Software\win-shell-rs-drill\<id>` prefix, with the same
//! backup/restore code that production uses. The default `install` / `restore`
//! entry points keep production writes blocked; production mutation requires
//! the explicit `install_confirmed_production` / `restore_confirmed_production`
//! calls (CLI `--confirm-production`).
//!
//! Modules:
//! - [`registry`]: small RAII registry helpers (values of any type, keys).
//! - [`backup`]: serialisable snapshot of prior values (hex-encoded text).
//! - [`plan`]: what shell integration changes (folder routing, Shell, explorer App Paths).
//! - [`engine`]: dry-run / drill install-restore engine with automatic rollback
//!   if a write fails midway.
//! - [`policy`]: watchdog crash policy (3 restarts in 30 s, then restore).

#![cfg(windows)]

pub mod backup;
pub mod engine;
pub mod plan;
pub mod policy;
pub mod protected_backup;
pub mod registry;

pub use backup::{
    BackupSnapshot, LoadBackupError, SavedValue, load_snapshot, save_snapshot,
    validate_shell_snapshot_safety,
};
pub use engine::{
    ApplyOutcome, EngineError, HiveRouting, cleanup_drill, default_backup_path,
    default_restore_backup_path, install, install_confirmed_production,
    install_confirmed_production_for, restore, restore_confirmed_production, status,
};
pub use plan::{
    PlanFeatures, PlanOptions, PlannedValue, build_plan, build_plan_for, format_value,
    is_planned_target, plan_warnings, plan_warnings_for,
};
pub use policy::{CrashPolicy, WatchdogAction};
pub use protected_backup::{
    backup_scope_key, default_state_dir, protected_shell_backup_path_for_state_dir,
    resolve_production_restore_backup_path,
};
pub use registry::{Hive, RegValueData, RegistryBase};
