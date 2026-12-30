//! Supporting data for the Settings pages that used to hand off to classic
//! Control Panel applets.  On Windows 11 26H2 most of those `.cpl` entry points
//! are redirected to the UWP Settings app (which cannot activate under a
//! Shell-replacement session) or silently do nothing, so the pages read and
//! write the underlying Windows state directly instead.

use super::{reg_dword_in, reg_sz_in};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::Networking::WinInet::{
    INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::UpdateAgent::{
    IUpdateHistoryEntryCollection, IUpdateSearcher, IUpdateSession, UpdateSession,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR, ASSOCSTR_FRIENDLYAPPNAME, ASSOCSTR_FRIENDLYDOCNAME, AssocQueryStringW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SPI_SETDESKWALLPAPER, SPI_SETHIGHCONTRAST, SPIF_SENDCHANGE,
    SPIF_UPDATEINIFILE, SystemParametersInfoW,
};
use windows::core::{PCWSTR, PWSTR};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const PS_EXE: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
const INET_SETTINGS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";

pub(super) fn run_hidden(program: &str, args: &[&str]) -> Option<std::process::Output> {
    Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
}

fn non_empty(value: Option<String>) -> String {
    value.unwrap_or_default().trim().to_string()
}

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

fn open_reg(root: HKEY, subkey: &str) -> Option<RegKey> {
    let path = wide(subkey);
    let mut handle = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            windows::core::PCWSTR(path.as_ptr()),
            Some(0),
            KEY_READ,
            &mut handle,
        )
    };
    (rc == ERROR_SUCCESS).then_some(RegKey(handle))
}

fn utf16_to_string(bytes: &[u8]) -> String {
    let units = bytes.len() / 2;
    let mut buf = Vec::with_capacity(units);
    for chunk in bytes[..units * 2].as_chunks::<2>().0 {
        buf.push(u16::from_le_bytes(*chunk));
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn reg_get_string(key: &RegKey, name: &str) -> Option<String> {
    let name_w = wide(name);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size),
        )
    };
    if rc != ERROR_SUCCESS || (value_type != REG_SZ && value_type != REG_EXPAND_SZ) || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize + 2];
    let mut actual = buf.len() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr()),
            Some(&mut actual),
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(actual as usize);
    let text = utf16_to_string(&buf);
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn reg_get_dword(key: &RegKey, name: &str) -> Option<u32> {
    let name_w = wide(name);
    let mut value = 0u32;
    let mut size = 4u32;
    let mut value_type = REG_VALUE_TYPE(0);
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            windows::core::PCWSTR(name_w.as_ptr()),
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

fn enum_reg_values(key: &RegKey) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut index = 0u32;
    'entries: loop {
        let mut name_cap = 512usize;
        let mut data_cap = 4096usize;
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
                    Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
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
                if name_len as usize >= name_cap && name_cap < 16_384 {
                    name_cap = name_cap.saturating_mul(2).min(16_384);
                    grew = true;
                }
                if data_size as usize >= data_cap && data_cap < 1_048_576 {
                    data_cap = data_cap.saturating_mul(2).min(1_048_576);
                    grew = true;
                }
                if !grew {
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
        let name = String::from_utf16_lossy(&name_buf[..(name_len as usize).min(name_buf.len())]);
        if value_type == REG_SZ.0 || value_type == REG_EXPAND_SZ.0 {
            let text = utf16_to_string(&data[..(data_size as usize).min(data.len())]);
            out.push((name, text));
        }
    }
    out
}

fn enum_reg_subkeys(key: &RegKey) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(windows::core::PWSTR(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if rc == ERROR_NO_MORE_ITEMS || rc != ERROR_SUCCESS {
            break;
        }
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
        index += 1;
    }
    out
}

#[derive(Clone, Debug, Default)]
pub(super) struct UpdateInfo {
    pub service_running: bool,
    pub service_start_type: u32,
    pub last_success: String,
    pub last_install: String,
    pub pending_reboot: bool,
    pub pause_until: String,
    pub checked_note: String,
    pub checking: bool,
}

impl UpdateInfo {
    pub fn service_state(&self) -> &'static str {
        if self.service_running {
            win_locale::tr("正在运行")
        } else {
            win_locale::tr("已停止")
        }
    }

    pub fn start_type_label(&self) -> &'static str {
        match self.service_start_type {
            0 => win_locale::tr("引导启动"),
            1 => win_locale::tr("系统启动"),
            2 => win_locale::tr("自动"),
            3 => win_locale::tr("手动"),
            4 => win_locale::tr("已禁用"),
            _ => win_locale::tr("未知"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct HotfixEntry {
    pub id: String,
    pub desc: String,
    pub installed: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct FirewallProfile {
    pub key: &'static str,
    pub title: &'static str,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct InetSettings {
    pub proxy_enable: bool,
    pub proxy_server: String,
    pub auto_config_url: String,
    pub bypass: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SharingState {
    pub discovery: bool,
    pub file_sharing: bool,
    pub public_folder: bool,
    pub discovery_known: bool,
    pub file_sharing_known: bool,
    pub public_folder_known: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PowerInfo {
    pub has_battery: bool,
    pub on_ac: bool,
    pub percent: u8,
    pub charging: bool,
    pub plans: Vec<(String, String)>,
    pub active: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct InstalledApp {
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub uninstall: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct DefaultAppEntry {
    pub ext: String,
    pub app_name: String,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct LanguageInfo {
    pub locale: String,
    pub locale_name: String,
    pub short_date: String,
    pub short_time: String,
    pub languages: Vec<String>,
    pub keyboards: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct BackgroundOption {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ExtraState {
    pub update: UpdateInfo,
    pub update_history: Vec<HotfixEntry>,
    pub history_loaded: bool,
    pub firewall: Vec<FirewallProfile>,
    pub inet: InetSettings,
    pub sharing: SharingState,
    pub power: PowerInfo,
    pub apps: Vec<InstalledApp>,
    pub apps_loaded: bool,
    pub default_apps: Vec<DefaultAppEntry>,
    pub language: LanguageInfo,
    pub background_options: Vec<BackgroundOption>,
    pub high_contrast: bool,
}

/// Fast, registry/API-only snapshot loaded synchronously when Settings opens.
impl ExtraState {
    pub fn quick() -> Self {
        Self {
            update: read_update_quick(),
            firewall: read_firewall_profiles(),
            inet: read_inet_settings(),
            default_apps: read_default_apps(),
            background_options: collect_background_options(),
            high_contrast: read_high_contrast(),
            power: read_power_quick(),
            ..Self::default()
        }
    }
}

/// Heavier queries (PowerShell / directory scans) run on the background
/// executor after the fast snapshot has already painted.
fn elog(message: &str) {
    let Some(path) = std::env::var_os("WIN_SHELL_SETTINGS_LOG").map(std::path::PathBuf::from)
    else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write;
        let _ = file.write_all(format!("extra: {message}\n").as_bytes());
    }
}

#[allow(clippy::field_reassign_with_default)]
pub(super) fn load_heavy() -> ExtraState {
    // Everything here reads registry / classic Win32 APIs directly so the page
    // paints almost immediately.  The slow PowerShell hotfix query runs in a
    // separate task after this snapshot has been applied.
    elog("load_heavy start");
    let mut state = ExtraState::default();
    state.update = read_update_quick();
    elog("update quick done");
    state.firewall = read_firewall_profiles();
    state.inet = read_inet_settings();
    elog("firewall/inet done");
    state.sharing = read_sharing_state();
    elog("sharing done");
    state.power = read_power_info();
    elog("power done");
    state.apps = read_installed_apps();
    state.apps_loaded = true;
    elog("apps done");
    state.default_apps = read_default_apps();
    elog("default apps done");
    state.language = read_language_info();
    elog("language done");
    state.background_options = collect_background_options();
    state.high_contrast = read_high_contrast();
    elog("load_heavy end");
    state
}

pub(super) fn read_high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut HIGHCONTRASTW as *mut core::ffi::c_void),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
}

pub(super) fn set_high_contrast(enable: bool) -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut HIGHCONTRASTW as *mut core::ffi::c_void),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if enable {
            hc.dwFlags |= HCF_HIGHCONTRASTON;
        } else {
            hc.dwFlags = windows::Win32::UI::Accessibility::HIGHCONTRASTW_FLAGS(
                hc.dwFlags.0 & !HCF_HIGHCONTRASTON.0,
            );
        }
        SystemParametersInfoW(
            SPI_SETHIGHCONTRAST,
            hc.cbSize,
            Some(&mut hc as *mut HIGHCONTRASTW as *mut core::ffi::c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    }
}

pub(super) fn read_update_quick() -> UpdateInfo {
    let (service_running, service_start_type) = match win_sysinfo::query_service_config("wuauserv")
    {
        Ok(config) => (config.running, config.start_type),
        Err(_) => (false, 0),
    };
    let results = windows::core::w!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\WindowsUpdate\\Auto Update\\Results\\Install"
    );
    let auto_update = windows::core::w!(
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\WindowsUpdate\\Auto Update"
    );
    let last_success = non_empty(reg_sz_in(
        HKEY_LOCAL_MACHINE,
        results,
        windows::core::w!("LastSuccessTime"),
    ));
    let last_install = non_empty(reg_sz_in(
        HKEY_LOCAL_MACHINE,
        results,
        windows::core::w!("LastSuccessEndTime"),
    ));
    let pending_reboot = reg_dword_in(
        HKEY_LOCAL_MACHINE,
        auto_update,
        windows::core::w!("RebootRequired"),
    )
    .map(|value| value != 0)
    .unwrap_or(false);
    let pause_until = non_empty(reg_sz_in(
        HKEY_LOCAL_MACHINE,
        windows::core::w!("SOFTWARE\\Microsoft\\WindowsUpdate\\UX\\Settings"),
        windows::core::w!("PauseUpdatesExpiryTime"),
    ));
    UpdateInfo {
        service_running,
        service_start_type,
        last_success,
        last_install,
        pending_reboot,
        pause_until,
        checked_note: String::new(),
        checking: false,
    }
}

fn civil_from_days(days_since_unix: i64) -> (i64, u32, u32) {
    let z = days_since_unix + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

fn format_ole_date(ole: f64) -> String {
    if !ole.is_finite() || ole <= 0.0 {
        return String::new();
    }
    let total_secs = (ole * 86_400.0).round() as i64;
    let days = total_secs.div_euclid(86_400);
    let secs = total_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days - 25_569);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        secs / 3600,
        (secs % 3600) / 60
    )
}

fn parse_kb_id(title: &str) -> Option<String> {
    let pos = title.find("KB").or_else(|| title.find("kb"))?;
    let digits: String = title[pos + 2..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        Some(format!("KB{digits}"))
    }
}

pub(super) fn read_hotfixes() -> Vec<HotfixEntry> {
    // Query the Windows Update Agent history through COM instead of spawning
    // PowerShell's Get-HotFix (which can stall for many seconds under a
    // non-interactive desktop and previously held up the whole refresh task).
    let co = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let entries = (|| -> windows::core::Result<Vec<HotfixEntry>> {
        let session: IUpdateSession =
            unsafe { CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)? };
        let searcher: IUpdateSearcher = unsafe { session.CreateUpdateSearcher()? };
        let total = unsafe { searcher.GetTotalHistoryCount()? };
        if total <= 0 {
            return Ok(Vec::new());
        }
        let count = total.min(24);
        let collection: IUpdateHistoryEntryCollection = unsafe { searcher.QueryHistory(0, count)? };
        let actual = unsafe { collection.Count()? }.max(0);
        let mut out = Vec::new();
        for i in 0..actual {
            let entry = unsafe { collection.get_Item(i)? };
            let title = unsafe { entry.Title().ok().and_then(|s| String::try_from(s).ok()) }
                .unwrap_or_default();
            let date = unsafe { entry.Date().unwrap_or(0.0) };
            let operation = unsafe { entry.Operation().map(|op| op.0) }.unwrap_or(0);
            let id = parse_kb_id(&title).unwrap_or_else(|| match operation {
                1 => win_locale::tr("安装更新").to_string(),
                2 => win_locale::tr("卸载更新").to_string(),
                _ => win_locale::tr("更新记录").to_string(),
            });
            let desc = if operation == 2 && !title.contains("卸载") {
                win_locale::tr_format!("卸载：{title}")
            } else if title.is_empty() {
                let result = unsafe { entry.ResultCode().map(|code| code.0) }.unwrap_or(0);
                if result == 2 {
                    win_locale::tr("已安装").to_string()
                } else {
                    win_locale::tr("系统更新记录").to_string()
                }
            } else {
                title
            };
            out.push(HotfixEntry {
                id,
                desc,
                installed: format_ole_date(date),
            });
        }
        Ok(out)
    })();
    if co.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
    entries.unwrap_or_default()
}

pub(super) fn read_firewall_profiles() -> Vec<FirewallProfile> {
    let base = "SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy";
    let read = |sub: &str| -> bool {
        let path = format!("{base}\\{sub}");
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        reg_dword_in(
            HKEY_LOCAL_MACHINE,
            windows::core::PCWSTR(wide.as_ptr()),
            windows::core::w!("EnableFirewall"),
        )
        .map(|value| value != 0)
        .unwrap_or(true)
    };
    vec![
        FirewallProfile {
            key: "Domain",
            title: win_locale::tr("域网络"),
            enabled: read("DomainProfile"),
        },
        FirewallProfile {
            key: "Private",
            title: win_locale::tr("专用网络"),
            enabled: read("StandardProfile"),
        },
        FirewallProfile {
            key: "Public",
            title: win_locale::tr("公用网络"),
            enabled: read("PublicProfile"),
        },
    ]
}

pub(super) fn read_inet_settings() -> InetSettings {
    let path = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    InetSettings {
        proxy_enable: reg_dword_in(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            path,
            windows::core::w!("ProxyEnable"),
        )
        .map(|value| value != 0)
        .unwrap_or(false),
        proxy_server: non_empty(reg_sz_in(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            path,
            windows::core::w!("ProxyServer"),
        )),
        auto_config_url: non_empty(reg_sz_in(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            path,
            windows::core::w!("AutoConfigURL"),
        )),
        bypass: non_empty(reg_sz_in(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            path,
            windows::core::w!("ProxyOverride"),
        )),
    }
}

pub(super) fn notify_internet_settings_changed() {
    unsafe {
        let _ = InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0);
        let _ = InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0);
    }
}

pub(super) fn read_sharing_state() -> SharingState {
    // Firewall rule groups are stored as indirect resource strings
    // (EmbedCtxt / Group = @FirewallAPI.dll,-32752 for Network Discovery,
    // -28502 for File and Printer Sharing, -28503 for Public Folder Sharing).
    // Reading the rule values straight from the registry avoids loading the
    // NetSecurity PowerShell module (which took several seconds per call).
    const IDS: [&str; 3] = [
        "@FirewallAPI.dll,-32752",
        "@FirewallAPI.dll,-28502",
        "@FirewallAPI.dll,-28503",
    ];
    let mut counts = [0usize; 3];
    let mut active = [false; 3];
    if let Some(key) = open_reg(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
    ) {
        for (_, data) in enum_reg_values(&key) {
            let mut matched = None;
            for (idx, id) in IDS.iter().enumerate() {
                if data.contains(&format!("EmbedCtxt={id}"))
                    || data.contains(&format!("Group={id}"))
                {
                    matched = Some(idx);
                    break;
                }
            }
            let Some(idx) = matched else { continue };
            counts[idx] += 1;
            let field = |name: &str| {
                data.split('|')
                    .find_map(|part| part.strip_prefix(&format!("{name}=")))
            };
            if field("Active") == Some("TRUE")
                && field("Dir") == Some("In")
                && field("Action") == Some("Allow")
            {
                active[idx] = true;
            }
        }
    }
    let mut state = SharingState {
        discovery: active[0],
        file_sharing: active[1],
        public_folder: active[2],
        discovery_known: counts[0] > 0,
        file_sharing_known: counts[1] > 0,
        public_folder_known: counts[2] > 0,
        detail: String::new(),
    };
    let server = win_sysinfo::query_service_config("LanmanServer")
        .map(|config| config.running)
        .unwrap_or(false);
    state.detail = win_locale::tr_format!(
        "服务器服务 (LanmanServer)：{}",
        if server {
            win_locale::tr("正在运行")
        } else {
            win_locale::tr("已停止")
        }
    );
    state
}

pub(super) fn set_sharing_flag(kind: &str, enable: bool) -> Result<(), u32> {
    let (group, action) = match kind {
        "discovery" => ("@FirewallAPI.dll,-32752", "NetFirewallRule"),
        "file_sharing" => ("@FirewallAPI.dll,-28502", "NetFirewallRule"),
        "public_folder" => ("@FirewallAPI.dll,-28503", "NetFirewallRule"),
        _ => return Err(87),
    };
    let _ = action;
    let verb = if enable { "Enable" } else { "Disable" };
    let script = format!(
        "$g='{group}'; try {{ {verb}-NetFirewallRule -Group $g -ErrorAction Stop }} catch {{ exit 1 }}; if ('{kind}' -eq 'file_sharing') {{ try {{ Set-Service LanmanServer -StartupType Automatic -ErrorAction Stop; Start-Service LanmanServer -ErrorAction Stop }} catch {{}} }}"
    );
    let dword = if enable { 1 } else { 0 };
    let _ = dword;
    let direct = run_hidden(
        PS_EXE,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script.as_str(),
        ],
    );
    if direct
        .as_ref()
        .map(|out| out.status.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    let elevated = format!(
        "$g='{group}'; {verb}-NetFirewallRule -Group $g -ErrorAction SilentlyContinue; if ('{kind}' -eq 'file_sharing') {{ try {{ Set-Service LanmanServer -StartupType Automatic; Start-Service LanmanServer }} catch {{}} }}"
    );
    win_sysinfo::open_path_as_admin_with_args(
        Path::new("powershell.exe"),
        &format!(
            "-NoProfile -NonInteractive -WindowStyle Hidden -Command \"{}\"",
            elevated.replace('"', "\\\"")
        ),
    )
    .map(|_| ())
}

pub(super) fn read_power_quick() -> PowerInfo {
    let mut info = PowerInfo::default();
    let mut status = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut status) }.is_ok() {
        info.on_ac = status.ACLineStatus == 1;
        let no_battery = status.BatteryFlag == 128 || status.BatteryFlag == 255;
        info.has_battery = !no_battery;
        info.percent = if status.BatteryLifePercent <= 100 {
            status.BatteryLifePercent
        } else {
            0
        };
        info.charging = status.BatteryFlag & 8 != 0;
    }
    info
}

fn power_scheme_display_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('@') {
        if let Some(p1) = rest.find(',') {
            let after = &rest[p1 + 1..];
            if let Some(p2) = after.find(',') {
                let fallback = after[p2 + 1..].trim();
                return friendly_power_name(fallback);
            }
        }
        return None;
    }
    friendly_power_name(trimmed)
}

fn friendly_power_name(fallback: &str) -> Option<String> {
    let lower = fallback.to_ascii_lowercase();
    // Overlay schemes are internal duplicates of the three user-facing plans.
    if lower.is_empty() || lower.contains("overlay") {
        return None;
    }
    let name = if lower.contains("ultimate performance") {
        "卓越性能"
    } else if lower.contains("high performance") {
        "高性能"
    } else if lower.contains("power saver") {
        "节能"
    } else if lower.contains("balanced") {
        win_locale::tr("平衡")
    } else {
        return Some(fallback.to_string());
    };
    Some(name.to_string())
}

fn is_guid_key(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub(super) fn read_power_info() -> PowerInfo {
    // Read schemes straight from the registry instead of spawning powercfg:
    // the child process could stall on non-interactive desktops and blocked
    // the whole settings refresh behind it.
    let mut info = read_power_quick();
    let base = r"SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes";
    if let Some(root) = open_reg(HKEY_LOCAL_MACHINE, base) {
        info.active = reg_get_string(&root, "ActivePowerScheme")
            .unwrap_or_default()
            .to_ascii_lowercase();
        for sub in enum_reg_subkeys(&root) {
            let guid = sub.to_ascii_lowercase();
            if !is_guid_key(&guid) {
                continue;
            }
            let Some(key) = open_reg(HKEY_LOCAL_MACHINE, &format!("{base}\\{sub}")) else {
                continue;
            };
            let name = reg_get_string(&key, "FriendlyName")
                .and_then(|raw| power_scheme_display_name(&raw));
            let Some(name) = name else { continue };
            // Ultimate Performance is a hidden plan that Windows only exposes
            // when the user explicitly added/enabled it; keep it out unless
            // it is already the active scheme.
            if name == "卓越性能" && guid != info.active {
                continue;
            }
            if !info.has_battery && name == "节能" {
                continue;
            }
            info.plans.push((guid, name));
        }
        info.plans.sort_by_key(|(_, name)| match name.as_str() {
            "平衡" => 0,
            "高性能" => 1,
            "节能" => 2,
            "卓越性能" => 3,
            _ => 4,
        });
    }
    if info.plans.is_empty() {
        info.plans.push((
            String::new(),
            if info.on_ac {
                win_locale::tr("当前电源方案（无法枚举）").to_string()
            } else {
                win_locale::tr("节能（电池供电）").to_string()
            },
        ));
    }
    info
}

pub(super) fn set_power_plan(guid: &str) -> Result<(), u32> {
    if guid.is_empty() {
        return Err(87);
    }
    let output = run_hidden("powercfg.exe", &["/setactive", guid]).ok_or(2u32)?;
    if output.status.success() {
        Ok(())
    } else {
        Err(output.status.code().unwrap_or(1) as u32)
    }
}

pub(super) fn read_installed_apps() -> Vec<InstalledApp> {
    const ROOTS: [(HKEY, &str); 3] = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for (root, base) in ROOTS {
        let Some(parent) = open_reg(root, base) else {
            continue;
        };
        for sub in enum_reg_subkeys(&parent) {
            let Some(key) = open_reg(root, &format!("{base}\\{sub}")) else {
                continue;
            };
            let Some(name) = reg_get_string(&key, "DisplayName") else {
                continue;
            };
            if reg_get_dword(&key, "SystemComponent").unwrap_or(0) != 0 {
                continue;
            }
            if reg_get_string(&key, "ParentKeyName").as_deref() == Some("OperatingSystem") {
                continue;
            }
            if !seen.insert(name.to_ascii_lowercase()) {
                continue;
            }
            let version = reg_get_string(&key, "DisplayVersion").unwrap_or_default();
            let publisher = reg_get_string(&key, "Publisher").unwrap_or_default();
            let uninstall = reg_get_string(&key, "UninstallString")
                .or_else(|| reg_get_string(&key, "QuietUninstallString"))
                .unwrap_or_default();
            apps.push(InstalledApp {
                name,
                version,
                publisher,
                uninstall,
            });
        }
    }
    apps.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    apps.truncate(120);
    apps
}

pub(super) fn read_default_apps() -> Vec<DefaultAppEntry> {
    let exts = [
        ".txt", ".pdf", ".jpg", ".png", ".mp3", ".mp4", ".html", ".zip", ".docx", ".xlsx",
    ];
    let mut entries = Vec::new();
    for ext in exts {
        let user_choice = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\{ext}\\UserChoice"
        );
        let wide: Vec<u16> = user_choice
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let prog = non_empty(reg_sz_in(
            windows::Win32::System::Registry::HKEY_CURRENT_USER,
            windows::core::PCWSTR(wide.as_ptr()),
            windows::core::w!("ProgId"),
        ));
        let prog = if prog.is_empty() {
            let classes = ext.to_string();
            let wide: Vec<u16> = classes.encode_utf16().chain(std::iter::once(0)).collect();
            non_empty(reg_sz_in(
                windows::Win32::System::Registry::HKEY_CLASSES_ROOT,
                windows::core::PCWSTR(wide.as_ptr()),
                windows::core::w!(""),
            ))
        } else {
            prog
        };
        if prog.is_empty() {
            continue;
        }
        let desc_path = prog.to_string();
        let desc_wide: Vec<u16> = desc_path.encode_utf16().chain(std::iter::once(0)).collect();
        let desc = non_empty(reg_sz_in(
            windows::Win32::System::Registry::HKEY_CLASSES_ROOT,
            windows::core::PCWSTR(desc_wide.as_ptr()),
            windows::core::w!(""),
        ));
        let friendly = query_assoc_string(ext, ASSOCSTR_FRIENDLYAPPNAME);
        let doc_name = query_assoc_string(ext, ASSOCSTR_FRIENDLYDOCNAME);
        let mut app_name = if !friendly.is_empty() {
            friendly
        } else if !doc_name.is_empty() {
            doc_name.clone()
        } else if !desc.is_empty() {
            desc.clone()
        } else {
            prog.clone()
        };
        if app_name.eq_ignore_ascii_case("Windows.System.Launcher") {
            app_name = win_locale::tr("选取应用").to_string();
        }
        // Only show a meaningful secondary line; raw AppX package ids and
        // registry paths are internal details that native Settings never shows.
        let detail = if !doc_name.is_empty() && doc_name != app_name {
            doc_name
        } else if !desc.is_empty()
            && desc != app_name
            && !desc.starts_with("AppX")
            && !desc.starts_with("@{")
            && !desc.contains('\\')
        {
            desc
        } else {
            String::new()
        };
        entries.push(DefaultAppEntry {
            ext: ext.to_string(),
            app_name,
            detail,
        });
    }
    entries
}

fn query_assoc_string(ext: &str, what: ASSOCSTR) -> String {
    let ext_w: Vec<u16> = ext.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            what,
            PCWSTR(ext_w.as_ptr()),
            PCWSTR::null(),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
        )
    };
    if hr.is_ok() && len > 0 {
        let n = (len as usize).saturating_sub(1).min(buf.len());
        String::from_utf16_lossy(&buf[..n]).trim().to_string()
    } else {
        String::new()
    }
}

fn friendly_locale(tag: &str) -> String {
    match tag {
        "zh-CN" | "zh-Hans-CN" | "zh-Hans" => win_locale::tr("中文（简体）").to_string(),
        "zh-TW" | "zh-Hant-TW" | "zh-Hant" | "zh-HK" => win_locale::tr("中文（繁体）").to_string(),
        "en-US" => win_locale::tr("英语（美国）").to_string(),
        "en-GB" => win_locale::tr("英语（英国）").to_string(),
        "ja-JP" => win_locale::tr("日语").to_string(),
        "ko-KR" => win_locale::tr("韩语").to_string(),
        other => other.to_string(),
    }
}

pub(super) fn read_language_info() -> LanguageInfo {
    let mut info = LanguageInfo::default();
    if let Some(intl) = open_reg(HKEY_CURRENT_USER, r"Control Panel\International") {
        info.locale = reg_get_string(&intl, "LocaleName")
            .or_else(|| reg_get_string(&intl, "Locale"))
            .unwrap_or_default();
        info.short_date = reg_get_string(&intl, "sShortDate").unwrap_or_default();
        info.short_time = reg_get_string(&intl, "sShortTime").unwrap_or_default();
    }
    if info.locale.is_empty() {
        info.locale = std::env::var("LANG").unwrap_or_default();
    }
    info.locale_name = friendly_locale(&info.locale);
    if let Some(profile) = open_reg(
        HKEY_CURRENT_USER,
        r"Control Panel\International\User Profile",
    ) && let Some(langs) = reg_get_string(&profile, "Languages")
    {
        for tag in langs.split(';').map(str::trim).filter(|t| !t.is_empty()) {
            info.languages
                .push(format!("{} ({tag})", friendly_locale(tag)));
        }
    }
    if info.languages.is_empty() && !info.locale.is_empty() {
        info.languages.push(format!(
            "{} ({})",
            friendly_locale(&info.locale),
            info.locale
        ));
    }
    if let Some(preload) = open_reg(HKEY_CURRENT_USER, r"Keyboard Layout\Preload") {
        let mut entries: Vec<(u32, String)> = enum_reg_values(&preload)
            .into_iter()
            .filter_map(|(name, code)| name.parse::<u32>().ok().map(|index| (index, code)))
            .collect();
        entries.sort_by_key(|(index, _)| *index);
        for (_, code) in entries {
            let label = match code.as_str() {
                "00000804" => win_locale::tr("中文（简体）美式键盘"),
                "00000409" => win_locale::tr("英语（美国）美式键盘"),
                "00000404" => win_locale::tr("中文（繁体）美式键盘"),
                "00000411" => win_locale::tr("日语键盘"),
                "00000412" => win_locale::tr("韩语键盘"),
                "d0010804" => win_locale::tr("微软拼音"),
                other => other,
            };
            info.keyboards.push(label.to_string());
        }
    }
    info
}

pub(super) fn collect_background_options() -> Vec<BackgroundOption> {
    fn walk(dir: &Path, out: &mut Vec<BackgroundOption>, depth: usize) {
        if depth > 3 || out.len() >= 24 {
            return;
        }
        let Ok(read) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read.flatten() {
            if out.len() >= 24 {
                break;
            }
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out, depth + 1);
                continue;
            }
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "bmp") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or(win_locale::tr("壁纸"))
                .to_string();
            out.push(BackgroundOption { name, path });
        }
    }
    let mut options = Vec::new();
    let root = Path::new(r"C:\Windows\Web\Wallpaper");
    if root.exists() {
        walk(root, &mut options, 0);
    }
    if let Some(current) = win_sysinfo::desktop_style::desktop_wallpaper_path()
        && !current.as_os_str().is_empty()
        && !options.iter().any(|entry| entry.path == current)
        && current.exists()
    {
        let name = current
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or(win_locale::tr("当前背景"))
            .to_string();
        options.insert(
            0,
            BackgroundOption {
                name,
                path: current,
            },
        );
    }
    options
}

pub(super) fn apply_desktop_wallpaper(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr() as *mut core::ffi::c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    };
    if ok {
        let _ = super::write_hkcu_sz("Control Panel\\Desktop", "WallpaperStyle", "10");
        let _ = super::write_hkcu_sz("Control Panel\\Desktop", "TileWallpaper", "0");
    }
    ok
}

pub(super) fn request_check_updates() -> Result<(), u32> {
    let direct = Command::new("UsoClient.exe")
        .arg("StartScan")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    match direct {
        Ok(_) => Ok(()),
        Err(_) => {
            let script = "Start-Process -FilePath \"$env:SystemRoot\\System32\\UsoClient.exe\" -ArgumentList 'StartScan' -WindowStyle Hidden -ErrorAction Stop";
            let output = run_hidden(
                PS_EXE,
                &[
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    script,
                ],
            );
            match output {
                Some(out) if out.status.success() => Ok(()),
                Some(out) => Err(out.status.code().unwrap_or(1) as u32),
                None => Err(2),
            }
        }
    }
}

fn pause_script(days: u32) -> String {
    format!(
        r#"$ErrorActionPreference='Stop'; $k='HKLM:\SOFTWARE\Microsoft\WindowsUpdate\UX\Settings'; if (-not (Test-Path $k)) {{ New-Item -Path $k -Force | Out-Null }}; $now=(Get-Date).ToUniversalTime(); $start=$now.ToString('yyyy-MM-ddTHH:mm:ssZ'); $end=$now.AddDays({days}).ToString('yyyy-MM-ddTHH:mm:ssZ'); Set-ItemProperty -Path $k -Name 'PauseUpdatesStartTime' -Value $start; Set-ItemProperty -Path $k -Name 'PauseUpdatesExpiryTime' -Value $end; Set-ItemProperty -Path $k -Name 'PauseFeatureUpdatesStartTime' -Value $start; Set-ItemProperty -Path $k -Name 'PauseFeatureUpdatesEndTime' -Value $end; Set-ItemProperty -Path $k -Name 'PauseQualityUpdatesStartTime' -Value $start; Set-ItemProperty -Path $k -Name 'PauseQualityUpdatesEndTime' -Value $end"#
    )
}

fn resume_script() -> &'static str {
    r#"$k='HKLM:\SOFTWARE\Microsoft\WindowsUpdate\UX\Settings'; foreach ($n in 'PauseUpdatesStartTime','PauseUpdatesExpiryTime','PauseFeatureUpdatesStartTime','PauseFeatureUpdatesEndTime','PauseQualityUpdatesStartTime','PauseQualityUpdatesEndTime') { Remove-ItemProperty -Path $k -Name $n -ErrorAction SilentlyContinue }"#
}

pub(super) fn request_pause_updates(days: u32) -> Result<(), u32> {
    let script = pause_script(days);
    let direct = run_hidden(
        PS_EXE,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script.as_str(),
        ],
    );
    if direct
        .as_ref()
        .map(|out| out.status.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    let elevated = format!(
        "-NoProfile -NonInteractive -WindowStyle Hidden -Command \"{}\"",
        script.replace('"', "\\\"")
    );
    win_sysinfo::open_path_as_admin_with_args(Path::new("powershell.exe"), &elevated).map(|_| ())
}

pub(super) fn request_resume_updates() -> Result<(), u32> {
    let script = resume_script();
    let direct = run_hidden(
        PS_EXE,
        &[
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ],
    );
    if direct
        .as_ref()
        .map(|out| out.status.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    let elevated = format!(
        "-NoProfile -NonInteractive -WindowStyle Hidden -Command \"{}\"",
        script.replace('"', "\\\"")
    );
    win_sysinfo::open_path_as_admin_with_args(Path::new("powershell.exe"), &elevated).map(|_| ())
}

pub(super) fn set_firewall_profile(key: &str, enable: bool) -> Result<(), u32> {
    let state = if enable { "on" } else { "off" };
    let profile = match key {
        "Domain" => "domainprofile",
        "Private" => "privateprofile",
        "Public" => "publicprofile",
        _ => return Err(87),
    };
    let direct = run_hidden(
        "netsh.exe",
        &["advfirewall", "set", profile, "state", state],
    );
    if direct
        .as_ref()
        .map(|out| out.status.success())
        .unwrap_or(false)
    {
        return Ok(());
    }
    let ps_profile = match key {
        "Domain" => "Domain",
        "Private" => "Private",
        "Public" => "Public",
        _ => "Private",
    };
    let enabled = if enable { "$true" } else { "$false" };
    let script = format!("Set-NetFirewallProfile -Profile {ps_profile} -Enabled {enabled}");
    win_sysinfo::open_path_as_admin_with_args(
        Path::new("powershell.exe"),
        &format!("-NoProfile -NonInteractive -WindowStyle Hidden -Command \"{script}\""),
    )
    .map(|_| ())
}

pub(super) fn set_proxy_enabled(enable: bool) -> bool {
    let ok = super::write_hkcu_dword(INET_SETTINGS, "ProxyEnable", if enable { 1 } else { 0 });
    if ok {
        notify_internet_settings_changed();
    }
    ok
}

pub(super) fn clear_proxy_server() -> bool {
    let ok = super::write_hkcu_dword(INET_SETTINGS, "ProxyEnable", 0)
        && super::write_hkcu_sz(INET_SETTINGS, "ProxyServer", "");
    if ok {
        notify_internet_settings_changed();
    }
    ok
}
