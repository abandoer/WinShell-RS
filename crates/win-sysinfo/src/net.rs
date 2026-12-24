//! Per-process network telemetry via a real-time ETW session.
//!
//! Windows exposes per-process socket byte counts only through ETW
//! (`Microsoft-Windows-Kernel-Network`), which requires an elevated token (or a
//! token holding the profile/performance privilege). When the session cannot be
//! enabled we report `available = false` instead of inventing numbers; the Task
//! Manager network column shows `—` in that case and offers an elevation action.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::System::Diagnostics::Etw::*;
use windows::core::{GUID, PCWSTR, PWSTR};

/// `Microsoft-Windows-Kernel-Network` provider id.
const KERNEL_NETWORK_PROVIDER: GUID = GUID::from_u128(0x7dd42a49_5329_4832_8dfd_43d979153a88);

/// Keywords: 0x10 IPv4, 0x20 IPv6.
const KERNEL_NETWORK_KEYWORDS: u64 = 0x30;

/// Event ids 10/11 send (IPv4/IPv6), 12/13 receive (IPv4/IPv6).
const SEND_IPV4: u8 = 10;
const SEND_IPV6: u8 = 11;
const RECV_IPV4: u8 = 12;
const RECV_IPV6: u8 = 13;

const SESSION_NAME: &str = "WinShellNetMonitor";
const STATE_STARTING: u8 = 0;
const STATE_AVAILABLE: u8 = 1;
const STATE_UNAVAILABLE: u8 = 2;

/// Cumulative bytes per PID since the sampler started.
static TOTALS: OnceLock<std::sync::Mutex<HashMap<u32, u64>>> = OnceLock::new();

fn totals() -> &'static std::sync::Mutex<HashMap<u32, u64>> {
    TOTALS.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Parses an `EVENT_TRACE` MOF payload: `{ PID: u32, size: u32, ... }`.
/// Returns `(pid, bytes)` for the four TCP send/receive events.
pub fn parse_network_event(event_type: u8, payload: &[u8]) -> Option<(u32, u64)> {
    if !matches!(event_type, SEND_IPV4 | SEND_IPV6 | RECV_IPV4 | RECV_IPV6) {
        return None;
    }
    let bytes = payload.get(0..8)?;
    let pid = u32::from_ne_bytes(bytes[0..4].try_into().ok()?);
    let size = u32::from_ne_bytes(bytes[4..8].try_into().ok()?);
    (pid != 0).then_some((pid, u64::from(size)))
}

/// Snapshot of cumulative per-process network bytes.
#[derive(Clone, Debug, Default)]
pub struct NetworkSnapshot {
    pub available: bool,
    pub bytes_by_pid: HashMap<u32, u64>,
}

/// Owns a real-time ETW consumer. Dropping it stops the trace session.
pub struct NetworkSampler {
    state: Arc<AtomicU8>,
    session_name: Vec<u16>,
    worker: Option<JoinHandle<()>>,
}

impl NetworkSampler {
    /// Starts the ETW session in a background thread. Returns immediately; poll
    /// [`Self::is_available`] / [`Self::snapshot`] for the outcome.
    pub fn start() -> Self {
        let state = Arc::new(AtomicU8::new(STATE_STARTING));
        let session_name: Vec<u16> = SESSION_NAME.encode_utf16().chain(Some(0)).collect();
        if let Ok(mut map) = totals().lock() {
            map.clear();
        }
        let worker_state = state.clone();
        let name_clone = session_name.clone();
        let worker = std::thread::Builder::new()
            .name("winshell-net-etw".into())
            .spawn(move || run_trace(name_clone, worker_state))
            .ok();
        if worker.is_none() {
            state.store(STATE_UNAVAILABLE, Ordering::Release);
        }
        Self {
            state,
            session_name,
            worker,
        }
    }

    /// True once the provider has been enabled successfully.
    pub fn is_available(&self) -> bool {
        self.state.load(Ordering::Acquire) == STATE_AVAILABLE
    }

    /// True when startup has definitively failed (session/provider denied).
    pub fn is_unavailable(&self) -> bool {
        self.state.load(Ordering::Acquire) == STATE_UNAVAILABLE
    }

    /// Cumulative byte counts; empty when capture is unavailable.
    pub fn snapshot(&self) -> NetworkSnapshot {
        let available = self.is_available();
        let bytes_by_pid = if available {
            totals().lock().map(|map| map.clone()).unwrap_or_default()
        } else {
            HashMap::new()
        };
        NetworkSnapshot {
            available,
            bytes_by_pid,
        }
    }

    /// Blocks until the background thread reports a state or `timeout` elapses.
    pub fn wait_ready(&self, timeout: Duration) -> bool {
        let started = std::time::Instant::now();
        loop {
            if self.state.load(Ordering::Acquire) != STATE_STARTING {
                return self.is_available();
            }
            if started.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for NetworkSampler {
    fn drop(&mut self) {
        stop_session(&self.session_name);
        if let Some(worker) = self.worker.take() {
            // ProcessTrace should unblock as soon as the session stops; avoid
            // hanging the UI thread if the driver is slow to unwind.
            let _ = worker;
        }
    }
}

fn stop_session(session_name: &[u16]) {
    let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let mut buf = vec![0u8; props_size + session_name.len() * 2 + 8];
    let total = buf.len();
    unsafe {
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        (*props).Wnode.BufferSize = total as u32;
        (*props).LoggerNameOffset = props_size as u32;
        let name_bytes =
            std::slice::from_raw_parts(session_name.as_ptr() as *const u8, session_name.len() * 2);
        std::ptr::copy_nonoverlapping(
            name_bytes.as_ptr(),
            buf.as_mut_ptr().add(props_size),
            name_bytes.len().min(session_name.len() * 2),
        );
        let _ = ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(session_name.as_ptr()),
            props,
            EVENT_TRACE_CONTROL_STOP,
        );
    }
}

unsafe extern "system" fn legacy_event_callback(trace: *mut EVENT_TRACE) {
    if trace.is_null() {
        return;
    }
    let trace = unsafe { &*trace };
    let event_type = unsafe { trace.Header.Anonymous2.Class.Type };
    if !matches!(event_type, SEND_IPV4 | SEND_IPV6 | RECV_IPV4 | RECV_IPV6) {
        return;
    }
    if trace.MofData.is_null() || trace.MofLength < 8 {
        return;
    }
    let payload =
        unsafe { std::slice::from_raw_parts(trace.MofData as *const u8, trace.MofLength as usize) };
    let Some((pid, size)) = parse_network_event(event_type, payload) else {
        return;
    };
    if let Ok(mut map) = totals().lock() {
        let entry = map.entry(pid).or_insert(0);
        *entry = entry.saturating_add(size);
    }
}

unsafe extern "system" fn buffer_callback(_logfile: *mut EVENT_TRACE_LOGFILEW) -> u32 {
    // Returning non-zero keeps real-time processing alive.
    1
}

fn run_trace(session_name: Vec<u16>, state: Arc<AtomicU8>) {
    let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
    let total = props_size + session_name.len() * 2 + 8;
    let mut buf = vec![0u8; total];
    let name_ptr = PCWSTR(session_name.as_ptr());

    // Clean up a stale session from a previous crashed instance; ignore errors.
    stop_session(&session_name);

    let mut trace_handle = CONTROLTRACE_HANDLE::default();
    let started = unsafe {
        let props = buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        (*props).Wnode.BufferSize = total as u32;
        (*props).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
        (*props).BufferSize = 64;
        (*props).MinimumBuffers = 2;
        (*props).MaximumBuffers = 16;
        (*props).LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
        (*props).FlushTimer = 1;
        (*props).LoggerNameOffset = props_size as u32;
        let name_bytes =
            std::slice::from_raw_parts(session_name.as_ptr() as *const u8, session_name.len() * 2);
        std::ptr::copy_nonoverlapping(
            name_bytes.as_ptr(),
            buf.as_mut_ptr().add(props_size),
            name_bytes.len(),
        );
        let rc = StartTraceW(&mut trace_handle, name_ptr, props);
        rc.0 == 0
    };
    if !started {
        state.store(STATE_UNAVAILABLE, Ordering::Release);
        return;
    }

    let enabled = unsafe {
        let rc = EnableTraceEx2(
            trace_handle,
            &KERNEL_NETWORK_PROVIDER,
            1, // EVENT_CONTROL_CODE_ENABLE_PROVIDER
            TRACE_LEVEL_INFORMATION as u8,
            KERNEL_NETWORK_KEYWORDS,
            0,
            0,
            None,
        );
        rc.0 == 0
    };
    if !enabled {
        // Release the session we just created so it never lingers without an owner.
        stop_session(&session_name);
        state.store(STATE_UNAVAILABLE, Ordering::Release);
        return;
    }

    let mut logfile = EVENT_TRACE_LOGFILEW {
        LoggerName: PWSTR(session_name.as_ptr() as *mut u16),
        Anonymous1: windows::Win32::System::Diagnostics::Etw::EVENT_TRACE_LOGFILEW_0 {
            ProcessTraceMode: PROCESS_TRACE_MODE_REAL_TIME,
        },
        Anonymous2: windows::Win32::System::Diagnostics::Etw::EVENT_TRACE_LOGFILEW_1 {
            EventCallback: Some(legacy_event_callback),
        },
        BufferCallback: Some(buffer_callback),
        ..Default::default()
    };

    let trace = unsafe { OpenTraceW(&mut logfile) };
    if trace.Value == 0 || trace.Value == u64::MAX {
        stop_session(&session_name);
        state.store(STATE_UNAVAILABLE, Ordering::Release);
        return;
    }
    state.store(STATE_AVAILABLE, Ordering::Release);
    unsafe {
        let _ = ProcessTrace(&[trace], None, None);
        let _ = CloseTrace(trace);
    }
    stop_session(&session_name);
}

#[cfg(test)]
mod tests {
    use super::parse_network_event;

    #[test]
    fn parses_mof_pid_and_size_for_tcp_events() {
        let payload = [0x34, 0x12, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0xaa, 0xbb];
        assert_eq!(parse_network_event(10, &payload), Some((0x1234, 1024)));
        assert_eq!(parse_network_event(11, &payload), Some((0x1234, 1024)));
        assert_eq!(parse_network_event(12, &payload), Some((0x1234, 1024)));
        assert_eq!(parse_network_event(13, &payload), Some((0x1234, 1024)));
        assert_eq!(parse_network_event(9, &payload), None);
        assert_eq!(parse_network_event(10, &payload[..7]), None);
        let zero_pid = [0, 0, 0, 0, 1, 0, 0, 0];
        assert_eq!(parse_network_event(10, &zero_pid), None);
    }
}
