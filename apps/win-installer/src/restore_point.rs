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
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, FreeLibrary, GetLastError, HANDLE, HMODULE, HWND, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, OpenProcess, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE,
    STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::System::Variant::{VARIANT, VariantClear, VariantToInt64};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemContext, IWbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{BSTR, PCSTR, PCWSTR, PWSTR};

pub const RESTORE_POINT_HELPER_FLAG: &str = "--restore-point-helper";
const FREQUENCY_GUARD_FLAG: &str = "--restore-frequency-guard";

const WAIT_TIMEOUT_MS: u32 = 180_000;
const FREQUENCY_GUARD_TIMEOUT_MS: u32 = 300_000;
const MAX_RESTORE_POINTS: usize = 50;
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
type SrRemoveRestorePointFn = unsafe extern "system" fn(u32) -> u32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePointInfo {
    pub sequence_number: u32,
    pub description: String,
    pub warning: Option<String>,
    pub pruned_old_points: u32,
}

/// Called at process start to handle helper subcommands.
pub fn try_run_helper(args: &[String]) -> Option<i32> {
    if args.first().map(String::as_str) == Some(RESTORE_POINT_HELPER_FLAG) {
        if args.len() != 2 {
            return Some(2);
        }
        return Some(run_helper(&args[1]));
    }
    if args.first().map(String::as_str) == Some(FREQUENCY_GUARD_FLAG) {
        return Some(run_frequency_guard(&args[1..]));
    }
    None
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
    crate::takeover::helper_temp_dir().join(format!(
        "winshell-restore-{}-{nanos}.result",
        std::process::id()
    ))
}

/// Runs in the elevated helper process: creates the restore point through
/// `SRSetRestorePointW` and writes
/// `OK|seq|desc[|PRUNED|n][|WARN|warning]` or `ERR|msg`.
fn run_helper(result_path: &str) -> i32 {
    let path = Path::new(result_path);
    if result_path.trim().is_empty() || !crate::takeover::valid_helper_result_path(path) {
        return 2;
    }
    match create_restore_point_native() {
        Ok(info) => {
            let mut line = format!("OK|{}|{}", info.sequence_number, info.description);
            if info.pruned_old_points > 0 {
                line.push_str(&format!("|PRUNED|{}", info.pruned_old_points));
            }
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

/// Writes back the saved `SystemRestorePointCreationFrequency` value when the
/// elevated restore-point helper exits unexpectedly (for example when the
/// parent's timeout kills it). Runs in a separate elevated child process, so
/// it survives `TerminateProcess` on the helper. The marker is only restored
/// while the current value is still the `0` written by the helper, which makes
/// normal completion a harmless no-op.
fn run_frequency_guard(args: &[String]) -> i32 {
    if args.len() != 3 || !crate::takeover::process_is_elevated() {
        return 2;
    }
    let Ok(parent_pid) = args[0].parse::<u32>() else {
        return 2;
    };
    let had_value = match args[1].as_str() {
        "1" => true,
        "0" => false,
        _ => return 2,
    };
    let Ok(original) = args[2].parse::<u32>() else {
        return 2;
    };

    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) };
    let wait_result = match handle {
        Ok(process) => {
            let result = unsafe { WaitForSingleObject(process, FREQUENCY_GUARD_TIMEOUT_MS) };
            let _ = unsafe { CloseHandle(process) };
            result
        }
        Err(_) => {
            // Parent already exited (or cannot be opened): wait until the
            // helper's maximum lifetime has safely elapsed before restoring.
            std::thread::sleep(std::time::Duration::from_millis(
                FREQUENCY_GUARD_TIMEOUT_MS as u64,
            ));
            WAIT_TIMEOUT
        }
    };
    let _ = wait_result;
    restore_frequency_value_after_crash(had_value, original)
}

fn restore_frequency_value_after_crash(had_value: bool, original: u32) -> i32 {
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
        return 1;
    }
    let name = wide(FREQUENCY_VALUE_NAME);
    let mut value_type = REG_VALUE_TYPE(0);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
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
    // Only touch the value if it is still exactly the 0 written by the
    // helper; a friendly process may have restored or changed it already.
    if query != ERROR_SUCCESS || value_type != REG_DWORD || size < 4 || data != 0 {
        let _ = unsafe { RegCloseKey(key) };
        return 0;
    }
    let restore = if had_value {
        let bytes = original.to_le_bytes();
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_DWORD, Some(&bytes)) }
    } else {
        unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) }
    };
    let _ = unsafe { RegCloseKey(key) };
    if restore == ERROR_SUCCESS { 0 } else { 1 }
}

fn spawn_frequency_guard(had_value: bool, original: u32) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|err| win_locale::tr_format!("无法确定安装器路径：{err}"))?;
    let command = format!(
        "\"{}\" {FREQUENCY_GUARD_FLAG} {} {} {original}",
        exe.display(),
        std::process::id(),
        if had_value { 1 } else { 0 }
    );
    let mut command_w: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            None,
            Some(PWSTR(command_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            None,
            &startup,
            &mut process,
        )
    }
    .map_err(|err| win_locale::tr_format!("启动频率恢复守护进程失败：{err}"))?;
    let _ = unsafe { CloseHandle(process.hThread) };
    let _ = unsafe { CloseHandle(process.hProcess) };
    Ok(())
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

/// `SRSetRestorePointW` requires COM to be initialized on the calling thread.
/// Do not call `CoInitializeSecurity` here: on Windows 11 build 26300 calling
/// it (even with the documented `EOAC_DISABLE_AAA` settings) makes
/// `SRSetRestorePointW` return success with a sequence number while Windows
/// silently drops the restore point. Leaving COM at its default process
/// security while initializing the MTA commits the restore point correctly
/// (verified via Get-ComputerRestorePoint and the WMI SystemRestore class).
struct ComGuard;

impl ComGuard {
    fn initialize() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|err| {
                win_locale::tr_format!("初始化 COM 失败（SRSetRestorePointW 需要 COM）：{err}")
            })?;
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
            win_locale::tr_format!(
                "系统还原服务可能已禁用（0x{code:08X}），请确认系统盘已启用“系统保护”后重试"
            )
        }
        0x8007_0005 | 5 => win_locale::tr("未获得管理员权限，无法创建系统还原点").to_string(),
        0 => win_locale::tr(
            "SRSetRestorePointW 调用失败且未返回错误码，请确认系统盘已启用“系统保护”后重试",
        )
        .to_string(),
        _ => win_locale::tr_format!(
            "SRSetRestorePointW 返回错误码 0x{code:08X}，请确认系统盘已启用“系统保护”后重试"
        ),
    }
}

struct SrClient {
    module: HMODULE,
    set_restore_point: SrSetRestorePointWFn,
    remove_restore_point: Option<SrRemoveRestorePointFn>,
}

impl SrClient {
    fn load() -> Result<Self, String> {
        let name = wide("srclient.dll");
        let module = unsafe {
            LoadLibraryW(PCWSTR(name.as_ptr())).map_err(|err| {
                win_locale::tr_format!("无法加载 srclient.dll（系统还原组件不可用）：{err}")
            })?
        };
        let proc = unsafe { GetProcAddress(module, PCSTR(c"SRSetRestorePointW".as_ptr().cast())) };
        let Some(proc) = proc else {
            let _ = unsafe { FreeLibrary(module) };
            return Err(win_locale::tr("srclient.dll 缺少 SRSetRestorePointW 导出").to_string());
        };
        let set_restore_point: SrSetRestorePointWFn = unsafe { std::mem::transmute(proc) };
        let remove_proc =
            unsafe { GetProcAddress(module, PCSTR(c"SRRemoveRestorePoint".as_ptr().cast())) };
        let remove_restore_point: Option<SrRemoveRestorePointFn> =
            remove_proc.map(|remove| unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, SrRemoveRestorePointFn>(
                    remove,
                )
            });
        Ok(Self {
            module,
            set_restore_point,
            remove_restore_point,
        })
    }

    /// Lists all restore-point sequence numbers via the documented WMI
    /// `SystemRestore` class in `root\default`.
    fn enumerate_restore_points(&self) -> Result<Vec<u32>, String> {
        let locator: IWbemLocator =
            unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
                .map_err(|err| win_locale::tr_format!("初始化 WMI 定位器失败：{err}"))?;
        let empty = BSTR::new();
        let services = unsafe {
            locator.ConnectServer(
                &BSTR::from(r"ROOT\DEFAULT"),
                &empty,
                &empty,
                &empty,
                0,
                &empty,
                None::<&IWbemContext>,
            )
        }
        .map_err(|err| win_locale::tr_format!("连接 WMI root\\default 失败：{err}"))?;
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let enumerator = unsafe {
            services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from("SELECT SequenceNumber FROM SystemRestore"),
                flags,
                None::<&IWbemContext>,
            )
        }
        .map_err(|err| win_locale::tr_format!("查询系统还原点失败：{err}"))?;
        let mut sequence_numbers = Vec::new();
        loop {
            let mut objects: [Option<IWbemClassObject>; 1] = [None];
            let mut returned = 0u32;
            let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objects, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            if let Some(object) = objects[0].take() {
                let mut value = VARIANT::default();
                let got = unsafe {
                    object.Get(
                        PCWSTR(wide("SequenceNumber").as_ptr()),
                        0,
                        &mut value,
                        None,
                        None,
                    )
                };
                if got.is_ok() {
                    let sequence = unsafe { VariantToInt64(&value) }.unwrap_or(-1);
                    let _ = unsafe { VariantClear(&mut value) };
                    if sequence > 0 && sequence <= u32::MAX as i64 {
                        sequence_numbers.push(sequence as u32);
                    }
                } else {
                    let _ = unsafe { VariantClear(&mut value) };
                }
            }
        }
        let _ = enumerator;
        let _ = services;
        Ok(sequence_numbers)
    }

    fn remove_restore_point(&self, sequence_number: u32) -> Result<(), String> {
        let Some(remove) = self.remove_restore_point else {
            return Err(win_locale::tr("srclient.dll 缺少 SRRemoveRestorePoint 导出").to_string());
        };
        let rc = unsafe { remove(sequence_number) };
        if rc == 0 {
            Ok(())
        } else {
            Err(win_locale::tr_format!(
                "删除还原点 #{} 失败（错误码 {}）",
                sequence_number,
                rc
            ))
        }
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
            return Err(win_locale::tr_format!(
                "无法打开系统还原注册表项（错误码 {}）",
                rc.0
            ));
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
            // Start the watchdog BEFORE writing 0: it is a separate elevated
            // child process that restores the original value if this helper is
            // terminated/times out before reaching FrequencyValue::restore().
            if let Err(err) = spawn_frequency_guard(had_value, original) {
                let _ = unsafe { RegCloseKey(key) };
                return Err(win_locale::tr_format!(
                    "未修改 SystemRestorePointCreationFrequency：{err}"
                ));
            }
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

/// Keeps at most `limit` restore points by removing the oldest ones after a
/// new point has been created. The newly created point is never removed.
fn prune_old_restore_points(
    sr: &SrClient,
    limit: usize,
    created_sequence: u32,
) -> Result<u32, String> {
    let mut points = sr.enumerate_restore_points()?;
    points.sort_unstable();
    points.dedup();
    let includes_created = points.contains(&created_sequence);
    let mut effective_count = points.len() + usize::from(!includes_created);
    let mut removed = 0u32;
    let mut failures = Vec::new();
    while effective_count > limit {
        let Some(oldest) = points
            .iter()
            .copied()
            .find(|sequence| *sequence != created_sequence)
        else {
            break;
        };
        points.retain(|sequence| *sequence != oldest);
        match sr.remove_restore_point(oldest) {
            Ok(()) => {
                removed += 1;
                effective_count = effective_count.saturating_sub(1);
            }
            Err(err) => failures.push(err),
        }
        if points.is_empty() && failures.len() > 10 {
            break;
        }
    }
    if failures.is_empty() {
        Ok(removed)
    } else {
        Err(win_locale::tr_format!(
            "已删除 {} 个旧还原点，但{}",
            removed,
            failures.join("；")
        ))
    }
}

fn append_warning(warning: &mut Option<String>, message: String) {
    *warning = Some(match warning.take() {
        Some(existing) => format!("{existing}；{message}"),
        None => message,
    });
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
            let message = match warning.take() {
                Some(existing) => {
                    win_locale::tr_format!("{existing}；结束还原点事务提示：{end_message}")
                }
                None => {
                    win_locale::tr_format!("还原点已创建，但结束还原点事务时提示：{end_message}")
                }
            };
            append_warning(&mut warning, message);
        }
    }

    if let Some(frequency) = frequency.as_mut()
        && let Err(err) = frequency.restore()
    {
        append_warning(
            &mut warning,
            win_locale::tr_format!("恢复 SystemRestorePointCreationFrequency 注册表值失败：{err}"),
        );
    }

    if !ok || n_status != 0 || sequence <= 0 {
        let mut message = describe_native_failure(ok, n_status, last_error);
        if let Some(warning) = warning {
            message.push_str(&win_locale::tr_format!("（另：{warning}）"));
        }
        return Err(message);
    }

    let created_sequence = sequence as u32;
    let mut pruned_old_points = 0u32;
    match prune_old_restore_points(&sr, MAX_RESTORE_POINTS, created_sequence) {
        Ok(removed) => pruned_old_points = removed,
        Err(err) => append_warning(
            &mut warning,
            win_locale::tr_format!(
                "创建还原点成功，但清理旧还原点未完全成功（上限 {} 个）：{err}",
                MAX_RESTORE_POINTS
            ),
        ),
    }

    Ok(RestorePointInfo {
        sequence_number: created_sequence,
        description,
        warning,
        pruned_old_points,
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
        let mut parts = rest.splitn(3, '|');
        let Some(sequence_text) = parts.next() else {
            return Err(
                win_locale::tr("创建系统还原点失败：提权辅助进程返回的结果格式无效").to_string(),
            );
        };
        let Some(description) = parts.next() else {
            return Err(
                win_locale::tr("创建系统还原点失败：提权辅助进程返回的结果格式无效").to_string(),
            );
        };
        let sequence_number = sequence_text
            .parse::<u32>()
            .map_err(|_| win_locale::tr("创建系统还原点失败：还原点序列号格式无效").to_string())?;
        let mut pruned_old_points = 0u32;
        let mut warning = None;
        let mut tail = parts.next().unwrap_or("");
        while !tail.is_empty() {
            if let Some(rest) = tail.strip_prefix("PRUNED|") {
                let (value, remainder) = rest.split_once('|').unwrap_or((rest, ""));
                pruned_old_points = value.parse::<u32>().unwrap_or(0);
                tail = remainder;
            } else if let Some(rest) = tail.strip_prefix("WARN|") {
                if !rest.is_empty() {
                    warning = Some(rest.to_string());
                }
                break;
            } else {
                break;
            }
        }
        return Ok(RestorePointInfo {
            sequence_number,
            description: description.to_string(),
            warning,
            pruned_old_points,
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
        return Err(win_locale::tr_format!("创建系统还原点失败：{reason}"));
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
            return Err(win_locale::tr(
                "未获得管理员权限（已取消用户账户控制授权），请重新运行并选择“是”以创建系统还原点",
            )
            .to_string());
        }
        return Err(win_locale::tr_format!(
            "启动管理员还原点辅助进程失败：{err}"
        ));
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
            "创建系统还原点超时（{} 秒）",
            WAIT_TIMEOUT_MS / 1000
        ));
    }
    if wait != WAIT_OBJECT_0 {
        let _ = fs::remove_file(&result_path);
        return Err(win_locale::tr("等待管理员还原点辅助进程失败").to_string());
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
        assert_eq!(info.pruned_old_points, 0);

        let info = parse_helper_result("OK|8|desc|PRUNED|3|WARN|cleanup warning\n").unwrap();
        assert_eq!(info.sequence_number, 8);
        assert_eq!(info.pruned_old_points, 3);
        assert_eq!(info.warning.as_deref(), Some("cleanup warning"));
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
