use super::UiLocale;

impl UiLocale {
    /// Formats a battery charge/discharge duration in seconds using concise locale units.
    pub fn format_duration(self, secs: u32) -> String {
        let mins = (secs + 30) / 60;
        if mins == 0 {
            return match self {
                Self::ZhCn => "不足 1 分钟".to_string(),
                Self::ZhTw | Self::ZhHk => "不足 1 分鐘".to_string(),
                Self::EnUs => "< 1m".to_string(),
            };
        }
        let h = mins / 60;
        let m = mins % 60;
        match self {
            Self::ZhCn => match (h > 0, m > 0) {
                (true, true) => format!("{h} 小时 {m} 分钟"),
                (true, false) => format!("{h} 小时"),
                _ => format!("{m} 分钟"),
            },
            Self::ZhTw | Self::ZhHk => match (h > 0, m > 0) {
                (true, true) => format!("{h} 小時 {m} 分鐘"),
                (true, false) => format!("{h} 小時"),
                _ => format!("{m} 分鐘"),
            },
            Self::EnUs => match (h > 0, m > 0) {
                (true, true) => format!("{h}h {m}m"),
                (true, false) => format!("{h}h"),
                _ => format!("{m}m"),
            },
        }
    }

    /// Formats a relative file modification timestamp for the Downloads Stack popover.
    pub fn format_relative_file_time(self, timestamp_unix_secs: u64, now_unix_secs: u64) -> String {
        if timestamp_unix_secs == 0 {
            return String::new();
        }
        let delta = now_unix_secs.saturating_sub(timestamp_unix_secs);
        match self {
            Self::ZhCn => {
                if delta < 60 {
                    "刚刚".to_string()
                } else if delta < 3600 {
                    format!("{} 分钟前", delta / 60)
                } else if delta < 86_400 {
                    format!("{} 小时前", delta / 3600)
                } else if delta < 86_400 * 30 {
                    format!("{} 天前", delta / 86_400)
                } else {
                    format!("{} 个月前", (delta / (86_400 * 30)).max(1))
                }
            }
            Self::ZhTw | Self::ZhHk => {
                if delta < 60 {
                    "剛剛".to_string()
                } else if delta < 3600 {
                    format!("{} 分鐘前", delta / 60)
                } else if delta < 86_400 {
                    format!("{} 小時前", delta / 3600)
                } else if delta < 86_400 * 30 {
                    format!("{} 天前", delta / 86_400)
                } else {
                    format!("{} 個月前", (delta / (86_400 * 30)).max(1))
                }
            }
            Self::EnUs => {
                if delta < 60 {
                    "Just now".to_string()
                } else if delta < 3600 {
                    format!("{}m ago", delta / 60)
                } else if delta < 86_400 {
                    format!("{}h ago", delta / 3600)
                } else if delta < 86_400 * 30 {
                    format!("{}d ago", delta / 86_400)
                } else {
                    format!("{}mo ago", (delta / (86_400 * 30)).max(1))
                }
            }
        }
    }

    /// Formats a localized Wi-Fi join failure message when connecting to `profile_name`.
    pub fn format_wifi_join_error(
        self,
        profile_name: &str,
        message: &str,
        deleted_new_profile: bool,
    ) -> String {
        match self {
            Self::ZhCn => {
                if deleted_new_profile {
                    format!("无法加入“{profile_name}”，密码可能不正确")
                } else {
                    format!("无法连接到“{profile_name}”：{message}")
                }
            }
            Self::ZhTw => {
                if deleted_new_profile {
                    format!("無法加入「{profile_name}」，密碼可能不正確")
                } else {
                    format!("無法連線到「{profile_name}」：{message}")
                }
            }
            Self::ZhHk => {
                if deleted_new_profile {
                    format!("無法加入「{profile_name}」，密碼可能不正確")
                } else {
                    format!("無法連接到「{profile_name}」：{message}")
                }
            }
            Self::EnUs => {
                if deleted_new_profile {
                    format!("Could not join \"{profile_name}\". Check the password and try again.")
                } else {
                    format!("Could not join \"{profile_name}\": {message}")
                }
            }
        }
    }

    /// Formats the MenuBar network icon hover tooltip across Wi-Fi and Wired Ethernet states.
    #[allow(clippy::too_many_arguments)]
    pub fn format_menubar_network_tooltip(
        self,
        wifi_connected: bool,
        wifi_ssid: Option<&str>,
        no_internet: bool,
        has_wifi_adapter: bool,
        wifi_radio_on: bool,
        eth_connected: bool,
        eth_speed: Option<&str>,
    ) -> String {
        let s = self.strings();
        let fallback_ssid = s.cc_connected;
        let ssid = wifi_ssid.map(str::trim).filter(|v| !v.is_empty()).unwrap_or(fallback_ssid);
        let radio_off = has_wifi_adapter && !wifi_radio_on;

        match (self, wifi_connected, eth_connected) {
            (Self::ZhCn | Self::ZhTw | Self::ZhHk, true, true) => {
                if let Some(sp) = eth_speed {
                    format!("{}：{ssid} · {} {sp}", wire_wireless_short(self), wired_short(self))
                } else {
                    format!("{}：{ssid} · {}{}", wire_wireless_short(self), wired_short(self), s.cc_connected)
                }
            }
            (Self::ZhCn | Self::ZhTw | Self::ZhHk, true, false) => {
                if no_internet {
                    format!("{}：{ssid}（{}）", s.cc_wireless_network, s.cc_no_internet)
                } else {
                    format!("{}：{ssid}", s.cc_wireless_network)
                }
            }
            (Self::ZhCn | Self::ZhTw | Self::ZhHk, false, true) => {
                if let Some(sp) = eth_speed {
                    format!("{}：{} · {sp}", s.cc_wired_network, s.cc_connected)
                } else {
                    format!("{}：{}", s.cc_wired_network, s.cc_connected)
                }
            }
            (Self::ZhCn | Self::ZhTw | Self::ZhHk, false, false) => {
                if radio_off {
                    format!("{}：{}（{}）", s.cc_network, s.cc_disconnected, wireless_off_short(self))
                } else {
                    format!("{}：{}", s.cc_network, s.cc_disconnected)
                }
            }
            (Self::EnUs, true, true) => {
                if let Some(sp) = eth_speed {
                    format!("Wi-Fi: {ssid} · Wired {sp}")
                } else {
                    format!("Wi-Fi: {ssid} · Wired")
                }
            }
            (Self::EnUs, true, false) => {
                if no_internet {
                    format!("Wi-Fi: {ssid} (No Internet)")
                } else {
                    format!("Wi-Fi: {ssid}")
                }
            }
            (Self::EnUs, false, true) => {
                if let Some(sp) = eth_speed {
                    format!("Wired: Connected · {sp}")
                } else {
                    "Wired: Connected".to_string()
                }
            }
            (Self::EnUs, false, false) => {
                if radio_off {
                    "Network: Not Connected (Wi-Fi Off)".to_string()
                } else {
                    "Network: Not Connected".to_string()
                }
            }
        }
    }
}

const fn wire_wireless_short(locale: UiLocale) -> &'static str {
    match locale {
        UiLocale::ZhCn => "无线",
        UiLocale::ZhTw | UiLocale::ZhHk => "無線",
        UiLocale::EnUs => "Wi-Fi",
    }
}

const fn wired_short(locale: UiLocale) -> &'static str {
    match locale {
        UiLocale::ZhCn => "有线",
        UiLocale::ZhTw | UiLocale::ZhHk => "有線",
        UiLocale::EnUs => "Wired",
    }
}

const fn wireless_off_short(locale: UiLocale) -> &'static str {
    match locale {
        UiLocale::ZhCn => "无线已关闭",
        UiLocale::ZhTw | UiLocale::ZhHk => "無線已關閉",
        UiLocale::EnUs => "Wi-Fi Off",
    }
}
