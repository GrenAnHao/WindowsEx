//! Battery IOCTL telemetry, EMI v2 RAPL CPU package power, NVML GPU power with Optimus
//! sleep backoff, and learned non-CPU/GPU (`rest_w`) power persistence.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE, HWND};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::{GUID, PCSTR, PCWSTR, w};

use super::raii_handles::OwnedKernelHandle;
use super::thread_pool::submit_mta_single_flight;

const BATTERY_GUID: GUID = GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);
const EMI_GUID: GUID = GUID::from_u128(0x45bd8344_7ed6_49cf_a440_c276c933b053);
const IOCTL_BATTERY_QUERY_TAG: u32 = 0x294040;
const IOCTL_BATTERY_QUERY_INFO: u32 = 0x294044;
const IOCTL_BATTERY_QUERY_STATUS: u32 = 0x29404C;
const IOCTL_EMI_GET_VERSION: u32 = 0x224000;
const IOCTL_EMI_GET_METADATA_SIZE: u32 = 0x224004;
const IOCTL_EMI_GET_METADATA: u32 = 0x224008;
const IOCTL_EMI_GET_MEASUREMENT: u32 = 0x22400C;

const DEFAULT_REST_W: f64 = 14.0;
const GPU_SLOW_MS: u128 = 150;
const GPU_POLL_NORMAL_MS: u64 = 1_000;
const GPU_POLL_ASLEEP_MS: u64 = 30_000;

/// Pure-Rust telemetry snapshot produced by [`PowerMeter`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PowerMeterSample {
    pub present: bool,
    pub percent: u8,
    pub on_ac: bool,
    pub charging: bool,
    pub discharging: bool,
    /// `+` into battery, `-` out of battery (watts).
    pub watts: f64,
    pub capacity_mwh: Option<u32>,
    pub full_mwh: Option<u32>,
    pub design_mwh: Option<u32>,
    pub cycles: Option<u32>,
    pub seconds_left: Option<u32>,
    pub cpu_w: Option<f64>,
    pub gpu_w: Option<f64>,
    pub gpu_asleep: bool,
    pub rest_w: f64,
    pub rest_learned: bool,
    pub total_w: f64,
    pub total_measured: bool,
    pub dc_in_w: f64,
    pub flow_w: f64,
}

struct DevInfoGuard(HDEVINFO);

impl Drop for DevInfoGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }
}

fn enumerate_device_interface_paths(guid: &GUID) -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    let Ok(raw_set) = (unsafe {
        SetupDiGetClassDevsW(
            Some(guid),
            PCWSTR::null(),
            Some(HWND::default()),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    }) else {
        return out;
    };
    let set = DevInfoGuard(raw_set);

    for idx in 0.. {
        let mut did = SP_DEVICE_INTERFACE_DATA {
            cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
            ..Default::default()
        };
        if unsafe { SetupDiEnumDeviceInterfaces(set.0, None, guid, idx, &mut did) }.is_err() {
            break;
        }
        let mut needed = 0u32;
        let _ = unsafe {
            SetupDiGetDeviceInterfaceDetailW(set.0, &did, None, 0, Some(&mut needed), None)
        };
        if needed < 8 {
            continue;
        }
        let mut buf = vec![0u8; needed as usize + 4];
        let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set.0, &did, Some(detail), needed, None, None)
                .is_ok()
            {
                let path_ptr = buf.as_ptr().add(4).cast::<u16>();
                let max_u16 = (buf.len() - 4) / 2;
                let mut wide = Vec::new();
                for offset in 0..max_u16 {
                    let ch = *path_ptr.add(offset);
                    wide.push(ch);
                    if ch == 0 {
                        break;
                    }
                }
                if wide.last().copied() != Some(0) {
                    wide.push(0);
                }
                out.push(wide);
            }
        }
    }
    out
}

fn open_device_handle(path: &[u16], access: u32) -> Option<OwnedKernelHandle> {
    let raw = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .ok()?;
    OwnedKernelHandle::from_valid(raw)
}

fn device_ioctl(handle: HANDLE, code: u32, input: &[u8], output: &mut [u8]) -> bool {
    let mut returned = 0u32;
    let in_ptr = (!input.is_empty()).then_some(input.as_ptr().cast::<c_void>());
    let out_ptr = (!output.is_empty()).then_some(output.as_mut_ptr().cast::<c_void>());
    unsafe {
        DeviceIoControl(
            handle,
            code,
            in_ptr,
            input.len() as u32,
            out_ptr,
            output.len() as u32,
            Some(&mut returned),
            None,
        )
        .is_ok()
    }
}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
}

#[derive(Default)]
struct BatteryDevice {
    path: Option<Vec<u16>>,
}

impl BatteryDevice {
    fn read(&mut self) -> Option<(u32, i32, u32, u32, u32, u32)> {
        if self.path.is_none() {
            self.path = enumerate_device_interface_paths(&BATTERY_GUID)
                .into_iter()
                .next();
        }
        let path = self.path.as_ref()?;
        let Some(handle) = open_device_handle(path, 0xC000_0000) else {
            self.path = None;
            return None;
        };

        let mut tag = [0u8; 4];
        if !device_ioctl(handle.raw(), IOCTL_BATTERY_QUERY_TAG, &0u32.to_le_bytes(), &mut tag) {
            return None;
        }
        let mut query_info = [0u8; 12];
        query_info[..4].copy_from_slice(&tag);
        let mut info = [0u8; 36];
        if !device_ioctl(handle.raw(), IOCTL_BATTERY_QUERY_INFO, &query_info, &mut info) {
            return None;
        }
        let design = read_u32_le(&info, 12)?;
        let full = read_u32_le(&info, 16)?;
        let cycles = read_u32_le(&info, 32)?;

        let mut wait_status = [0u8; 20];
        wait_status[..4].copy_from_slice(&tag);
        let mut status = [0u8; 16];
        if !device_ioctl(handle.raw(), IOCTL_BATTERY_QUERY_STATUS, &wait_status, &mut status) {
            return None;
        }
        let state = read_u32_le(&status, 0)?;
        let cap = read_u32_le(&status, 4)?;
        let rate = read_u32_le(&status, 12)? as i32;
        Some((state, rate, cap, full, design, cycles))
    }
}

struct BatteryReading {
    present: bool,
    percent: u8,
    on_ac: bool,
    charging: bool,
    discharging: bool,
    watts: f64,
    capacity_mwh: Option<u32>,
    full_mwh: Option<u32>,
    design_mwh: Option<u32>,
    cycles: Option<u32>,
    seconds_left: Option<u32>,
}

fn read_battery_snapshot(dev: &mut BatteryDevice) -> BatteryReading {
    let mut ps = SYSTEM_POWER_STATUS::default();
    unsafe {
        let _ = GetSystemPowerStatus(&mut ps);
    }
    if ps.BatteryFlag == 128 || ps.BatteryFlag == 255 {
        return BatteryReading {
            present: false,
            percent: 100,
            on_ac: true,
            charging: false,
            discharging: false,
            watts: 0.0,
            capacity_mwh: None,
            full_mwh: None,
            design_mwh: None,
            cycles: None,
            seconds_left: None,
        };
    }

    let percent = ps.BatteryLifePercent.min(100);
    let on_ac = ps.ACLineStatus == 1;
    let ioctl_data = dev.read();
    let (state, rate, cap_raw, full_raw, design_raw, cycles_raw) =
        ioctl_data.unwrap_or((0, 0, 0, 0, 0, 0));

    let mut charging = (state & 4) != 0 || ((ps.BatteryFlag & 8) != 0);
    let mut discharging = (state & 2) != 0;
    if !charging && !discharging && rate != 0 {
        charging = on_ac;
        discharging = !on_ac;
    }

    let w = (f64::from(rate) / 1000.0).abs();
    let watts = if charging {
        w
    } else if discharging {
        -w
    } else {
        0.0
    };

    let full_mwh = (ioctl_data.is_some() && full_raw > 0 && full_raw != u32::MAX).then_some(full_raw);
    let design_mwh =
        (ioctl_data.is_some() && design_raw > 0 && design_raw != u32::MAX).then_some(design_raw);
    let cycles = (ioctl_data.is_some() && cycles_raw > 0 && cycles_raw != u32::MAX).then_some(cycles_raw);
    let capacity_mwh = if ioctl_data.is_some() && cap_raw > 0 && cap_raw != u32::MAX {
        Some(cap_raw)
    } else {
        full_mwh.map(|f| (f64::from(f) * f64::from(percent) / 100.0).round() as u32)
    };

    let seconds_left = if charging {
        if ps.BatteryFullLifeTime > 0 && ps.BatteryFullLifeTime != u32::MAX {
            Some(ps.BatteryFullLifeTime)
        } else if let (Some(cap), Some(full)) = (capacity_mwh, full_mwh)
            && full > cap
            && w > 0.3
        {
            Some(((f64::from(full - cap) / w) * 3600.0).round() as u32)
        } else {
            None
        }
    } else if ps.BatteryLifeTime > 0 && ps.BatteryLifeTime != u32::MAX {
        Some(ps.BatteryLifeTime)
    } else if discharging
        && let Some(cap) = capacity_mwh
        && cap > 0
        && w > 0.3
    {
        Some(((f64::from(cap) / w) * 3600.0).round() as u32)
    } else {
        None
    };

    BatteryReading {
        present: true,
        percent,
        on_ac,
        charging,
        discharging,
        watts,
        capacity_mwh,
        full_mwh,
        design_mwh,
        cycles,
        seconds_left,
    }
}

struct EnergyMeter {
    handle: OwnedKernelHandle,
    channels: usize,
    pkg_channel: usize,
    last: (u64, u64),
}

impl EnergyMeter {
    fn open() -> Option<Self> {
        for path in enumerate_device_interface_paths(&EMI_GUID) {
            let Some(handle) = open_device_handle(&path, 0x8000_0000) else {
                continue;
            };
            let mut buf = [0u8; 4];
            let ok_ver = device_ioctl(handle.raw(), IOCTL_EMI_GET_VERSION, &[], &mut buf)
                && u16::from_le_bytes([buf[0], buf[1]]) >= 2
                && device_ioctl(handle.raw(), IOCTL_EMI_GET_METADATA_SIZE, &[], &mut buf);
            if !ok_ver {
                continue;
            }
            let md_len = u32::from_le_bytes(buf) as usize;
            if !(68..=1_048_576).contains(&md_len) {
                continue;
            }
            let mut md = vec![0u8; md_len];
            if !device_ioctl(handle.raw(), IOCTL_EMI_GET_METADATA, &[], &mut md) {
                continue;
            }
            let count = u16::from_le_bytes([md[66], md[67]]) as usize;
            let mut offset = 68usize;
            for ch_idx in 0..count {
                if offset + 6 > md.len() {
                    break;
                }
                let size = u16::from_le_bytes([md[offset + 4], md[offset + 5]]) as usize;
                let end = (offset + 6 + size).min(md.len());
                let name_u16: Vec<u16> = md[offset + 6..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_le_bytes(c))
                    .collect();
                let name = String::from_utf16_lossy(&name_u16)
                    .trim_end_matches('\0')
                    .to_ascii_uppercase();
                if name.ends_with("_PKG") {
                    return Some(Self {
                        handle,
                        channels: count,
                        pkg_channel: ch_idx,
                        last: (0, 0),
                    });
                }
                offset += 6 + size;
            }
        }
        None
    }

    fn watts(&mut self) -> Option<f64> {
        let mut meas = vec![0u8; 16 * self.channels];
        if !device_ioctl(self.handle.raw(), IOCTL_EMI_GET_MEASUREMENT, &[], &mut meas) {
            return None;
        }
        let off = self.pkg_channel * 16;
        let energy = u64::from_le_bytes(meas.get(off..off + 8)?.try_into().ok()?);
        let ticks = u64::from_le_bytes(meas.get(off + 8..off + 16)?.try_into().ok()?);
        let (prev_e, prev_t) = self.last;
        self.last = (energy, ticks);
        if prev_t == 0 || ticks <= prev_t || energy < prev_e {
            return None;
        }
        let w = (energy - prev_e) as f64 * 3600.0 / 1e12 / ((ticks - prev_t) as f64 / 1e7);
        (w.is_finite() && (0.0..=300.0).contains(&w)).then_some(w)
    }
}

type NvmlNoArgsFn = unsafe extern "C" fn() -> i32;
type NvmlHandleFn = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type NvmlPowerFn = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;

struct Nvml {
    lib: HMODULE,
    dev: *mut c_void,
    shutdown: Option<NvmlNoArgsFn>,
    power: NvmlPowerFn,
}

unsafe impl Send for Nvml {}

impl Nvml {
    fn open() -> Option<Self> {
        unsafe {
            let lib = LoadLibraryW(w!("nvml.dll"))
                .or_else(|_| LoadLibraryW(w!("C:\\Windows\\System32\\nvml.dll")))
                .ok()?;
            let init_raw = GetProcAddress(lib, PCSTR(c"nvmlInit_v2".as_ptr().cast()));
            let handle_raw =
                GetProcAddress(lib, PCSTR(c"nvmlDeviceGetHandleByIndex_v2".as_ptr().cast()));
            let power_raw = GetProcAddress(lib, PCSTR(c"nvmlDeviceGetPowerUsage".as_ptr().cast()));
            let shutdown_raw = GetProcAddress(lib, PCSTR(c"nvmlShutdown".as_ptr().cast()));
            let (Some(init_f), Some(handle_f), Some(power_f)) = (init_raw, handle_raw, power_raw)
            else {
                let _ = FreeLibrary(lib);
                return None;
            };
            let init: NvmlNoArgsFn = std::mem::transmute(init_f);
            let get_handle: NvmlHandleFn = std::mem::transmute(handle_f);
            let power: NvmlPowerFn = std::mem::transmute(power_f);
            let shutdown: Option<NvmlNoArgsFn> = shutdown_raw.map(|f| std::mem::transmute(f));
            if init() != 0 {
                let _ = FreeLibrary(lib);
                return None;
            }
            let mut dev = std::ptr::null_mut();
            if get_handle(0, &mut dev) != 0 || dev.is_null() {
                if let Some(sd) = shutdown {
                    let _ = sd();
                }
                let _ = FreeLibrary(lib);
                return None;
            }
            Some(Self {
                lib,
                dev,
                shutdown,
                power,
            })
        }
    }

    fn watts(&self) -> Option<f64> {
        let mut mw = 0u32;
        (unsafe { (self.power)(self.dev, &mut mw) } == 0).then_some(f64::from(mw) / 1000.0)
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            if let Some(sd) = self.shutdown {
                let _ = sd();
            }
            if !self.lib.is_invalid() {
                let _ = FreeLibrary(self.lib);
            }
        }
    }
}

/// Persisted and live power breakdown sampler with Optimus sleep guard and `rest_w` learning.
pub struct PowerMeter {
    dev: BatteryDevice,
    cpu: Option<EnergyMeter>,
    gpu: Option<Nvml>,
    opened: bool,
    next_gpu: Option<Instant>,
    gpu_asleep: bool,
    rest_w: f64,
    rest_learned: bool,
    learned_ticks: u32,
    cpu_avg: Option<f64>,
    gpu_avg: Option<f64>,
    last: Option<(PowerMeterSample, Instant)>,
}

unsafe impl Send for PowerMeter {}

fn power_state_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)?;
    Some(base.join("rune-mac-shell").join("power.json"))
}

/// Parses `"RestW"` from the lightweight JSON state file without extra dependencies.
pub fn parse_power_state_json(json: &str) -> Option<f64> {
    let key_pos = json.find("\"RestW\"").or_else(|| json.find("\"rest_w\""))?;
    let after_key = &json[key_pos..];
    let colon_pos = after_key.find(':')?;
    let after_colon = after_key[colon_pos + 1..].trim_start();
    let num_end = after_colon
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .unwrap_or(after_colon.len());
    let val = after_colon[..num_end].parse::<f64>().ok()?;
    (val.is_finite() && (1.0..=120.0).contains(&val)).then_some(val)
}

/// Serializes learned `rest_w` to a compact JSON object.
pub fn serialize_power_state_json(rest_w: f64) -> String {
    let rounded = (rest_w.clamp(2.0, 60.0) * 100.0).round() / 100.0;
    format!("{{\"RestW\":{rounded:.2}}}")
}

/// Pure EMA update step for non-CPU/GPU platform draw (`rest_w`) during on-battery discharge.
pub fn update_rest_learning(
    measured: bool,
    cpu_w: Option<f64>,
    discharge_draw_w: Option<f64>,
    parts_w: f64,
    rest_w: &mut f64,
    rest_learned: &mut bool,
    learned_ticks: &mut u32,
) -> bool {
    match (measured, cpu_w, discharge_draw_w) {
        (true, Some(_), Some(draw)) if draw.is_finite() => {
            let rest = (draw - parts_w).clamp(2.0, 60.0);
            *learned_ticks = learned_ticks.saturating_add(1);
            if *learned_ticks > 5 {
                *rest_w = if *rest_learned {
                    *rest_w + (rest - *rest_w) * 0.05
                } else {
                    rest
                };
                *rest_learned = true;
                return (*learned_ticks).is_multiple_of(30);
            }
            false
        }
        _ => {
            *learned_ticks = 0;
            false
        }
    }
}

#[inline]
fn ema_smooth(avg: Option<f64>, now: Option<f64>) -> Option<f64> {
    match (avg, now) {
        (_, None) => avg,
        (Some(a), Some(n)) => Some(a + (n - a) * 0.35),
        (None, n) => n,
    }
}

impl Default for PowerMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl PowerMeter {
    /// Creates a new [`PowerMeter`], loading any previously calibrated `RestW` baseline.
    pub fn new() -> Self {
        let saved = power_state_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| parse_power_state_json(&s));
        Self {
            dev: BatteryDevice::default(),
            cpu: None,
            gpu: None,
            opened: false,
            next_gpu: None,
            gpu_asleep: false,
            rest_w: saved.unwrap_or(DEFAULT_REST_W),
            rest_learned: saved.is_some(),
            learned_ticks: 0,
            cpu_avg: None,
            gpu_avg: None,
            last: None,
        }
    }

    /// Returns a cached sample newer than 5 seconds so reopening the popover shows metrics instantly.
    pub fn recent(&self) -> Option<PowerMeterSample> {
        self.last
            .filter(|(_, ts)| ts.elapsed().as_millis() < 5_000)
            .map(|(sample, _)| sample)
    }

    /// Reads Battery IOCTLs, EMI v2 CPU RAPL, and NVML GPU power (run on background MTA thread).
    pub fn read(&mut self) -> PowerMeterSample {
        if !self.opened {
            self.opened = true;
            self.cpu = EnergyMeter::open();
            self.gpu = Nvml::open();
        }
        let b = read_battery_snapshot(&mut self.dev);
        let cpu_now = self.cpu.as_mut().and_then(EnergyMeter::watts);
        self.cpu_avg = ema_smooth(self.cpu_avg, cpu_now);
        self.read_gpu();

        let parts = self.cpu_avg.unwrap_or(0.0) + self.gpu_avg.unwrap_or(0.0);
        let measured = b.present && !b.on_ac && b.discharging;
        let discharge_draw = b.discharging.then_some(-b.watts);
        if update_rest_learning(
            measured,
            self.cpu_avg,
            discharge_draw,
            parts,
            &mut self.rest_w,
            &mut self.rest_learned,
            &mut self.learned_ticks,
        ) {
            self.save();
        }

        let total_w = match (measured, discharge_draw) {
            (true, Some(d)) if d > 0.1 => d,
            _ => (parts + self.rest_w).max(0.0),
        };
        let flow_w = if b.present { b.watts } else { 0.0 };
        let dc_in_w = if b.on_ac || !b.present {
            (total_w + flow_w).max(0.0)
        } else {
            0.0
        };
        let sample = PowerMeterSample {
            present: b.present,
            percent: b.percent,
            on_ac: b.on_ac,
            charging: b.charging,
            discharging: b.discharging,
            watts: b.watts,
            capacity_mwh: b.capacity_mwh,
            full_mwh: b.full_mwh,
            design_mwh: b.design_mwh,
            cycles: b.cycles,
            seconds_left: b.seconds_left,
            cpu_w: self.cpu_avg,
            gpu_w: self.gpu_avg,
            gpu_asleep: self.gpu_asleep,
            rest_w: self.rest_w,
            rest_learned: self.rest_learned,
            total_w,
            total_measured: measured && discharge_draw.is_some_and(|d| d > 0.1),
            dc_in_w,
            flow_w,
        };
        self.last = Some((sample, Instant::now()));
        sample
    }

    fn read_gpu(&mut self) {
        let Some(ref g) = self.gpu else {
            return;
        };
        if self.next_gpu.is_some_and(|deadline| Instant::now() < deadline) {
            return;
        }
        let started = Instant::now();
        let watts = g.watts();
        let slept = started.elapsed().as_millis() > GPU_SLOW_MS;
        if slept {
            self.gpu_asleep = true;
            self.gpu_avg = Some(0.0);
        } else {
            self.gpu_asleep = false;
            self.gpu_avg = ema_smooth(self.gpu_avg, watts);
        }
        let delay_ms = if slept {
            GPU_POLL_ASLEEP_MS
        } else {
            GPU_POLL_NORMAL_MS
        };
        self.next_gpu = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    fn save(&self) {
        let Some(path) = power_state_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, serialize_power_state_json(self.rest_w));
    }

    /// Persists learned `rest_w` when the battery popover closes.
    pub fn flush(&mut self) {
        if self.learned_ticks > 5 {
            self.save();
        }
    }
}

static POWER_METER: OnceLock<Mutex<PowerMeter>> = OnceLock::new();
static POWER_METER_BUSY: AtomicBool = AtomicBool::new(false);

fn shared_power_meter() -> &'static Mutex<PowerMeter> {
    POWER_METER.get_or_init(|| Mutex::new(PowerMeter::new()))
}

/// Non-blocking UI-safe lookup returning a `< 5s` fresh [`PowerMeterSample`], if available.
pub fn recent_power_meter_sample() -> Option<PowerMeterSample> {
    shared_power_meter().try_lock().ok().and_then(|m| m.recent())
}

/// Submits a single-flight MTA worker read of [`PowerMeter::read`] and passes the result to `on_done`.
pub fn read_power_meter_async<F>(on_done: F) -> bool
where
    F: FnOnce(PowerMeterSample) + Send + 'static,
{
    submit_mta_single_flight(&POWER_METER_BUSY, move || {
        let sample = match shared_power_meter().lock() {
            Ok(mut guard) => guard.read(),
            Err(poisoned) => poisoned.into_inner().read(),
        };
        on_done(sample);
    })
}

/// Flushes learned `rest_w` calibration off the UI thread when the Battery popover closes.
pub fn flush_power_meter_async() {
    super::thread_pool::submit_mta(|| {
        if let Ok(mut guard) = shared_power_meter().lock() {
            guard.flush();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_learning_waits_five_ticks_clamps_and_converges() {
        let mut rest_w = 14.0;
        let mut learned = false;
        let mut ticks = 0;

        for _ in 0..5 {
            assert!(!update_rest_learning(
                true,
                Some(8.0),
                Some(20.0),
                10.0,
                &mut rest_w,
                &mut learned,
                &mut ticks,
            ));
        }
        assert!(!learned);
        assert_eq!(rest_w, 14.0);

        assert!(!update_rest_learning(
            true,
            Some(8.0),
            Some(20.0),
            10.0,
            &mut rest_w,
            &mut learned,
            &mut ticks,
        ));
        assert!(learned);
        assert!((rest_w - 10.0).abs() < 1e-6);

        for _ in 0..24 {
            let _ = update_rest_learning(
                true,
                Some(8.0),
                Some(120.0),
                10.0,
                &mut rest_w,
                &mut learned,
                &mut ticks,
            );
        }
        assert!(rest_w > 10.0 && rest_w <= 60.0);
        assert_eq!(ticks, 30);

        // Switching back to AC resets tick counter cleanly without clearing learned flag.
        update_rest_learning(
            false,
            Some(8.0),
            None,
            8.0,
            &mut rest_w,
            &mut learned,
            &mut ticks,
        );
        assert_eq!(ticks, 0);
        assert!(learned);
    }

    #[test]
    fn power_state_json_roundtrips_and_rejects_corrupt_values() {
        let json = serialize_power_state_json(11.346);
        assert_eq!(json, "{\"RestW\":11.35}");
        assert_eq!(parse_power_state_json(&json), Some(11.35));
        assert_eq!(parse_power_state_json("{}"), None);
        assert_eq!(parse_power_state_json("{\"RestW\": 999.0}"), None);
    }
}
