//! Rich performance-page sampling for the Rust Task Manager.
//!
//! Uses documented Win32 APIs where possible:
//! - `GetPerformanceInfo` + `GlobalMemoryStatusEx` for memory, handles and pools
//! - `NtQuerySystemInformation(SystemProcessorPerformanceInformation)` for per-core CPU
//! - PDH (`Pdh*`) wildcard counters for physical disks, GPU engines and GPU adapter memory
//! - `GetIfTable2` + `GetAdaptersAddresses` for network adapters and addresses
//! - DXGI (`CreateDXGIFactory1`) for GPU adapter names and memory capacities
//! - Storage IOCTLs for disk model, bus type / media and capacity
//!
//! The first sample establishes CPU / disk / network baselines and reports 0 rates.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
    GetAdaptersAddresses, GetIfTable2, IP_ADAPTER_ADDRESSES_LH, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_GEOMETRY_EX, GET_LENGTH_INFORMATION,
    IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_GET_LENGTH_INFO, IOCTL_STORAGE_QUERY_PROPERTY,
    STORAGE_DEVICE_DESCRIPTOR, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    StorageDeviceSeekPenaltyProperty,
};
use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::Win32::System::Power::{
    CallNtPowerInformation, PROCESSOR_POWER_INFORMATION, ProcessorInformation,
};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_MULTI_SZ, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformation, GetLogicalProcessorInformationEx, GetSystemFirmwareTable,
    GetTickCount64, GlobalMemoryStatusEx, LOGICAL_PROCESSOR_RELATIONSHIP, MEMORYSTATUSEX, RSMB,
    RelationCache, RelationProcessorCore, RelationProcessorPackage,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{IsProcessorFeaturePresent, PF_VIRT_FIRMWARE_ENABLED};
use windows::core::{PCWSTR, PWSTR};

const DRIVE_FIXED_TYPE: u32 = 3;

// ---------------------------------------------------------------------------
// Public snapshot types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct PerfCpu {
    pub name: String,
    pub base_mhz: u32,
    pub current_mhz: u32,
    pub sockets: u32,
    pub cores: u32,
    pub logical: u32,
    pub virtualization: bool,
    pub l1_cache_bytes: u64,
    pub l2_cache_bytes: u64,
    pub l3_cache_bytes: u64,
    pub percent: f32,
    pub per_core_percent: Vec<f32>,
    pub processes: u32,
    pub threads: u32,
    pub handles: u32,
    pub uptime_secs: u64,
}

#[derive(Clone, Debug, Default)]
pub struct PerfMemory {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub load_percent: u32,
    pub committed_bytes: u64,
    pub commit_limit_bytes: u64,
    pub cached_bytes: u64,
    pub paged_pool_bytes: u64,
    pub nonpaged_pool_bytes: u64,
    /// Configured memory speed in MT/s (0 when firmware/SMBIOS does not report it).
    pub speed_mts: u32,
    /// Populated memory slots from SMBIOS.
    pub slots_used: u32,
    /// Total memory slots reported by the firmware.
    pub slots_total: u32,
    /// SMBIOS form factor label such as `SODIMM`, `DIMM` or `Row of chips`.
    pub form_factor: String,
    /// Installed RAM minus OS-visible physical memory; `None` when SMBIOS sizes are unavailable.
    pub hardware_reserved_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct PerfDisk {
    pub index: u32,
    /// Display label like `磁盘 0 (C:)`.
    pub name: String,
    pub drive_letter: String,
    pub model: String,
    pub media: String,
    pub capacity_bytes: u64,
    pub active_percent: f32,
    pub read_bytes_per_sec: u64,
    pub write_bytes_per_sec: u64,
    pub avg_response_ms: f32,
    /// Whether a configured page file lives on this physical disk.
    pub page_file: bool,
}

#[derive(Clone, Debug, Default)]
pub struct PerfAdapter {
    /// Display name (`Wi-Fi`, `Wi-Fi Direct`, `以太网`, ...).
    pub name: String,
    pub description: String,
    pub kind: String,
    pub send_bytes_per_sec: u64,
    pub receive_bytes_per_sec: u64,
    pub link_speed_bps: u64,
    pub ipv4: String,
    pub ipv6: String,
}

#[derive(Clone, Debug, Default)]
pub struct PerfGpu {
    pub index: u32,
    pub name: String,
    pub luid_high: u32,
    pub luid_low: u32,
    pub utilization_percent: f32,
    /// `(engine label, percent)` pairs, e.g. `("3D", 11.7)`.
    pub engines: Vec<(String, f32)>,
    pub dedicated_used_bytes: u64,
    pub dedicated_total_bytes: u64,
    pub shared_used_bytes: u64,
    pub shared_total_bytes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct PerfSnapshot {
    pub cpu: PerfCpu,
    pub memory: PerfMemory,
    pub disks: Vec<PerfDisk>,
    pub adapters: Vec<PerfAdapter>,
    pub gpus: Vec<PerfGpu>,
    pub uptime_secs: u64,
}

impl PerfSnapshot {
    /// Finds a disk by its physical index.
    pub fn disk(&self, index: u32) -> Option<&PerfDisk> {
        self.disks.iter().find(|d| d.index == index)
    }

    /// Finds a network adapter by display name.
    pub fn adapter(&self, name: &str) -> Option<&PerfAdapter> {
        self.adapters.iter().find(|a| a.name == name)
    }

    /// Finds a GPU by its enumeration index.
    pub fn gpu(&self, index: u32) -> Option<&PerfGpu> {
        self.gpus.iter().find(|g| g.index == index)
    }
}

// ---------------------------------------------------------------------------
// Public stateful sampler
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct CoreTimes {
    idle: i64,
    kernel: i64,
    user: i64,
}

#[derive(Clone, Debug)]
struct GpuStatic {
    index: u32,
    name: String,
    luid_high: u32,
    luid_low: u32,
    dedicated_total: u64,
    shared_total: u64,
}

#[derive(Clone, Debug, Default)]
struct DiskStatic {
    model: String,
    media: String,
    capacity: u64,
}

#[derive(Clone, Debug, Default)]
struct MemoryHardwareInfo {
    speed_mts: u32,
    slots_used: u32,
    slots_total: u32,
    form_factor: String,
    installed_bytes: u64,
}

pub struct PerfSampler {
    cpu_name: String,
    cpu_base_mhz: u32,
    cpu_sockets: u32,
    cpu_cores: u32,
    cpu_l1: u64,
    cpu_l2: u64,
    cpu_l3: u64,
    cpu_virtualization: bool,
    memory_hardware: MemoryHardwareInfo,
    pagefile_letters: Vec<String>,
    last_cores: Option<Vec<CoreTimes>>,
    gpus: Vec<GpuStatic>,
    pdh: Option<PdhEngine>,
    last_net: HashMap<u32, (u64, u64, Instant)>,
    disk_cache: HashMap<u32, DiskStatic>,
}

// PDH query handles are only used behind the sampler's Arc<Mutex<...>>.
unsafe impl Send for PerfSampler {}

impl Default for PerfSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl PerfSampler {
    pub fn new() -> Self {
        let (cpu_name, cpu_base_mhz) = read_cpu_identity();
        let (sockets, cores, l1, l2, l3) = read_cpu_topology();
        let virtualization =
            unsafe { IsProcessorFeaturePresent(PF_VIRT_FIRMWARE_ENABLED).as_bool() };
        let memory_hardware = read_memory_hardware_info();
        let pagefile_letters = read_pagefile_letters();
        let gpus = enumerate_gpus();
        let pdh = PdhEngine::new(&[
            r"\PhysicalDisk(*)\% Disk Time",
            r"\PhysicalDisk(*)\Disk Read Bytes/sec",
            r"\PhysicalDisk(*)\Disk Write Bytes/sec",
            r"\PhysicalDisk(*)\Avg. Disk sec/Transfer",
            r"\GPU Engine(*)\Utilization Percentage",
            r"\GPU Adapter Memory(*)\Dedicated Usage",
            r"\GPU Adapter Memory(*)\Shared Usage",
        ]);
        Self {
            cpu_name,
            cpu_base_mhz,
            cpu_sockets: sockets.max(1),
            cpu_cores: cores,
            cpu_l1: l1,
            cpu_l2: l2,
            cpu_l3: l3,
            cpu_virtualization: virtualization,
            memory_hardware,
            pagefile_letters,
            last_cores: None,
            gpus,
            pdh,
            last_net: HashMap::new(),
            disk_cache: HashMap::new(),
        }
    }

    pub fn sample(&mut self) -> PerfSnapshot {
        let now = Instant::now();
        let uptime_secs = unsafe { GetTickCount64() } / 1000;

        let perf_info = read_performance_info();
        let page = perf_info.PageSize.max(4096) as u64;
        let memory = read_memory_perf(&perf_info, page, &self.memory_hardware);

        let (cpu_percent, per_core) = self.sample_cpu();
        let current_mhz = read_current_mhz().unwrap_or(self.cpu_base_mhz);

        let cpu = PerfCpu {
            name: self.cpu_name.clone(),
            base_mhz: self.cpu_base_mhz,
            current_mhz,
            sockets: self.cpu_sockets,
            cores: self.cpu_cores,
            logical: per_core.len().max(1) as u32,
            virtualization: self.cpu_virtualization,
            l1_cache_bytes: self.cpu_l1,
            l2_cache_bytes: self.cpu_l2,
            l3_cache_bytes: self.cpu_l3,
            percent: cpu_percent,
            per_core_percent: per_core,
            processes: perf_info.ProcessCount,
            threads: perf_info.ThreadCount,
            handles: perf_info.HandleCount,
            uptime_secs,
        };

        let pdh_values = self
            .pdh
            .as_ref()
            .map(|engine| engine.sample())
            .unwrap_or_else(|| vec![Vec::new(); 7]);

        let disks = self.sample_disks(&pdh_values);
        let adapters = self.sample_network(now);
        let gpus = self.sample_gpus(&pdh_values);

        PerfSnapshot {
            cpu,
            memory,
            disks,
            adapters,
            gpus,
            uptime_secs,
        }
    }

    fn sample_cpu(&mut self) -> (f32, Vec<f32>) {
        let Some(current) = read_core_times() else {
            return (0.0, vec![0.0]);
        };
        let n = current.len().max(1);
        let mut out = vec![0.0f32; n];
        if let Some(prev) = self.last_cores.as_ref()
            && prev.len() == current.len()
        {
            let mut busy_total = 0.0f64;
            let mut all_total = 0.0f64;
            for (i, (cur, old)) in current.iter().zip(prev.iter()).enumerate() {
                let kernel = (cur.kernel - old.kernel).max(0) as f64;
                let user = (cur.user - old.user).max(0) as f64;
                let idle = (cur.idle - old.idle).max(0) as f64;
                let total = kernel + user;
                if total > 0.0 {
                    let busy = (total - idle.min(total)).max(0.0);
                    out[i] = ((busy / total) * 100.0).clamp(0.0, 100.0) as f32;
                    busy_total += busy;
                    all_total += total;
                }
            }
            let overall = if all_total > 0.0 {
                (busy_total / all_total * 100.0).clamp(0.0, 100.0) as f32
            } else {
                0.0
            };
            self.last_cores = Some(current);
            return (overall, out);
        }
        self.last_cores = Some(current);
        (0.0, out)
    }

    fn sample_disks(&mut self, pdh: &[Vec<(String, f64)>]) -> Vec<PerfDisk> {
        // Index order: % Disk Time, Read Bytes/sec, Write Bytes/sec, Avg sec/Transfer.
        let mut stats: HashMap<u32, PerfDisk> = HashMap::new();
        let fixed_letters = fixed_drive_letters();
        let pagefile_letters = self.pagefile_letters.clone();

        let get = |slot: usize, instance: &str| -> Option<f64> {
            pdh.get(slot)?
                .iter()
                .find(|(n, _)| n == instance)
                .map(|(_, v)| *v)
        };

        if let Some(list) = pdh.first() {
            for (instance, active) in list {
                let Some(index) = parse_disk_index(instance) else {
                    continue;
                };
                let letters: Vec<String> = instance
                    .split_whitespace()
                    .skip(1)
                    .filter(|token| token.len() == 2 && token.ends_with(':'))
                    .map(|token| token.to_ascii_uppercase())
                    .filter(|letter| fixed_letters.contains(letter))
                    .collect();
                let drive_letter = letters
                    .iter()
                    .find(|l| l.as_str() == "C:")
                    .or_else(|| letters.first())
                    .cloned()
                    .unwrap_or_default();
                let page_file = letters_contain_any(&letters, &pagefile_letters);
                let static_info = self
                    .disk_cache
                    .entry(index)
                    .or_insert_with(|| query_disk_info(index))
                    .clone();
                let read = get(1, instance).unwrap_or(0.0).max(0.0);
                let write = get(2, instance).unwrap_or(0.0).max(0.0);
                let resp_sec = get(3, instance).unwrap_or(0.0).max(0.0);
                let name = if drive_letter.is_empty() {
                    win_locale::tr_format!("磁盘 {}", index)
                } else {
                    win_locale::tr_format!("磁盘 {} ({})", index, drive_letter)
                };
                stats.insert(
                    index,
                    PerfDisk {
                        index,
                        name,
                        drive_letter,
                        model: static_info.model.clone(),
                        media: static_info.media.clone(),
                        capacity_bytes: static_info.capacity,
                        active_percent: (*active as f32).clamp(0.0, 100.0),
                        read_bytes_per_sec: read as u64,
                        write_bytes_per_sec: write as u64,
                        avg_response_ms: (resp_sec * 1000.0) as f32,
                        page_file,
                    },
                );
            }
        }

        // Fallback: if PDH did not report disks, enumerate fixed drives via Win32.
        if stats.is_empty() {
            for letter in fixed_drive_letters() {
                if let Some(index) = volume_disk_number(&letter) {
                    let static_info = self
                        .disk_cache
                        .entry(index)
                        .or_insert_with(|| query_disk_info(index))
                        .clone();
                    let page_file = pagefile_letters
                        .iter()
                        .any(|p| p.eq_ignore_ascii_case(&letter));
                    stats.entry(index).or_insert_with(|| PerfDisk {
                        index,
                        name: win_locale::tr_format!("磁盘 {} ({})", index, letter),
                        drive_letter: letter.clone(),
                        model: static_info.model.clone(),
                        media: static_info.media.clone(),
                        capacity_bytes: static_info.capacity,
                        page_file,
                        ..Default::default()
                    });
                }
            }
        }

        let mut list: Vec<PerfDisk> = stats.into_values().collect();
        list.sort_by_key(|d| d.index);
        list
    }

    fn sample_network(&mut self, now: Instant) -> Vec<PerfAdapter> {
        let rows = read_if_rows();
        let addresses = read_adapter_addresses();
        let mut adapters = Vec::new();
        let mut next_net = HashMap::new();

        for row in &rows {
            let desc = wide_array_to_string(&row.Description);
            let alias = wide_array_to_string(&row.Alias);
            let desc_lower = desc.to_ascii_lowercase();
            // GetIfTable2 also lists NDIS filter layers (WFP / QoS / Native WiFi
            // filter) as separate interfaces with the same alias; keep only the
            // underlying adapter rows.
            if desc_lower.contains("wfp ")
                || desc_lower.contains("native wifi filter")
                || desc_lower.contains("qos packet scheduler")
                || desc_lower.contains("lightweight filter")
                || desc_lower.contains("filter driver")
            {
                continue;
            }
            let (include, name, kind) = classify_adapter(&alias, &desc, row.Type, row.OperStatus);
            if !include {
                continue;
            }
            let send_bps = match self.last_net.get(&row.InterfaceIndex) {
                Some((_, prev_out, prev_at)) => {
                    let dt = now.saturating_duration_since(*prev_at).as_secs_f64();
                    if dt > 0.01 {
                        row.OutOctets.saturating_sub(*prev_out) as f64 / dt
                    } else {
                        0.0
                    }
                }
                None => 0.0,
            };
            let recv_bps = match self.last_net.get(&row.InterfaceIndex) {
                Some((prev_in, _, prev_at)) => {
                    let dt = now.saturating_duration_since(*prev_at).as_secs_f64();
                    if dt > 0.01 {
                        row.InOctets.saturating_sub(*prev_in) as f64 / dt
                    } else {
                        0.0
                    }
                }
                None => 0.0,
            };
            next_net.insert(row.InterfaceIndex, (row.InOctets, row.OutOctets, now));
            let if_luid = unsafe { row.InterfaceLuid.Value };
            let (ipv4, ipv6) = addresses
                .get(&if_luid)
                .map(|entry| (entry.ipv4.clone(), entry.ipv6.clone()))
                .unwrap_or_default();

            adapters.push(PerfAdapter {
                name,
                description: desc,
                kind: kind.to_string(),
                send_bytes_per_sec: send_bps as u64,
                receive_bytes_per_sec: recv_bps as u64,
                link_speed_bps: row.TransmitLinkSpeed.max(row.ReceiveLinkSpeed),
                ipv4,
                ipv6,
            });
        }
        self.last_net = next_net;

        adapters.sort_by_key(|a| match (a.name.as_str(), a.kind.as_str()) {
            ("Wi-Fi", _) => 0,
            ("Wi-Fi Direct", _) => 1,
            (_, "Wi-Fi") => 2,
            (_, "以太网") | (_, "Ethernet") => 3,
            _ => 4,
        });
        adapters
    }

    fn sample_gpus(&self, pdh: &[Vec<(String, f64)>]) -> Vec<PerfGpu> {
        let mut result: Vec<PerfGpu> = self
            .gpus
            .iter()
            .map(|g| PerfGpu {
                index: g.index,
                name: g.name.clone(),
                luid_high: g.luid_high,
                luid_low: g.luid_low,
                dedicated_total_bytes: g.dedicated_total,
                shared_total_bytes: g.shared_total,
                ..Default::default()
            })
            .collect();

        // Engine utilization: sum processes per (luid, engine label), cap at 100.
        let mut engine_map: HashMap<(u32, u32), HashMap<String, f64>> = HashMap::new();
        if let Some(list) = pdh.get(4) {
            for (instance, value) in list {
                let Some((high, low)) = parse_luid_from_instance(instance) else {
                    continue;
                };
                let Some(engine) =
                    engine_type_from_instance(instance).and_then(|raw| engine_label(&raw))
                else {
                    continue;
                };
                *engine_map
                    .entry((high, low))
                    .or_default()
                    .entry(engine)
                    .or_default() += value.max(0.0);
            }
        }

        let mut dedicated: HashMap<(u32, u32), f64> = HashMap::new();
        let mut shared: HashMap<(u32, u32), f64> = HashMap::new();
        if let Some(list) = pdh.get(5) {
            for (instance, value) in list {
                if let Some(key) = parse_luid_from_instance(instance) {
                    dedicated.insert(key, value.max(0.0));
                }
            }
        }
        if let Some(list) = pdh.get(6) {
            for (instance, value) in list {
                if let Some(key) = parse_luid_from_instance(instance) {
                    shared.insert(key, value.max(0.0));
                }
            }
        }

        for gpu in &mut result {
            let key = (gpu.luid_high, gpu.luid_low);
            if let Some(engines) = engine_map.get(&key) {
                let mut pairs: Vec<(String, f32)> = engines
                    .iter()
                    .map(|(label, value)| (label.clone(), (*value as f32).clamp(0.0, 100.0)))
                    .collect();
                pairs.sort_by(|a, b| a.0.cmp(&b.0));
                gpu.engines = pairs;
                gpu.utilization_percent =
                    gpu.engines.iter().map(|(_, v)| *v).fold(0.0f32, f32::max);
            }
            gpu.dedicated_used_bytes = dedicated.get(&key).copied().unwrap_or(0.0) as u64;
            gpu.shared_used_bytes = shared.get(&key).copied().unwrap_or(0.0) as u64;
        }

        result.sort_by_key(|g| g.index);
        result
    }
}

// ---------------------------------------------------------------------------
// Per-process GPU utilization (Task Manager Processes page)
// ---------------------------------------------------------------------------

/// Per-PID GPU usage derived from `\GPU Engine(*)\Utilization Percentage`.
#[derive(Clone, Debug, Default)]
pub struct ProcessGpuUsage {
    /// Combined utilization across all engines/adapter instances, `0..=100`.
    pub percent_by_pid: HashMap<u32, f32>,
    /// Busiest GPU engine label for the process (e.g. `3D`, `视频解码`).
    pub engine_by_pid: HashMap<u32, String>,
}

/// Stateful PDH sampler for per-process GPU utilization.
pub struct ProcessGpuSampler {
    engine: Option<PdhEngine>,
}

// PDH query handles are only used by the sampler that owns them.
unsafe impl Send for ProcessGpuSampler {}

impl Default for ProcessGpuSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ProcessGpuSampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessGpuSampler")
            .field("available", &self.engine.is_some())
            .finish()
    }
}

impl ProcessGpuSampler {
    pub fn new() -> Self {
        let engine = PdhEngine::new(&[r"\GPU Engine(*)\Utilization Percentage"]);
        Self { engine }
    }

    pub fn sample(&mut self) -> ProcessGpuUsage {
        let Some(engine) = self.engine.as_ref() else {
            return ProcessGpuUsage::default();
        };
        let values = engine.sample().into_iter().next().unwrap_or_default();
        parse_process_gpu_values(&values)
    }
}

/// Aggregates raw GPU Engine PDH samples into per-PID totals and busiest engine.
/// Pure helper so the parsing/aggregation rules are unit tested without PDH.
fn parse_process_gpu_values(values: &[(String, f64)]) -> ProcessGpuUsage {
    let mut per_pid: HashMap<u32, HashMap<String, f64>> = HashMap::new();
    for (instance, value) in values {
        let Some(pid) = parse_pid_from_gpu_instance(instance) else {
            continue;
        };
        let Some(raw_engine) = engine_type_from_instance(instance) else {
            continue;
        };
        let engine = engine_label(&raw_engine).unwrap_or_else(|| raw_engine.clone());
        let utilization = if value.is_finite() {
            value.clamp(0.0, 100.0)
        } else {
            0.0
        };
        *per_pid.entry(pid).or_default().entry(engine).or_default() += utilization;
    }
    let mut usage = ProcessGpuUsage::default();
    for (pid, engines) in per_pid {
        let total: f64 = engines.values().sum();
        let (busiest_engine, busiest_value) = engines
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(label, value)| (label.clone(), *value))
            .unwrap_or_default();
        let total = total.clamp(0.0, 100.0) as f32;
        if total > 0.0 {
            usage.percent_by_pid.insert(pid, total);
            if busiest_value > 0.0 {
                usage.engine_by_pid.insert(pid, busiest_engine);
            }
        }
    }
    usage
}

/// Extracts the PID from a PDH GPU Engine instance name such as
/// `pid_1234_luid_0x00000000_0x0000dec2_phys_0_eng_0_engtype_3d`.
fn parse_pid_from_gpu_instance(instance: &str) -> Option<u32> {
    let mut tokens = instance.split('_');
    while let Some(token) = tokens.next() {
        if token.eq_ignore_ascii_case("pid") {
            return tokens.next()?.parse::<u32>().ok();
        }
    }
    None
}

// ---------------------------------------------------------------------------
// PDH helper
// ---------------------------------------------------------------------------

struct PdhQuery(PDH_HQUERY);

impl Drop for PdhQuery {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.0);
        }
    }
}

struct PdhEngine {
    query: PdhQuery,
    counters: Vec<(usize, PDH_HCOUNTER)>,
    slots: usize,
}

impl PdhEngine {
    fn new(paths: &[&str]) -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        let rc = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if rc != 0 {
            return None;
        }
        let query = PdhQuery(query);
        let mut counters = Vec::new();
        for (slot, path) in paths.iter().enumerate() {
            let wide = wide(path);
            let mut counter = PDH_HCOUNTER::default();
            let rc =
                unsafe { PdhAddEnglishCounterW(query.0, PCWSTR(wide.as_ptr()), 0, &mut counter) };
            if rc == 0 {
                counters.push((slot, counter));
            }
        }
        let _ = unsafe { PdhCollectQueryData(query.0) };
        Some(Self {
            query,
            counters,
            slots: paths.len(),
        })
    }

    fn sample(&self) -> Vec<Vec<(String, f64)>> {
        let mut out = vec![Vec::new(); self.slots];
        if unsafe { PdhCollectQueryData(self.query.0) } != 0 {
            return out;
        }
        for (slot, counter) in &self.counters {
            out[*slot] = read_pdh_array(*counter);
        }
        out
    }
}

fn read_pdh_array(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
    // PDH_FMT_NOCAP100 = 0x8000 (not re-exported by windows-rs).
    let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);
    let mut size = 0u32;
    let mut count = 0u32;
    let rc = unsafe { PdhGetFormattedCounterArrayW(counter, fmt, &mut size, &mut count, None) };
    if rc != 0 && rc != PDH_MORE_DATA {
        return Vec::new();
    }
    if size == 0 || count == 0 {
        return Vec::new();
    }
    // Align the byte buffer for PDH_FMT_COUNTERVALUE_ITEM_W (contains pointers).
    let mut buf: Vec<u64> = vec![0u64; (size as usize).div_ceil(8)];
    let mut size2 = size;
    let mut count2 = count;
    let rc = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            fmt,
            &mut size2,
            &mut count2,
            Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
        )
    };
    if rc != 0 || buf.is_empty() {
        return Vec::new();
    }
    let items = buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
    let mut out = Vec::with_capacity(count2 as usize);
    for i in 0..count2 as usize {
        let item = unsafe { &*items.add(i) };
        let status = item.FmtValue.CStatus;
        if status > 1 {
            continue;
        }
        let value = unsafe { item.FmtValue.Anonymous.doubleValue };
        if !value.is_finite() {
            continue;
        }
        let name = pwstr_to_string(item.szName);
        out.push((name, value));
    }
    out
}

// ---------------------------------------------------------------------------
// CPU / memory helpers
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemProcessorPerformanceInfo {
    idle_time: i64,
    kernel_time: i64,
    user_time: i64,
    dpc_time: i64,
    interrupt_time: i64,
    interrupt_count: u32,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, ret_len: *mut u32) -> i32;
}

fn read_core_times() -> Option<Vec<CoreTimes>> {
    // SystemProcessorPerformanceInformation = 8.
    let mut needed = 0u32;
    let mut probe = [0u8; 8];
    let _ = unsafe {
        NtQuerySystemInformation(
            8,
            probe.as_mut_ptr() as *mut c_void,
            probe.len() as u32,
            &mut needed,
        )
    };
    if needed == 0 {
        return None;
    }
    let mut buf: Vec<u64> = vec![0u64; (needed as usize).div_ceil(8)];
    let status2 = unsafe {
        NtQuerySystemInformation(
            8,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * 8) as u32,
            &mut needed,
        )
    };
    if status2 < 0 {
        return None;
    }
    let count = (needed as usize) / size_of::<SystemProcessorPerformanceInfo>();
    if count == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    let raw = buf.as_ptr() as *const SystemProcessorPerformanceInfo;
    for i in 0..count {
        let info = unsafe { &*raw.add(i) };
        out.push(CoreTimes {
            idle: info.idle_time,
            kernel: info.kernel_time,
            user: info.user_time,
        });
    }
    Some(out)
}

fn read_performance_info() -> PERFORMANCE_INFORMATION {
    let mut info = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    let cb = info.cb;
    if unsafe { GetPerformanceInfo(&mut info, cb) }.is_err() {
        return PERFORMANCE_INFORMATION::default();
    }
    info
}

fn read_memory_perf(
    info: &PERFORMANCE_INFORMATION,
    page: u64,
    hardware: &MemoryHardwareInfo,
) -> PerfMemory {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GlobalMemoryStatusEx(&mut status) };
    let total = status.ullTotalPhys;
    let available = status.ullAvailPhys;
    let used = total.saturating_sub(available);
    let hardware_reserved_bytes =
        if hardware.installed_bytes > 0 && hardware.installed_bytes >= total {
            Some(hardware.installed_bytes - total)
        } else {
            None
        };
    PerfMemory {
        total_bytes: total,
        used_bytes: used,
        available_bytes: available,
        load_percent: status.dwMemoryLoad.min(100),
        committed_bytes: (info.CommitTotal as u64).saturating_mul(page),
        commit_limit_bytes: (info.CommitLimit as u64).saturating_mul(page),
        cached_bytes: (info.SystemCache as u64).saturating_mul(page),
        paged_pool_bytes: (info.KernelPaged as u64).saturating_mul(page),
        nonpaged_pool_bytes: (info.KernelNonpaged as u64).saturating_mul(page),
        speed_mts: hardware.speed_mts,
        slots_used: hardware.slots_used,
        slots_total: hardware.slots_total,
        form_factor: hardware.form_factor.clone(),
        hardware_reserved_bytes,
    }
}

fn read_memory_hardware_info() -> MemoryHardwareInfo {
    let Some(raw) = read_raw_smbios_table() else {
        return MemoryHardwareInfo::default();
    };
    parse_smbios_memory(&raw)
}

fn read_raw_smbios_table() -> Option<Vec<u8>> {
    let size = unsafe { GetSystemFirmwareTable(RSMB, 0, None) };
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let written = unsafe { GetSystemFirmwareTable(RSMB, 0, Some(&mut buf)) };
    if written == 0 || written > size {
        return None;
    }
    buf.truncate(written as usize);
    Some(buf)
}

/// Parses the raw SMBIOS table exposed by `GetSystemFirmwareTable('RSMB')` and
/// extracts the same memory metadata Windows Task Manager shows: configured
/// speed, populated/total slots, module form factor and installed capacity.
fn parse_smbios_memory(raw: &[u8]) -> MemoryHardwareInfo {
    if raw.len() < 8 {
        return MemoryHardwareInfo::default();
    }
    let table_len = u32_from(raw, 4).unwrap_or(0) as usize;
    let Some(table_end) = 8usize.checked_add(table_len) else {
        return MemoryHardwareInfo::default();
    };
    if table_end > raw.len() {
        return MemoryHardwareInfo::default();
    }
    let table = &raw[8..table_end];
    let mut info = MemoryHardwareInfo::default();
    let mut declared_slots = 0u32;
    let mut installed_bytes = 0u64;
    let mut sizes_complete = true;
    let mut speeds: Vec<u32> = Vec::new();
    let mut pos = 0usize;
    while pos + 4 <= table.len() {
        let ty = table[pos];
        if ty == 0x7F {
            break;
        }
        let len = table[pos + 1] as usize;
        if len < 4 || pos + len > table.len() {
            break;
        }
        let rec = &table[pos..pos + len];
        match ty {
            // Physical Memory Array (type 16): total memory slots on the board.
            16 if len >= 0x0F => {
                let count = u16_from(rec, 0x0D).unwrap_or(0);
                if count != 0 && count != 0xFFFF {
                    declared_slots = declared_slots.saturating_add(count as u32);
                }
            }
            // Memory Device (type 17): populated module metadata.
            17 if len >= 0x15 => {
                let raw_size = u16_from(rec, 0x0C).unwrap_or(0);
                if raw_size != 0 {
                    info.slots_used = info.slots_used.saturating_add(1);
                    if info.form_factor.is_empty()
                        && let Some(label) = smbios_form_factor(rec[0x0E])
                    {
                        info.form_factor = label.to_string();
                    }
                    let size_bytes = if raw_size == 0x7FFF {
                        if len >= 0x20 {
                            u32_from(rec, 0x1C)
                                .map(|mb| (mb & 0x7FFF_FFFF) as u64)
                                .unwrap_or(0)
                                .saturating_mul(1024 * 1024)
                        } else {
                            0
                        }
                    } else if raw_size == 0xFFFF {
                        0
                    } else {
                        raw_size as u64 * 1024 * 1024
                    };
                    if size_bytes > 0 {
                        installed_bytes = installed_bytes.saturating_add(size_bytes);
                    } else {
                        sizes_complete = false;
                    }
                    let rated = u16_from(rec, 0x15).unwrap_or(0);
                    let configured = if len >= 0x22 {
                        u16_from(rec, 0x20).unwrap_or(0)
                    } else {
                        0
                    };
                    let speed = if configured != 0 && configured != 0xFFFF {
                        configured
                    } else if rated != 0 && rated != 0xFFFF {
                        rated
                    } else {
                        0
                    };
                    if speed > 0 {
                        speeds.push(speed as u32);
                    }
                }
            }
            _ => {}
        }
        let Some(next) = smbios_next_structure(table, pos, len) else {
            break;
        };
        if next <= pos {
            break;
        }
        pos = next;
    }
    info.slots_total = declared_slots.max(info.slots_used);
    info.installed_bytes = if sizes_complete { installed_bytes } else { 0 };
    if let Some(min_speed) = speeds.into_iter().min() {
        info.speed_mts = min_speed;
    }
    info
}

fn smbios_next_structure(table: &[u8], pos: usize, formatted_len: usize) -> Option<usize> {
    let mut next = pos.checked_add(formatted_len)?;
    if next > table.len() {
        return None;
    }
    while next + 1 < table.len() {
        if table[next] == 0 && table[next + 1] == 0 {
            return Some(next + 2);
        }
        next += 1;
    }
    Some(table.len())
}

fn smbios_form_factor(code: u8) -> Option<&'static str> {
    match code {
        0x01 => Some("Other"),
        0x03 => Some("SIMM"),
        0x04 => Some("SIP"),
        0x05 => Some("Chip"),
        0x06 => Some("DIP"),
        0x07 => Some("ZIP"),
        0x08 => Some("Proprietary Card"),
        0x09 => Some("DIMM"),
        0x0A => Some("TSOP"),
        0x0B => Some("Row of chips"),
        0x0C => Some("RIMM"),
        0x0D => Some("SODIMM"),
        0x0E => Some("SRIMM"),
        0x0F => Some("FB-DIMM"),
        0x10 => Some("Die"),
        _ => None,
    }
}

fn u16_from(buf: &[u8], off: usize) -> Option<u16> {
    let b = buf.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_from(buf: &[u8], off: usize) -> Option<u32> {
    let b = buf.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_pagefile_letters() -> Vec<String> {
    const MEMORY_MGMT_KEY: &str =
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management";
    let Some(bytes) = read_reg_value(HKEY_LOCAL_MACHINE, MEMORY_MGMT_KEY, "PagingFiles") else {
        return Vec::new();
    };
    let entries = decode_multi_sz(&bytes);
    let system_drive = std::env::var("SystemRoot")
        .ok()
        .and_then(|root| root.get(0..2).map(|s| s.to_ascii_uppercase()))
        .filter(|d| is_drive_letter(d))
        .unwrap_or_else(|| "C:".to_string());
    pagefile_drive_letters(&entries, &system_drive)
}

fn decode_multi_sz(bytes: &[u8]) -> Vec<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let mut entries = Vec::new();
    let mut current: Vec<u16> = Vec::new();
    for unit in units {
        if unit == 0 {
            if !current.is_empty() {
                entries.push(String::from_utf16_lossy(&current));
                current.clear();
            }
        } else {
            current.push(unit);
        }
    }
    if !current.is_empty() {
        entries.push(String::from_utf16_lossy(&current));
    }
    entries
}

fn pagefile_drive_letters(entries: &[String], system_drive: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        let Some(prefix) = trimmed.get(0..3) else {
            continue;
        };
        let b = prefix.as_bytes();
        if b.len() != 3 || b[1] != b':' || b[2] != b'\\' {
            continue;
        }
        let drive = if b[0] == b'?' {
            system_drive.to_ascii_uppercase()
        } else if b[0].is_ascii_alphabetic() {
            format!("{}:", (b[0] as char).to_ascii_uppercase())
        } else {
            continue;
        };
        if !is_drive_letter(&drive) {
            continue;
        }
        if !out.iter().any(|d| d.eq_ignore_ascii_case(&drive)) {
            out.push(drive);
        }
    }
    out
}

fn is_drive_letter(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn letters_contain_any(letters: &[String], targets: &[String]) -> bool {
    letters.iter().any(|letter| {
        targets
            .iter()
            .any(|target| target.eq_ignore_ascii_case(letter))
    })
}

fn read_current_mhz() -> Option<u32> {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let mut buf = vec![PROCESSOR_POWER_INFORMATION::default(); logical];
    let bytes = (buf.len() * size_of::<PROCESSOR_POWER_INFORMATION>()) as u32;
    let status = unsafe {
        CallNtPowerInformation(
            ProcessorInformation,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut c_void),
            bytes,
        )
    };
    if status.0 < 0 {
        return None;
    }
    let values: Vec<u32> = buf
        .iter()
        .map(|p| p.CurrentMhz)
        .filter(|v| *v > 0)
        .collect();
    if values.is_empty() {
        None
    } else {
        Some((values.iter().map(|v| *v as u64).sum::<u64>() / values.len() as u64) as u32)
    }
}

fn read_cpu_identity() -> (String, u32) {
    let subkey = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let name = read_reg_string(HKEY_LOCAL_MACHINE, subkey, "ProcessorNameString")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown Processor".to_string());
    let mhz = read_reg_u32(HKEY_LOCAL_MACHINE, subkey, "~MHz").unwrap_or(0);
    (name, mhz)
}

fn read_cpu_topology() -> (u32, u32, u64, u64, u64) {
    let packages = lpi_records(RelationProcessorPackage);
    let core_records = lpi_records(RelationProcessorCore);
    let (l1, l2, l3) = read_cache_totals_legacy();
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1) as u32;
    let cores = core_records.len() as u32;
    let sockets = packages.len() as u32;
    (sockets.max(1), cores.max(1).min(logical), l1, l2, l3)
}

/// Sums L1/L2/L3 cache sizes via the legacy fixed-record API; more reliable
/// across all Windows builds than parsing the variable-size EX cache records.
fn read_cache_totals_legacy() -> (u64, u64, u64) {
    let mut len = 0u32;
    let _ = unsafe { GetLogicalProcessorInformation(None, &mut len) };
    if len == 0 {
        return (0, 0, 0);
    }
    let count = len as usize / size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    if count == 0 {
        return (0, 0, 0);
    }
    let mut buf = vec![SYSTEM_LOGICAL_PROCESSOR_INFORMATION::default(); count];
    let mut len2 = len;
    if unsafe { GetLogicalProcessorInformation(Some(buf.as_mut_ptr()), &mut len2) }.is_err() {
        return (0, 0, 0);
    }
    let mut l1 = 0u64;
    let mut l2 = 0u64;
    let mut l3 = 0u64;
    let valid = (len2 as usize / size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>()).min(buf.len());
    for rec in &buf[..valid] {
        if rec.Relationship != RelationCache {
            continue;
        }
        let cache = unsafe { rec.Anonymous.Cache };
        let size = cache.Size as u64;
        match cache.Level {
            1 => l1 += size,
            2 => l2 += size,
            3 => l3 += size,
            _ => {}
        }
    }
    (l1, l2, l3)
}

fn lpi_records(
    relationship: LOGICAL_PROCESSOR_RELATIONSHIP,
) -> Vec<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX> {
    let mut len = 0u32;
    let _ = unsafe { GetLogicalProcessorInformationEx(relationship, None, &mut len) };
    if len == 0 {
        return Vec::new();
    }
    let mut buf: Vec<u64> = vec![0u64; (len as usize).div_ceil(8)];
    let mut len2 = len;
    if unsafe {
        GetLogicalProcessorInformationEx(
            relationship,
            Some(buf.as_mut_ptr() as *mut SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX),
            &mut len2,
        )
    }
    .is_err()
    {
        return Vec::new();
    }
    let bytes_len = (len2 as usize).min(buf.len() * 8);
    let base = buf.as_ptr() as *const u8;
    let mut out = Vec::new();
    let mut offset = 0usize;
    // Records use a variable size (Size field); the last record may be smaller
    // than the union's full size_of, so only require the 8-byte header.
    while offset + 8 <= bytes_len {
        let rel_raw = unsafe { u32::from_le_bytes(*(base.add(offset) as *const [u8; 4])) };
        let size =
            unsafe { u32::from_le_bytes(*(base.add(offset + 4) as *const [u8; 4])) } as usize;
        if size < 8 {
            break;
        }
        if offset + size > bytes_len {
            break;
        }
        let rec = if size >= size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()
            && offset + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() <= bytes_len
        {
            unsafe {
                (base.add(offset) as *const SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX)
                    .read_unaligned()
            }
        } else {
            SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX {
                Relationship: LOGICAL_PROCESSOR_RELATIONSHIP(rel_raw as i32),
                Size: size as u32,
                ..Default::default()
            }
        };
        out.push(rec);
        offset = offset.saturating_add(size);
    }
    out
}

// ---------------------------------------------------------------------------
// Disk helpers
// ---------------------------------------------------------------------------

struct FileHandle(HANDLE);

impl Drop for FileHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn fixed_drive_letters() -> Vec<String> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for bit in 0..26u32 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let letter = format!("{}:", (b'A' + bit as u8) as char);
        let root = wide(&format!("{}\\", letter));
        if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == DRIVE_FIXED_TYPE {
            out.push(letter);
        }
    }
    out
}

fn volume_disk_number(letter: &str) -> Option<u32> {
    let device = wide(&format!(r"\\.\{}", letter));
    let handle = unsafe {
        CreateFileW(
            PCWSTR(device.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok()?;
    let handle = FileHandle(handle);
    let mut buf = [0u8; 1024];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            windows::Win32::Storage::FileSystem::IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            None,
            0,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    if ok.is_err() || returned < size_of::<u32>() as u32 {
        return None;
    }
    let count = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if count == 0 || returned < 8 + size_of::<windows::Win32::System::Ioctl::DISK_EXTENT>() as u32 {
        return None;
    }
    let disk_number = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
    Some(disk_number)
}

fn query_disk_info(index: u32) -> DiskStatic {
    let path = wide(&format!(r"\\.\PhysicalDrive{}", index));
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    }
    .ok();
    let Some(handle) = handle else {
        return DiskStatic::default();
    };
    let handle = FileHandle(handle);

    let mut model = String::new();
    let mut capacity = 0u64;

    // Device descriptor (vendor/product/bus type).
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: windows::Win32::System::Ioctl::PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut buf = [0u8; 1024];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query as *const _ as *const c_void),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(buf.as_mut_ptr() as *mut c_void),
            buf.len() as u32,
            Some(&mut returned),
            None,
        )
    };
    let mut bus_type = 0u32;
    if ok.is_ok() && returned as usize >= size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        let desc = unsafe { &*(buf.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR) };
        bus_type = desc.BusType.0 as u32;
        let vendor = ascii_cstr(&buf[..returned as usize], desc.VendorIdOffset as usize);
        let product = ascii_cstr(&buf[..returned as usize], desc.ProductIdOffset as usize);
        model = format!("{} {}", vendor, product).trim().to_string();
    }

    // Seek penalty -> SSD vs HDD.
    let query_seek = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: windows::Win32::System::Ioctl::PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut seek = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned_seek = 0u32;
    let ok_seek = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(&query_seek as *const _ as *const c_void),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            Some(&mut seek as *mut _ as *mut c_void),
            size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            Some(&mut returned_seek),
            None,
        )
    };
    let is_ssd = if ok_seek.is_ok() && returned_seek > 0 {
        seek.IncursSeekPenalty == 0
    } else {
        bus_type == 17
    };
    let bus = match bus_type {
        17 => "NVMe",
        11 => "SATA",
        7 => "USB",
        10 => "SAS",
        8 => "RAID",
        _ => "",
    };
    let kind = if is_ssd { "SSD" } else { "HDD" };
    let media = if bus.is_empty() {
        kind.to_string()
    } else {
        format!("{} ({})", kind, bus)
    };

    // Physical capacity. Some systems reject IOCTL_DISK_GET_LENGTH_INFO on a
    // zero-access handle; retry with FILE_READ_ATTRIBUTES, then fall back to
    // summing the fixed volumes that map to this physical disk.
    let mut length = GET_LENGTH_INFORMATION::default();
    let mut returned_len = 0u32;
    let ok_len = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_DISK_GET_LENGTH_INFO,
            None,
            0,
            Some(&mut length as *mut _ as *mut c_void),
            size_of::<GET_LENGTH_INFORMATION>() as u32,
            Some(&mut returned_len),
            None,
        )
    };
    if ok_len.is_ok() && length.Length > 0 {
        capacity = length.Length as u64;
    }
    if capacity == 0
        && let Ok(handle_attr) = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
    {
        let handle_attr = FileHandle(handle_attr);
        let mut length_attr = GET_LENGTH_INFORMATION::default();
        let mut returned_attr = 0u32;
        let ok_attr = unsafe {
            DeviceIoControl(
                handle_attr.0,
                IOCTL_DISK_GET_LENGTH_INFO,
                None,
                0,
                Some(&mut length_attr as *mut _ as *mut c_void),
                size_of::<GET_LENGTH_INFORMATION>() as u32,
                Some(&mut returned_attr),
                None,
            )
        };
        if ok_attr.is_ok() && length_attr.Length > 0 {
            capacity = length_attr.Length as u64;
        }
    }
    if capacity == 0 {
        let mut geom = DISK_GEOMETRY_EX::default();
        let mut returned_geom = 0u32;
        let ok_geom = unsafe {
            DeviceIoControl(
                handle.0,
                IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
                None,
                0,
                Some(&mut geom as *mut _ as *mut c_void),
                size_of::<DISK_GEOMETRY_EX>() as u32,
                Some(&mut returned_geom),
                None,
            )
        };
        if ok_geom.is_ok() && geom.DiskSize > 0 {
            capacity = geom.DiskSize as u64;
        }
    }
    if capacity == 0 {
        for letter in fixed_drive_letters() {
            if volume_disk_number(&letter) == Some(index) {
                let root = wide(&format!("{}\\", letter));
                let mut free_available = 0u64;
                let mut total = 0u64;
                let mut free_total = 0u64;
                if unsafe {
                    GetDiskFreeSpaceExW(
                        PCWSTR(root.as_ptr()),
                        Some(&mut free_available),
                        Some(&mut total),
                        Some(&mut free_total),
                    )
                }
                .is_ok()
                {
                    capacity = capacity.saturating_add(total);
                }
            }
        }
    }

    DiskStatic {
        model,
        media,
        capacity,
    }
}

// ---------------------------------------------------------------------------
// Network helpers
// ---------------------------------------------------------------------------

fn read_if_rows() -> Vec<MIB_IF_ROW2> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    let rc = unsafe { GetIfTable2(&mut table) };
    if rc.0 != 0 || table.is_null() {
        return Vec::new();
    }
    let rows = unsafe {
        let count = (*table).NumEntries as usize;
        let slice = std::slice::from_raw_parts((*table).Table.as_ptr(), count);
        slice.to_vec()
    };
    unsafe { FreeMibTable(table as *const c_void) };
    rows
}

struct AdapterAddressEntry {
    ipv4: String,
    ipv6: String,
    friendly: String,
}

/// (LUID -> addresses + friendly name), limited to adapters that the IP stack
/// actually knows about (filters stale/ghost NDIS entries that remain in the
/// TCP/IP registry after a device was removed).
fn read_adapter_addresses() -> HashMap<u64, AdapterAddressEntry> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = 16 * 1024u32;
    let mut buf: Vec<u8> = vec![0; size as usize];
    let mut rc = unsafe {
        GetAdaptersAddresses(
            0,
            flags,
            None,
            Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
            &mut size,
        )
    };
    if rc == 111 {
        // ERROR_BUFFER_OVERFLOW
        buf = vec![0; size as usize];
        rc = unsafe {
            GetAdaptersAddresses(
                0,
                flags,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut size,
            )
        };
    }
    if rc != 0 {
        return HashMap::new();
    }
    let mut map = HashMap::new();
    let mut ptr = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    let mut guard = 0;
    while !ptr.is_null() && guard < 256 {
        guard += 1;
        let friendly = unsafe { pwstr_to_string((*ptr).FriendlyName) };
        let mut ipv4 = String::new();
        let mut ipv6 = String::new();
        let mut unicast = unsafe { (*ptr).FirstUnicastAddress };
        let mut inner_guard = 0;
        while !unicast.is_null() && inner_guard < 64 {
            inner_guard += 1;
            let addr = unsafe { (*unicast).Address };
            let len = addr.iSockaddrLength as usize;
            if !addr.lpSockaddr.is_null() && len >= 4 {
                let bytes =
                    unsafe { std::slice::from_raw_parts(addr.lpSockaddr as *const u8, len) };
                let family = u16::from_ne_bytes([bytes[0], bytes[1]]);
                if family == 2 && len >= 8 {
                    // AF_INET: sockaddr_in.sin_addr bytes are already in network order.
                    let candidate = format!("{}.{}.{}.{}", bytes[4], bytes[5], bytes[6], bytes[7]);
                    if ipv4.is_empty()
                        || (ipv4.starts_with("169.254") && !candidate.starts_with("169.254"))
                    {
                        ipv4 = candidate;
                    }
                } else if family == 23 && len >= 24 && ipv6.is_empty() {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(&bytes[8..24]);
                    let seg: Vec<String> = octets
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| format!("{:X}", u16::from_be_bytes([c[0], c[1]])))
                        .collect();
                    let candidate = seg.join(":");
                    if !candidate.starts_with("FE80") {
                        ipv6 = candidate;
                    }
                }
            }
            unicast = unsafe { (*unicast).Next };
        }
        map.insert(
            unsafe { (*ptr).Luid.Value },
            AdapterAddressEntry {
                ipv4,
                ipv6,
                friendly,
            },
        );
        ptr = unsafe { (*ptr).Next };
    }
    map
}

/// Maps the stable adapter-kind tags used for classification to the active UI
/// language. Logic must compare the stable tags, never this display string.
pub fn localize_adapter_kind(kind: &str) -> String {
    match kind {
        "以太网" => win_locale::tr("以太网").to_string(),
        "蓝牙" => win_locale::tr("蓝牙").to_string(),
        "虚拟以太网" => win_locale::tr("虚拟以太网").to_string(),
        _ => kind.to_string(),
    }
}

fn classify_adapter(
    alias: &str,
    description: &str,
    if_type: u32,
    status: windows::Win32::NetworkManagement::Ndis::IF_OPER_STATUS,
) -> (bool, String, &'static str) {
    if status != IfOperStatusUp {
        return (false, String::new(), "");
    }
    let desc_l = description.to_ascii_lowercase();
    let alias_l = alias.to_ascii_lowercase();
    let is_wifi_direct = desc_l.contains("wi-fi direct");
    let is_wifi = !is_wifi_direct
        && (if_type == 71
            || desc_l.contains("wi-fi")
            || desc_l.contains("wlan")
            || desc_l.contains("wireless"));
    let is_ethernet = if_type == 6 || desc_l.contains("ethernet") || desc_l.contains("gbe");
    if !is_wifi_direct && !is_wifi && !is_ethernet {
        return (false, String::new(), "");
    }
    if !is_wifi_direct {
        let blocked = [
            "virtual",
            "hyper-v",
            "tailscale",
            "loopback",
            "pseudo",
            "bluetooth",
            "kernel debug",
            "vswitch",
            "teredo",
            "6to4",
            "isatap",
            "tunnel adapter",
            "ip-https",
            "wan miniport",
            "wintun",
            "wireguard",
        ];
        if blocked
            .iter()
            .any(|b| desc_l.contains(b) || alias_l.contains(b))
        {
            return (false, String::new(), "");
        }
    }
    if is_wifi_direct {
        return (true, "Wi-Fi Direct".to_string(), "Wi-Fi");
    }
    if is_wifi {
        return (true, "Wi-Fi".to_string(), "Wi-Fi");
    }
    let name = if alias.is_empty() {
        win_locale::tr("以太网").to_string()
    } else {
        alias.to_string()
    };
    (true, name, "以太网")
}

/// Every real network adapter (including disconnected and virtual adapters)
/// for the Settings pages, independently of the filtered Task Manager list.
#[derive(Clone, Debug)]
pub struct SettingsAdapter {
    pub name: String,
    pub description: String,
    pub kind: String,
    pub ipv4: String,
    pub ipv6: String,
    pub link_speed_bps: u64,
    pub up: bool,
    pub virtual_like: bool,
}

pub fn network_adapters_for_settings() -> Vec<SettingsAdapter> {
    let rows = read_if_rows();
    let addresses = read_adapter_addresses();
    let mut adapters: Vec<SettingsAdapter> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in &rows {
        let desc = wide_array_to_string(&row.Description);
        let alias = wide_array_to_string(&row.Alias);
        let dl = desc.to_ascii_lowercase();
        let al = alias.to_ascii_lowercase();
        if desc.is_empty() {
            continue;
        }
        if dl.contains("wfp ")
            || dl.contains("native wifi filter")
            || dl.contains("qos packet scheduler")
            || dl.contains("lightweight filter")
            || dl.contains("filter driver")
            || dl.contains("extension filter")
            || dl.contains("switch extension")
            || dl.contains("kernel debug")
            || dl.contains("loopback")
            || dl.contains("wan miniport")
            || dl.contains("teredo")
            || dl.contains("isatap")
            || dl.contains("6to4")
            || dl.contains("ip-https")
            || dl.contains("tunnel adapter")
            || dl.contains("local area connection* ")
            || al.starts_with("local area connection* ")
            || dl.contains("wi-fi direct")
            || al.starts_with("本地连接* ")
        {
            continue;
        }
        // GetIfTable2 can keep stale/ghost NDIS rows after a NIC driver is
        // removed or replaced. The IP stack's adapter list is authoritative;
        // only expose adapters that appear there.
        let Some(entry) = addresses.get(&unsafe { row.InterfaceLuid.Value }) else {
            continue;
        };
        let is_wifi_direct = dl.contains("wi-fi direct");
        let is_wifi = !is_wifi_direct
            && (row.Type == 71
                || dl.contains("wi-fi")
                || dl.contains("wlan")
                || dl.contains("wireless"));
        let virtual_like = dl.contains("virtual")
            || dl.contains("hyper-v")
            || dl.contains("vethernet")
            || dl.contains("virtio")
            || al.contains("vethernet");
        let kind = if is_wifi {
            "Wi-Fi"
        } else if dl.contains("bluetooth") {
            "蓝牙"
        } else if virtual_like {
            "虚拟以太网"
        } else {
            "以太网"
        };
        let name = if alias.is_empty() {
            if !entry.friendly.is_empty() {
                entry.friendly.clone()
            } else if is_wifi {
                "Wi-Fi".to_string()
            } else {
                win_locale::tr("以太网").to_string()
            }
        } else {
            alias
        };
        if !seen.insert((name.to_ascii_lowercase(), desc.to_ascii_lowercase())) {
            continue;
        }
        let (ipv4, ipv6) = (entry.ipv4.clone(), entry.ipv6.clone());
        adapters.push(SettingsAdapter {
            name,
            description: desc,
            kind: kind.to_string(),
            ipv4,
            ipv6,
            link_speed_bps: row.TransmitLinkSpeed.max(row.ReceiveLinkSpeed),
            up: row.OperStatus == IfOperStatusUp,
            virtual_like,
        });
    }
    adapters.sort_by_key(|a| {
        (
            !a.up,
            a.virtual_like,
            match a.kind.as_str() {
                "Wi-Fi" => 0,
                "以太网" => 1,
                "蓝牙" => 2,
                _ => 3,
            },
            a.name.clone(),
        )
    });
    adapters
}

// ---------------------------------------------------------------------------
// GPU helpers
// ---------------------------------------------------------------------------

fn enumerate_gpus() -> Vec<GpuStatic> {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut adapter_index = 0u32;
    let mut display_index = 0u32;
    loop {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(adapter_index) }) else {
            break;
        };
        adapter_index += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let name = wide_array_to_string(&desc.Description);
        let name = name.trim().to_string();
        if name.is_empty() || out.iter().any(|existing: &GpuStatic| existing.name == name) {
            continue;
        }
        out.push(GpuStatic {
            index: display_index,
            name,
            luid_high: desc.AdapterLuid.HighPart as u32,
            luid_low: desc.AdapterLuid.LowPart,
            dedicated_total: desc.DedicatedVideoMemory as u64,
            shared_total: desc.SharedSystemMemory as u64,
        });
        display_index += 1;
        if adapter_index > 32 {
            break;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Parsing / string helpers
// ---------------------------------------------------------------------------

fn parse_disk_index(instance: &str) -> Option<u32> {
    let first = instance.split_whitespace().next()?;
    first.parse::<u32>().ok()
}

/// Extracts `(luid_high, luid_low)` from PDH GPU instance names such as
/// `pid_1_luid_0x00000000_0x0000dec2_phys_0_eng_0_engtype_3d`
/// or `luid_0x00000000_0x0000dec2_phys_0`.
fn parse_luid_from_instance(instance: &str) -> Option<(u32, u32)> {
    let tokens: Vec<&str> = instance.split('_').collect();
    let pos = tokens.iter().position(|t| t.eq_ignore_ascii_case("luid"))?;
    let high_tok = tokens.get(pos + 1)?;
    let low_tok = tokens.get(pos + 2)?;
    let high = u32::from_str_radix(
        high_tok.trim_start_matches("0x").trim_start_matches("0X"),
        16,
    )
    .ok()?;
    let low = u32::from_str_radix(
        low_tok.trim_start_matches("0x").trim_start_matches("0X"),
        16,
    )
    .ok()?;
    Some((high, low))
}

fn engine_type_from_instance(instance: &str) -> Option<String> {
    let tokens: Vec<&str> = instance.split('_').collect();
    let pos = tokens
        .iter()
        .position(|t| t.eq_ignore_ascii_case("engtype"))?;
    let raw = tokens.get(pos + 1..)?.join("_");
    if raw.is_empty() { None } else { Some(raw) }
}

fn engine_label(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("3d") {
        Some("3D".to_string())
    } else if lower == "copy" {
        Some(win_locale::tr("复制").to_string())
    } else if lower.contains("video decode") || lower.contains("videodecode") {
        Some(win_locale::tr("视频解码").to_string())
    } else if lower.contains("video encode") || lower.contains("videoencode") {
        Some(win_locale::tr("视频编码").to_string())
    } else if lower.contains("video processing") || lower.contains("videoprocessing") {
        Some(win_locale::tr("视频处理").to_string())
    } else if lower.contains("video codec") {
        Some(win_locale::tr("视频编解码").to_string())
    } else if lower.contains("compute") || lower.contains("cuda") {
        Some(win_locale::tr("计算").to_string())
    } else {
        None
    }
}

fn read_reg_string(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    let bytes = read_reg_value(root, subkey, value)?;
    let mut units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    Some(String::from_utf16_lossy(&units))
}

fn read_reg_u32(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let bytes = read_reg_value(root, subkey, value)?;
    if bytes.len() < 4 {
        return None;
    }
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_reg_value(root: HKEY, subkey: &str, value: &str) -> Option<Vec<u8>> {
    let subkey_w = wide(subkey);
    let mut key = HKEY::default();
    let rc = unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), None, KEY_READ, &mut key) };
    if rc.0 != 0 {
        return None;
    }
    let name_w = wide(value);
    let mut ty = REG_VALUE_TYPE(0);
    let mut size = 0u32;
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            None,
            Some(&mut size),
        )
    };
    if rc.0 != 0 || size == 0 {
        unsafe {
            let _ = RegCloseKey(key);
        }
        return None;
    }
    if ty != REG_SZ && ty != REG_DWORD && ty != REG_MULTI_SZ {
        unsafe {
            let _ = RegCloseKey(key);
        }
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let rc = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if rc.0 != 0 {
        return None;
    }
    buf.truncate(size as usize);
    Some(buf)
}

fn ascii_cstr(buf: &[u8], offset: usize) -> String {
    if offset == 0 || offset >= buf.len() {
        return String::new();
    }
    let slice = &buf[offset..];
    let end = slice.iter().position(|b| *b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim().to_string()
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_array_to_string(units: &[u16]) -> String {
    let len = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

fn pwstr_to_string(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while len < 1024 && *ptr.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr.0, len);
        String::from_utf16_lossy(slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdh_instance_names() {
        assert_eq!(parse_disk_index("0 c: d:"), Some(0));
        assert_eq!(parse_disk_index("_total"), None);
        assert_eq!(
            parse_luid_from_instance(
                "pid_11392_luid_0x00000000_0x0000dec2_phys_0_eng_0_engtype_3d"
            ),
            Some((0, 0xdec2))
        );
        assert_eq!(
            parse_luid_from_instance("luid_0x00000000_0x0000f6cf_phys_0"),
            Some((0, 0xf6cf))
        );
        assert_eq!(
            engine_type_from_instance(
                "pid_1_luid_0x00000000_0x0000dec2_phys_0_eng_10_engtype_video codec 0"
            )
            .as_deref(),
            Some("video codec 0")
        );
        assert_eq!(engine_label("3d").as_deref(), Some("3D"));
        assert_eq!(engine_label("copy").as_deref(), Some("复制"));
        assert_eq!(engine_label("video decode").as_deref(), Some("视频解码"));
        assert_eq!(engine_label("video codec 0").as_deref(), Some("视频编解码"));
        assert_eq!(engine_label("security"), None);
    }

    #[test]
    fn aggregates_gpu_engine_utilization_per_pid() {
        let values = vec![
            (
                "pid_1234_luid_0x0_0x1_phys_0_eng_0_engtype_3d".to_string(),
                40.0,
            ),
            (
                "pid_1234_luid_0x0_0x1_phys_0_eng_1_engtype_copy".to_string(),
                12.5,
            ),
            (
                "pid_4321_luid_0x0_0x1_phys_0_eng_2_engtype_video decode".to_string(),
                3.0,
            ),
            (
                "pid_9000_luid_0x0_0x1_phys_0_eng_0_engtype_3d".to_string(),
                80.0,
            ),
            (
                "pid_9000_luid_0x0_0x1_phys_0_eng_1_engtype_copy".to_string(),
                60.0,
            ),
            ("luid_0x0_0x1_phys_0".to_string(), 99.0),
        ];
        let usage = parse_process_gpu_values(&values);
        assert_eq!(usage.percent_by_pid.get(&1234), Some(&52.5));
        assert_eq!(
            usage.engine_by_pid.get(&1234).map(String::as_str),
            Some("3D")
        );
        assert_eq!(usage.percent_by_pid.get(&4321), Some(&3.0));
        assert_eq!(
            usage.engine_by_pid.get(&4321).map(String::as_str),
            Some("视频解码")
        );
        // Combined utilization is capped at 100%.
        assert_eq!(usage.percent_by_pid.get(&9000), Some(&100.0));
        assert_eq!(
            usage.engine_by_pid.get(&9000).map(String::as_str),
            Some("3D")
        );
        assert_eq!(usage.percent_by_pid.len(), 3);
        assert_eq!(parse_pid_from_gpu_instance("pid_77_luid_0x0_0x0"), Some(77));
        assert_eq!(parse_pid_from_gpu_instance("not-a-pid"), None);
    }

    fn push_smbios_struct(out: &mut Vec<u8>, ty: u8, len: usize, fill: impl FnOnce(&mut [u8])) {
        let start = out.len();
        out.resize(start + len, 0);
        out[start] = ty;
        out[start + 1] = len as u8;
        fill(&mut out[start..start + len]);
        out.extend_from_slice(&[0, 0]);
    }

    fn wrap_smbios(table: &[u8]) -> Vec<u8> {
        let mut raw = vec![0u8; 8];
        raw[4..8].copy_from_slice(&(table.len() as u32).to_le_bytes());
        raw.extend_from_slice(table);
        raw
    }

    #[test]
    fn filters_wan_miniport_pseudo_adapters() {
        let (include, name, kind) =
            classify_adapter("本地连接* 7", "WAN Miniport (IP)", 6, IfOperStatusUp);
        assert!(!include);
        assert!(name.is_empty());
        assert!(kind.is_empty());
        let (include, name, kind) = classify_adapter(
            "Wi-Fi",
            "Intel(R) Wi-Fi 6E AX210 160MHz",
            71,
            IfOperStatusUp,
        );
        assert!(include);
        assert_eq!(name, "Wi-Fi");
        assert_eq!(kind, "Wi-Fi");
    }

    #[test]
    fn parses_smbios_memory_speed_slots_form_factor_and_capacity() {
        let mut table = Vec::new();
        push_smbios_struct(&mut table, 16, 0x0F, |r| {
            r[0x0D..0x0F].copy_from_slice(&2u16.to_le_bytes());
        });
        push_smbios_struct(&mut table, 17, 0x22, |r| {
            r[0x0C..0x0E].copy_from_slice(&32768u16.to_le_bytes());
            r[0x0E] = 0x0D; // SODIMM
            r[0x15..0x17].copy_from_slice(&4800u16.to_le_bytes());
            r[0x20..0x22].copy_from_slice(&5600u16.to_le_bytes());
        });
        push_smbios_struct(&mut table, 17, 0x22, |r| {
            r[0x0C..0x0E].copy_from_slice(&32768u16.to_le_bytes());
            r[0x0E] = 0x0D;
            r[0x15..0x17].copy_from_slice(&5600u16.to_le_bytes());
            r[0x20..0x22].copy_from_slice(&5600u16.to_le_bytes());
        });
        push_smbios_struct(&mut table, 0x7F, 4, |_| {});
        let info = parse_smbios_memory(&wrap_smbios(&table));
        assert_eq!(
            info.speed_mts, 5600,
            "configured speed wins over rated speed"
        );
        assert_eq!(info.slots_used, 2);
        assert_eq!(info.slots_total, 2);
        assert_eq!(info.form_factor, "SODIMM");
        assert_eq!(info.installed_bytes, 64 * 1024 * 1024 * 1024);
    }

    #[test]
    fn smbios_memory_falls_back_to_rated_speed_and_skips_empty_slots() {
        let mut table = Vec::new();
        push_smbios_struct(&mut table, 16, 0x0F, |r| {
            r[0x0D..0x0F].copy_from_slice(&4u16.to_le_bytes());
        });
        // Empty slot must not count as populated and must not produce a speed.
        push_smbios_struct(&mut table, 17, 0x22, |r| {
            r[0x0E] = 0x09;
            r[0x15..0x17].copy_from_slice(&3200u16.to_le_bytes());
        });
        push_smbios_struct(&mut table, 17, 0x22, |r| {
            r[0x0C..0x0E].copy_from_slice(&16384u16.to_le_bytes());
            r[0x0E] = 0x09; // DIMM
            r[0x15..0x17].copy_from_slice(&3200u16.to_le_bytes());
            r[0x20..0x22].copy_from_slice(&0xFFFFu16.to_le_bytes());
        });
        let info = parse_smbios_memory(&wrap_smbios(&table));
        assert_eq!(info.speed_mts, 3200);
        assert_eq!(info.slots_used, 1);
        assert_eq!(info.slots_total, 4);
        assert_eq!(info.form_factor, "DIMM");
        assert_eq!(info.installed_bytes, 16 * 1024 * 1024 * 1024);

        assert_eq!(parse_smbios_memory(&[]).speed_mts, 0);
        assert_eq!(parse_smbios_memory(&[0u8; 8]).slots_total, 0);
    }

    #[test]
    fn resolves_pagefile_drive_letters_including_system_placeholder() {
        let entries = vec![
            r"D:\pagefile.sys 0 0".to_string(),
            r"?:\pagefile.sys".to_string(),
            r"d:\pagefile.sys".to_string(),
            "none".to_string(),
        ];
        assert_eq!(
            pagefile_drive_letters(&entries, "C:"),
            vec!["D:".to_string(), "C:".to_string()]
        );
        assert!(pagefile_drive_letters(&["none".to_string()], "C:").is_empty());
        assert!(letters_contain_any(
            &["C:".to_string(), "D:".to_string()],
            &["D:".to_string()]
        ));
    }

    #[test]
    fn perf_sampler_collects_live_resources() {
        let mut sampler = PerfSampler::new();
        let first = sampler.sample();
        assert!(first.cpu.logical > 0);
        assert_eq!(first.cpu.per_core_percent.len(), first.cpu.logical as usize);
        assert!(!first.cpu.name.is_empty(), "cpu name");
        assert!(first.memory.total_bytes > 0, "memory total");
        assert!(first.memory.used_bytes <= first.memory.total_bytes);
        assert!(first.memory.commit_limit_bytes >= first.memory.committed_bytes);
        if first.memory.slots_used > 0 {
            assert!(first.memory.slots_total >= first.memory.slots_used);
        }
        assert!(
            !first.disks.is_empty(),
            "expected at least one physical disk"
        );
        assert!(
            first.disks.iter().any(|d| d.capacity_bytes > 0),
            "disk capacity: {:?}",
            first.disks
        );
        for adapter in &first.adapters {
            assert!(!adapter.name.is_empty());
        }
        for gpu in &first.gpus {
            assert!(!gpu.name.is_empty());
            assert!(gpu.dedicated_total_bytes > 0 || gpu.shared_total_bytes > 0);
        }

        std::thread::sleep(std::time::Duration::from_millis(250));
        let second = sampler.sample();
        assert!(second.cpu.percent >= 0.0 && second.cpu.percent <= 100.0);
        assert!(
            second
                .cpu
                .per_core_percent
                .iter()
                .all(|v| (0.0..=100.0).contains(v))
        );
        assert!(second.cpu.uptime_secs > 0);
    }
}
