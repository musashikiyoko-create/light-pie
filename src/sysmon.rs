use std::collections::{HashMap, VecDeque};

use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, TerminateProcess,
};
use windows::core::{PCSTR, w};

const HISTORY_LEN: usize = 48;

#[derive(Debug, Clone)]
pub struct HardwareSnapshot {
    pub cpu_pct: f32,
    pub ram_pct: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub gpu_available: bool,
    pub gpu_name: String,
    pub gpu_pct: f32,
    pub gpu_temp_c: u32,
    pub gpu_vram_used_gb: f32,
    pub gpu_vram_total_gb: f32,
    pub gpu_watts: f32,
    pub cpu_hist: Vec<f32>,
    pub ram_hist: Vec<f32>,
    pub gpu_hist: Vec<f32>,
}

impl Default for HardwareSnapshot {
    fn default() -> Self {
        Self {
            cpu_pct: 0.0,
            ram_pct: 0.0,
            ram_used_gb: 0.0,
            ram_total_gb: 0.0,
            gpu_available: false,
            gpu_name: String::new(),
            gpu_pct: 0.0,
            gpu_temp_c: 0,
            gpu_vram_used_gb: 0.0,
            gpu_vram_total_gb: 0.0,
            gpu_watts: 0.0,
            cpu_hist: vec![0.0; HISTORY_LEN],
            ram_hist: vec![0.0; HISTORY_LEN],
            gpu_hist: vec![0.0; HISTORY_LEN],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub cpu_pct: f32,
    pub mem_mb: f32,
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

struct NvmlApi {
    device: *mut core::ffi::c_void,
    name: String,
    get_util: unsafe extern "C" fn(*mut core::ffi::c_void, *mut NvmlUtilization) -> i32,
    get_mem: unsafe extern "C" fn(*mut core::ffi::c_void, *mut NvmlMemory) -> i32,
    get_temp: unsafe extern "C" fn(*mut core::ffi::c_void, u32, *mut u32) -> i32,
    get_power: Option<unsafe extern "C" fn(*mut core::ffi::c_void, *mut u32) -> i32>,
}

impl NvmlApi {
    fn load() -> Option<Self> {
        unsafe {
            let module = LoadLibraryW(w!("nvml.dll")).ok()?;
            type InitFn = unsafe extern "C" fn() -> i32;
            type GetHandleFn = unsafe extern "C" fn(u32, *mut *mut core::ffi::c_void) -> i32;
            type GetNameFn = unsafe extern "C" fn(*mut core::ffi::c_void, *mut u8, u32) -> i32;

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
                        name = raw
                            .replace("NVIDIA GeForce ", "")
                            .replace(" Laptop GPU", "");
                    }
                }
            }

            Some(Self {
                device,
                name,
                get_util,
                get_mem,
                get_temp,
                get_power,
            })
        }
    }
}

pub struct SystemSampler {
    prev_idle: u64,
    prev_total: u64,
    cpu_ring: VecDeque<f32>,
    ram_ring: VecDeque<f32>,
    gpu_ring: VecDeque<f32>,
    nvml: Option<NvmlApi>,
    gpu_tick: u32,
    prev_proc_times: HashMap<u32, u64>,
    prev_sys_total: u64,
    pub snapshot: HardwareSnapshot,
}

impl SystemSampler {
    pub fn new() -> Self {
        let (idle, total) = read_sys_times();
        let nvml = NvmlApi::load();
        let mut s = Self {
            prev_idle: idle,
            prev_total: total,
            cpu_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            ram_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            gpu_ring: VecDeque::from(vec![0.0; HISTORY_LEN]),
            nvml,
            gpu_tick: 0,
            prev_proc_times: HashMap::new(),
            prev_sys_total: total,
            snapshot: HardwareSnapshot::default(),
        };
        s.sample_hardware(true);
        s
    }

    /// Samples CPU, RAM, and GPU. When `detailed_gpu` is false (only the mini widget is open),
    /// NVML is queried every 4th tick (4s) to keep Optimus dGPU wakeup and CPU overhead near zero.
    pub fn sample_hardware(&mut self, detailed_gpu: bool) {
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

        let (ram_used_gb, ram_total_gb, ram_pct) = read_ram();

        let mut gpu_available = self.snapshot.gpu_available;
        let mut gpu_name = self.snapshot.gpu_name.clone();
        let mut gpu_pct = self.snapshot.gpu_pct;
        let mut gpu_temp_c = self.snapshot.gpu_temp_c;
        let mut gpu_vram_used_gb = self.snapshot.gpu_vram_used_gb;
        let mut gpu_vram_total_gb = self.snapshot.gpu_vram_total_gb;
        let mut gpu_watts = self.snapshot.gpu_watts;

        let should_poll_gpu = detailed_gpu || (self.gpu_tick % 4 == 0);
        self.gpu_tick = self.gpu_tick.wrapping_add(1);

        if should_poll_gpu
            && let Some(ref nv) = self.nvml
        {
            gpu_available = true;
            gpu_name = nv.name.clone();
            unsafe {
                let mut u = NvmlUtilization { gpu: 0, memory: 0 };
                if (nv.get_util)(nv.device, &mut u) == 0 {
                    gpu_pct = (u.gpu as f32).clamp(0.0, 100.0);
                }
                let mut temp = 0u32;
                if (nv.get_temp)(nv.device, 0, &mut temp) == 0 {
                    gpu_temp_c = temp;
                }
                if detailed_gpu {
                    let mut m = NvmlMemory {
                        total: 0,
                        free: 0,
                        used: 0,
                    };
                    if (nv.get_mem)(nv.device, &mut m) == 0 && m.total > 0 {
                        gpu_vram_used_gb = m.used as f32 / (1024.0 * 1024.0 * 1024.0);
                        gpu_vram_total_gb = m.total as f32 / (1024.0 * 1024.0 * 1024.0);
                    }
                    if let Some(get_p) = nv.get_power {
                        let mut mw = 0u32;
                        if get_p(nv.device, &mut mw) == 0 {
                            gpu_watts = mw as f32 / 1000.0;
                        }
                    }
                }
            }
        }

        push_ring(&mut self.cpu_ring, cpu_pct);
        push_ring(&mut self.ram_ring, ram_pct);
        push_ring(&mut self.gpu_ring, gpu_pct);

        self.snapshot = HardwareSnapshot {
            cpu_pct,
            ram_pct,
            ram_used_gb,
            ram_total_gb,
            gpu_available,
            gpu_name,
            gpu_pct,
            gpu_temp_c,
            gpu_vram_used_gb,
            gpu_vram_total_gb,
            gpu_watts,
            cpu_hist: self.cpu_ring.iter().copied().collect(),
            ram_hist: self.ram_ring.iter().copied().collect(),
            gpu_hist: self.gpu_ring.iter().copied().collect(),
        };
    }

    pub fn sample_processes(&mut self) -> Vec<ProcessEntry> {
        let (_, sys_total) = read_sys_times();
        let d_sys = sys_total.saturating_sub(self.prev_sys_total).max(1);
        self.prev_sys_total = sys_total;

        let mut next_times = HashMap::with_capacity(256);
        let mut out = Vec::with_capacity(200);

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
                            let _ = CloseHandle(h);
                        }

                        if mem_mb > 0.1 || cpu_pct > 0.05 {
                            out.push(ProcessEntry {
                                pid,
                                name,
                                cpu_pct,
                                mem_mb,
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

fn read_ram() -> (f32, f32, f32) {
    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        if GlobalMemoryStatusEx(&mut ms).is_ok() && ms.ullTotalPhys > 0 {
            let total = ms.ullTotalPhys as f32 / (1024.0 * 1024.0 * 1024.0);
            let avail = ms.ullAvailPhys as f32 / (1024.0 * 1024.0 * 1024.0);
            let used = (total - avail).max(0.0);
            let pct = (used / total * 100.0).clamp(0.0, 100.0);
            return (used, total, pct);
        }
    }
    (0.0, 0.0, 0.0)
}
