//! Bridges `ShellRuntime` OS telemetry & allowlisted actions with `shell-widgets` sandbox.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use shell_widgets::{
    BatteryDeviceTelemetry, HostAction, HostTelemetrySnapshot, WidgetLocale, format_date_label,
    format_weekday_label, is_allowed_deep_link, localize_city_name, sanitize_clipboard_summary,
};
use shell_win32::{
    FastTelemetrySample, MediaStatus, SystemStatus, clipboard_sequence_number,
    local_timezone_city_label, open_path_safely, sample_fast_cpu_memory_battery,
    try_read_clipboard_text_preview,
};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::os_services::ethernet::{
    RawEthernetAdapterCandidate, is_excluded_virtual_or_tunnel_adapter,
};
use crate::os_services::{BluetoothDeviceEntry, MediaPlaybackSnapshot, friendly_media_app_name};
use crate::state::ShellRuntime;

const MAX_CPU_HISTORY_LEN: usize = 16;

struct NetThroughputMeter {
    last_at: Instant,
    last_rx_bytes: u64,
    last_tx_bytes: u64,
    cached_kbps: (u32, u32),
}

static NET_THROUGHPUT_METER: OnceLock<Mutex<Option<NetThroughputMeter>>> = OnceLock::new();
static LAST_SANITIZED_CLIP_CACHE: OnceLock<Mutex<(u32, String)>> = OnceLock::new();

#[inline]
fn last_sanitized_clip_cache() -> &'static Mutex<(u32, String)> {
    LAST_SANITIZED_CLIP_CACHE.get_or_init(|| Mutex::new((0, String::new())))
}

fn decode_utf16_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Samples live physical network download/upload throughput `(down_kbps, up_kbps)` via
/// `GetIfTable2`, strictly excluding loopback, tunnel, and virtual/Clash TUN interfaces so
/// proxy traffic is never double-counted.
pub fn sample_physical_network_kbps() -> (u32, u32) {
    let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: `GetIfTable2` allocates a `MIB_IF_TABLE2` freed via `FreeMibTable` below.
    let status = unsafe { GetIfTable2(&mut table_ptr) };
    if status.is_err() || table_ptr.is_null() {
        return (0, 0);
    }
    let (mut total_rx, mut total_tx) = (0u64, 0u64);
    // SAFETY: `table_ptr` is non-null and valid until `FreeMibTable`.
    unsafe {
        let count = (*table_ptr).NumEntries as usize;
        let rows: &[MIB_IF_ROW2] = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), count);
        for row in rows {
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let is_hardware = (flags & 0x01) != 0;
            let is_filter = (flags & 0x02) != 0;
            if !is_hardware || is_filter {
                continue;
            }
            let candidate = RawEthernetAdapterCandidate {
                interface_index: row.InterfaceIndex,
                luid: row.InterfaceLuid.Value,
                if_type: row.Type,
                friendly_name: decode_utf16_nul(&row.Alias),
                description: decode_utf16_nul(&row.Description),
                oper_up: true,
                admin_enabled: true,
                link_speed_bps: row.ReceiveLinkSpeed,
                ipv4_addresses: Vec::new(),
                default_gateway: None,
                dns_servers: Vec::new(),
                dhcp_enabled: false,
            };
            if is_excluded_virtual_or_tunnel_adapter(&candidate) {
                continue;
            }
            total_rx = total_rx.wrapping_add(row.InOctets);
            total_tx = total_tx.wrapping_add(row.OutOctets);
        }
        FreeMibTable(table_ptr as *const _);
    }

    let now = Instant::now();
    let slot = NET_THROUGHPUT_METER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = guard.as_mut() {
        let elapsed_ms = now.duration_since(prev.last_at).as_millis() as u64;
        if elapsed_ms < 250 {
            return prev.cached_kbps;
        }
        let kbps = if total_rx >= prev.last_rx_bytes && total_tx >= prev.last_tx_bytes {
            let down = ((total_rx - prev.last_rx_bytes).saturating_mul(1000)
                / elapsed_ms.max(1)
                / 1024)
                .min(u64::from(u32::MAX)) as u32;
            let up = ((total_tx - prev.last_tx_bytes).saturating_mul(1000)
                / elapsed_ms.max(1)
                / 1024)
                .min(u64::from(u32::MAX)) as u32;
            (down, up)
        } else {
            (0, 0)
        };
        prev.last_at = now;
        prev.last_rx_bytes = total_rx;
        prev.last_tx_bytes = total_tx;
        prev.cached_kbps = kbps;
        kbps
    } else {
        *guard = Some(NetThroughputMeter {
            last_at: now,
            last_rx_bytes: total_rx,
            last_tx_bytes: total_tx,
            cached_kbps: (0, 0),
        });
        (0, 0)
    }
}

fn is_earbuds_name_hint(name: &str, lower: &str) -> bool {
    lower.contains("airpods")
        || lower.contains("earbud")
        || lower.contains("buds")
        || lower.contains("headphone")
        || lower.contains("headset")
        || lower.contains("freebuds")
        || lower.contains("earphone")
        || lower.contains("wh-")
        || lower.contains("wf-")
        || name.contains("耳机")
        || name.contains("耳機")
        || name.contains("耳麦")
}

/// Classifies a Bluetooth peripheral using Windows `System.Devices.Aep.Category` first, then
/// display-name heuristics (`mouse`, `keyboard`, `trackpad`, `airpods`, `speaker`, `watch`,
/// `iphone`, `gamepad`, or `peripheral`).
pub fn classify_bt_peripheral_kind_with_category(
    name: &str,
    aep_category: Option<&str>,
) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if let Some(cat) = aep_category {
        let cat_lower = cat.trim().to_ascii_lowercase();
        if !cat_lower.is_empty() && cat_lower != "unknown" {
            if cat_lower.contains("touchpad") || cat_lower.contains("trackpad") {
                return "trackpad";
            } else if cat_lower.contains("mouse") {
                return "mouse";
            } else if cat_lower.contains("keyboard") {
                return "keyboard";
            } else if cat_lower.contains("headphone")
                || cat_lower.contains("headset")
                || cat_lower.contains("earbud")
                || cat_lower.contains("earphone")
            {
                return "airpods";
            } else if cat_lower.contains("speaker") {
                return "speaker";
            } else if cat_lower.contains("audio") {
                return if is_earbuds_name_hint(name, &lower) {
                    "airpods"
                } else {
                    "speaker"
                };
            } else if cat_lower.contains("phone") {
                return "iphone";
            } else if cat_lower.contains("watch") || cat_lower.contains("wearable") {
                return "watch";
            } else if cat_lower.contains("gaming") || cat_lower.contains("controller") {
                return "gamepad";
            }
        }
    }

    if lower.contains("watch")
        || lower.contains("band")
        || name.contains("手表")
        || name.contains("手环")
        || name.contains("手錶")
        || name.contains("手環")
    {
        "watch"
    } else if lower.contains("iphone")
        || lower.contains("phone")
        || lower.contains("pixel")
        || lower.contains("galaxy")
        || name.contains("手机")
        || name.contains("手機")
    {
        "iphone"
    } else if lower.contains("trackpad")
        || lower.contains("touchpad")
        || name.contains("触控板")
        || name.contains("觸控板")
    {
        "trackpad"
    } else if lower.contains("keyboard")
        || lower.contains("keychron")
        || lower.contains("hhkb")
        || lower.contains("nuphy")
        || lower.contains("filco")
        || lower.contains("leopold")
        || lower.contains("mx keys")
        || lower.contains("mx mechanical")
        || lower.contains("kbd")
        || name.contains("键盘")
        || name.contains("鍵盤")
    {
        "keyboard"
    } else if lower.contains("mouse")
        || lower.contains("mx master")
        || lower.contains("mx anywhere")
        || lower.contains("mx vertical")
        || lower.contains("mx ergo")
        || lower.contains("mx ")
        || lower.contains("deathadder")
        || lower.contains("viper")
        || lower.contains("basilisk")
        || lower.contains("superlight")
        || lower.contains("g pro")
        || lower.contains("g304")
        || lower.contains("g502")
        || name.contains("鼠标")
        || name.contains("滑鼠")
    {
        "mouse"
    } else if lower.contains("controller")
        || lower.contains("gamepad")
        || lower.contains("xbox")
        || lower.contains("dualsense")
        || lower.contains("dualshock")
        || lower.contains("joy-con")
        || name.contains("手柄")
        || name.contains("手把")
    {
        "gamepad"
    } else if is_earbuds_name_hint(name, &lower) {
        "airpods"
    } else if lower.contains("speaker")
        || lower.contains("homepod")
        || lower.contains("soundbar")
        || lower.contains("soundlink")
        || name.contains("音箱")
        || name.contains("音响")
        || name.contains("喇叭")
    {
        "speaker"
    } else {
        "peripheral"
    }
}

/// Classifies a Bluetooth peripheral display name into a widget icon category.
#[cfg_attr(not(test), allow(dead_code))]
pub fn classify_bt_peripheral_kind(name: &str) -> &'static str {
    classify_bt_peripheral_kind_with_category(name, None)
}

/// Lock-free pre-sampled OS telemetry & clipboard payload gathered outside widget controller Mutexes.
pub struct OsTelemetrySample {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub weekday_sun0: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub fast: FastTelemetrySample,
    pub net_down_kbps: u32,
    pub net_up_kbps: u32,
    pub bt_connected: Vec<BluetoothDeviceEntry>,
    pub sys: SystemStatus,
    pub media_rt: MediaPlaybackSnapshot,
    pub media_fallback: MediaStatus,
    pub locale: shell_ui::UiLocale,
    pub desktop_focused: bool,
    pub unix_secs: i64,
    pub hw_clip_seq: u32,
    pub sanitized_clip: String,
    pub dark: bool,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
}

/// Samples Win32 clock, CPU/RAM/battery, media, appearance flags, and clipboard OUTSIDE any
/// `DesktopWidgetsController` lock (`OpenClipboard` is skipped completely when sequence is unchanged).
pub fn sample_os_telemetry_background(
    runtime: &ShellRuntime,
    cached_hw_clip: Option<(u32, &str)>,
) -> OsTelemetrySample {
    // SAFETY: `GetLocalTime` writes into stack-allocated `SYSTEMTIME`.
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    let fast = sample_fast_cpu_memory_battery();
    let (net_down_kbps, net_up_kbps) = sample_physical_network_kbps();
    let bt_connected: Vec<BluetoothDeviceEntry> = runtime
        .last_bluetooth_devices
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .paired
        .iter()
        .filter(|d| d.connected && d.battery_percent.is_some() && !d.name.trim().is_empty())
        .take(3)
        .cloned()
        .collect();
    let sys = runtime
        .last_system_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let media_rt = runtime
        .last_media_playback
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let media_fallback = runtime
        .last_media_status
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let hw_clip_seq = clipboard_sequence_number();
    let sanitized_clip = match cached_hw_clip {
        Some((prev_seq, prev_text)) if hw_clip_seq != 0 && prev_seq == hw_clip_seq => {
            prev_text.to_string()
        }
        _ => {
            let cached_process = (hw_clip_seq != 0)
                .then(|| {
                    let cache = last_sanitized_clip_cache()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    (cache.0 == hw_clip_seq).then(|| cache.1.clone())
                })
                .flatten();
            if let Some(hit) = cached_process {
                hit
            } else if let Some(raw) = try_read_clipboard_text_preview(300) {
                let sanitized = sanitize_clipboard_summary(&raw);
                if hw_clip_seq != 0 {
                    let mut cache = last_sanitized_clip_cache()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    *cache = (hw_clip_seq, sanitized.clone());
                }
                sanitized
            } else {
                String::new()
            }
        }
    };
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    OsTelemetrySample {
        year: st.wYear,
        month: st.wMonth.clamp(1, 12) as u8,
        day: st.wDay.clamp(1, 31) as u8,
        weekday_sun0: (st.wDayOfWeek % 7) as u8,
        hour: (st.wHour % 24) as u8,
        minute: (st.wMinute % 60) as u8,
        second: (st.wSecond % 60) as u8,
        fast,
        net_down_kbps,
        net_up_kbps,
        bt_connected,
        sys,
        media_rt,
        media_fallback,
        locale: runtime.locale(),
        desktop_focused: runtime.active_foreground_hwnd.load(Ordering::Acquire) == 0,
        unix_secs,
        hw_clip_seq,
        sanitized_clip,
        dark: runtime.effective_dark_theme(),
        reduce_transparency: runtime.effective_reduce_transparency(),
        reduce_motion: runtime.effective_reduce_motion(),
    }
}

fn build_battery_telemetry(
    fast: &FastTelemetrySample,
    sys: &SystemStatus,
    bt_connected: &[BluetoothDeviceEntry],
    wloc: WidgetLocale,
) -> Vec<BatteryDeviceTelemetry> {
    let has_battery = fast.has_battery || sys.has_battery;
    let bat_pct = fast.battery_percent.or(sys.battery_percent).unwrap_or(85);
    let bat_charging = if fast.has_battery {
        fast.is_charging
    } else {
        sys.is_charging
    };
    let mut batteries = Vec::with_capacity(1 + bt_connected.len());
    if has_battery {
        batteries.push(BatteryDeviceTelemetry {
            name: match wloc {
                WidgetLocale::ZhCn => "本机电池",
                WidgetLocale::ZhTw | WidgetLocale::ZhHk => "本機電池",
                WidgetLocale::EnUs => "Battery",
            }
            .to_string(),
            kind: "laptop".to_string(),
            percent: bat_pct,
            charging: bat_charging,
        });
    } else {
        batteries.push(BatteryDeviceTelemetry {
            name: match wloc {
                WidgetLocale::ZhCn => "工作站电源",
                WidgetLocale::ZhTw | WidgetLocale::ZhHk => "工作站電源",
                WidgetLocale::EnUs => "AC Power",
            }
            .to_string(),
            kind: "laptop".to_string(),
            percent: 100,
            charging: true,
        });
    }
    for bt in bt_connected {
        let Some(pct) = bt.battery_percent else {
            continue;
        };
        batteries.push(BatteryDeviceTelemetry {
            name: bt.name.clone(),
            kind: classify_bt_peripheral_kind_with_category(&bt.name, bt.category.as_deref())
                .to_string(),
            percent: pct.min(100),
            charging: false,
        });
    }
    batteries
}

fn compute_cpu_ram_and_update_history(
    fast: &FastTelemetrySample,
    sys: &SystemStatus,
    cpu_history: &mut Vec<u8>,
) -> (u8, u8, f32, f32) {
    let cpu_percent = fast
        .cpu_usage_percent
        .or(sys.cpu_usage_percent)
        .unwrap_or(8.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    let (ram_load, ram_used_mb, ram_total_mb) = if fast.memory_total_mb > 0 {
        (fast.memory_load_percent, fast.memory_used_mb, fast.memory_total_mb)
    } else {
        (sys.memory_load_percent, sys.memory_used_mb, sys.memory_total_mb)
    };
    if cpu_history.is_empty() {
        let base = cpu_percent.clamp(2, 95);
        for delta in [-3i16, 2, -1, 4, 1, -2, 0] {
            cpu_history.push((i16::from(base) + delta).clamp(1, 100) as u8);
        }
    }
    cpu_history.push(cpu_percent);
    if cpu_history.len() > MAX_CPU_HISTORY_LEN {
        let overflow = cpu_history.len() - MAX_CPU_HISTORY_LEN;
        cpu_history.drain(0..overflow);
    }
    (
        cpu_percent,
        ram_load.min(100) as u8,
        (ram_used_mb as f32) / 1024.0,
        (ram_total_mb as f32) / 1024.0,
    )
}

/// Assembles an immutable [`HostTelemetrySnapshot`] purely in-memory from `sample`.
pub fn assemble_telemetry_snapshot(
    sample: OsTelemetrySample,
    clipboard_seq: &mut u64,
    last_clip: &mut String,
    cpu_history: &mut Vec<u8>,
) -> HostTelemetrySnapshot {
    let wloc = WidgetLocale::from_tag(sample.locale.code());
    let weekday_label = format_weekday_label(wloc, sample.weekday_sun0);
    let date_label = format_date_label(wloc, sample.month, sample.day);

    if sample.sanitized_clip != *last_clip {
        *last_clip = sample.sanitized_clip.clone();
        *clipboard_seq = clipboard_seq.wrapping_add(1);
    }

    let fast = sample.fast;
    let sys = sample.sys;
    let media_rt = sample.media_rt;
    let media_fallback = sample.media_fallback;

    let batteries = build_battery_telemetry(&fast, &sys, &sample.bt_connected, wloc);
    let (cpu_percent, ram_percent, ram_used_gb, ram_total_gb) =
        compute_cpu_ram_and_update_history(&fast, &sys, cpu_history);

    let media_playing = if media_rt.active {
        media_rt.is_playing
    } else {
        media_fallback.is_playing
    };
    let media_has_artwork = media_rt.active && media_rt.thumbnail_rgba.is_some();
    let media_active = media_rt.active || media_fallback.has_session;
    let media_app_name = if media_rt.active {
        friendly_media_app_name(&media_rt.app_id, sample.locale)
    } else {
        String::new()
    };
    let (media_can_prev, media_can_next, media_can_toggle) = if media_rt.active {
        (media_rt.can_prev, media_rt.can_next, media_rt.can_toggle)
    } else {
        (media_fallback.can_prev, media_fallback.can_next, media_fallback.has_session)
    };
    let (media_progress_01, media_position_secs, media_duration_secs) =
        compute_live_media_timeline(&media_rt, media_playing);
    let (media_bg_top, media_bg_bottom) = if media_has_artwork {
        (media_rt.cover_bg_top, media_rt.cover_bg_bottom)
    } else {
        (None, None)
    };

    HostTelemetrySnapshot {
        year: sample.year,
        month: sample.month,
        day: sample.day,
        weekday_sun0: sample.weekday_sun0,
        hour: sample.hour,
        minute: sample.minute,
        second: sample.second,
        date_label,
        weekday_label: weekday_label.to_string(),
        time_label: format!("{:02}:{:02}", sample.hour, sample.minute),
        locale: sample.locale.code().to_string(),
        unix_secs: sample.unix_secs,
        cpu_percent,
        ram_percent,
        ram_used_gb,
        ram_total_gb,
        disk_c_percent: fast.disk_c_percent,
        disk_c_used_gb: fast.disk_c_used_gb,
        disk_c_total_gb: fast.disk_c_total_gb,
        cpu_history: cpu_history.clone(),
        net_down_kbps: sample.net_down_kbps,
        net_up_kbps: sample.net_up_kbps,
        batteries,
        audio_volume_percent: sys.volume_percent.unwrap_or(50),
        audio_muted: sys.is_muted,
        media_title: if !media_rt.title.is_empty() {
            media_rt.title
        } else {
            media_fallback.title
        },
        media_artist: if !media_rt.artist.is_empty() {
            media_rt.artist
        } else {
            media_fallback.artist
        },
        media_album: media_rt.album,
        media_playing,
        media_has_artwork,
        media_progress_01,
        media_active,
        media_app_name,
        media_position_secs,
        media_duration_secs,
        media_can_prev,
        media_can_next,
        media_can_toggle,
        media_bg_top,
        media_bg_bottom,
        clipboard_char_count: sample.sanitized_clip.chars().count(),
        clipboard_preview: sample.sanitized_clip,
        clipboard_mime: if last_clip.is_empty() {
            "empty".to_string()
        } else {
            "text/plain".to_string()
        },
        clipboard_seq: *clipboard_seq,
        desktop_focused: sample.desktop_focused,
        location_name: localize_city_name(local_timezone_city_label(), wloc),
        dark_mode: sample.dark,
        reduce_transparency: sample.reduce_transparency,
    }
}

fn compute_live_media_timeline(
    media: &MediaPlaybackSnapshot,
    playing: bool,
) -> (f64, u32, u32) {
    let dur_ms = media.timeline_duration_ms;
    if dur_ms == 0 {
        return (0.0, 0, 0);
    }
    let pos_ms = if playing && media.timeline_updated_unix_ms > 0 {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64);
        let elapsed_ms = (now_ms - media.timeline_updated_unix_ms).max(0) as u64;
        media.timeline_position_ms.saturating_add(elapsed_ms).min(dur_ms)
    } else {
        media.timeline_position_ms.min(dur_ms)
    };
    let ratio = (pos_ms as f64 / dur_ms as f64).clamp(0.0, 1.0);
    (ratio, (pos_ms / 1000) as u32, (dur_ms / 1000) as u32)
}

/// Returns `true` when any queued widget action optimistically mutates local audio or media state.
pub(crate) fn actions_mutate_host_telemetry(actions: &[HostAction]) -> bool {
    actions.iter().any(|a| {
        matches!(
            a,
            HostAction::MediaPlayPause
                | HostAction::MediaNext
                | HostAction::MediaPrev
                | HostAction::ToggleMute
                | HostAction::SetVolumePercent(_)
        )
    })
}

/// Builds a fresh immutable [`HostTelemetrySnapshot`] from `runtime`, local system clock,
/// real kernel32 CPU/RAM/battery samples, and sanitized read-only clipboard preview (`<= 256` chars).
pub fn build_telemetry_snapshot(
    runtime: &ShellRuntime,
    clipboard_seq: &mut u64,
    last_clip: &mut String,
    cpu_history: &mut Vec<u8>,
) -> HostTelemetrySnapshot {
    let sample = sample_os_telemetry_background(runtime, None);
    assemble_telemetry_snapshot(sample, clipboard_seq, last_clip, cpu_history)
}

/// Dispatches an allowlisted non-admin [`HostAction`] produced by a sandboxed widget callback.
pub fn dispatch_host_action(action: HostAction, runtime: &Arc<ShellRuntime>) {
    match action {
        HostAction::SetVolumePercent(pct) => {
            let scalar = f32::from(pct.min(100)) / 100.0;
            runtime.apply_user_volume_input(scalar, true);
        }
        HostAction::ToggleMute => {
            let _ = runtime.apply_user_mute_toggle();
        }
        HostAction::MediaPlayPause => runtime.media_toggle_play_pause(),
        HostAction::MediaNext => runtime.media_skip_next(),
        HostAction::MediaPrev => runtime.media_skip_previous(),
        HostAction::OpenAllowedUri(uri) => {
            if is_allowed_deep_link(&uri) {
                std::thread::spawn(move || {
                    if let Err(err) = open_path_safely(Path::new(&uri)) {
                        eprintln!("[shell-app] widget OpenAllowedUri('{uri}') failed: {err}");
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peripheral_classification_separates_mouse_keyboard_trackpad_and_speaker() {
        assert_eq!(classify_bt_peripheral_kind("MX Master 4"), "mouse");
        assert_eq!(classify_bt_peripheral_kind("Keychron K10 Max"), "keyboard");
        assert_eq!(classify_bt_peripheral_kind("MX Keys"), "keyboard");
        assert_eq!(classify_bt_peripheral_kind("Magic Trackpad"), "trackpad");
        assert_eq!(classify_bt_peripheral_kind("小爱音箱-9561"), "speaker");
        assert_eq!(classify_bt_peripheral_kind("Mystery BLE Thing"), "peripheral");
        assert_eq!(
            classify_bt_peripheral_kind_with_category("Custom Name", Some("Input.Mouse")),
            "mouse"
        );
        assert_eq!(
            classify_bt_peripheral_kind_with_category("MX Master 4", Some("Unknown")),
            "mouse"
        );
    }

    #[test]
    fn battery_telemetry_skips_bt_devices_without_battery_and_uses_real_percent() {
        let fast = FastTelemetrySample {
            has_battery: true,
            battery_percent: Some(92),
            is_charging: true,
            ..FastTelemetrySample::default()
        };
        let sys = SystemStatus {
            battery_percent: None,
            is_charging: false,
            has_battery: false,
            volume_percent: None,
            is_muted: false,
            memory_load_percent: 0,
            memory_used_mb: 0,
            memory_total_mb: 0,
            cpu_usage_percent: None,
            formatted_datetime: String::new(),
        };
        let bt = vec![
            BluetoothDeviceEntry {
                id: "1".into(),
                name: "MX Master 4".into(),
                connected: true,
                container_id: None,
                category: Some("Input.Mouse".into()),
                battery_percent: Some(100),
            },
            BluetoothDeviceEntry {
                id: "2".into(),
                name: "Keychron K10 Max".into(),
                connected: true,
                container_id: None,
                category: Some("Input.Keyboard".into()),
                battery_percent: Some(68),
            },
            BluetoothDeviceEntry {
                id: "3".into(),
                name: "小爱音箱-9561".into(),
                connected: true,
                container_id: None,
                category: Some("Unknown".into()),
                battery_percent: None,
            },
        ];
        let out = build_battery_telemetry(&fast, &sys, &bt, WidgetLocale::ZhCn);
        assert_eq!(out.len(), 3);
        assert_eq!(out[1].kind, "mouse");
        assert_eq!(out[1].percent, 100);
        assert_eq!(out[2].kind, "keyboard");
        assert_eq!(out[2].percent, 68);
    }
}
