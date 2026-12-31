//! Post-install system takeover orchestration.
//!
//! The guided installer copies components first, then elevates itself once
//! (`--takeover-helper`) to apply the selected takeover items atomically:
//! * Shell: per-user Shell policy + per-user explorer App Paths redirect,
//!   launch `win-shell.exe host`
//!   with the interactive user's token, verify its desktop/taskbar windows and
//!   `Shell_TrayWnd`, then end the native `explorer.exe` in the same session.
//! * File manager: folder default verbs / background verb routed to
//!   `win-shell.exe files`.
//! * Task manager: per-user `HKCU\...\App Paths\taskmgr.exe` redirected to
//!   an installed `win-taskmgr-launcher.exe` copy (same launcher binary,
//!   filename selects `win-shell.exe taskmgr`); a legacy HKLM IFEO backup from
//!   older versions is still restored on upgrade/uninstall and any stale
//!   WinShell-owned HKLM IFEO value is cleaned up.
//! * Optional services: record start type + running state, stop and disable
//!   WSearch / SysMain / DiagTrack / WerSvc.
//!
//! Any failure rolls back every system change made in this run (and restarts
//! explorer with the saved user token when the shell had already been
//! switched). Uninstall restores the recorded state through
//! `--takeover-restore-helper` before deleting files; the caller launches the
//! native explorer again with its normal (non-elevated) token after the helper
//! returns.

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE, HLOCAL, HWND, LPARAM, LUID,
    LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    ConvertStringSidToSidW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, DuplicateTokenEx,
    GetSecurityDescriptorDacl, GetTokenInformation, LookupPrivilegeValueW,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SE_PRIVILEGE_ENABLED, SECURITY_ATTRIBUTES, SecurityImpersonation, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_ALL_ACCESS, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TokenElevation, TokenPrimary,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, ENUM_SERVICE_TYPE, OpenSCManagerW,
    OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_CHANGE_CONFIG, SERVICE_CONTROL_STOP, SERVICE_DISABLED,
    SERVICE_ERROR, SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
    SERVICE_START, SERVICE_START_PENDING, SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_STOP,
    SERVICE_STOPPED,
};
use windows::Win32::System::Threading::{
    CreateProcessW, CreateProcessWithTokenW, GetCurrentProcess, GetCurrentProcessId,
    LOGON_WITH_PROFILE, OpenProcess, OpenProcessToken, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_ProgramData, KNOWN_FOLDER_FLAG, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SW_HIDE,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

#[cfg(test)]
use win_shell_setup::Hive;
use win_shell_setup::{
    PlanFeatures, RegValueData, RegistryBase, install_confirmed_production_for, load_snapshot,
    restore_confirmed_production, save_snapshot, validate_shell_snapshot_safety,
};

use crate::components::ComponentId;

pub const TAKEOVER_HELPER_FLAG: &str = "--takeover-helper";
pub const TAKEOVER_RESTORE_HELPER_FLAG: &str = "--takeover-restore-helper";
pub const STATE_DIR_OVERRIDE_ENV: &str = "WINSHELL_INSTALLER_STATE_DIR";

const WAIT_HELPER_APPLY_MS: u32 = 240_000;
const WAIT_HELPER_RESTORE_MS: u32 = 180_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WMI_TERMINATE_TIMEOUT: Duration = Duration::from_secs(20);
const HRESULT_CANCELLED_UAC: u32 = 0x8007_04C7;
const TASKMGR_IFEO_KEY: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
const TASKMGR_APP_PATH_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\App Paths\taskmgr.exe";
const TASKMGR_LAUNCHER_FILE: &str = "win-taskmgr-launcher.exe";
const SERVICES_BACKUP_HEADER: &str = "WINSHELL_SERVICES_BACKUP_V1";
const TASKMGR_BACKUP_HEADER_V2: &str = "WINSHELL_TASKMGR_BACKUP_V2";
const TASKMGR_BACKUP_HEADER_EXISTED: &str = "debugger_existed=1";
const TASKMGR_BACKUP_HEADER_ABSENT: &str = "debugger_existed=0";

// ---------------------------------------------------------------------------
// Selection model (GUI, CLI, manifest)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TakeoverFeature {
    Shell,
    FileManager,
    TaskManager,
}

impl TakeoverFeature {
    pub const ALL: [Self; 3] = [Self::Shell, Self::FileManager, Self::TaskManager];

    pub fn id(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::FileManager => "files",
            Self::TaskManager => "taskmgr",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "shell" | "host" | "desktop" => Some(Self::Shell),
            "files" | "filemanager" | "file-manager" | "explorer" => Some(Self::FileManager),
            "taskmgr" | "taskmanager" | "task-manager" => Some(Self::TaskManager),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Shell => win_locale::tr("接管桌面与任务栏外壳"),
            Self::FileManager => win_locale::tr("接管文件管理器"),
            Self::TaskManager => win_locale::tr("接管任务管理器"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Shell => {
                win_locale::tr("立即启用 WinShell 桌面、任务栏与开始菜单，并退出原 explorer.exe")
            }
            Self::FileManager => {
                win_locale::tr("文件夹默认用 WinShell 文件资源管理器打开（含右键菜单）")
            }
            Self::TaskManager => win_locale::tr("打开任务管理器时默认进入 WinShell 任务管理器"),
        }
    }

    pub fn required_files(self) -> &'static [&'static str] {
        match self {
            Self::Shell => &["win-shell.exe", "win-shell-launcher.exe"],
            Self::FileManager => &["win-shell.exe"],
            Self::TaskManager => &["win-shell.exe", "win-shell-launcher.exe"],
        }
    }

    pub fn required_components(self) -> &'static [ComponentId] {
        match self {
            Self::Shell => &[ComponentId::Host],
            Self::FileManager => &[ComponentId::Files, ComponentId::Host],
            Self::TaskManager => &[ComponentId::Taskmgr],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OptionalService {
    WSearch,
    SysMain,
    DiagTrack,
    WerSvc,
}

impl OptionalService {
    pub const ALL: [Self; 4] = [Self::WSearch, Self::SysMain, Self::DiagTrack, Self::WerSvc];

    pub fn name(self) -> &'static str {
        match self {
            Self::WSearch => "WSearch",
            Self::SysMain => "SysMain",
            Self::DiagTrack => "DiagTrack",
            Self::WerSvc => "WerSvc",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let lower = value.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|service| service.name().to_ascii_lowercase() == lower)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::WSearch => "Windows Search（WSearch）",
            Self::SysMain => win_locale::tr("SysMain 内存预读（SysMain）"),
            Self::DiagTrack => win_locale::tr("连接用户体验与遥测（DiagTrack）"),
            Self::WerSvc => win_locale::tr("Windows 错误报告（WerSvc）"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::WSearch => win_locale::tr("停止并禁用搜索索引服务，降低后台内存与磁盘占用"),
            Self::SysMain => win_locale::tr("停止并禁用预读服务，可降低后台磁盘与内存占用"),
            Self::DiagTrack => win_locale::tr("停止并禁用遥测收集服务，减少后台上报占用"),
            Self::WerSvc => win_locale::tr("停止并禁用错误报告服务，减少后台崩溃上报占用"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakeoverSelection {
    pub shell: bool,
    pub file_manager: bool,
    pub task_manager: bool,
    pub services: Vec<OptionalService>,
}

impl TakeoverSelection {
    #[cfg(test)]
    pub fn none() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        !self.shell && !self.file_manager && !self.task_manager && self.services.is_empty()
    }

    pub fn features(&self) -> Vec<TakeoverFeature> {
        let mut result = Vec::new();
        if self.shell {
            result.push(TakeoverFeature::Shell);
        }
        if self.file_manager {
            result.push(TakeoverFeature::FileManager);
        }
        if self.task_manager {
            result.push(TakeoverFeature::TaskManager);
        }
        result
    }

    pub fn features_csv(&self) -> String {
        let features = self.features();
        if features.is_empty() {
            return "none".to_string();
        }
        features
            .iter()
            .map(|feature| feature.id())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn services_csv(&self) -> String {
        if self.services.is_empty() {
            return "none".to_string();
        }
        self.services
            .iter()
            .map(|service| service.name())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn parse_features_csv(csv: &str) -> Result<(bool, bool, bool), String> {
        let mut shell = false;
        let mut file_manager = false;
        let mut task_manager = false;
        for token in csv.split(',') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            if token.eq_ignore_ascii_case("all") {
                shell = true;
                file_manager = true;
                task_manager = true;
                continue;
            }
            if token.eq_ignore_ascii_case("none") {
                continue;
            }
            let Some(feature) = TakeoverFeature::parse(token) else {
                return Err(win_locale::tr_format!("未知接管项：{token}"));
            };
            match feature {
                TakeoverFeature::Shell => shell = true,
                TakeoverFeature::FileManager => file_manager = true,
                TakeoverFeature::TaskManager => task_manager = true,
            }
        }
        Ok((shell, file_manager, task_manager))
    }

    pub fn parse_services_csv(csv: &str) -> Result<Vec<OptionalService>, String> {
        let mut result = Vec::new();
        for token in csv.split(',') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            if token.eq_ignore_ascii_case("all") {
                for service in OptionalService::ALL {
                    if !result.contains(&service) {
                        result.push(service);
                    }
                }
                continue;
            }
            if token.eq_ignore_ascii_case("none") {
                continue;
            }
            let Some(service) = OptionalService::parse(token) else {
                return Err(win_locale::tr_format!(
                    "未知服务：{token}（可选 WSearch、SysMain、DiagTrack、WerSvc）"
                ));
            };
            if !result.contains(&service) {
                result.push(service);
            }
        }
        Ok(result)
    }

    pub fn from_cli_csv(
        features_csv: Option<&str>,
        services_csv: Option<&str>,
    ) -> Result<Self, String> {
        let (shell, file_manager, task_manager) =
            Self::parse_features_csv(features_csv.unwrap_or("none"))?;
        let services = Self::parse_services_csv(services_csv.unwrap_or("none"))?;
        Ok(Self {
            shell,
            file_manager,
            task_manager,
            services,
        })
    }

    pub fn validate_features(&self, available_components: &[ComponentId]) -> Result<(), String> {
        for feature in self.features() {
            if !feature
                .required_components()
                .iter()
                .any(|component| available_components.contains(component))
            {
                return Err(match feature {
                    TakeoverFeature::Shell => {
                        win_locale::tr("接管桌面与任务栏外壳需要同时安装“桌面与任务栏外壳”组件（host）").to_string()
                    }
                    TakeoverFeature::FileManager => {
                        win_locale::tr("接管文件管理器需要同时安装文件资源管理器（files）或桌面与任务栏外壳（host）组件").to_string()
                    }
                    TakeoverFeature::TaskManager => {
                        win_locale::tr("接管任务管理器需要同时安装任务管理器（taskmgr）组件").to_string()
                    }
                });
            }
        }
        Ok(())
    }

    /// Verifies the shared executable and helper files exist in the install
    /// directory before the elevated helper touches system settings.
    pub fn validate_files(&self, available_files: &[String]) -> Result<(), String> {
        for feature in self.features() {
            for required in feature.required_files() {
                if !available_files.iter().any(|file| file == required) {
                    return Err(win_locale::tr_format!(
                        "无法{}：安装目录缺少 {}，请先安装对应组件",
                        feature.title(),
                        required
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TakeoverRecord {
    pub features: Vec<TakeoverFeature>,
    pub services: Vec<OptionalService>,
}

impl TakeoverRecord {
    pub fn from_selection(selection: &TakeoverSelection) -> Self {
        Self {
            features: selection.features(),
            services: canonical_services(&selection.services),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.features.is_empty() && self.services.is_empty()
    }

    pub fn has_feature(&self, feature: TakeoverFeature) -> bool {
        self.features.contains(&feature)
    }

    pub fn canonical(&self) -> Self {
        let mut features: Vec<TakeoverFeature> = TakeoverFeature::ALL
            .into_iter()
            .filter(|feature| self.features.contains(feature))
            .collect();
        features.sort();
        Self {
            features,
            services: canonical_services(&self.services),
        }
    }

    /// Every restore action needed to return the system to its pre-takeover
    /// state. Used when upgrading an already-active install: restore first so
    /// old binaries are unlocked and backups are consumed, then install new
    /// files and re-apply the selected takeover cleanly.
    pub fn restore_actions(&self) -> Vec<RestoreAction> {
        let record = self.canonical();
        let mut actions = Vec::new();
        if record.has_feature(TakeoverFeature::Shell) {
            actions.push(RestoreAction::Shell);
        } else if record.has_feature(TakeoverFeature::FileManager) {
            actions.push(RestoreAction::Files);
        }
        if record.has_feature(TakeoverFeature::TaskManager) {
            actions.push(RestoreAction::TaskManager);
        }
        if !record.services.is_empty() {
            actions.push(RestoreAction::Services);
        }
        actions.sort();
        actions
    }
}

fn canonical_services(services: &[OptionalService]) -> Vec<OptionalService> {
    let mut result: Vec<OptionalService> = OptionalService::ALL
        .into_iter()
        .filter(|service| services.contains(service))
        .collect();
    result.sort();
    result
}

/// One atomic restore unit handled by the elevated uninstall helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RestoreAction {
    Shell,
    Files,
    TaskManager,
    Services,
}

impl RestoreAction {
    pub fn id(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Files => "files",
            Self::TaskManager => "taskmgr",
            Self::Services => "services",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "shell" => Some(Self::Shell),
            "files" | "filemanager" => Some(Self::Files),
            "taskmgr" | "taskmanager" => Some(Self::TaskManager),
            "services" => Some(Self::Services),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Shell => win_locale::tr("桌面与任务栏外壳"),
            Self::Files => win_locale::tr("文件夹默认打开方式"),
            Self::TaskManager => win_locale::tr("任务管理器接管"),
            Self::Services => win_locale::tr("已停用的系统服务"),
        }
    }
}

pub fn parse_actions_csv(csv: &str) -> Result<Vec<RestoreAction>, String> {
    let mut actions = Vec::new();
    for token in csv.split(',') {
        let token = token.trim();
        if token.is_empty() || token.eq_ignore_ascii_case("none") {
            continue;
        }
        let Some(action) = RestoreAction::parse(token) else {
            return Err(win_locale::tr_format!("未知恢复动作：{token}"));
        };
        if !actions.contains(&action) {
            actions.push(action);
        }
    }
    actions.sort();
    Ok(actions)
}

pub fn actions_csv(actions: &[RestoreAction]) -> String {
    if actions.is_empty() {
        "none".to_string()
    } else {
        actions
            .iter()
            .map(|action| action.id())
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UninstallTakeoverPlan {
    pub actions: Vec<RestoreAction>,
    pub updated_record: TakeoverRecord,
    pub restart_explorer: bool,
}

/// Decides which takeover items must be restored for an uninstall plan.
///
/// The registry snapshot created by `win-shell-setup` is one unit (shell and
/// folder verbs share it), so removing the Host component or losing the last
/// files provider restores the whole snapshot and clears both record flags.
/// Services are restored when no components remain. Task manager IFEO is
/// restored as soon as the Taskmgr component is removed.
pub fn plan_uninstall_restore(
    record: &TakeoverRecord,
    remaining_components: &[ComponentId],
) -> UninstallTakeoverPlan {
    let record = record.canonical();
    let keep_host = remaining_components.contains(&ComponentId::Host);
    let keep_files_provider = keep_host || remaining_components.contains(&ComponentId::Files);
    let mut actions = Vec::new();
    let mut updated = record.clone();

    let shell_active = record.has_feature(TakeoverFeature::Shell);
    let files_active = record.has_feature(TakeoverFeature::FileManager);
    if shell_active || files_active {
        let keep_shell = shell_active && keep_host;
        let keep_files = files_active && keep_files_provider;
        if (shell_active && !keep_shell) || (files_active && !keep_files) {
            actions.push(if shell_active {
                RestoreAction::Shell
            } else {
                RestoreAction::Files
            });
            updated.features.retain(|feature| {
                !matches!(
                    feature,
                    TakeoverFeature::Shell | TakeoverFeature::FileManager
                )
            });
        }
    }

    let taskmgr_active = record.has_feature(TakeoverFeature::TaskManager);
    if taskmgr_active && !remaining_components.contains(&ComponentId::Taskmgr) {
        actions.push(RestoreAction::TaskManager);
        updated
            .features
            .retain(|feature| *feature != TakeoverFeature::TaskManager);
    }

    if remaining_components.is_empty() && !record.services.is_empty() {
        actions.push(RestoreAction::Services);
        updated.services.clear();
    }

    actions.sort();
    let restart_explorer = actions.contains(&RestoreAction::Shell);
    UninstallTakeoverPlan {
        actions,
        updated_record: updated,
        restart_explorer,
    }
}

// ---------------------------------------------------------------------------
// Paths and backups
// ---------------------------------------------------------------------------

const PROTECTED_BACKUP_SDDL: &str =
    "O:BAG:SYD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
const PROTECTED_BACKUP_SDDL_NO_OWNER: &str =
    "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
const MAX_BACKUP_FILE_BYTES: u64 = 1024 * 1024;
const BACKUP_DIR_NAME: &str = "WinShell-RS";
const BACKUPS_SUBDIR: &str = "backups";
const SHELL_BACKUP_FILE: &str = "shell-backup.txt";
const TASKMGR_BACKUP_FILE: &str = "taskmgr-ifeo-backup.txt";
const SERVICES_BACKUP_FILE: &str = "services-backup.txt";

/// Resolves the current user's real LocalAppData known folder instead of
/// trusting an inherited `LOCALAPPDATA` environment variable, which an
/// unelevated caller could rewrite before launching the elevated helper.
fn known_local_app_data() -> Option<PathBuf> {
    let raw =
        unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG(0), None) }.ok()?;
    let text = unsafe { raw.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(raw.0 as *const c_void)) };
    text.map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

fn default_state_dir() -> PathBuf {
    known_local_app_data()
        .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir)
        .join("win-shell-rs")
}

pub fn state_dir() -> PathBuf {
    if let Some(override_dir) = std::env::var_os(STATE_DIR_OVERRIDE_ENV)
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }
    default_state_dir()
}

/// Machine-wide ProgramData location resolved through the Shell API rather
/// than an inherited environment variable: an unelevated caller can set
/// `ProgramData` in its environment, so trusting it inside the elevated helper
/// would let a standard user redirect the protected backup directory.
fn known_program_data() -> Result<PathBuf, String> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramData, KNOWN_FOLDER_FLAG(0), None) }
        .map_err(|err| win_locale::tr_format!("无法确定系统 ProgramData 目录：{err}"))?;
    let text = unsafe { raw.to_string() }
        .map_err(|err| win_locale::tr_format!("无法解析系统 ProgramData 目录：{err}"));
    unsafe { CoTaskMemFree(Some(raw.0 as *const c_void)) };
    Ok(PathBuf::from(text?))
}

fn backup_scope_key(state_dir: &Path) -> String {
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

/// Admin-protected backup directory for one user state directory:
/// `%ProgramData%\WinShell-RS\backups\<hash-of-state-dir>`. The elevated
/// helper creates and locks the directory tree with an explicit protected DACL
/// (SYSTEM/Administrators full control, Users read-only) before writing any
/// snapshot, so a non-elevated process cannot forge or alter restore data.
fn protected_backup_dir_for(state_dir: &Path) -> Result<PathBuf, String> {
    Ok(known_program_data()?
        .join(BACKUP_DIR_NAME)
        .join(BACKUPS_SUBDIR)
        .join(backup_scope_key(state_dir)))
}

fn protected_backup_dir_display(state_dir: &Path) -> PathBuf {
    protected_backup_dir_for(state_dir).unwrap_or_else(|_| {
        PathBuf::from(r"C:\ProgramData")
            .join(BACKUP_DIR_NAME)
            .join(BACKUPS_SUBDIR)
            .join(backup_scope_key(state_dir))
    })
}

pub fn backup_dir_display(state_dir: &Path) -> PathBuf {
    protected_backup_dir_display(state_dir)
}

pub fn shell_backup_path(state_dir: &Path) -> PathBuf {
    protected_backup_dir_display(state_dir).join(SHELL_BACKUP_FILE)
}

pub fn taskmgr_backup_path(state_dir: &Path) -> PathBuf {
    protected_backup_dir_display(state_dir).join(TASKMGR_BACKUP_FILE)
}

pub fn services_backup_path(state_dir: &Path) -> PathBuf {
    protected_backup_dir_display(state_dir).join(SERVICES_BACKUP_FILE)
}

/// Pre-0.3.14 backups lived in the per-user state directory. They are only
/// read once for migration, after rejecting reparse points and unsafe legacy
/// HKLM values, then copied into the protected directory.
pub fn legacy_shell_backup_path(state_dir: &Path) -> PathBuf {
    state_dir.join(SHELL_BACKUP_FILE)
}

pub fn legacy_taskmgr_backup_path(state_dir: &Path) -> PathBuf {
    state_dir.join(TASKMGR_BACKUP_FILE)
}

pub fn legacy_services_backup_path(state_dir: &Path) -> PathBuf {
    state_dir.join(SERVICES_BACKUP_FILE)
}

#[derive(Clone, Debug)]
struct ProtectedBackupPaths {
    dir: PathBuf,
    shell: PathBuf,
    taskmgr: PathBuf,
    services: PathBuf,
}

fn protected_backup_paths(state_dir: &Path) -> Result<ProtectedBackupPaths, String> {
    let dir = ensure_protected_backup_dir(state_dir)?;
    Ok(ProtectedBackupPaths {
        shell: dir.join(SHELL_BACKUP_FILE),
        taskmgr: dir.join(TASKMGR_BACKUP_FILE),
        services: dir.join(SERVICES_BACKUP_FILE),
        dir,
    })
}

fn restore_marker_path(backup_dir: &Path, action: RestoreAction) -> PathBuf {
    backup_dir.join(format!("restore-done-{}.txt", action.id()))
}

fn write_restore_marker(state_dir: &Path, action: RestoreAction) -> Result<(), String> {
    fs::create_dir_all(state_dir).map_err(|err| {
        win_locale::tr_format!("创建状态目录 {} 失败：{err}", state_dir.display())
    })?;
    let marker = restore_marker_path(state_dir, action);
    // Open without following reparse points and without truncating up front:
    // the path lives in a user-writable directory, so a link (or hard link)
    // planted at the marker name must never redirect the elevated write.
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&marker)
        .map_err(|err| win_locale::tr_format!("打开恢复完成标记失败：{err}"))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.is_err()
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || info.nNumberOfLinks != 1
    {
        return Err(win_locale::tr_format!(
            "恢复完成标记路径不安全：{}",
            marker.display()
        ));
    }
    file.set_len(0)
        .and_then(|_| file.write_all(b"restored\n"))
        .and_then(|_| file.flush())
        .map_err(|err| win_locale::tr_format!("写入恢复完成标记失败：{err}"))
}

/// Removes restore-completion markers after the manifest has been updated.
/// Markers live in the per-user state directory so the non-elevated caller
/// can remove them once the manifest is committed. Legacy markers in the
/// ProgramData area are also best-effort cleaned for early builds.
pub fn clear_restore_markers(state_dir: &Path) {
    let protected = protected_backup_dir_display(state_dir);
    for action in [
        RestoreAction::Shell,
        RestoreAction::Files,
        RestoreAction::TaskManager,
        RestoreAction::Services,
    ] {
        let _ = fs::remove_file(restore_marker_path(state_dir, action));
        let _ = fs::remove_file(restore_marker_path(&protected, action));
    }
}

fn clear_markers_for_apply(state_dir: &Path, backup_dir: &Path, selection: &TakeoverSelection) {
    if selection.shell || selection.file_manager {
        for dir in [state_dir, backup_dir] {
            let _ = fs::remove_file(restore_marker_path(dir, RestoreAction::Shell));
            let _ = fs::remove_file(restore_marker_path(dir, RestoreAction::Files));
        }
    }
    if selection.task_manager {
        for dir in [state_dir, backup_dir] {
            let _ = fs::remove_file(restore_marker_path(dir, RestoreAction::TaskManager));
        }
    }
    if !selection.services.is_empty() {
        for dir in [state_dir, backup_dir] {
            let _ = fs::remove_file(restore_marker_path(dir, RestoreAction::Services));
        }
    }
}

fn is_reparse_metadata(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

fn ensure_regular_backup_file(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|err| win_locale::tr_format!("读取备份文件信息 {} 失败：{err}", path.display()))?;
    if is_reparse_metadata(&meta) || !meta.is_file() {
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
    Ok(())
}

fn read_backup_text(path: &Path) -> Result<String, String> {
    ensure_regular_backup_file(path)?;
    fs::read_to_string(path)
        .map_err(|err| win_locale::tr_format!("读取备份文件 {} 失败：{err}", path.display()))
}

fn security_descriptor_from_sddl(sddl: &str) -> Result<PSECURITY_DESCRIPTOR, String> {
    let text = wide(sddl);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(text.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
    }
    .map_err(|err| win_locale::tr_format!("构造备份目录安全描述符失败：{err}"))?;
    Ok(descriptor)
}

fn free_security_descriptor(descriptor: PSECURITY_DESCRIPTOR) {
    if !descriptor.0.is_null() {
        let _ = unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    }
}

fn apply_protected_dacl(path: &Path) -> Result<(), String> {
    let descriptor = security_descriptor_from_sddl(PROTECTED_BACKUP_SDDL)?;
    let mut present = BOOL::default();
    let mut acl: *mut ACL = std::ptr::null_mut();
    let mut defaulted = BOOL::default();
    let dacl_result =
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) };
    if let Err(err) = dacl_result {
        free_security_descriptor(descriptor);
        return Err(win_locale::tr_format!("读取备份目录 DACL 失败：{err}"));
    }
    if !present.as_bool() || acl.is_null() {
        free_security_descriptor(descriptor);
        return Err(win_locale::tr("备份目录安全描述符缺少 DACL").to_string());
    }
    let path_w = wide_path(path);
    let rc = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(acl),
            None,
        )
    };
    free_security_descriptor(descriptor);
    if rc != ERROR_SUCCESS {
        return Err(win_locale::tr_format!(
            "设置备份目录访问控制失败（Win32 错误 {}）：{}",
            rc.0,
            path.display()
        ));
    }
    Ok(())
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

fn set_owner_to_administrators(path: &Path) -> Result<(), String> {
    let admin_text = wide("S-1-5-32-544");
    let mut admin_sid = PSID::default();
    unsafe { ConvertStringSidToSidW(PCWSTR(admin_text.as_ptr()), &mut admin_sid) }
        .map_err(|err| win_locale::tr_format!("解析 Administrators SID 失败：{err}"))?;
    let path_w = wide_path(path);
    let rc = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(admin_sid),
            None,
            None,
            None,
        )
    };
    unsafe { LocalFree(Some(HLOCAL(admin_sid.0))) };
    if rc != ERROR_SUCCESS {
        return Err(win_locale::tr_format!(
            "设置备份目录所有者为管理员失败（Win32 错误 {}）：{}",
            rc.0,
            path.display()
        ));
    }
    Ok(())
}

fn try_create_directory_with_sddl(path: &Path, sddl: &str) -> Result<(), (u32, String)> {
    let descriptor = security_descriptor_from_sddl(sddl).map_err(|message| (1, message))?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: BOOL(0),
    };
    let path_w = wide_path(path);
    let result = unsafe { CreateDirectoryW(PCWSTR(path_w.as_ptr()), Some(&attributes)) };
    free_security_descriptor(descriptor);
    result.map_err(|err| (win32_code(&err), format_win32(&err)))
}

fn create_protected_directory(path: &Path) -> Result<(), String> {
    let first = match try_create_directory_with_sddl(path, PROTECTED_BACKUP_SDDL) {
        Ok(()) => Ok(()),
        Err((183, _)) => {
            return Err(win_locale::tr_format!(
                "备份目录已被并发创建：{}",
                path.display()
            ));
        }
        Err(err) => Err(err),
    };
    if first.is_err() {
        // Tokens without SeRestorePrivilege cannot assign an explicit owner at
        // creation time; create with the protected DACL only and assign the
        // owner immediately afterwards.
        try_create_directory_with_sddl(path, PROTECTED_BACKUP_SDDL_NO_OWNER).map_err(
            |(_, message)| {
                win_locale::tr_format!("创建保护备份目录 {} 失败：{message}", path.display())
            },
        )?;
    }
    let owner = path_owner_sid_string(path)?;
    if !owner_is_trusted(&owner) {
        set_owner_to_administrators(path)?;
        let owner = path_owner_sid_string(path)?;
        if !owner_is_trusted(&owner) {
            return Err(win_locale::tr_format!(
                "新建备份目录 {} 的所有者不可信（{owner}），已拒绝使用",
                path.display()
            ));
        }
    }
    apply_protected_dacl(path)
}

fn ensure_protected_segment(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_reparse_metadata(&meta) || !meta.is_dir() {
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
            apply_protected_dacl(path)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => create_protected_directory(path),
        Err(err) => Err(win_locale::tr_format!(
            "检查保护备份目录 {} 失败：{err}",
            path.display()
        )),
    }
}

/// Creates/validates `%ProgramData%\WinShell-RS\backups\<scope>` with a
/// protected admin-only DACL. Must only be called from the elevated helper.
fn ensure_protected_backup_dir(state_dir: &Path) -> Result<PathBuf, String> {
    let program_data = known_program_data()?;
    let base = program_data.join(BACKUP_DIR_NAME);
    let backups = base.join(BACKUPS_SUBDIR);
    let leaf = backups.join(backup_scope_key(state_dir));
    ensure_protected_segment(&base)?;
    ensure_protected_segment(&backups)?;
    ensure_protected_segment(&leaf)?;
    Ok(leaf)
}

/// All restore actions needed to undo a takeover selection (used when the
/// manifest cannot be saved right after a successful takeover).
pub fn selection_restore_actions(selection: &TakeoverSelection) -> Vec<RestoreAction> {
    let mut actions = Vec::new();
    if selection.shell {
        actions.push(RestoreAction::Shell);
    } else if selection.file_manager {
        actions.push(RestoreAction::Files);
    }
    if selection.task_manager {
        actions.push(RestoreAction::TaskManager);
    }
    if !selection.services.is_empty() {
        actions.push(RestoreAction::Services);
    }
    actions
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TaskmgrBackup {
    /// Pre-0.3.6 global HKLM IFEO backup format (kept so upgrades and uninstall
    /// can restore the machine to the exact pre-takeover state).
    Legacy {
        debugger_existed: bool,
        debugger: String,
    },
    /// Per-user `HKCU\...\App Paths\taskmgr.exe` default value backup.
    PerUser {
        app_path_existed: bool,
        app_path: String,
    },
}

fn encode_taskmgr_backup(backup: &TaskmgrBackup) -> String {
    match backup {
        TaskmgrBackup::Legacy {
            debugger_existed,
            debugger,
        } => format!(
            "{}\ndebugger={}\n",
            if *debugger_existed {
                TASKMGR_BACKUP_HEADER_EXISTED
            } else {
                TASKMGR_BACKUP_HEADER_ABSENT
            },
            debugger
        ),
        TaskmgrBackup::PerUser {
            app_path_existed,
            app_path,
        } => format!(
            "{TASKMGR_BACKUP_HEADER_V2}\napp_path_existed={}\napp_path={app_path}\n",
            if *app_path_existed { 1 } else { 0 }
        ),
    }
}

fn parse_taskmgr_backup(text: &str) -> Result<TaskmgrBackup, String> {
    let lines: Vec<&str> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.is_empty())
        .collect();
    if lines.first().copied() == Some(TASKMGR_BACKUP_HEADER_V2) {
        if lines.len() != 3 {
            return Err(win_locale::tr("任务管理器接管备份格式错误（V2 应为三行）").to_string());
        }
        let existed = match lines[1] {
            "app_path_existed=1" => true,
            "app_path_existed=0" => false,
            _ => {
                return Err(
                    win_locale::tr("任务管理器接管备份缺少 app_path_existed 标志").to_string(),
                );
            }
        };
        let Some(app_path) = lines[2].strip_prefix("app_path=") else {
            return Err(win_locale::tr("任务管理器接管备份缺少 app_path 字段").to_string());
        };
        if app_path.contains(['\r', '\n']) {
            return Err(win_locale::tr("任务管理器接管备份包含非法换行").to_string());
        }
        if existed && app_path.is_empty() {
            return Err(win_locale::tr("任务管理器接管备份记录了空的原 App Paths 值").to_string());
        }
        if !existed && !app_path.is_empty() {
            return Err(win_locale::tr("任务管理器接管备份标志与原值不一致").to_string());
        }
        return Ok(TaskmgrBackup::PerUser {
            app_path_existed: existed,
            app_path: app_path.to_string(),
        });
    }
    if lines.len() != 2 {
        return Err(win_locale::tr("任务管理器接管备份格式错误（应为两行）").to_string());
    }
    let existed = match lines[0] {
        TASKMGR_BACKUP_HEADER_EXISTED => true,
        TASKMGR_BACKUP_HEADER_ABSENT => false,
        _ => {
            return Err(win_locale::tr("任务管理器接管备份缺少 debugger_existed 标志").to_string());
        }
    };
    let Some(debugger) = lines[1].strip_prefix("debugger=") else {
        return Err(win_locale::tr("任务管理器接管备份缺少 debugger 字段").to_string());
    };
    if debugger.contains(['\r', '\n']) {
        return Err(win_locale::tr("任务管理器接管备份包含非法换行").to_string());
    }
    if existed && debugger.is_empty() {
        return Err(win_locale::tr("任务管理器接管备份记录了空的原 Debugger").to_string());
    }
    if !existed && !debugger.is_empty() {
        return Err(win_locale::tr("任务管理器接管备份标志与原值不一致").to_string());
    }
    Ok(TaskmgrBackup::Legacy {
        debugger_existed: existed,
        debugger: debugger.to_string(),
    })
}

fn write_new_private_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|err| {
            win_locale::tr_format!("创建状态目录 {} 失败：{err}", parent.display())
        })?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                win_locale::tr_format!(
                    "备份文件已存在：{}；请先恢复原系统设置后再重试",
                    path.display()
                )
            } else {
                win_locale::tr_format!("创建备份文件 {} 失败：{err}", path.display())
            }
        })?;
    file.write_all(content.as_bytes())
        .and_then(|_| file.flush())
        .map_err(|err| {
            let _ = fs::remove_file(path);
            win_locale::tr_format!("写入备份文件 {} 失败：{err}", path.display())
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServiceBackupEntry {
    service: OptionalService,
    start_type: u32,
    was_running: bool,
}

fn encode_services_backup(entries: &[ServiceBackupEntry]) -> String {
    let mut output = String::from(SERVICES_BACKUP_HEADER);
    output.push('\n');
    for entry in entries {
        output.push_str(&format!(
            "service\t{}\t{}\t{}\n",
            entry.service.name(),
            entry.start_type,
            if entry.was_running { 1 } else { 0 }
        ));
    }
    output
}

fn parse_services_backup(text: &str) -> Result<Vec<ServiceBackupEntry>, String> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    match lines.next().map(|line| line.trim_end_matches('\r')) {
        Some(header) if header == SERVICES_BACKUP_HEADER => {}
        _ => return Err(win_locale::tr("服务备份文件头不匹配").to_string()),
    }
    let mut entries: Vec<ServiceBackupEntry> = Vec::new();
    for (index, raw_line) in lines.enumerate() {
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 4 || parts[0] != "service" {
            return Err(win_locale::tr_format!(
                "服务备份第 {} 行格式错误",
                index + 2
            ));
        }
        let Some(service) = OptionalService::parse(parts[1]) else {
            return Err(win_locale::tr_format!(
                "服务备份第 {} 行包含未知服务：{}",
                index + 2,
                parts[1]
            ));
        };
        let start_type = parts[2]
            .parse::<u32>()
            .map_err(|_| win_locale::tr_format!("服务备份第 {} 行启动类型非法", index + 2))?;
        if start_type > 4 {
            return Err(win_locale::tr_format!(
                "服务备份第 {} 行启动类型超出范围",
                index + 2
            ));
        }
        let was_running = match parts[3] {
            "1" => true,
            "0" => false,
            _ => {
                return Err(win_locale::tr_format!(
                    "服务备份第 {} 行运行状态非法",
                    index + 2
                ));
            }
        };
        if entries.iter().any(|entry| entry.service == service) {
            return Err(win_locale::tr_format!(
                "服务备份第 {} 行重复服务：{}",
                index + 2,
                parts[1]
            ));
        }
        entries.push(ServiceBackupEntry {
            service,
            start_type,
            was_running,
        });
    }
    if entries.is_empty() {
        return Err(win_locale::tr("服务备份文件为空").to_string());
    }
    Ok(entries)
}

// ---------------------------------------------------------------------------
// Win32 helpers
// ---------------------------------------------------------------------------

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn win32_code(error: &windows::core::Error) -> u32 {
    let raw = error.code().0 as u32;
    if raw & 0xFFFF_F000 == 0x8007_0000 {
        raw & 0xFFFF
    } else {
        raw
    }
}

fn format_win32(error: &windows::core::Error) -> String {
    win_locale::tr_format!("Win32 错误 {}", win32_code(error))
}

/// Best effort: enables the privileges needed by the elevated helper
/// (backup directory ownership/DACL, explorer termination, secure paths).
fn enable_privilege(name: &str) {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
        .is_err()
        {
            return;
        }
        let name = wide(name);
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(name.as_ptr()), &mut luid).is_ok() {
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [windows::Win32::Security::LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let _ = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
        }
        let _ = CloseHandle(token);
    }
}

fn enable_helper_privileges() {
    enable_privilege("SeDebugPrivilege");
    enable_privilege("SeRestorePrivilege");
    enable_privilege("SeTakeOwnershipPrivilege");
}

pub(crate) fn process_is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

fn current_session_id() -> Option<u32> {
    let mut session = 0u32;
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }.is_ok();
    ok.then_some(session)
}

#[derive(Clone, Debug)]
struct ProcessInfo {
    pid: u32,
    name: String,
    path: Option<PathBuf>,
}

fn list_processes() -> Vec<ProcessInfo> {
    let mut processes = Vec::new();
    let snapshot = match unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        Ok(handle) => handle,
        Err(_) => return processes,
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
            let pid = entry.th32ProcessID;
            let path = process_image_path(pid);
            processes.push(ProcessInfo { pid, name, path });
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    let _ = unsafe { CloseHandle(snapshot) };
    processes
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

fn same_process_path(a: &Path, b: &Path) -> bool {
    let norm = |path: &Path| {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        canonical
            .to_string_lossy()
            .trim_matches('"')
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

fn session_pids_by_name(exe_name: &str) -> Vec<u32> {
    let Some(session) = current_session_id() else {
        return Vec::new();
    };
    let own_pid = std::process::id();
    list_processes()
        .into_iter()
        .filter(|proc| proc.pid != own_pid && proc.name.eq_ignore_ascii_case(exe_name))
        .filter(|proc| {
            let mut sid = 0u32;
            unsafe { ProcessIdToSessionId(proc.pid, &mut sid) }.is_ok() && sid == session
        })
        .map(|proc| proc.pid)
        .collect()
}

fn wait_pid_gone(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(process) => {
                let wait = unsafe { WaitForSingleObject(process, 250) };
                let _ = unsafe { CloseHandle(process) };
                if wait == WAIT_OBJECT_0 {
                    return true;
                }
            }
            Err(err) if win32_code(&err) == 87 => return true,
            Err(_) => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

/// Windows 11 26H2 (build 26300) can deny `TerminateProcess` on the interactive
/// `explorer.exe` even for an elevated caller with SeDebugPrivilege, while the
/// WMI provider service (running as SYSTEM) is still allowed to terminate it.
/// Use `Win32_Process.Terminate` as a narrowly-scoped fallback after the native
/// call is rejected with access denied; the PID is numeric and validated.
fn terminate_pid_via_wmi(pid: u32) -> Result<(), String> {
    let script = format!(
        "$ErrorActionPreference='Stop';$p=Get-CimInstance -ClassName Win32_Process -Filter 'ProcessId={pid}';if($null -eq $p){{exit 0}};$r=Invoke-CimMethod -InputObject $p -MethodName Terminate -Arguments @{{Reason=0}};if($r.ReturnValue -ne 0){{[Console]::Error.WriteLine('ReturnValue='+$r.ReturnValue);exit 1}}"
    );
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let bundled = root
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let powershell = if bundled.is_file() {
        bundled
    } else {
        PathBuf::from("powershell.exe")
    };
    let mut child = Command::new(&powershell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|err| win_locale::tr_format!("启动 WMI 终止辅助进程失败：{err}"))?;
    let mut stderr = child.stderr.take();
    let deadline = Instant::now() + WMI_TERMINATE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(win_locale::tr_format!("WMI 终止进程 {pid} 超时"));
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(win_locale::tr_format!("等待 WMI 终止辅助进程失败：{err}"));
            }
        }
    };
    let mut error_text = String::new();
    if let Some(pipe) = stderr.as_mut() {
        let _ = pipe.read_to_string(&mut error_text);
    }
    if !status.success() {
        let detail = error_text.trim();
        return Err(win_locale::tr_format!(
            "WMI 终止进程 {pid} 失败（退出码 {:?}）：{}",
            status.code(),
            if detail.is_empty() {
                win_locale::tr("无错误输出")
            } else {
                detail
            }
        ));
    }
    if !wait_pid_gone(pid, Duration::from_secs(8)) {
        return Err(win_locale::tr_format!(
            "WMI 已请求终止进程 {pid}，但进程未在 8 秒内退出"
        ));
    }
    Ok(())
}

fn terminate_pid(pid: u32) -> Result<(), String> {
    unsafe {
        let process = match OpenProcess(
            PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) {
            Ok(process) => process,
            // ERROR_INVALID_PARAMETER: the process already exited.
            Err(err) if win32_code(&err) == 87 => return Ok(()),
            Err(err) if win32_code(&err) == 5 => return terminate_pid_via_wmi(pid),
            Err(err) => {
                return Err(win_locale::tr_format!(
                    "打开进程 {pid} 失败：{}",
                    format_win32(&err)
                ));
            }
        };
        if WaitForSingleObject(process, 0) == WAIT_OBJECT_0 {
            let _ = CloseHandle(process);
            return Ok(());
        }
        let result = TerminateProcess(process, 1);
        let wait = WaitForSingleObject(process, 4000);
        let _ = CloseHandle(process);
        if let Err(err) = result {
            // The target may have exited between OpenProcess and TerminateProcess.
            if wait == WAIT_OBJECT_0 {
                return Ok(());
            }
            if win32_code(&err) == 5 {
                return terminate_pid_via_wmi(pid);
            }
            return Err(win_locale::tr_format!(
                "结束进程 {pid} 失败：{}",
                format_win32(&err)
            ));
        }
        if wait != WAIT_OBJECT_0 {
            return Err(win_locale::tr_format!("进程 {pid} 未在 4 秒内退出"));
        }
        Ok(())
    }
}

fn wait_no_process_in_session(exe_name: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if session_pids_by_name(exe_name).is_empty() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn stop_install_dir_processes(install_dir: &Path, exe_name: &str) -> Result<Vec<u32>, String> {
    let expected = install_dir.join(exe_name);
    let mut stopped = Vec::new();
    for proc in list_processes() {
        if !proc.name.eq_ignore_ascii_case(exe_name) {
            continue;
        }
        let Some(path) = &proc.path else {
            continue;
        };
        if !same_process_path(path, &expected) {
            continue;
        }
        terminate_pid(proc.pid)?;
        stopped.push(proc.pid);
    }
    Ok(stopped)
}

/// Stops WinShell host/watchdog processes that live in `install_dir`.
fn stop_shell_processes(install_dir: &Path) -> Result<Vec<u32>, String> {
    let mut stopped = Vec::new();
    // Watchdog first so it cannot relaunch the host while we stop it.
    stopped.extend(stop_install_dir_processes(
        install_dir,
        "win-shell-watchdog.exe",
    )?);
    for name in ["win-shell.exe", "win-shell-host.exe"] {
        stopped.extend(stop_install_dir_processes(install_dir, name)?);
    }
    // The 32-bit hook helper is a child of the host and normally exits when
    // the host terminates; stop it explicitly too so its files unlock for an
    // upgrade even if it was started independently or is still winding down.
    stopped.extend(stop_install_dir_processes(
        install_dir,
        "win-shellhook32.exe",
    )?);
    Ok(stopped)
}

/// Force-stops every running WinShell executable whose image lives in
/// `install_dir` (watchdog first, then host/launcher, then UI apps). Used by
/// the uninstaller so users never have to manually close Start menu, Explorer,
/// Task Manager or background tray/launcher processes before uninstalling.
/// Only processes whose executable path matches `install_dir\<name>` are
/// touched; unrelated processes and the installer itself are never stopped.
pub fn force_stop_shell_processes(install_dir: &Path) -> (Vec<String>, Vec<String>) {
    force_stop_shell_processes_inner(install_dir, true)
}

/// Stops only legacy WinShell UI apps from `install_dir` while keeping the
/// active host/watchdog alive. The single `win-shell.exe` hosts both the shell
/// and UI modes, so it is deliberately left for the elevated restore helper,
/// which stops it only after the original Shell registration is restored.
pub fn force_stop_ui_processes(install_dir: &Path) -> (Vec<String>, Vec<String>) {
    force_stop_shell_processes_inner(install_dir, false)
}

fn force_stop_shell_processes_inner(
    install_dir: &Path,
    include_host_shell: bool,
) -> (Vec<String>, Vec<String>) {
    const STOP_NAMES: &[&str] = &[
        "win-shell-watchdog.exe",
        "win-shell.exe",
        "win-shell-host.exe",
        "win-shellhook32.exe",
        "win-shell-launcher.exe",
        "win-taskmgr-install.exe",
        "win-shell-install.exe",
        "win-start.exe",
        "win-island.exe",
        "win-files.exe",
        "win-taskmgr.exe",
    ];
    let priority = |name: &str| {
        STOP_NAMES
            .iter()
            .position(|candidate| candidate.eq_ignore_ascii_case(name))
    };
    let own_exe = std::env::current_exe().ok();
    let mut targets: Vec<(usize, ProcessInfo)> = list_processes()
        .into_iter()
        .filter(|proc| proc.pid != std::process::id())
        .filter_map(|proc| {
            let rank = priority(&proc.name)?;
            let is_host_shell = proc.name.eq_ignore_ascii_case("win-shell-watchdog.exe")
                || proc.name.eq_ignore_ascii_case("win-shell.exe")
                || proc.name.eq_ignore_ascii_case("win-shell-host.exe")
                || proc.name.eq_ignore_ascii_case("win-shellhook32.exe");
            if !include_host_shell && is_host_shell {
                return None;
            }
            let path = proc.path.as_ref()?;
            let expected = install_dir.join(&proc.name);
            if !same_process_path(path, &expected) {
                return None;
            }
            if own_exe
                .as_ref()
                .is_some_and(|own| same_process_path(path, own))
            {
                return None;
            }
            Some((rank, proc))
        })
        .collect();
    targets.sort_by_key(|(rank, proc)| (*rank, proc.pid));
    let mut stopped = Vec::new();
    let mut failed = Vec::new();
    for (_, proc) in targets {
        match terminate_pid(proc.pid) {
            Ok(()) => stopped.push(format!("{} (PID {})", proc.name, proc.pid)),
            Err(err) => failed.push(format!("{} (PID {}): {err}", proc.name, proc.pid)),
        }
    }
    (stopped, failed)
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct OwnedScHandle(SC_HANDLE);

impl Drop for OwnedScHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }
}

fn explorer_primary_token() -> Result<OwnedHandle, String> {
    let explorer_pids = session_pids_by_name("explorer.exe");
    let pid = *explorer_pids.first().ok_or_else(|| {
        win_locale::tr(
            "当前桌面会话中没有正在运行的 explorer.exe，无法以普通用户权限启动 WinShell 外壳",
        )
        .to_string()
    })?;
    unsafe {
        let process =
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(|err| {
                win_locale::tr_format!("打开 explorer.exe 进程失败：{}", format_win32(&err))
            })?;
        let process = OwnedHandle(process);
        let mut raw_token = HANDLE::default();
        OpenProcessToken(process.0, TOKEN_DUPLICATE | TOKEN_QUERY, &mut raw_token).map_err(
            |err| win_locale::tr_format!("读取 explorer.exe 令牌失败：{}", format_win32(&err)),
        )?;
        let raw_token = OwnedHandle(raw_token);
        let mut primary = HANDLE::default();
        DuplicateTokenEx(
            raw_token.0,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        )
        .map_err(|err| {
            win_locale::tr_format!("复制 explorer.exe 普通用户令牌失败：{}", format_win32(&err))
        })?;
        Ok(OwnedHandle(primary))
    }
}

fn launch_process_with_token(
    token: &OwnedHandle,
    exe: &Path,
    cwd: &Path,
    args: &[&str],
) -> Result<(u32, OwnedHandle), String> {
    let application = wide_path(exe);
    let mut command_line = format!("\"{}\"", exe.display());
    for arg in args {
        command_line.push(' ');
        command_line.push_str(arg);
    }
    let mut command_line = wide(&command_line);
    let cwd_w = wide_path(cwd);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessWithTokenW(
            token.0,
            LOGON_WITH_PROFILE,
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command_line.as_mut_ptr())),
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR(cwd_w.as_ptr()),
            &startup,
            &mut info,
        )
        .map_err(|err| {
            win_locale::tr_format!(
                "以普通用户权限启动 {} 失败：{}",
                exe.display(),
                format_win32(&err)
            )
        })?;
        let _ = CloseHandle(info.hThread);
        Ok((info.dwProcessId, OwnedHandle(info.hProcess)))
    }
}

fn process_exited(process: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(process.0, 0) == WAIT_OBJECT_0 }
}

#[derive(Default)]
struct HostWindowProbe {
    pid: u32,
    desktop: bool,
    taskbar: bool,
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let probe = unsafe { &mut *(lparam.0 as *mut HostWindowProbe) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != probe.pid || !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return BOOL(1);
    }
    let mut buffer = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) } as usize;
    if len == 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buffer[..len.min(buffer.len())]);
    if title.starts_with("WinShellDesktop:") {
        probe.desktop = true;
    } else if title.starts_with("WinShellTaskbar:") {
        probe.taskbar = true;
    }
    BOOL(1)
}

fn host_windows(pid: u32) -> (bool, bool) {
    let mut probe = HostWindowProbe {
        pid,
        ..Default::default()
    };
    let _ = unsafe {
        EnumWindows(
            Some(enum_windows_proc),
            LPARAM(&mut probe as *mut HostWindowProbe as isize),
        )
    };
    (probe.desktop, probe.taskbar)
}

fn shell_tray_window_owned_by(pid: u32) -> bool {
    let Ok(hwnd) = (unsafe {
        windows::Win32::UI::WindowsAndMessaging::FindWindowW(
            PCWSTR(wide("Shell_TrayWnd").as_ptr()),
            PCWSTR::null(),
        )
    }) else {
        return false;
    };
    let mut owner = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
    owner == pid
}

fn wait_host_ready(pid: u32, process: &OwnedHandle, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if process_exited(process) {
            return Err(win_locale::tr("WinShell 外壳启动后提前退出").to_string());
        }
        let (desktop, taskbar) = host_windows(pid);
        if desktop && taskbar {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(win_locale::tr_format!(
                "等待 WinShell 外壳窗口超时（desktop={desktop} taskbar={taskbar}）"
            ));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn wait_shell_tray_ready(pid: u32, process: &OwnedHandle, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if process_exited(process) {
            return Err(win_locale::tr("WinShell 外壳在接管托盘区域前退出").to_string());
        }
        // Shell_TrayWnd ownership is the authoritative handoff signal.
        // Transient `explorer.exe /factory,... -Embedding` DCOM servers (and
        // native explorer re-entry) may appear while the host initializes;
        // the host's native explorer guard terminates those, and they do not
        // own Shell_TrayWnd. Only report explorer re-entry if the host fails
        // to acquire the tray before the deadline.
        if shell_tray_window_owned_by(pid) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            if !session_pids_by_name("explorer.exe").is_empty() {
                return Err(win_locale::tr("原生 explorer.exe 在接管过程中重新出现").to_string());
            }
            return Err(win_locale::tr("等待 WinShell 外壳注册 Shell_TrayWnd 超时").to_string());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn start_explorer_with_token(token: &OwnedHandle) -> Result<(), String> {
    if !session_pids_by_name("explorer.exe").is_empty() {
        return Ok(());
    }
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let explorer = root.join("explorer.exe");
    let mut last_error = String::new();
    for _ in 0..3 {
        match launch_process_with_token(token, &explorer, &root, &[]) {
            Ok((_pid, process)) => {
                drop(process);
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline {
                    if !session_pids_by_name("explorer.exe").is_empty() {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
                last_error = win_locale::tr("explorer.exe 启动后未保持运行").to_string();
            }
            Err(err) => last_error = err,
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    Err(win_locale::tr_format!(
        "恢复 Windows 资源管理器失败：{last_error}"
    ))
}

// ---------------------------------------------------------------------------
// Services (SCM)
// ---------------------------------------------------------------------------

fn service_access() -> u32 {
    SERVICE_QUERY_CONFIG
        | SERVICE_CHANGE_CONFIG
        | SERVICE_STOP
        | SERVICE_START
        | SERVICE_QUERY_STATUS
}

fn open_scm() -> Result<OwnedScHandle, String> {
    unsafe {
        OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT)
            .map(OwnedScHandle)
            .map_err(|err| win_locale::tr_format!("打开服务控制管理器失败：{}", format_win32(&err)))
    }
}

fn open_service(
    scm: &OwnedScHandle,
    service: OptionalService,
    access: u32,
) -> Result<OwnedScHandle, String> {
    let name = wide(service.name());
    unsafe {
        OpenServiceW(scm.0, PCWSTR(name.as_ptr()), access)
            .map(OwnedScHandle)
            .map_err(|err| {
                win_locale::tr_format!(
                    "打开系统服务 {} 失败：{}",
                    service.name(),
                    format_win32(&err)
                )
            })
    }
}

fn query_service_start_type(service: &OwnedScHandle, spec: OptionalService) -> Result<u32, String> {
    let mut needed = 0u32;
    unsafe {
        let probe = QueryServiceConfigW(service.0, None, 0, &mut needed);
        if let Err(err) = probe
            && win32_code(&err) != ERROR_INSUFFICIENT_BUFFER.0
        {
            return Err(win_locale::tr_format!(
                "查询服务 {} 配置失败：{}",
                spec.name(),
                format_win32(&err)
            ));
        }
    }
    let bytes = (needed as usize).max(4096).div_ceil(8) * 8;
    let mut buffer = vec![0u64; bytes / 8];
    let mut needed_now = 0u32;
    let config = buffer.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    unsafe {
        QueryServiceConfigW(
            service.0,
            Some(config),
            (buffer.len() * 8) as u32,
            &mut needed_now,
        )
        .map_err(|err| {
            win_locale::tr_format!("查询服务 {} 配置失败：{}", spec.name(), format_win32(&err))
        })?;
        Ok((*config).dwStartType.0)
    }
}

fn query_service_running(service: &OwnedScHandle, spec: OptionalService) -> Result<bool, String> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(service.0, &mut status) }.map_err(|err| {
        win_locale::tr_format!("查询服务 {} 状态失败：{}", spec.name(), format_win32(&err))
    })?;
    Ok(status.dwCurrentState == SERVICE_RUNNING || status.dwCurrentState == SERVICE_START_PENDING)
}

fn wait_service_state(
    service: &OwnedScHandle,
    _spec: OptionalService,
    want: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
    timeout: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let mut status = SERVICE_STATUS::default();
        if unsafe { QueryServiceStatus(service.0, &mut status) }.is_ok()
            && status.dwCurrentState == want
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn change_service_start_type(
    service: &OwnedScHandle,
    spec: OptionalService,
    start_type: u32,
) -> Result<(), String> {
    unsafe {
        ChangeServiceConfigW(
            service.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_START_TYPE(start_type),
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
        .map_err(|err| {
            win_locale::tr_format!(
                "修改服务 {} 启动类型失败：{}",
                spec.name(),
                format_win32(&err)
            )
        })
    }
}

fn stop_service(service: &OwnedScHandle, spec: OptionalService) -> Result<(), String> {
    let mut status = SERVICE_STATUS::default();
    let result = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) };
    if let Err(err) = result
        && win32_code(&err) != 1062
    // ERROR_SERVICE_NOT_ACTIVE
    {
        return Err(win_locale::tr_format!(
            "停止服务 {} 失败：{}",
            spec.name(),
            format_win32(&err)
        ));
    }
    if !wait_service_state(service, spec, SERVICE_STOPPED, Duration::from_secs(20)) {
        return Err(win_locale::tr_format!("等待服务 {} 停止超时", spec.name()));
    }
    Ok(())
}

fn start_service(service: &OwnedScHandle, spec: OptionalService) -> Result<(), String> {
    let result = unsafe { windows::Win32::System::Services::StartServiceW(service.0, None) };
    if let Err(err) = result
        && win32_code(&err) != 1056
    // ERROR_SERVICE_ALREADY_RUNNING
    {
        return Err(win_locale::tr_format!(
            "启动服务 {} 失败：{}",
            spec.name(),
            format_win32(&err)
        ));
    }
    if !wait_service_state(service, spec, SERVICE_RUNNING, Duration::from_secs(30)) {
        return Err(win_locale::tr_format!("等待服务 {} 启动超时", spec.name()));
    }
    Ok(())
}

fn apply_services(services: &[OptionalService], backup_path: &Path) -> Result<usize, String> {
    if services.is_empty() {
        return Ok(0);
    }
    let scm = open_scm()?;
    let mut opened: Vec<(OptionalService, OwnedScHandle)> = Vec::new();
    let mut backup_entries: Vec<ServiceBackupEntry> = Vec::new();
    for &spec in services {
        let handle = open_service(&scm, spec, service_access())?;
        let start_type = query_service_start_type(&handle, spec)?;
        let was_running = query_service_running(&handle, spec)?;
        backup_entries.push(ServiceBackupEntry {
            service: spec,
            start_type,
            was_running,
        });
        opened.push((spec, handle));
    }
    write_new_private_file(backup_path, &encode_services_backup(&backup_entries))?;

    let mut changed: Vec<ServiceBackupEntry> = Vec::new();
    for ((spec, handle), entry) in opened.iter().zip(backup_entries.iter()) {
        let step_result = (|| -> Result<(), String> {
            if entry.was_running {
                stop_service(handle, *spec)?;
            }
            if entry.start_type != SERVICE_DISABLED.0 {
                change_service_start_type(handle, *spec, SERVICE_DISABLED.0)?;
            }
            Ok(())
        })();
        if let Err(err) = step_result {
            // Roll back services touched so far and the current one.
            let mut rollback_errors = Vec::new();
            let mut to_restore = changed.clone();
            to_restore.push(entry.clone());
            for done in to_restore.iter().rev() {
                if let Some((_, done_handle)) =
                    opened.iter().find(|(name, _)| *name == done.service)
                    && let Err(restore_err) = restore_one_service(done_handle, done)
                {
                    rollback_errors.push(restore_err);
                }
            }
            if rollback_errors.is_empty() {
                let _ = fs::remove_file(backup_path);
                return Err(win_locale::tr_format!("{err}；已回滚本次修改的服务配置"));
            }
            // Keep the backup so the outer helper / a retry can recover.
            return Err(win_locale::tr_format!(
                "{err}；服务回滚出现失败：{}；备份文件已保留：{}",
                rollback_errors.join("；"),
                backup_path.display()
            ));
        }
        changed.push(entry.clone());
    }
    Ok(backup_entries.len())
}

fn restore_one_service(handle: &OwnedScHandle, entry: &ServiceBackupEntry) -> Result<(), String> {
    if entry.start_type != SERVICE_DISABLED.0 {
        change_service_start_type(handle, entry.service, entry.start_type)?;
    }
    if entry.was_running {
        let running = query_service_running(handle, entry.service)?;
        if !running {
            start_service(handle, entry.service)?;
        }
    }
    Ok(())
}

fn restore_services_from_backup(backup_path: &Path, remove_backup: bool) -> Result<usize, String> {
    let text = fs::read_to_string(backup_path).map_err(|err| {
        win_locale::tr_format!("读取服务备份 {} 失败：{err}", backup_path.display())
    })?;
    let entries = parse_services_backup(&text)?;
    let scm = open_scm()?;
    let mut failures = Vec::new();
    for entry in &entries {
        let result = (|| -> Result<(), String> {
            let handle = open_service(&scm, entry.service, service_access())?;
            restore_one_service(&handle, entry)
        })();
        if let Err(err) = result {
            failures.push(err);
        }
    }
    if !failures.is_empty() {
        return Err(win_locale::tr_format!(
            "恢复系统服务失败：{}；备份文件已保留以便重试：{}",
            failures.join("；"),
            backup_path.display()
        ));
    }
    if remove_backup {
        fs::remove_file(backup_path).map_err(|err| {
            win_locale::tr_format!(
                "服务已恢复，但删除备份文件 {} 失败：{err}",
                backup_path.display()
            )
        })?;
    }
    Ok(entries.len())
}

// ---------------------------------------------------------------------------
// Taskmgr per-user App Paths takeover (legacy HKLM IFEO restore kept)
// ---------------------------------------------------------------------------

fn read_taskmgr_app_path() -> Result<Option<String>, String> {
    match RegistryBase::hkcu()
        .read(TASKMGR_APP_PATH_KEY, "")
        .map_err(|code| {
            win_locale::tr_format!("读取任务管理器 App Paths 原值失败（Win32 错误 {code}）")
        })? {
        None => Ok(None),
        Some(RegValueData::Sz(text)) => Ok(Some(text)),
        Some(_) => Err(win_locale::tr(
            "任务管理器 App Paths 原值不是 REG_SZ 字符串，无法安全备份，已中止",
        )
        .to_string()),
    }
}

fn taskmgr_app_path_points_to_ours(value: &str) -> bool {
    let trimmed = value.trim().trim_matches('"');
    Path::new(trimmed)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(TASKMGR_LAUNCHER_FILE))
}

fn taskmgr_debugger_points_to_ours(value: &str) -> bool {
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

/// Removes a leftover WinShell-owned HKLM IFEO `Debugger` value (from older
/// versions or the standalone legacy tool). Third-party debuggers are left
/// untouched; an empty IFEO key is pruned only after our value is removed.
fn cleanup_stale_global_taskmgr_ifeo() -> Result<bool, String> {
    let base = RegistryBase::hklm();
    let value = match base.read(TASKMGR_IFEO_KEY, "Debugger").map_err(|code| {
        win_locale::tr_format!("读取任务管理器 IFEO 设置失败（Win32 错误 {code}）")
    })? {
        Some(RegValueData::Sz(text)) | Some(RegValueData::ExpandSz(text)) => text,
        Some(_) | None => return Ok(false),
    };
    if !taskmgr_debugger_points_to_ours(&value) {
        return Ok(false);
    }
    base.delete_value(TASKMGR_IFEO_KEY, "Debugger")
        .map_err(|code| {
            win_locale::tr_format!("清理旧版任务管理器全机 IFEO 失败（Win32 错误 {code}）")
        })?;
    base.delete_key_if_empty(TASKMGR_IFEO_KEY);
    Ok(true)
}

fn taskmgr_launcher_path(install_dir: &Path) -> PathBuf {
    install_dir.join(TASKMGR_LAUNCHER_FILE)
}

fn files_identical(left: &Path, right: &Path) -> Result<bool, String> {
    let left_meta = fs::metadata(left)
        .map_err(|err| win_locale::tr_format!("读取 {} 元数据失败：{err}", left.display()))?;
    let right_meta = fs::metadata(right)
        .map_err(|err| win_locale::tr_format!("读取 {} 元数据失败：{err}", right.display()))?;
    if left_meta.len() != right_meta.len() {
        return Ok(false);
    }
    let left_bytes = fs::read(left)
        .map_err(|err| win_locale::tr_format!("读取 {} 失败：{err}", left.display()))?;
    let right_bytes = fs::read(right)
        .map_err(|err| win_locale::tr_format!("读取 {} 失败：{err}", right.display()))?;
    Ok(left_bytes == right_bytes)
}

fn install_taskmgr_launcher_copy(install_dir: &Path) -> Result<PathBuf, String> {
    let source = install_dir.join("win-shell-launcher.exe");
    let source_meta = fs::metadata(&source).map_err(|err| {
        win_locale::tr_format!(
            "安装目录缺少 win-shell-launcher.exe（{}）：{err}；请先安装任务管理器或桌面外壳组件",
            source.display()
        )
    })?;
    if !source_meta.is_file() {
        return Err(win_locale::tr_format!(
            "任务管理器入口来源不是普通文件：{}",
            source.display()
        ));
    }
    let dest = taskmgr_launcher_path(install_dir);
    match fs::metadata(&dest) {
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
                "安装目录已存在内容不同的 {}，无法安全写入任务管理器入口；请先移除该文件后重试",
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
    // Write the elevated copy directly with CREATE_NEW: the install directory
    // is user-writable, so a predictable temp name or rename-over-existing
    // would let a planted link/hard link redirect or destroy another file.
    let mut source_file = fs::File::open(&source).map_err(|err| {
        win_locale::tr_format!("打开任务管理器入口来源 {} 失败：{err}", source.display())
    })?;
    let mut dest_file = match OpenOptions::new().write(true).create_new(true).open(&dest) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            if files_identical(&source, &dest).unwrap_or(false) {
                return Ok(dest);
            }
            return Err(win_locale::tr_format!(
                "安装目录已存在内容不同的 {}，无法安全写入任务管理器入口；请先移除该文件后重试",
                dest.display()
            ));
        }
        Err(err) => {
            return Err(win_locale::tr_format!(
                "写入任务管理器入口 {} 失败：{err}",
                dest.display()
            ));
        }
    };
    if let Err(err) =
        std::io::copy(&mut source_file, &mut dest_file).and_then(|_| dest_file.flush())
    {
        drop(dest_file);
        let _ = fs::remove_file(&dest);
        return Err(win_locale::tr_format!(
            "写入任务管理器入口 {} 失败：{err}",
            dest.display()
        ));
    }
    Ok(dest)
}

fn remove_taskmgr_launcher(install_dir: &Path) -> Result<(), String> {
    let path = taskmgr_launcher_path(install_dir);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(win_locale::tr_format!(
            "删除任务管理器入口 {} 失败：{err}",
            path.display()
        )),
    }
}

fn write_taskmgr_app_path(value: &str) -> Result<(), String> {
    RegistryBase::hkcu()
        .write(
            TASKMGR_APP_PATH_KEY,
            "",
            &RegValueData::Sz(value.to_string()),
        )
        .map_err(|code| {
            win_locale::tr_format!("写入任务管理器 App Paths 失败（Win32 错误 {code}）")
        })
}

fn restore_taskmgr_per_user_registry(backup: &TaskmgrBackup) -> Result<(), String> {
    match backup {
        TaskmgrBackup::PerUser {
            app_path_existed,
            app_path,
        } => {
            let base = RegistryBase::hkcu();
            if *app_path_existed {
                base.write(
                    TASKMGR_APP_PATH_KEY,
                    "",
                    &RegValueData::Sz(app_path.clone()),
                )
                .map_err(|code| {
                    win_locale::tr_format!("恢复任务管理器 App Paths 失败（Win32 错误 {code}）")
                })?;
            } else {
                base.delete_value(TASKMGR_APP_PATH_KEY, "")
                    .map_err(|code| {
                        win_locale::tr_format!("删除任务管理器 App Paths 失败（Win32 错误 {code}）")
                    })?;
                base.delete_key_if_empty(TASKMGR_APP_PATH_KEY);
            }
            Ok(())
        }
        TaskmgrBackup::Legacy {
            debugger_existed,
            debugger,
        } => {
            let base = RegistryBase::hklm();
            if *debugger_existed {
                base.write(
                    TASKMGR_IFEO_KEY,
                    "Debugger",
                    &RegValueData::Sz(debugger.clone()),
                )
                .map_err(|code| {
                    win_locale::tr_format!("恢复任务管理器 IFEO 失败（Win32 错误 {code}）")
                })?;
            } else {
                base.delete_value(TASKMGR_IFEO_KEY, "Debugger")
                    .map_err(|code| {
                        win_locale::tr_format!("删除任务管理器 IFEO 失败（Win32 错误 {code}）")
                    })?;
                base.delete_key_if_empty(TASKMGR_IFEO_KEY);
            }
            Ok(())
        }
    }
}

fn apply_taskmgr_takeover(install_dir: &Path, backup_path: &Path) -> Result<(), String> {
    if backup_path.exists() {
        return Err(win_locale::tr_format!(
            "任务管理器接管备份已存在：{}；请先恢复原设置后再重试",
            backup_path.display()
        ));
    }
    let source = install_dir.join("win-shell-launcher.exe");
    if !source.is_file() {
        return Err(win_locale::tr_format!(
            "安装目录缺少 win-shell-launcher.exe（{}），无法接管任务管理器",
            source.display()
        ));
    }
    let dest = taskmgr_launcher_path(install_dir);
    if dest.exists() {
        let meta = fs::metadata(&dest).map_err(|err| {
            win_locale::tr_format!("检查任务管理器入口 {} 失败：{err}", dest.display())
        })?;
        if !meta.is_file() || !files_identical(&source, &dest)? {
            return Err(win_locale::tr_format!(
                "安装目录已存在内容不同的 {}，无法安全写入任务管理器入口；请先移除该文件后重试",
                dest.display()
            ));
        }
    }
    let previous = read_taskmgr_app_path()?;
    // Same fail-closed rule as the standalone win-taskmgr-install: if App Paths
    // already points at our launcher but no backup exists, the real original
    // value is unknown; writing the takeover path into the backup would make
    // future restore a no-op.
    if previous
        .as_deref()
        .is_some_and(taskmgr_app_path_points_to_ours)
    {
        return Err(win_locale::tr(
            "当前任务管理器 App Paths 已指向 WinShell 入口，但原始备份不存在，无法确认更早的系统状态；为避免把接管路径写入备份、导致以后无法恢复，已中止接管，未修改系统设置。",
        )
        .to_string());
    }
    let backup = TaskmgrBackup::PerUser {
        app_path_existed: previous.is_some(),
        app_path: previous.unwrap_or_default(),
    };
    write_new_private_file(backup_path, &encode_taskmgr_backup(&backup))?;
    if let Err(err) = install_taskmgr_launcher_copy(install_dir) {
        let _ = fs::remove_file(backup_path);
        return Err(err);
    }
    let dest_arg = dest.to_string_lossy().into_owned();
    if let Err(err) = write_taskmgr_app_path(&dest_arg) {
        let _ = remove_taskmgr_launcher(install_dir);
        let _ = fs::remove_file(backup_path);
        return Err(err);
    }
    if let Err(err) = cleanup_stale_global_taskmgr_ifeo() {
        return match restore_taskmgr_per_user_registry(&backup) {
            Ok(()) => {
                let _ = remove_taskmgr_launcher(install_dir);
                let _ = fs::remove_file(backup_path);
                Err(err)
            }
            Err(restore_err) => Err(win_locale::tr_format!(
                "{err}；回滚任务管理器 App Paths 失败：{restore_err}；备份文件已保留：{}",
                backup_path.display()
            )),
        };
    }
    Ok(())
}

fn restore_taskmgr_takeover(
    backup_path: &Path,
    install_dir: &Path,
    remove_backup: bool,
) -> Result<(), String> {
    let text = fs::read_to_string(backup_path).map_err(|err| {
        win_locale::tr_format!(
            "读取任务管理器接管备份 {} 失败：{err}",
            backup_path.display()
        )
    })?;
    let backup = parse_taskmgr_backup(&text)?;
    match &backup {
        TaskmgrBackup::Legacy { .. } => restore_taskmgr_per_user_registry(&backup)?,
        TaskmgrBackup::PerUser { .. } => {
            restore_taskmgr_per_user_registry(&backup)?;
            remove_taskmgr_launcher(install_dir)?;
            cleanup_stale_global_taskmgr_ifeo()?;
        }
    }
    if remove_backup {
        fs::remove_file(backup_path).map_err(|err| {
            win_locale::tr_format!(
                "任务管理器接管已恢复，但删除备份文件 {} 失败：{err}",
                backup_path.display()
            )
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Elevated helper invocation (parent side)
// ---------------------------------------------------------------------------

pub(crate) fn helper_temp_dir() -> PathBuf {
    known_local_app_data()
        .map(|local| local.join("Temp"))
        .unwrap_or_else(std::env::temp_dir)
}

fn helper_result_path(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    helper_temp_dir().join(format!(
        "winshell-{prefix}-{}-{nanos}.result",
        std::process::id()
    ))
}

/// Elevated helpers must only ever write their result file into the user's
/// temp directory with the generated name, never an arbitrary path passed via
/// the command line (which an unelevated caller could otherwise point at a
/// system file before UAC consent).
pub(crate) fn valid_helper_result_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !name.starts_with("winshell-") || !name.ends_with(".result") {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let (Ok(temp), Ok(parent)) = (helper_temp_dir().canonicalize(), parent.canonicalize()) else {
        return false;
    };
    temp == parent
}

pub(crate) fn write_helper_result(path: &Path, line: &str) -> bool {
    if !valid_helper_result_path(path) {
        return false;
    }
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    result.is_ok()
}

fn valid_helper_state_dir(path: &Path) -> bool {
    // Ignore both the test-only override and an inherited LOCALAPPDATA
    // environment variable: an unelevated caller can set them, while the
    // elevated helper must only ever accept the current user's real known-
    // folder state directory.
    let Some(local) = known_local_app_data() else {
        return false;
    };
    let expected = local.join("win-shell-rs");
    let normalize = |value: &Path| {
        std::path::absolute(value)
            .unwrap_or_else(|_| value.to_path_buf())
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
    };
    !path.as_os_str().is_empty() && normalize(path) == normalize(&expected)
}

fn run_elevated_helper(
    parameters: &str,
    timeout_ms: u32,
    result_path: &Path,
) -> Result<String, String> {
    let _ = fs::remove_file(result_path);
    let exe = std::env::current_exe().map_err(|err| {
        win_locale::tr_format!("无法确定安装器路径，不能执行管理员辅助操作：{err}")
    })?;
    let verb = wide("runas");
    let exe_w = wide_path(&exe);
    let params_w = wide(parameters);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND::default(),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(err) = unsafe { ShellExecuteExW(&mut info) } {
        let code = err.code().0 as u32;
        if code == HRESULT_CANCELLED_UAC {
            return Err(win_locale::tr(
                "未获得管理员权限（已取消用户账户控制授权），已中止且未修改系统设置",
            )
            .to_string());
        }
        return Err(win_locale::tr_format!("启动管理员辅助进程失败：{err}"));
    }
    let process = info.hProcess;
    if process.0.is_null() {
        return Err(win_locale::tr("启动管理员辅助进程失败：未返回进程句柄").to_string());
    }
    let wait = unsafe { WaitForSingleObject(process, timeout_ms) };
    if wait == WAIT_TIMEOUT {
        let _ = unsafe { TerminateProcess(process, 1) };
    }
    let _ = unsafe { CloseHandle(process) };
    if wait == WAIT_TIMEOUT {
        let _ = fs::remove_file(result_path);
        return Err(win_locale::tr_format!(
            "管理员辅助操作超时（{} 秒），已终止",
            timeout_ms / 1000
        ));
    }
    if wait != WAIT_OBJECT_0 {
        let _ = fs::remove_file(result_path);
        return Err(win_locale::tr("等待管理员辅助进程失败").to_string());
    }
    let text = match fs::read_to_string(result_path) {
        Ok(text) => text,
        Err(err) => {
            return Err(win_locale::tr_format!(
                "管理员辅助进程未返回结果（{err}）；请检查是否被安全软件拦截，或稍后重试"
            ));
        }
    };
    let _ = fs::remove_file(result_path);
    parse_helper_result(&text)
}

fn parse_helper_result(text: &str) -> Result<String, String> {
    let line = text
        .trim_start_matches('\u{feff}')
        .trim()
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    if let Some(message) = line.strip_prefix("OK|") {
        return Ok(message.trim().to_string());
    }
    if let Some(message) = line.strip_prefix("ERR|") {
        let message = message.trim();
        return Err(if message.is_empty() {
            win_locale::tr("未知错误").to_string()
        } else {
            message.to_string()
        });
    }
    Err(win_locale::tr("管理员辅助进程返回的结果格式无效").to_string())
}

/// Quotes one argument using the Windows `CommandLineToArgvW` rules,
/// including escaping trailing backslashes so a directory like `E:\` does not
/// swallow the closing quote.
fn quote_param(value: &str) -> String {
    let trimmed = value.trim_end_matches('"');
    let mut out = String::with_capacity(trimmed.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in trimmed.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
                out.push('\\');
            }
            '"' => {
                for _ in 0..=backslashes {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..backslashes {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Runs the elevated apply helper for `selection` and returns its summary.
pub fn apply_takeover(
    state_dir: &Path,
    install_dir: &Path,
    selection: &TakeoverSelection,
) -> Result<String, String> {
    if selection.is_empty() {
        return Ok(win_locale::tr("未选择系统接管项").to_string());
    }
    let result_path = helper_result_path("takeover");
    let result_text = result_path.to_string_lossy().into_owned();
    let no_ifeo = shell_no_ifeo_requested();
    let parameters = format!(
        "{TAKEOVER_HELPER_FLAG} {} {} {} {} {} {}",
        quote_param(&result_text),
        quote_param(&state_dir.to_string_lossy()),
        quote_param(&install_dir.to_string_lossy()),
        quote_param(&selection.features_csv()),
        quote_param(&selection.services_csv()),
        if no_ifeo { "1" } else { "0" },
    );
    run_elevated_helper(&parameters, WAIT_HELPER_APPLY_MS, &result_path)
        .map_err(|err| win_locale::tr_format!("系统接管失败：{err}"))
}

/// Runs the elevated restore helper for `actions` and returns its summary.
pub fn restore_takeover(
    state_dir: &Path,
    install_dir: &Path,
    actions: &[RestoreAction],
) -> Result<String, String> {
    if actions.is_empty() {
        return Ok(String::new());
    }
    let result_path = helper_result_path("takeover-restore");
    let result_text = result_path.to_string_lossy().into_owned();
    let parameters = format!(
        "{TAKEOVER_RESTORE_HELPER_FLAG} {} {} {} {}",
        quote_param(&result_text),
        quote_param(&state_dir.to_string_lossy()),
        quote_param(&install_dir.to_string_lossy()),
        quote_param(&actions_csv(actions)),
    );
    run_elevated_helper(&parameters, WAIT_HELPER_RESTORE_MS, &result_path)
        .map_err(|err| win_locale::tr_format!("恢复原系统设置失败：{err}"))
}

/// Starts native `explorer.exe` from the non-elevated installer process.
/// Uses CreateProcessW with bInheritHandles=FALSE: a long-lived GUI child must
/// never inherit the caller's stdout/stderr pipes (scripted uninstall
/// redirection would otherwise stay open until explorer exits).
pub fn launch_native_explorer() -> Result<(), String> {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let explorer = root.join("explorer.exe");
    if !explorer.is_file() {
        return Err(win_locale::tr_format!(
            "找不到系统资源管理器：{}",
            explorer.display()
        ));
    }
    let application = wide_path(&explorer);
    let mut command_line = wide(&format!("\"{}\"", explorer.display()));
    let cwd = wide_path(&root);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(command_line.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR(cwd.as_ptr()),
            &startup,
            &mut info,
        )
        .map_err(|err| {
            win_locale::tr_format!("启动 Windows 资源管理器失败：{}", format_win32(&err))
        })?;
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(())
}

pub fn native_explorer_running() -> bool {
    !session_pids_by_name("explorer.exe").is_empty()
}

/// Waits until explorer.exe is present in the current session.
pub fn wait_native_explorer(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if native_explorer_running() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// True when a WinShell host process from `install_dir` currently owns the
/// shell taskbar window in this session (used to decide whether explorer
/// needs rescuing after a failed restore helper). Under the single-exe layout
/// other `win-shell.exe` modes must not be mistaken for the active host.
pub fn shell_host_running(install_dir: &Path) -> bool {
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    let Ok(hwnd) = (unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }) else {
        return false;
    };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return false;
    }
    let Some(session) = current_session_id() else {
        return false;
    };
    let mut owner_session = 0u32;
    if unsafe { ProcessIdToSessionId(pid, &mut owner_session) }.is_err() || owner_session != session
    {
        return false;
    }
    let Some(path) = process_image_path(pid) else {
        return false;
    };
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !name.eq_ignore_ascii_case("win-shell.exe")
        && !name.eq_ignore_ascii_case("win-shell-host.exe")
    {
        return false;
    }
    same_process_path(&path, &install_dir.join(name))
}

// ---------------------------------------------------------------------------
// Helper entry points (elevated process)
// ---------------------------------------------------------------------------

/// Environment flag enabling Shell policy takeover without the per-user
/// explorer command-line redirect (App Paths entry) for machines whose
/// security software blocks the registry writes.
pub const SHELL_NO_IFEO_ENV: &str = "WINSHELL_INSTALLER_SHELL_NO_IFEO";

pub fn shell_no_ifeo_requested() -> bool {
    std::env::var(SHELL_NO_IFEO_ENV)
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

pub fn try_run_helper(args: &[String]) -> Option<i32> {
    match args.first().map(String::as_str) {
        Some(TAKEOVER_HELPER_FLAG) => Some(run_apply_helper_cli(&args[1..])),
        Some(TAKEOVER_RESTORE_HELPER_FLAG) => Some(run_restore_helper_cli(&args[1..])),
        _ => None,
    }
}

fn run_apply_helper_cli(args: &[String]) -> i32 {
    if args.len() != 6 {
        return 2;
    }
    let result_path = Path::new(&args[0]);
    if !valid_helper_result_path(result_path) {
        return 2;
    }
    let state_dir = PathBuf::from(&args[1]);
    let install_dir = PathBuf::from(&args[2]);
    let outcome = helper_apply(&state_dir, &install_dir, &args[3], &args[4], args[5] == "1");
    match outcome {
        Ok(message) => {
            let line = format!("OK|{message}").replace(['\r', '\n'], " ");
            if !write_helper_result(result_path, &line) {
                return 1;
            }
            0
        }
        Err(message) => {
            let line = format!("ERR|{message}").replace(['\r', '\n'], " ");
            let _ = write_helper_result(result_path, &line);
            1
        }
    }
}

fn run_restore_helper_cli(args: &[String]) -> i32 {
    if args.len() != 4 {
        return 2;
    }
    let result_path = Path::new(&args[0]);
    if !valid_helper_result_path(result_path) {
        return 2;
    }
    let state_dir = PathBuf::from(&args[1]);
    let install_dir = PathBuf::from(&args[2]);
    let outcome = helper_restore(&state_dir, &install_dir, &args[3]);
    match outcome {
        Ok(message) => {
            let line = format!("OK|{message}").replace(['\r', '\n'], " ");
            if !write_helper_result(result_path, &line) {
                return 1;
            }
            0
        }
        Err(message) => {
            let line = format!("ERR|{message}").replace(['\r', '\n'], " ");
            let _ = write_helper_result(result_path, &line);
            1
        }
    }
}

/// Removes the `\\?\` prefix that `fs::canonicalize` adds on Windows. Registry
/// values (folder verbs, Shell policy, App Paths launcher) must use ordinary drive
/// or UNC paths so Explorer and Windows logon can execute them.
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return PathBuf::from(rest);
        }
    }
    path
}

fn backup_present(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            ensure_regular_backup_file(path)?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(win_locale::tr_format!(
            "检查备份文件 {} 失败：{err}",
            path.display()
        )),
    }
}

fn legacy_backup_present(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            ensure_regular_backup_file(path)?;
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(win_locale::tr_format!(
            "检查旧版备份文件 {} 失败：{err}",
            path.display()
        )),
    }
}

fn validate_taskmgr_backup_safety(backup: &TaskmgrBackup) -> Result<(), String> {
    match backup {
        TaskmgrBackup::Legacy {
            debugger_existed: true,
            ..
        } => Err(win_locale::tr(
            "旧版任务管理器接管备份记录了全局 HKLM IFEO Debugger 原值，无法验证完整性；为避免篡改风险已拒绝自动恢复",
        )
        .to_string()),
        _ => Ok(()),
    }
}

fn remove_legacy_file_best_effort(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.is_file()
        && !is_reparse_metadata(&meta)
    {
        let _ = fs::remove_file(path);
    }
}

fn migrate_legacy_shell_backup(legacy: &Path, protected: &Path) -> Result<(), String> {
    ensure_regular_backup_file(legacy)?;
    let snapshot = load_snapshot(legacy)
        .map_err(|err| win_locale::tr_format!("旧版 Shell/文件管理器备份无效：{err}"))?;
    validate_shell_snapshot_safety(&snapshot)?;
    save_snapshot(protected, &snapshot)
        .map_err(|err| win_locale::tr_format!("迁移旧版 Shell/文件管理器备份失败：{err}"))?;
    remove_legacy_file_best_effort(legacy);
    Ok(())
}

fn migrate_legacy_taskmgr_backup(legacy: &Path, protected: &Path) -> Result<(), String> {
    let text = read_backup_text(legacy)?;
    let backup = parse_taskmgr_backup(&text)?;
    validate_taskmgr_backup_safety(&backup)?;
    write_new_private_file(protected, &text)
        .map_err(|err| win_locale::tr_format!("迁移旧版任务管理器备份失败：{err}"))?;
    remove_legacy_file_best_effort(legacy);
    Ok(())
}

fn migrate_legacy_services_backup(legacy: &Path, protected: &Path) -> Result<(), String> {
    let text = read_backup_text(legacy)?;
    parse_services_backup(&text)?;
    write_new_private_file(protected, &text)
        .map_err(|err| win_locale::tr_format!("迁移旧版服务备份失败：{err}"))?;
    remove_legacy_file_best_effort(legacy);
    Ok(())
}

fn helper_apply(
    state_dir: &Path,
    install_dir: &Path,
    features_csv: &str,
    services_csv: &str,
    shell_no_ifeo: bool,
) -> Result<String, String> {
    if !process_is_elevated() {
        return Err(win_locale::tr("系统接管辅助进程未获得管理员权限").to_string());
    }
    if !valid_helper_state_dir(state_dir) {
        return Err(win_locale::t("无效的状态目录", "Invalid state directory").to_string());
    }
    enable_helper_privileges();
    let (shell, file_manager, task_manager) = TakeoverSelection::parse_features_csv(features_csv)?;
    let services = TakeoverSelection::parse_services_csv(services_csv)?;
    if !shell && !file_manager && !task_manager && services.is_empty() {
        return Err(win_locale::tr("未选择任何接管项").to_string());
    }
    let install_dir = strip_verbatim_prefix(
        fs::canonicalize(install_dir)
            .map_err(|err| win_locale::tr_format!("安装目录不可访问：{err}"))?,
    );
    let selection = TakeoverSelection {
        shell,
        file_manager,
        task_manager,
        services: services.clone(),
    };
    let available: Vec<String> = fs::read_dir(&install_dir)
        .map_err(|err| win_locale::tr_format!("读取安装目录失败：{err}"))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            fs::symlink_metadata(entry.path())
                .is_ok_and(|meta| meta.is_file() && !is_reparse_metadata(&meta))
        })
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    selection.validate_files(&available)?;

    let paths = protected_backup_paths(state_dir)?;
    let shell_backup = paths.shell.clone();
    let taskmgr_backup = paths.taskmgr.clone();
    let services_backup = paths.services.clone();
    if (shell || file_manager)
        && (backup_present(&shell_backup)?
            || legacy_backup_present(&legacy_shell_backup_path(state_dir))?)
    {
        return Err(win_locale::tr_format!(
            "Shell/文件夹接管备份已存在：{}；请先卸载恢复原系统后再重新接管",
            shell_backup.display()
        ));
    }
    if task_manager
        && (backup_present(&taskmgr_backup)?
            || legacy_backup_present(&legacy_taskmgr_backup_path(state_dir))?)
    {
        return Err(win_locale::tr_format!(
            "任务管理器接管备份已存在：{}；请先卸载恢复原系统后再重新接管",
            taskmgr_backup.display()
        ));
    }
    if !services.is_empty()
        && (backup_present(&services_backup)?
            || legacy_backup_present(&legacy_services_backup_path(state_dir))?)
    {
        return Err(win_locale::tr_format!(
            "服务停用备份已存在：{}；请先卸载恢复原系统后再重新接管",
            services_backup.display()
        ));
    }
    if shell
        && (!list_processes_by_name("win-shell.exe").is_empty()
            || !list_processes_by_name("win-shell-host.exe").is_empty())
    {
        return Err(win_locale::tr(
            "检测到已有 WinShell 外壳进程在运行；请先退出该外壳后再执行接管，未做任何修改",
        )
        .to_string());
    }
    // All backup preflight checks passed; stale restore markers from an
    // earlier uninstall cannot apply to this fresh takeover.
    clear_markers_for_apply(state_dir, &paths.dir, &selection);

    // Capture the user's primary token before touching anything: it is needed
    // to launch the host de-elevated and to restore explorer on rollback.
    let explorer_token = if shell {
        Some(explorer_primary_token()?)
    } else {
        None
    };

    let mut applied_shell = false;
    let mut applied_taskmgr = false;
    let mut applied_services = false;
    let rollback = |applied_shell: bool,
                    applied_taskmgr: bool,
                    applied_services: bool,
                    explorer_token: Option<&OwnedHandle>|
     -> Vec<String> {
        let mut failures = Vec::new();
        if let Err(err) = stop_shell_processes(&install_dir) {
            failures.push(err);
        }
        if applied_shell && let Err(err) = restore_confirmed_production(&shell_backup) {
            failures.push(err.to_string());
        }
        if applied_taskmgr
            && let Err(err) = restore_taskmgr_takeover(&taskmgr_backup, &install_dir, true)
        {
            failures.push(err);
        }
        if (applied_services || services_backup.exists())
            && let Err(err) = restore_services_from_backup(&services_backup, true)
        {
            failures.push(err);
        }
        if let Some(token) = explorer_token
            && let Err(err) = start_explorer_with_token(token)
        {
            failures.push(err);
        }
        failures
    };

    let mut registry_count = 0usize;
    if shell || file_manager {
        let features = PlanFeatures {
            shell,
            file_manager,
            explorer_routing: !(shell && shell_no_ifeo),
        };
        match install_confirmed_production_for(&install_dir, &shell_backup, features) {
            Ok(outcome) => {
                registry_count = outcome
                    .lines
                    .iter()
                    .filter(|line| line.contains("已写入"))
                    .count();
                applied_shell = true;
            }
            Err(err) => {
                // The engine removes its backup when it rolled back cleanly.
                // If the backup is still present, some registry writes may
                // remain; restore from that snapshot before returning.
                applied_shell = shell_backup.exists();
                let failures = rollback(applied_shell, false, false, explorer_token.as_ref());
                return Err(with_rollback_note(
                    win_locale::tr_format!("写入 Shell/文件夹注册表失败：{err}"),
                    failures,
                ));
            }
        }
    }

    if task_manager {
        if let Err(err) = apply_taskmgr_takeover(&install_dir, &taskmgr_backup) {
            let taskmgr_may_be_dirty = applied_taskmgr || taskmgr_backup.exists();
            let failures = rollback(
                applied_shell,
                taskmgr_may_be_dirty,
                false,
                explorer_token.as_ref(),
            );
            return Err(with_rollback_note(err, failures));
        }
        applied_taskmgr = true;
    }

    if !services.is_empty() {
        if let Err(err) = apply_services(&services, &services_backup) {
            let services_may_be_dirty = applied_services || services_backup.exists();
            let failures = rollback(
                applied_shell,
                applied_taskmgr,
                services_may_be_dirty,
                explorer_token.as_ref(),
            );
            return Err(with_rollback_note(err, failures));
        }
        applied_services = true;
    }

    let mut host_pid = 0u32;
    if shell {
        let host_exe = install_dir.join("win-shell.exe");
        let token = explorer_token
            .as_ref()
            .ok_or_else(|| win_locale::tr("缺少普通用户令牌").to_string());
        let token = match token {
            Ok(token) => token,
            Err(err) => {
                let failures = rollback(applied_shell, applied_taskmgr, applied_services, None);
                return Err(with_rollback_note(err, failures));
            }
        };
        let launch = launch_process_with_token(token, &host_exe, &install_dir, &["host"]);
        let (pid, process) = match launch {
            Ok(value) => value,
            Err(err) => {
                let failures = rollback(
                    applied_shell,
                    applied_taskmgr,
                    applied_services,
                    Some(token),
                );
                return Err(with_rollback_note(err, failures));
            }
        };
        host_pid = pid;
        if let Err(err) = wait_host_ready(pid, &process, Duration::from_secs(25)) {
            let _ = terminate_pid(pid);
            let failures = rollback(
                applied_shell,
                applied_taskmgr,
                applied_services,
                Some(token),
            );
            return Err(with_rollback_note(err, failures));
        }
        // End native explorer in this session only. If any explorer remains or
        // the host dies, roll back and bring explorer back with the user token.
        let explorer_pids = session_pids_by_name("explorer.exe");
        let mut kill_error = None;
        for explorer_pid in explorer_pids {
            if let Err(err) = terminate_pid(explorer_pid) {
                kill_error = Some(err);
                break;
            }
        }
        if kill_error.is_none()
            && !wait_no_process_in_session("explorer.exe", Duration::from_secs(8))
        {
            kill_error = Some(win_locale::tr("等待 explorer.exe 退出超时").to_string());
        }
        if kill_error.is_none() {
            // Give the host a moment to notice the exit; its tray retry runs
            // once per second and `wait_shell_tray_ready` waits up to 15s.
            std::thread::sleep(Duration::from_millis(300));
            if process_exited(&process) {
                kill_error = Some(win_locale::tr("接管后 WinShell 外壳进程意外退出").to_string());
            }
        }
        if let Some(err) = kill_error {
            // If explorer is still alive we must not kill it; stop host first.
            if !session_pids_by_name("explorer.exe").is_empty() {
                let _ = terminate_pid(pid);
            }
            drop(process);
            let failures = rollback(
                applied_shell,
                applied_taskmgr,
                applied_services,
                Some(token),
            );
            // rollback restores registry and makes sure explorer is running;
            // also stop our host after registry restore so it cannot linger.
            let _ = stop_shell_processes(&install_dir);
            return Err(with_rollback_note(err, failures));
        }
        if let Err(err) = wait_shell_tray_ready(host_pid, &process, Duration::from_secs(15)) {
            drop(process);
            let failures = rollback(
                applied_shell,
                applied_taskmgr,
                applied_services,
                Some(token),
            );
            let _ = stop_shell_processes(&install_dir);
            return Err(with_rollback_note(err, failures));
        }
    }

    let mut parts = Vec::new();
    if registry_count > 0 {
        parts.push(win_locale::tr_format!(
            "已写入 {registry_count} 项 Shell/文件管理器接管设置"
        ));
    }
    if task_manager {
        parts.push(win_locale::tr("已接管任务管理器").to_string());
    }
    if !services.is_empty() {
        parts.push(win_locale::tr_format!(
            "已停止并禁用 {} 个后台服务",
            services.len()
        ));
    }
    if shell {
        parts.push(win_locale::tr_format!(
            "已切换桌面/任务栏/开始菜单（host PID {host_pid}）"
        ));
        if shell_no_ifeo {
            parts.push(
                win_locale::tr(
                    "已按 --shell-no-ifeo 模式跳过 explorer 命令行重定向（兼容安全软件拦截）",
                )
                .to_string(),
            );
        }
    }
    Ok(parts.join("；"))
}

fn list_processes_by_name(exe_name: &str) -> Vec<u32> {
    list_processes()
        .into_iter()
        .filter(|proc| proc.pid != std::process::id() && proc.name.eq_ignore_ascii_case(exe_name))
        .map(|proc| proc.pid)
        .collect()
}

fn with_rollback_note(error: String, failures: Vec<String>) -> String {
    if failures.is_empty() {
        win_locale::tr_format!("{error}；已回滚本次系统修改")
    } else {
        win_locale::tr_format!(
            "{error}；回滚时出现 {} 项失败：{}（请保留备份文件以便恢复）",
            failures.len(),
            failures.join("；")
        )
    }
}

fn helper_restore(
    state_dir: &Path,
    install_dir: &Path,
    actions_csv: &str,
) -> Result<String, String> {
    if !process_is_elevated() {
        return Err(win_locale::tr("恢复原系统设置辅助进程未获得管理员权限").to_string());
    }
    if !valid_helper_state_dir(state_dir) {
        return Err(win_locale::t("无效的状态目录", "Invalid state directory").to_string());
    }
    enable_helper_privileges();
    let actions = parse_actions_csv(actions_csv)?;
    if actions.is_empty() {
        return Err(win_locale::tr("未指定要恢复的接管项").to_string());
    }
    let paths = protected_backup_paths(state_dir)?;
    let shell_backup = paths.shell.clone();
    let taskmgr_backup = paths.taskmgr.clone();
    let services_backup = paths.services.clone();
    let shell_action = actions.contains(&RestoreAction::Shell);
    let files_action = actions.contains(&RestoreAction::Files);
    let restore_registry = shell_action || files_action;
    let restore_taskmgr = actions.contains(&RestoreAction::TaskManager);
    let restore_services = actions.contains(&RestoreAction::Services);
    let marker = |action: RestoreAction| restore_marker_path(state_dir, action);

    // One-time migration from the old per-user state directory into the
    // admin-protected backup directory. Only validated content is copied into
    // the protected directory, and unsafe legacy HKLM restore data is rejected.
    if restore_registry
        && !backup_present(&shell_backup)?
        && legacy_backup_present(&legacy_shell_backup_path(state_dir))?
    {
        migrate_legacy_shell_backup(&legacy_shell_backup_path(state_dir), &shell_backup)?;
    }
    if restore_taskmgr
        && !backup_present(&taskmgr_backup)?
        && legacy_backup_present(&legacy_taskmgr_backup_path(state_dir))?
    {
        migrate_legacy_taskmgr_backup(&legacy_taskmgr_backup_path(state_dir), &taskmgr_backup)?;
    }
    if restore_services
        && !backup_present(&services_backup)?
        && legacy_backup_present(&legacy_services_backup_path(state_dir))?
    {
        migrate_legacy_services_backup(&legacy_services_backup_path(state_dir), &services_backup)?;
    }

    // Validate every requested backup before making any change. If a backup is
    // already gone but its completion marker exists, that action was finished
    // by an earlier helper run whose caller failed to update the manifest.
    let mut skip_registry = false;
    if restore_registry {
        if backup_present(&shell_backup)? {
            let snapshot = load_snapshot(&shell_backup)
                .map_err(|err| win_locale::tr_format!("{err}；未做任何修改"))?;
            validate_shell_snapshot_safety(&snapshot)
                .map_err(|err| win_locale::tr_format!("{err}；未做任何修改"))?;
        } else {
            let mut all_marked = true;
            for action in &actions {
                if matches!(action, RestoreAction::Shell | RestoreAction::Files)
                    && !marker(*action).is_file()
                {
                    all_marked = false;
                }
            }
            if all_marked {
                skip_registry = true;
            } else {
                return Err(win_locale::tr_format!(
                    "未找到 Shell/文件管理器接管备份：{}，且没有恢复完成标记；未做任何修改",
                    shell_backup.display()
                ));
            }
        }
    }
    let mut skip_taskmgr = false;
    if restore_taskmgr {
        if backup_present(&taskmgr_backup)? {
            let text = read_backup_text(&taskmgr_backup)
                .map_err(|err| win_locale::tr_format!("{err}；未做任何修改"))?;
            let backup = parse_taskmgr_backup(&text)?;
            validate_taskmgr_backup_safety(&backup)?;
        } else if marker(RestoreAction::TaskManager).is_file() {
            skip_taskmgr = true;
        } else {
            return Err(win_locale::tr_format!(
                "未找到任务管理器接管备份：{}，且没有恢复完成标记；未做任何修改",
                taskmgr_backup.display()
            ));
        }
    }
    let mut skip_services = false;
    if restore_services {
        if backup_present(&services_backup)? {
            let text = read_backup_text(&services_backup)
                .map_err(|err| win_locale::tr_format!("{err}；未做任何修改"))?;
            parse_services_backup(&text)?;
        } else if marker(RestoreAction::Services).is_file() {
            skip_services = true;
        } else {
            return Err(win_locale::tr_format!(
                "未找到服务停用备份：{}，且没有恢复完成标记；未做任何修改",
                services_backup.display()
            ));
        }
    }

    let mut summary_parts = Vec::new();
    // Restore services first (most likely to hit a dependency error) while the
    // active WinShell desktop is still alive, so a failure happens before the
    // shell process is touched.
    if restore_services {
        if skip_services {
            summary_parts.push(win_locale::tr("系统服务此前已恢复").to_string());
        } else {
            // Keep the backup until the completion marker is on disk, so a
            // failed marker write can always be retried safely.
            let count = restore_services_from_backup(&services_backup, false)?;
            write_restore_marker(state_dir, RestoreAction::Services)?;
            fs::remove_file(&services_backup).map_err(|err| {
                win_locale::tr_format!(
                    "系统服务已恢复，但删除备份文件 {} 失败：{err}",
                    services_backup.display()
                )
            })?;
            summary_parts.push(win_locale::tr_format!("已恢复 {count} 个系统服务的原状态"));
        }
    }
    if restore_taskmgr {
        if skip_taskmgr {
            summary_parts.push(win_locale::tr("任务管理器接管此前已恢复").to_string());
        } else {
            restore_taskmgr_takeover(&taskmgr_backup, install_dir, false)?;
            write_restore_marker(state_dir, RestoreAction::TaskManager)?;
            fs::remove_file(&taskmgr_backup).map_err(|err| {
                win_locale::tr_format!(
                    "任务管理器接管已恢复，但删除备份文件 {} 失败：{err}",
                    taskmgr_backup.display()
                )
            })?;
            summary_parts.push(win_locale::tr("已恢复任务管理器原设置").to_string());
        }
    }
    if restore_registry {
        if skip_registry {
            summary_parts.push(win_locale::tr("Shell/文件管理器接管此前已恢复").to_string());
        } else {
            restore_confirmed_production(&shell_backup)
                .map_err(|err| win_locale::tr_format!("恢复 Shell/文件管理器失败：{err}"))?;
            for action in &actions {
                if matches!(action, RestoreAction::Shell | RestoreAction::Files) {
                    write_restore_marker(state_dir, *action)?;
                }
            }
            summary_parts.push(win_locale::tr("已恢复原 Shell/文件管理器注册表设置").to_string());
        }
    }
    if restore_registry {
        remove_legacy_file_best_effort(&legacy_shell_backup_path(state_dir));
    }
    if restore_taskmgr {
        remove_legacy_file_best_effort(&legacy_taskmgr_backup_path(state_dir));
    }
    if restore_services {
        remove_legacy_file_best_effort(&legacy_services_backup_path(state_dir));
    }
    // Elevated cleanup: the non-elevated uninstaller may not be allowed to
    // terminate a higher-integrity host/watchdog/UI app, and killing the host
    // before the original Shell registration is restored would make Winlogon
    // restart the still-registered win-shell.exe host in a loop. Stop every
    // WinShell process from the install directory only after the restore
    // operations above succeeded; the uninstaller then launches Explorer and
    // removes the now-unlocked binaries.
    let (stopped_all, failed_all) = force_stop_shell_processes(install_dir);
    if !failed_all.is_empty() {
        let status = if summary_parts.is_empty() {
            win_locale::tr("原系统设置尚未修改").to_string()
        } else {
            win_locale::tr_format!("已恢复：{}", summary_parts.join("；"))
        };
        return Err(win_locale::tr_format!(
            "{status}；但无法停止正在运行的 WinShell 程序：{}",
            failed_all.join("；")
        ));
    }
    if !stopped_all.is_empty() {
        summary_parts.push(win_locale::tr_format!(
            "已强制停止 {} 个正在运行的 WinShell 程序",
            stopped_all.len()
        ));
    }
    if summary_parts.is_empty() {
        summary_parts.push(win_locale::tr("原系统接管设置已恢复").to_string());
    }
    Ok(summary_parts.join("；"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_prefix_keeps_normal_executable_paths() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\WinShell-Test")),
            PathBuf::from(r"C:\WinShell-Test")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\WinShell")),
            PathBuf::from(r"\\server\share\WinShell")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"C:\WinShell-Test")),
            PathBuf::from(r"C:\WinShell-Test")
        );
    }

    #[test]
    fn quote_param_handles_spaces_and_trailing_backslash() {
        assert_eq!(
            quote_param(r"C:\Program Files\WinShell"),
            r#""C:\Program Files\WinShell""#
        );
        assert_eq!(quote_param(r"E:\"), r#""E:\\""#);
        assert_eq!(quote_param(r#"a"b"#), r#""a\"b""#);
    }

    #[test]
    fn selection_csv_round_trip_and_aliases() {
        let selection =
            TakeoverSelection::from_cli_csv(Some("all"), Some("all")).expect("parse all");
        assert!(selection.shell && selection.file_manager && selection.task_manager);
        assert_eq!(selection.services.len(), 4);
        assert_eq!(selection.features_csv(), "shell,files,taskmgr");
        assert_eq!(selection.services_csv(), "WSearch,SysMain,DiagTrack,WerSvc");

        let custom =
            TakeoverSelection::from_cli_csv(Some("shell,filemanager"), Some("wsearch,DiagTrack"))
                .unwrap();
        assert!(custom.shell && custom.file_manager && !custom.task_manager);
        assert_eq!(
            custom.services,
            vec![OptionalService::WSearch, OptionalService::DiagTrack]
        );

        let none = TakeoverSelection::from_cli_csv(None, None).unwrap();
        assert!(none.is_empty());
        assert_eq!(none.features_csv(), "none");
        assert_eq!(none.services_csv(), "none");
    }

    #[test]
    fn selection_rejects_unknown_tokens() {
        assert!(TakeoverSelection::from_cli_csv(Some("bogus"), None).is_err());
        assert!(TakeoverSelection::from_cli_csv(None, Some("bogus")).is_err());
    }

    #[test]
    fn feature_validation_requires_relevant_components() {
        let selection = TakeoverSelection {
            shell: true,
            file_manager: true,
            task_manager: true,
            services: Vec::new(),
        };
        let files_only = [ComponentId::Files];
        let err = selection.validate_features(&files_only).unwrap_err();
        assert!(err.contains("桌面与任务栏外壳"), "unexpected: {err}");
        selection
            .validate_features(&[ComponentId::Host, ComponentId::Files, ComponentId::Taskmgr])
            .unwrap();
        // The shared exe alone cannot prove taskmgr is installed.
        assert!(
            TakeoverSelection {
                task_manager: true,
                ..TakeoverSelection::default()
            }
            .validate_features(&[ComponentId::Files])
            .is_err()
        );
        let available = vec![
            "win-shell.exe".to_string(),
            "win-shell-launcher.exe".to_string(),
        ];
        selection.validate_files(&available).unwrap();
        assert!(
            selection
                .validate_files(&["win-shell.exe".to_string()])
                .is_err()
        );
    }

    #[test]
    fn taskmgr_backup_round_trip_and_strict_parse() {
        let existed = TaskmgrBackup::PerUser {
            app_path_existed: true,
            app_path: r#""C:\Tools\old-taskmgr.exe""#.to_string(),
        };
        assert_eq!(
            parse_taskmgr_backup(&encode_taskmgr_backup(&existed)).unwrap(),
            existed
        );
        let absent = TaskmgrBackup::PerUser {
            app_path_existed: false,
            app_path: String::new(),
        };
        assert_eq!(
            parse_taskmgr_backup(&encode_taskmgr_backup(&absent)).unwrap(),
            absent
        );
        // Legacy 0.3.5 and earlier IFEO backups remain readable for upgrade/uninstall.
        let legacy = TaskmgrBackup::Legacy {
            debugger_existed: true,
            debugger: r#""C:\Tools\dbg.exe""#.to_string(),
        };
        assert_eq!(
            parse_taskmgr_backup(&encode_taskmgr_backup(&legacy)).unwrap(),
            legacy
        );
        let legacy_absent = TaskmgrBackup::Legacy {
            debugger_existed: false,
            debugger: String::new(),
        };
        assert_eq!(
            parse_taskmgr_backup(&encode_taskmgr_backup(&legacy_absent)).unwrap(),
            legacy_absent
        );
        assert!(parse_taskmgr_backup("debugger_existed=2\ndebugger=\n").is_err());
        assert!(parse_taskmgr_backup("debugger_existed=1\n").is_err());
        assert!(parse_taskmgr_backup("debugger_existed=0\ndebugger=x\n").is_err());
        assert!(parse_taskmgr_backup("debugger_existed=1\ndebugger=x\nextra=1\n").is_err());
        assert!(parse_taskmgr_backup("WINSHELL_TASKMGR_BACKUP_V2\n").is_err());
        assert!(
            parse_taskmgr_backup("WINSHELL_TASKMGR_BACKUP_V2\napp_path_existed=0\napp_path=x\n")
                .is_err()
        );
        assert!(
            parse_taskmgr_backup("WINSHELL_TASKMGR_BACKUP_V2\napp_path_existed=1\napp_path=\n")
                .is_err()
        );
        assert!(
            parse_taskmgr_backup(
                "WINSHELL_TASKMGR_BACKUP_V2\napp_path_existed=1\napp_path=x\nextra=1\n"
            )
            .is_err()
        );
        assert!(taskmgr_debugger_points_to_ours(
            r#""C:\Program Files\WinShell-RS\win-shell.exe" taskmgr "C:\Windows\System32\taskmgr.exe""#
        ));
        assert!(taskmgr_debugger_points_to_ours(
            r#""C:\Old\win-taskmgr.exe""#
        ));
        assert!(!taskmgr_debugger_points_to_ours(
            r#""C:\Program Files\WinShell-RS\win-shell.exe" files"#
        ));
        assert!(!taskmgr_debugger_points_to_ours(
            r#""C:\Tools\dbg.exe" --marker win-taskmgr.exe"#
        ));
    }

    #[test]
    fn services_backup_round_trip_and_rejects_corruption() {
        let entries = vec![
            ServiceBackupEntry {
                service: OptionalService::WSearch,
                start_type: 2,
                was_running: true,
            },
            ServiceBackupEntry {
                service: OptionalService::SysMain,
                start_type: 3,
                was_running: false,
            },
        ];
        let text = encode_services_backup(&entries);
        assert_eq!(parse_services_backup(&text).unwrap(), entries);
        assert!(parse_services_backup("WIN_SHELL_SERVICES_BACKUP_V0\n").is_err());
        assert!(
            parse_services_backup(
                "WINSHELL_SERVICES_BACKUP_V1\nservice\tWSearch\t2\t0\nservice\tWSearch\t3\t0\n"
            )
            .is_err()
        );
        assert!(
            parse_services_backup("WINSHELL_SERVICES_BACKUP_V1\nservice\tWSearch\t9\t0\n").is_err()
        );
        assert!(parse_services_backup("WINSHELL_SERVICES_BACKUP_V1\n").is_err());
    }

    #[test]
    fn actions_round_trip() {
        let actions = vec![
            RestoreAction::Services,
            RestoreAction::Shell,
            RestoreAction::TaskManager,
            RestoreAction::Files,
            RestoreAction::Shell,
        ];
        let mut unique = actions.clone();
        unique.sort();
        unique.dedup();
        let parsed = parse_actions_csv(&actions_csv(&unique)).unwrap();
        assert_eq!(parsed, unique);
        assert!(parse_actions_csv("services,unknown").is_err());
    }

    #[test]
    fn uninstall_plan_restores_dependencies_and_services() {
        let record = TakeoverRecord {
            features: vec![
                TakeoverFeature::Shell,
                TakeoverFeature::FileManager,
                TakeoverFeature::TaskManager,
            ],
            services: vec![OptionalService::WSearch],
        };
        // Uninstall host while Files and Task Manager remain: snapshot (shell +
        // folder verbs) must both be restored, and win-files.exe stays on disk.
        let remaining_components = vec![ComponentId::Files, ComponentId::Taskmgr];
        let plan = plan_uninstall_restore(&record, &remaining_components);
        assert_eq!(plan.actions, vec![RestoreAction::Shell]);
        assert!(plan.restart_explorer);
        assert_eq!(
            plan.updated_record.features,
            vec![TakeoverFeature::TaskManager]
        );
        assert_eq!(plan.updated_record.services, vec![OptionalService::WSearch]);

        // Uninstall files only while host and Task Manager remain: shared
        // win-files stays, nothing is restored.
        let remaining_components = vec![ComponentId::Host, ComponentId::Taskmgr];
        let plan = plan_uninstall_restore(&record, &remaining_components);
        assert!(plan.actions.is_empty());
        assert_eq!(plan.updated_record, record.canonical());

        // Uninstall taskmgr only: taskmgr IFEO restored, shell/files and
        // services kept while other components remain.
        let remaining_components = vec![ComponentId::Host, ComponentId::Files];
        let plan = plan_uninstall_restore(&record, &remaining_components);
        assert_eq!(plan.actions, vec![RestoreAction::TaskManager]);
        assert!(!plan.restart_explorer);
        assert_eq!(
            plan.updated_record.features,
            vec![TakeoverFeature::Shell, TakeoverFeature::FileManager]
        );
        assert_eq!(plan.updated_record.services, vec![OptionalService::WSearch]);

        // Final component removal restores everything.
        let plan = plan_uninstall_restore(&record, &[]);
        assert_eq!(
            plan.actions,
            vec![
                RestoreAction::Shell,
                RestoreAction::TaskManager,
                RestoreAction::Services
            ]
        );
        assert!(plan.updated_record.is_empty());
    }

    #[test]
    fn uninstall_plan_for_files_only_snapshot() {
        let record = TakeoverRecord {
            features: vec![TakeoverFeature::FileManager],
            services: Vec::new(),
        };
        let remaining_components = vec![ComponentId::Taskmgr];
        let plan = plan_uninstall_restore(&record, &remaining_components);
        assert_eq!(plan.actions, vec![RestoreAction::Files]);
        assert!(!plan.restart_explorer);
        assert!(plan.updated_record.is_empty());
    }

    #[test]
    fn upgrade_restore_actions_cover_full_record() {
        let all = TakeoverRecord {
            features: vec![
                TakeoverFeature::TaskManager,
                TakeoverFeature::FileManager,
                TakeoverFeature::Shell,
            ],
            services: vec![OptionalService::WSearch, OptionalService::WerSvc],
        };
        assert_eq!(
            all.restore_actions(),
            vec![
                RestoreAction::Shell,
                RestoreAction::TaskManager,
                RestoreAction::Services
            ]
        );
        let files_only = TakeoverRecord {
            features: vec![TakeoverFeature::FileManager],
            services: Vec::new(),
        };
        assert_eq!(files_only.restore_actions(), vec![RestoreAction::Files]);
        assert!(TakeoverRecord::default().restore_actions().is_empty());
    }

    #[test]
    fn helper_result_path_must_stay_in_temp_with_generated_name() {
        let temp = helper_temp_dir();
        let valid = temp.join(format!("winshell-test-{}.result", std::process::id()));
        let _ = fs::remove_file(&valid);
        assert!(valid_helper_result_path(&valid));
        assert!(write_helper_result(&valid, "OK|done"));
        assert_eq!(fs::read_to_string(&valid).unwrap(), "OK|done");
        assert!(!write_helper_result(&valid, "second"));
        let _ = fs::remove_file(&valid);
        assert!(!valid_helper_result_path(Path::new(
            r"C:\Windows\winshell-1.result"
        )));
        assert!(!valid_helper_result_path(Path::new(
            "relative-winshell-1.result"
        )));
        assert!(!valid_helper_result_path(&temp.join("not-a-result.txt")));
        let outside = temp.join("outside-target.txt");
        let _ = fs::remove_file(&outside);
        assert!(!write_helper_result(&outside, "must-not-write"));
        assert!(!outside.exists());
        assert!(valid_helper_state_dir(&state_dir()));
        assert!(!valid_helper_state_dir(Path::new(
            r"C:\Windows\Temp\winshell-evil-state"
        )));
        assert!(!valid_helper_state_dir(Path::new(
            r"C:\Users\Public\AppData\Local\win-shell-rs"
        )));
    }

    #[test]
    fn protected_backup_paths_live_under_program_data_not_user_state() {
        let user_state = PathBuf::from(r"C:\Users\Example\AppData\Local\win-shell-rs");
        let backup_dir = backup_dir_display(&user_state);
        assert!(
            backup_dir.starts_with(
                known_program_data()
                    .unwrap()
                    .join("WinShell-RS")
                    .join("backups")
            )
        );
        assert!(!backup_dir.starts_with(&user_state));
        assert_ne!(
            shell_backup_path(&user_state),
            legacy_shell_backup_path(&user_state)
        );
        assert_eq!(
            legacy_shell_backup_path(&user_state),
            user_state.join("shell-backup.txt")
        );
    }

    #[test]
    fn shell_snapshot_safety_allows_hkcu_and_stock_winlogon_only() {
        let saved = |hive: Hive,
                     subkey: &str,
                     name: &str,
                     existed: bool,
                     value: Option<RegValueData>,
                     key_existed: bool| {
            win_shell_setup::SavedValue {
                hive,
                subkey: subkey.to_string(),
                name: name.to_string(),
                existed,
                value,
                key_existed,
            }
        };
        let hkcu = win_shell_setup::BackupSnapshot {
            entries: vec![saved(
                Hive::Hkcu,
                r"Software\Microsoft\Windows\CurrentVersion\Policies\System",
                "Shell",
                true,
                Some(RegValueData::Sz(r"C:\Tools\shell.exe".to_string())),
                true,
            )],
        };
        assert!(validate_shell_snapshot_safety(&hkcu).is_ok());

        let stock_winlogon = win_shell_setup::BackupSnapshot {
            entries: vec![saved(
                Hive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
                "Shell",
                true,
                Some(RegValueData::Sz("explorer.exe".to_string())),
                true,
            )],
        };
        assert!(validate_shell_snapshot_safety(&stock_winlogon).is_ok());

        let malicious_winlogon = win_shell_setup::BackupSnapshot {
            entries: vec![saved(
                Hive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
                "Shell",
                true,
                Some(RegValueData::Sz(r"C:\Users\Public\evil.exe".to_string())),
                true,
            )],
        };
        assert!(validate_shell_snapshot_safety(&malicious_winlogon).is_err());

        let missing_key_state = win_shell_setup::BackupSnapshot {
            entries: vec![saved(
                Hive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon",
                "Shell",
                false,
                None,
                false,
            )],
        };
        assert!(validate_shell_snapshot_safety(&missing_key_state).is_err());

        let ifeo_absent = win_shell_setup::BackupSnapshot {
            entries: vec![saved(
                Hive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
                "Debugger",
                false,
                None,
                true,
            )],
        };
        assert!(validate_shell_snapshot_safety(&ifeo_absent).is_ok());

        let ifeo_present = win_shell_setup::BackupSnapshot {
            entries: vec![saved(
                Hive::Hklm,
                r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\explorer.exe",
                "Debugger",
                true,
                Some(RegValueData::Sz(r"C:\Users\Public\evil.exe".to_string())),
                true,
            )],
        };
        assert!(validate_shell_snapshot_safety(&ifeo_present).is_err());
    }

    #[test]
    fn taskmgr_legacy_global_ifeo_restore_requires_absent_value() {
        assert!(
            validate_taskmgr_backup_safety(&TaskmgrBackup::PerUser {
                app_path_existed: false,
                app_path: String::new(),
            })
            .is_ok()
        );
        assert!(
            validate_taskmgr_backup_safety(&TaskmgrBackup::Legacy {
                debugger_existed: false,
                debugger: String::new(),
            })
            .is_ok()
        );
        assert!(
            validate_taskmgr_backup_safety(&TaskmgrBackup::Legacy {
                debugger_existed: true,
                debugger: r"C:\Users\Public\evil.exe".to_string(),
            })
            .is_err()
        );
    }

    #[test]
    fn backup_file_size_limit_rejects_oversized_file() {
        let path = std::env::temp_dir().join(format!(
            "winshell-oversized-backup-{}.txt",
            std::process::id()
        ));
        let oversized = vec![b'a'; (MAX_BACKUP_FILE_BYTES + 1) as usize];
        let _ = fs::write(&path, oversized);
        assert!(ensure_regular_backup_file(&path).is_err());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn taskmgr_app_path_points_to_launcher_is_detected() {
        assert!(taskmgr_app_path_points_to_ours(
            r"C:\Apps\WinShell\win-taskmgr-launcher.exe"
        ));
        assert!(taskmgr_app_path_points_to_ours(
            "  \"C:\\Program Files\\WinShell\\WIN-TASKMGR-LAUNCHER.EXE\" "
        ));
        assert!(!taskmgr_app_path_points_to_ours(
            r"C:\Windows\System32\Taskmgr.exe"
        ));
        assert!(!taskmgr_app_path_points_to_ours(""));
        assert!(!taskmgr_app_path_points_to_ours(
            r"C:\Windows\System32\WinShell\win-shell.exe"
        ));
    }

    #[test]
    fn restore_marker_refuses_hard_linked_target_without_truncating_it() {
        let root = std::env::temp_dir().join(format!(
            "winshell-restore-marker-hardlink-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let victim = root.join("victim.txt");
        fs::write(&victim, b"precious").unwrap();
        let marker = restore_marker_path(&root, RestoreAction::Shell);
        fs::hard_link(&victim, &marker).unwrap();

        assert!(write_restore_marker(&root, RestoreAction::Shell).is_err());
        assert_eq!(
            fs::read(&victim).unwrap(),
            b"precious",
            "a hard link planted at the marker name must not be written through"
        );

        let fresh = root.join("fresh");
        fs::create_dir_all(&fresh).unwrap();
        write_restore_marker(&fresh, RestoreAction::Shell).unwrap();
        assert_eq!(
            fs::read_to_string(restore_marker_path(&fresh, RestoreAction::Shell)).unwrap(),
            "restored\n"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
