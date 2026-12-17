use std::sync::Arc;

use rune_script::runtime::{Protocol, VmError, VmResult};
use rune_script::{ContextError, Module};
use serde::{Deserialize, Serialize};

use crate::host::HostExecContext;
use crate::host::context::{read_bits, rune_str, to_vm_result, vec_push_val, with_exec_ctx};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BatteryDeviceTelemetry {
    pub name: String,
    pub kind: String,
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostTelemetrySnapshot {
    pub year: u16, pub month: u8, pub day: u8, pub weekday_sun0: u8,
    pub hour: u8, pub minute: u8, pub second: u8,
    pub date_label: String, pub weekday_label: String, pub time_label: String,
    #[serde(default)] pub unix_secs: i64,
    #[serde(default = "default_utc_offset")] pub local_utc_offset_secs: i32,
    pub cpu_percent: u8, pub ram_percent: u8,
    #[serde(default)] pub ram_used_gb: f32,
    #[serde(default)] pub ram_total_gb: f32,
    #[serde(default)] pub disk_c_percent: u8,
    #[serde(default)] pub disk_c_used_gb: f32,
    #[serde(default)] pub disk_c_total_gb: f32,
    #[serde(default)] pub cpu_history: Vec<u8>,
    pub net_down_kbps: u32, pub net_up_kbps: u32,
    pub batteries: Vec<BatteryDeviceTelemetry>,
    pub audio_volume_percent: u8, pub audio_muted: bool,
    pub media_title: String, pub media_artist: String, pub media_album: String,
    pub media_playing: bool,
    #[serde(default)] pub media_has_artwork: bool,
    pub media_progress_01: f64,
    #[serde(default)] pub media_active: bool,
    #[serde(default)] pub media_app_name: String,
    #[serde(default)] pub media_position_secs: u32,
    #[serde(default)] pub media_duration_secs: u32,
    #[serde(default)] pub media_can_prev: bool,
    #[serde(default)] pub media_can_next: bool,
    #[serde(default)] pub media_can_toggle: bool,
    #[serde(default)] pub media_bg_top: Option<[u8; 3]>,
    #[serde(default)] pub media_bg_bottom: Option<[u8; 3]>,
    pub clipboard_preview: String, pub clipboard_mime: String,
    pub clipboard_char_count: usize, pub clipboard_seq: u64,
    pub desktop_focused: bool, pub location_name: String,
    #[serde(default = "default_locale_zh_cn")] pub locale: String,
    #[serde(default = "default_dark_true")] pub dark_mode: bool,
    #[serde(default)] pub reduce_transparency: bool,
}

const fn default_utc_offset() -> i32 { 8 * 3600 }
fn default_locale_zh_cn() -> String { "zh-CN".to_string() }
const fn default_dark_true() -> bool { true }

impl Default for HostTelemetrySnapshot {
    fn default() -> Self {
        Self {
            year: 2026, month: 12, day: 10, weekday_sun0: 4, hour: 9, minute: 41, second: 0,
            date_label: "12月10日".into(), weekday_label: "周四".into(), time_label: "09:41".into(),
            unix_secs: 1_796_902_060, local_utc_offset_secs: 8 * 3600,
            cpu_percent: 18, ram_percent: 42, ram_used_gb: 13.4, ram_total_gb: 32.0,
            disk_c_percent: 62, disk_c_used_gb: 312.4, disk_c_total_gb: 500.0,
            cpu_history: vec![16, 20, 24, 19, 28, 34, 26, 22, 18, 21, 25, 18],
            net_down_kbps: 1280, net_up_kbps: 340,
            batteries: vec![
                BatteryDeviceTelemetry { name: "Workstation".into(), kind: "laptop".into(), percent: 86, charging: true },
                BatteryDeviceTelemetry { name: "AirPods Pro".into(), kind: "airpods".into(), percent: 72, charging: false },
                BatteryDeviceTelemetry { name: "Phone".into(), kind: "iphone".into(), percent: 64, charging: false },
                BatteryDeviceTelemetry { name: "Watch".into(), kind: "watch".into(), percent: 51, charging: false },
            ],
            audio_volume_percent: 58, audio_muted: false,
            media_title: "Midnight City (Synthwave)".into(), media_artist: "M83".into(), media_album: "Hurry Up, We're Dreaming".into(),
            media_playing: true, media_has_artwork: false, media_progress_01: 0.44, media_active: false,
            media_app_name: String::new(), media_position_secs: 0, media_duration_secs: 0,
            media_can_prev: true, media_can_next: true, media_can_toggle: true, media_bg_top: None, media_bg_bottom: None,
            clipboard_preview: "https://developer.apple.com/design/human-interface-guidelines/widgets".into(),
            clipboard_mime: "text/plain".into(), clipboard_char_count: 68, clipboard_seq: 1,
            desktop_focused: true, location_name: "上海".into(), locale: "zh-CN".into(), dark_mode: true, reduce_transparency: false,
        }
    }
}

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct TimeNow(Arc<HostTelemetrySnapshot>);

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct SysMetrics(Arc<HostTelemetrySnapshot>);

#[derive(Clone, rune_script::Any)]
#[rune(module = rune_script)]
struct BatteryItem(Arc<HostTelemetrySnapshot>, usize);

#[inline]
fn r1(v: f32) -> f64 { ((v as f64) * 10.0).round() / 10.0 }

fn with_telemetry<T>(f: impl FnOnce(&mut HostExecContext) -> Result<T, VmError>, fallback: impl FnOnce() -> T) -> VmResult<T> {
    to_vm_result(with_exec_ctx(f).unwrap_or_else(|| Ok(fallback())))
}

/// Installs `::host::time` (`now()`) and `::host::sys` (`metrics()`, `batteries()`).
pub fn install_telemetry_modules(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut time_mod = Module::with_crate_item("host", ["time"])?;
    time_mod.ty::<TimeNow>()?;
    time_mod.field_function(&Protocol::GET, "year", |this: &TimeNow| this.0.year as i64)?;
    time_mod.field_function(&Protocol::GET, "month", |this: &TimeNow| this.0.month as i64)?;
    time_mod.field_function(&Protocol::GET, "day", |this: &TimeNow| this.0.day as i64)?;
    time_mod.field_function(&Protocol::GET, "weekday", |this: &TimeNow| this.0.weekday_sun0 as i64)?;
    time_mod.field_function(&Protocol::GET, "hour", |this: &TimeNow| this.0.hour as i64)?;
    time_mod.field_function(&Protocol::GET, "minute", |this: &TimeNow| this.0.minute as i64)?;
    time_mod.field_function(&Protocol::GET, "second", |this: &TimeNow| this.0.second as i64)?;
    time_mod.field_function(&Protocol::GET, "date_label", |this: &TimeNow| rune_str(&this.0.date_label))?;
    time_mod.field_function(&Protocol::GET, "weekday_label", |this: &TimeNow| rune_str(&this.0.weekday_label))?;
    time_mod.field_function(&Protocol::GET, "time_label", |this: &TimeNow| rune_str(&this.0.time_label))?;
    time_mod.field_function(&Protocol::GET, "unix_secs", |this: &TimeNow| this.0.unix_secs)?;
    time_mod.field_function(&Protocol::GET, "locale", |this: &TimeNow| rune_str(&this.0.locale))?;
    time_mod.function("now", || -> VmResult<TimeNow> {
        with_telemetry(|h| {
            h.mark_read(read_bits::TIME);
            h.require_permission("time").map_err(VmError::panic)?;
            Ok(TimeNow(Arc::clone(&h.telemetry)))
        }, || TimeNow(Arc::new(HostTelemetrySnapshot::default())))
    }).build()?;
    ctx.install(time_mod)?;

    let mut sys_mod = Module::with_crate_item("host", ["sys"])?;
    sys_mod.ty::<SysMetrics>()?;
    sys_mod.field_function(&Protocol::GET, "cpu", |this: &SysMetrics| this.0.cpu_percent as i64)?;
    sys_mod.field_function(&Protocol::GET, "ram", |this: &SysMetrics| this.0.ram_percent as i64)?;
    sys_mod.field_function(&Protocol::GET, "ram_used_gb", |this: &SysMetrics| r1(this.0.ram_used_gb))?;
    sys_mod.field_function(&Protocol::GET, "ram_total_gb", |this: &SysMetrics| r1(this.0.ram_total_gb))?;
    sys_mod.field_function(&Protocol::GET, "disk_c", |this: &SysMetrics| this.0.disk_c_percent as i64)?;
    sys_mod.field_function(&Protocol::GET, "disk_c_used_gb", |this: &SysMetrics| r1(this.0.disk_c_used_gb))?;
    sys_mod.field_function(&Protocol::GET, "disk_c_total_gb", |this: &SysMetrics| r1(this.0.disk_c_total_gb))?;
    sys_mod.field_function(&Protocol::GET, "cpu_history", |this: &SysMetrics| -> VmResult<rune_script::runtime::Vec> {
        let t = &this.0;
        let hist_cap = if t.cpu_history.is_empty() { 8 } else { t.cpu_history.len() };
        to_vm_result((|| -> Result<rune_script::runtime::Vec, VmError> {
            let mut hist = rune_script::runtime::Vec::with_capacity(hist_cap).map_err(|_| VmError::panic("alloc limit exceeded"))?;
            if t.cpu_history.is_empty() {
                for _ in 0..8 { vec_push_val(&mut hist, t.cpu_percent as i64)?; }
            } else {
                for &s in &t.cpu_history { vec_push_val(&mut hist, s as i64)?; }
            }
            Ok(hist)
        })())
    })?;
    sys_mod.field_function(&Protocol::GET, "net_down_kbps", |this: &SysMetrics| this.0.net_down_kbps as i64)?;
    sys_mod.field_function(&Protocol::GET, "net_up_kbps", |this: &SysMetrics| this.0.net_up_kbps as i64)?;
    sys_mod.field_function(&Protocol::GET, "location", |this: &SysMetrics| rune_str(&this.0.location_name))?;

    sys_mod.ty::<BatteryItem>()?;
    sys_mod.field_function(&Protocol::GET, "name", |this: &BatteryItem| {
        this.0.batteries.get(this.1).map_or_else(|| rune_str(""), |b| rune_str(&b.name))
    })?;
    sys_mod.field_function(&Protocol::GET, "kind", |this: &BatteryItem| {
        this.0.batteries.get(this.1).map_or_else(|| rune_str(""), |b| rune_str(&b.kind))
    })?;
    sys_mod.field_function(&Protocol::GET, "percent", |this: &BatteryItem| {
        this.0.batteries.get(this.1).map_or(0, |b| b.percent as i64)
    })?;
    sys_mod.field_function(&Protocol::GET, "charging", |this: &BatteryItem| {
        this.0.batteries.get(this.1).is_some_and(|b| b.charging)
    })?;

    sys_mod.function("metrics", || -> VmResult<SysMetrics> {
        with_telemetry(|h| {
            h.mark_read(read_bits::SYS_METRICS);
            h.require_permission("sys.metrics").map_err(VmError::panic)?;
            Ok(SysMetrics(Arc::clone(&h.telemetry)))
        }, || SysMetrics(Arc::new(HostTelemetrySnapshot::default())))
    }).build()?;

    sys_mod.function("batteries", || -> VmResult<rune_script::runtime::Vec> {
        to_vm_result(with_exec_ctx(|h| -> Result<rune_script::runtime::Vec, VmError> {
            h.mark_read(read_bits::BATTERIES);
            h.require_permission("sys.metrics").map_err(VmError::panic)?;
            let mut out = rune_script::runtime::Vec::with_capacity(h.telemetry.batteries.len())
                .map_err(|_| VmError::panic("alloc limit exceeded"))?;
            for idx in 0..h.telemetry.batteries.len() {
                vec_push_val(&mut out, BatteryItem(Arc::clone(&h.telemetry), idx))?;
            }
            Ok(out)
        }).unwrap_or_else(|| Ok(rune_script::runtime::Vec::new())))
    }).build()?;
    ctx.install(sys_mod)
}
