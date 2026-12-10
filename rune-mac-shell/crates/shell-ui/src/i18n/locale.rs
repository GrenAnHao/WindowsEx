use super::{EN_US_STRINGS, I18nStrings, ZH_CN_STRINGS, ZH_HK_STRINGS, ZH_TW_STRINGS};

/// Supported UI display locales across MenuBar, Dock, Popovers, Control Center, About This PC,
/// and Spotlight Search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum UiLocale {
    /// Simplified Chinese (`zh-CN`), default locale.
    #[default]
    ZhCn,
    /// Traditional Chinese (`zh-TW`).
    ZhTw,
    /// Hong Kong Traditional Chinese (`zh-HK`).
    ZhHk,
    /// English (`en-US`).
    EnUs,
}

impl UiLocale {
    /// Ordered list of all supported UI locales.
    pub const ALL: &'static [Self] = &[Self::ZhCn, Self::ZhTw, Self::ZhHk, Self::EnUs];

    /// Compact `u8` discriminant (`0` = `ZhCn`, `1` = `ZhTw`, `2` = `ZhHk`, `3` = `EnUs`).
    #[inline]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::ZhCn => 0,
            Self::ZhTw => 1,
            Self::ZhHk => 2,
            Self::EnUs => 3,
        }
    }

    /// Decodes a compact `u8` discriminant into [`UiLocale`].
    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ZhTw,
            2 => Self::ZhHk,
            3 => Self::EnUs,
            _ => Self::ZhCn,
        }
    }

    /// Cycles through `ZhCn` -> `ZhTw` -> `ZhHk` -> `EnUs` -> `ZhCn`.
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::ZhTw,
            Self::ZhTw => Self::ZhHk,
            Self::ZhHk => Self::EnUs,
            Self::EnUs => Self::ZhCn,
        }
    }

    /// Returns `true` for Simplified (`ZhCn`), Taiwan Traditional (`ZhTw`), or Hong Kong Traditional (`ZhHk`).
    #[inline]
    pub const fn is_chinese(self) -> bool {
        matches!(self, Self::ZhCn | Self::ZhTw | Self::ZhHk)
    }

    /// Canonical BCP 47 locale tag (`"zh-CN"`, `"zh-TW"`, `"zh-HK"`, or `"en-US"`).
    #[inline]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::ZhHk => "zh-HK",
            Self::EnUs => "en-US",
        }
    }

    /// Native display endonym used in menus and accessibility labels.
    #[inline]
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文（台灣）",
            Self::ZhHk => "繁體中文（香港）",
            Self::EnUs => "English",
        }
    }

    /// Compact 1–2 glyph label rendered inside the Control Center footer switcher.
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::ZhCn => "简",
            Self::ZhTw => "台",
            Self::ZhHk => "港",
            Self::EnUs => "EN",
        }
    }

    /// Element key for the Control Center footer language segment.
    #[inline]
    pub const fn cc_segment_key(self) -> &'static str {
        match self {
            Self::ZhCn => "cc-lang-zh",
            Self::ZhTw => "cc-lang-zh-tw",
            Self::ZhHk => "cc-lang-zh-hk",
            Self::EnUs => "cc-lang-en",
        }
    }

    /// Canonical suffix used in Apple / Workspace language menu action IDs (`*:lang:<suffix>`).
    #[inline]
    pub const fn menu_action_suffix(self) -> &'static str {
        match self {
            Self::ZhCn => "zh",
            Self::ZhTw => "zh-tw",
            Self::ZhHk => "zh-hk",
            Self::EnUs => "en",
        }
    }

    /// Parses a BCP 47 tag, legacy short code, or endonym case-insensitively.
    pub fn from_code(s: &str) -> Option<Self> {
        let trimmed = s.trim();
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
        let mut subtags = lower.split(['-', '_']).filter(|v| !v.is_empty());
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

    /// Negotiates the highest-priority supported [`UiLocale`] from an ordered BCP 47 list
    /// following RFC 4647 preference-list lookup.
    pub fn negotiate_bcp47_list<S: AsRef<str>>(preferred: &[S]) -> Option<Self> {
        preferred.iter().find_map(|tag| Self::from_code(tag.as_ref()))
    }

    /// Returns the complete static localization table for this locale.
    #[inline]
    pub const fn strings(self) -> &'static I18nStrings {
        match self {
            Self::ZhCn => &ZH_CN_STRINGS,
            Self::ZhTw => &ZH_TW_STRINGS,
            Self::ZhHk => &ZH_HK_STRINGS,
            Self::EnUs => &EN_US_STRINGS,
        }
    }

    /// Formats the localized Dock Trash / Recycle Bin label.
    pub fn trash_label(self, is_empty: bool, item_count: u64) -> String {
        if is_empty || item_count == 0 {
            self.strings().trash_empty.to_string()
        } else {
            match self {
                Self::ZhCn => format!("废纸篓（{item_count} 项）"),
                Self::ZhTw => format!("垃圾桶（{item_count} 個項目）"),
                Self::ZhHk => format!("廢紙簍（{item_count} 個項目）"),
                Self::EnUs => {
                    if item_count == 1 {
                        "Trash (1 item)".to_string()
                    } else {
                        format!("Trash ({item_count} items)")
                    }
                }
            }
        }
    }

    /// Formats an OS build string (`内部版本 26100` / `組建 26100` / `Build 26100`) for About This PC.
    pub fn format_os_build(self, raw_build: &str) -> String {
        let clean = raw_build
            .trim()
            .strip_prefix("Build ")
            .unwrap_or(raw_build.trim());
        match self {
            Self::ZhCn => format!("内部版本 {clean}"),
            Self::ZhTw | Self::ZhHk => format!("組建 {clean}"),
            Self::EnUs => format!("Build {clean}"),
        }
    }

    /// Formats a processor core count suffix (`{cpu}（{cores} 核）` / `{cpu}（{cores} 核心）` /
    /// `{cpu} ({cores} cores)`).
    pub fn format_cpu_with_cores(self, cpu_name: &str, logical_cores: u32) -> String {
        match self {
            Self::ZhCn => format!("{}（{logical_cores} 核）", cpu_name.trim()),
            Self::ZhTw | Self::ZhHk => format!("{}（{logical_cores} 核心）", cpu_name.trim()),
            Self::EnUs => format!("{} ({logical_cores} cores)", cpu_name.trim()),
        }
    }

    /// Formats a Window Fan window count badge (`{n} 个窗口` / `{n} 個視窗` / `1 Window` / `{n} Windows`).
    pub fn format_window_count(self, count: usize) -> String {
        match self {
            Self::ZhCn => format!("{count} 个窗口"),
            Self::ZhTw | Self::ZhHk => format!("{count} 個視窗"),
            Self::EnUs => {
                if count == 1 {
                    "1 Window".to_string()
                } else {
                    format!("{count} Windows")
                }
            }
        }
    }

    /// Formats a compact localized relative timestamp for a Notification Center card
    /// (`刚刚` / `剛剛` / `Now`, `5 分钟前` / `5 分鐘前` / `5m ago`, etc.).
    pub fn format_relative_notification_time(
        self,
        timestamp_unix_secs: i64,
        now_unix_secs: i64,
    ) -> String {
        if timestamp_unix_secs <= 0 || now_unix_secs <= 0 {
            return String::new();
        }
        let elapsed = now_unix_secs.saturating_sub(timestamp_unix_secs);
        if elapsed < 45 {
            return self.strings().nc_just_now.to_string();
        }
        if elapsed < 3600 {
            let mins = (elapsed / 60).max(1);
            return match self {
                Self::ZhCn => format!("{mins} 分钟前"),
                Self::ZhTw | Self::ZhHk => format!("{mins} 分鐘前"),
                Self::EnUs => format!("{mins}m ago"),
            };
        }
        if elapsed < 86_400 {
            let hours = (elapsed / 3600).max(1);
            return match self {
                Self::ZhCn => format!("{hours} 小时前"),
                Self::ZhTw | Self::ZhHk => format!("{hours} 小時前"),
                Self::EnUs => format!("{hours}h ago"),
            };
        }
        let days = (elapsed / 86_400).max(1);
        match self {
            Self::ZhCn => format!("{days} 天前"),
            Self::ZhTw | Self::ZhHk => format!("{days} 天前"),
            Self::EnUs => format!("{days}d ago"),
        }
    }

    /// Formats a connected wired Ethernet speed subtitle (`已连接 · 2.5 Gbps` / `已連線 · 2.5 Gbps` /
    /// `已連接 · 2.5 Gbps` / `Connected · 2.5 Gbps`).
    pub fn format_wired_connected_speed(self, speed_label: &str) -> String {
        let trimmed = speed_label.trim();
        if trimmed.is_empty() {
            return self.strings().cc_connected.to_string();
        }
        match self {
            Self::ZhCn => format!("已连接 · {trimmed}"),
            Self::ZhTw => format!("已連線 · {trimmed}"),
            Self::ZhHk => format!("已連接 · {trimmed}"),
            Self::EnUs => format!("Connected · {trimmed}"),
        }
    }

    /// Formats a multi-device Bluetooth connected count (`已连接 N 台` / `已連線 N 台` /
    /// `已連接 N 部` / `N Connected`).
    pub fn format_bt_connected_count(self, count: usize) -> String {
        match self {
            Self::ZhCn => format!("已连接 {count} 台"),
            Self::ZhTw => format!("已連線 {count} 台"),
            Self::ZhHk => format!("已連接 {count} 部"),
            Self::EnUs => format!("{count} Connected"),
        }
    }

    /// Formats the collapsed notification-group overflow badge (`+N 个通知` / `+N 則通知` /
    /// `+N 個通知` / `+N more notifications`).
    pub fn format_more_notifications(self, extra: usize) -> String {
        match self {
            Self::ZhCn => format!("+{extra} 个通知"),
            Self::ZhTw => format!("+{extra} 則通知"),
            Self::ZhHk => format!("+{extra} 個通知"),
            Self::EnUs => {
                if extra == 1 {
                    "+1 more notification".to_string()
                } else {
                    format!("+{extra} more notifications")
                }
            }
        }
    }
}

/// Formats a localized macOS-style MenuBar clock string (`11月26日 周四 10:31`,
/// `11月26日 週四 10:31`, or `Thu Nov 26  10:31`) from calendar components
/// (`weekday_sun0`: `0 = Sun .. 6 = Sat`).
pub fn format_localized_clock(
    locale: UiLocale,
    month: u32,
    day: u32,
    weekday_sun0: u32,
    hour: u32,
    minute: u32,
) -> String {
    match locale {
        UiLocale::ZhCn => {
            const WEEKDAYS_ZH: [&str; 7] =
                ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
            let wd = WEEKDAYS_ZH[(weekday_sun0 as usize) % 7];
            format!("{month}月{day}日 {wd} {hour:02}:{minute:02}")
        }
        UiLocale::ZhTw | UiLocale::ZhHk => {
            const WEEKDAYS_ZH_TW: [&str; 7] =
                ["週日", "週一", "週二", "週三", "週四", "週五", "週六"];
            let wd = WEEKDAYS_ZH_TW[(weekday_sun0 as usize) % 7];
            format!("{month}月{day}日 {wd} {hour:02}:{minute:02}")
        }
        UiLocale::EnUs => {
            const WEEKDAYS_EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            const MONTHS_EN: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            let wd = WEEKDAYS_EN[(weekday_sun0 as usize) % 7];
            let m_idx = month.saturating_sub(1).min(11) as usize;
            let mon = MONTHS_EN[m_idx];
            format!("{wd} {mon} {day}  {hour:02}:{minute:02}")
        }
    }
}
