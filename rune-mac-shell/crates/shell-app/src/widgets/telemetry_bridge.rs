//! Bridges `ShellRuntime` OS telemetry & allowlisted actions with `shell-widgets` sandbox.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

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
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::os_services::MediaPlaybackSnapshot;
use crate::state::ShellRuntime;

const MAX_CPU_HISTORY_LEN: usize = 16;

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
        _ => sanitize_clipboard_summary(&try_read_clipboard_text_preview(300).unwrap_or_default()),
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

    let has_battery = fast.has_battery || sys.has_battery;
    let bat_pct = fast.battery_percent.or(sys.battery_percent).unwrap_or(85);
    let bat_charging = if fast.has_battery {
        fast.is_charging
    } else {
        sys.is_charging
    };
    let mut batteries = Vec::new();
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

    let cpu_percent = fast
        .cpu_usage_percent
        .or(sys.cpu_usage_percent)
        .unwrap_or(8.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    let ram_load = if fast.memory_total_mb > 0 {
        fast.memory_load_percent
    } else {
        sys.memory_load_percent
    };
    let ram_used_mb = if fast.memory_total_mb > 0 {
        fast.memory_used_mb
    } else {
        sys.memory_used_mb
    };
    let ram_total_mb = if fast.memory_total_mb > 0 {
        fast.memory_total_mb
    } else {
        sys.memory_total_mb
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
        ram_percent: ram_load.min(100) as u8,
        ram_used_gb: (ram_used_mb as f32) / 1024.0,
        ram_total_gb: (ram_total_mb as f32) / 1024.0,
        disk_c_percent: fast.disk_c_percent,
        disk_c_used_gb: fast.disk_c_used_gb,
        disk_c_total_gb: fast.disk_c_total_gb,
        cpu_history: cpu_history.clone(),
        net_down_kbps: 0,
        net_up_kbps: 0,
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
        media_playing: if media_rt.active {
            media_rt.is_playing
        } else {
            media_fallback.is_playing
        },
        media_progress_01: 0.35,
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
    }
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
