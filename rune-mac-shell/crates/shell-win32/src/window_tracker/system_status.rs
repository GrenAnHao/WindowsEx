use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{FILETIME, PROPERTYKEY};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
    IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::PCWSTR;

use crate::ComGuard;

/// System status summary for the Top MenuBar right status area.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemStatus {
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
    pub has_battery: bool,
    pub volume_percent: Option<u8>,
    pub is_muted: bool,
    pub memory_load_percent: u32,
    pub memory_used_mb: u64,
    pub memory_total_mb: u64,
    pub cpu_usage_percent: Option<f32>,
    pub formatted_datetime: String,
}


// ---------------------------------------------------------------------------
// System Status (`get_system_status`)
// ---------------------------------------------------------------------------

static PREV_CPU_TIMES: OnceLock<Mutex<Option<(u64, u64, u64)>>> = OnceLock::new();

pub(super) fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn sample_cpu_usage() -> Option<f32> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.is_err() {
        return None;
    }
    let cur = (
        filetime_to_u64(idle),
        filetime_to_u64(kernel),
        filetime_to_u64(user),
    );
    let slot = PREV_CPU_TIMES.get_or_init(|| Mutex::new(None));
    let mut prev_guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    let result = prev_guard.and_then(|(p_idle, p_kernel, p_user)| {
        let d_idle = cur.0.saturating_sub(p_idle);
        let d_kernel = cur.1.saturating_sub(p_kernel);
        let d_user = cur.2.saturating_sub(p_user);
        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            None
        } else {
            let busy = total.saturating_sub(d_idle);
            Some(((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
        }
    });
    *prev_guard = Some(cur);
    result
}

#[windows_core::implement(IMMNotificationClient)]
struct AudioNotifyClient {
    dirty: Arc<AtomicBool>,
}

impl IMMNotificationClient_Impl for AudioNotifyClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender {
            self.dirty.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Persistent per-thread COM handle to the default audio render endpoint volume, refreshed via
/// `IMMNotificationClient` rather than periodic re-activation.
/// Drop order inside [`Drop`] is load-bearing: `notify_client`, `endpoint`, & `enumerator` MUST
/// drop strictly BEFORE `_com` (`CoUninitialize`).
struct CachedAudioEndpoint {
    endpoint: Option<IAudioEndpointVolume>,
    enumerator: Option<IMMDeviceEnumerator>,
    notify_client: Option<IMMNotificationClient>,
    device_dirty: Arc<AtomicBool>,
    notify_registered: bool,
    last_fallback_probe: Instant,
    _com: Option<ComGuard>,
}

impl CachedAudioEndpoint {
    fn new() -> Self {
        let com = ComGuard::init_mta_or_retain();
        let enumerator: Option<IMMDeviceEnumerator> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
        let device_dirty = Arc::new(AtomicBool::new(false));
        let mut this = Self {
            endpoint: None,
            enumerator,
            notify_client: None,
            device_dirty,
            notify_registered: false,
            last_fallback_probe: Instant::now(),
            _com: Some(com),
        };
        this.register_notify_if_needed();
        this.endpoint = this.enumerator.as_ref().and_then(bind_default_audio_endpoint);
        this
    }

    fn register_notify_if_needed(&mut self) {
        if self.notify_registered {
            return;
        }
        let Some(ref enum_ref) = self.enumerator else {
            return;
        };
        let client = self.notify_client.get_or_insert_with(|| {
            AudioNotifyClient {
                dirty: Arc::clone(&self.device_dirty),
            }
            .into()
        });
        if unsafe { enum_ref.RegisterEndpointNotificationCallback(&*client) }.is_ok() {
            self.notify_registered = true;
        }
    }

    fn unregister_notify(&mut self) {
        if self.notify_registered
            && let (Some(enum_ref), Some(client)) = (&self.enumerator, &self.notify_client)
        {
            unsafe {
                let _ = enum_ref.UnregisterEndpointNotificationCallback(client);
            }
        }
        self.notify_registered = false;
    }

    fn rebind(&mut self, force_new_enumerator: bool) {
        if force_new_enumerator {
            self.unregister_notify();
            self.endpoint = None;
            self.enumerator = None;
        }
        if self.enumerator.is_none() {
            self.enumerator =
                unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
        }
        self.register_notify_if_needed();
        self.endpoint = self.enumerator.as_ref().and_then(bind_default_audio_endpoint);
        if self.endpoint.is_none() && !force_new_enumerator && self.enumerator.is_some() {
            // Enumerator RPC proxy may be stale (e.g. `Audiosrv` restarted): recreate once.
            self.unregister_notify();
            self.enumerator =
                unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
            self.register_notify_if_needed();
            self.endpoint = self.enumerator.as_ref().and_then(bind_default_audio_endpoint);
        }
        self.last_fallback_probe = Instant::now();
    }

    fn query(&mut self) -> (Option<u8>, bool) {
        let dirty = self.device_dirty.swap(false, Ordering::AcqRel);
        let fallback_due = !self.notify_registered
            && self.last_fallback_probe.elapsed() >= Duration::from_secs(30);
        if dirty || fallback_due {
            self.rebind(false);
        }

        if let Some(ref ep) = self.endpoint {
            if let (Ok(scalar), Ok(muted)) = unsafe {
                (ep.GetMasterVolumeLevelScalar(), ep.GetMute())
            } {
                let percent = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
                return (Some(percent), muted.as_bool());
            }
            // Endpoint invalidated — rebind once immediately (refreshing enumerator if dead).
            self.rebind(true);
            if let Some(ref fresh_ep) = self.endpoint
                && let (Ok(scalar), Ok(muted)) = unsafe {
                    (fresh_ep.GetMasterVolumeLevelScalar(), fresh_ep.GetMute())
                }
            {
                let percent = (scalar.clamp(0.0, 1.0) * 100.0).round() as u8;
                return (Some(percent), muted.as_bool());
            }
        }
        (None, false)
    }
}

impl Drop for CachedAudioEndpoint {
    fn drop(&mut self) {
        if crate::is_process_shutting_down() {
            std::mem::forget(self.notify_client.take());
            std::mem::forget(self.endpoint.take());
            std::mem::forget(self.enumerator.take());
            std::mem::forget(self._com.take());
            return;
        }
        self.unregister_notify();
        self.notify_client = None;
        self.endpoint = None;
        self.enumerator = None;
        let _ = self._com.take();
    }
}

fn bind_default_audio_endpoint(enumerator: &IMMDeviceEnumerator) -> Option<IAudioEndpointVolume> {
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }.ok()?;
    unsafe { device.Activate(CLSCTX_ALL, None) }.ok()
}

thread_local! {
    static THREAD_AUDIO_ENDPOINT: RefCell<Option<CachedAudioEndpoint>> = const { RefCell::new(None) };
}

/// Explicitly drops the calling thread's cached `IAudioEndpointVolume` + `IMMNotificationClient`
/// before its enclosing `ComGuard` tears down the thread's COM apartment.
pub fn release_thread_audio_endpoint() {
    let _ = THREAD_AUDIO_ENDPOINT.try_with(|cell| {
        let _ = cell.borrow_mut().take();
    });
}

fn query_audio_volume() -> (Option<u8>, bool) {
    THREAD_AUDIO_ENDPOINT.with(|cell| {
        let mut guard = cell.borrow_mut();
        let cached = guard.get_or_insert_with(CachedAudioEndpoint::new);
        cached.query()
    })
}

/// Queries live Windows endpoint audio volume `(percent, is_muted)` directly via
/// `IAudioEndpointVolume`.
pub fn query_audio_volume_live() -> (Option<u8>, bool) {
    query_audio_volume()
}

/// Returns `true` when the active Windows user default UI language is Chinese (`LANG_CHINESE == 0x04`).
pub fn detect_system_locale_is_zh() -> bool {
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    (lang_id & 0x03FF) == 0x04
}

/// Pure macOS-style date/time formatter supporting both Chinese (`"11月26日 周四 10:31"`) and
/// English (`"Thu Nov 26  10:31"`).
///
/// `day_of_week`: `0` = Sunday .. `6` = Saturday (matching Win32 `SYSTEMTIME::wDayOfWeek`).
pub fn format_macos_datetime_parts(
    month: u16,
    day: u16,
    day_of_week: u16,
    hour: u16,
    minute: u16,
    is_zh: bool,
) -> String {
    if is_zh {
        let weekday = match day_of_week {
            0 => "周日",
            1 => "周一",
            2 => "周二",
            3 => "周三",
            4 => "周四",
            5 => "周五",
            6 => "周六",
            _ => "",
        };
        if weekday.is_empty() {
            format!("{month}月{day}日 {hour:02}:{minute:02}")
        } else {
            format!("{month}月{day}日 {weekday} {hour:02}:{minute:02}")
        }
    } else {
        let weekday = match day_of_week {
            0 => "Sun",
            1 => "Mon",
            2 => "Tue",
            3 => "Wed",
            4 => "Thu",
            5 => "Fri",
            6 => "Sat",
            _ => "",
        };
        let month_name = match month {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "",
        };
        match (weekday.is_empty(), month_name.is_empty()) {
            (false, false) => format!("{weekday} {month_name} {day}  {hour:02}:{minute:02}"),
            (true, false) => format!("{month_name} {day}  {hour:02}:{minute:02}"),
            _ => format!("{month}/{day}  {hour:02}:{minute:02}"),
        }
    }
}

/// Formats the live local system clock in macOS MenuBar style (`"11月26日 周四 10:31"` when
/// `is_zh` is `true`, `"Thu Nov 26  10:31"` when `is_zh` is `false`).
pub fn format_macos_datetime_localized(is_zh: bool) -> String {
    let st = unsafe { GetLocalTime() };
    format_macos_datetime_parts(
        st.wMonth,
        st.wDay,
        st.wDayOfWeek,
        st.wHour,
        st.wMinute,
        is_zh,
    )
}

/// Formats a macOS-style Chinese localized date/time string, e.g. `11月25日 周三 09:10`.
///
/// Kept delegating to `is_zh = true` for backwards compatibility.
pub fn format_macos_datetime(
    month: u16,
    day: u16,
    day_of_week: u16,
    hour: u16,
    minute: u16,
) -> String {
    format_macos_datetime_parts(month, day, day_of_week, hour, minute, true)
}

/// Queries live system status with localized date/time formatting (`is_zh`).
pub fn get_system_status_localized(is_zh: bool) -> SystemStatus {
    let mut sps = SYSTEM_POWER_STATUS::default();
    let (has_battery, battery_percent, is_charging) =
        if unsafe { GetSystemPowerStatus(&mut sps) }.is_ok() {
            let no_battery = (sps.BatteryFlag & 128) != 0 || sps.BatteryFlag == 255;
            let pct = if !no_battery && sps.BatteryLifePercent <= 100 {
                Some(sps.BatteryLifePercent)
            } else {
                None
            };
            let charging = sps.ACLineStatus == 1 || (sps.BatteryFlag & 8) != 0;
            (!no_battery, pct, charging)
        } else {
            (false, None, false)
        };

    let (volume_percent, is_muted) = query_audio_volume();

    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let (memory_load_percent, memory_used_mb, memory_total_mb) =
        if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
            let total_mb = mem.ullTotalPhys / (1024 * 1024);
            let avail_mb = mem.ullAvailPhys / (1024 * 1024);
            (mem.dwMemoryLoad, total_mb.saturating_sub(avail_mb), total_mb)
        } else {
            (0, 0, 0)
        };

    let cpu_usage_percent = sample_cpu_usage();
    let formatted_datetime = format_macos_datetime_localized(is_zh);

    SystemStatus {
        battery_percent,
        is_charging,
        has_battery,
        volume_percent,
        is_muted,
        memory_load_percent,
        memory_used_mb,
        memory_total_mb,
        cpu_usage_percent,
        formatted_datetime,
    }
}

/// Queries live system status: battery, volume/mute, memory, CPU usage, and formatted local time.
pub fn get_system_status() -> SystemStatus {
    get_system_status_localized(true)
}
