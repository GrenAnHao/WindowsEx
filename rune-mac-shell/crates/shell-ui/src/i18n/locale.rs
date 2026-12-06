use super::{EN_US_STRINGS, I18nStrings, ZH_CN_STRINGS};

/// Supported UI display locales across MenuBar, Dock, Popovers, Control Center, About This PC,
/// and Spotlight Search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum UiLocale {
    /// Simplified Chinese (`zh-CN`), default locale.
    #[default]
    ZhCn,
    /// English (`en-US`).
    EnUs,
}

impl UiLocale {
    /// Toggles between `ZhCn` and `EnUs`.
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::ZhCn,
        }
    }

    /// Short canonical locale code (`"zh"` or `"en"`).
    #[inline]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh",
            Self::EnUs => "en",
        }
    }

    /// Parses a locale code (`"zh"`, `"zh-CN"`, `"en"`, `"en-US"`, etc.) case-insensitively.
    pub fn from_code(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("zh")
            || trimmed.eq_ignore_ascii_case("zh-cn")
            || trimmed.eq_ignore_ascii_case("zh_cn")
            || trimmed.eq_ignore_ascii_case("cn")
            || trimmed.eq_ignore_ascii_case("chinese")
            || trimmed == "中文"
        {
            Some(Self::ZhCn)
        } else if trimmed.eq_ignore_ascii_case("en")
            || trimmed.eq_ignore_ascii_case("en-us")
            || trimmed.eq_ignore_ascii_case("en_us")
            || trimmed.eq_ignore_ascii_case("english")
        {
            Some(Self::EnUs)
        } else {
            None
        }
    }

    /// Returns the complete static localization table for this locale.
    #[inline]
    pub const fn strings(self) -> &'static I18nStrings {
        match self {
            Self::ZhCn => &ZH_CN_STRINGS,
            Self::EnUs => &EN_US_STRINGS,
        }
    }

    /// Formats the localized Dock Trash / Recycle Bin label (`废纸篓（空）` / `Trash (Empty)` or
    /// `废纸篓（{n} 项）` / `Trash ({n} items)`).
    pub fn trash_label(self, is_empty: bool, item_count: u64) -> String {
        if is_empty || item_count == 0 {
            self.strings().trash_empty.to_string()
        } else {
            match self {
                Self::ZhCn => format!("废纸篓（{item_count} 项）"),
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

    /// Formats an OS build string (`内部版本 26100` / `Build 26100`) for About This PC.
    pub fn format_os_build(self, raw_build: &str) -> String {
        let clean = raw_build
            .trim()
            .strip_prefix("Build ")
            .unwrap_or(raw_build.trim());
        match self {
            Self::ZhCn => format!("内部版本 {clean}"),
            Self::EnUs => format!("Build {clean}"),
        }
    }

    /// Formats a processor core count suffix (`{cpu}（{cores} 核）` / `{cpu} ({cores} cores)`).
    pub fn format_cpu_with_cores(self, cpu_name: &str, logical_cores: u32) -> String {
        match self {
            Self::ZhCn => format!("{}（{logical_cores} 核）", cpu_name.trim()),
            Self::EnUs => format!("{} ({logical_cores} cores)", cpu_name.trim()),
        }
    }

    /// Formats a Window Fan window count badge (`{n} 个窗口` / `1 Window` / `{n} Windows`).
    pub fn format_window_count(self, count: usize) -> String {
        match self {
            Self::ZhCn => format!("{count} 个窗口"),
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
    /// (`刚刚` / `Now`, `5 分钟前` / `5m ago`, `2 小时前` / `2h ago`, `3 天前` / `3d ago`).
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
                Self::EnUs => format!("{mins}m ago"),
            };
        }
        if elapsed < 86_400 {
            let hours = (elapsed / 3600).max(1);
            return match self {
                Self::ZhCn => format!("{hours} 小时前"),
                Self::EnUs => format!("{hours}h ago"),
            };
        }
        let days = (elapsed / 86_400).max(1);
        match self {
            Self::ZhCn => format!("{days} 天前"),
            Self::EnUs => format!("{days}d ago"),
        }
    }

    /// Formats a connected wired Ethernet speed subtitle (`已连接 · 2.5 Gbps` / `Connected · 2.5 Gbps`).
    pub fn format_wired_connected_speed(self, speed_label: &str) -> String {
        let trimmed = speed_label.trim();
        if trimmed.is_empty() {
            return self.strings().cc_connected.to_string();
        }
        match self {
            Self::ZhCn => format!("已连接 · {trimmed}"),
            Self::EnUs => format!("Connected · {trimmed}"),
        }
    }

    /// Formats a multi-device Bluetooth connected count (`已连接 N 台` / `N Connected`).
    pub fn format_bt_connected_count(self, count: usize) -> String {
        match self {
            Self::ZhCn => format!("已连接 {count} 台"),
            Self::EnUs => format!("{count} Connected"),
        }
    }

    /// Formats the collapsed notification-group overflow badge (`+N 个通知` / `+N more notifications`).
    pub fn format_more_notifications(self, extra: usize) -> String {
        match self {
            Self::ZhCn => format!("+{extra} 个通知"),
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

/// Formats a localized macOS-style MenuBar clock string (`11月26日 周四 10:31` or
/// `Thu Nov 26  10:31`) from calendar components (`weekday_sun0`: `0 = Sun .. 6 = Sat`).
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
