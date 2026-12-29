//! Enumerates and toggles Task Manager's "Startup apps" entries.
//!
//! Windows exposes startup entries through three independent mechanisms:
//! - registry `Run` keys (per-user, machine-wide, 32-bit view),
//! - the per-user and common Startup folders (`.lnk` / executables / scripts),
//! - packaged (MSIX/UWP) `windows.startupTask` declarations in `AppxManifest.xml`.
//!
//! Native Task Manager merges all of them and stores the enabled/disabled state in
//! `StartupApproved` (registry/folder entries) or `AppModel\SystemAppData`
//! (`State` DWORD for packaged tasks). This module follows the same storage so
//! toggles stay interoperable with Task Manager and Settings.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
    CoInitializeEx, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::{
    HKEY, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_VALUE_TYPE,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, OpenProcessToken, PROCESS_CREATION_FLAGS,
    PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, FOLDERID_CommonStartup, FOLDERID_Startup,
    IApplicationActivationManager, IShellLinkW, KNOWN_FOLDER_FLAG, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, Interface, PCWSTR, PWSTR};

const LOC_RUN_USER: &str = "当前用户 · Run";
const LOC_RUN_MACHINE: &str = "所有用户 · Run";
const LOC_RUN_MACHINE32: &str = "所有用户 · Run (32 位)";
const LOC_FOLDER_USER: &str = "当前用户 · 启动文件夹";
const LOC_FOLDER_COMMON: &str = "所有用户 · 启动文件夹";
const LOC_PACKAGED: &str = "应用商店 · 启动任务";
const LOC_RUN_ONCE_USER: &str = "当前用户 · RunOnce";
const LOC_RUN_ONCE_MACHINE: &str = "所有用户 · RunOnce";
const LOC_RUN_ONCE_MACHINE32: &str = "所有用户 · RunOnce (32 位)";

const APPROVED_RUN_USER: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APPROVED_RUN_MACHINE: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APPROVED_RUN_MACHINE32: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const APPROVED_FOLDER_USER: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
const APPROVED_FOLDER_COMMON: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
const PACKAGED_STATE_ROOT: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupHive {
    CurrentUser,
    LocalMachine,
}

impl StartupHive {
    fn hkey(self) -> HKEY {
        match self {
            Self::CurrentUser => windows::Win32::System::Registry::HKEY_CURRENT_USER,
            Self::LocalMachine => windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum StartupSource {
    /// `Run` registry value, toggled through `StartupApproved\Run*`.
    Registry {
        hive: StartupHive,
        approved_key: &'static str,
        value_name: String,
    },
    /// File in a Startup folder, toggled through `StartupApproved\StartupFolder`.
    Folder {
        hive: StartupHive,
        approved_key: &'static str,
        value_name: String,
        /// Original file in the Startup folder (`.lnk`, `.url`, executable or script).
        path: PathBuf,
    },
    /// Packaged app `windows.startupTask`, toggled through `SystemAppData\...\State`.
    Packaged {
        package_family_name: String,
        task_id: String,
        /// Application User Model ID (`<PackageFamilyName>!<ApplicationId>`) used
        /// with `IApplicationActivationManager` at logon.
        aumid: Option<String>,
        /// Manifest `uap10:Parameters` (for example `--hidden` for full-trust
        /// desktop startup tasks such as Microsoft Rewards). Must be forwarded
        /// during activation so the task starts in its declared background mode.
        arguments: Option<String>,
    },
}

/// One entry on Task Manager's "Startup apps" page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupApp {
    pub name: String,
    /// Command line or executable path used to start the entry when available.
    pub command: String,
    /// Human-readable source, e.g. `所有用户 · 启动文件夹` or `应用商店 · 启动任务`.
    pub location: &'static str,
    /// Publisher from the executable version resource or package identity.
    pub publisher: String,
    /// False when disabled via Task Manager / Settings / policy.
    pub enabled: bool,
    source: StartupSource,
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn utf16_z_to_string(units: &[u16]) -> String {
    let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

fn open_reg_key(root: HKEY, subkey: &str) -> Option<OwnedRegKey> {
    let subkey_w = wide_str(subkey);
    let mut handle = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), None, KEY_READ, &mut handle) };
    (rc == ERROR_SUCCESS).then_some(OwnedRegKey(handle))
}

fn enum_reg_string_values(key: &OwnedRegKey) -> Vec<(String, String)> {
    const INITIAL_NAME_CHARS: usize = 512;
    const MAX_NAME_CHARS: usize = 16_384;
    const INITIAL_DATA_BYTES: usize = 8_192;
    const MAX_DATA_BYTES: usize = 1_048_576;

    let mut out = Vec::new();
    let mut index = 0u32;
    'entries: loop {
        let mut name_cap = INITIAL_NAME_CHARS;
        let mut data_cap = INITIAL_DATA_BYTES;
        let (name_buf, name_len, value_type, data, data_size) = loop {
            let mut name_buf = vec![0u16; name_cap];
            let mut data = vec![0u8; data_cap];
            let mut name_len = name_cap as u32;
            let mut data_size = data_cap as u32;
            let mut value_type = 0u32;
            let rc = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    Some(PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut value_type),
                    Some(data.as_mut_ptr()),
                    Some(&mut data_size),
                )
            };
            if rc == ERROR_NO_MORE_ITEMS {
                break 'entries;
            }
            if rc == ERROR_MORE_DATA {
                let mut grew = false;
                if name_len as usize >= name_cap && name_cap < MAX_NAME_CHARS {
                    name_cap = name_cap.saturating_mul(2).min(MAX_NAME_CHARS);
                    grew = true;
                }
                if data_size as usize >= data_cap && data_cap < MAX_DATA_BYTES {
                    data_cap = data_cap.saturating_mul(2).min(MAX_DATA_BYTES);
                    grew = true;
                }
                if !grew {
                    // Oversized or malformed entry: skip it without aborting the scan.
                    index += 1;
                    continue 'entries;
                }
                continue;
            }
            if rc != ERROR_SUCCESS {
                index += 1;
                continue 'entries;
            }
            break (name_buf, name_len, value_type, data, data_size);
        };
        index += 1;

        if value_type != windows::Win32::System::Registry::REG_SZ.0
            && value_type != windows::Win32::System::Registry::REG_EXPAND_SZ.0
        {
            continue;
        }
        let name_chars = (name_len as usize).min(name_buf.len());
        let name = String::from_utf16_lossy(&name_buf[..name_chars]);
        let u16_len = (data_size as usize / 2).min(data.len() / 2);
        let mut command: Vec<u16> = data[..u16_len * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        while command.last() == Some(&0) {
            command.pop();
        }
        let command = String::from_utf16_lossy(&command);
        if !name.is_empty() && !command.is_empty() {
            out.push((name, command));
        }
    }
    out
}

fn read_reg_dword(key: &OwnedRegKey, name: &str) -> Option<u32> {
    let name_w = wide_str(name);
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let mut value_type = REG_VALUE_TYPE(0);
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
    };
    if rc == ERROR_SUCCESS && value_type == REG_DWORD && size == 4 {
        Some(value)
    } else {
        None
    }
}

/// `StartupApproved` stores a 12-byte REG_BINARY value: the first byte is even
/// (`0x02`, `0x06`) for enabled and odd (`0x03`, `0x07`) for disabled; the
/// remaining bytes carry the disable timestamp.
fn read_reg_binary(key: &OwnedRegKey, name: &str) -> Option<Vec<u8>> {
    let name_w = wide_str(name);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || value_type != REG_BINARY {
        return None;
    }
    let mut capacity = size as usize;
    for _ in 0..2 {
        if capacity == 0 {
            return Some(Vec::new());
        }
        let mut buf = vec![0u8; capacity];
        let mut actual = capacity as u32;
        let rc = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut value_type),
                Some(buf.as_mut_ptr()),
                Some(&mut actual),
            )
        };
        if rc == ERROR_SUCCESS {
            buf.truncate(actual as usize);
            return Some(buf);
        }
        if rc != ERROR_MORE_DATA {
            return None;
        }
        capacity = actual as usize;
    }
    None
}

fn startup_approved_disabled(approved_key: &OwnedRegKey, name: &str) -> bool {
    read_reg_binary(approved_key, name)
        .as_deref()
        .is_some_and(approved_bytes_disabled)
}

fn approved_bytes_disabled(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|first| (first & 1) == 1)
}

fn current_filetime() -> u64 {
    const UNIX_TO_FILETIME_SECS: u64 = 11_644_473_600;
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    elapsed
        .as_secs()
        .saturating_add(UNIX_TO_FILETIME_SECS)
        .saturating_mul(10_000_000)
        .saturating_add(u64::from(elapsed.subsec_nanos() / 100))
}

fn approved_bytes_for(enabled: bool) -> [u8; 12] {
    let mut data = [0u8; 12];
    if enabled {
        data[0] = 0x02;
    } else {
        data[0] = 0x03;
        data[4..12].copy_from_slice(&current_filetime().to_le_bytes());
    }
    data
}

/// Enumerates all startup entries visible in Task Manager: registry `Run`
/// keys (per-user, machine-wide, 32-bit view), per-user/common Startup folders,
/// and packaged `windows.startupTask` declarations. Read-only.
pub fn list_startup_apps() -> Vec<StartupApp> {
    let co = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut apps = Vec::new();
    collect_registry_run_apps(&mut apps);
    collect_startup_folder_apps(&mut apps);
    collect_packaged_startup_apps(&mut apps);
    if co.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
    sort_startup_apps(&mut apps);
    apps
}

fn sort_startup_apps(apps: &mut [StartupApp]) {
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.location.cmp(b.location))
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn collect_registry_run_apps(apps: &mut Vec<StartupApp>) {
    let sources = [
        (
            StartupHive::CurrentUser,
            r"Software\Microsoft\Windows\CurrentVersion\Run",
            APPROVED_RUN_USER,
            LOC_RUN_USER,
        ),
        (
            StartupHive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            APPROVED_RUN_MACHINE,
            LOC_RUN_MACHINE,
        ),
        (
            StartupHive::LocalMachine,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            APPROVED_RUN_MACHINE32,
            LOC_RUN_MACHINE32,
        ),
    ];

    for (hive, run_key, approved_key, location) in sources {
        let Some(run_key_handle) = open_reg_key(hive.hkey(), run_key) else {
            continue;
        };
        let approval_key = open_reg_key(hive.hkey(), approved_key);
        for (name, raw_command) in enum_reg_string_values(&run_key_handle) {
            let command = expand_env_vars(&raw_command);
            let enabled = approval_key
                .as_ref()
                .is_none_or(|key| !startup_approved_disabled(key, &name));
            let publisher = command_publisher(&command).unwrap_or_default();
            apps.push(StartupApp {
                name: name.clone(),
                command,
                location,
                publisher,
                enabled,
                source: StartupSource::Registry {
                    hive,
                    approved_key,
                    value_name: name,
                },
            });
        }
    }
}

fn collect_startup_folder_apps(apps: &mut Vec<StartupApp>) {
    let folders = [
        (
            known_folder_path(&FOLDERID_Startup).or_else(|| {
                std::env::var_os("APPDATA").map(|p| {
                    PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs\Startup")
                })
            }),
            StartupHive::CurrentUser,
            APPROVED_FOLDER_USER,
            LOC_FOLDER_USER,
        ),
        (
            known_folder_path(&FOLDERID_CommonStartup).or_else(|| {
                std::env::var_os("ProgramData").map(|p| {
                    PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs\Startup")
                })
            }),
            StartupHive::LocalMachine,
            APPROVED_FOLDER_COMMON,
            LOC_FOLDER_COMMON,
        ),
    ];

    for (folder, hive, approved_key, location) in folders {
        let Some(folder) = folder else {
            continue;
        };
        let Ok(read_dir) = fs::read_dir(&folder) else {
            continue;
        };
        let approval_key = open_reg_key(hive.hkey(), approved_key);
        let mut entries: Vec<_> = read_dir.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let Some(file_name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if file_name.eq_ignore_ascii_case("desktop.ini")
                || file_name.starts_with('.')
                || path.is_dir()
            {
                continue;
            }

            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name)
                .to_string();
            let (command, exe_hint) = if ext == "lnk" {
                match resolve_shortcut(&path) {
                    Some((target, args)) if !target.is_empty() => {
                        let command = if args.trim().is_empty() {
                            format!("\"{target}\"")
                        } else {
                            format!("\"{target}\" {}", args.trim())
                        };
                        (command, Some(target))
                    }
                    _ => (format!("\"{}\"", path.display()), None),
                }
            } else if ext == "url" {
                match read_url_shortcut(&path) {
                    Some(url) => (url, None),
                    None => (format!("\"{}\"", path.display()), None),
                }
            } else {
                let quoted = format!("\"{}\"", path.display());
                let exe_hint =
                    matches!(ext.as_str(), "exe" | "bat" | "cmd" | "com" | "pif" | "scr")
                        .then(|| path.to_string_lossy().to_string());
                (quoted, exe_hint)
            };

            let publisher = exe_hint
                .as_deref()
                .and_then(publisher_for_executable)
                .unwrap_or_default();
            let enabled = approval_key
                .as_ref()
                .is_none_or(|key| !startup_approved_disabled(key, &file_name));
            apps.push(StartupApp {
                name: stem,
                command,
                location,
                publisher,
                enabled,
                source: StartupSource::Folder {
                    hive,
                    approved_key,
                    value_name: file_name,
                    path: path.clone(),
                },
            });
        }
    }
}

fn resolve_shortcut(path: &Path) -> Option<(String, String)> {
    // CLSID_ShellLink = {00021401-0000-0000-C000-000000000046}
    const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&CLSID_SHELL_LINK, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = Interface::cast(&link).ok()?;
        let wide = wide_str(&path.to_string_lossy());
        persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        let mut target_buf = vec![0u16; 4096];
        link.GetPath(&mut target_buf, std::ptr::null_mut(), 0)
            .ok()?;
        let target = utf16_z_to_string(&target_buf);
        let mut args_buf = vec![0u16; 4096];
        let args = if link.GetArguments(&mut args_buf).is_ok() {
            utf16_z_to_string(&args_buf)
        } else {
            String::new()
        };
        Some((target, args))
    }
}

fn decode_text_file(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

fn parse_url_text(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim().eq_ignore_ascii_case("URL") && !value.trim().is_empty() {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

fn read_url_shortcut(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    parse_url_text(&decode_text_file(&bytes))
}

fn known_folder_path(rfid: &GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(rfid, KNOWN_FOLDER_FLAG(0), None).ok()?;
        if raw.0.is_null() {
            return None;
        }
        let text = raw.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
        (!text.is_empty()).then_some(PathBuf::from(text))
    }
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty()
                && let Ok(value) = std::env::var(name)
            {
                out.push_str(&value);
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('%');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn command_executable(command: &str) -> Option<String> {
    let expanded = expand_env_vars(command.trim());
    if expanded.is_empty() {
        return None;
    }
    if let Some(inner) = expanded.strip_prefix('"')
        && let Some(end) = inner.find('"')
    {
        let path = inner[..end].trim();
        if !path.is_empty() {
            return Some(path.to_string());
        }
    }
    let lowered = expanded.to_ascii_lowercase();
    if let Some(index) = lowered.find(".exe") {
        let candidate = expanded[..index + 4].trim();
        if Path::new(candidate).exists() {
            return Some(candidate.to_string());
        }
    }
    expanded
        .split_whitespace()
        .next()
        .map(|s| s.trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
}

fn publisher_for_executable(path: &str) -> Option<String> {
    let expanded = expand_env_vars(path.trim().trim_matches('"'));
    if expanded.is_empty() {
        return None;
    }
    crate::file_company_name(&expanded).filter(|s| !s.trim().is_empty())
}

fn command_publisher(command: &str) -> Option<String> {
    command_executable(command).and_then(|path| publisher_for_executable(&path))
}

struct ManifestStartupTask {
    task_id: String,
    app_id: Option<String>,
    default_enabled: bool,
    display_name: Option<String>,
    app_executable: Option<String>,
    extension_executable: Option<String>,
    parameters: Option<String>,
}

fn collect_packaged_startup_apps(apps: &mut Vec<StartupApp>) {
    use windows::Management::Deployment::PackageManager;
    use windows::core::HSTRING;

    let Some(sid) = current_user_sid() else {
        return;
    };
    let Ok(manager) = PackageManager::new() else {
        return;
    };
    let Ok(packages) = manager.FindPackagesByUserSecurityId(&HSTRING::from(sid)) else {
        return;
    };

    let mut seen: HashSet<(String, String)> = HashSet::new();
    for package in packages {
        if package.IsFramework().unwrap_or(false) || package.IsResourcePackage().unwrap_or(false) {
            continue;
        }
        let Ok(location) = package.InstalledLocation() else {
            continue;
        };
        let Ok(location_path) = location.Path() else {
            continue;
        };
        let install_dir = PathBuf::from(location_path.to_string_lossy());
        let manifest_path = install_dir.join("AppxManifest.xml");
        let Ok(manifest) = fs::read_to_string(&manifest_path) else {
            continue;
        };
        if !manifest.to_ascii_lowercase().contains("startuptask") {
            continue;
        }
        let tasks = parse_manifest_startup_tasks(&manifest);
        if tasks.is_empty() {
            continue;
        }
        let Ok(package_id) = package.Id() else {
            continue;
        };
        let package_family_name = package_id
            .FamilyName()
            .map(|h| h.to_string_lossy())
            .unwrap_or_default();
        if package_family_name.is_empty() {
            continue;
        }
        let package_display = package
            .DisplayName()
            .map(|h| h.to_string_lossy())
            .unwrap_or_default()
            .trim()
            .to_string();
        let publisher = package
            .PublisherDisplayName()
            .map(|h| h.to_string_lossy())
            .unwrap_or_default()
            .trim()
            .to_string();

        for task in tasks {
            if task.task_id.is_empty()
                || !seen.insert((package_family_name.clone(), task.task_id.clone()))
            {
                continue;
            }
            let exe = task
                .extension_executable
                .or(task.app_executable)
                .unwrap_or_default();
            let startup_arguments = task
                .parameters
                .as_deref()
                .map(str::trim)
                .filter(|params| !params.is_empty())
                .map(str::to_string);
            let command = if exe.is_empty() {
                // The manifest did not declare an entry point executable; keep a
                // stable, non-empty launch reference for display and diagnostics.
                format!("shell:AppsFolder\\{package_family_name}")
            } else {
                let full = install_dir.join(exe.replace('/', "\\"));
                let mut command = format!("\"{}\"", full.display());
                if let Some(params) = startup_arguments.as_deref() {
                    command.push(' ');
                    command.push_str(params);
                }
                command
            };
            let name = task
                .display_name
                .filter(|s| {
                    let trimmed = s.trim();
                    !trimmed.is_empty() && !trimmed.to_ascii_lowercase().starts_with("ms-resource")
                })
                .unwrap_or_else(|| {
                    if package_display.is_empty() {
                        task.task_id.clone()
                    } else {
                        package_display.clone()
                    }
                });
            let enabled =
                packaged_task_enabled(&package_family_name, &task.task_id, task.default_enabled);
            let aumid = task
                .app_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| format!("{package_family_name}!{id}"));
            apps.push(StartupApp {
                name,
                command,
                location: LOC_PACKAGED,
                publisher: publisher.clone(),
                enabled,
                source: StartupSource::Packaged {
                    package_family_name: package_family_name.clone(),
                    task_id: task.task_id,
                    aumid,
                    arguments: startup_arguments,
                },
            });
        }
    }
}

fn strip_xml_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn parse_xml_attrs(input: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if key_start == i {
            i += 1;
            continue;
        }
        let key = &input[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            continue;
        }
        i += 1;
        let value_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let value = &input[value_start..i];
        if i < bytes.len() {
            i += 1;
        }
        out.push((key.to_string(), xml_unescape(value)));
    }
    out
}

fn attr_value<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| {
            key.eq_ignore_ascii_case(name)
                || key
                    .rsplit(':')
                    .next()
                    .is_some_and(|local| local.eq_ignore_ascii_case(name))
        })
        .map(|(_, value)| value.as_str())
}

fn parse_manifest_startup_tasks(manifest: &str) -> Vec<ManifestStartupTask> {
    let xml = strip_xml_comments(manifest);
    let bytes = xml.as_bytes();
    let mut tasks = Vec::new();
    let mut current_app_id: Option<String> = None;
    let mut current_app_executable: Option<String> = None;
    let mut current_ext: Option<(Option<String>, Option<String>)> = None;
    let mut i = 0usize;
    while let Some(relative) = xml[i..].find('<') {
        let start = i + relative;
        if xml[start..].starts_with("<!--") {
            break;
        }
        if xml[start..].starts_with("<![CDATA[") {
            if let Some(end) = xml[start..].find("]]>") {
                i = start + end + 3;
                continue;
            }
            break;
        }
        let mut j = start + 1;
        let mut quote: Option<u8> = None;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                break;
            }
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let raw = &xml[start + 1..j];
        let closing = raw.starts_with('/');
        let trimmed = raw.trim_start_matches('/');
        let self_closing = trimmed.trim_end().ends_with('/');
        let body = trimmed.trim_end().trim_end_matches('/');
        let mut parts = body.splitn(2, char::is_whitespace);
        let qualified = parts.next().unwrap_or_default();
        let local = qualified.rsplit(':').next().unwrap_or(qualified);
        let attrs = parse_xml_attrs(parts.next().unwrap_or_default());
        match (local, closing) {
            ("Application", false) if !self_closing => {
                current_app_id = attr_value(&attrs, "Id").map(|s| s.to_string());
                current_app_executable = attr_value(&attrs, "Executable").map(|s| s.to_string());
                current_ext = None;
            }
            ("Application", true) => {
                current_app_id = None;
                current_app_executable = None;
                current_ext = None;
            }
            ("Extension", false) if self_closing => {
                current_ext = None;
            }
            ("Extension", false) => {
                let is_startup = attr_value(&attrs, "Category")
                    .is_some_and(|c| c.eq_ignore_ascii_case("windows.startupTask"));
                current_ext = is_startup.then(|| {
                    (
                        attr_value(&attrs, "Executable").map(|s| s.to_string()),
                        attr_value(&attrs, "Parameters").map(|s| s.to_string()),
                    )
                });
            }
            ("Extension", true) => {
                current_ext = None;
            }
            ("StartupTask", false) => {
                let Some(task_id) = attr_value(&attrs, "TaskId").filter(|s| !s.is_empty()) else {
                    i = j + 1;
                    continue;
                };
                let default_enabled = attr_value(&attrs, "Enabled")
                    .map(|v| v.eq_ignore_ascii_case("true"))
                    .unwrap_or(true);
                let display_name = attr_value(&attrs, "DisplayName").map(|s| s.to_string());
                let (extension_executable, parameters) =
                    current_ext.clone().unwrap_or((None, None));
                tasks.push(ManifestStartupTask {
                    task_id: task_id.to_string(),
                    app_id: current_app_id.clone(),
                    default_enabled,
                    display_name,
                    app_executable: current_app_executable.clone(),
                    extension_executable,
                    parameters,
                });
            }
            _ => {}
        }
        i = j + 1;
    }
    tasks
}

/// Resolves the signed-in user's account picture from the same per-SID store
/// Windows Settings / Start use (`%PUBLIC%\AccountPictures\<SID>`). Multiple
/// cached sizes are named `{GUID}-Image<N>.jpg`; the closest size to
/// `preferred_size` wins, with an exact match preferred. Returns `None` when
/// the account has no custom picture (native Start then shows the default
/// silhouette).
pub fn current_account_picture(preferred_size: u32) -> Option<PathBuf> {
    let sid = current_user_sid()?;
    let public = std::env::var_os("PUBLIC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"));
    select_account_picture(&public.join("AccountPictures").join(sid), preferred_size)
}

fn select_account_picture(dir: &Path, preferred_size: u32) -> Option<PathBuf> {
    let mut best: Option<(u32, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let is_image = path.extension().is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("png")
        });
        if !is_image {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let Some((_, digits)) = stem.rsplit_once("-Image") else {
            continue;
        };
        let Ok(size) = digits.parse::<u32>() else {
            continue;
        };
        let distance = size.abs_diff(preferred_size);
        if best
            .as_ref()
            .is_none_or(|(best_distance, _)| distance < *best_distance)
        {
            best = Some((distance, path));
        }
    }
    best.map(|(_, path)| path)
}

fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return None;
        }
        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        if needed == 0 {
            let _ = CloseHandle(token);
            return None;
        }
        // TOKEN_USER contains pointers; use pointer-sized units for alignment.
        let word_count = (needed as usize).div_ceil(std::mem::size_of::<usize>());
        let mut buffer = vec![0usize; word_count];
        if GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
        .is_err()
        {
            let _ = CloseHandle(token);
            return None;
        }
        let token_user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut sid_ptr = PWSTR::null();
        let result = if ConvertSidToStringSidW(PSID(token_user.User.Sid.0), &mut sid_ptr).is_ok()
            && !sid_ptr.is_null()
        {
            let text = sid_ptr.to_string().ok();
            LocalFree(Some(HLOCAL(sid_ptr.0 as *mut core::ffi::c_void)));
            text
        } else {
            None
        };
        let _ = CloseHandle(token);
        result
    }
}

fn packaged_task_key(package_family_name: &str, task_id: &str) -> String {
    format!(r"{PACKAGED_STATE_ROOT}\{package_family_name}\{task_id}")
}

fn packaged_state_enabled(state: u32) -> Option<bool> {
    // Windows.ApplicationModel.StartupTaskState:
    // 0 Disabled, 1 DisabledByUser, 2 Enabled, 3 DisabledByPolicy, 4 EnabledByPolicy
    match state {
        2 | 4 => Some(true),
        0 | 1 | 3 => Some(false),
        _ => None,
    }
}

fn packaged_task_enabled(package_family_name: &str, task_id: &str, default_enabled: bool) -> bool {
    let key_path = packaged_task_key(package_family_name, task_id);
    let Some(key) = open_reg_key(StartupHive::CurrentUser.hkey(), &key_path) else {
        return default_enabled;
    };
    read_reg_dword(&key, "State")
        .and_then(packaged_state_enabled)
        .unwrap_or(default_enabled)
}

fn set_packaged_task_enabled(
    package_family_name: &str,
    task_id: &str,
    enabled: bool,
) -> Result<(), u32> {
    let key_path = packaged_task_key(package_family_name, task_id);
    let key_path_w = wide_str(&key_path);
    let mut handle = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            StartupHive::CurrentUser.hkey(),
            PCWSTR(key_path_w.as_ptr()),
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_SET_VALUE,
            None,
            &mut handle,
            None,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(rc.0);
    }
    let key = OwnedRegKey(handle);
    let current = read_reg_dword(&key, "State");
    // Policy-controlled tasks cannot be changed from Task Manager.
    if matches!(current, Some(3) | Some(4)) {
        return Err(5);
    }
    let new_state: u32 = if enabled { 2 } else { 1 };
    let value_name_w = wide_str("State");
    let data = new_state.to_le_bytes();
    let rc = unsafe {
        RegSetValueExW(
            key.0,
            PCWSTR(value_name_w.as_ptr()),
            Some(0),
            REG_DWORD,
            Some(&data),
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(rc.0)
    }
}

/// Enables or disables any startup entry using the same persistent state as
/// Task Manager: `StartupApproved` binary values for registry/folder entries
/// and `SystemAppData\...\State` DWORD for packaged startup tasks.
/// Machine-wide entries require an elevated process; policy-controlled tasks
/// cannot be changed.
pub fn set_startup_enabled(app: &StartupApp, enabled: bool) -> Result<(), u32> {
    match &app.source {
        StartupSource::Registry {
            hive,
            approved_key,
            value_name,
        }
        | StartupSource::Folder {
            hive,
            approved_key,
            value_name,
            path: _,
        } => {
            let subkey = wide_str(approved_key);
            let mut handle = HKEY::default();
            let rc = unsafe {
                RegCreateKeyExW(
                    hive.hkey(),
                    PCWSTR(subkey.as_ptr()),
                    Some(0),
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut handle,
                    None,
                )
            };
            if rc != ERROR_SUCCESS {
                return Err(rc.0);
            }
            let key = OwnedRegKey(handle);
            let data = approved_bytes_for(enabled);
            let value_name_w = wide_str(value_name);
            let rc = unsafe {
                RegSetValueExW(
                    key.0,
                    PCWSTR(value_name_w.as_ptr()),
                    Some(0),
                    REG_BINARY,
                    Some(&data),
                )
            };
            if rc == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(rc.0)
            }
        }
        StartupSource::Packaged {
            package_family_name,
            task_id,
            ..
        } => set_packaged_task_enabled(package_family_name, task_id, enabled),
    }
}

/// One attempted login startup entry (diagnostics + host log).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupLaunchRecord {
    pub name: String,
    pub location: &'static str,
    /// True when the entry was handed to Windows successfully.
    pub ok: bool,
    /// Raw Win32/HRESULT error when `ok` is false and the entry was not merely disabled.
    pub error: Option<u32>,
    /// Entry was disabled in Task Manager/Settings and therefore skipped.
    pub skipped_disabled: bool,
    /// True for one-shot `RunOnce` entries removed by Windows after launch.
    pub run_once: bool,
}

struct RunOnceEntry {
    hive: StartupHive,
    run_key: &'static str,
    value_name: String,
    command: String,
    location: &'static str,
}

fn startup_filter_matches(name: &str, filter: Option<&str>) -> bool {
    let Some(filter) = filter.map(str::trim).filter(|value| !value.is_empty()) else {
        return true;
    };
    name.to_ascii_lowercase()
        .contains(&filter.to_ascii_lowercase())
}

fn split_command_line(command: &str) -> (String, String) {
    let trimmed = command.trim();
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        let exe = rest[..end].to_string();
        let args = rest[end + 1..].trim().to_string();
        return (exe, args);
    }
    let lowered = trimmed.to_ascii_lowercase();
    if let Some(index) = lowered.find(".exe") {
        let end = index + 4;
        let exe = trimmed[..end].trim().trim_matches('"').to_string();
        let args = trimmed[end..].trim().to_string();
        return (exe, args);
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let exe = parts
        .next()
        .unwrap_or_default()
        .trim_matches('"')
        .to_string();
    let args = parts.next().unwrap_or_default().trim().to_string();
    (exe, args)
}

/// `CreateProcessW` with Explorer-style fallback to `ShellExecuteExW` for a
/// Run/RunOnce command line. Returns the raw Win32/HRESULT error on failure.
pub fn launch_startup_command(command: &str) -> Result<(), u32> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(87);
    }
    let mut cmdline = wide_str(trimmed);
    let startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    let mut startup = startup;
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut process_info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let created = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(0),
            None,
            PCWSTR::null(),
            &startup,
            &mut process_info,
        )
    };
    if created.is_ok() {
        unsafe {
            let _ = CloseHandle(process_info.hThread);
            let _ = CloseHandle(process_info.hProcess);
        }
        return Ok(());
    }
    let (exe, args) = split_command_line(trimmed);
    if exe.is_empty() {
        return Err(87);
    }
    let verb = wide_str("open");
    let file = wide_str(&exe);
    let params = wide_str(&args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if args.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(params.as_ptr())
        },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => {
            if !info.hProcess.is_invalid() {
                unsafe {
                    let _ = CloseHandle(info.hProcess);
                }
            }
            Ok(())
        }
        Err(err) => Err(err.code().0 as u32),
    }
}

/// Activates a packaged startup task through `IApplicationActivationManager`
/// using its AUMID (`<PackageFamilyName>!<ApplicationId>`), forwarding the
/// manifest startup parameters (e.g. `--hidden` for full-trust desktop tasks).
fn activate_packaged_startup(aumid: &str, arguments: Option<&str>) -> Result<(), u32> {
    if aumid.trim().is_empty() {
        return Err(87);
    }
    unsafe {
        let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> Result<(), u32> {
            let manager: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)
                    .map_err(|err| err.code().0 as u32)?;
            let aumid_w = wide_str(aumid);
            let arguments = arguments.map(str::trim).filter(|args| !args.is_empty());
            let arguments_w = arguments.map(wide_str);
            let arguments_ptr = arguments_w
                .as_ref()
                .map_or(PCWSTR::null(), |args| PCWSTR(args.as_ptr()));
            manager
                .ActivateApplication(PCWSTR(aumid_w.as_ptr()), arguments_ptr, AO_NONE)
                .map(|_| ())
                .map_err(|err| err.code().0 as u32)
        })();
        if co.is_ok() {
            CoUninitialize();
        }
        result
    }
}

/// Launches one enabled startup entry the way Explorer does at logon:
/// registry `Run` commands via `CreateProcessW`, Startup-folder shortcuts/files
/// via the shell, and packaged `windows.startupTask` entries via
/// `IApplicationActivationManager` (falling back to the manifest command when
/// activation is unavailable).
pub fn launch_startup_app(app: &StartupApp) -> Result<(), u32> {
    match &app.source {
        StartupSource::Registry { .. } => launch_startup_command(&app.command),
        StartupSource::Folder { path, .. } => crate::open_shell_target(&path.to_string_lossy()),
        StartupSource::Packaged {
            aumid, arguments, ..
        } => {
            if let Some(aumid) = aumid
                && activate_packaged_startup(aumid, arguments.as_deref()).is_ok()
            {
                return Ok(());
            }
            if app.command.to_ascii_lowercase().starts_with("shell:") {
                crate::open_shell_target(&app.command)
            } else {
                launch_startup_command(&app.command)
            }
        }
    }
}

fn open_reg_key_for_write(root: HKEY, subkey: &str) -> Option<OwnedRegKey> {
    let subkey_w = wide_str(subkey);
    let mut handle = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut handle,
        )
    };
    (rc == ERROR_SUCCESS).then_some(OwnedRegKey(handle))
}

fn delete_reg_value(root: HKEY, subkey: &str, name: &str) {
    if let Some(key) = open_reg_key_for_write(root, subkey) {
        let name_w = wide_str(name);
        let _ = unsafe { RegDeleteValueW(key.0, PCWSTR(name_w.as_ptr())) };
    }
}

fn collect_run_once_entries(
    filter: Option<&str>,
    records: &mut Vec<StartupLaunchRecord>,
) -> Vec<RunOnceEntry> {
    let sources = [
        (
            StartupHive::CurrentUser,
            r"Software\Microsoft\Windows\CurrentVersion\RunOnce",
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\RunOnce",
            LOC_RUN_ONCE_USER,
        ),
        (
            StartupHive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce",
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\RunOnce",
            LOC_RUN_ONCE_MACHINE,
        ),
        (
            StartupHive::LocalMachine,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce",
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\RunOnce32",
            LOC_RUN_ONCE_MACHINE32,
        ),
    ];
    let mut out = Vec::new();
    for (hive, run_key, approved_key, location) in sources {
        let Some(run_key_handle) = open_reg_key(hive.hkey(), run_key) else {
            continue;
        };
        let approval_key = open_reg_key(hive.hkey(), approved_key);
        for (name, raw_command) in enum_reg_string_values(&run_key_handle) {
            // RunOnce entries are pending one-shot commands (e.g. an installer
            // reboot finish step), executed and removed once at logon.
            if !startup_filter_matches(&name, filter) {
                continue;
            }
            let enabled = approval_key
                .as_ref()
                .is_none_or(|key| !startup_approved_disabled(key, &name));
            if !enabled {
                records.push(StartupLaunchRecord {
                    name: name.clone(),
                    location,
                    ok: false,
                    error: None,
                    skipped_disabled: true,
                    run_once: true,
                });
                continue;
            }
            out.push(RunOnceEntry {
                hive,
                run_key,
                value_name: name,
                command: expand_env_vars(&raw_command),
                location,
            });
        }
    }
    out
}

/// Launches the same login startup entries Explorer would run when it owns the
/// desktop: enabled registry Run keys, Startup-folder items, packaged startup
/// tasks (honoring `StartupApproved`) and pending `RunOnce` entries.
///
/// `filter` restricts the run to entries whose name contains the substring
/// (case-insensitive); pass `None` for the normal logon launch. Disabled
/// entries are returned as `skipped_disabled` records so diagnostics can show
/// they were intentionally not launched.
pub fn launch_login_startup_apps(filter: Option<&str>) -> Vec<StartupLaunchRecord> {
    // Registry Run keys and Startup-folder shortcuts are cheap to enumerate;
    // packaged `windows.startupTask` discovery can take seconds on a cold
    // login. Launch the fast entries first so slow package enumeration never
    // blocks normal startup apps (Tailscale, Edge, tray apps, ...).
    let co = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let mut records = Vec::new();
    let run_once = collect_run_once_entries(filter, &mut records);

    let mut registry_apps = Vec::new();
    collect_registry_run_apps(&mut registry_apps);
    sort_startup_apps(&mut registry_apps);
    launch_startup_batch(&registry_apps, filter, &mut records);

    let mut folder_apps = Vec::new();
    collect_startup_folder_apps(&mut folder_apps);
    sort_startup_apps(&mut folder_apps);
    launch_startup_batch(&folder_apps, filter, &mut records);

    let mut packaged_apps = Vec::new();
    collect_packaged_startup_apps(&mut packaged_apps);
    sort_startup_apps(&mut packaged_apps);
    launch_startup_batch(&packaged_apps, filter, &mut records);

    if co.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }

    for entry in run_once {
        let result = launch_startup_command(&entry.command);
        if result.is_ok() {
            delete_reg_value(entry.hive.hkey(), entry.run_key, &entry.value_name);
        }
        records.push(StartupLaunchRecord {
            name: entry.value_name.clone(),
            location: entry.location,
            ok: result.is_ok(),
            error: result.err(),
            skipped_disabled: false,
            run_once: true,
        });
    }
    records
}

fn launch_startup_batch(
    apps: &[StartupApp],
    filter: Option<&str>,
    records: &mut Vec<StartupLaunchRecord>,
) {
    for app in apps {
        if !startup_filter_matches(&app.name, filter) {
            continue;
        }
        if !app.enabled {
            records.push(StartupLaunchRecord {
                name: app.name.clone(),
                location: app.location,
                ok: false,
                error: None,
                skipped_disabled: true,
                run_once: false,
            });
            continue;
        }
        let result = launch_startup_app(app);
        records.push(StartupLaunchRecord {
            name: app.name.clone(),
            location: app.location,
            ok: result.is_ok(),
            error: result.err(),
            skipped_disabled: false,
            run_once: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_approved_parity_matches_windows_flag_layout() {
        assert!(!approved_bytes_disabled(&[]));
        assert!(!approved_bytes_disabled(&[0x00]));
        assert!(!approved_bytes_disabled(&[0x02, 0, 0, 0]));
        assert!(!approved_bytes_disabled(&[0x06, 0, 0, 0]));
        assert!(approved_bytes_disabled(&[0x03, 0, 0, 0]));
        assert!(approved_bytes_disabled(&[0x07, 0, 0, 0]));
    }

    #[test]
    fn account_picture_selects_closest_cached_size() {
        let root =
            std::env::temp_dir().join(format!("winsysinfo-account-picture-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (name, bytes) in [
            ("{GUID}-Image32.jpg", b"32".as_slice()),
            ("{GUID}-Image48.jpg", b"48".as_slice()),
            ("{GUID}-Image192.jpg", b"192".as_slice()),
            ("{GUID}-Image1080.jpg", b"1080".as_slice()),
            ("desktop.ini", b"ini".as_slice()),
        ] {
            fs::write(root.join(name), bytes).unwrap();
        }
        assert_eq!(
            select_account_picture(&root, 48)
                .unwrap()
                .file_name()
                .unwrap(),
            "{GUID}-Image48.jpg"
        );
        assert_eq!(
            select_account_picture(&root, 64)
                .unwrap()
                .file_name()
                .unwrap(),
            "{GUID}-Image48.jpg"
        );
        assert_eq!(
            select_account_picture(&root, 300)
                .unwrap()
                .file_name()
                .unwrap(),
            "{GUID}-Image192.jpg"
        );
        assert!(select_account_picture(&root.join("missing"), 48).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_terminal_manifest_startup_task() {
        let manifest = r#"
<Package>
  <Applications>
    <Application Id="App" Executable="WindowsTerminal.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="ms-resource:AppName" />
      <Extensions>
        <uap5:Extension Category="windows.startupTask">
          <uap5:StartupTask TaskId="StartTerminalOnLoginTask" Enabled="false" DisplayName="ms-resource:AppName" />
        </uap5:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>"#;
        let tasks = parse_manifest_startup_tasks(manifest);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].task_id, "StartTerminalOnLoginTask");
        assert!(!tasks[0].default_enabled);
        assert_eq!(
            tasks[0].app_executable.as_deref(),
            Some("WindowsTerminal.exe")
        );
        assert_eq!(
            tasks[0].display_name.as_deref(),
            Some("ms-resource:AppName")
        );
    }

    #[test]
    fn parses_rewards_extension_executable_and_parameters() {
        let manifest = r#"
<Package>
  <Applications>
    <Application Id="App" Executable="fallback.exe" EntryPoint="Windows.FullTrustApplication">
      <Extensions>
        <!-- Windows owns registration and startupTask declarations here. -->
        <desktop:Extension Category="windows.startupTask" Executable="microsoft-rewards-desktop.exe" EntryPoint="Windows.FullTrustApplication" uap10:Parameters="--hidden">
          <desktop:StartupTask TaskId="MicrosoftRewardsStartup" Enabled="true" DisplayName="Microsoft Rewards" />
        </desktop:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>"#;
        let tasks = parse_manifest_startup_tasks(manifest);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].task_id, "MicrosoftRewardsStartup");
        assert!(tasks[0].default_enabled);
        assert_eq!(
            tasks[0].extension_executable.as_deref(),
            Some("microsoft-rewards-desktop.exe")
        );
        assert_eq!(tasks[0].parameters.as_deref(), Some("--hidden"));
        assert_eq!(tasks[0].display_name.as_deref(), Some("Microsoft Rewards"));
    }

    #[test]
    fn approved_value_roundtrip_keeps_parity_and_timestamp() {
        let enabled = approved_bytes_for(true);
        assert_eq!(enabled[0], 0x02);
        assert!(enabled[1..].iter().all(|&byte| byte == 0));
        assert!(!approved_bytes_disabled(&enabled));

        let disabled = approved_bytes_for(false);
        assert_eq!(disabled[0], 0x03);
        assert!(approved_bytes_disabled(&disabled));
        let stamp = u64::from_le_bytes(disabled[4..12].try_into().unwrap());
        assert_ne!(stamp, 0);
    }

    #[test]
    fn decodes_utf8_and_utf16_url_shortcuts() {
        assert_eq!(
            parse_url_text("[InternetShortcut]\nURL=https://example.com\n"),
            Some("https://example.com".into())
        );
        let utf16: Vec<u8> = [0xFEu8, 0xFF]
            .into_iter()
            .chain(
                "[InternetShortcut]\nURL=https://例子.example\n"
                    .encode_utf16()
                    .flat_map(|u| u.to_be_bytes()),
            )
            .collect();
        assert!(decode_text_file(&utf16).contains("URL=https://例子.example"));
        let utf16_le: Vec<u8> = [0xFFu8, 0xFE]
            .into_iter()
            .chain(
                "[InternetShortcut]\nURL=https://example.org\n"
                    .encode_utf16()
                    .flat_map(|u| u.to_le_bytes()),
            )
            .collect();
        assert_eq!(
            parse_url_text(&decode_text_file(&utf16_le)).as_deref(),
            Some("https://example.org")
        );
    }

    #[test]
    fn self_closing_extension_resets_scope() {
        let manifest = r#"
<Package><Applications><Application Executable="a.exe">
  <Extensions>
    <uap5:Extension Category="windows.startupTask" Executable="first.exe"><uap5:StartupTask TaskId="T1" /></uap5:Extension>
    <uap5:Extension Category="other" />
    <uap5:StartupTask TaskId="T2" />
  </Extensions>
</Application></Applications></Package>"#;
        let tasks = parse_manifest_startup_tasks(manifest);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].extension_executable.as_deref(), Some("first.exe"));
        assert_eq!(tasks[1].extension_executable, None);
    }

    #[test]
    fn packaged_state_mapping_matches_startup_task_state() {
        // Verified against this machine: Rewards State=2 (enabled),
        // CrossDevice State=1 (disabled by user), Terminal State=0 (disabled).
        assert_eq!(packaged_state_enabled(2), Some(true));
        assert_eq!(packaged_state_enabled(4), Some(true));
        assert_eq!(packaged_state_enabled(0), Some(false));
        assert_eq!(packaged_state_enabled(1), Some(false));
        assert_eq!(packaged_state_enabled(3), Some(false));
        assert_eq!(packaged_state_enabled(99), None);
    }

    #[test]
    fn startup_launch_filter_matches_case_insensitive_substring() {
        assert!(startup_filter_matches("Microsoft Rewards", None));
        assert!(startup_filter_matches("Microsoft Rewards", Some("")));
        assert!(startup_filter_matches("Microsoft Rewards", Some("rewards")));
        assert!(startup_filter_matches("Sysdiag", Some("SYS")));
        assert!(!startup_filter_matches("Tailscale", Some("terminal")));
    }

    #[test]
    fn split_command_line_handles_quotes_and_argument_tails() {
        assert_eq!(
            split_command_line(r#""C:\Program Files\App\app.exe" --minimized --label "a b""#),
            (
                r"C:\Program Files\App\app.exe".to_string(),
                r#"--minimized --label "a b""#.to_string()
            )
        );
        assert_eq!(
            split_command_line(r"C:\Tools\x.exe /start"),
            (r"C:\Tools\x.exe".to_string(), "/start".to_string())
        );
        assert_eq!(
            split_command_line("rundll32.exe shell32.dll,Control_RunDLL"),
            (
                "rundll32.exe".to_string(),
                "shell32.dll,Control_RunDLL".to_string()
            )
        );
    }

    #[test]
    fn parses_application_id_for_packaged_startup_aumid() {
        let manifest = r#"
<Package>
  <Applications>
    <Application Id="App" Executable="fallback.exe">
      <Extensions>
        <desktop:Extension Category="windows.startupTask" Executable="svc.exe">
          <desktop:StartupTask TaskId="StartupTask" Enabled="true" DisplayName="Svc" />
        </desktop:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>"#;
        let tasks = parse_manifest_startup_tasks(manifest);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].app_id.as_deref(), Some("App"));
        assert_eq!(
            format!("Publisher.Pkg_1!{}", tasks[0].app_id.as_deref().unwrap()),
            "Publisher.Pkg_1!App"
        );
    }
}
