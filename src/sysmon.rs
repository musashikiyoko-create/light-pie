use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetLogicalDriveStringsW, GetVolumeInformationW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_SZ, RegCloseKey, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::{
    GetProcessIoCounters, GetProcessTimes, GetSystemTimes, IO_COUNTERS, OpenProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess,
};
use windows::core::{PCSTR, PCWSTR, PWSTR, w};

const HISTORY_LEN: usize = 56;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DiskEntry {
    pub root: String,
    pub label: String,
    pub used_gb: f32,
    pub total_gb: f32,
    pub free_gb: f32,
    pub pct: f32,
}

#[derive(Debug, Clone)]
pub struct HardwareSnapshot {
    // CPU
    pub cpu_name: String,
    pub cpu_base_mhz: u32,
    pub cpu_pct: f32,
    pub cpu_cores: Vec<f32>,
    pub cpu_hist: Vec<f32>,
    pub process_count: u32,
    pub thread_count: u32,
    pub handle_count: u32,
    pub uptime_secs: u64,

    // Memory
    pub ram_pct: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub ram_avail_gb: f32,
    pub commit_used_gb: f32,
    pub commit_limit_gb: f32,
    pub cached_gb: f32,
    pub paged_pool_mb: f32,
    pub nonpaged_pool_mb: f32,
    pub ram_hist: Vec<f32>,

    // GPU (NVML)
    pub gpu_available: bool,
    pub gpu_name: String,
    pub gpu_full_name: String,
    pub gpu_driver: String,
    pub gpu_pct: f32,
    pub gpu_mem_util_pct: u32,
    pub gpu_temp_c: u32,
    pub gpu_vram_used_gb: f32,
    pub gpu_vram_total_gb: f32,
    pub gpu_watts: f32,
    pub gpu_power_limit_w: f32,
    pub gpu_clock_mhz: u32,
    pub gpu_mem_clock_mhz: u32,
    pub gpu_pcie_gen: u32,
    pub gpu_pcie_width: u32,
    pub gpu_hist: Vec<f32>,

    // Storage
    pub disks: Vec<DiskEntry>,
    pub disk_read_mbs: f32,
    pub disk_write_mbs: f32,
    pub disk_hist: Vec<f32>,

    // Network
    pub net_adapter: String,
    pub net_link_mbps: u32,
    pub net_down_kbs: f32,
    pub net_up_kbs: f32,
    pub net_rx_total_gb: f32,
    pub net_tx_total_gb: f32,
    pub net_down_hist: Vec<f32>,
    pub net_up_hist: Vec<f32>,
}

impl Default for HardwareSnapshot {
    fn default() -> Self {
        Self {
            cpu_name: String::new(),
            cpu_base_mhz: 0,
            cpu_pct: 0.0,
            cpu_cores: Vec::new(),
            cpu_hist: vec![0.0; HISTORY_LEN],
            process_count: 0,
            thread_count: 0,
            handle_count: 0,
            uptime_secs: 0,
            ram_pct: 0.0,
            ram_used_gb: 0.0,
            ram_total_gb: 0.0,
            ram_avail_gb: 0.0,
            commit_used_gb: 0.0,
            commit_limit_gb: 0.0,
            cached_gb: 0.0,
            paged_pool_mb: 0.0,
            nonpaged_pool_mb: 0.0,
            ram_hist: vec![0.0; HISTORY_LEN],
            gpu_available: false,
            gpu_name: String::new(),
            gpu_full_name: String::new(),
            gpu_driver: String::new(),
            gpu_pct: 0.0,
            gpu_mem_util_pct: 0,
            gpu_temp_c: 0,
            gpu_vram_used_gb: 0.0,
            gpu_vram_total_gb: 0.0,
            gpu_watts: 0.0,
            gpu_power_limit_w: 0.0,
            gpu_clock_mhz: 0,
            gpu_mem_clock_mhz: 0,
            gpu_pcie_gen: 0,
            gpu_pcie_width: 0,
            gpu_hist: vec![0.0; HISTORY_LEN],
            disks: Vec::new(),
            disk_read_mbs: 0.0,
            disk_write_mbs: 0.0,
            disk_hist: vec![0.0; HISTORY_LEN],
            net_adapter: String::new(),
            net_link_mbps: 0,
            net_down_kbs: 0.0,
            net_up_kbs: 0.0,
            net_rx_total_gb: 0.0,
            net_tx_total_gb: 0.0,
            net_down_hist: vec![0.0; HISTORY_LEN],
            net_up_hist: vec![0.0; HISTORY_LEN],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f32,
    pub mem_mb: f32,
    pub io_kbs: f32,
}

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SysProcPerfInfo {
    idle_time: i64,
    kernel_time: i64,
    user_time: i64,
    dpc_time: i64,
    interrupt_time: i64,
    interrupt_count: u32,
    _pad: u32,
}

type NtQuerySystemInfoFn = unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> i32;

struct NvmlApi {
    device: *mut c_void,
    name: String,
    full_name: String,
    driver: String,
    get_util: unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32,
    get_mem: unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32,
    get_temp: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32,
    get_power: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    get_power_limit: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    get_clock: Option<unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32>,
    get_pcie_gen: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
    get_pcie_width: Option<unsafe extern "C" fn(*mut c_void, *mut u32) -> i32>,
}

impl NvmlApi {
    fn load() -> Option<Self> {
        unsafe {
            let module = LoadLibraryW(w!("nvml.dll")).ok()?;
            type InitFn = unsafe extern "C" fn() -> i32;
            type GetHandleFn = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
            type GetNameFn = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> i32;
            type GetDriverFn = unsafe extern "C" fn(*mut u8, u32) -> i32;

            let init: InitFn = std::mem::transmute(GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlInit_v2".as_ptr() as *const u8),
            )?);
            if init() != 0 {
                return None;
            }

            let get_handle: GetHandleFn = std::mem::transmute(GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetHandleByIndex_v2".as_ptr() as *const u8),
            )?);
            let mut device = std::ptr::null_mut();
            if get_handle(0, &mut device) != 0 || device.is_null() {
                return None;
            }

            let get_util = std::mem::transmute(GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetUtilizationRates".as_ptr() as *const u8),
            )?);
            let get_mem = std::mem::transmute(GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetMemoryInfo".as_ptr() as *const u8),
            )?);
            let get_temp = std::mem::transmute(GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetTemperature".as_ptr() as *const u8),
            )?);
            let get_power = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetPowerUsage".as_ptr() as *const u8),
            )
            .map(|p| std::mem::transmute(p));
            let get_power_limit = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetEnforcedPowerLimit".as_ptr() as *const u8),
            )
            .map(|p| std::mem::transmute(p));
            let get_clock = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetClockInfo".as_ptr() as *const u8),
            )
            .map(|p| std::mem::transmute(p));
            let get_pcie_gen = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetCurrPcieLinkGeneration".as_ptr() as *const u8),
            )
            .map(|p| std::mem::transmute(p));
            let get_pcie_width = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetCurrPcieLinkWidth".as_ptr() as *const u8),
            )
            .map(|p| std::mem::transmute(p));

            let mut full_name = "GPU".to_string();
            let mut name = "GPU".to_string();
            if let Some(p) = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlDeviceGetName".as_ptr() as *const u8),
            ) {
                let get_name: GetNameFn = std::mem::transmute(p);
                let mut buf = [0u8; 96];
                if get_name(device, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    let raw = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                    if !raw.is_empty() {
                        full_name = raw.clone();
                        name = raw
                            .replace("NVIDIA GeForce ", "")
                            .replace(" Laptop GPU", "");
                    }
                }
            }

            let mut driver = String::new();
            if let Some(p) = GetProcAddress(
                module,
                PCSTR::from_raw(c"nvmlSystemGetDriverVersion".as_ptr() as *const u8),
            ) {
                let get_drv: GetDriverFn = std::mem::transmute(p);
                let mut buf = [0u8; 64];
                if get_drv(buf.as_mut_ptr(), buf.len() as u32) == 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    driver = String::from_utf8_lossy(&buf[..end]).trim().to_string();
                }
            }

            Some(Self {
                device,
                name,
                full_name,
                driver,
                get_util,
                get_mem,
                get_temp,
                get_power,
                get_power_limit,
                get_clock,
                get_pcie_gen,
                get_pcie_width,
            })
        }
    }
}

pub struct SystemSampler {
    cpu_name: String,
    cpu_base_mhz: u32,
    nt_query_sys: Option<NtQuerySystemInfoFn>,
    prev_idle: u64,
    prev_total: u64,
    prev_cores: Vec<(u64, u64)>,
    cpu_ring: VecDeque<f32>,
    ram_ring: VecDeque<f32>,
    gpu_ring: VecDeque<f32>,
    disk_ring: VecDeque<f32>,
    net_down_ring: VecDeque<f32>,
    net_up_ring: VecDeque<f32>,
    nvml: Option<NvmlApi>,
    nvml_probed: bool,
    gpu_tick: u32,
    disk_refresh_tick: u32,
    prev_proc_times: HashMap<u32, u64>,
    prev_proc_io: HashMap<u32, (u64, u64)>,
    prev_sys_total: u64,
    prev_net_rx: u64,
    prev_net_tx: u64,
    prev_net_ms: u64,
    pub snapshot: HardwareSnapshot,
}

impl SystemSampler {
    pub fn new() -> Self {
        let (idle, total) = read_sys_times();
        let (cpu_name, cpu_base_mhz) = read_cpu_identity();
        let nt_query_sys = load_nt_query_sys_info();

        let mut s = Self {
            cpu_name,
            cpu_base_mhz,
            nt_query_sys,
            prev_idle: idle,
            prev_total: total,
            prev_cores: Vec::new(),
            cpu_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            ram_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            gpu_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            disk_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net_down_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net_up_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            nvml: None,
            nvml_probed: false,
            gpu_tick: 0,
            disk_refresh_tick: 0,
            prev_proc_times: HashMap::new(),
            prev_proc_io: HashMap::new(),
            prev_sys_total: total,
            prev_net_rx: 0,
            prev_net_tx: 0,
            prev_net_ms: 0,
            snapshot: HardwareSnapshot::default(),
        };
        s.snapshot.cpu_name = s.cpu_name.clone();
        s.snapshot.cpu_base_mhz = s.cpu_base_mhz;
        s.sample_hardware(false);
        s
    }

    fn ensure_nvml(&mut self) {
        if !self.nvml_probed {
            self.nvml_probed = true;
            self.nvml = NvmlApi::load();
        }
    }

    /// Samples CPU, RAM, and GPU. Extended per-core CPU, memory pools, NVML clocks/power-limit,
    /// storage, and network are ONLY sampled when `detailed` is true (System Monitor window open)
    /// so idle RAM and CPU stay near zero.
    pub fn sample_hardware(&mut self, detailed: bool) {
        let (idle, total) = read_sys_times();
        let d_total = total.saturating_sub(self.prev_total);
        let d_idle = idle.saturating_sub(self.prev_idle);
        let cpu_pct = if d_total > 0 {
            ((d_total.saturating_sub(d_idle)) as f32 / d_total as f32 * 100.0).clamp(0.0, 100.0)
        } else {
            self.snapshot.cpu_pct
        };
        self.prev_idle = idle;
        self.prev_total = total;

        let (ram_used_gb, ram_total_gb, ram_avail_gb, ram_pct) = read_ram();

        let should_poll_gpu = detailed || (self.gpu_tick % 4 == 0);
        self.gpu_tick = self.gpu_tick.wrapping_add(1);
        if should_poll_gpu {
            self.ensure_nvml();
        }

        let mut snap = self.snapshot.clone();
        snap.cpu_name = self.cpu_name.clone();
        snap.cpu_base_mhz = self.cpu_base_mhz;
        snap.cpu_pct = cpu_pct;
        snap.ram_used_gb = ram_used_gb;
        snap.ram_total_gb = ram_total_gb;
        snap.ram_avail_gb = ram_avail_gb;
        snap.ram_pct = ram_pct;

        if should_poll_gpu
            && let Some(ref nv) = self.nvml
        {
            snap.gpu_available = true;
            snap.gpu_name = nv.name.clone();
            snap.gpu_full_name = nv.full_name.clone();
            snap.gpu_driver = nv.driver.clone();
            unsafe {
                let mut u = NvmlUtilization { gpu: 0, memory: 0 };
                if (nv.get_util)(nv.device, &mut u) == 0 {
                    snap.gpu_pct = (u.gpu as f32).clamp(0.0, 100.0);
                    snap.gpu_mem_util_pct = u.memory.min(100);
                }
                let mut temp = 0u32;
                if (nv.get_temp)(nv.device, 0, &mut temp) == 0 {
                    snap.gpu_temp_c = temp;
                }
                if detailed {
                    let mut m = NvmlMemory {
                        total: 0,
                        free: 0,
                        used: 0,
                    };
                    if (nv.get_mem)(nv.device, &mut m) == 0 && m.total > 0 {
                        snap.gpu_vram_used_gb = m.used as f32 / (1024.0 * 1024.0 * 1024.0);
                        snap.gpu_vram_total_gb = m.total as f32 / (1024.0 * 1024.0 * 1024.0);
                    }
                    if let Some(get_p) = nv.get_power {
                        let mut mw = 0u32;
                        if get_p(nv.device, &mut mw) == 0 {
                            snap.gpu_watts = mw as f32 / 1000.0;
                        }
                    }
                    if let Some(get_pl) = nv.get_power_limit {
                        let mut mw = 0u32;
                        if get_pl(nv.device, &mut mw) == 0 {
                            snap.gpu_power_limit_w = mw as f32 / 1000.0;
                        }
                    }
                    if let Some(get_clk) = nv.get_clock {
                        let mut gfx = 0u32;
                        if get_clk(nv.device, 0, &mut gfx) == 0 {
                            snap.gpu_clock_mhz = gfx;
                        }
                        let mut mem = 0u32;
                        if get_clk(nv.device, 2, &mut mem) == 0 {
                            snap.gpu_mem_clock_mhz = mem;
                        }
                    }
                    if let Some(get_gen) = nv.get_pcie_gen {
                        let mut g = 0u32;
                        if get_gen(nv.device, &mut g) == 0 {
                            snap.gpu_pcie_gen = g;
                        }
                    }
                    if let Some(get_w) = nv.get_pcie_width {
                        let mut w = 0u32;
                        if get_w(nv.device, &mut w) == 0 {
                            snap.gpu_pcie_width = w;
                        }
                    }
                }
            }
        }

        if detailed {
            snap.uptime_secs = unsafe { GetTickCount64() } / 1000;
            snap.cpu_cores = self.sample_per_core_cpu();

            if let Some(pi) = read_perf_info() {
                let ps = pi.PageSize as f64;
                let gb = 1024.0 * 1024.0 * 1024.0;
                let mb = 1024.0 * 1024.0;
                snap.process_count = pi.ProcessCount;
                snap.thread_count = pi.ThreadCount;
                snap.handle_count = pi.HandleCount;
                snap.commit_used_gb = (pi.CommitTotal as f64 * ps / gb) as f32;
                snap.commit_limit_gb = (pi.CommitLimit as f64 * ps / gb) as f32;
                snap.cached_gb = (pi.SystemCache as f64 * ps / gb) as f32;
                snap.paged_pool_mb = (pi.KernelPaged as f64 * ps / mb) as f32;
                snap.nonpaged_pool_mb = (pi.KernelNonpaged as f64 * ps / mb) as f32;
            }

            // Refresh fixed drives every 5 seconds while monitor is open
            if snap.disks.is_empty() || self.disk_refresh_tick % 5 == 0 {
                snap.disks = enumerate_fixed_disks();
            }
            self.disk_refresh_tick = self.disk_refresh_tick.wrapping_add(1);

            // Network throughput via GetIfTable2
            let (adapter, link_mbps, rx_tot, tx_tot) = read_network_totals();
            let now_ms = unsafe { GetTickCount64() };
            if !adapter.is_empty() {
                snap.net_adapter = adapter;
                snap.net_link_mbps = link_mbps;
            }
            snap.net_rx_total_gb = rx_tot as f32 / (1024.0 * 1024.0 * 1024.0);
            snap.net_tx_total_gb = tx_tot as f32 / (1024.0 * 1024.0 * 1024.0);
            if self.prev_net_ms > 0 && now_ms > self.prev_net_ms {
                let dt_s = (now_ms - self.prev_net_ms) as f32 / 1000.0;
                if dt_s > 0.1 {
                    let drx = rx_tot.saturating_sub(self.prev_net_rx) as f32;
                    let dtx = tx_tot.saturating_sub(self.prev_net_tx) as f32;
                    snap.net_down_kbs = (drx / 1024.0) / dt_s;
                    snap.net_up_kbs = (dtx / 1024.0) / dt_s;
                }
            }
            self.prev_net_rx = rx_tot;
            self.prev_net_tx = tx_tot;
            self.prev_net_ms = now_ms;

            push_ring(&mut self.net_down_ring, snap.net_down_kbs);
            push_ring(&mut self.net_up_ring, snap.net_up_kbs);
            snap.net_down_hist = self.net_down_ring.iter().copied().collect();
            snap.net_up_hist = self.net_up_ring.iter().copied().collect();
        }

        push_ring(&mut self.cpu_ring, snap.cpu_pct);
        push_ring(&mut self.ram_ring, snap.ram_pct);
        push_ring(&mut self.gpu_ring, snap.gpu_pct);
        snap.cpu_hist = self.cpu_ring.iter().copied().collect();
        snap.ram_hist = self.ram_ring.iter().copied().collect();
        snap.gpu_hist = self.gpu_ring.iter().copied().collect();

        self.snapshot = snap;
    }

    fn sample_per_core_cpu(&mut self) -> Vec<f32> {
        let Some(query_fn) = self.nt_query_sys else {
            return Vec::new();
        };
        let mut buf = vec![SysProcPerfInfo::default(); 64];
        let mut ret_len = 0u32;
        let status = unsafe {
            query_fn(
                8, // SystemProcessorPerformanceInformation
                buf.as_mut_ptr() as *mut c_void,
                (buf.len() * std::mem::size_of::<SysProcPerfInfo>()) as u32,
                &mut ret_len,
            )
        };
        if status < 0 || ret_len == 0 {
            return Vec::new();
        }
        let count = (ret_len as usize) / std::mem::size_of::<SysProcPerfInfo>();
        let mut cur = Vec::with_capacity(count);
        let mut pcts = Vec::with_capacity(count);
        for (i, row) in buf[..count].iter().enumerate() {
            let idle = row.idle_time.max(0) as u64;
            let total = (row.kernel_time.max(0) as u64).saturating_add(row.user_time.max(0) as u64);
            let pct = if let Some(&(pi, pt)) = self.prev_cores.get(i) {
                let dt = total.saturating_sub(pt);
                let di = idle.saturating_sub(pi);
                if dt > 0 {
                    ((dt.saturating_sub(di)) as f32 / dt as f32 * 100.0).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            cur.push((idle, total));
            pcts.push(pct);
        }
        self.prev_cores = cur;
        pcts
    }

    pub fn sample_processes(&mut self) -> Vec<ProcessEntry> {
        let (_, sys_total) = read_sys_times();
        let d_sys = sys_total.saturating_sub(self.prev_sys_total).max(1);
        self.prev_sys_total = sys_total;

        let mut next_times = HashMap::with_capacity(256);
        let mut next_io = HashMap::with_capacity(256);
        let mut out = Vec::with_capacity(220);
        let mut tot_read_bytes = 0u64;
        let mut tot_write_bytes = 0u64;

        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut pe = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut pe).is_ok() {
                loop {
                    let pid = pe.th32ProcessID;
                    if pid > 4 {
                        let end = pe
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(pe.szExeFile.len());
                        let name = String::from_utf16_lossy(&pe.szExeFile[..end]);

                        let mut mem_mb = 0.0f32;
                        let mut cpu_pct = 0.0f32;
                        let mut io_kbs = 0.0f32;
                        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                            let mut pmc = PROCESS_MEMORY_COUNTERS_EX {
                                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                                ..Default::default()
                            };
                            if K32GetProcessMemoryInfo(
                                h,
                                &mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
                                std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                            )
                            .as_bool()
                            {
                                let bytes = if pmc.PrivateUsage > 0 {
                                    pmc.PrivateUsage
                                } else {
                                    pmc.WorkingSetSize
                                };
                                mem_mb = bytes as f32 / (1024.0 * 1024.0);
                            }

                            let (mut c, mut e, mut k, mut u) = (
                                FILETIME::default(),
                                FILETIME::default(),
                                FILETIME::default(),
                                FILETIME::default(),
                            );
                            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() {
                                let proc_t = ft_u64(k) + ft_u64(u);
                                if let Some(&prev_t) = self.prev_proc_times.get(&pid) {
                                    let dp = proc_t.saturating_sub(prev_t);
                                    cpu_pct = (dp as f32 / d_sys as f32 * 100.0).clamp(0.0, 100.0);
                                }
                                next_times.insert(pid, proc_t);
                            }

                            let mut io = IO_COUNTERS::default();
                            if GetProcessIoCounters(h, &mut io).is_ok() {
                                let r = io.ReadTransferCount;
                                let w = io.WriteTransferCount;
                                if let Some(&(pr, pw)) = self.prev_proc_io.get(&pid) {
                                    let dr = r.saturating_sub(pr);
                                    let dw = w.saturating_sub(pw);
                                    tot_read_bytes = tot_read_bytes.saturating_add(dr);
                                    tot_write_bytes = tot_write_bytes.saturating_add(dw);
                                    io_kbs = (dr + dw) as f32 / 1024.0;
                                }
                                next_io.insert(pid, (r, w));
                            }

                            let _ = CloseHandle(h);
                        }

                        if mem_mb > 0.1 || cpu_pct > 0.05 || io_kbs > 1.0 {
                            out.push(ProcessEntry {
                                pid,
                                name,
                                cpu_pct,
                                mem_mb,
                                io_kbs,
                            });
                        }
                    }
                    if Process32NextW(snap, &mut pe).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }

        self.prev_proc_times = next_times;
        self.prev_proc_io = next_io;

        let rmbs = tot_read_bytes as f32 / (1024.0 * 1024.0);
        let wmbs = tot_write_bytes as f32 / (1024.0 * 1024.0);
        self.snapshot.disk_read_mbs = rmbs;
        self.snapshot.disk_write_mbs = wmbs;
        push_ring(&mut self.disk_ring, rmbs + wmbs);
        self.snapshot.disk_hist = self.disk_ring.iter().copied().collect();

        out
    }
}

pub fn terminate_process(pid: u32) -> bool {
    if pid <= 4 || pid == std::process::id() {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) else {
            return false;
        };
        let ok = TerminateProcess(h, 1).is_ok();
        let _ = CloseHandle(h);
        ok
    }
}

pub fn query_process_exe_path(pid: u32) -> Option<String> {
    if pid <= 4 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

fn load_nt_query_sys_info() -> Option<NtQuerySystemInfoFn> {
    unsafe {
        let m = LoadLibraryW(w!("ntdll.dll")).ok()?;
        let p = GetProcAddress(
            m,
            PCSTR::from_raw(c"NtQuerySystemInformation".as_ptr() as *const u8),
        )?;
        Some(std::mem::transmute(p))
    }
}

fn read_perf_info() -> Option<PERFORMANCE_INFORMATION> {
    let mut pi = PERFORMANCE_INFORMATION {
        cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    unsafe {
        if K32GetPerformanceInfo(&mut pi, pi.cb).as_bool() {
            Some(pi)
        } else {
            None
        }
    }
}

fn enumerate_fixed_disks() -> Vec<DiskEntry> {
    let mut buf = [0u16; 256];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    let mut out = Vec::new();
    for part in buf[..len.min(buf.len())].split(|&c| c == 0) {
        if part.len() < 2 {
            continue;
        }
        let root = String::from_utf16_lossy(part);
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut free_avail = 0u64;
        let mut total_b = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                Some(&mut total_b),
                Some(&mut total_free),
            )
            .is_ok()
        };
        if !ok || total_b == 0 {
            continue;
        }
        let mut vol_buf = [0u16; 128];
        let _ = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                Some(&mut vol_buf),
                None,
                None,
                None,
                None,
            )
        };
        let vend = vol_buf.iter().position(|&c| c == 0).unwrap_or(vol_buf.len());
        let vol = String::from_utf16_lossy(&vol_buf[..vend]).trim().to_string();
        let label = if vol.is_empty() {
            format!("Local Disk ({})", root.trim_end_matches('\\'))
        } else {
            format!("{vol} ({})", root.trim_end_matches('\\'))
        };
        let gb = 1024.0 * 1024.0 * 1024.0;
        let total_gb = total_b as f32 / gb;
        let free_gb = free_avail as f32 / gb;
        let used_gb = (total_gb - free_gb).max(0.0);
        let pct = (used_gb / total_gb * 100.0).clamp(0.0, 100.0);
        out.push(DiskEntry {
            root,
            label,
            used_gb,
            total_gb,
            free_gb,
            pct,
        });
    }
    out
}

fn read_network_totals() -> (String, u32, u64, u64) {
    let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table_ptr).is_err() || table_ptr.is_null() {
            return (String::new(), 0, 0, 0);
        }
        let count = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);

        let mut best_name = String::new();
        let mut best_speed = 0u32;
        let mut best_traffic = 0u64;
        let mut total_rx = 0u64;
        let mut total_tx = 0u64;

        for row in rows {
            // Skip loopback (24) and software tunnels (131) and disconnected adapters (OperStatus != 1)
            if row.Type == 24 || row.Type == 131 || row.OperStatus.0 != 1 {
                continue;
            }
            // Only physical/hardware Ethernet (6) or Wi-Fi (71)
            if row.Type != 6 && row.Type != 71 {
                continue;
            }
            if row.InterfaceAndOperStatusFlags._bitfield & 0x01 == 0 {
                // HardwareInterface bit not set
                continue;
            }
            let rx = row.InOctets;
            let tx = row.OutOctets;
            total_rx = total_rx.saturating_add(rx);
            total_tx = total_tx.saturating_add(tx);
            let score = rx.saturating_add(tx);
            if score >= best_traffic {
                best_traffic = score;
                best_name = wide_slice_str(&row.Description);
                best_speed = (row.ReceiveLinkSpeed / 1_000_000) as u32;
            }
        }
        let _ = FreeMibTable(table_ptr as *const c_void);
        let _ = core::mem::size_of::<MIB_IF_ROW2>();
        (best_name, best_speed, total_rx, total_tx)
    }
}

fn wide_slice_str(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end]).trim().to_string()
}

fn read_cpu_identity() -> (String, u32) {
    let sub = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    let mut hkey = HKEY::default();
    let sk: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
    let mut name = "Processor".to_string();
    let mut mhz = 0u32;
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(sk.as_ptr()), Some(0), KEY_READ, &mut hkey)
            .is_ok()
        {
            let vn: Vec<u16> = "ProcessorNameString\0".encode_utf16().collect();
            let mut ty = REG_SZ;
            let mut sz = 0u32;
            if RegQueryValueExW(hkey, PCWSTR(vn.as_ptr()), None, Some(&mut ty), None, Some(&mut sz))
                .is_ok()
                && sz >= 2
                && sz <= 1024
            {
                let mut buf = vec![0u16; (sz as usize).div_ceil(2)];
                if RegQueryValueExW(
                    hkey,
                    PCWSTR(vn.as_ptr()),
                    None,
                    Some(&mut ty),
                    Some(buf.as_mut_ptr() as *mut u8),
                    Some(&mut sz),
                )
                .is_ok()
                {
                    let s = wide_slice_str(&buf);
                    if !s.is_empty() {
                        name = s;
                    }
                }
            }

            let vm: Vec<u16> = "~MHz\0".encode_utf16().collect();
            let mut ty2 = REG_DWORD;
            let mut val = 0u32;
            let mut sz2 = 4u32;
            if RegQueryValueExW(
                hkey,
                PCWSTR(vm.as_ptr()),
                None,
                Some(&mut ty2),
                Some(&mut val as *mut u32 as *mut u8),
                Some(&mut sz2),
            )
            .is_ok()
            {
                mhz = val;
            }
            let _ = RegCloseKey(hkey);
        }
    }
    (name, mhz)
}

fn push_ring(ring: &mut VecDeque<f32>, val: f32) {
    if ring.len() >= HISTORY_LEN {
        ring.pop_front();
    }
    ring.push_back(val);
}

fn ft_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn read_sys_times() -> (u64, u64) {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            let i = ft_u64(idle);
            let t = ft_u64(kernel) + ft_u64(user);
            return (i, t);
        }
    }
    (0, 0)
}

fn read_ram() -> (f32, f32, f32, f32) {
    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        if GlobalMemoryStatusEx(&mut ms).is_ok() && ms.ullTotalPhys > 0 {
            let gb = 1024.0 * 1024.0 * 1024.0;
            let total = ms.ullTotalPhys as f32 / gb;
            let avail = ms.ullAvailPhys as f32 / gb;
            let used = (total - avail).max(0.0);
            let pct = (used / total * 100.0).clamp(0.0, 100.0);
            return (used, total, avail, pct);
        }
    }
    (0.0, 0.0, 0.0, 0.0)
}
