//! Runtime NVIDIA GPU monitoring via `libnvidia-ml.so.1` (NVML).
//!
//! Loaded dynamically with `libloading` so there is no build-time CUDA/NVML
//! dependency. If `libnvidia-ml.so.1` is absent or fails to initialise, all
//! functions gracefully return `None`.

use std::collections::HashMap;
use std::ffi::{c_char, c_uint, c_ulonglong, c_void, CStr};
use std::sync::{Mutex, OnceLock};

use libloading::Library;

use super::procs::ProcGpu;
use crate::model::{EngineClass, EngineUtil, GpuStats};

type NvmlReturn = c_uint;
type NvmlDevice = *mut c_void;

const NVML_SUCCESS: NvmlReturn = 0;
const NVML_ERROR_INSUFFICIENT_SIZE: NvmlReturn = 7;

const NVML_TEMPERATURE_GPU: c_uint = 0;
const NVML_CLOCK_GRAPHICS: c_uint = 0;
const NVML_CLOCK_MEM: c_uint = 2;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlMemory {
    total: c_ulonglong,
    free: c_ulonglong,
    used: c_ulonglong,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlPciInfo {
    bus_id_legacy: [c_char; 16],
    domain: c_uint,
    bus: c_uint,
    device: c_uint,
    pci_device_id: c_uint,
    pci_sub_system_id: c_uint,
    bus_id: [c_char; 32],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlProcessInfoV2 {
    pid: c_uint,
    used_gpu_memory: c_ulonglong,
    gpu_instance_id: c_uint,
    compute_instance_id: c_uint,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct NvmlProcessUtilizationSample {
    pid: c_uint,
    time_stamp: c_ulonglong,
    sm_util: c_uint,
    mem_util: c_uint,
    enc_util: c_uint,
    dec_util: c_uint,
}

type FnInit = unsafe extern "C" fn() -> NvmlReturn;
type FnGetDriverVersion = unsafe extern "C" fn(*mut c_char, c_uint) -> NvmlReturn;
type FnGetCount = unsafe extern "C" fn(*mut c_uint) -> NvmlReturn;
type FnGetHandle = unsafe extern "C" fn(c_uint, *mut NvmlDevice) -> NvmlReturn;
type FnGetName = unsafe extern "C" fn(NvmlDevice, *mut c_char, c_uint) -> NvmlReturn;
type FnGetPciInfo = unsafe extern "C" fn(NvmlDevice, *mut NvmlPciInfo) -> NvmlReturn;
type FnGetUtil = unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> NvmlReturn;
type FnGetEncDec = unsafe extern "C" fn(NvmlDevice, *mut c_uint, *mut c_uint) -> NvmlReturn;
type FnGetMem = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> NvmlReturn;
type FnGetClock = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> NvmlReturn;
type FnGetPower = unsafe extern "C" fn(NvmlDevice, *mut c_uint) -> NvmlReturn;
type FnGetTemp = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> NvmlReturn;
type FnGetFan = unsafe extern "C" fn(NvmlDevice, *mut c_uint) -> NvmlReturn;
type FnGetProcs =
    unsafe extern "C" fn(NvmlDevice, *mut c_uint, *mut NvmlProcessInfoV2) -> NvmlReturn;
type FnGetProcUtil = unsafe extern "C" fn(
    NvmlDevice,
    *mut NvmlProcessUtilizationSample,
    *mut c_uint,
    c_ulonglong,
) -> NvmlReturn;

struct NvmlApi {
    // Kept alive for the lifetime of the process so function pointers remain valid.
    _lib: Library,
    get_driver_version: Option<FnGetDriverVersion>,
    get_count: FnGetCount,
    get_handle: FnGetHandle,
    get_name: Option<FnGetName>,
    get_pci_info: FnGetPciInfo,
    get_util: Option<FnGetUtil>,
    get_enc_util: Option<FnGetEncDec>,
    get_dec_util: Option<FnGetEncDec>,
    get_mem: Option<FnGetMem>,
    get_clock: Option<FnGetClock>,
    get_power: Option<FnGetPower>,
    get_temp: Option<FnGetTemp>,
    get_fan_speed: Option<FnGetFan>,
    get_fan_rpm: Option<FnGetFan>,
    get_compute_procs: Option<FnGetProcs>,
    get_graphics_procs: Option<FnGetProcs>,
    get_proc_util: Option<FnGetProcUtil>,
    /// Last seen timestamp per device index for `nvmlDeviceGetProcessUtilization`.
    last_ts: Mutex<HashMap<u32, u64>>,
}

// SAFETY: NVML is thread-safe per NVIDIA's API contract, and mutable state
// (`last_ts`) is behind a Mutex.
unsafe impl Send for NvmlApi {}
unsafe impl Sync for NvmlApi {}

static NVML: OnceLock<Option<NvmlApi>> = OnceLock::new();

unsafe fn sym<T: Copy>(lib: &Library, names: &[&[u8]]) -> Option<T> {
    for name in names {
        if let Ok(s) = lib.get::<T>(name) {
            return Some(*s);
        }
    }
    None
}

fn load_nvml() -> Option<NvmlApi> {
    // SAFETY: Loading libnvidia-ml.so.1 and resolving standard C ABI symbols.
    unsafe {
        let lib = Library::new("libnvidia-ml.so.1").ok()?;
        let init: FnInit = sym(&lib, &[b"nvmlInit_v2\0", b"nvmlInit\0"])?;
        if init() != NVML_SUCCESS {
            return None;
        }
        let get_count: FnGetCount =
            sym(&lib, &[b"nvmlDeviceGetCount_v2\0", b"nvmlDeviceGetCount\0"])?;
        let get_handle: FnGetHandle = sym(
            &lib,
            &[
                b"nvmlDeviceGetHandleByIndex_v2\0",
                b"nvmlDeviceGetHandleByIndex\0",
            ],
        )?;
        let get_pci_info: FnGetPciInfo = sym(
            &lib,
            &[b"nvmlDeviceGetPciInfo_v3\0", b"nvmlDeviceGetPciInfo_v2\0"],
        )?;

        Some(NvmlApi {
            get_driver_version: sym(&lib, &[b"nvmlSystemGetDriverVersion\0"]),
            get_count,
            get_handle,
            get_name: sym(&lib, &[b"nvmlDeviceGetName\0"]),
            get_pci_info,
            get_util: sym(&lib, &[b"nvmlDeviceGetUtilizationRates\0"]),
            get_enc_util: sym(&lib, &[b"nvmlDeviceGetEncoderUtilization\0"]),
            get_dec_util: sym(&lib, &[b"nvmlDeviceGetDecoderUtilization\0"]),
            get_mem: sym(&lib, &[b"nvmlDeviceGetMemoryInfo\0"]),
            get_clock: sym(&lib, &[b"nvmlDeviceGetClockInfo\0"]),
            get_power: sym(&lib, &[b"nvmlDeviceGetPowerUsage\0"]),
            get_temp: sym(&lib, &[b"nvmlDeviceGetTemperature\0"]),
            get_fan_speed: sym(&lib, &[b"nvmlDeviceGetFanSpeed\0"]),
            get_fan_rpm: sym(&lib, &[b"nvmlDeviceGetFanSpeedRPM\0"]),
            get_compute_procs: sym(
                &lib,
                &[
                    b"nvmlDeviceGetComputeRunningProcesses_v3\0",
                    b"nvmlDeviceGetComputeRunningProcesses_v2\0",
                ],
            ),
            get_graphics_procs: sym(
                &lib,
                &[
                    b"nvmlDeviceGetGraphicsRunningProcesses_v3\0",
                    b"nvmlDeviceGetGraphicsRunningProcesses_v2\0",
                ],
            ),
            get_proc_util: sym(&lib, &[b"nvmlDeviceGetProcessUtilization\0"]),
            last_ts: Mutex::new(HashMap::new()),
            _lib: lib,
        })
    }
}

/// Snapshot of one NVIDIA GPU read via NVML.
#[derive(Debug, Clone)]
pub(crate) struct NvmlDeviceSample {
    pub pci: String,
    pub name: Option<String>,
    pub driver: Option<String>,
    pub util_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub power_w: Option<f32>,
    pub temp_c: Option<f32>,
    pub enc_pct: Option<f32>,
    pub dec_pct: Option<f32>,
    pub fan_pct: Option<f32>,
    pub fan_rpm: Option<u32>,
}

impl NvmlDeviceSample {
    pub(crate) fn apply(&self, g: &mut GpuStats) {
        if let Some(name) = &self.name {
            if !name.is_empty() {
                g.name = name.clone();
            }
        }
        if self.driver.is_some() {
            g.driver = self.driver.clone();
        }
        g.util_pct = self.util_pct;
        g.vram_used_bytes = self.vram_used_bytes;
        g.vram_total_bytes = self.vram_total_bytes;
        g.clock_mhz = self.clock_mhz;
        g.mem_clock_mhz = self.mem_clock_mhz;
        g.power_w = self.power_w;
        g.temp_c = self.temp_c;
        g.enc_pct = self.enc_pct;
        g.dec_pct = self.dec_pct;
        g.fan_pct = self.fan_pct;
        g.fan_rpm = self.fan_rpm;

        let mut engines = Vec::new();
        if let Some(u) = self.util_pct {
            engines.push(EngineUtil {
                class: EngineClass::Render,
                util_pct: u,
            });
        }
        if let Some(d) = self.dec_pct {
            engines.push(EngineUtil {
                class: EngineClass::Video,
                util_pct: d,
            });
        }
        if let Some(e) = self.enc_pct {
            engines.push(EngineUtil {
                class: EngineClass::VideoEnhance,
                util_pct: e,
            });
        }
        if !engines.is_empty() {
            g.engines = Some(engines);
        }
    }
}

/// Full NVML sample: per-GPU metrics and per-process GPU usage/VRAM.
#[derive(Debug, Default)]
pub(crate) struct NvmlSample {
    pub devices: Vec<NvmlDeviceSample>,
    pub procs: HashMap<i32, ProcGpu>,
}

fn cstr_from_buf(buf: &[c_char]) -> Option<String> {
    let _nul = buf.iter().position(|&c| c == 0)?;
    // SAFETY: `nul` is within `buf` and points to a NUL terminator.
    let s = unsafe { CStr::from_ptr(buf.as_ptr()) };
    let out = s.to_string_lossy().trim().to_string();
    (!out.is_empty()).then_some(out)
}

fn query_running_procs(dev: NvmlDevice, func: FnGetProcs, out: &mut HashMap<i32, u64>) {
    let mut count: c_uint = 0;
    // SAFETY: Standard NVML two-call buffer sizing pattern.
    let rc = unsafe { func(dev, &mut count, std::ptr::null_mut()) };
    if rc != NVML_ERROR_INSUFFICIENT_SIZE && rc != NVML_SUCCESS {
        return;
    }
    if count == 0 {
        return;
    }
    let mut buf = vec![NvmlProcessInfoV2::default(); count as usize + 8];
    count = buf.len() as c_uint;
    let rc = unsafe { func(dev, &mut count, buf.as_mut_ptr()) };
    if rc != NVML_SUCCESS {
        return;
    }
    merge_proc_mem(&buf[..(count as usize).min(buf.len())], out);
}

fn merge_proc_mem(infos: &[NvmlProcessInfoV2], out: &mut HashMap<i32, u64>) {
    for info in infos {
        if info.pid == 0 {
            continue;
        }
        let pid = info.pid as i32;
        // NVML reports u64::MAX when memory usage is not available (e.g. WDDM).
        if info.used_gpu_memory != u64::MAX {
            *out.entry(pid).or_insert(0) += info.used_gpu_memory;
        }
    }
}

fn query_proc_util(
    dev: NvmlDevice,
    func: FnGetProcUtil,
    last_ts: u64,
    out: &mut HashMap<i32, f32>,
) -> u64 {
    let mut count: c_uint = 0;
    // SAFETY: Standard NVML two-call buffer sizing pattern.
    let rc = unsafe { func(dev, std::ptr::null_mut(), &mut count, last_ts) };
    if rc != NVML_ERROR_INSUFFICIENT_SIZE && rc != NVML_SUCCESS {
        return last_ts;
    }
    if count == 0 {
        return last_ts;
    }
    let mut buf = vec![NvmlProcessUtilizationSample::default(); count as usize + 8];
    count = buf.len() as c_uint;
    let rc = unsafe { func(dev, buf.as_mut_ptr(), &mut count, last_ts) };
    if rc != NVML_SUCCESS {
        return last_ts;
    }
    merge_proc_util(&buf[..(count as usize).min(buf.len())], last_ts, out)
}

fn merge_proc_util(
    samples: &[NvmlProcessUtilizationSample],
    last_ts: u64,
    out: &mut HashMap<i32, f32>,
) -> u64 {
    let mut newest = last_ts;
    for s in samples {
        if s.pid == 0 {
            continue;
        }
        if s.time_stamp > newest {
            newest = s.time_stamp;
        }
        let pct = s.sm_util.max(s.enc_util).max(s.dec_util).min(100) as f32;
        let slot = out.entry(s.pid as i32).or_insert(0.0);
        *slot = slot.max(pct);
    }
    newest
}

/// Samples all NVIDIA GPUs via NVML. Returns `None` if NVML is not available.
pub(crate) fn sample() -> Option<NvmlSample> {
    let api = NVML.get_or_init(load_nvml).as_ref()?;

    // SAFETY: All pointers are valid stack/heap allocations matching NVML's C ABI.
    unsafe {
        let mut count: c_uint = 0;
        if (api.get_count)(&mut count) != NVML_SUCCESS {
            return None;
        }
        let driver = api.get_driver_version.and_then(|f| {
            let mut buf = [0 as c_char; 80];
            (f(buf.as_mut_ptr(), buf.len() as c_uint) == NVML_SUCCESS)
                .then(|| cstr_from_buf(&buf))
                .flatten()
        });

        let mut devices = Vec::with_capacity(count as usize);
        let mut proc_mem: HashMap<i32, u64> = HashMap::new();
        let mut proc_util: HashMap<i32, f32> = HashMap::new();

        for idx in 0..count {
            let mut dev: NvmlDevice = std::ptr::null_mut();
            if (api.get_handle)(idx, &mut dev) != NVML_SUCCESS || dev.is_null() {
                continue;
            }
            let mut pci_info = NvmlPciInfo::default();
            if (api.get_pci_info)(dev, &mut pci_info) != NVML_SUCCESS {
                continue;
            }
            let pci = cstr_from_buf(&pci_info.bus_id)
                .or_else(|| cstr_from_buf(&pci_info.bus_id_legacy))
                .map(|s| super::gpu::normalize_pci(&s))
                .unwrap_or_else(|| {
                    format!(
                        "{:04x}:{:02x}:{:02x}.0",
                        pci_info.domain, pci_info.bus, pci_info.device
                    )
                });

            let name = api.get_name.and_then(|f| {
                let mut buf = [0 as c_char; 96];
                (f(dev, buf.as_mut_ptr(), buf.len() as c_uint) == NVML_SUCCESS)
                    .then(|| cstr_from_buf(&buf))
                    .flatten()
            });

            let util_pct = api.get_util.and_then(|f| {
                let mut u = NvmlUtilization::default();
                (f(dev, &mut u) == NVML_SUCCESS).then_some((u.gpu as f32).clamp(0.0, 100.0))
            });

            let enc_pct = api.get_enc_util.and_then(|f| {
                let (mut u, mut period) = (0, 0);
                (f(dev, &mut u, &mut period) == NVML_SUCCESS)
                    .then_some((u as f32).clamp(0.0, 100.0))
            });

            let dec_pct = api.get_dec_util.and_then(|f| {
                let (mut u, mut period) = (0, 0);
                (f(dev, &mut u, &mut period) == NVML_SUCCESS)
                    .then_some((u as f32).clamp(0.0, 100.0))
            });

            let (vram_used_bytes, vram_total_bytes) = api
                .get_mem
                .and_then(|f| {
                    let mut m = NvmlMemory::default();
                    (f(dev, &mut m) == NVML_SUCCESS).then_some((Some(m.used), Some(m.total)))
                })
                .unwrap_or((None, None));

            let clock_mhz = api.get_clock.and_then(|f| {
                let mut c = 0;
                (f(dev, NVML_CLOCK_GRAPHICS, &mut c) == NVML_SUCCESS).then_some(c)
            });

            let mem_clock_mhz = api.get_clock.and_then(|f| {
                let mut c = 0;
                (f(dev, NVML_CLOCK_MEM, &mut c) == NVML_SUCCESS).then_some(c)
            });

            let power_w = api.get_power.and_then(|f| {
                let mut mw = 0;
                (f(dev, &mut mw) == NVML_SUCCESS).then_some(mw as f32 / 1000.0)
            });

            let temp_c = api.get_temp.and_then(|f| {
                let mut t = 0;
                (f(dev, NVML_TEMPERATURE_GPU, &mut t) == NVML_SUCCESS).then_some(t as f32)
            });

            let fan_pct = api.get_fan_speed.and_then(|f| {
                let mut p = 0;
                (f(dev, &mut p) == NVML_SUCCESS).then_some((p as f32).clamp(0.0, 100.0))
            });

            let fan_rpm = api.get_fan_rpm.and_then(|f| {
                let mut rpm = 0;
                (f(dev, &mut rpm) == NVML_SUCCESS).then_some(rpm)
            });

            if let Some(f) = api.get_compute_procs {
                query_running_procs(dev, f, &mut proc_mem);
            }
            if let Some(f) = api.get_graphics_procs {
                query_running_procs(dev, f, &mut proc_mem);
            }
            if let Some(f) = api.get_proc_util {
                let prev_ts = api
                    .last_ts
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&idx).copied())
                    .unwrap_or(0);
                let next_ts = query_proc_util(dev, f, prev_ts, &mut proc_util);
                if let Ok(mut m) = api.last_ts.lock() {
                    m.insert(idx, next_ts);
                }
            }

            devices.push(NvmlDeviceSample {
                pci,
                name,
                driver: driver.clone(),
                util_pct,
                vram_used_bytes,
                vram_total_bytes,
                clock_mhz,
                mem_clock_mhz,
                power_w,
                temp_c,
                enc_pct,
                dec_pct,
                fan_pct,
                fan_rpm,
            });
        }

        let mut procs: HashMap<i32, ProcGpu> = HashMap::new();
        for (pid, mem) in proc_mem {
            procs.entry(pid).or_default().gpu_mem_bytes = Some(mem);
        }
        for (pid, util) in proc_util {
            procs.entry(pid).or_default().gpu_pct = Some(util);
        }

        Some(NvmlSample { devices, procs })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_process_memory_ignoring_unavailable() {
        let infos = [
            NvmlProcessInfoV2 {
                pid: 100,
                used_gpu_memory: 512 * 1024 * 1024,
                ..Default::default()
            },
            NvmlProcessInfoV2 {
                pid: 100,
                used_gpu_memory: 128 * 1024 * 1024,
                ..Default::default()
            },
            NvmlProcessInfoV2 {
                pid: 200,
                used_gpu_memory: u64::MAX,
                ..Default::default()
            },
        ];
        let mut out = HashMap::new();
        merge_proc_mem(&infos, &mut out);
        assert_eq!(out.get(&100), Some(&(640 * 1024 * 1024)));
        assert!(!out.contains_key(&200));
    }

    #[test]
    fn merges_process_utilization_and_tracks_timestamp() {
        let samples = [
            NvmlProcessUtilizationSample {
                pid: 42,
                time_stamp: 1000,
                sm_util: 35,
                mem_util: 20,
                enc_util: 10,
                dec_util: 5,
            },
            NvmlProcessUtilizationSample {
                pid: 42,
                time_stamp: 2000,
                sm_util: 15,
                mem_util: 10,
                enc_util: 60,
                dec_util: 0,
            },
        ];
        let mut out = HashMap::new();
        let ts = merge_proc_util(&samples, 500, &mut out);
        assert_eq!(ts, 2000);
        assert_eq!(out.get(&42), Some(&60.0));
    }

    #[test]
    fn sample_does_not_panic_without_nvml() {
        // On machines without libnvidia-ml.so.1, sample() returns None cleanly.
        let _ = sample();
    }
}
