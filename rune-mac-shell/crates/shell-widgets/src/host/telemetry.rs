use rune_script::runtime::{Object, VmError, VmResult};
use rune_script::{ContextError, Module, ToValue};
use serde::{Deserialize, Serialize};

use crate::host::context::{HostExecSlot, current_exec_ctx};

/// Connected peripheral battery item surfaced through `::host::sys::batteries()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BatteryDeviceTelemetry {
    pub name: String,
    pub kind: String,
    pub percent: u8,
    pub charging: bool,
}

/// Immutable OS & desktop state pushed from `shell-app` to the sandbox VM.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostTelemetrySnapshot {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday_sun0: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub date_label: String,
    pub weekday_label: String,
    pub time_label: String,
    #[serde(default)]
    pub unix_secs: i64,
    pub cpu_percent: u8,
    pub ram_percent: u8,
    #[serde(default)]
    pub ram_used_gb: f32,
    #[serde(default)]
    pub ram_total_gb: f32,
    #[serde(default)]
    pub disk_c_percent: u8,
    #[serde(default)]
    pub disk_c_used_gb: f32,
    #[serde(default)]
    pub disk_c_total_gb: f32,
    #[serde(default)]
    pub cpu_history: Vec<u8>,
    pub net_down_kbps: u32,
    pub net_up_kbps: u32,
    pub batteries: Vec<BatteryDeviceTelemetry>,
    pub audio_volume_percent: u8,
    pub audio_muted: bool,
    pub media_title: String,
    pub media_artist: String,
    pub media_album: String,
    pub media_playing: bool,
    #[serde(default)]
    pub media_has_artwork: bool,
    pub media_progress_01: f64,
    #[serde(default)]
    pub media_active: bool,
    #[serde(default)]
    pub media_app_name: String,
    #[serde(default)]
    pub media_position_secs: u32,
    #[serde(default)]
    pub media_duration_secs: u32,
    #[serde(default)]
    pub media_can_prev: bool,
    #[serde(default)]
    pub media_can_next: bool,
    #[serde(default)]
    pub media_can_toggle: bool,
    #[serde(default)]
    pub media_bg_top: Option<[u8; 3]>,
    #[serde(default)]
    pub media_bg_bottom: Option<[u8; 3]>,
    pub clipboard_preview: String,
    pub clipboard_mime: String,
    pub clipboard_char_count: usize,
    pub clipboard_seq: u64,
    pub desktop_focused: bool,
    pub location_name: String,
    #[serde(default = "default_locale_zh_cn")]
    pub locale: String,
    #[serde(default = "default_dark_true")]
    pub dark_mode: bool,
    #[serde(default)]
    pub reduce_transparency: bool,
}

fn default_locale_zh_cn() -> String {
    "zh-CN".to_string()
}

fn default_dark_true() -> bool {
    true
}

impl Default for HostTelemetrySnapshot {
    fn default() -> Self {
        Self {
            year: 2026,
            month: 12,
            day: 10,
            weekday_sun0: 4,
            hour: 9,
            minute: 41,
            second: 0,
            date_label: "12月10日".to_string(),
            weekday_label: "周四".to_string(),
            time_label: "09:41".to_string(),
            unix_secs: 1_796_902_060,
            cpu_percent: 18,
            ram_percent: 42,
            ram_used_gb: 13.4,
            ram_total_gb: 32.0,
            disk_c_percent: 62,
            disk_c_used_gb: 312.4,
            disk_c_total_gb: 500.0,
            cpu_history: vec![16, 20, 24, 19, 28, 34, 26, 22, 18, 21, 25, 18],
            net_down_kbps: 1280,
            net_up_kbps: 340,
            batteries: vec![
                BatteryDeviceTelemetry {
                    name: "Workstation".to_string(),
                    kind: "laptop".to_string(),
                    percent: 86,
                    charging: true,
                },
                BatteryDeviceTelemetry {
                    name: "AirPods Pro".to_string(),
                    kind: "airpods".to_string(),
                    percent: 72,
                    charging: false,
                },
                BatteryDeviceTelemetry {
                    name: "Phone".to_string(),
                    kind: "iphone".to_string(),
                    percent: 64,
                    charging: false,
                },
                BatteryDeviceTelemetry {
                    name: "Watch".to_string(),
                    kind: "watch".to_string(),
                    percent: 51,
                    charging: false,
                },
            ],
            audio_volume_percent: 58,
            audio_muted: false,
            media_title: "Midnight City (Synthwave)".to_string(),
            media_artist: "M83".to_string(),
            media_album: "Hurry Up, We're Dreaming".to_string(),
            media_playing: true,
            media_has_artwork: false,
            media_progress_01: 0.44,
            media_active: false,
            media_app_name: String::new(),
            media_position_secs: 0,
            media_duration_secs: 0,
            media_can_prev: true,
            media_can_next: true,
            media_can_toggle: true,
            media_bg_top: None,
            media_bg_bottom: None,
            clipboard_preview: "https://developer.apple.com/design/human-interface-guidelines/widgets".to_string(),
            clipboard_mime: "text/plain".to_string(),
            clipboard_char_count: 68,
            clipboard_seq: 1,
            desktop_focused: true,
            location_name: "上海".to_string(),
            locale: "zh-CN".to_string(),
            dark_mode: true,
            reduce_transparency: false,
        }
    }
}

/// Installs `::host::time` (`now()`) and `::host::sys` (`metrics()`, `batteries()`).
pub fn install_telemetry_modules(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    install_time_mod(ctx, exec_slot.clone())?;
    install_sys_mod(ctx, exec_slot)?;
    Ok(())
}

fn install_time_mod(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["time"])?;
    m.function("now", move || -> VmResult<Object> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(Object::new());
        };
        if let Err(err) = host.require_permission("time") {
            return VmResult::Err(VmError::panic(err));
        }
        let t = &host.telemetry;
        let mut obj = Object::new();
        let _ = obj.insert("year".try_into().unwrap(), (t.year as i64).to_value().unwrap());
        let _ = obj.insert("month".try_into().unwrap(), (t.month as i64).to_value().unwrap());
        let _ = obj.insert("day".try_into().unwrap(), (t.day as i64).to_value().unwrap());
        let _ = obj.insert("weekday".try_into().unwrap(), (t.weekday_sun0 as i64).to_value().unwrap());
        let _ = obj.insert("hour".try_into().unwrap(), (t.hour as i64).to_value().unwrap());
        let _ = obj.insert("minute".try_into().unwrap(), (t.minute as i64).to_value().unwrap());
        let _ = obj.insert("second".try_into().unwrap(), (t.second as i64).to_value().unwrap());
        let _ = obj.insert("date_label".try_into().unwrap(), t.date_label.as_str().to_value().unwrap());
        let _ = obj.insert("weekday_label".try_into().unwrap(), t.weekday_label.as_str().to_value().unwrap());
        let _ = obj.insert("time_label".try_into().unwrap(), t.time_label.as_str().to_value().unwrap());
        let _ = obj.insert("unix_secs".try_into().unwrap(), t.unix_secs.to_value().unwrap());
        let _ = obj.insert("locale".try_into().unwrap(), t.locale.as_str().to_value().unwrap());
        VmResult::Ok(obj)
    })
    .build()?;
    ctx.install(m)
}

fn install_sys_mod(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["sys"])?;

    let c_metrics = exec_slot.clone();
    m.function("metrics", move || -> VmResult<Object> {
        let Some(host) = current_exec_ctx(&c_metrics) else {
            return VmResult::Ok(Object::new());
        };
        if let Err(err) = host.require_permission("sys.metrics") {
            return VmResult::Err(VmError::panic(err));
        }
        let t = &host.telemetry;
        let mut obj = Object::new();
        let used_gb = ((t.ram_used_gb as f64) * 10.0).round() / 10.0;
        let total_gb = ((t.ram_total_gb as f64) * 10.0).round() / 10.0;
        let mut hist_vec = rune_script::runtime::Vec::new();
        if t.cpu_history.is_empty() {
            for _ in 0..8 {
                let _ = hist_vec.push((t.cpu_percent as i64).to_value().unwrap());
            }
        } else {
            for &sample in &t.cpu_history {
                let _ = hist_vec.push((sample as i64).to_value().unwrap());
            }
        }
        let disk_used = ((t.disk_c_used_gb as f64) * 10.0).round() / 10.0;
        let disk_total = ((t.disk_c_total_gb as f64) * 10.0).round() / 10.0;
        let _ = obj.insert("cpu".try_into().unwrap(), (t.cpu_percent as i64).to_value().unwrap());
        let _ = obj.insert("ram".try_into().unwrap(), (t.ram_percent as i64).to_value().unwrap());
        let _ = obj.insert("ram_used_gb".try_into().unwrap(), used_gb.to_value().unwrap());
        let _ = obj.insert("ram_total_gb".try_into().unwrap(), total_gb.to_value().unwrap());
        let _ = obj.insert("disk_c".try_into().unwrap(), (t.disk_c_percent as i64).to_value().unwrap());
        let _ = obj.insert("disk_c_used_gb".try_into().unwrap(), disk_used.to_value().unwrap());
        let _ = obj.insert("disk_c_total_gb".try_into().unwrap(), disk_total.to_value().unwrap());
        let _ = obj.insert("cpu_history".try_into().unwrap(), hist_vec.to_value().unwrap());
        let _ = obj.insert("net_down_kbps".try_into().unwrap(), (t.net_down_kbps as i64).to_value().unwrap());
        let _ = obj.insert("net_up_kbps".try_into().unwrap(), (t.net_up_kbps as i64).to_value().unwrap());
        let _ = obj.insert("location".try_into().unwrap(), t.location_name.as_str().to_value().unwrap());
        VmResult::Ok(obj)
    })
    .build()?;

    m.function("batteries", move || -> VmResult<rune_script::runtime::Vec> {
        let Some(host) = current_exec_ctx(&exec_slot) else {
            return VmResult::Ok(rune_script::runtime::Vec::new());
        };
        if let Err(err) = host.require_permission("sys.metrics") {
            return VmResult::Err(VmError::panic(err));
        }
        let mut out = rune_script::runtime::Vec::new();
        for b in &host.telemetry.batteries {
            let mut obj = Object::new();
            let _ = obj.insert("name".try_into().unwrap(), b.name.as_str().to_value().unwrap());
            let _ = obj.insert("kind".try_into().unwrap(), b.kind.as_str().to_value().unwrap());
            let _ = obj.insert("percent".try_into().unwrap(), (b.percent as i64).to_value().unwrap());
            let _ = obj.insert("charging".try_into().unwrap(), b.charging.to_value().unwrap());
            let _ = out.push(obj.to_value().unwrap());
        }
        VmResult::Ok(out)
    })
    .build()?;

    ctx.install(m)
}
