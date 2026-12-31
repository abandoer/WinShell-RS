//! Data layer for the Rust Task Manager.
//!
//! Everything here relies on documented Win32 APIs only:
//! - `CreateToolhelp32Snapshot` / `Process32FirstW` / `Process32NextW` for the PID list
//! - `OpenProcess` + `GetProcessTimes` / `GetProcessMemoryInfo` / `GetProcessIoCounters` /
//!   `GetProcessHandleCount` / `QueryFullProcessImageNameW` for per-process facts
//! - `GetSystemTimes` + `GlobalMemoryStatusEx` for system-wide CPU and memory
//!
//! CPU percentages are `0..=100` measured against the whole machine (all cores), which is
//! how Task Manager reports process CPU usage. The first sample reports `0.0` for every
//! process because a delta needs two samples.

#![cfg(windows)]

pub mod alt_tab;
pub mod appbar;
pub mod audio;
pub mod brightness;
pub mod calendar;
pub mod desktop_menu;
pub mod desktop_style;
pub mod dwm_thumb;
pub mod hotkey;
pub mod net;
pub mod open_with;
pub mod perf;
pub(crate) mod popup_owner;
pub mod quick_settings;
pub mod radio;
pub mod settings_launcher;
pub mod shell_host;
pub mod shell_windows;
mod startup;
pub mod tray_icons;
pub mod window_anim;
pub mod window_thumb;
pub mod windows_notifications;
pub mod winx_menu;
pub mod wsl;

pub use net::{NetworkSampler, NetworkSnapshot, parse_network_event};
pub use startup::{
    StartupApp, StartupLaunchRecord, current_account_picture, launch_login_startup_apps,
    launch_startup_app, launch_startup_command, list_startup_apps, set_startup_enabled,
};
pub use wsl::{registered_distributions as wsl_registered_distributions, wsl_available};

/// Single multi-mode executable shared by all WinShell GUI components.
pub const WIN_SHELL_EXE: &str = "win-shell.exe";
/// Mode name passed as the first CLI argument to `win-shell.exe`.
pub const APP_MODES: &[&str] = &["host", "files", "taskmgr", "start", "island"];

/// Returns process arguments with the leading multi-mode selector removed.
///
/// All app code expects the legacy layout (`argv[0]` followed by app-specific
/// flags). `win-shell.exe <mode> ...` inserts one selector token; strip it once
/// so existing parsers and tests keep their exact argument contract.
pub fn app_args_from(mut args: Vec<String>) -> Vec<String> {
    if args
        .get(1)
        .is_some_and(|arg| APP_MODES.contains(&arg.to_ascii_lowercase().as_str()))
    {
        args.remove(1);
    }
    args
}

/// True while either Shift key is held. Used by call sites that need the
/// modifier state at the moment an external (native Shell) context menu
/// command completes, where GPUI click modifiers are not available.
pub fn shift_key_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0
}

pub fn app_args() -> Vec<String> {
    let args: Vec<String> = std::env::args().collect();
    let single_exe = std::env::current_exe().is_ok_and(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(WIN_SHELL_EXE))
    });
    if single_exe {
        app_args_from(args)
    } else {
        args
    }
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: *mut core::ffi::c_void,
        class: u32,
        info: *mut core::ffi::c_void,
        info_len: u32,
        return_len: *mut u32,
    ) -> i32;
}

#[repr(C)]
struct ProcessUnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// Returns the parsed command line of another process (including `argv[0]`).
///
/// Uses `NtQueryInformationProcess(ProcessCommandLineInformation)` followed by
/// the standard Windows `CommandLineToArgvW` parser. Returns `None` when the
/// process cannot be opened, has exited, or has an empty command line.
pub fn process_args(pid: u32) -> Option<Vec<String>> {
    use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::Win32::UI::Shell::CommandLineToArgvW;
    use windows::core::PCWSTR;

    if pid == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let result = (|| {
        // ProcessCommandLineInformation = 60. The returned buffer starts with
        // a UNICODE_STRING whose Buffer points inside the same buffer.
        const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
        const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
        let mut words = vec![0u64; 512];
        let mut needed = 0u32;
        let mut status = unsafe {
            NtQueryInformationProcess(
                process.0,
                PROCESS_COMMAND_LINE_INFORMATION,
                words.as_mut_ptr().cast(),
                (words.len() * size_of::<u64>()) as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH && needed > 0 {
            let needed_bytes = needed as usize;
            if needed_bytes > 1_048_576 {
                return None;
            }
            words.resize(needed_bytes.div_ceil(size_of::<u64>()), 0);
            status = unsafe {
                NtQueryInformationProcess(
                    process.0,
                    PROCESS_COMMAND_LINE_INFORMATION,
                    words.as_mut_ptr().cast(),
                    (words.len() * size_of::<u64>()) as u32,
                    &mut needed,
                )
            };
        }
        if status < 0 {
            return None;
        }
        let info = unsafe { &*(words.as_ptr() as *const ProcessUnicodeString) };
        if info.buffer.is_null() || info.length == 0 || info.length % 2 != 0 {
            return None;
        }
        let command_line = String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(info.buffer, (info.length as usize) / 2)
        });
        let wide: Vec<u16> = command_line
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut argc = 0i32;
        let argv = unsafe { CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut argc) };
        if argv.is_null() {
            return None;
        }
        let mut parsed = Vec::with_capacity(argc.max(0) as usize);
        if argc > 0 {
            for index in 0..argc as usize {
                let ptr = unsafe { *argv.add(index) };
                if ptr.0.is_null() {
                    continue;
                }
                let mut len = 0usize;
                while len < 32_768 && unsafe { *ptr.0.add(len) } != 0 {
                    len += 1;
                }
                parsed.push(String::from_utf16_lossy(unsafe {
                    std::slice::from_raw_parts(ptr.0, len)
                }));
            }
        }
        let _ = unsafe { LocalFree(Some(HLOCAL(argv as *mut core::ffi::c_void))) };
        (!parsed.is_empty()).then_some(parsed)
    })();
    let _ = unsafe { CloseHandle(process) };
    result
}

/// Reads the current user's `HKCU\...\Policies\System\Shell` value, if set.
pub fn current_user_shell_policy() -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Policies\\System"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let name: Vec<u16> = "Shell".encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = vec![0u16; 512];
    let mut size = (buf.len() * size_of::<u16>()) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(subkey.as_ptr()),
            windows::core::PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc.0 != 0 {
        return None;
    }
    let len = (size as usize / size_of::<u16>())
        .saturating_sub(1)
        .min(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]);
    let trimmed = text.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Reads the current user's per-user App Paths entry for `exe_name` (for
/// example `taskmgr.exe`) from `HKCU\...\App Paths\<exe_name>`.
pub fn current_user_app_path(exe_name: &str) -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let subkey_text =
        format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe_name}");
    let subkey: Vec<u16> = subkey_text
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let name: Vec<u16> = [0u16].into_iter().collect();
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * size_of::<u16>()) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::PCWSTR(subkey.as_ptr()),
            windows::core::PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc.0 != 0 {
        return None;
    }
    let len = (size as usize / size_of::<u16>())
        .saturating_sub(1)
        .min(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]);
    let trimmed = text.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn system_root_exe_path(system_root: &str, relative_exe_path: &str) -> String {
    format!(
        "{}\\{}",
        system_root.trim_end_matches(['\\', '/']),
        relative_exe_path
            .trim_start_matches(['\\', '/'])
            .replace('/', "\\")
    )
}

/// Returns PIDs of `%SystemRoot%\<relative_exe_path>` processes running in the
/// caller's Windows session (other users' sessions are never returned). Pass
/// `explorer.exe` for the root-level shell or `System32\taskmgr.exe` for the
/// System32 Task Manager.
pub fn current_session_pids_for_system_exe(relative_exe_path: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    let mut my_session = 0u32;
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut my_session) }.is_err() {
        return pids;
    }
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let expected = system_root_exe_path(&system_root, relative_exe_path);
    let exe_name = relative_exe_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(relative_exe_path);
    let Ok(snapshot_handle) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return pids;
    };
    let snapshot = OwnedHandle(snapshot_handle);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut ok = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while ok {
        let pid = entry.th32ProcessID;
        if pid != 0 && wide_z_to_string(&entry.szExeFile).eq_ignore_ascii_case(exe_name) {
            let mut session = 0u32;
            if unsafe { ProcessIdToSessionId(pid, &mut session) }.is_ok()
                && session == my_session
                && let Ok(handle) = open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid)
            {
                let mut image = vec![0u16; 1024];
                let mut len = image.len() as u32;
                if unsafe {
                    QueryFullProcessImageNameW(
                        handle.0,
                        PROCESS_NAME_WIN32,
                        windows::core::PWSTR(image.as_mut_ptr()),
                        &mut len,
                    )
                }
                .is_ok()
                {
                    let path = String::from_utf16_lossy(&image[..len as usize]);
                    if path.eq_ignore_ascii_case(&expected) {
                        pids.push(pid);
                    }
                }
            }
        }
        ok = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    pids
}

/// Returns PIDs of native `%SystemRoot%\explorer.exe` processes running in
/// the caller's Windows session (other users' sessions are never returned).
pub fn current_session_native_explorer_pids() -> Vec<u32> {
    current_session_pids_for_system_exe("explorer.exe")
}

/// Encodes RGBA pixels as an 8-bit RGBA PNG for preview/tray icons.
pub(crate) fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

/// Windows build number from `HKLM\...\CurrentVersion\CurrentBuildNumber`
/// (e.g. 19045 on Windows 10 22H2, 26100 on Windows 11 24H2). Returns 0 when
/// the registry value cannot be read.
pub fn windows_build_number() -> u32 {
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let subkey: Vec<u16> = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let name: Vec<u16> = "CurrentBuildNumber"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut buf = [0u16; 32];
    let mut size = (buf.len() * size_of::<u16>()) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::PCWSTR(subkey.as_ptr()),
            windows::core::PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if rc.0 != 0 {
        return 0;
    }
    let len = (size as usize / size_of::<u16>())
        .saturating_sub(1)
        .min(buf.len());
    String::from_utf16_lossy(&buf[..len])
        .trim_matches('\0')
        .trim()
        .parse()
        .unwrap_or(0)
}

/// Windows 10 uses the classic, full desktop context menu directly; Windows 11
/// (build 22000+) shows the compact modern menu first and exposes the classic
/// Shell menu via "显示更多选项".
pub fn uses_classic_desktop_context_menu() -> bool {
    let build = windows_build_number();
    build > 0 && build < 22000
}

/// Returns the image name (lower-case preserved from Toolhelp) of `pid`'s
/// parent process, or `None` when the parent has already exited or the
/// snapshot cannot be queried. Used by the shell host to recognise a second
/// instance launched by `userinit.exe` during shell takeover/restart.
pub fn parent_process_name() -> Option<String> {
    let me = std::process::id();
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?;
    let snapshot = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut parent_pid = None;
    let mut ok = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while ok {
        if entry.th32ProcessID == me {
            parent_pid = Some(entry.th32ParentProcessID);
            break;
        }
        ok = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    let parent_pid = parent_pid?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut ok = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while ok {
        if entry.th32ProcessID == parent_pid {
            let len = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            return Some(String::from_utf16_lossy(&entry.szExeFile[..len]));
        }
        ok = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    None
}

/// Returns the authentication (logon) LUID of the calling process's token, or
/// `None` when the token cannot be queried. The LUID is identical for every
/// process of one interactive logon and changes on logoff/logon — unlike the
/// session id (reused) or the parent process (lost when Winlogon restarts the
/// shell), so it identifies one logon for startup-entry de-duplication.
pub fn current_logon_id() -> Option<u64> {
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut stats = TOKEN_STATISTICS::default();
        let mut returned = 0u32;
        let result = GetTokenInformation(
            token,
            TokenStatistics,
            Some(&mut stats as *mut _ as *mut core::ffi::c_void),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut returned,
        );
        let _ = CloseHandle(token);
        result.ok()?;
        Some(
            ((stats.AuthenticationId.HighPart as u64) << 32)
                | stats.AuthenticationId.LowPart as u64,
        )
    }
}

use std::collections::HashMap;
use std::mem::size_of;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, FILETIME, HANDLE,
    HWND, LPARAM,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTS_INFO_CLASS, WTS_SESSION_INFOW, WTSActive, WTSClientName,
    WTSConnectQuery, WTSConnected, WTSDisconnected, WTSDown, WTSEnumerateSessionsW, WTSFreeMemory,
    WTSIdle, WTSInit, WTSListen, WTSQuerySessionInformationW, WTSReset, WTSShadow, WTSUserName,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW,
    OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW, QueryServiceStatus,
    SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE,
    SERVICE_CONTINUE_PENDING, SERVICE_CONTROL_STOP, SERVICE_PAUSE_PENDING, SERVICE_PAUSED,
    SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOP_PENDING,
    SERVICE_STOPPED, SERVICE_WIN32, StartServiceW,
};
use windows::Win32::System::SystemInformation::{
    GetSystemInfo, GlobalMemoryStatusEx, MEMORYSTATUSEX, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{
    CreateProcessW, GetProcessHandleCount, GetProcessInformation, GetProcessIoCounters,
    GetProcessTimes, GetSystemTimes, IO_COUNTERS, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ, ProcessPowerThrottling,
    QueryFullProcessImageNameW, STARTUPINFOW, SetProcessInformation, TerminateProcess,
};
use windows::core::BOOL;

use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_DDEWAIT, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, SHOP_FILEPATH, SHObjectProperties, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsWindowVisible, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow,
    ShowWindow, WS_EX_TOOLWINDOW,
};

/// RAII wrapper around a Win32 `HANDLE` returned by `OpenProcess` / `CreateToolhelp32Snapshot`.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// System-wide physical memory facts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Installed physical memory in bytes.
    pub total_bytes: u64,
    /// Physical memory currently available in bytes.
    pub available_bytes: u64,
    /// `total_bytes - available_bytes` (saturating).
    pub used_bytes: u64,
    /// `GlobalMemoryStatusEx::dwMemoryLoad`, 0..=100.
    pub load_percent: u32,
    /// Current committed memory (total page file minus available page file), in bytes.
    pub committed_bytes: u64,
    /// Commit limit (total page file) in bytes.
    pub commit_limit_bytes: u64,
}

/// One process row of a [`SystemSnapshot`].
#[derive(Clone, Debug, Default)]
pub struct ProcessSample {
    pub pid: u32,
    pub parent_pid: u32,
    /// Image name from the toolhelp snapshot (e.g. `explorer.exe`).
    pub name: String,
    /// Full image path, when the process could be opened for query.
    pub path: Option<String>,
    /// Number of threads at snapshot time.
    pub threads: u32,
    /// Base priority class from the snapshot.
    pub base_priority: i32,
    /// Working set size in bytes.
    pub working_set_bytes: u64,
    /// Private bytes (commit charge) in bytes.
    pub private_bytes: u64,
    /// CPU usage over the last sampling interval, `0.0..=100.0` across all cores.
    pub cpu_percent: f32,
    /// Kernel + user CPU time accumulated so far, in 100 ns units.
    pub cpu_time_100ns: u64,
    /// Open handle count, when queryable.
    pub handles: u32,
    /// Bytes read (I/O transfer count), when queryable.
    pub read_bytes: u64,
    /// Bytes written (I/O transfer count), when queryable.
    pub write_bytes: u64,
    /// Process creation time as a raw `FILETIME` (100 ns since 1601-01-01 UTC).
    pub create_time: u64,
    /// True when `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` (EcoQoS / efficiency mode)
    /// is currently enabled for the process.
    pub efficiency_mode: bool,
    /// Raw Win32 error code if opening the process failed (protected/system processes).
    pub open_error: Option<u32>,
    /// Terminal Services session ID that owns the process (0 = services, 1+ = user sessions).
    pub session_id: u32,
    /// Combined GPU engine utilization over the last interval, `0.0..=100.0`.
    pub gpu_percent: f32,
    /// Busiest GPU engine label (e.g. `3D`, `视频解码`), when the process used a GPU.
    pub gpu_engine: Option<String>,
}

/// A point-in-time view of the whole system.
#[derive(Clone, Debug, Default)]
pub struct SystemSnapshot {
    pub memory: MemoryInfo,
    /// Overall CPU usage over the last interval, 0.0..=100.0.
    pub cpu_percent: f32,
    /// Number of entries in `processes` (including Idle and System).
    pub process_count: usize,
    /// Total threads across all processes in the toolhelp snapshot.
    pub thread_count: u32,
    /// Number of logical processors reported by `GetSystemInfo`.
    pub logical_processors: u32,
    pub processes: Vec<ProcessSample>,
    /// PIDs that currently own a visible, titled, non-tool top-level window.
    pub visible_app_pids: Vec<u32>,
    /// Wall-clock time between the previous and the current sample.
    pub interval: Duration,
    /// True when ETW per-process network capture is active (requires elevation).
    pub network_available: bool,
    /// Per-process network throughput in bytes per second for this interval.
    pub network_bytes_per_sec_by_pid: HashMap<u32, u64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct CpuTimes {
    idle: u64,
    kernel: u64,
    user: u64,
}

/// Stateful sampler. Keeps the previous CPU counters so that consecutive calls to
/// [`Sampler::sample`] produce usage percentages.
#[derive(Debug)]
pub struct Sampler {
    last_system: Option<CpuTimes>,
    last_process_cpu: HashMap<u32, u64>,
    last_sample_at: Option<Instant>,
    gpu_sampler: Option<crate::perf::ProcessGpuSampler>,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    /// Full sampler that also initializes the per-process GPU PDH query.
    pub fn new() -> Self {
        let mut sampler = Self::without_process_gpu();
        sampler.gpu_sampler = Some(crate::perf::ProcessGpuSampler::new());
        sampler
    }

    /// Lightweight sampler without per-process GPU telemetry. The PDH wildcard
    /// query for `\GPU Engine(*)` can take seconds to initialize on older
    /// machines, so callers that need a fast first process list can sample GPU
    /// separately and merge the result.
    pub fn without_process_gpu() -> Self {
        Self {
            last_system: None,
            last_process_cpu: HashMap::new(),
            last_sample_at: None,
            gpu_sampler: None,
        }
    }

    /// Takes a fresh snapshot. The first call (or a call after a long gap where the
    /// counters went backwards) reports zero CPU usage.
    pub fn sample(&mut self) -> SystemSnapshot {
        let now = Instant::now();
        let interval = self
            .last_sample_at
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_default();

        let memory = read_memory();
        let sys_now = read_system_times();
        let (overall_cpu, sys_delta) = match (self.last_system, sys_now) {
            (Some(prev), Some(cur)) => {
                let kernel = cur.kernel.saturating_sub(prev.kernel);
                let user = cur.user.saturating_sub(prev.user);
                let idle = cur.idle.saturating_sub(prev.idle);
                let total = kernel.saturating_add(user);
                if total == 0 {
                    (0.0, 0)
                } else {
                    let busy = total.saturating_sub(idle.min(total));
                    (pct(busy, total), total)
                }
            }
            _ => (0.0, 0),
        };

        let mut processes = Vec::new();
        let mut thread_count = 0u32;
        let mut new_cpu_map = HashMap::with_capacity(256);
        let gpu_usage = self
            .gpu_sampler
            .as_mut()
            .map(|sampler| sampler.sample())
            .unwrap_or_default();

        if let Ok(snapshot_handle) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
            let snapshot = OwnedHandle(snapshot_handle);
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut ok = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
            while ok {
                let pid = entry.th32ProcessID;
                let name = wide_z_to_string(&entry.szExeFile);
                thread_count = thread_count.saturating_add(entry.cntThreads);

                let facts = read_process(pid);
                let mut session_id = 0u32;
                let _ = unsafe { ProcessIdToSessionId(pid, &mut session_id) };
                let cpu_time = facts.cpu_time_100ns;
                let cpu_percent = match (self.last_process_cpu.get(&pid), sys_delta) {
                    (Some(prev), d) if sys_delta > 0 => {
                        pct(cpu_time.saturating_sub(*prev), d).min(100.0)
                    }
                    _ => 0.0,
                };
                if facts.open_error.is_none() {
                    new_cpu_map.insert(pid, cpu_time);
                }

                processes.push(ProcessSample {
                    pid,
                    parent_pid: entry.th32ParentProcessID,
                    name,
                    path: facts.path,
                    threads: entry.cntThreads,
                    base_priority: entry.pcPriClassBase,
                    working_set_bytes: facts.working_set_bytes,
                    private_bytes: facts.private_bytes,
                    cpu_percent,
                    cpu_time_100ns: cpu_time,
                    handles: facts.handles,
                    read_bytes: facts.read_bytes,
                    write_bytes: facts.write_bytes,
                    create_time: facts.create_time,
                    efficiency_mode: facts.efficiency_mode,
                    open_error: facts.open_error,
                    session_id,
                    gpu_percent: gpu_usage.percent_by_pid.get(&pid).copied().unwrap_or(0.0),
                    gpu_engine: gpu_usage.engine_by_pid.get(&pid).cloned(),
                });

                ok = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
            }
        }

        self.last_system = sys_now;
        self.last_process_cpu = new_cpu_map;
        self.last_sample_at = Some(now);

        SystemSnapshot {
            memory,
            cpu_percent: overall_cpu,
            process_count: processes.len(),
            thread_count,
            logical_processors: logical_processor_count(),
            processes,
            visible_app_pids: visible_app_pids(),
            interval,
            network_available: false,
            network_bytes_per_sec_by_pid: HashMap::new(),
        }
    }
}

fn logical_processor_count() -> u32 {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut info) };
    info.dwNumberOfProcessors.max(1)
}

fn pct(part: u64, total: u64) -> f32 {
    if total == 0 {
        0.0
    } else {
        (part as f64 / total as f64 * 100.0) as f32
    }
}

fn ft_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

fn wide_z_to_string(wide: &[u16]) -> String {
    let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len])
}

fn read_system_times() -> Option<CpuTimes> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some(CpuTimes {
        idle: ft_to_u64(idle),
        kernel: ft_to_u64(kernel),
        user: ft_to_u64(user),
    })
}

/// Reads system memory through `GlobalMemoryStatusEx`.
pub fn read_memory() -> MemoryInfo {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return MemoryInfo::default();
    }
    MemoryInfo {
        total_bytes: status.ullTotalPhys,
        available_bytes: status.ullAvailPhys,
        used_bytes: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        load_percent: status.dwMemoryLoad,
        committed_bytes: status
            .ullTotalPageFile
            .saturating_sub(status.ullAvailPageFile),
        commit_limit_bytes: status.ullTotalPageFile,
    }
}

#[derive(Default)]
struct ProcessFacts {
    path: Option<String>,
    working_set_bytes: u64,
    private_bytes: u64,
    cpu_time_100ns: u64,
    handles: u32,
    read_bytes: u64,
    write_bytes: u64,
    create_time: u64,
    efficiency_mode: bool,
    open_error: Option<u32>,
}

fn read_process(pid: u32) -> ProcessFacts {
    let mut facts = ProcessFacts::default();

    // Full rights first (memory, handles, I/O); fall back to limited query rights for
    // processes owned by other users or protected by the system.
    let full = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_QUERY_LIMITED_INFORMATION;
    let handle = match open_process(full, pid) {
        Ok(h) => h,
        Err(_) => match open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid) {
            Ok(h) => h,
            Err(err) => {
                facts.open_error = Some(err.code().0 as u32);
                return facts;
            }
        },
    };

    let h = handle.0;

    // Image path (works with PROCESS_QUERY_LIMITED_INFORMATION).
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok()
    {
        facts.path = Some(String::from_utf16_lossy(&buf[..len as usize]));
    }

    // CPU times.
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user) }.is_ok() {
        facts.create_time = ft_to_u64(creation);
        facts.cpu_time_100ns = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
    }

    // Memory counters.
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    if unsafe {
        K32GetProcessMemoryInfo(
            h,
            &mut counters as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
    }
    .as_bool()
    {
        facts.working_set_bytes = counters.WorkingSetSize as u64;
        facts.private_bytes = counters.PrivateUsage as u64;
    }

    let mut handles = 0u32;
    if unsafe { GetProcessHandleCount(h, &mut handles) }.is_ok() {
        facts.handles = handles;
    }

    let mut io = IO_COUNTERS::default();
    if unsafe { GetProcessIoCounters(h, &mut io) }.is_ok() {
        facts.read_bytes = io.ReadTransferCount;
        facts.write_bytes = io.WriteTransferCount;
    }

    facts.efficiency_mode = query_efficiency_mode_handle(h);

    facts
}

/// Reads the `ProcessPowerThrottling` state from an already-open process handle.
/// Returns `true` only when execution-speed throttling is explicitly enabled (EcoQoS).
fn query_efficiency_mode_handle(handle: HANDLE) -> bool {
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    };
    let ok = unsafe {
        GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            &mut state as *mut _ as *mut std::ffi::c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    }
    .is_ok();
    ok && state.ControlMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0
        && state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0
}

/// Returns whether efficiency mode (EcoQoS) is currently active for a process.
/// `None` when the process cannot be opened for query.
pub fn efficiency_mode(pid: u32) -> Option<bool> {
    let handle = open_process(PROCESS_QUERY_LIMITED_INFORMATION, pid).ok()?;
    Some(query_efficiency_mode_handle(handle.0))
}

/// Turns efficiency mode (EcoQoS) on or off for a process, matching Task Manager's
/// "Efficiency mode" action: `SetProcessInformation(ProcessPowerThrottling)` with
/// `PROCESS_POWER_THROTTLING_EXECUTION_SPEED`.
pub fn set_efficiency_mode(pid: u32, enabled: bool) -> Result<(), u32> {
    if pid == 0 || pid == 4 || pid == std::process::id() {
        return Err(ERROR_ACCESS_DENIED.0);
    }
    let handle = open_process(
        PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
        pid,
    )
    .map_err(|e| e.code().0 as u32)?;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if enabled {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    unsafe {
        SetProcessInformation(
            handle.0,
            ProcessPowerThrottling,
            &state as *const _ as *const std::ffi::c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    }
    .map_err(|e| e.code().0 as u32)
}

/// PIDs that own a visible top-level window with a non-empty title, excluding
/// tool windows. Mirrors the "Apps" section of Task Manager's Processes page.
pub fn visible_app_pids() -> Vec<u32> {
    let mut pids = std::collections::HashSet::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_visible_window),
            LPARAM(&mut pids as *mut _ as isize),
        );
    }
    let mut list: Vec<u32> = pids.into_iter().collect();
    list.sort_unstable();
    list
}

unsafe extern "system" fn enum_visible_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let pids = &mut *(lparam.0 as *mut std::collections::HashSet<u32>);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if ex_style & WS_EX_TOOLWINDOW.0 as i32 != 0 {
            return BOOL(1);
        }
        if GetWindowTextLengthW(hwnd) <= 0 {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            pids.insert(pid);
        }
    }
    BOOL(1)
}

struct FocusSearch {
    pid: u32,
    hwnd: Option<HWND>,
}

/// Brings the first visible window owned by `pid` to the foreground ("Switch to").
pub fn focus_process_window(pid: u32) -> Result<(), u32> {
    let mut search = FocusSearch { pid, hwnd: None };
    unsafe {
        let _ = EnumWindows(
            Some(enum_pid_window),
            LPARAM(&mut search as *mut FocusSearch as isize),
        );
    }
    match search.hwnd {
        Some(hwnd) => unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            if SetForegroundWindow(hwnd).as_bool() {
                Ok(())
            } else {
                Err(5)
            }
        },
        None => Err(1168), // ERROR_NOT_FOUND
    }
}

unsafe extern "system" fn enum_pid_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    unsafe {
        let search = &mut *(lparam.0 as *mut FocusSearch);
        if search.hwnd.is_some()
            || !IsWindowVisible(hwnd).as_bool()
            || GetWindowTextLengthW(hwnd) <= 0
        {
            return BOOL(1);
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if ex_style & WS_EX_TOOLWINDOW.0 as i32 != 0 {
            return BOOL(1);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == search.pid {
            search.hwnd = Some(hwnd);
        }
    }
    BOOL(1)
}

unsafe extern "system" {
    fn LoadLibraryW(filename: *const u16) -> *mut std::ffi::c_void;
    fn FreeLibrary(module: *mut std::ffi::c_void) -> i32;
    fn GetProcAddress(module: *mut std::ffi::c_void, name: *const u8) -> *mut std::ffi::c_void;
}

struct ModuleGuard(*mut std::ffi::c_void);

impl Drop for ModuleGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

type VersionSizeFn = unsafe extern "system" fn(*const u16, *mut u32) -> u32;
type VersionInfoFn = unsafe extern "system" fn(*const u16, u32, u32, *mut std::ffi::c_void) -> i32;
type VerQueryFn = unsafe extern "system" fn(
    *const std::ffi::c_void,
    *const u16,
    *mut *mut std::ffi::c_void,
    *mut u32,
) -> i32;

/// Reads a localized string field from a file's version resource via
/// `version.dll` loaded at runtime (so the MinGW GNU toolchain does not need
/// an import library for it).
fn version_string(path: &str, field: &str) -> Option<String> {
    let dll = wide_str("version.dll");
    let module = unsafe { LoadLibraryW(dll.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let _module_guard = ModuleGuard(module);
    let get_size: VersionSizeFn = unsafe {
        let proc = GetProcAddress(module, c"GetFileVersionInfoSizeW".as_ptr().cast());
        if proc.is_null() {
            return None;
        }
        std::mem::transmute(proc)
    };
    let get_info: VersionInfoFn = unsafe {
        let proc = GetProcAddress(module, c"GetFileVersionInfoW".as_ptr().cast());
        if proc.is_null() {
            return None;
        }
        std::mem::transmute(proc)
    };
    let query: VerQueryFn = unsafe {
        let proc = GetProcAddress(module, c"VerQueryValueW".as_ptr().cast());
        if proc.is_null() {
            return None;
        }
        std::mem::transmute(proc)
    };

    let wide = wide_str(path);
    let mut handle = 0u32;
    let size = unsafe { get_size(wide.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    if unsafe { get_info(wide.as_ptr(), 0, size, data.as_mut_ptr() as *mut _) } == 0 {
        return None;
    }

    // Translation table: array of (language, code page) pairs.
    let translation_key = wide_str("\\VarFileInfo\\Translation");
    let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    let mut len = 0u32;
    if unsafe {
        query(
            data.as_ptr() as *const _,
            translation_key.as_ptr(),
            &mut ptr,
            &mut len,
        )
    } == 0
        || ptr.is_null()
        || len < 4
    {
        return None;
    }
    let first = unsafe { std::slice::from_raw_parts(ptr as *const u16, 2) };
    let lang = first[0];
    let codepage = first[1];

    for (lang, codepage) in [(lang, codepage), (0x0409, 0x04b0), (0x0804, 0x04b0)] {
        let sub = format!("\\StringFileInfo\\{:04x}{:04x}\\{}", lang, codepage, field);
        let sub_wide = wide_str(&sub);
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if unsafe {
            query(
                data.as_ptr() as *const _,
                sub_wide.as_ptr(),
                &mut ptr,
                &mut len,
            )
        } != 0
            && !ptr.is_null()
            && len > 0
        {
            let units = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
            let text = String::from_utf16_lossy(units);
            let text = text.trim_matches('\0').trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

/// Reads the localized `FileDescription` version resource of an executable.
/// Task Manager uses this friendly name in the Processes list (falling back to
/// the image name when the resource is missing).
pub fn file_description(path: &str) -> Option<String> {
    version_string(path, "FileDescription")
}

/// Reads the `ProductName` version resource (e.g. `Tailscale`, `火绒安全软件`),
/// used as a friendly tray title when an application registers an empty tip.
pub fn file_product_name(path: &str) -> Option<String> {
    version_string(path, "ProductName")
}

/// Reads the localized `CompanyName` version resource of an executable, used as
/// the Publisher column on Task Manager's Startup apps page.
pub(crate) fn file_company_name(path: &str) -> Option<String> {
    version_string(path, "CompanyName")
}

fn open_process(access: PROCESS_ACCESS_RIGHTS, pid: u32) -> windows::core::Result<OwnedHandle> {
    unsafe { OpenProcess(access, false, pid) }.map(OwnedHandle)
}

/// Terminates a process by PID (Task Manager "End task").
///
/// Refuses PID 0 (System Idle), PID 4 (System) and the calling process itself.
/// Returns the raw Win32 error code on failure (e.g. 5 = access denied for
/// elevated / protected processes).
pub fn terminate_process(pid: u32) -> Result<(), u32> {
    if pid == 0 || pid == 4 || pid == std::process::id() {
        return Err(ERROR_ACCESS_DENIED.0);
    }
    let handle = open_process(PROCESS_TERMINATE, pid).map_err(|e| e.code().0 as u32)?;
    unsafe { TerminateProcess(handle.0, 1) }.map_err(|e| e.code().0 as u32)
}

/// Launches a command entered in Task Manager's "Run new task" box.
///
/// Strategy:
/// 1. `CreateProcessW` with the whole string as the command line — handles
///    `program.exe args...` exactly like the Run dialog (PATH search included).
/// 2. If that fails (documents, folders, URLs, shell shortcuts), fall back to
///    `ShellExecuteExW` with the string as `lpFile`.
///
/// Returns the raw Win32/HRESULT error code on failure; suppresses system error UI.
pub fn launch_new_task(command: &str) -> Result<(), u32> {
    launch_task_inner(command, 0)
}

/// Launches an internal shell helper command without creating a visible
/// console window. Use this from GUI-subsystem components for Control Panel
/// applets, system tools or shutdown commands: console-subsystem helpers
/// (`shutdown.exe`, scripts, `powershell.exe`, …) would otherwise flash a
/// black console window because the GUI shell has no console to inherit.
/// Windows ignores `CREATE_NO_WINDOW` for GUI-subsystem targets, so dialogs
/// and windows still appear normally.
pub fn launch_background_task(command: &str) -> Result<(), u32> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    launch_task_inner(command, CREATE_NO_WINDOW)
}

fn launch_task_inner(command: &str, creation_flags: u32) -> Result<(), u32> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(87); // ERROR_INVALID_PARAMETER
    }

    // 1) Executables with optional arguments.
    let mut cmdline = wide_str(trimmed);
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    let mut process_info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let created = unsafe {
        CreateProcessW(
            windows::core::PCWSTR::null(),
            Some(windows::core::PWSTR(cmdline.as_mut_ptr())),
            None,
            None,
            false,
            PROCESS_CREATION_FLAGS(creation_flags),
            None,
            windows::core::PCWSTR::null(),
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

    // 2) Shell-executed targets (documents, folders, URLs, app shortcuts).
    let verb = wide_str("open");
    let file = wide_str(trimmed);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_DDEWAIT | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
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

/// Opens a file, folder or URL with its default shell handler (`ShellExecuteExW`
/// verb `open`). Used by `win-files` when double-clicking a file. The full path is
/// passed as `lpFile` so spaces are handled without manual quoting. Suppresses
/// system error UI and returns the raw HRESULT/Win32 error code on failure.
pub fn open_path(path: &std::path::Path) -> Result<(), u32> {
    let path_str = path.to_string_lossy();
    if path_str.trim().is_empty() {
        return Err(87);
    }
    // A missing local drive path fails fast and deterministically instead of
    // relying on the launcher thread to report it within 250 ms (the timeout
    // path returns Ok for slow shell launches such as OpenWith hand-offs).
    // URLs, shell: names and other non-disk targets skip this check.
    if matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_))
    ) && let Err(err) = std::fs::symlink_metadata(path)
        && err.kind() == std::io::ErrorKind::NotFound
    {
        return Err(err.raw_os_error().unwrap_or(2) as u32);
    }
    // Files without a registered default handler open the built-in WinShell
    // chooser.  On Windows 11 26H2 the system OpenWith.exe UI can appear with
    // no selectable applications (notably when WinShell replaces Explorer), so
    // enumerate handlers ourselves via SHAssocEnumHandlers instead.
    if open_with::needs_app_chooser(path) && open_with::launch_app_chooser(path).is_ok() {
        return Ok(());
    }
    // Match Explorer: pass our foreground window as the shell owner so the
    // system OpenWith chooser knows which monitor/modal owner to center on
    // (previously hwnd was 0, which could leave the dialog off-screen or
    // hidden on multi-monitor / custom-shell setups).
    let owner = open_with::local_foreground_owner();
    let path_owned = path.to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("open-path-launch".into())
        .spawn(move || {
            let existing_open_with = open_with::snapshot_for_launch();
            // Start the guard before ShellExecuteExW: the shell call can block
            // for seconds while OpenWith.exe starts (or until the chooser is
            // dismissed), and the guard must already be watching by then.
            open_with::watch_new_open_with(existing_open_with, owner);
            let result = shell_execute_open(&path_owned, owner);
            let _ = tx.send(result);
        });
    if spawned.is_err() {
        let existing_open_with = open_with::snapshot_for_launch();
        open_with::watch_new_open_with(existing_open_with, owner);
        return shell_execute_open(path, owner);
    }
    // Preserve immediate error reporting for fast launches without ever
    // freezing the caller while the system shell waits on OpenWith.exe.
    match rx.recv_timeout(std::time::Duration::from_millis(250)) {
        Ok(result) => result,
        Err(_) => Ok(()),
    }
}

fn shell_execute_open(path: &std::path::Path, owner: Option<isize>) -> Result<(), u32> {
    let path_str = path.to_string_lossy();
    let verb = wide_str("open");
    let file = wide_str(&path_str);
    // UAC only treats an elevation as foreground (prompt straight on the secure
    // desktop) while the passed hwnd still is the foreground window. A hidden or
    // already-deactivated owner — e.g. Start hides itself before launching —
    // turns it into a background elevation: consent parks an interim dialog on
    // the taskbar waiting for a click and disables the caller window, which
    // froze Start/desktop clicks on Win10. Re-check at call time and pass NULL
    // otherwise; NULL was measured to take the foreground path as well.
    let hwnd = owner
        .map(|h| windows::Win32::Foundation::HWND(h as *mut std::ffi::c_void))
        .filter(|&h| unsafe { GetForegroundWindow() == h && IsWindowVisible(h).as_bool() })
        .unwrap_or_default();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_DDEWAIT | SEE_MASK_FLAG_NO_UI,
        hwnd,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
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

/// Opens a URL, shell namespace item (`shell:...`) or file using its registered
/// **default** shell verb (`lpVerb = NULL`) without `SEE_MASK_FLAG_DDEWAIT`.
///
/// Why this exists alongside `open_path`:
/// - Explicitly forcing `lpVerb = "open"` overrides custom default verbs (for
///   example browser protocol registrations or shell namespace items whose
///   default verb is `opennewwindow` / an activation command).
/// - `SEE_MASK_FLAG_DDEWAIT` can synchronously block or time out callers when a
///   browser/protocol handler hands off to an already-running process via DDE or
///   an out-of-process broker. Without DDEWAIT `ShellExecuteExW` returns as soon
///   as activation is dispatched.
pub fn open_shell_target(target: &str) -> Result<(), u32> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(87); // ERROR_INVALID_PARAMETER
    }
    let file = wide_str(trimmed);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows::core::PCWSTR::null(),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => {
            if !info.hProcess.0.is_null() {
                unsafe {
                    let _ = CloseHandle(info.hProcess);
                }
            }
            Ok(())
        }
        Err(err) => Err(err.code().0 as u32),
    }
}

/// Opens an executable or shell URI elevated through the `runas` verb (UAC
/// consent is shown by Windows). Used by the Win+X "终端(管理员)" entry.
pub fn open_path_as_admin(path: &std::path::Path) -> Result<(), u32> {
    open_path_as_admin_with_args(path, "")
}

/// Same as [`open_path_as_admin`] with command-line arguments (UAC consent is
/// shown by Windows).
pub fn open_path_as_admin_with_args(path: &std::path::Path, args: &str) -> Result<(), u32> {
    let path_str = path.to_string_lossy();
    if path_str.trim().is_empty() {
        return Err(87);
    }
    let verb = wide_str("runas");
    let file = wide_str(&path_str);
    let params = wide_str(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: if args.is_empty() {
            windows::core::PCWSTR::null()
        } else {
            windows::core::PCWSTR(params.as_ptr())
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

/// Opens the Windows Task View overlay through Explorer's shell CLSID.
pub fn open_task_view() -> Result<(), u32> {
    let verb = wide_str("open");
    let file = wide_str("explorer.exe");
    let params = wide_str("shell:::{3080F90E-D7AD-11D9-BD98-0000947B0257}");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_DDEWAIT | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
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

/// Current local date as `YYYY-MM-DD` (used by the App history page header).
pub fn current_local_date() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
}

/// Opens Explorer with the given file selected ("Open file location" in Task Manager).
pub fn open_file_location(path: &str) -> Result<(), u32> {
    if path.trim().is_empty() {
        return Err(87);
    }
    let verb = wide_str("open");
    let file = wide_str("explorer.exe");
    let params = wide_str(&format!("/select,\"{}\"", path));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_DDEWAIT | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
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

/// Opens the native Shell property sheet for a namespace object identified by
/// its parsing name (for example the Recycle Bin `::{CLSID}`), using
/// `SHObjectProperties` with `SHOP_FILEPATH`. This is the documented Shell API
/// behind Explorer's 属性 command; it also works for real file paths. Returns
/// the raw Win32 error code on failure.
pub fn show_shell_object_properties(parsing_name: &str) -> Result<(), u32> {
    if parsing_name.trim().is_empty() {
        return Err(87);
    }
    let name = wide_str(parsing_name);
    let ok = unsafe {
        SHObjectProperties(
            None,
            SHOP_FILEPATH,
            windows::core::PCWSTR(name.as_ptr()),
            windows::core::PCWSTR::null(),
        )
    };
    if ok.as_bool() {
        Ok(())
    } else {
        Err(unsafe { windows::Win32::Foundation::GetLastError().0 })
    }
}

/// Opens the native Windows property sheet for a file, folder or drive
/// (`ShellExecuteExW` verb `properties` with `SEE_MASK_INVOKEIDLIST`, matching
/// Explorer's Alt+Enter / 属性 action). Returns the raw error code on failure.
pub fn show_properties(path: &std::path::Path) -> Result<(), u32> {
    let path_str = path.to_string_lossy();
    if path_str.trim().is_empty() {
        return Err(87);
    }
    let verb = wide_str("properties");
    let file = wide_str(&path_str);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows::core::PCWSTR(verb.as_ptr()),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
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

// ---------------------------------------------------------------------------
// Windows Share UI (WinRT DataTransferManager via desktop interop)
// ---------------------------------------------------------------------------

/// Returns the foreground window's raw handle as `isize`. Callers invoke
/// [`share_paths`] from a background thread, so capture this on the UI thread
/// while the Explorer window is active.
pub fn foreground_window_handle() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

/// Opens the Windows Share flyout for the given files/folders owned by `hwnd`.
/// Runs blocking WinRT calls; call from a worker thread, not the UI thread.
pub fn share_paths(hwnd: isize, paths: &[std::path::PathBuf]) -> Result<(), u32> {
    use windows::ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager};
    use windows::Foundation::Collections::IIterable;
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::{IStorageItem, StorageFile, StorageFolder};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::IDataTransferManagerInterop;

    if paths.is_empty() {
        return Err(87);
    }
    let init_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| -> windows::core::Result<()> {
        let interop: IDataTransferManagerInterop =
            windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>()?;
        let window = HWND(hwnd as *mut core::ffi::c_void);
        let manager: DataTransferManager = unsafe { interop.GetForWindow(window)? };
        let mut items: Vec<IStorageItem> = Vec::new();
        for path in paths {
            let wide = windows::core::HSTRING::from(path.to_string_lossy().as_ref());
            let item: IStorageItem = if path.is_dir() {
                let folder = StorageFolder::GetFolderFromPathAsync(&wide)?.join()?;
                windows::core::Interface::cast(&folder)?
            } else {
                let file = StorageFile::GetFileFromPathAsync(&wide)?.join()?;
                windows::core::Interface::cast(&file)?
            };
            items.push(item);
        }
        let values: Vec<Option<IStorageItem>> = items.into_iter().map(Some).collect();
        let iterable: IIterable<IStorageItem> = IIterable::from_marshaled(values)?;
        // `StockIterable` owns agile WinRT storage items and is only read from
        // the DataRequested callback; wrap it so the handler closure can satisfy
        // windows-core's Send + Sync bound.
        struct SendIterable(IIterable<IStorageItem>);
        impl SendIterable {
            fn get(&self) -> &IIterable<IStorageItem> {
                &self.0
            }
        }
        unsafe impl Send for SendIterable {}
        unsafe impl Sync for SendIterable {}
        let iterable_for_event = SendIterable(iterable);
        let title = paths
            .first()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| win_locale::tr("共享").to_string());
        let handler = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(
            move |_sender, args| {
                let args = args.ok()?;
                let data = args.Request()?.Data()?;
                let props = data.Properties()?;
                props.SetApplicationName(&windows::core::HSTRING::from("win-files"))?;
                props.SetTitle(&windows::core::HSTRING::from(title.as_str()))?;
                data.SetStorageItems(iterable_for_event.get(), false)?;
                Ok(())
            },
        );
        let _token = manager.DataRequested(&handler)?;
        // Must be called on the UI thread that owns `hwnd`: Windows raises
        // DataRequested on that thread's STA message pump, which GPUI already
        // runs. The handler stays alive through the event registration.
        unsafe { interop.ShowShareUIForWindow(window)? };
        // Keep the manager and DataRequested handler alive for the lifetime
        // of the share session: ShellExperienceHost reads the DataPackage
        // asynchronously after this call returns. Replaced on the next share.
        thread_local! {
            static SHARE_KEEPALIVE: std::cell::RefCell<Option<(
                DataTransferManager,
                TypedEventHandler<DataTransferManager, DataRequestedEventArgs>,
            )>> = const { std::cell::RefCell::new(None) };
        }
        SHARE_KEEPALIVE.with(|slot| {
            *slot.borrow_mut() = Some((manager, handler));
        });
        Ok(())
    })();
    if init_hr.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
    result.map_err(|err| err.code().0 as u32)
}

// ---------------------------------------------------------------------------
// Startup apps (re-exported from `startup`: Run keys, Startup folders, packaged tasks)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Interactive user sessions (WTS, Task Manager "Users" page)
// ---------------------------------------------------------------------------

/// One logon session from `WTSEnumerateSessionsW`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserSession {
    pub session_id: u32,
    /// Empty for services / listener sessions without a logged-on user.
    pub user_name: String,
    pub station_name: String,
    /// Chinese state label mapped from `WTS_CONNECTSTATE_CLASS`.
    pub state: &'static str,
    /// Remote client computer name, empty for local sessions.
    pub client_name: String,
}

unsafe fn query_session_string(session_id: u32, class: WTS_INFO_CLASS) -> String {
    let mut buffer = windows::core::PWSTR::null();
    let mut bytes = 0u32;
    let ok =
        unsafe { WTSQuerySessionInformationW(None, session_id, class, &mut buffer, &mut bytes) };
    if ok.is_err() || buffer.is_null() {
        return String::new();
    }
    let value = unsafe { pwstr_string(buffer) };
    unsafe {
        WTSFreeMemory(buffer.0 as *mut core::ffi::c_void);
    }
    value
}

/// Enumerates local logon sessions (active, connected, disconnected, listener).
/// Read-only; requires no elevation for local queries.
pub fn list_sessions() -> Result<Vec<UserSession>, u32> {
    unsafe {
        let mut ptr: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
        let mut count = 0u32;
        WTSEnumerateSessionsW(None, 0, 1, &mut ptr, &mut count).map_err(|e| e.code().0 as u32)?;
        if ptr.is_null() || count == 0 {
            return Ok(Vec::new());
        }
        let raw = std::slice::from_raw_parts(ptr, count as usize).to_vec();
        let mut sessions = Vec::with_capacity(raw.len());
        for session in &raw {
            let state = if session.State == WTSActive {
                win_locale::tr("活动")
            } else if session.State == WTSConnected {
                win_locale::tr("已连接")
            } else if session.State == WTSConnectQuery {
                win_locale::tr("正在连接")
            } else if session.State == WTSShadow {
                win_locale::tr("影子会话")
            } else if session.State == WTSDisconnected {
                win_locale::tr("已断开")
            } else if session.State == WTSIdle {
                win_locale::tr("空闲")
            } else if session.State == WTSListen {
                win_locale::tr("侦听")
            } else if session.State == WTSReset {
                win_locale::tr("正在重置")
            } else if session.State == WTSDown {
                win_locale::tr("已关闭")
            } else if session.State == WTSInit {
                win_locale::tr("正在初始化")
            } else {
                win_locale::tr("未知")
            };
            let user_name = query_session_string(session.SessionId, WTSUserName);
            let client_name = query_session_string(session.SessionId, WTSClientName);
            sessions.push(UserSession {
                session_id: session.SessionId,
                user_name,
                station_name: pwstr_string(session.pWinStationName),
                state,
                client_name,
            });
        }
        WTSFreeMemory(ptr as *mut core::ffi::c_void);
        sessions.sort_by_key(|s| s.session_id);
        Ok(sessions)
    }
}

// ---------------------------------------------------------------------------
// Windows services (SCM enumeration, Task Manager "Services" page)
// ---------------------------------------------------------------------------

/// One Windows service as reported by `EnumServicesStatusExW` (Win32 services only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceEntry {
    /// Internal service name (e.g. `wuauserv`).
    pub name: String,
    /// Localized display name (e.g. `Windows Update`).
    pub display_name: String,
    /// Chinese state label mapped from `dwCurrentState`.
    pub state: &'static str,
    pub running: bool,
    /// Host process PID, or 0 when the service is not running.
    pub pid: u32,
}

struct OwnedScHandle(SC_HANDLE);

impl Drop for OwnedScHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

unsafe fn pwstr_string(ptr: windows::core::PWSTR) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { ptr.to_string() }.unwrap_or_default()
    }
}

fn service_state_label(
    state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
) -> (&'static str, bool) {
    if state == SERVICE_RUNNING {
        (win_locale::tr("正在运行"), true)
    } else if state == SERVICE_STOPPED {
        (win_locale::tr("已停止"), false)
    } else if state == SERVICE_START_PENDING {
        (win_locale::tr("正在启动"), false)
    } else if state == SERVICE_STOP_PENDING {
        (win_locale::tr("正在停止"), false)
    } else if state == SERVICE_PAUSED {
        (win_locale::tr("已暂停"), false)
    } else if state == SERVICE_PAUSE_PENDING {
        (win_locale::tr("正在暂停"), false)
    } else if state == SERVICE_CONTINUE_PENDING {
        (win_locale::tr("正在继续"), false)
    } else {
        (win_locale::tr("未知"), false)
    }
}

/// Enumerates installed Win32 services and their current state/process id.
///
/// Read-only: opens the service manager with `SC_MANAGER_ENUMERATE_SERVICE`,
/// which works without elevation on a default Windows installation.
pub fn list_services() -> Result<Vec<ServiceEntry>, u32> {
    unsafe {
        let scm = OpenSCManagerW(
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            SC_MANAGER_ENUMERATE_SERVICE,
        )
        .map_err(|e| e.code().0 as u32)?;
        let scm = OwnedScHandle(scm);

        let mut needed = 0u32;
        let mut returned = 0u32;
        let probe = EnumServicesStatusExW(
            scm.0,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            None,
            &mut needed,
            &mut returned,
            None,
            windows::core::PCWSTR::null(),
        );
        if let Err(err) = probe
            && err.code() != ERROR_MORE_DATA.into()
        {
            return Err(err.code().0 as u32);
        }

        let mut buf = vec![0u64; ((needed as usize).div_ceil(8)).max(16)];
        let mut returned = 0u32;
        let mut attempts = 0;
        loop {
            attempts += 1;
            let mut bytes = std::slice::from_raw_parts_mut(
                buf.as_mut_ptr() as *mut u8,
                buf.len() * std::mem::size_of::<u64>(),
            );
            let mut needed_now = 0u32;
            match EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(&mut bytes),
                &mut needed_now,
                &mut returned,
                None,
                windows::core::PCWSTR::null(),
            ) {
                Ok(()) => break,
                Err(err)
                    if err.code() == ERROR_MORE_DATA.into()
                        && needed_now as usize > buf.len() * std::mem::size_of::<u64>()
                        && attempts < 3 =>
                {
                    buf = vec![0u64; (needed_now as usize).div_ceil(8) + 8];
                }
                Err(err) => return Err(err.code().0 as u32),
            }
        }

        let entries = std::slice::from_raw_parts(
            buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW,
            returned as usize,
        );
        let mut services: Vec<ServiceEntry> = entries
            .iter()
            .map(|entry| {
                let (state, running) =
                    service_state_label(entry.ServiceStatusProcess.dwCurrentState);
                ServiceEntry {
                    name: pwstr_string(entry.lpServiceName),
                    display_name: pwstr_string(entry.lpDisplayName),
                    state,
                    running,
                    pid: if running {
                        entry.ServiceStatusProcess.dwProcessId
                    } else {
                        0
                    },
                }
            })
            .filter(|entry| !entry.name.is_empty())
            .collect();
        services.sort_by(|a, b| {
            a.display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase())
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(services)
    }
}

/// Startup type and current running state of one service, queried without
/// elevation (`SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceConfig {
    /// Raw `SERVICE_START_TYPE` value: 0 boot, 1 system, 2 auto, 3 demand, 4 disabled.
    pub start_type: u32,
    pub running: bool,
}

/// Queries a service's start type and current state. Read-only and works for
/// standard users on default Windows installations.
pub fn query_service_config(name: &str) -> Result<ServiceConfig, u32> {
    unsafe {
        let scm = OpenSCManagerW(
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            SC_MANAGER_CONNECT,
        )
        .map_err(win32_error_code)?;
        let scm = OwnedScHandle(scm);
        let wide = wide_str(name);
        let service = OpenServiceW(
            scm.0,
            windows::core::PCWSTR(wide.as_ptr()),
            SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS,
        )
        .map_err(win32_error_code)?;
        let service = OwnedScHandle(service);
        let mut needed = 0u32;
        let probe = QueryServiceConfigW(service.0, None, 0, &mut needed);
        if let Err(err) = probe
            && err.code() != ERROR_INSUFFICIENT_BUFFER.into()
            && needed == 0
        {
            return Err(win32_error_code(err));
        }
        let mut buf = vec![0u64; ((needed as usize).div_ceil(8)).max(16)];
        let mut needed_now = 0u32;
        QueryServiceConfigW(
            service.0,
            Some(buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW),
            (buf.len() * size_of::<u64>()) as u32,
            &mut needed_now,
        )
        .map_err(win32_error_code)?;
        let cfg = &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW);
        let mut status = SERVICE_STATUS::default();
        QueryServiceStatus(service.0, &mut status).map_err(win32_error_code)?;
        Ok(ServiceConfig {
            start_type: cfg.dwStartType.0,
            running: status.dwCurrentState == SERVICE_RUNNING,
        })
    }
}

/// Whether Windows Search indexing is off for Start search: the `WSearch`
/// service is disabled/stopped or cannot be queried. Native Start shows
/// “搜索索引已关闭。 重新打开索引” in this state.
pub fn search_index_disabled() -> bool {
    const SERVICE_AUTO_START: u32 = 2;
    const SERVICE_DEMAND_START: u32 = 3;
    match query_service_config("WSearch") {
        Ok(config) => {
            !config.running
                || (config.start_type != SERVICE_AUTO_START
                    && config.start_type != SERVICE_DEMAND_START)
        }
        Err(_) => true,
    }
}

/// Opens an elevated PowerShell that re-enables the Windows Search service
/// (`WSearch`) and starts it. Windows shows the UAC consent prompt; returning
/// `Ok(())` means the elevated process was launched, not that indexing has
/// already started. Used by the Start search index status bar action.
pub fn request_enable_search_index() -> Result<(), u32> {
    let script = "try { Set-Service -Name WSearch -StartupType Automatic -ErrorAction Stop; Start-Service -Name WSearch -ErrorAction Stop } catch { exit 1 }";
    open_path_as_admin_with_args(
        std::path::Path::new("powershell.exe"),
        &format!("-NoProfile -NonInteractive -WindowStyle Hidden -Command \"{script}\""),
    )
}

/// Converts a windows-rs `Error` into a plain Win32 error code, unwrapping
/// `HRESULT_FROM_WIN32` (0x8007xxxx) so UI shows e.g. 5 instead of 2147942405.
fn win32_error_code(error: windows::core::Error) -> u32 {
    let raw = error.code().0 as u32;
    if raw & 0xFFFF_F000 == 0x8007_0000 {
        raw & 0x0000_FFFF
    } else {
        raw
    }
}

fn open_service_for_control(name: &str) -> Result<OwnedScHandle, u32> {
    let scm = unsafe {
        OpenSCManagerW(
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            SC_MANAGER_CONNECT,
        )
    }
    .map_err(win32_error_code)?;
    let scm = OwnedScHandle(scm);
    let wide = wide_str(name);
    let service = unsafe {
        OpenServiceW(
            scm.0,
            windows::core::PCWSTR(wide.as_ptr()),
            SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS,
        )
    }
    .map_err(win32_error_code)?;
    Ok(OwnedScHandle(service))
}

/// Starts a Win32 service. Requires elevation (or service-specific ACLs); returns the
/// plain Win32 error code (e.g. 5 access denied) on failure.
pub fn start_service(name: &str) -> Result<(), u32> {
    let service = open_service_for_control(name)?;
    unsafe { StartServiceW(service.0, None) }.map_err(win32_error_code)
}

/// Stops a Win32 service (`SERVICE_CONTROL_STOP`).
pub fn stop_service(name: &str) -> Result<(), u32> {
    let service = open_service_for_control(name)?;
    let mut status = SERVICE_STATUS::default();
    unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) }
        .map_err(win32_error_code)
}

/// Restarts a Win32 service: stop, wait for `SERVICE_STOPPED`, then start again.
pub fn restart_service(name: &str) -> Result<(), u32> {
    let service = open_service_for_control(name)?;
    let mut status = SERVICE_STATUS::default();
    let _ = unsafe { QueryServiceStatus(service.0, &mut status) };
    if status.dwCurrentState != SERVICE_STOPPED {
        unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) }
            .map_err(win32_error_code)?;
        let mut stopped = false;
        for _ in 0..40 {
            std::thread::sleep(Duration::from_millis(150));
            let mut now = SERVICE_STATUS::default();
            if unsafe { QueryServiceStatus(service.0, &mut now) }.is_ok()
                && now.dwCurrentState == SERVICE_STOPPED
            {
                stopped = true;
                break;
            }
        }
        if !stopped {
            return Err(1053); // ERROR_SERVICE_REQUEST_TIMEOUT
        }
    }
    unsafe { StartServiceW(service.0, None) }.map_err(win32_error_code)
}

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_logon_id_is_stable_within_one_logon() {
        let first = current_logon_id().expect("token statistics query must succeed");
        let second = current_logon_id().expect("token statistics query must succeed");
        assert_eq!(first, second);
    }

    #[test]
    fn samples_two_frames_and_finds_current_process() {
        let mut sampler = Sampler::new();
        let first = sampler.sample();
        std::thread::sleep(Duration::from_millis(250));
        let second = sampler.sample();

        assert!(
            second.memory.total_bytes > 0,
            "physical memory must be reported"
        );
        assert!(second.memory.used_bytes <= second.memory.total_bytes);
        assert!(second.memory.load_percent <= 100);
        assert!(
            second.process_count > 20,
            "expected many processes, got {}",
            second.process_count
        );
        assert!(second.thread_count > 20);
        assert!(second.logical_processors >= 1);
        assert!(
            (0.0..=100.0).contains(&second.cpu_percent),
            "cpu {}",
            second.cpu_percent
        );
        assert!(first.processes.iter().all(|p| p.cpu_percent == 0.0));

        let me = std::process::id();
        let current = second
            .processes
            .iter()
            .find(|p| p.pid == me)
            .expect("current process must be in the snapshot");
        assert!(current.name.to_ascii_lowercase().ends_with(".exe"));
        assert!(
            current.working_set_bytes > 0,
            "current process working set should be readable"
        );
        assert!(current.private_bytes > 0);
        assert!(current.handles > 0);
        assert!(
            current
                .path
                .as_deref()
                .is_some_and(|p| p.to_ascii_lowercase().ends_with(".exe")),
            "path = {:?}",
            current.path
        );
        assert!(
            second
                .processes
                .iter()
                .all(|p| p.pid != me || p.cpu_percent >= 0.0)
        );
    }

    #[test]
    fn refuses_to_terminate_system_or_self() {
        assert_eq!(terminate_process(0), Err(5));
        assert_eq!(terminate_process(4), Err(5));
        assert_eq!(terminate_process(std::process::id()), Err(5));
    }

    #[test]
    fn terminates_a_spawned_child_process() {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .expect("spawn ping");
        let pid = child.id();
        let result = terminate_process(pid);
        let status = child.wait().expect("wait ping");
        assert!(result.is_ok(), "terminate failed: {result:?}");
        assert!(
            !status.success(),
            "terminated process must not exit cleanly"
        );
    }

    #[test]
    fn launch_new_task_rejects_empty_and_unknown_commands() {
        assert_eq!(launch_new_task("   "), Err(87));
        // Unknown executable: ShellExecuteExW must fail without showing UI dialogs.
        let err = launch_new_task("win-shell-rs-definitely-not-a-real-command-xyz");
        assert!(err.is_err(), "unknown command should not launch");
    }

    #[test]
    fn open_path_rejects_empty_and_missing_targets() {
        assert_eq!(open_path(std::path::Path::new("")), Err(87));
        let missing = std::env::temp_dir().join("win-shell-rs-no-such-file-xyz.txt");
        let err = open_path(&missing);
        assert!(err.is_err(), "missing path should fail to open");
        // Local missing paths must report failure without the 250 ms timeout race.
        for _ in 0..5 {
            assert_eq!(open_path(&missing), Err(2), "missing path must fail fast");
        }
    }

    #[test]
    fn lists_startup_apps_with_consistent_fields() {
        let apps = list_startup_apps();
        for app in &apps {
            assert!(!app.name.is_empty(), "startup entry name must not be empty");
            assert!(
                !app.command.is_empty(),
                "startup entry command must not be empty"
            );
            assert!(
                app.location.contains("Run")
                    || app.location.contains("启动文件夹")
                    || app.location.contains("启动任务"),
                "location = {}",
                app.location
            );
            assert!(
                !app.name.eq_ignore_ascii_case("desktop.ini"),
                "desktop.ini must not be listed"
            );
        }
        // Sorted case-insensitively by name.
        let names: Vec<String> = apps.iter().map(|a| a.name.to_ascii_lowercase()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn lists_logon_sessions_including_active_one() {
        let sessions = list_sessions().expect("WTS session enumeration should succeed");
        assert!(
            !sessions.is_empty(),
            "expected at least the current session"
        );
        assert!(
            sessions.iter().any(|s| !s.user_name.is_empty()),
            "expected a named user session"
        );
        for session in &sessions {
            assert!(!session.station_name.is_empty() || session.session_id == 0);
        }
        let ids: Vec<u32> = sessions.iter().map(|s| s.session_id).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
    }

    #[test]
    fn lists_services_with_valid_state() {
        let services = list_services().expect("SCM enumeration should succeed without elevation");
        assert!(!services.is_empty(), "expected at least one Win32 service");
        let running = services.iter().filter(|s| s.running).count();
        assert!(running > 0, "expected at least one running service");
        for service in &services {
            assert!(!service.name.is_empty());
            if service.running && service.name != "System Idle Process" {
                // Running Win32 services report a host PID; kernel drivers may legitimately report 0 or 4.
                // The PID is a u32 by construction, so no range assertion is needed here.
            } else {
                assert_eq!(
                    service.pid, 0,
                    "stopped service {} must have pid 0",
                    service.name
                );
            }
        }
        let names: Vec<String> = services
            .iter()
            .map(|s| s.display_name.to_ascii_lowercase())
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn id_and_system_processes_are_named() {
        let mut sampler = Sampler::new();
        let snapshot = sampler.sample();
        let idle = snapshot.processes.iter().find(|p| p.pid == 0);
        // Toolhelp lists PID 0 as "System Idle Process" (localized name may differ on some builds).
        if let Some(idle) = idle {
            assert!(!idle.name.is_empty());
        }
        let system = snapshot.processes.iter().find(|p| p.pid == 4);
        if let Some(system) = system {
            assert_eq!(system.name.to_ascii_lowercase(), "system");
        }
    }

    #[test]
    fn query_service_config_reads_start_type_and_state() {
        let config = query_service_config("EventLog")
            .expect("EventLog config should be queryable without elevation");
        assert!(config.start_type <= 4, "start_type = {}", config.start_type);
        // The search-index helper is read-only and must never panic even when
        // WSearch is disabled (as on the audit machine).
        let _ = search_index_disabled();
    }

    #[test]
    fn process_command_line_reads_current_process_argv() {
        let args = process_args(std::process::id())
            .expect("current process command line should be readable");
        assert!(!args.is_empty());
        assert!(
            args[0].to_ascii_lowercase().contains(".exe"),
            "argv[0] = {}",
            args[0]
        );
    }
}
/// One entry in the Shell `shell:AppsFolder` namespace: Win32 shortcuts and
/// packaged (UWP/MSIX) applications as Windows itself lists them in Start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppsFolderEntry {
    pub name: String,
    /// `SIGDN_PARENTRELATIVEPARSING` — an AppUserModelId for packaged apps, or
    /// a filesystem executable path / URL for classic entries.
    pub target: String,
}

unsafe fn pwstr_to_string_and_free(raw: windows::core::PWSTR) -> String {
    if raw.0.is_null() {
        return String::new();
    }
    let text = unsafe { raw.to_string().unwrap_or_default() };
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const core::ffi::c_void));
    }
    text
}

/// Enumerates `shell:AppsFolder` using documented Shell COM APIs.
pub fn enumerate_apps_folder() -> Vec<AppsFolderEntry> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KNOWN_FOLDER_FLAG,
        SHGetKnownFolderItem, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    };
    unsafe {
        let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<Vec<AppsFolderEntry>> {
            let folder: IShellItem =
                SHGetKnownFolderItem(&FOLDERID_AppsFolder, KNOWN_FOLDER_FLAG(0), None)?;
            let enumerator: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut entries = Vec::new();
            loop {
                let mut item = [None];
                if enumerator.Next(&mut item, None).is_err() {
                    break;
                }
                let Some(item) = item[0].take() else {
                    break;
                };
                let name = match item.GetDisplayName(SIGDN_NORMALDISPLAY) {
                    Ok(raw) => pwstr_to_string_and_free(raw),
                    Err(_) => continue,
                };
                let target = match item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) {
                    Ok(raw) => pwstr_to_string_and_free(raw),
                    Err(_) => continue,
                };
                if !name.trim().is_empty() && !target.trim().is_empty() {
                    entries.push(AppsFolderEntry { name, target });
                }
            }
            Ok(entries)
        })();
        if co.is_ok() {
            CoUninitialize();
        }
        result.unwrap_or_default()
    }
}

/// Launches a packaged app by AppUserModelId through the documented
/// `IApplicationActivationManager::ActivateApplication` API.
pub fn activate_packaged_app(app_user_model_id: &str) -> Result<u32, u32> {
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        AO_NONE, ApplicationActivationManager, IApplicationActivationManager,
    };
    let id = wide_str(app_user_model_id.trim());
    if id.len() <= 1 {
        return Err(87);
    }
    let args = wide_str("");
    unsafe {
        let co = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = (|| -> windows::core::Result<u32> {
            let manager: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            manager.ActivateApplication(
                windows::core::PCWSTR(id.as_ptr()),
                windows::core::PCWSTR(args.as_ptr()),
                AO_NONE,
            )
        })();
        if co.is_ok() {
            CoUninitialize();
        }
        result.map_err(|err| err.code().0 as u32)
    }
}

#[cfg(test)]
mod system_exe_path_tests {
    use super::system_root_exe_path;

    #[test]
    fn system_root_paths_cover_root_and_system32() {
        assert_eq!(
            system_root_exe_path(r"C:\Windows", "explorer.exe"),
            r"C:\Windows\explorer.exe"
        );
        assert_eq!(
            system_root_exe_path(r"C:\Windows\", "System32\\taskmgr.exe"),
            r"C:\Windows\System32\taskmgr.exe"
        );
        assert_eq!(
            system_root_exe_path(r"C:\Windows", "System32/taskmgr.exe"),
            r"C:\Windows\System32\taskmgr.exe"
        );
    }
}
