//! Multi-monitor smart display brightness controller (Laptop `\\.\LCD` IOCTL -> WMI -> External
//! Monitor DDC/CI via `dxva2.dll`).
//!
//! # Resolution Order (Executed Strictly Off the UI Thread)
//! 1. **Built-in Laptop Panel (`\\.\LCD` IOCTL)**: `CreateFileW(r"\\.\LCD", ...)` +
//!    `DeviceIoControl(0x230498 / 0x23049C)` honoring AC vs DC brightness bytes.
//! 2. **Laptop WMI Fallback (`root\WMI`)**: `WmiMonitorBrightness` /
//!    `WmiMonitorBrightnessMethods::WmiSetBrightness` on MTA (`MtaComGuard::enter()`).
//! 3. **Desktop External Monitor DDC/CI (`dxva2.dll`)**: Targeting the exact `HMONITOR` where
//!    Control Center was opened (`GetNumberOfPhysicalMonitorsFromHMONITOR` ->
//!    `GetPhysicalMonitorsFromHMONITOR` -> `GetMonitorBrightness` / `SetMonitorBrightness`
//!    protected by RAII [`PhysicalMonitorsGuard`] calling `DestroyPhysicalMonitors` on drop).
//!
//! Slider writes use a latest-value-wins coalescing background actor throttled to **`80 ms`** for
//! DDC/CI external displays (preventing I2C bus stalls) and **`16 ms`** for internal panels.
//! If neither internal backlight nor DDC/CI is supported for the target display, returns `None` so
//! Control Center cleanly hides the brightness card rather than rendering a dead slider.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, CoTaskMemFree, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_I4, VT_UI1, VariantClear, VariantToInt32, VariantToStringAlloc,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};
use windows::core::{BSTR, HSTRING, w};

use super::raii_handles::OwnedKernelHandle;
use super::thread_pool::{MtaComGuard, submit_mta_single_flight};

const IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS: u32 = 0x0023_0498;
const IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS: u32 = 0x0023_049C;

/// Minimum interval between DDC/CI I2C brightness writes (`80 ms`) so external monitor buses
/// never stall during rapid slider dragging.
pub const DDC_BRIGHTNESS_THROTTLE_MS: u64 = 80;
const INTERNAL_LCD_THROTTLE_MS: u64 = 16;

static BRIGHTNESS_PROBE_BUSY: AtomicBool = AtomicBool::new(false);

/// Identifies which hardware backend drives brightness for the active display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrightnessBackend {
    InternalLcdIoctl,
    InternalWmi,
    ExternalDdcCi { hmonitor: isize },
}

/// Pure-Rust display brightness snapshot returned by [`probe_display_brightness_for_monitor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayBrightnessSnapshot {
    pub percent: u8,
    pub backend: BrightnessBackend,
}

// ---------------------------------------------------------------------------
// 1. Laptop Internal Panel (`\\.\LCD` IOCTL)
// ---------------------------------------------------------------------------

fn open_lcd_device() -> Option<OwnedKernelHandle> {
    let raw = unsafe {
        CreateFileW(
            w!(r"\\.\LCD"),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .ok()?;
    OwnedKernelHandle::from_valid(raw)
}

fn read_internal_lcd_brightness() -> Option<u8> {
    let lcd = open_lcd_device()?;
    let mut out = [0u8; 3];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            lcd.raw(),
            IOCTL_VIDEO_QUERY_DISPLAY_BRIGHTNESS,
            None,
            0,
            Some(out.as_mut_ptr().cast::<c_void>()),
            out.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .is_ok();
    if !ok || returned < 3 {
        return None;
    }

    let mut power = SYSTEM_POWER_STATUS::default();
    let on_ac = if unsafe { GetSystemPowerStatus(&mut power) }.is_ok() {
        power.ACLineStatus != 0
    } else {
        out[0] != 2
    };
    let raw = if on_ac { out[1] } else { out[2] };
    (raw <= 100).then_some(raw)
}

fn write_internal_lcd_brightness(percent: u8) -> bool {
    let Some(lcd) = open_lcd_device() else {
        return false;
    };
    let clamped = percent.min(100);
    // DISPLAY_BRIGHTNESS: [policy = 3 (AC | DC), ac_brightness, dc_brightness].
    let input = [3u8, clamped, clamped];
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            lcd.raw(),
            IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS,
            Some(input.as_ptr().cast::<c_void>()),
            input.len() as u32,
            None,
            0,
            Some(&mut returned),
            None,
        )
    }
    .is_ok()
}

// ---------------------------------------------------------------------------
// 2. Laptop WMI Fallback (`root\WMI` `WmiMonitorBrightness`)
// ---------------------------------------------------------------------------

fn connect_wmi_root_wmi() -> Option<IWbemServices> {
    unsafe {
        let locator: IWbemLocator =
            CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
        let svc = locator
            .ConnectServer(
                &BSTR::from(r"root\WMI"),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
            .ok()?;
        CoSetProxyBlanket(
            &svc,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
        .ok()?;
        Some(svc)
    }
}

fn query_first_wmi_object(svc: &IWbemServices, wql: &str) -> Option<IWbemClassObject> {
    unsafe {
        let enumerator: IEnumWbemClassObject = svc
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(wql),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;
        let mut objs = [None];
        let mut returned = 0u32;
        let _ = enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned);
        objs[0].take()
    }
}

fn read_wmi_variant(obj: &IWbemClassObject, prop: &str) -> Option<VARIANT> {
    let mut v = VARIANT::default();
    unsafe { obj.Get(&HSTRING::from(prop), 0, &mut v, None, None).ok()? };
    Some(v)
}

fn read_wmi_brightness() -> Option<u8> {
    // Keep MTA COM initialized strictly longer than all WMI COM interfaces (`svc`, `obj`).
    let _com = MtaComGuard::enter();
    let svc = connect_wmi_root_wmi()?;
    let obj = query_first_wmi_object(
        &svc,
        "SELECT CurrentBrightness FROM WmiMonitorBrightness",
    )?;
    let mut v = read_wmi_variant(&obj, "CurrentBrightness")?;
    let val = unsafe { VariantToInt32(&v).ok() };
    unsafe {
        let _ = VariantClear(&mut v);
    }
    let val = val?;
    (0..=100).contains(&val).then_some(val as u8)
}

fn put_wmi_int(obj: &IWbemClassObject, name: &str, vt: VARENUM, val: i32) -> bool {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = vt;
        if vt == VT_UI1 {
            inner.Anonymous.bVal = val as u8;
        } else {
            inner.Anonymous.lVal = val;
        }
        let ok = obj.Put(&HSTRING::from(name), 0, &v, 0).is_ok();
        let _ = VariantClear(&mut v);
        ok
    }
}

fn write_wmi_brightness(percent: u8) -> bool {
    // Keep MTA COM initialized strictly longer than all WMI COM interfaces (`svc`, `inst`, `args`).
    let _com = MtaComGuard::enter();
    let Some(svc) = connect_wmi_root_wmi() else {
        return false;
    };
    let Some(inst) = query_first_wmi_object(&svc, "SELECT * FROM WmiMonitorBrightnessMethods")
    else {
        return false;
    };
    let Some(mut path_var) = read_wmi_variant(&inst, "__PATH") else {
        return false;
    };
    let path_str = unsafe {
        let res = VariantToStringAlloc(&path_var).ok().map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0.cast::<c_void>()));
            s
        });
        let _ = VariantClear(&mut path_var);
        res
    };
    let Some(path_str) = path_str.filter(|s| !s.is_empty()) else {
        return false;
    };

    unsafe {
        let mut class_obj = None;
        if svc
            .GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                Default::default(),
                None,
                Some(&mut class_obj),
                None,
            )
            .is_err()
        {
            return false;
        }
        let Some(class_obj) = class_obj else {
            return false;
        };
        let mut sig = None;
        if class_obj
            .GetMethod(
                &HSTRING::from("WmiSetBrightness"),
                0,
                &mut sig,
                std::ptr::null_mut(),
            )
            .is_err()
        {
            return false;
        }
        let Some(sig) = sig else {
            return false;
        };
        let Ok(args) = sig.SpawnInstance(0) else {
            return false;
        };
        if !put_wmi_int(&args, "Timeout", VT_I4, 1)
            || !put_wmi_int(&args, "Brightness", VT_UI1, i32::from(percent.min(100)))
        {
            return false;
        }
        svc.ExecMethod(
            &BSTR::from(path_str),
            &BSTR::from("WmiSetBrightness"),
            Default::default(),
            None,
            &args,
            None,
            None,
        )
        .is_ok()
    }
}

// ---------------------------------------------------------------------------
// 3. Desktop External Monitor DDC/CI (`dxva2.dll` + RAII `DestroyPhysicalMonitors`)
// ---------------------------------------------------------------------------

/// RAII guard for `PHYSICAL_MONITOR` handles returned by `GetPhysicalMonitorsFromHMONITOR`,
/// guaranteeing `DestroyPhysicalMonitors` runs unconditionally on scope exit or panic unwind.
struct PhysicalMonitorsGuard(Vec<PHYSICAL_MONITOR>);

impl PhysicalMonitorsGuard {
    fn from_hmonitor(hmonitor_raw: isize) -> Option<Self> {
        if hmonitor_raw == 0 {
            return None;
        }
        let hmon = HMONITOR(hmonitor_raw as *mut c_void);
        let mut count = 0u32;
        unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut count) }.ok()?;
        if count == 0 {
            return None;
        }
        let mut monitors = vec![PHYSICAL_MONITOR::default(); count as usize];
        unsafe { GetPhysicalMonitorsFromHMONITOR(hmon, &mut monitors) }.ok()?;
        Some(Self(monitors))
    }

    fn monitors(&self) -> &[PHYSICAL_MONITOR] {
        &self.0
    }
}

impl Drop for PhysicalMonitorsGuard {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            unsafe {
                let _ = DestroyPhysicalMonitors(&self.0);
            }
            self.0.clear();
        }
    }
}

/// Normalizes raw DDC/CI brightness `(min, cur, max)` into an integer percentage `0..=100`.
#[inline]
pub fn normalize_ddc_brightness_percent(min: u32, cur: u32, max: u32) -> Option<u8> {
    if max <= min {
        return None;
    }
    let span = max - min;
    let clamped = cur.clamp(min, max) - min;
    let pct = ((u64::from(clamped) * 100 + u64::from(span) / 2) / u64::from(span)).min(100);
    Some(pct as u8)
}

/// Maps a percentage (`0..=100`) back into raw DDC/CI `[min, max]` range.
#[inline]
pub fn denormalize_ddc_brightness_raw(min: u32, max: u32, percent: u8) -> u32 {
    if max <= min {
        return min;
    }
    let span = u64::from(max - min);
    let pct = u64::from(percent.min(100));
    min + ((span * pct + 50) / 100) as u32
}

fn read_ddc_brightness_for_hmonitor(hmonitor_raw: isize) -> Option<u8> {
    let guard = PhysicalMonitorsGuard::from_hmonitor(hmonitor_raw)?;
    for pm in guard.monitors() {
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        let ok = unsafe { GetMonitorBrightness(pm.hPhysicalMonitor, &mut min, &mut cur, &mut max) };
        if ok != 0
            && let Some(pct) = normalize_ddc_brightness_percent(min, cur, max)
        {
            return Some(pct);
        }
    }
    None
}

fn write_ddc_brightness_for_hmonitor(hmonitor_raw: isize, percent: u8) -> bool {
    let Some(guard) = PhysicalMonitorsGuard::from_hmonitor(hmonitor_raw) else {
        return false;
    };
    let mut any_ok = false;
    for pm in guard.monitors() {
        let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
        let ok = unsafe { GetMonitorBrightness(pm.hPhysicalMonitor, &mut min, &mut cur, &mut max) };
        let target = if ok != 0 && max > min {
            denormalize_ddc_brightness_raw(min, max, percent)
        } else {
            u32::from(percent.min(100))
        };
        if unsafe { SetMonitorBrightness(pm.hPhysicalMonitor, target) } != 0 {
            any_ok = true;
        }
    }
    any_ok
}

// ---------------------------------------------------------------------------
// Unified Multi-Monitor Probe & Coalescing Throttled Write Actor
// ---------------------------------------------------------------------------

/// Probes brightness for `target_hmonitor` (`0` = primary/internal only) following the strict
/// 3-tier priority order: `\\.\LCD` IOCTL -> WMI `root\WMI` -> `dxva2.dll` DDC/CI on
/// `target_hmonitor`. Returns `None` if no controllable backlight/DDC-CI exists.
pub fn probe_display_brightness_for_monitor(
    target_hmonitor: isize,
) -> Option<DisplayBrightnessSnapshot> {
    if let Some(pct) = read_internal_lcd_brightness() {
        return Some(DisplayBrightnessSnapshot {
            percent: pct,
            backend: BrightnessBackend::InternalLcdIoctl,
        });
    }
    if let Some(pct) = read_wmi_brightness() {
        return Some(DisplayBrightnessSnapshot {
            percent: pct,
            backend: BrightnessBackend::InternalWmi,
        });
    }
    if target_hmonitor != 0
        && let Some(pct) = read_ddc_brightness_for_hmonitor(target_hmonitor)
    {
        return Some(DisplayBrightnessSnapshot {
            percent: pct,
            backend: BrightnessBackend::ExternalDdcCi {
                hmonitor: target_hmonitor,
            },
        });
    }
    None
}

/// Triggers a single-flight asynchronous brightness probe for `target_hmonitor` on MTA.
pub fn probe_display_brightness_async(
    target_hmonitor: isize,
    on_done: impl FnOnce(Option<DisplayBrightnessSnapshot>) + Send + 'static,
) -> bool {
    submit_mta_single_flight(&BRIGHTNESS_PROBE_BUSY, move || {
        let snap = probe_display_brightness_for_monitor(target_hmonitor);
        on_done(snap);
    })
}

const PENDING_NONE: u8 = u8::MAX;
static PENDING_BRIGHTNESS_PCT: AtomicU8 = AtomicU8::new(PENDING_NONE);
static PENDING_BRIGHTNESS_HMON: AtomicIsize = AtomicIsize::new(0);
static BRIGHTNESS_ACTOR_WAKE: OnceLock<(Mutex<()>, Condvar)> = OnceLock::new();

fn ensure_brightness_actor_wake() -> &'static (Mutex<()>, Condvar) {
    BRIGHTNESS_ACTOR_WAKE.get_or_init(|| {
        let pair = (Mutex::new(()), Condvar::new());
        let _ = std::thread::Builder::new()
            .name("os-brightness-actor".into())
            .spawn(brightness_actor_loop);
        pair
    })
}

fn brightness_actor_loop() {
    let _com = MtaComGuard::enter();
    let wake = BRIGHTNESS_ACTOR_WAKE.get_or_init(|| (Mutex::new(()), Condvar::new()));
    let mut last_apply_at = Instant::now()
        .checked_sub(Duration::from_millis(DDC_BRIGHTNESS_THROTTLE_MS))
        .unwrap_or_else(Instant::now);
    let mut last_was_ddc = false;

    loop {
        {
            let mut guard = wake.0.lock().unwrap_or_else(|e| e.into_inner());
            while PENDING_BRIGHTNESS_PCT.load(Ordering::Acquire) == PENDING_NONE {
                guard = wake.1.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
        }

        let min_interval = Duration::from_millis(if last_was_ddc {
            DDC_BRIGHTNESS_THROTTLE_MS
        } else {
            INTERNAL_LCD_THROTTLE_MS
        });
        let elapsed = last_apply_at.elapsed();
        if elapsed < min_interval {
            std::thread::sleep(min_interval - elapsed);
        }

        let pct = PENDING_BRIGHTNESS_PCT.swap(PENDING_NONE, Ordering::AcqRel);
        if pct == PENDING_NONE {
            continue;
        }
        let hmon = PENDING_BRIGHTNESS_HMON.load(Ordering::Acquire);

        if write_internal_lcd_brightness(pct) || write_wmi_brightness(pct) {
            last_was_ddc = false;
        } else if hmon != 0 {
            let _ = write_ddc_brightness_for_hmonitor(hmon, pct);
            last_was_ddc = true;
        }
        last_apply_at = Instant::now();
    }
}

/// Schedules a lock-free latest-value-wins display brightness write (`0..=100`) targeting either
/// the internal panel (`\\.\LCD` -> WMI) or the external display `target_hmonitor` (DDC/CI
/// throttled to `>= 80 ms` so rapid drags never stall I2C).
pub fn set_display_brightness_async(target_hmonitor: isize, percent: u8) {
    PENDING_BRIGHTNESS_HMON.store(target_hmonitor, Ordering::Release);
    PENDING_BRIGHTNESS_PCT.store(percent.min(100), Ordering::Release);
    let wake = ensure_brightness_actor_wake();
    wake.1.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddc_brightness_percent_mapping_round_trips_cleanly() {
        assert_eq!(normalize_ddc_brightness_percent(0, 0, 100), Some(0));
        assert_eq!(normalize_ddc_brightness_percent(0, 50, 100), Some(50));
        assert_eq!(normalize_ddc_brightness_percent(0, 100, 100), Some(100));
        assert_eq!(normalize_ddc_brightness_percent(20, 60, 100), Some(50));
        assert_eq!(normalize_ddc_brightness_percent(10, 10, 10), None);
        assert_eq!(normalize_ddc_brightness_percent(50, 40, 20), None);

        assert_eq!(denormalize_ddc_brightness_raw(0, 100, 75), 75);
        assert_eq!(denormalize_ddc_brightness_raw(20, 100, 50), 60);
        assert_eq!(denormalize_ddc_brightness_raw(20, 100, 150), 100);
    }

    #[test]
    fn brightness_probe_degrades_safely_with_zero_hmonitor() {
        // Must never panic on desktop PCs without internal LCD or DDC/CI.
        let snap = probe_display_brightness_for_monitor(0);
        if let Some(s) = snap {
            assert!(s.percent <= 100);
        }
    }
}
