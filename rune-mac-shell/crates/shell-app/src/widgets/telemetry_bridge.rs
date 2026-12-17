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
use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::os_services::ethernet::{RawEthernetAdapterCandidate, is_excluded_virtual_or_tunnel_adapter};
use crate::os_services::{BluetoothDeviceEntry, MediaPlaybackSnapshot, friendly_media_app_name};
use crate::state::ShellRuntime;

const MAX_CPU_HISTORY_LEN: usize = 16;

struct NetThroughputMeter { last_at: Instant, last_rx_bytes: u64, last_tx_bytes: u64, cached_kbps: (u32, u32) }
static NET_THROUGHPUT_METER: OnceLock<Mutex<Option<NetThroughputMeter>>> = OnceLock::new();
static LAST_SANITIZED_CLIP_CACHE: OnceLock<Mutex<(u32, String)>> = OnceLock::new();

#[inline] fn last_sanitized_clip_cache() -> &'static Mutex<(u32, String)> { LAST_SANITIZED_CLIP_CACHE.get_or_init(|| Mutex::new((0, String::new()))) }
fn decode_utf16_nul(buf: &[u16]) -> String { String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]) }

/// Samples physical NIC throughput `(down_kbps, up_kbps)` excluding virtual/tunnel adapters.
pub fn sample_physical_network_kbps() -> (u32, u32) {
    let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table_ptr) }.is_err() || table_ptr.is_null() { return (0, 0); }
    let (mut total_rx, mut total_tx) = (0u64, 0u64);
    // SAFETY: `table_ptr` is valid until `FreeMibTable`.
    unsafe {
        for row in std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), (*table_ptr).NumEntries as usize) {
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            if row.OperStatus != IfOperStatusUp || (flags & 0x01) == 0 || (flags & 0x02) != 0 { continue; }
            let candidate = RawEthernetAdapterCandidate {
                interface_index: row.InterfaceIndex, luid: row.InterfaceLuid.Value, if_type: row.Type,
                friendly_name: decode_utf16_nul(&row.Alias), description: decode_utf16_nul(&row.Description),
                oper_up: true, admin_enabled: true, link_speed_bps: row.ReceiveLinkSpeed,
                ipv4_addresses: Vec::new(), default_gateway: None, dns_servers: Vec::new(), dhcp_enabled: false,
            };
            if !is_excluded_virtual_or_tunnel_adapter(&candidate) { total_rx = total_rx.wrapping_add(row.InOctets); total_tx = total_tx.wrapping_add(row.OutOctets); }
        }
        FreeMibTable(table_ptr as *const _);
    }
    let now = Instant::now();
    let slot = NET_THROUGHPUT_METER.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = guard.as_mut() {
        let elapsed_ms = now.duration_since(prev.last_at).as_millis() as u64;
        if elapsed_ms < 250 { return prev.cached_kbps; }
        let kbps = if total_rx >= prev.last_rx_bytes && total_tx >= prev.last_tx_bytes {
            let ms = elapsed_ms.max(1);
            (((total_rx - prev.last_rx_bytes).saturating_mul(1000) / ms / 1024).min(u64::from(u32::MAX)) as u32,
             ((total_tx - prev.last_tx_bytes).saturating_mul(1000) / ms / 1024).min(u64::from(u32::MAX)) as u32)
        } else { (0, 0) };
        prev.last_at = now; prev.last_rx_bytes = total_rx; prev.last_tx_bytes = total_tx; prev.cached_kbps = kbps;
        kbps
    } else {
        *guard = Some(NetThroughputMeter { last_at: now, last_rx_bytes: total_rx, last_tx_bytes: total_tx, cached_kbps: (0, 0) });
        (0, 0)
    }
}

fn contains_any(hay: &str, needles: &[&str]) -> bool { needles.iter().any(|n| hay.contains(n)) }
fn has_ascii_word(hay: &str, word: &str) -> bool { hay.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| tok == word) }
fn is_earbuds_hint(name: &str, lower: &str) -> bool {
    contains_any(lower, &["airpods", "earbud", "buds", "headphone", "headset", "freebuds", "earphone", "neckband", "wh-", "wf-"]) || contains_any(name, &["耳机", "耳機", "耳麦", "颈挂"])
}
fn is_speaker_hint(name: &str, lower: &str) -> bool {
    contains_any(lower, &["speaker", "homepod", "soundbar", "soundlink", "mx sound", "soundcore"]) || has_ascii_word(lower, "sound") || contains_any(name, &["音箱", "音响", "喇叭"])
}

const BT_CAT_RULES: &[(&[&str], &str)] = &[
    (&["touchpad", "trackpad"], "trackpad"), (&["mouse"], "mouse"), (&["keyboard"], "keyboard"),
    (&["headphone", "headset", "earbud", "earphone"], "airpods"), (&["speaker"], "speaker"),
    (&["tablet"], "peripheral"), (&["phone"], "iphone"), (&["watch", "wearable"], "watch"), (&["gaming", "controller"], "gamepad"),
];
const BT_NAME_RULES: &[(&[&str], &[&str], &str)] = &[
    (&["galaxy tab", "ipad", "tablet", "matepad"], &["平板"], "peripheral"),
    (&["trackpad", "touchpad"], &["触控板", "觸控板"], "trackpad"),
    (&["keyboard", "keychron", "hhkb", "nuphy", "filco", "leopold", "mx keys", "mx mechanical", "kbd"], &["键盘", "鍵盤"], "keyboard"),
    (&["mouse", "mx master", "mx anywhere", "mx vertical", "mx ergo", "deathadder", "viper", "basilisk", "superlight", "g pro", "g304", "g502"], &["鼠标", "滑鼠"], "mouse"),
    (&["watch", "smartwatch", "mi band"], &["手表", "手环", "手錶", "手環"], "watch"),
    (&["iphone", "phone", "pixel", "galaxy"], &["手机", "手機"], "iphone"),
    (&["controller", "gamepad", "xbox", "dualsense", "dualshock", "joy-con"], &["手柄", "手把"], "gamepad"),
];

/// Classifies Bluetooth peripherals from Windows AEP category or display name heuristics.
pub fn classify_bt_peripheral_kind_with_category(name: &str, aep_category: Option<&str>) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if let Some(cat) = aep_category.map(|c| c.trim().to_ascii_lowercase()).filter(|c| !c.is_empty() && c != "unknown") {
        if let Some((_, kind)) = BT_CAT_RULES.iter().find(|(keys, _)| contains_any(&cat, keys)) { return kind; }
        if cat.contains("audio") { return if is_earbuds_hint(name, &lower) { "airpods" } else { "speaker" }; }
    }
    if is_earbuds_hint(name, &lower) { "airpods" }
    else if is_speaker_hint(name, &lower) { "speaker" }
    else if let Some((_, _, kind)) = BT_NAME_RULES.iter().find(|(en, zh, _)| contains_any(&lower, en) || contains_any(name, zh)) { kind }
    else if has_ascii_word(&lower, "band") { "watch" }
    else { "peripheral" }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn classify_bt_peripheral_kind(name: &str) -> &'static str { classify_bt_peripheral_kind_with_category(name, None) }

pub struct OsTelemetrySample {
    pub year: u16, pub month: u8, pub day: u8, pub weekday_sun0: u8, pub hour: u8, pub minute: u8, pub second: u8,
    pub fast: FastTelemetrySample, pub net_down_kbps: u32, pub net_up_kbps: u32, pub bt_connected: Vec<BluetoothDeviceEntry>,
    pub sys: SystemStatus, pub media_rt: MediaPlaybackSnapshot, pub media_fallback: MediaStatus,
    pub locale: shell_ui::UiLocale, pub desktop_focused: bool, pub unix_secs: i64, pub hw_clip_seq: u32,
    pub sanitized_clip: String, pub dark: bool, pub reduce_transparency: bool, pub reduce_motion: bool,
}

pub fn sample_os_telemetry_background(runtime: &ShellRuntime, cached_hw_clip: Option<(u32, &str)>) -> OsTelemetrySample {
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    let (fast, (net_down_kbps, net_up_kbps)) = (sample_fast_cpu_memory_battery(), sample_physical_network_kbps());
    let bt_connected = runtime.last_bluetooth_devices.read().unwrap_or_else(|e| e.into_inner())
        .paired.iter().filter(|d| d.connected && d.battery_percent.is_some() && !d.name.trim().is_empty()).take(3).cloned().collect();
    let sys = runtime.last_system_status.read().unwrap_or_else(|e| e.into_inner()).clone();
    let media_rt = runtime.last_media_playback.read().unwrap_or_else(|e| e.into_inner()).clone();
    let media_fallback = runtime.last_media_status.read().unwrap_or_else(|e| e.into_inner()).clone();
    let hw_clip_seq = clipboard_sequence_number();
    let sanitized_clip = match cached_hw_clip {
        Some((prev_seq, prev_text)) if hw_clip_seq != 0 && prev_seq == hw_clip_seq => prev_text.to_string(),
        _ => {
            let hit = (hw_clip_seq != 0).then(|| { let c = last_sanitized_clip_cache().lock().unwrap_or_else(|e| e.into_inner()); (c.0 == hw_clip_seq).then(|| c.1.clone()) }).flatten();
            if let Some(h) = hit { h }
            else if let Some(raw) = try_read_clipboard_text_preview(300) {
                let s = sanitize_clipboard_summary(&raw);
                if hw_clip_seq != 0 { *last_sanitized_clip_cache().lock().unwrap_or_else(|e| e.into_inner()) = (hw_clip_seq, s.clone()); }
                s
            } else { String::new() }
        }
    };
    OsTelemetrySample {
        year: st.wYear, month: st.wMonth.clamp(1, 12) as u8, day: st.wDay.clamp(1, 31) as u8,
        weekday_sun0: (st.wDayOfWeek % 7) as u8, hour: (st.wHour % 24) as u8, minute: (st.wMinute % 60) as u8, second: (st.wSecond % 60) as u8,
        fast, net_down_kbps, net_up_kbps, bt_connected, sys, media_rt, media_fallback, locale: runtime.locale(),
        desktop_focused: runtime.active_foreground_hwnd.load(Ordering::Acquire) == 0,
        unix_secs: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
        hw_clip_seq, sanitized_clip, dark: runtime.effective_dark_theme(),
        reduce_transparency: runtime.effective_reduce_transparency(), reduce_motion: runtime.effective_reduce_motion(),
    }
}

fn build_battery_telemetry(fast: &FastTelemetrySample, sys: &SystemStatus, bt_connected: &[BluetoothDeviceEntry], wloc: WidgetLocale) -> Vec<BatteryDeviceTelemetry> {
    let has_battery = fast.has_battery || sys.has_battery;
    let mut batteries = Vec::with_capacity(1 + bt_connected.len());
    batteries.push(if has_battery {
        BatteryDeviceTelemetry {
            name: match wloc { WidgetLocale::ZhCn => "本机电池", WidgetLocale::ZhTw | WidgetLocale::ZhHk => "本機電池", WidgetLocale::EnUs => "Battery" }.into(),
            kind: "laptop".into(), percent: fast.battery_percent.or(sys.battery_percent).unwrap_or(85),
            charging: if fast.has_battery { fast.is_charging } else { sys.is_charging },
        }
    } else {
        BatteryDeviceTelemetry {
            name: match wloc { WidgetLocale::ZhCn => "工作站电源", WidgetLocale::ZhTw | WidgetLocale::ZhHk => "工作站電源", WidgetLocale::EnUs => "AC Power" }.into(),
            kind: "laptop".into(), percent: 100, charging: true,
        }
    });
    for bt in bt_connected {
        if let Some(pct) = bt.battery_percent {
            batteries.push(BatteryDeviceTelemetry { name: bt.name.clone(), kind: classify_bt_peripheral_kind_with_category(&bt.name, bt.category.as_deref()).into(), percent: pct.min(100), charging: false });
        }
    }
    batteries
}

fn compute_cpu_ram_and_update_history(fast: &FastTelemetrySample, sys: &SystemStatus, cpu_history: &mut Vec<u8>) -> (u8, u8, f32, f32) {
    let cpu = fast.cpu_usage_percent.or(sys.cpu_usage_percent).unwrap_or(8.0).round().clamp(0.0, 100.0) as u8;
    let (ram_load, used, tot) = if fast.memory_total_mb > 0 { (fast.memory_load_percent, fast.memory_used_mb, fast.memory_total_mb) } else { (sys.memory_load_percent, sys.memory_used_mb, sys.memory_total_mb) };
    if cpu_history.is_empty() {
        let b = cpu.clamp(2, 95);
        for d in [-3i16, 2, -1, 4, 1, -2, 0] { cpu_history.push((i16::from(b) + d).clamp(1, 100) as u8); }
    }
    cpu_history.push(cpu);
    if cpu_history.len() > MAX_CPU_HISTORY_LEN { cpu_history.drain(0..(cpu_history.len() - MAX_CPU_HISTORY_LEN)); }
    (cpu, ram_load.min(100) as u8, used as f32 / 1024.0, tot as f32 / 1024.0)
}

pub fn assemble_telemetry_snapshot(sample: OsTelemetrySample, clipboard_seq: &mut u64, last_clip: &mut String, cpu_history: &mut Vec<u8>) -> HostTelemetrySnapshot {
    let wloc = WidgetLocale::from_tag(sample.locale.code());
    if sample.sanitized_clip != *last_clip { *last_clip = sample.sanitized_clip.clone(); *clipboard_seq = clipboard_seq.wrapping_add(1); }
    let (fast, sys, mrt, mfb) = (sample.fast, sample.sys, sample.media_rt, sample.media_fallback);
    let batteries = build_battery_telemetry(&fast, &sys, &sample.bt_connected, wloc);
    let (cpu_percent, ram_percent, ram_used_gb, ram_total_gb) = compute_cpu_ram_and_update_history(&fast, &sys, cpu_history);
    let media_playing = if mrt.active { mrt.is_playing } else { mfb.is_playing };
    let (media_has_artwork, media_active) = (mrt.active && mrt.thumbnail_rgba.is_some(), mrt.active || mfb.has_session);
    let media_app_name = if mrt.active { friendly_media_app_name(&mrt.app_id, sample.locale) } else { String::new() };
    let (media_can_prev, media_can_next, media_can_toggle) = if mrt.active { (mrt.can_prev, mrt.can_next, mrt.can_toggle) } else { (mfb.can_prev, mfb.can_next, mfb.has_session) };
    let (media_progress_01, media_position_secs, media_duration_secs) = compute_live_media_timeline(&mrt, media_playing);
    let (media_bg_top, media_bg_bottom) = if media_has_artwork { (mrt.cover_bg_top, mrt.cover_bg_bottom) } else { (None, None) };

    HostTelemetrySnapshot {
        year: sample.year, month: sample.month, day: sample.day, weekday_sun0: sample.weekday_sun0,
        hour: sample.hour, minute: sample.minute, second: sample.second,
        date_label: format_date_label(wloc, sample.month, sample.day),
        weekday_label: format_weekday_label(wloc, sample.weekday_sun0).into(),
        time_label: format!("{:02}:{:02}", sample.hour, sample.minute),
        locale: sample.locale.code().into(), unix_secs: sample.unix_secs,
        local_utc_offset_secs: shell_win32::local_utc_offset_secs(),
        cpu_percent, ram_percent, ram_used_gb, ram_total_gb,
        disk_c_percent: fast.disk_c_percent, disk_c_used_gb: fast.disk_c_used_gb, disk_c_total_gb: fast.disk_c_total_gb,
        cpu_history: cpu_history.clone(), net_down_kbps: sample.net_down_kbps, net_up_kbps: sample.net_up_kbps, batteries,
        audio_volume_percent: sys.volume_percent.unwrap_or(50), audio_muted: sys.is_muted,
        media_title: if !mrt.title.is_empty() { mrt.title } else { mfb.title },
        media_artist: if !mrt.artist.is_empty() { mrt.artist } else { mfb.artist },
        media_album: mrt.album, media_playing, media_has_artwork, media_progress_01, media_active, media_app_name,
        media_position_secs, media_duration_secs, media_can_prev, media_can_next, media_can_toggle, media_bg_top, media_bg_bottom,
        clipboard_char_count: sample.sanitized_clip.chars().count(), clipboard_preview: sample.sanitized_clip,
        clipboard_mime: if last_clip.is_empty() { "empty" } else { "text/plain" }.into(),
        clipboard_seq: *clipboard_seq, desktop_focused: sample.desktop_focused,
        location_name: localize_city_name(local_timezone_city_label(), wloc),
        dark_mode: sample.dark, reduce_transparency: sample.reduce_transparency,
    }
}

fn compute_live_media_timeline(media: &MediaPlaybackSnapshot, playing: bool) -> (f64, u32, u32) {
    let dur_ms = media.timeline_duration_ms;
    if dur_ms == 0 { return (0.0, 0, 0); }
    let pos_ms = if playing && media.timeline_updated_unix_ms > 0 {
        let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis().min(i64::MAX as u128) as i64);
        media.timeline_position_ms.saturating_add((now_ms - media.timeline_updated_unix_ms).max(0) as u64).min(dur_ms)
    } else { media.timeline_position_ms.min(dur_ms) };
    ((pos_ms as f64 / dur_ms as f64).clamp(0.0, 1.0), (pos_ms / 1000) as u32, (dur_ms / 1000) as u32)
}

pub(crate) fn actions_mutate_host_telemetry(actions: &[HostAction]) -> bool {
    actions.iter().any(|a| matches!(a, HostAction::MediaPlayPause | HostAction::MediaNext | HostAction::MediaPrev | HostAction::ToggleMute | HostAction::SetVolumePercent(_)))
}

pub fn build_telemetry_snapshot(runtime: &ShellRuntime, clipboard_seq: &mut u64, last_clip: &mut String, cpu_history: &mut Vec<u8>) -> HostTelemetrySnapshot {
    assemble_telemetry_snapshot(sample_os_telemetry_background(runtime, None), clipboard_seq, last_clip, cpu_history)
}

pub fn dispatch_host_action(action: HostAction, runtime: &Arc<ShellRuntime>) {
    match action {
        HostAction::SetVolumePercent(pct) => runtime.apply_user_volume_input(f32::from(pct.min(100)) / 100.0, true),
        HostAction::ToggleMute => { let _ = runtime.apply_user_mute_toggle(); }
        HostAction::MediaPlayPause => runtime.media_toggle_play_pause(),
        HostAction::MediaNext => runtime.media_skip_next(),
        HostAction::MediaPrev => runtime.media_skip_previous(),
        HostAction::OpenAllowedUri(uri) if is_allowed_deep_link(&uri) => {
            std::thread::spawn(move || { if let Err(err) = open_path_safely(Path::new(&uri)) { eprintln!("[shell-app] widget OpenAllowedUri('{uri}') failed: {err}"); } });
        }
        HostAction::OpenAllowedUri(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peripheral_classification_separates_mouse_keyboard_trackpad_and_speaker() {
        for (n, k) in [
            ("MX Master 4", "mouse"), ("Keychron K10 Max", "keyboard"), ("MX Keys", "keyboard"), ("Magic Trackpad", "trackpad"),
            ("小爱音箱-9561", "speaker"), ("Logitech MX Sound", "speaker"), ("Sony Neckband", "airpods"),
            ("Galaxy Tab S9", "peripheral"), ("Mystery BLE Thing", "peripheral"),
        ] {
            assert_eq!(classify_bt_peripheral_kind(n), k);
        }
        assert_eq!(classify_bt_peripheral_kind_with_category("Custom Name", Some("Input.Mouse")), "mouse");
        assert_eq!(classify_bt_peripheral_kind_with_category("MX Master 4", Some("Unknown")), "mouse");
    }

    #[test]
    fn battery_telemetry_skips_bt_devices_without_battery_and_uses_real_percent() {
        let fast = FastTelemetrySample { has_battery: true, battery_percent: Some(92), is_charging: true, ..FastTelemetrySample::default() };
        let sys = SystemStatus { battery_percent: None, is_charging: false, has_battery: false, volume_percent: None, is_muted: false, memory_load_percent: 0, memory_used_mb: 0, memory_total_mb: 0, cpu_usage_percent: None, formatted_datetime: String::new() };
        let bt = vec![
            BluetoothDeviceEntry { id: "1".into(), name: "MX Master 4".into(), connected: true, container_id: None, category: Some("Input.Mouse".into()), battery_percent: Some(100) },
            BluetoothDeviceEntry { id: "2".into(), name: "Keychron K10 Max".into(), connected: true, container_id: None, category: Some("Input.Keyboard".into()), battery_percent: Some(68) },
            BluetoothDeviceEntry { id: "3".into(), name: "小爱音箱-9561".into(), connected: true, container_id: None, category: Some("Unknown".into()), battery_percent: None },
        ];
        let out = build_battery_telemetry(&fast, &sys, &bt, WidgetLocale::ZhCn);
        assert_eq!((out.len(), out[1].kind.as_str(), out[1].percent, out[2].kind.as_str(), out[2].percent), (3, "mouse", 100, "keyboard", 68));
    }
}
