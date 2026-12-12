use std::mem::size_of;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::Globalization::{
    GetUserDefaultUILanguage, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{
    GetLocalTime, GetSystemTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::{PWSTR, w};

/// Supported system display locales for Win32 telemetry, date/time formatting,
/// Spotlight indexing, and tray tooltips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SystemLocale {
    /// Simplified Chinese (`zh-CN` / `"zh"`).
    ZhCn = 0,
    /// Traditional Chinese (`zh-TW` / `"zh-tw"`).
    ZhTw = 1,
    /// Hong Kong Traditional Chinese (`zh-HK` / `"zh-hk"`).
    ZhHk = 2,
    /// US English (`en-US` / `"en"`).
    EnUs = 3,
}

impl SystemLocale {
    /// Canonical BCP 47 locale tag (`"zh-CN"`, `"zh-TW"`, `"zh-HK"`, or `"en-US"`).
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::ZhHk => "zh-HK",
            Self::EnUs => "en-US",
        }
    }

    /// Parses a BCP 47 tag, legacy short code, or localized name into [`SystemLocale`].
    pub fn from_code(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match trimmed {
            "香港" | "香港繁體" | "香港繁体" | "繁體中文（香港）" | "繁体中文（香港）" => {
                return Some(Self::ZhHk);
            }
            "繁體" | "繁體中文" | "繁体" | "繁体中文" | "正體" | "正體中文" | "台灣" | "台湾"
            | "繁體中文（台灣）" => return Some(Self::ZhTw),
            "中文" | "简体" | "简体中文" => return Some(Self::ZhCn),
            _ => {}
        }
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "hk" | "mo" | "zhhk" => return Some(Self::ZhHk),
            "tw" | "hant" | "zhtw" | "traditional" | "traditional chinese" => {
                return Some(Self::ZhTw);
            }
            "cn" | "sg" | "hans" | "simplified" | "chinese" => return Some(Self::ZhCn),
            "english" => return Some(Self::EnUs),
            _ => {}
        }
        let mut subtags = lower.split(['-', '_']).filter(|s| !s.is_empty());
        let primary = subtags.next()?;
        match primary {
            "en" => Some(Self::EnUs),
            "zh" => {
                let mut saw_tw = false;
                let mut saw_hant = false;
                for sub in subtags {
                    match sub {
                        "hk" | "mo" => return Some(Self::ZhHk),
                        "tw" => saw_tw = true,
                        "hant" | "cht" => saw_hant = true,
                        _ => {}
                    }
                }
                if saw_tw || saw_hant {
                    Some(Self::ZhTw)
                } else {
                    Some(Self::ZhCn)
                }
            }
            _ => None,
        }
    }

    /// Negotiates the highest-priority supported [`SystemLocale`] from an ordered BCP 47 list
    /// following RFC 4647 preference-list lookup.
    pub fn negotiate_bcp47_list<S: AsRef<str>>(preferred: &[S]) -> Option<Self> {
        preferred.iter().find_map(|tag| Self::from_code(tag.as_ref()))
    }

    /// Returns `true` for Simplified (`ZhCn`), Taiwan Traditional (`ZhTw`), or Hong Kong Traditional (`ZhHk`).
    pub const fn is_chinese(self) -> bool {
        matches!(self, Self::ZhCn | Self::ZhTw | Self::ZhHk)
    }

    /// Maps a Win32 `LANGID` (`GetUserDefaultUILanguage()`) to [`SystemLocale`].
    ///
    /// Primary language `0x04` (`LANG_CHINESE`) maps sublanguages `0x03` (Hong Kong SAR) and `0x05`
    /// (Macau SAR) to [`SystemLocale::ZhHk`], `0x01` (Taiwan) and `0x1F` (Traditional Chinese)
    /// to [`SystemLocale::ZhTw`], and all other Chinese sublanguages to [`SystemLocale::ZhCn`].
    pub const fn from_win32_lang_id(lang_id: u16) -> Self {
        let primary = lang_id & 0x03FF;
        if primary == 0x04 {
            let sublang = (lang_id >> 10) & 0x3F;
            match sublang {
                0x03 | 0x05 => Self::ZhHk,
                0x01 | 0x1F => Self::ZhTw,
                _ => Self::ZhCn,
            }
        } else {
            Self::EnUs
        }
    }

    /// Decodes from compact `u8` discriminant (`0` = `ZhCn`, `1` = `ZhTw`, `2` = `ZhHk`, `3` = `EnUs`).
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ZhTw,
            2 => Self::ZhHk,
            3 => Self::EnUs,
            _ => Self::ZhCn,
        }
    }
}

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

pub(crate) fn parse_multi_sz_utf16(buf: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    for slice in buf.split(|&ch| ch == 0) {
        if slice.is_empty() {
            break;
        }
        let tag = String::from_utf16_lossy(slice);
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Queries the ordered Windows user preferred UI language BCP 47 tags via
/// `GetUserPreferredUILanguages(MUI_LANGUAGE_NAME)`.
pub fn query_user_preferred_ui_languages() -> Vec<String> {
    let mut count: u32 = 0;
    let mut cch: u32 = 0;
    let probe =
        unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut cch) };
    if probe.is_err() || cch == 0 {
        return Vec::new();
    }
    let mut buf = vec![0u16; cch as usize];
    let ok = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR(buf.as_mut_ptr())),
            &mut cch,
        )
    };
    if ok.is_err() {
        return Vec::new();
    }
    let used = (cch as usize).min(buf.len());
    parse_multi_sz_utf16(&buf[..used])
}

/// Returns the active Windows user default UI [`SystemLocale`], negotiating via
/// `GetUserPreferredUILanguages(MUI_LANGUAGE_NAME)` and falling back to
/// `GetUserDefaultUILanguage`.
pub fn detect_system_locale() -> SystemLocale {
    let preferred = query_user_preferred_ui_languages();
    SystemLocale::negotiate_bcp47_list(&preferred)
        .unwrap_or_else(|| SystemLocale::from_win32_lang_id(unsafe { GetUserDefaultUILanguage() }))
}

/// Returns `true` when the active Windows user default UI language is Chinese (`LANG_CHINESE == 0x04`).
pub fn detect_system_locale_is_zh() -> bool {
    detect_system_locale().is_chinese()
}

/// Pure macOS-style date/time formatter supporting Simplified Chinese (`"11月26日 周四 10:31"`),
/// Traditional Chinese (`"11月26日 週四 10:31"`), and English (`"Thu Nov 26  10:31"`).
///
/// `day_of_week`: `0` = Sunday .. `6` = Saturday (matching Win32 `SYSTEMTIME::wDayOfWeek`).
pub fn format_macos_datetime_parts_for_locale(
    month: u16,
    day: u16,
    day_of_week: u16,
    hour: u16,
    minute: u16,
    locale: SystemLocale,
) -> String {
    match locale {
        SystemLocale::ZhCn => {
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
        }
        SystemLocale::ZhTw | SystemLocale::ZhHk => {
            let weekday = match day_of_week {
                0 => "週日",
                1 => "週一",
                2 => "週二",
                3 => "週三",
                4 => "週四",
                5 => "週五",
                6 => "週六",
                _ => "",
            };
            if weekday.is_empty() {
                format!("{month}月{day}日 {hour:02}:{minute:02}")
            } else {
                format!("{month}月{day}日 {weekday} {hour:02}:{minute:02}")
            }
        }
        SystemLocale::EnUs => {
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
}

/// Pure macOS-style date/time formatter supporting Simplified Chinese (`"11月26日 周四 10:31"`) and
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
    let locale = if is_zh {
        SystemLocale::ZhCn
    } else {
        SystemLocale::EnUs
    };
    format_macos_datetime_parts_for_locale(month, day, day_of_week, hour, minute, locale)
}

/// Formats the live local system clock in macOS MenuBar style for `locale`.
pub fn format_macos_datetime_for_locale(locale: SystemLocale) -> String {
    let st = unsafe { GetLocalTime() };
    format_macos_datetime_parts_for_locale(
        st.wMonth,
        st.wDay,
        st.wDayOfWeek,
        st.wHour,
        st.wMinute,
        locale,
    )
}

/// Formats the live local system clock in macOS MenuBar style (`"11月26日 周四 10:31"` when
/// `is_zh` is `true`, `"Thu Nov 26  10:31"` when `is_zh` is `false`).
pub fn format_macos_datetime_localized(is_zh: bool) -> String {
    let locale = if is_zh {
        SystemLocale::ZhCn
    } else {
        SystemLocale::EnUs
    };
    format_macos_datetime_for_locale(locale)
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

/// Lightweight, zero-COM OS CPU, memory, disk C:, and battery telemetry snapshot (`< 0.05 ms`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FastTelemetrySample {
    pub cpu_usage_percent: Option<f32>,
    pub memory_load_percent: u32,
    pub memory_used_mb: u64,
    pub memory_total_mb: u64,
    pub disk_c_percent: u8,
    pub disk_c_used_gb: f32,
    pub disk_c_total_gb: f32,
    pub has_battery: bool,
    pub battery_percent: Option<u8>,
    pub is_charging: bool,
}

fn sample_power_and_memory() -> (bool, Option<u8>, bool, u32, u64, u64) {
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

    (
        has_battery,
        battery_percent,
        is_charging,
        memory_load_percent,
        memory_used_mb,
        memory_total_mb,
    )
}

fn sample_disk_c_usage() -> (u8, f32, f32) {
    let mut total_bytes: u64 = 0;
    let mut free_bytes: u64 = 0;
    if unsafe { GetDiskFreeSpaceExW(w!("C:\\"), None, Some(&mut total_bytes), Some(&mut free_bytes)) }
        .is_ok()
        && total_bytes > 0
    {
        let used_bytes = total_bytes.saturating_sub(free_bytes);
        let pct = ((used_bytes as f64 / total_bytes as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u8;
        let bytes_per_gib = 1024.0_f64 * 1024.0 * 1024.0;
        let used_gb = (used_bytes as f64 / bytes_per_gib) as f32;
        let total_gb = (total_bytes as f64 / bytes_per_gib) as f32;
        (pct, used_gb, total_gb)
    } else {
        (0, 0.0, 0.0)
    }
}

/// Samples lightweight OS CPU%, RAM%, memory MB, Disk C:, and battery state via kernel32 (`< 0.05 ms`).
pub fn sample_fast_cpu_memory_battery() -> FastTelemetrySample {
    let (has_battery, battery_percent, is_charging, memory_load_percent, memory_used_mb, memory_total_mb) =
        sample_power_and_memory();
    let (disk_c_percent, disk_c_used_gb, disk_c_total_gb) = sample_disk_c_usage();
    FastTelemetrySample {
        cpu_usage_percent: sample_cpu_usage(),
        memory_load_percent,
        memory_used_mb,
        memory_total_mb,
        disk_c_percent,
        disk_c_used_gb,
        disk_c_total_gb,
        has_battery,
        battery_percent,
        is_charging,
    }
}

fn civil_days_since_epoch(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn systemtime_to_epoch_secs(st: windows::Win32::Foundation::SYSTEMTIME) -> i64 {
    let days = civil_days_since_epoch(
        i32::from(st.wYear),
        u32::from(st.wMonth.max(1)),
        u32::from(st.wDay.max(1)),
    );
    days * 86_400
        + i64::from(st.wHour) * 3_600
        + i64::from(st.wMinute) * 60
        + i64::from(st.wSecond)
}

pub(crate) fn systemtime_utc_offset_secs(
    local: windows::Win32::Foundation::SYSTEMTIME,
    utc: windows::Win32::Foundation::SYSTEMTIME,
) -> i32 {
    let diff_secs = systemtime_to_epoch_secs(local) - systemtime_to_epoch_secs(utc);
    let rounded_mins = (diff_secs + if diff_secs >= 0 { 30 } else { -30 }) / 60;
    (rounded_mins.clamp(-1440, 1440) as i32) * 60
}

/// Returns local UTC timezone offset in seconds (e.g. UTC+8 -> `28800`, UTC+13 -> `46800`).
pub fn local_utc_offset_secs() -> i32 {
    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };
    systemtime_utc_offset_secs(local, utc)
}

/// Maps local UTC offset (`GetLocalTime` - `GetSystemTime`) to a clean regional city label.
pub fn local_timezone_city_label() -> &'static str {
    let diff_mins = local_utc_offset_secs() / 60;
    let rounded_30 = ((diff_mins + if diff_mins >= 0 { 15 } else { -15 }) / 30) * 30;
    match rounded_30 {
        480 => "上海",
        540 => "东京",
        -480 | -420 => "库比蒂诺",
        -300 | -240 => "纽约",
        0 | 60 => "伦敦",
        600 => "悉尼",
        120 => "柏林",
        _ => "本地",
    }
}

/// Queries live system status with localized date/time formatting for `locale`.
pub fn get_system_status_for_locale(locale: SystemLocale) -> SystemStatus {
    let (
        has_battery,
        battery_percent,
        is_charging,
        memory_load_percent,
        memory_used_mb,
        memory_total_mb,
    ) = sample_power_and_memory();

    // CoreAudio volume/mute telemetry is owned exclusively by `shell-app/os_services/audio_endpoint`.
    let (volume_percent, is_muted) = (None, false);
    let cpu_usage_percent = sample_cpu_usage();
    let formatted_datetime = format_macos_datetime_for_locale(locale);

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

/// Queries live system status with localized date/time formatting (`is_zh`).
pub fn get_system_status_localized(is_zh: bool) -> SystemStatus {
    let locale = if is_zh {
        SystemLocale::ZhCn
    } else {
        SystemLocale::EnUs
    };
    get_system_status_for_locale(locale)
}

/// Queries live system status: battery, volume/mute, memory, CPU usage, and formatted local time.
pub fn get_system_status() -> SystemStatus {
    get_system_status_localized(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::SYSTEMTIME;

    fn mk_st(year: u16, month: u16, day: u16, hour: u16, min: u16, sec: u16) -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: year,
            wMonth: month,
            wDayOfWeek: 0,
            wDay: day,
            wHour: hour,
            wMinute: min,
            wSecond: sec,
            wMilliseconds: 0,
        }
    }

    #[test]
    fn systemtime_utc_offset_secs_handles_utc_plus_13_14_and_year_rollover() {
        // UTC+13 across New Year rollover: 2026-12-31 20:00:00 UTC -> 2027-01-01 09:00:01 local.
        let utc = mk_st(2026, 12, 31, 20, 0, 0);
        let local_plus_13 = mk_st(2027, 1, 1, 9, 0, 1);
        assert_eq!(systemtime_utc_offset_secs(local_plus_13, utc), 13 * 3600);

        // UTC+14 across leap-day rollover: 2028-02-28 21:30:00 UTC -> 2028-02-29 11:30:00 local.
        let leap_utc = mk_st(2028, 2, 28, 21, 30, 0);
        let leap_plus_14 = mk_st(2028, 2, 29, 11, 30, 0);
        assert_eq!(
            systemtime_utc_offset_secs(leap_plus_14, leap_utc),
            14 * 3600
        );

        // UTC-10 across backward day rollover: 2027-01-01 05:00:00 UTC -> 2026-12-31 19:00:00 local.
        let new_year_utc = mk_st(2027, 1, 1, 5, 0, 0);
        let local_minus_10 = mk_st(2026, 12, 31, 19, 0, 0);
        assert_eq!(
            systemtime_utc_offset_secs(local_minus_10, new_year_utc),
            -10 * 3600
        );
    }
}
