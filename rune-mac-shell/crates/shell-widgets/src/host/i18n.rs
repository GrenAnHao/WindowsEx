//! 4-locale (`zh-CN` / `zh-TW` / `zh-HK` / `en-US`) host localization API (`::host::i18n`),
//! built-in widget catalog localization, date/weekday formatters, and weather label helpers.

use rune_script::runtime::{Object, VmResult};
use rune_script::{ContextError, Module, ToValue};

use crate::host::context::{HostExecSlot, current_exec_ctx};
use crate::host::weather_cities::localize_city_name;

/// Supported widget host display locales aligned with `shell_ui::UiLocale`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WidgetLocale {
    #[default]
    ZhCn,
    ZhTw,
    ZhHk,
    EnUs,
}

impl WidgetLocale {
    /// Parses a BCP 47 tag (`"en-US"`, `"zh-TW"`, `"zh-HK"`, `"zh-CN"`, etc.) case-insensitively.
    #[inline]
    pub fn from_tag(tag: &str) -> Self {
        let lower = tag.trim().to_ascii_lowercase().replace('_', "-");
        if lower.starts_with("en") {
            Self::EnUs
        } else if matches!(
            lower.as_str(),
            "zh-hk" | "zh-mo" | "zh-hant-hk" | "zh-hant-mo"
        ) || lower.contains("-hk")
            || lower.contains("-mo")
        {
            Self::ZhHk
        } else if lower == "zh-tw" || lower.starts_with("zh-hant") || lower.contains("-tw") {
            Self::ZhTw
        } else {
            Self::ZhCn
        }
    }

    /// Canonical BCP 47 code string.
    #[inline]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::ZhHk => "zh-HK",
            Self::EnUs => "en-US",
        }
    }

    /// Returns `true` for Simplified (`ZhCn`) or Traditional Chinese (`ZhTw` / `ZhHk`).
    #[inline]
    pub const fn is_chinese(self) -> bool {
        !matches!(self, Self::EnUs)
    }
}

/// Picks `cn` for `ZhCn`, `tw` for `ZhTw`/`ZhHk`, and `en` for `EnUs`.
#[inline]
pub fn pick3<'a>(loc: WidgetLocale, cn: &'a str, tw: &'a str, en: &'a str) -> &'a str {
    match loc {
        WidgetLocale::ZhCn => cn,
        WidgetLocale::ZhTw | WidgetLocale::ZhHk => tw,
        WidgetLocale::EnUs => en,
    }
}

/// Picks across all 4 variants explicitly (`ZhCn`, `ZhTw`, `ZhHk`, `EnUs`).
#[inline]
pub fn pick4<'a>(
    loc: WidgetLocale,
    cn: &'a str,
    tw: &'a str,
    hk: &'a str,
    en: &'a str,
) -> &'a str {
    match loc {
        WidgetLocale::ZhCn => cn,
        WidgetLocale::ZhTw => tw,
        WidgetLocale::ZhHk => hk,
        WidgetLocale::EnUs => en,
    }
}

/// Formats month + day (`"12月10日"` for Chinese; `"Dec 10"` for `EnUs`).
pub fn format_date_label(loc: WidgetLocale, month: u8, day: u8) -> String {
    if loc.is_chinese() {
        format!("{month}月{day}日")
    } else {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let m_str = MONTHS.get(usize::from(month.saturating_sub(1))).copied().unwrap_or("Jan");
        format!("{m_str} {day}")
    }
}

/// Formats weekday from Sunday=0..Saturday=6 in `loc`.
pub fn format_weekday_label(loc: WidgetLocale, sun0: u8) -> &'static str {
    const CN: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    const TW: [&str; 7] = ["週日", "週一", "週二", "週三", "週四", "週五", "週六"];
    const EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let idx = usize::from(sun0 % 7);
    match loc {
        WidgetLocale::ZhCn => CN[idx],
        WidgetLocale::ZhTw | WidgetLocale::ZhHk => TW[idx],
        WidgetLocale::EnUs => EN[idx],
    }
}

/// Returns localized `(name, description)` metadata for built-in widget scripts.
pub fn localize_builtin_widget_meta(
    widget_id: &str,
    locale_tag: &str,
) -> Option<(&'static str, &'static str)> {
    let loc = WidgetLocale::from_tag(locale_tag);
    match widget_id {
        "clock_calendar" => Some((
            pick3(loc, "时钟与日程", "時鐘與行事曆", "Clock & Calendar"),
            pick3(
                loc,
                "60 帧平滑扫秒指针表盘、月历视图与独立风格设置",
                "60 格平滑掃秒指針錶盤、月曆檢視與獨立風格設定",
                "Smooth 60fps sweep dial, monthly calendar & custom styles",
            ),
        )),
        "weather_air" => Some((
            pick3(loc, "天气与空气", "天氣與空氣", "Weather"),
            pick3(
                loc,
                "自动定位当前城市或手动选城，实时温度与逐时多日预报",
                "自動定位目前城市或手動選城，即時溫度與逐時多日預報",
                "Auto location or custom city, live temp, hourly & 5-day forecast",
            ),
        )),
        "batteries_devices" => Some((
            pick3(loc, "电池与外设", "電池與周邊", "Batteries"),
            pick3(
                loc,
                "醒目绿色电量环、充电状态感知与低电量阈值设置",
                "醒目綠色電量環、充電狀態感知與低電量閾值設定",
                "Green battery rings, charging status & low-battery alerts",
            ),
        )),
        "reminders_tasks" => Some((
            pick3(loc, "待办事项", "提醒事項", "Reminders"),
            pick3(
                loc,
                "自定义待办清单、即时勾选完成与进度自动保存",
                "自訂待辦清單、即時勾選完成與進度自動儲存",
                "Custom checklists, instant check-off & auto-saved progress",
            ),
        )),
        "notes_quick" => Some((
            pick3(loc, "备忘录", "備忘錄", "Notes"),
            pick3(
                loc,
                "快速查看、切换与置顶灵感备忘笔记",
                "快速檢視、切換與置頂靈感備忘筆記",
                "Quickly view, browse & pin inspiration notes",
            ),
        )),
        "system_pulse" => Some((
            pick3(loc, "系统遥测", "系統遙測", "System Monitor"),
            pick3(
                loc,
                "CPU、内存、磁盘三色占用条与实时性能趋势曲线",
                "CPU、記憶體、磁碟三色佔用條與即時效能趨勢曲線",
                "CPU, RAM, Disk meters & real-time load sparkline",
            ),
        )),
        "focus_pomodoro" => Some((
            pick3(loc, "番茄专注", "番茄專注", "Focus Timer"),
            pick3(
                loc,
                "每秒实时倒计时、专注/休息切换与自定义时长",
                "每秒即時倒數計時、專注/休息切換與自訂時長",
                "Live 1s countdown, Focus/Break toggle & custom intervals",
            ),
        )),
        "desk_hub" => Some((
            pick3(loc, "桌面媒体与中枢", "桌面媒體與中樞", "Media & Hub"),
            pick3(
                loc,
                "SMTC 媒体播放控制、音量与可选剪贴板摘要",
                "SMTC 媒體播放控制、音量與可選剪貼簿摘要",
                "SMTC playback controls, volume & optional clipboard preview",
            ),
        )),
        "stocks_crypto" => Some((
            pick3(loc, "行情观察", "行情觀察", "Stocks & Crypto"),
            pick3(
                loc,
                "自选标的组合、红绿配色切换与 EMA 趋势图",
                "自選標的組合、紅綠配色切換與 EMA 趨勢圖",
                "Watchlists, US/CN trend colors & EMA sparkline",
            ),
        )),
        "photos_memories" => Some((
            pick3(loc, "精选回忆", "精選回憶", "Photos"),
            pick3(
                loc,
                "沉浸光影影集，支持指定本地照片目录轮播或精选渐变主题",
                "沉浸光影相簿，支援指定本機照片資料夾輪播或精選漸層主題",
                "Curated memories or local folder photo slideshow",
            ),
        )),
        "shortcuts_quick" => Some((
            pick3(loc, "快捷指令", "捷徑指令", "Shortcuts"),
            pick3(
                loc,
                "系统常用偏好与开发调试面板一键直达",
                "系統常用偏好與開發除錯面板一鍵直達",
                "One-tap access to system settings & developer tools",
            ),
        )),
        _ => None,
    }
}

/// Returns localized WMO weather condition text (kept concise for WCAG/TextCut safety).
pub fn wmo_condition_label(wmo_code: i64, is_day: bool, loc: WidgetLocale) -> &'static str {
    if !is_day {
        return match wmo_code {
            0 => pick3(loc, "晴夜", "晴夜", "Clear Night"),
            1 | 2 => pick3(loc, "夜多云", "夜多雲", "Partly Cloudy"),
            3 | 45 | 48 => pick3(loc, "阴", "陰", "Overcast"),
            51..=67 | 80..=82 => pick3(loc, "夜雨", "夜雨", "Night Rain"),
            71..=77 | 85..=86 => pick3(loc, "夜雪", "夜雪", "Night Snow"),
            95..=99 => pick3(loc, "雷暴", "雷暴", "Storm"),
            _ => pick3(loc, "夜多云", "夜多雲", "Cloudy"),
        };
    }
    match wmo_code {
        0 => pick3(loc, "晴朗", "晴朗", "Clear"),
        1 => pick3(loc, "大部晴朗", "大致晴朗", "Mostly Clear"),
        2 => pick3(loc, "多云转晴", "多雲時晴", "Partly Cloudy"),
        3 => pick3(loc, "阴", "陰天", "Overcast"),
        45 | 48 => pick3(loc, "雾", "霧", "Fog"),
        51..=57 | 61..=65 | 80..=82 => pick3(loc, "降雨", "降雨", "Rain"),
        66 | 67 => pick3(loc, "冻雨", "凍雨", "Freezing Rain"),
        71..=77 | 85 | 86 => pick3(loc, "降雪", "降雪", "Snow"),
        95..=99 => pick3(loc, "雷阵雨", "雷陣雨", "Thunderstorm"),
        _ => pick3(loc, "多云", "多雲", "Cloudy"),
    }
}

/// Installs `::host::i18n` (`locale()`, `tr(cn, tw, en)`, `tr4(cn, tw, hk, en)`, `city_name(raw)`).
pub fn install_i18n_module(
    ctx: &mut rune_script::Context,
    exec_slot: HostExecSlot,
) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["i18n"])?;

    let s_loc = exec_slot.clone();
    m.function("locale", move || -> VmResult<String> {
        let code = current_exec_ctx(&s_loc)
            .map_or("zh-CN".to_string(), |h| h.telemetry.locale.clone());
        VmResult::Ok(code)
    })
    .build()?;

    let s_tr = exec_slot.clone();
    m.function("tr", move |cn: String, tw: String, en: String| -> VmResult<String> {
        let loc = current_exec_ctx(&s_tr)
            .map(|h| WidgetLocale::from_tag(&h.telemetry.locale))
            .unwrap_or_default();
        VmResult::Ok(pick3(loc, &cn, &tw, &en).to_string())
    })
    .build()?;

    let s_tr4 = exec_slot.clone();
    m.function(
        "tr4",
        move |cn: String, tw: String, hk: String, en: String| -> VmResult<String> {
            let loc = current_exec_ctx(&s_tr4)
                .map(|h| WidgetLocale::from_tag(&h.telemetry.locale))
                .unwrap_or_default();
            VmResult::Ok(pick4(loc, &cn, &tw, &hk, &en).to_string())
        },
    )
    .build()?;

    m.function("city_name", move |raw: String| -> VmResult<String> {
        let loc = current_exec_ctx(&exec_slot)
            .map(|h| WidgetLocale::from_tag(&h.telemetry.locale))
            .unwrap_or_default();
        VmResult::Ok(localize_city_name(&raw, loc))
    })
    .build()?;

    // Keep `Object` & `ToValue` available if future helpers return structured locale metadata.
    let _ = (Object::new, bool::to_value);

    ctx.install(m)
}
