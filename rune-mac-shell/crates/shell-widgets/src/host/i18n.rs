//! 4-locale (`zh-CN` / `zh-TW` / `zh-HK` / `en-US`) host localization API (`::host::i18n`),
//! calendar helpers, built-in widget catalog metadata, and weather labels.

use rune_script::Value;
use rune_script::runtime::VmResult;
use rune_script::{ContextError, Module};

use crate::host::context::{rune_str, with_exec_ctx};
use crate::host::weather_cities::localize_city_name;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum WidgetLocale {
    #[default]
    ZhCn,
    ZhTw,
    ZhHk,
    EnUs,
}

impl WidgetLocale {
    #[inline]
    pub fn from_tag(tag: &str) -> Self {
        match tag {
            "zh-CN" | "zh-cn" | "" => return Self::ZhCn,
            "en-US" | "en-us" | "en" => return Self::EnUs,
            "zh-TW" | "zh-tw" => return Self::ZhTw,
            "zh-HK" | "zh-hk" => return Self::ZhHk,
            _ => {}
        }
        let t = tag.trim().as_bytes();
        if t.get(..2).is_some_and(|p| p.eq_ignore_ascii_case(b"en")) { return Self::EnUs; }
        let has_sub = |sub: &[u8; 2]| {
            t.windows(3).any(|w| (w[0] == b'-' || w[0] == b'_') && w[1..].eq_ignore_ascii_case(sub))
        };
        if has_sub(b"hk") || has_sub(b"mo") { return Self::ZhHk; }
        if t.get(..7).is_some_and(|p| p.eq_ignore_ascii_case(b"zh-hant") || p.eq_ignore_ascii_case(b"zh_hant"))
            || has_sub(b"tw")
        {
            return Self::ZhTw;
        }
        Self::ZhCn
    }

    #[inline]
    pub const fn code(self) -> &'static str {
        match self { Self::ZhCn => "zh-CN", Self::ZhTw => "zh-TW", Self::ZhHk => "zh-HK", Self::EnUs => "en-US" }
    }

    #[inline]
    pub const fn is_chinese(self) -> bool { !matches!(self, Self::EnUs) }
}

#[inline]
pub fn pick3<'a>(loc: WidgetLocale, cn: &'a str, tw: &'a str, en: &'a str) -> &'a str {
    match loc { WidgetLocale::ZhCn => cn, WidgetLocale::ZhTw | WidgetLocale::ZhHk => tw, WidgetLocale::EnUs => en }
}

#[inline]
pub fn pick4<'a>(loc: WidgetLocale, cn: &'a str, tw: &'a str, hk: &'a str, en: &'a str) -> &'a str {
    match loc { WidgetLocale::ZhCn => cn, WidgetLocale::ZhTw => tw, WidgetLocale::ZhHk => hk, WidgetLocale::EnUs => en }
}

#[inline]
pub const fn days_in_month_gregorian(year: i32, month: u8) -> u8 {
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    match month { 1 | 3 | 5 | 7 | 8 | 10 | 12 => 31, 4 | 6 | 9 | 11 => 30, 2 => if leap { 29 } else { 28 }, _ => 30 }
}

#[inline]
pub fn weekday_sun0_gregorian(year: i32, month: u8, day: u8) -> u8 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let m = usize::from(month.clamp(1, 12));
    let y = year - i32::from(m < 3);
    ((y + y / 4 - y / 100 + y / 400 + T[m - 1] + i32::from(day)).rem_euclid(7)) as u8
}

pub fn format_unix_date_local(secs: u64, utc_offset_secs: i32) -> String {
    if secs == 0 { return "本地影集".into(); }
    let z = (secs as i64 + i64::from(utc_offset_secs)).div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}", yoe as i64 + era * 400 + i64::from(m <= 2))
}

pub fn format_date_label(loc: WidgetLocale, month: u8, day: u8) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if loc.is_chinese() { format!("{month}月{day}日") } else { format!("{} {day}", MONTHS[usize::from(month.saturating_sub(1)).min(11)]) }
}

pub fn format_weekday_label(loc: WidgetLocale, sun0: u8) -> &'static str {
    const CN: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
    const TW: [&str; 7] = ["週日", "週一", "週二", "週三", "週四", "週五", "週六"];
    const EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let i = usize::from(sun0 % 7);
    match loc { WidgetLocale::ZhCn => CN[i], WidgetLocale::ZhTw | WidgetLocale::ZhHk => TW[i], WidgetLocale::EnUs => EN[i] }
}

const BUILTIN_META: &[(&str, [&str; 3], [&str; 3])] = &[
    ("clock_calendar", ["时钟与日程", "時鐘與行事曆", "Clock & Calendar"], ["60 帧平滑扫秒指针表盘、月历视图与独立风格设置", "60 格平滑掃秒指針錶盤、月曆檢視與獨立風格設定", "Smooth 60fps sweep dial, monthly calendar & custom styles"]),
    ("weather_air", ["天气与空气", "天氣與空氣", "Weather"], ["自动定位当前城市或手动选城，实时温度与逐时多日预报", "自動定位目前城市或手動選城，即時溫度與逐時多日預報", "Auto location or custom city, live temp, hourly & 5-day forecast"]),
    ("batteries_devices", ["电池与外设", "電池與周邊", "Batteries"], ["醒目绿色电量环、充电状态感知与低电量阈值设置", "醒目綠色電量環、充電狀態感知與低电量閾值設定", "Green battery rings, charging status & low-battery alerts"]),
    ("reminders_tasks", ["待办事项", "提醒事項", "Reminders"], ["自定义待办清单、即时勾选完成与进度自动保存", "自訂待辦清單、即時勾選完成與進度自動儲存", "Custom checklists, instant check-off & auto-saved progress"]),
    ("notes_quick", ["备忘录", "備忘錄", "Notes"], ["快速查看、切换与置顶灵感备忘笔记", "快速檢視、切換與置頂靈感備忘筆記", "Quickly view, browse & pin inspiration notes"]),
    ("system_pulse", ["系统遥测", "系統遙測", "System Monitor"], ["CPU、内存、磁盘三色占用条与实时性能趋势曲线", "CPU、記憶體、磁碟三色佔用條與即時效能趨勢曲線", "CPU, RAM, Disk meters & real-time load sparkline"]),
    ("focus_pomodoro", ["番茄专注", "番茄專注", "Focus Timer"], ["每秒实时倒计时、专注/休息切换与自定义时长", "每秒即時倒數計時、專注/休息切換與自訂時長", "Live 1s countdown, Focus/Break toggle & custom intervals"]),
    ("desk_hub", ["桌面媒体与中枢", "桌面媒體與中樞", "Media & Hub"], ["SMTC 媒体播放控制、音量与可选剪贴板摘要", "SMTC 媒體播放控制、音量與可選剪貼簿摘要", "SMTC playback controls, volume & optional clipboard preview"]),
    ("stocks_crypto", ["行情观察", "行情觀察", "Stocks & Crypto"], ["自选标的组合、红绿配色切换与 EMA 趋势图", "自選標的組合、紅綠配色切換與 EMA 趨勢圖", "Watchlists, US/CN trend colors & EMA sparkline"]),
    ("photos_memories", ["精选回忆", "精選回憶", "Photos"], ["沉浸光影影集，支持指定本地照片目录轮播或精选渐变主题", "沉浸光影相簿，支援指定本機照片資料夾輪播或精選漸層主題", "Curated memories or local folder photo slideshow"]),
    ("shortcuts_quick", ["快捷指令", "捷徑指令", "Shortcuts"], ["系统常用偏好与开发调试面板一键直达", "系統常用偏好與開發除錯面板一鍵直達", "One-tap access to system settings & developer tools"]),
];

pub fn localize_builtin_widget_meta(widget_id: &str, locale_tag: &str) -> Option<(&'static str, &'static str)> {
    let loc = WidgetLocale::from_tag(locale_tag);
    BUILTIN_META.iter().find(|(id, _, _)| *id == widget_id).map(|(_, n, d)| (pick3(loc, n[0], n[1], n[2]), pick3(loc, d[0], d[1], d[2])))
}

pub fn wmo_condition_label(wmo_code: i64, is_day: bool, loc: WidgetLocale) -> &'static str {
    let l = match (is_day, wmo_code) {
        (false, 0) => ["晴夜", "晴夜", "Clear Night"], (false, 1 | 2) => ["夜多云", "夜多雲", "Partly Cloudy"],
        (false, 3 | 45 | 48) => ["阴", "陰", "Overcast"], (false, 51..=67 | 80..=82) => ["夜雨", "夜雨", "Night Rain"],
        (false, 71..=77 | 85..=86) => ["夜雪", "夜雪", "Night Snow"], (false, 95..=99) => ["雷暴", "雷暴", "Storm"],
        (false, _) => ["夜多云", "夜多雲", "Cloudy"], (true, 0) => ["晴朗", "晴朗", "Clear"],
        (true, 1) => ["大部晴朗", "大致晴朗", "Mostly Clear"], (true, 2) => ["多云转晴", "多雲時晴", "Partly Cloudy"],
        (true, 3) => ["阴", "陰天", "Overcast"], (true, 45 | 48) => ["雾", "霧", "Fog"],
        (true, 51..=57 | 61..=65 | 80..=82) => ["降雨", "降雨", "Rain"], (true, 66 | 67) => ["冻雨", "凍雨", "Freezing Rain"],
        (true, 71..=77 | 85 | 86) => ["降雪", "降雪", "Snow"], (true, 95..=99) => ["雷阵雨", "雷陣雨", "Thunderstorm"],
        (true, _) => ["多云", "多雲", "Cloudy"],
    };
    pick3(loc, l[0], l[1], l[2])
}

fn cur_loc() -> WidgetLocale { with_exec_ctx(|h| h.locale).unwrap_or_default() }

pub fn install_i18n_module(ctx: &mut rune_script::Context) -> Result<(), ContextError> {
    let mut m = Module::with_crate_item("host", ["i18n"])?;
    m.function("locale", || -> VmResult<rune_script::alloc::String> {
        match with_exec_ctx(|h| rune_str(&h.telemetry.locale)) {
            Some(r) => r,
            None => rune_str("zh-CN"),
        }
    }).build()?;
    m.function("tr", |cn: Value, tw: Value, en: Value| -> Value {
        match cur_loc() { WidgetLocale::ZhCn => cn, WidgetLocale::ZhTw | WidgetLocale::ZhHk => tw, WidgetLocale::EnUs => en }
    }).build()?;
    m.function("tr4", |cn: Value, tw: Value, hk: Value, en: Value| -> Value {
        match cur_loc() { WidgetLocale::ZhCn => cn, WidgetLocale::ZhTw => tw, WidgetLocale::ZhHk => hk, WidgetLocale::EnUs => en }
    }).build()?;
    m.function("city_name", |raw: &str| -> VmResult<rune_script::alloc::String> { rune_str(&localize_city_name(raw, cur_loc())) }).build()?;
    ctx.install(m)
}
