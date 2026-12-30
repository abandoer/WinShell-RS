//! Windows System Restore point creation.
//!
//! Creating a restore point requires administrator rights. The main installer
//! re-launches itself elevated (`runas`) in `--restore-point-helper <result>`
//! mode; the helper calls `srclient.dll!SRSetRestorePointW` directly and writes
//! the returned restore point sequence number to `<result>`.
//!
//! The helper no longer depends on PowerShell/WMI `CreateRestorePoint` plus a
//! 15-second `Get-ComputerRestorePoint` polling loop: on some Windows builds
//! the WMI call returns success while the cmdlet cannot enumerate the new
//! entry, which previously aborted installation with a false "还原点未返回"
//! error. `SRSetRestorePointW` reports the created point's sequence number and
//! status code synchronously.
//!
//! As before, the helper temporarily sets `SystemRestorePointCreationFrequency=0`
//! so Windows 8+ does not silently skip creation when the last restore point is
//! less than 24 hours old, and always restores that value afterwards.

use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, FreeLibrary, GetLastError, HANDLE, HMODULE, HWND, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoInitializeSecurity, CoUninitialize, EOAC_DISABLE_AAA,
    EOAC_NO_CUSTOM_MARSHAL, EOLE_AUTHENTICATION_CAPABILITIES, RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
    RPC_C_IMP_LEVEL_IDENTIFY,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{TerminateProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCSTR, PCWSTR};

pub const RESTORE_POINT_HELPER_FLAG: &str = "--restore-point-helper";

const WAIT_TIMEOUT_MS: u32 = 180_000;
const HRESULT_CANCELLED_UAC: u32 = 0x8007_04C7; // HRESULT_FROM_WIN32(ERROR_CANCELLED)
const FREQUENCY_KEY_PATH: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore";
const FREQUENCY_VALUE_NAME: &str = "SystemRestorePointCreationFrequency";
const BEGIN_SYSTEM_CHANGE: u32 = 100;
const END_SYSTEM_CHANGE: u32 = 101;
const APPLICATION_INSTALL: u32 = 0;
const MAX_DESCRIPTION_UNITS: usize = 255;

/// `RESTOREPOINTINFOW` from `srrestoreptapi.h`. The field offsets are the same
/// under natural alignment (4 + 4 + 8 + 512 = 528 bytes); `repr(C)` avoids
/// unaligned field references in Rust while preserving the C layout.
#[repr(C)]
struct RestorePointInfoW {
    dw_event_type: u32,
    dw_restore_pt_type: u32,
    ll_sequence_number: i64,
    sz_description: [u16; 256],
}

/// `STATEMGRSTATUS` from `srrestoreptapi.h` (packed(1)).
#[derive(Default)]
#[repr(C, packed(1))]
struct StateMgrStatus {
    n_status: u32,
    ll_sequence_number: i64,
}

type SrSetRestorePointWFn =
    unsafe extern "system" fn(*const RestorePointInfoW, *mut StateMgrStatus) -> i32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePointInfo {
    pub sequence_number: u32,
    pub description: String,
    pub warning: Option<String>,
}

/// Called at process start to handle `--restore-point-helper <result-file>`.
pub fn try_run_helper(args: &[String]) -> Option<i32> {
    if args.first().map(String::as_str) != Some(RESTORE_POINT_HELPER_FLAG) {
        return None;
    }
    if args.len() != 2 {
        return Some(2);
    }
    Some(run_helper(&args[1]))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn wide_path(path: &std::path::Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn helper_result_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "winshell-restore-{}-{nanos}.result",
        std::process::id()
    ))
}

/// Runs in the elevated helper process: creates the restore point through
/// `SRSetRestorePointW` and writes `OK|seq|desc[|WARN|warning]` or `ERR|msg`.
fn run_helper(result_path: &str) -> i32 {
    let path = Path::new(result_path);
    if result_path.trim().is_empty() || !crate::takeover::valid_helper_result_path(path) {
        return 2;
    }
    match create_restore_point_native() {
        Ok(info) => {
            let mut line = format!("OK|{}|{}", info.sequence_number, info.description);
            if let Some(warning) = info.warning {
                line.push_str("|WARN|");
                line.push_str(&warning);
            }
            let line = line.replace(['\r', '\n'], " ") + "\n";
            if !crate::takeover::write_helper_result(path, &line) {
                return 1;
            }
            0
        }
        Err(message) => {
            let line = format!("ERR|{}\n", message.replace(['\r', '\n'], " "));
            let _ = crate::takeover::write_helper_result(path, &line);
            1
        }
    }
}

fn local_timestamp() -> String {
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

fn restore_point_description() -> String {
    win_locale::tr_format!("WinShell-RS 安装前自动还原点 {}", local_timestamp())
}

fn build_restore_point_info_with(
    description: &str,
    event_type: u32,
    restore_type: u32,
    sequence_number: i64,
) -> RestorePointInfoW {
    let mut info = RestorePointInfoW {
        dw_event_type: event_type,
        dw_restore_pt_type: restore_type,
        ll_sequence_number: sequence_number,
        sz_description: [0u16; 256],
    };
    let units: Vec<u16> = description
        .encode_utf16()
        .take(MAX_DESCRIPTION_UNITS)
        .collect();
    info.sz_description[..units.len()].copy_from_slice(&units);
    info
}

fn build_restore_point_info(description: &str) -> RestorePointInfoW {
    build_restore_point_info_with(description, BEGIN_SYSTEM_CHANGE, APPLICATION_INSTALL, 0)
}

fn build_end_restore_point_info(description: &str, sequence_number: i64) -> RestorePointInfoW {
    build_restore_point_info_with(
        description,
        END_SYSTEM_CHANGE,
        APPLICATION_INSTALL,
        sequence_number,
    )
}

/// `SRSetRestorePointW` documentation requires COM to be initialized with a
/// process-wide security descriptor before the System Restore service can call
/// back into this process.
struct ComGuard;

impl ComGuard {
    fn initialize() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|err| win_locale::tr_format!("初始化 COM 失败（SRSetRestorePointW 需要 COM）：{err}"))?;
        let capabilities =
            EOLE_AUTHENTICATION_CAPABILITIES(EOAC_DISABLE_AAA.0 | EOAC_NO_CUSTOM_MARSHAL.0);
        let security = unsafe {
            CoInitializeSecurity(
                None,
                -1,
                None,
                None,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IDENTIFY,
                None,
                capabilities,
                None,
            )
        };
        if let Err(err) = security {
            // RPC_E_TOO_LATE: COM security was already initialized by the
            // host process before entering helper mode; that is acceptable.
            if err.code() != windows::Win32::Foundation::RPC_E_TOO_LATE {
                unsafe { CoUninitialize() };
                return Err(win_locale::tr_format!("初始化 COM 安全描述符失败：{err}"));
            }
        }
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

fn describe_native_failure(call_ok: bool, status: u32, last_error: u32) -> String {
    let code = if status != 0 {
        status
    } else if !call_ok && last_error != 0 {
        last_error
    } else {
        0
    };
    match code {
        0x8007_0422 | 1058 => {
            win_locale::tr_format!("系统还原服务可能已禁用（0x{code:08X}），请确认系统盘已启用“系统保护”后重试")
        }
        0x8007_0005 | 5 => win_locale::tr("未获得管理员权限，无法创建系统还原点").to_string(),
        0 => win_locale::tr("SRSetRestorePointW 调用失败且未返回错误码，请确认系统盘已启用“系统保护”后重试")
            .to_string(),
        _ => win_locale::tr_format!(
            "SRSetRestorePointW 返回错误码 0x{code:08X}，请确认系统盘已启用“系统保护”后重试"
        ),
    }
}

struct SrClient {
    module: HMODULE,
    set_restore_point: SrSetRestorePointWFn,
}

impl SrClient {
    fn load() -> Result<Self, String> {
        let name = wide("srclient.dll");
        let module = unsafe {
            LoadLibraryW(PCWSTR(name.as_ptr()))
                .map_err(|err| win_locale::tr_format!("无法加载 srclient.dll（系统还原组件不可用）：{err}"))?
        };
        let proc = unsafe { GetProcAddress(module, PCSTR(c"SRSetRestorePointW".as_ptr().cast())) };
        let Some(proc) = proc else {
            let _ = unsafe { FreeLibrary(module) };
            return Err(win_locale::tr("srclient.dll 缺少 SRSetRestorePointW 导出").to_string());
        };
        let set_restore_point: SrSetRestorePointWFn = unsafe { std::mem::transmute(proc) };
        Ok(Self {
            module,
            set_restore_point,
        })
    }
}

impl Drop for SrClient {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.module) };
    }
}

/// Temporarily forces `SystemRestorePointCreationFrequency=0` while the
/// restore point is created, then restores (or deletes) the previous value.
struct FrequencyValue {
    key: HKEY,
    had_value: bool,
    original: u32,
    changed: bool,
}

impl FrequencyValue {
    fn prepare() -> Result<Self, String> {
        let subkey = wide(FREQUENCY_KEY_PATH);
        let mut key = HKEY::default();
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(subkey.as_ptr()),
                None,
                KEY_READ | KEY_WRITE,
                &mut key,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(win_locale::tr_format!("无法打开系统还原注册表项（错误码 {}）", rc.0));
        }
        let name = wide(FREQUENCY_VALUE_NAME);
        let mut value_type = REG_VALUE_TYPE(0);
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let query = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut value_type),
                Some((&mut data as *mut u32).cast::<u8>()),
                Some(&mut size),
            )
        };
        let had_value = query == ERROR_SUCCESS && value_type == REG_DWORD && size >= 4;
        let original = if had_value { data } else { 0 };
        let changed = !had_value || original != 0;
        if changed {
            let zero = 0u32.to_le_bytes();
            let set =
                unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_DWORD, Some(&zero)) };
            if set != ERROR_SUCCESS {
                let _ = unsafe { RegCloseKey(key) };
                return Err(win_locale::tr_format!(
                    "无法写入 SystemRestorePointCreationFrequency=0（错误码 {}）",
                    set.0
                ));
            }
        }
        Ok(Self {
            key,
            had_value,
            original,
            changed,
        })
    }

    fn restore(&mut self) -> Result<(), String> {
        if !self.changed {
            return Ok(());
        }
        let name = wide(FREQUENCY_VALUE_NAME);
        let rc = if self.had_value {
            let bytes = self.original.to_le_bytes();
            unsafe {
                RegSetValueExW(
                    self.key,
                    PCWSTR(name.as_ptr()),
                    None,
                    REG_DWORD,
                    Some(&bytes),
                )
            }
        } else {
            unsafe { RegDeleteValueW(self.key, PCWSTR(name.as_ptr())) }
        };
        self.changed = false;
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(win_locale::tr_format!("错误码 {}", rc.0))
        }
    }
}

impl Drop for FrequencyValue {
    fn drop(&mut self) {
        let _ = self.restore();
        let _ = unsafe { RegCloseKey(self.key) };
    }
}

fn create_restore_point_native() -> Result<RestorePointInfo, String> {
    if let Some(reason) = system_restore_policy_error() {
        return Err(reason);
    }
    let sr = SrClient::load()?;
    let _com = ComGuard::initialize()?;
    let description = restore_point_description();
    let mut warning = None;
    let mut frequency = match FrequencyValue::prepare() {
        Ok(value) => Some(value),
        Err(err) => {
            warning = Some(win_locale::tr_format!(
                "未能调整还原点创建频率（{err}），若当日已有还原点可能复用该还原点"
            ));
            None
        }
    };

    let info = build_restore_point_info(&description);
    let mut status = StateMgrStatus::default();
    let ok = unsafe { (sr.set_restore_point)(&info, &mut status) } != 0;
    let last_error = unsafe { GetLastError() }.0;
    let n_status = status.n_status;
    let sequence = status.ll_sequence_number;

    if ok && n_status == 0 && sequence > 0 {
        // Finish the begin/end pair so the restore point is finalized as a
        // complete standalone pre-install checkpoint (as WMI's
        // CreateRestorePoint does internally). Failure to end is non-fatal;
        // the snapshot began successfully and Windows also auto-closes the
        // transaction on process exit.
        let end_info = build_end_restore_point_info(&description, sequence);
        let mut end_status = StateMgrStatus::default();
        let end_ok = unsafe { (sr.set_restore_point)(&end_info, &mut end_status) } != 0;
        let end_n_status = end_status.n_status;
        let end_last_error = unsafe { GetLastError() }.0;
        if !end_ok || end_n_status != 0 {
            let end_message = describe_native_failure(end_ok, end_n_status, end_last_error);
            warning = Some(match warning {
                Some(existing) => win_locale::tr_format!("{existing}；结束还原点事务提示：{end_message}"),
                None => win_locale::tr_format!("还原点已创建，但结束还原点事务时提示：{end_message}"),
            });
        }
    }

    if let Some(frequency) = frequency.as_mut()
        && let Err(err) = frequency.restore()
    {
        let message = win_locale::tr_format!("恢复 SystemRestorePointCreationFrequency 注册表值失败：{err}");
        warning = Some(match warning {
            Some(existing) => format!("{existing}；{message}"),
            None => message,
        });
    }

    if !ok || n_status != 0 || sequence <= 0 {
        let mut message = describe_native_failure(ok, n_status, last_error);
        if let Some(warning) = warning {
            message.push_str(&win_locale::tr_format!("（另：{warning}）"));
        }
        return Err(message);
    }

    Ok(RestorePointInfo {
        sequence_number: sequence as u32,
        description,
        warning,
    })
}

fn parse_helper_result(text: &str) -> Result<RestorePointInfo, String> {
    let line = text
        .trim_start_matches('\u{feff}')
        .trim()
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    if let Some(rest) = line.strip_prefix("OK|") {
        let parts: Vec<&str> = rest.splitn(4, '|').collect();
        if parts.len() < 2 {
            return Err(win_locale::tr("创建系统还原点失败：提权辅助进程返回的结果格式无效").to_string());
        }
        let sequence_number = parts[0]
            .parse::<u32>()
            .map_err(|_| win_locale::tr("创建系统还原点失败：还原点序列号格式无效").to_string())?;
        let description = parts[1].to_string();
        let warning = if parts.len() >= 4 && parts[2] == "WARN" && !parts[3].is_empty() {
            Some(parts[3].to_string())
        } else {
            None
        };
        return Ok(RestorePointInfo {
            sequence_number,
            description,
            warning,
        });
    }
    if let Some(message) = line.strip_prefix("ERR|") {
        let message = message.trim();
        let message = if message.is_empty() {
            win_locale::tr("未知错误")
        } else {
            message
        };
        return Err(win_locale::tr_format!(
            "创建系统还原点失败：{message}（请确认系统盘已启用“系统保护”，并允许管理员权限后重试）"
        ));
    }
    Err(win_locale::tr("创建系统还原点失败：提权辅助进程未返回可识别结果").to_string())
}

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn policy_error_from_disablesr(value: Option<u32>) -> Option<String> {
    match value {
        Some(v) if v != 0 => Some(
            win_locale::tr("系统还原已被策略禁用（HKLM\\SOFTWARE\\Policies\\Microsoft\\Windows NT\\SystemRestore\\DisableSR=1）；请在“系统属性 → 系统保护”中为系统盘启用系统保护，并移除该策略后重试")
                .to_string(),
        ),
        _ => None,
    }
}

fn system_restore_policy_error() -> Option<String> {
    const POLICY_KEY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore";
    let subkey = wide(POLICY_KEY);
    let mut key = HKEY::default();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let key = RegKey(key);
    let name = wide("DisableSR");
    let mut value_type = REG_VALUE_TYPE(0);
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut value_type),
            Some((&mut data as *mut u32).cast::<u8>()),
            Some(&mut size),
        )
    };
    if rc == ERROR_SUCCESS && value_type == REG_DWORD && size >= 4 {
        policy_error_from_disablesr(Some(data))
    } else {
        None
    }
}

/// Creates a Windows system restore point, elevating through UAC if needed.
/// True when this Windows installation ships the System Restore components
/// (`rstrui.exe` + `srclient.dll`). Windows Server SKUs and stripped Windows
/// editions do not include them; WMI `SystemRestore.CreateRestorePoint` is
/// unavailable there and even the `SystemRestore` registry key is missing,
/// so the installer must skip restore-point creation instead of failing.
pub fn restore_point_components_available() -> bool {
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    restore_point_components_available_at(&root)
}

fn restore_point_components_available_at(system_root: &Path) -> bool {
    let system32 = system_root.join("System32");
    system32.join("rstrui.exe").is_file() && system32.join("srclient.dll").is_file()
}

/// Blocks until the elevated helper finishes (or a 180 s timeout expires).
pub fn create_restore_point() -> Result<RestorePointInfo, String> {
    if let Some(reason) = system_restore_policy_error() {
        return Err(win_locale::tr_format!(
            "创建系统还原点失败：{reason}。安装已中止，未写入任何文件"
        ));
    }
    let exe = std::env::current_exe()
        .map_err(|err| win_locale::tr_format!("无法确定安装器路径，不能创建系统还原点：{err}"))?;
    let result_path = helper_result_path();
    let _ = fs::remove_file(&result_path);
    let result_text = result_path.to_string_lossy().into_owned();
    let parameters = format!("{RESTORE_POINT_HELPER_FLAG} \"{result_text}\"");
    let verb = wide("runas");
    let exe_wide = wide_path(&exe);
    let params_wide = wide(&parameters);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND::default(),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(exe_wide.as_ptr()),
        lpParameters: PCWSTR(params_wide.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(err) = unsafe { ShellExecuteExW(&mut info) } {
        let code = err.code().0 as u32;
        if code == HRESULT_CANCELLED_UAC {
            return Err(
                win_locale::tr("未获得管理员权限（已取消用户账户控制授权），安装已中止，未写入任何文件。请重新运行并选择“是”以创建系统还原点")
                    .to_string(),
            );
        }
        return Err(win_locale::tr_format!("启动管理员还原点辅助进程失败：{err}"));
    }
    let process: HANDLE = info.hProcess;
    if process.0.is_null() {
        return Err(win_locale::tr("启动管理员还原点辅助进程失败：未返回进程句柄").to_string());
    }
    let wait = unsafe { WaitForSingleObject(process, WAIT_TIMEOUT_MS) };
    let timed_out = wait == WAIT_TIMEOUT;
    if wait != WAIT_OBJECT_0 {
        // Timeout or wait failure: stop the helper so it cannot finish the
        // restore point asynchronously after we report failure.
        let _ = unsafe { TerminateProcess(process, 1) };
    }
    let _ = unsafe { CloseHandle(process) };
    if timed_out {
        let _ = fs::remove_file(&result_path);
        return Err(win_locale::tr_format!(
            "创建系统还原点超时（{} 秒），安装已中止，未写入任何文件",
            WAIT_TIMEOUT_MS / 1000
        ));
    }
    if wait != WAIT_OBJECT_0 {
        let _ = fs::remove_file(&result_path);
        return Err(win_locale::tr("等待管理员还原点辅助进程失败，安装已中止").to_string());
    }
    let parsed = match fs::read_to_string(&result_path) {
        Ok(text) => parse_helper_result(&text),
        Err(err) => Err(win_locale::tr_format!(
            "创建系统还原点的管理员辅助进程未返回结果（可能被安全软件拦截或提前退出）：{err}"
        )),
    };
    let _ = fs::remove_file(&result_path);
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_success_and_warning() {
        let info = parse_helper_result(
            "\u{feff}OK|42|WinShell-RS 安装前自动还原点 2026-12-20 10:00:00\r\n",
        )
        .unwrap();
        assert_eq!(info.sequence_number, 42);
        assert_eq!(
            info.description,
            "WinShell-RS 安装前自动还原点 2026-12-20 10:00:00"
        );
        assert!(info.warning.is_none());

        let info = parse_helper_result("OK|7|desc|WARN|restore failed\n").unwrap();
        assert_eq!(info.sequence_number, 7);
        assert_eq!(info.warning.as_deref(), Some("restore failed"));
    }

    #[test]
    fn parse_error_includes_hint() {
        let err = parse_helper_result("ERR|拒绝访问").unwrap_err();
        assert!(err.contains("拒绝访问"));
        assert!(err.contains("系统保护"));
        assert!(parse_helper_result("garbage").is_err());
        assert!(parse_helper_result("OK|abc|desc").is_err());
    }

    #[test]
    fn restore_point_info_truncates_description_and_sets_event() {
        let long = "安".repeat(300);
        let info = build_restore_point_info(&long);
        assert_eq!(info.dw_event_type, BEGIN_SYSTEM_CHANGE);
        assert_eq!(info.dw_restore_pt_type, APPLICATION_INSTALL);
        assert_eq!(info.ll_sequence_number, 0);
        let len = info
            .sz_description
            .iter()
            .position(|unit| *unit == 0)
            .expect("null terminator");
        assert_eq!(len, MAX_DESCRIPTION_UNITS);
        assert!(
            info.sz_description[..len]
                .iter()
                .all(|unit| *unit == 0x5b89)
        );

        let short = build_restore_point_info("abc");
        let units: Vec<u16> = short.sz_description[..4].to_vec();
        assert_eq!(units, vec![b'a' as u16, b'b' as u16, b'c' as u16, 0]);

        let end = build_end_restore_point_info("abc", 44);
        assert_eq!(end.dw_event_type, END_SYSTEM_CHANGE);
        assert_eq!(end.dw_restore_pt_type, APPLICATION_INSTALL);
        assert_eq!(end.ll_sequence_number, 44);
        assert_eq!(
            end.sz_description[..4],
            [b'a' as u16, b'b' as u16, b'c' as u16, 0]
        );
    }

    #[test]
    fn native_struct_layout_matches_win32_abi() {
        assert_eq!(std::mem::size_of::<RestorePointInfoW>(), 528);
        assert_eq!(std::mem::offset_of!(RestorePointInfoW, dw_event_type), 0);
        assert_eq!(
            std::mem::offset_of!(RestorePointInfoW, dw_restore_pt_type),
            4
        );
        assert_eq!(
            std::mem::offset_of!(RestorePointInfoW, ll_sequence_number),
            8
        );
        assert_eq!(std::mem::offset_of!(RestorePointInfoW, sz_description), 16);
        assert_eq!(std::mem::size_of::<StateMgrStatus>(), 12);
        assert_eq!(std::mem::offset_of!(StateMgrStatus, n_status), 0);
        assert_eq!(std::mem::offset_of!(StateMgrStatus, ll_sequence_number), 4);
    }

    #[test]
    fn native_failure_messages_map_common_status_codes() {
        let disabled = describe_native_failure(false, 0x8007_0422, 0);
        assert!(disabled.contains("服务可能已禁用"));
        assert!(disabled.contains("0x80070422"));
        assert!(describe_native_failure(false, 5, 0).contains("管理员权限"));
        let generic = describe_native_failure(false, 0x8004_23f2, 0);
        assert!(generic.contains("0x800423F2"));
        let fallback = describe_native_failure(false, 0, 1234);
        assert!(fallback.contains("0x000004D2") || fallback.contains("0x000004D2"));
    }

    #[test]
    fn restore_point_components_require_both_binaries() {
        let root = std::env::temp_dir().join(format!(
            "winshell-restore-components-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let system32 = root.join("System32");
        fs::create_dir_all(&system32).unwrap();
        assert!(!restore_point_components_available_at(&root));
        fs::write(system32.join("rstrui.exe"), b"fixture").unwrap();
        assert!(!restore_point_components_available_at(&root));
        fs::write(system32.join("srclient.dll"), b"fixture").unwrap();
        assert!(restore_point_components_available_at(&root));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn policy_disablesr_is_reported_only_when_nonzero() {
        assert!(policy_error_from_disablesr(Some(1)).is_some());
        assert!(policy_error_from_disablesr(Some(2)).is_some());
        assert!(policy_error_from_disablesr(Some(0)).is_none());
        assert!(policy_error_from_disablesr(None).is_none());
        assert!(
            policy_error_from_disablesr(Some(1))
                .unwrap()
                .contains("DisableSR=1")
        );
    }
}
