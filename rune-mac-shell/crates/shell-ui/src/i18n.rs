//! Full bilingual localization (`zh-CN` <-> `en-US`) for all `shell-ui` surfaces and
//! helper menu/clock/Spotlight strings for `shell-app`.

use crate::popover::PopoverMenuItem;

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

/// Complete typed string table for every UI surface in `shell-ui` and menu/launcher helpers in
/// `shell-app`.
#[derive(Clone, Copy, Debug)]
pub struct I18nStrings {
    // MenuBar
    pub menubar_shell_menu: &'static str,
    pub menubar_desktop: &'static str,
    pub menubar_window: &'static str,
    pub menubar_workspace: &'static str,
    pub menubar_network: &'static str,
    pub menubar_volume: &'static str,
    pub menubar_control_center: &'static str,
    pub menubar_clock: &'static str,
    pub menubar_tray_expand: &'static str,
    pub menubar_tray_collapse: &'static str,

    // Control Center
    pub cc_network: &'static str,
    pub cc_wired_network: &'static str,
    pub cc_wireless_network: &'static str,
    pub cc_settings: &'static str,
    pub cc_ethernet: &'static str,
    pub cc_connected: &'static str,
    pub cc_disconnected: &'static str,
    pub cc_unplugged: &'static str,
    pub cc_disabled: &'static str,
    pub cc_no_internet: &'static str,
    pub cc_no_wifi_adapter: &'static str,
    pub cc_no_wifi_adapter_detail: &'static str,
    pub cc_tun_proxy_active: &'static str,
    pub cc_copy_ip: &'static str,
    pub cc_copied: &'static str,
    pub cc_ipv4: &'static str,
    pub cc_gateway: &'static str,
    pub cc_dns: &'static str,
    pub cc_dhcp: &'static str,
    pub cc_static_ip: &'static str,
    pub cc_no_wired_adapter: &'static str,
    pub cc_wired_admin_hint: &'static str,
    pub cc_open_ethernet_settings: &'static str,
    pub cc_open_wifi_settings: &'static str,
    pub cc_open_bluetooth_settings: &'static str,
    pub cc_open_sound_settings: &'static str,
    pub cc_known_networks: &'static str,
    pub cc_other_networks: &'static str,
    pub cc_scanning: &'static str,
    pub cc_connecting: &'static str,
    pub cc_disconnect: &'static str,
    pub cc_connect: &'static str,
    pub cc_join: &'static str,
    pub cc_cancel: &'static str,
    pub cc_password_placeholder: &'static str,
    pub cc_wifi_off_hint: &'static str,
    pub cc_no_wifi_networks: &'static str,
    pub cc_my_devices: &'static str,
    pub cc_other_devices: &'static str,
    pub cc_bt_off_hint: &'static str,
    pub cc_bt_no_paired: &'static str,
    pub cc_bt_no_nearby: &'static str,
    pub cc_bt_pair: &'static str,
    pub cc_bt_pairing: &'static str,
    pub cc_bt_not_connected: &'static str,
    pub cc_bluetooth: &'static str,
    pub cc_bluetooth_on: &'static str,
    pub cc_bluetooth_off: &'static str,
    pub cc_bluetooth_unavailable: &'static str,
    pub cc_autohide: &'static str,
    pub cc_on: &'static str,
    pub cc_off: &'static str,
    pub cc_desktop_icons: &'static str,
    pub cc_visible: &'static str,
    pub cc_hidden: &'static str,
    pub cc_display: &'static str,
    pub cc_wifi_off: &'static str,
    pub cc_sound: &'static str,
    pub cc_output_devices: &'static str,
    pub cc_no_output_devices: &'static str,
    pub cc_muted: &'static str,
    pub cc_mute: &'static str,
    pub cc_unmute: &'static str,
    pub cc_not_playing: &'static str,
    pub cc_media_subtitle: &'static str,
    pub cc_prev_track: &'static str,
    pub cc_play: &'static str,
    pub cc_pause: &'static str,
    pub cc_next_track: &'static str,
    pub cc_cpu: &'static str,
    pub cc_mem: &'static str,
    pub cc_reduce_motion: &'static str,
    pub cc_do_not_disturb: &'static str,
    pub cc_night_light: &'static str,
    pub cc_energy_saver: &'static str,

    // Notification Center
    pub nc_title: &'static str,
    pub nc_clear_all: &'static str,
    pub nc_empty_title: &'static str,
    pub nc_empty_dnd_title: &'static str,
    pub nc_empty_hint: &'static str,
    pub nc_open_settings: &'static str,
    pub nc_dismiss: &'static str,
    pub nc_dismiss_group: &'static str,
    pub nc_collapse_group: &'static str,
    pub nc_just_now: &'static str,

    // Volume HUD
    pub hud_volume: &'static str,
    pub hud_muted: &'static str,

    // About This PC
    pub about_title: &'static str,
    pub about_system: &'static str,
    pub about_processor: &'static str,
    pub about_memory: &'static str,
    pub about_graphics: &'static str,
    pub about_done: &'static str,

    // Dock & Trash
    pub trash_empty: &'static str,
    pub dock_downloads_label: &'static str,
    pub downloads_empty: &'static str,
    pub downloads_unreachable: &'static str,
    pub menu_open_in_explorer: &'static str,
    pub menu_open_downloads: &'static str,
    pub menu_show_downloads_stack: &'static str,
    pub menu_show_recents: &'static str,
    pub menu_remove_from_recents: &'static str,
    pub menu_clear_recents: &'static str,
    pub menu_squircle_icon_tiles: &'static str,
    pub menu_change_icon: &'static str,
    pub menu_reset_icon: &'static str,
    pub menu_dock_size_header: &'static str,
    pub menu_dock_size_small: &'static str,
    pub menu_dock_size_medium: &'static str,
    pub menu_dock_size_large: &'static str,
    pub menu_dock_size_xlarge: &'static str,
    pub menu_dock_magnify_header: &'static str,
    pub menu_dock_magnify_off: &'static str,
    pub menu_dock_magnify_subtle: &'static str,
    pub menu_dock_magnify_default: &'static str,
    pub menu_dock_magnify_strong: &'static str,

    // Spotlight
    pub spotlight_label: &'static str,
    pub spotlight_placeholder: &'static str,
    pub spotlight_copy_hint: &'static str,
    pub spotlight_kind_app: &'static str,
    pub spotlight_kind_window: &'static str,
    pub spotlight_kind_command: &'static str,
    pub spotlight_kind_calculator: &'static str,

    // Dropdown & Context Menus (shared with `shell-app`)
    pub menu_about_pc: &'static str,
    pub menu_system_info: &'static str,
    pub menu_system_settings: &'static str,
    pub menu_task_manager: &'static str,
    pub menu_file_explorer: &'static str,
    pub menu_terminal: &'static str,
    pub menu_terminal_admin: &'static str,
    pub menu_system_tools: &'static str,
    pub menu_installed_apps: &'static str,
    pub menu_power_options: &'static str,
    pub menu_system_about: &'static str,
    pub menu_network_connections: &'static str,
    pub menu_network_adapters: &'static str,
    pub menu_device_manager: &'static str,
    pub menu_disk_management: &'static str,
    pub menu_event_viewer: &'static str,
    pub menu_computer_management: &'static str,
    pub menu_search: &'static str,
    pub menu_windows_search: &'static str,
    pub menu_run: &'static str,
    pub menu_show_desktop: &'static str,
    pub menu_dock_autohide: &'static str,
    pub menu_lock_screen: &'static str,
    pub menu_lock_screen_direct: &'static str,
    pub menu_power_or_sign_out: &'static str,
    pub menu_sleep: &'static str,
    pub menu_sleep_direct: &'static str,
    pub menu_restart: &'static str,
    pub menu_shutdown: &'static str,
    pub menu_sign_out: &'static str,
    pub menu_quit_shell: &'static str,

    pub menu_tile_left: &'static str,
    pub menu_tile_right: &'static str,
    pub menu_center_75: &'static str,
    pub menu_maximize: &'static str,
    pub menu_minimize: &'static str,
    pub menu_minimize_all_windows: &'static str,
    pub menu_always_on_top: &'static str,
    pub menu_close_window: &'static str,
    pub menu_force_quit_process: &'static str,

    pub menu_spotlight_search: &'static str,
    pub menu_show_desktop_icons: &'static str,

    pub menu_open_windows_header: &'static str,
    pub menu_show_main_window: &'static str,
    pub menu_new_window: &'static str,
    pub menu_hide: &'static str,
    pub menu_show: &'static str,
    pub menu_hide_others: &'static str,
    pub menu_remove_from_dock: &'static str,
    pub menu_keep_in_dock: &'static str,
    pub menu_show_in_explorer: &'static str,
    pub menu_close_all_windows: &'static str,
    pub menu_quit: &'static str,
    pub menu_force_quit: &'static str,

    pub menu_open_trash: &'static str,
    pub menu_empty_trash: &'static str,

    // Batch 3 (P2): Window Fan, Apps Launcher & Multi-Monitor Docks
    pub window_fan_active: &'static str,
    pub window_fan_minimized: &'static str,
    pub window_fan_untitled: &'static str,
    pub dock_apps_label: &'static str,
    pub apps_launcher_title: &'static str,
    pub apps_search_placeholder: &'static str,
    pub apps_recent_header: &'static str,
    pub apps_all_header: &'static str,
    pub apps_empty_search: &'static str,
    pub apps_empty_category: &'static str,
    pub apps_pin_to_dock: &'static str,
    pub apps_unpin_from_dock: &'static str,
    pub apps_pinned_badge: &'static str,
    pub apps_cat_all: &'static str,
    pub apps_cat_productivity: &'static str,
    pub apps_cat_utilities: &'static str,
    pub apps_cat_developer: &'static str,
    pub apps_cat_media: &'static str,
    pub apps_cat_social: &'static str,
    pub apps_cat_games: &'static str,
    pub apps_cat_system: &'static str,
    pub menu_open_apps_launcher: &'static str,
    pub menu_show_apps_launcher: &'static str,
    pub menu_secondary_docks: &'static str,
}

/// Static Simplified Chinese (`zh-CN`) UI strings.
pub static ZH_CN_STRINGS: I18nStrings = I18nStrings {
    menubar_shell_menu: "系统菜单",
    menubar_desktop: "桌面",
    menubar_window: "窗口",
    menubar_workspace: "工作区",
    menubar_network: "网络",
    menubar_volume: "音量",
    menubar_control_center: "控制中心",
    menubar_clock: "时钟",
    menubar_tray_expand: "展开系统托盘",
    menubar_tray_collapse: "收起系统托盘",

    cc_network: "网络",
    cc_wired_network: "有线网络",
    cc_wireless_network: "无线网络",
    cc_settings: "系统设置",
    cc_ethernet: "以太网",
    cc_connected: "已连接",
    cc_disconnected: "未连接",
    cc_unplugged: "未插网线",
    cc_disabled: "已禁用",
    cc_no_internet: "无互联网",
    cc_no_wifi_adapter: "无无线网卡",
    cc_no_wifi_adapter_detail: "此电脑未安装 WLAN 无线网卡",
    cc_tun_proxy_active: "TUN 代理运行中",
    cc_copy_ip: "复制 IP",
    cc_copied: "已复制",
    cc_ipv4: "IPv4 地址",
    cc_gateway: "默认网关",
    cc_dns: "DNS",
    cc_dhcp: "DHCP",
    cc_static_ip: "静态",
    cc_no_wired_adapter: "未检测到物理有线网卡",
    cc_wired_admin_hint: "切换物理有线网卡需要管理员权限，可在下方适配器设置中操作",
    cc_open_ethernet_settings: "以太网与适配器设置…",
    cc_open_wifi_settings: "更多无线网络设置…",
    cc_open_bluetooth_settings: "更多蓝牙设置…",
    cc_open_sound_settings: "更多声音设置…",
    cc_known_networks: "当前连接 / 已知网络",
    cc_other_networks: "其他网络",
    cc_scanning: "正在扫描…",
    cc_connecting: "正在连接…",
    cc_disconnect: "断开",
    cc_connect: "连接",
    cc_join: "加入",
    cc_cancel: "取消",
    cc_password_placeholder: "输入无线网络密码",
    cc_wifi_off_hint: "打开无线网络以查看附近的 WLAN 热点",
    cc_no_wifi_networks: "附近未发现可用无线网络",
    cc_my_devices: "我的设备",
    cc_other_devices: "其他设备",
    cc_bt_off_hint: "打开蓝牙以连接已配对或附近的设备",
    cc_bt_no_paired: "暂无已配对设备",
    cc_bt_no_nearby: "附近未发现可配对设备",
    cc_bt_pair: "配对",
    cc_bt_pairing: "正在配对…",
    cc_bt_not_connected: "未连接",
    cc_bluetooth: "蓝牙",
    cc_bluetooth_on: "已开启",
    cc_bluetooth_off: "已关闭",
    cc_bluetooth_unavailable: "不可用",
    cc_autohide: "自动隐藏",
    cc_on: "开启",
    cc_off: "关闭",
    cc_desktop_icons: "桌面图标",
    cc_visible: "显示",
    cc_hidden: "隐藏",
    cc_display: "显示器",
    cc_wifi_off: "未连接",
    cc_sound: "声音",
    cc_output_devices: "输出设备",
    cc_no_output_devices: "无可用输出设备",
    cc_muted: "已静音",
    cc_mute: "静音",
    cc_unmute: "取消静音",
    cc_not_playing: "未在播放",
    cc_media_subtitle: "选择媒体应用播放",
    cc_prev_track: "上一曲",
    cc_play: "播放",
    cc_pause: "暂停",
    cc_next_track: "下一曲",
    cc_cpu: "处理器",
    cc_mem: "内存",
    cc_reduce_motion: "减弱动态效果",
    cc_do_not_disturb: "勿扰模式",
    cc_night_light: "夜览",
    cc_energy_saver: "节能模式",

    nc_title: "通知",
    nc_clear_all: "全部清除",
    nc_empty_title: "没有新通知",
    nc_empty_dnd_title: "勿扰模式已开启",
    nc_empty_hint: "来自应用与系统的提醒会显示在这里",
    nc_open_settings: "通知设置…",
    nc_dismiss: "清除通知",
    nc_dismiss_group: "清除此应用通知",
    nc_collapse_group: "收起",
    nc_just_now: "刚刚",

    hud_volume: "音量",
    hud_muted: "静音",

    about_title: "关于本机",
    about_system: "操作系统",
    about_processor: "处理器",
    about_memory: "内存",
    about_graphics: "图形卡",
    about_done: "完成",

    trash_empty: "废纸篓（空）",
    dock_downloads_label: "下载",
    downloads_empty: "文件夹为空",
    downloads_unreachable: "无法访问该文件夹",
    menu_open_in_explorer: "在资源管理器中打开",
    menu_open_downloads: "打开下载",
    menu_show_downloads_stack: "显示下载栈",
    menu_show_recents: "显示最近使用的应用",
    menu_remove_from_recents: "从最近使用中移除",
    menu_clear_recents: "清除最近使用",
    menu_squircle_icon_tiles: "超椭圆图标底板",
    menu_change_icon: "更改图标…",
    menu_reset_icon: "恢复默认图标",
    menu_dock_size_header: "程序坞图标大小",
    menu_dock_size_small: "小 (36 DIP)",
    menu_dock_size_medium: "中 (44 DIP)",
    menu_dock_size_large: "大 (56 DIP)",
    menu_dock_size_xlarge: "超大 (68 DIP)",
    menu_dock_magnify_header: "程序坞放大倍率",
    menu_dock_magnify_off: "关闭 (1.0x)",
    menu_dock_magnify_subtle: "轻度 (1.25x)",
    menu_dock_magnify_default: "标准 (1.48x)",
    menu_dock_magnify_strong: "强烈 (1.80x)",

    spotlight_label: "聚焦搜索",
    spotlight_placeholder: "聚焦搜索应用、窗口或计算...",
    spotlight_copy_hint: "按 Enter 复制",
    spotlight_kind_app: "应用程序",
    spotlight_kind_window: "打开的窗口",
    spotlight_kind_command: "系统命令",
    spotlight_kind_calculator: "计算器",

    menu_about_pc: "关于本机",
    menu_system_info: "系统信息…",
    menu_system_settings: "系统设置…",
    menu_task_manager: "任务管理器",
    menu_file_explorer: "文件资源管理器",
    menu_terminal: "终端",
    menu_terminal_admin: "终端 (管理员)",
    menu_system_tools: "系统工具",
    menu_installed_apps: "安装的应用",
    menu_power_options: "电源选项",
    menu_system_about: "系统",
    menu_network_connections: "网络连接",
    menu_network_adapters: "网络适配器…",
    menu_device_manager: "设备管理器",
    menu_disk_management: "磁盘管理",
    menu_event_viewer: "事件查看器",
    menu_computer_management: "计算机管理",
    menu_search: "搜索…",
    menu_windows_search: "Windows 搜索",
    menu_run: "运行…",
    menu_show_desktop: "显示桌面",
    menu_dock_autohide: "自动隐藏程序坞",
    menu_lock_screen: "锁定屏幕",
    menu_lock_screen_direct: "锁定屏幕",
    menu_power_or_sign_out: "关机或注销",
    menu_sleep: "睡眠",
    menu_sleep_direct: "睡眠",
    menu_restart: "重启",
    menu_shutdown: "关机",
    menu_sign_out: "退出登录",
    menu_quit_shell: "退出 Rune Shell",

    menu_tile_left: "移至左侧分屏",
    menu_tile_right: "移至右侧分屏",
    menu_center_75: "居中缩放 75%",
    menu_maximize: "最大化",
    menu_minimize: "最小化",
    menu_minimize_all_windows: "最小化全部窗口",
    menu_always_on_top: "置顶窗口",
    menu_close_window: "关闭窗口",
    menu_force_quit_process: "强制退出进程...",

    menu_spotlight_search: "聚焦搜索...",
    menu_show_desktop_icons: "显示桌面图标",

    menu_open_windows_header: "已打开的窗口",
    menu_show_main_window: "显示主窗口",
    menu_new_window: "打开新窗口",
    menu_hide: "隐藏",
    menu_show: "显示",
    menu_hide_others: "隐藏其他",
    menu_remove_from_dock: "从程序坞中移除",
    menu_keep_in_dock: "在程序坞中保留",
    menu_show_in_explorer: "在文件资源管理器中显示",
    menu_close_all_windows: "关闭全部窗口",
    menu_quit: "退出",
    menu_force_quit: "强制退出",

    menu_open_trash: "打开废纸篓",
    menu_empty_trash: "清倒废纸篓",

    window_fan_active: "当前",
    window_fan_minimized: "已最小化",
    window_fan_untitled: "无标题窗口",
    dock_apps_label: "应用程序",
    apps_launcher_title: "应用程序",
    apps_search_placeholder: "搜索应用或拼音首字母…",
    apps_recent_header: "最近启动",
    apps_all_header: "全部应用",
    apps_empty_search: "未找到匹配的应用",
    apps_empty_category: "该分类下暂无应用",
    apps_pin_to_dock: "固定到程序坞",
    apps_unpin_from_dock: "从程序坞取消固定",
    apps_pinned_badge: "已固定",
    apps_cat_all: "全部",
    apps_cat_productivity: "效率办公",
    apps_cat_utilities: "实用工具",
    apps_cat_developer: "开发工具",
    apps_cat_media: "影音娱乐",
    apps_cat_social: "社交通讯",
    apps_cat_games: "游戏",
    apps_cat_system: "系统设置",
    menu_open_apps_launcher: "打开应用程序",
    menu_show_apps_launcher: "显示应用程序图标",
    menu_secondary_docks: "显示器跨屏跟随程序坞",
};

/// Static English (`en-US`) UI strings.
pub static EN_US_STRINGS: I18nStrings = I18nStrings {
    menubar_shell_menu: "Shell Menu",
    menubar_desktop: "Desktop",
    menubar_window: "Window",
    menubar_workspace: "Workspace",
    menubar_network: "Network",
    menubar_volume: "Volume",
    menubar_control_center: "Control Center",
    menubar_clock: "Clock",
    menubar_tray_expand: "Expand System Tray",
    menubar_tray_collapse: "Collapse System Tray",

    cc_network: "Network",
    cc_wired_network: "Wired",
    cc_wireless_network: "Wi-Fi",
    cc_settings: "Settings",
    cc_ethernet: "Ethernet",
    cc_connected: "Connected",
    cc_disconnected: "Not Connected",
    cc_unplugged: "Unplugged",
    cc_disabled: "Disabled",
    cc_no_internet: "No Internet",
    cc_no_wifi_adapter: "No Wi-Fi Adapter",
    cc_no_wifi_adapter_detail: "No WLAN adapter is installed on this PC",
    cc_tun_proxy_active: "TUN Proxy Active",
    cc_copy_ip: "Copy IP",
    cc_copied: "Copied",
    cc_ipv4: "IPv4 Address",
    cc_gateway: "Router",
    cc_dns: "DNS",
    cc_dhcp: "DHCP",
    cc_static_ip: "Static",
    cc_no_wired_adapter: "No physical Ethernet adapter found",
    cc_wired_admin_hint: "Administrator permission is needed to toggle Ethernet; open Adapter Settings below",
    cc_open_ethernet_settings: "Ethernet & Adapter Settings…",
    cc_open_wifi_settings: "More Wi-Fi Settings…",
    cc_open_bluetooth_settings: "More Bluetooth Settings…",
    cc_open_sound_settings: "More Sound Settings…",
    cc_known_networks: "Current & Known Networks",
    cc_other_networks: "Other Networks",
    cc_scanning: "Scanning…",
    cc_connecting: "Connecting…",
    cc_disconnect: "Disconnect",
    cc_connect: "Connect",
    cc_join: "Join",
    cc_cancel: "Cancel",
    cc_password_placeholder: "Enter Wi-Fi password",
    cc_wifi_off_hint: "Turn on Wi-Fi to see nearby wireless networks",
    cc_no_wifi_networks: "No nearby wireless networks found",
    cc_my_devices: "My Devices",
    cc_other_devices: "Other Devices",
    cc_bt_off_hint: "Turn on Bluetooth to connect paired or nearby devices",
    cc_bt_no_paired: "No paired devices",
    cc_bt_no_nearby: "No nearby devices found",
    cc_bt_pair: "Pair",
    cc_bt_pairing: "Pairing…",
    cc_bt_not_connected: "Not Connected",
    cc_bluetooth: "Bluetooth",
    cc_bluetooth_on: "On",
    cc_bluetooth_off: "Off",
    cc_bluetooth_unavailable: "Unavailable",
    cc_autohide: "Auto-Hide",
    cc_on: "On",
    cc_off: "Off",
    cc_desktop_icons: "Desktop",
    cc_visible: "Visible",
    cc_hidden: "Hidden",
    cc_display: "Display",
    cc_wifi_off: "Off",
    cc_sound: "Sound",
    cc_output_devices: "Output",
    cc_no_output_devices: "No Output Devices",
    cc_muted: "Muted",
    cc_mute: "Mute",
    cc_unmute: "Unmute",
    cc_not_playing: "Not Playing",
    cc_media_subtitle: "Play media in any app",
    cc_prev_track: "Previous Track",
    cc_play: "Play",
    cc_pause: "Pause",
    cc_next_track: "Next Track",
    cc_cpu: "CPU",
    cc_mem: "MEM",
    cc_reduce_motion: "Reduce Motion",
    cc_do_not_disturb: "Do Not Disturb",
    cc_night_light: "Night Shift",
    cc_energy_saver: "Low Power",

    nc_title: "Notifications",
    nc_clear_all: "Clear All",
    nc_empty_title: "No New Notifications",
    nc_empty_dnd_title: "Do Not Disturb Is On",
    nc_empty_hint: "Alerts from apps and Windows appear here",
    nc_open_settings: "Notification Settings…",
    nc_dismiss: "Dismiss Notification",
    nc_dismiss_group: "Clear App Notifications",
    nc_collapse_group: "Show Less",
    nc_just_now: "Now",

    hud_volume: "Volume",
    hud_muted: "Muted",

    about_title: "About This PC",
    about_system: "System",
    about_processor: "Processor",
    about_memory: "Memory",
    about_graphics: "Graphics",
    about_done: "Done",

    trash_empty: "Trash (Empty)",
    dock_downloads_label: "Downloads",
    downloads_empty: "Folder is empty",
    downloads_unreachable: "Folder is unavailable",
    menu_open_in_explorer: "Open in Explorer",
    menu_open_downloads: "Open Downloads",
    menu_show_downloads_stack: "Show Downloads Stack",
    menu_show_recents: "Show Recent Apps",
    menu_remove_from_recents: "Remove from Recents",
    menu_clear_recents: "Clear Recent Apps",
    menu_squircle_icon_tiles: "Squircle Icon Tiles",
    menu_change_icon: "Change Icon…",
    menu_reset_icon: "Reset Icon",
    menu_dock_size_header: "Dock Icon Size",
    menu_dock_size_small: "Small (36 DIP)",
    menu_dock_size_medium: "Medium (44 DIP)",
    menu_dock_size_large: "Large (56 DIP)",
    menu_dock_size_xlarge: "Extra Large (68 DIP)",
    menu_dock_magnify_header: "Dock Magnification",
    menu_dock_magnify_off: "Off (1.0x)",
    menu_dock_magnify_subtle: "Subtle (1.25x)",
    menu_dock_magnify_default: "Default (1.48x)",
    menu_dock_magnify_strong: "Strong (1.80x)",

    spotlight_label: "Spotlight Search",
    spotlight_placeholder: "Spotlight Search...",
    spotlight_copy_hint: "Enter to copy",
    spotlight_kind_app: "Application",
    spotlight_kind_window: "Open Window",
    spotlight_kind_command: "Command",
    spotlight_kind_calculator: "Calculator",

    menu_about_pc: "About This PC",
    menu_system_info: "System Information…",
    menu_system_settings: "System Settings…",
    menu_task_manager: "Task Manager",
    menu_file_explorer: "File Explorer",
    menu_terminal: "Terminal",
    menu_terminal_admin: "Terminal (Admin)",
    menu_system_tools: "System Tools",
    menu_installed_apps: "Installed Apps",
    menu_power_options: "Power Options",
    menu_system_about: "System",
    menu_network_connections: "Network Connections",
    menu_network_adapters: "Network Adapters…",
    menu_device_manager: "Device Manager",
    menu_disk_management: "Disk Management",
    menu_event_viewer: "Event Viewer",
    menu_computer_management: "Computer Management",
    menu_search: "Search…",
    menu_windows_search: "Windows Search",
    menu_run: "Run…",
    menu_show_desktop: "Show Desktop",
    menu_dock_autohide: "Dock Auto-Hide",
    menu_lock_screen: "Lock Screen",
    menu_lock_screen_direct: "Lock Screen",
    menu_power_or_sign_out: "Shut Down or Sign Out",
    menu_sleep: "Sleep",
    menu_sleep_direct: "Sleep",
    menu_restart: "Restart",
    menu_shutdown: "Shut Down",
    menu_sign_out: "Sign Out",
    menu_quit_shell: "Quit Rune Shell",

    menu_tile_left: "Tile Left Half",
    menu_tile_right: "Tile Right Half",
    menu_center_75: "Center 75%",
    menu_maximize: "Maximize",
    menu_minimize: "Minimize",
    menu_minimize_all_windows: "Minimize All Windows",
    menu_always_on_top: "Always on Top",
    menu_close_window: "Close Window",
    menu_force_quit_process: "Force Quit Process...",

    menu_spotlight_search: "Spotlight Search...",
    menu_show_desktop_icons: "Show Desktop Icons",

    menu_open_windows_header: "Open Windows",
    menu_show_main_window: "Show Main Window",
    menu_new_window: "New Window",
    menu_hide: "Hide",
    menu_show: "Show",
    menu_hide_others: "Hide Others",
    menu_remove_from_dock: "Remove from Dock",
    menu_keep_in_dock: "Keep in Dock",
    menu_show_in_explorer: "Show in File Explorer",
    menu_close_all_windows: "Close All Windows",
    menu_quit: "Quit",
    menu_force_quit: "Force Quit",

    menu_open_trash: "Open Trash",
    menu_empty_trash: "Empty Trash",

    window_fan_active: "Active",
    window_fan_minimized: "Minimized",
    window_fan_untitled: "Untitled Window",
    dock_apps_label: "Apps",
    apps_launcher_title: "Apps",
    apps_search_placeholder: "Search apps…",
    apps_recent_header: "Recently Launched",
    apps_all_header: "All Applications",
    apps_empty_search: "No matching applications",
    apps_empty_category: "No applications in this category",
    apps_pin_to_dock: "Pin to Dock",
    apps_unpin_from_dock: "Unpin from Dock",
    apps_pinned_badge: "Pinned",
    apps_cat_all: "All",
    apps_cat_productivity: "Productivity",
    apps_cat_utilities: "Utilities",
    apps_cat_developer: "Developer",
    apps_cat_media: "Media",
    apps_cat_social: "Social",
    apps_cat_games: "Games",
    apps_cat_system: "System",
    menu_open_apps_launcher: "Open Apps",
    menu_show_apps_launcher: "Show Apps Icon",
    menu_secondary_docks: "Dock Follows Active Display",
};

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

/// Builds localized Apple/Shell dropdown menu items covering every Windows `Win+X` Quick Link
/// capability alongside Rune Shell controls, with `search_hotkey` displayed beside `Search…`.
pub fn build_apple_menu_items_with_search_hotkey(
    locale: UiLocale,
    dock_auto_hide: bool,
    search_hotkey: &str,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    let system_tools = vec![
        PopoverMenuItem::action("apple:installed_apps", s.menu_installed_apps),
        PopoverMenuItem::action("apple:power_options", s.menu_power_options),
        PopoverMenuItem::action("apple:system_about", s.menu_system_about),
        PopoverMenuItem::action("apple:network_connections", s.menu_network_connections)
            .alt("apple:network_adapters", s.menu_network_adapters),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:device_manager", s.menu_device_manager),
        PopoverMenuItem::action("apple:disk_management", s.menu_disk_management),
        PopoverMenuItem::action("apple:event_viewer", s.menu_event_viewer),
        PopoverMenuItem::action("apple:computer_management", s.menu_computer_management),
    ];
    let power_submenu = vec![
        PopoverMenuItem::action("apple:sleep", s.menu_sleep)
            .alt("apple:sleep_direct", s.menu_sleep_direct),
        PopoverMenuItem::action("apple:restart", s.menu_restart)
            .alt("apple:restart_direct", s.menu_restart),
        PopoverMenuItem::action("apple:shutdown", s.menu_shutdown)
            .alt("apple:shutdown_direct", s.menu_shutdown),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:sign_out", s.menu_sign_out)
            .alt("apple:sign_out_direct", s.menu_sign_out),
    ];
    let mut search_item = PopoverMenuItem::action("apple:search", s.menu_search)
        .alt("apple:win_search", s.menu_windows_search);
    if !search_hotkey.trim().is_empty() {
        search_item = search_item.shortcut(search_hotkey);
    }
    vec![
        PopoverMenuItem::action("apple:about", s.menu_about_pc)
            .alt("apple:system_info", s.menu_system_info),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:settings", s.menu_system_settings).shortcut("Win+I"),
        PopoverMenuItem::action("apple:taskmgr", s.menu_task_manager)
            .shortcut("Ctrl+Shift+Esc"),
        PopoverMenuItem::action("apple:explorer", s.menu_file_explorer).shortcut("Win+E"),
        PopoverMenuItem::action("apple:terminal", s.menu_terminal),
        PopoverMenuItem::action("apple:terminal_admin", s.menu_terminal_admin),
        PopoverMenuItem::submenu("apple:sub:system_tools", s.menu_system_tools, system_tools),
        PopoverMenuItem::Separator,
        search_item,
        PopoverMenuItem::action("apple:run", s.menu_run).shortcut("Win+R"),
        PopoverMenuItem::action("apple:desktop", s.menu_show_desktop).shortcut("Win+D"),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:lock", s.menu_lock_screen)
            .shortcut("Win+L")
            .alt("apple:lock_direct", s.menu_lock_screen_direct),
        PopoverMenuItem::submenu(
            "apple:sub:power",
            s.menu_power_or_sign_out,
            power_submenu,
        ),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apple:quit", s.menu_quit_shell)
            .shortcut("Ctrl+Alt+Shift+Q")
            .destructive(true),
    ]
}

/// Builds localized Apple/Shell dropdown menu items using `shell-app`'s canonical action IDs,
/// with embedded `Option/Alt` alternate labels (`System Information…`, direct Lock/Sleep) and
/// cascading `System Tools` / `Shut Down or Sign Out` Win+X submenus.
pub fn build_apple_menu_items(locale: UiLocale, dock_auto_hide: bool) -> Vec<PopoverMenuItem> {
    build_apple_menu_items_with_search_hotkey(locale, dock_auto_hide, "Alt+Space")
}

/// Builds localized `Window` dropdown menu items using `shell-app`'s canonical action IDs,
/// with embedded `Option/Alt` alternates (`Minimize All Windows`, `Close All Windows`).
pub fn build_window_menu_items(
    locale: UiLocale,
    has_target: bool,
    topmost: bool,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("win:tile_left", s.menu_tile_left).enabled(has_target),
        PopoverMenuItem::action("win:tile_right", s.menu_tile_right).enabled(has_target),
        PopoverMenuItem::action("win:center_75", s.menu_center_75).enabled(has_target),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("win:maximize", s.menu_maximize).enabled(has_target),
        PopoverMenuItem::action("win:minimize", s.menu_minimize)
            .enabled(has_target)
            .alt("win:minimize_all", s.menu_minimize_all_windows),
        PopoverMenuItem::action("win:topmost", s.menu_always_on_top)
            .checked(topmost)
            .enabled(has_target),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("win:close", s.menu_close_window)
            .shortcut("Alt+F4")
            .enabled(has_target)
            .alt("win:close_all", s.menu_close_all_windows),
        PopoverMenuItem::action("win:force_quit", s.menu_force_quit_process)
            .destructive(true)
            .enabled(has_target),
    ]
}

/// Builds localized `Workspace` dropdown menu items using `shell-app`'s canonical action IDs.
pub fn build_workspace_menu_items(
    locale: UiLocale,
    hotkey_label: &str,
    dock_auto_hide: bool,
    desktop_icons_visible: bool,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("ws:spotlight", s.menu_spotlight_search).shortcut(hotkey_label),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("ws:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::action("ws:desktop_icons", s.menu_show_desktop_icons)
            .checked(desktop_icons_visible),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("ws:taskmgr", s.menu_task_manager),
        PopoverMenuItem::action("ws:settings", s.menu_system_settings),
    ]
}

/// Builds localized Dock Trash / Recycle Bin context menu `(title, items)` using `shell-app`'s
/// canonical action IDs (`trash:open`, `trash:empty`).
pub fn build_trash_menu(
    locale: UiLocale,
    is_empty: bool,
    item_count: u64,
) -> (String, Vec<PopoverMenuItem>) {
    let s = locale.strings();
    let title = locale.trash_label(is_empty, item_count);
    let items = vec![
        PopoverMenuItem::action("trash:open", s.menu_open_trash),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("trash:empty", s.menu_empty_trash)
            .destructive(true)
            .enabled(!is_empty && item_count > 0),
    ];
    (title, items)
}

/// Builds localized Dock Downloads Stack context menu `(title, items)` with canonical action IDs
/// (`downloads:open`, `downloads:remove`).
pub fn build_downloads_stack_menu(locale: UiLocale) -> (String, Vec<PopoverMenuItem>) {
    let s = locale.strings();
    let title = s.dock_downloads_label.to_string();
    let items = vec![
        PopoverMenuItem::action("downloads:open", s.menu_open_downloads),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("downloads:remove", s.menu_remove_from_dock),
    ];
    (title, items)
}

/// Builds localized Dock blank-area preferences context menu covering Auto-Hide, Recent Apps,
/// Downloads Stack, Squircle Icon Tiles, and Icon Size / Magnification presets.
pub fn build_dock_settings_menu(
    locale: UiLocale,
    dock_auto_hide: bool,
    show_recents: bool,
    downloads_stack: bool,
    icon_tiles: bool,
    icon_size_dip: u32,
    magnify_percent: u32,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("dock_cfg:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::action("dock_cfg:show_recents", s.menu_show_recents).checked(show_recents),
        PopoverMenuItem::action("dock_cfg:downloads_stack", s.menu_show_downloads_stack)
            .checked(downloads_stack),
        PopoverMenuItem::action("dock_cfg:icon_tiles", s.menu_squircle_icon_tiles)
            .checked(icon_tiles),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_size_header.to_string()),
        PopoverMenuItem::action("dock_cfg:size:36", s.menu_dock_size_small)
            .checked(icon_size_dip <= 38),
        PopoverMenuItem::action("dock_cfg:size:44", s.menu_dock_size_medium)
            .checked((39..=50).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:56", s.menu_dock_size_large)
            .checked((51..=62).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:68", s.menu_dock_size_xlarge)
            .checked(icon_size_dip >= 63),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_magnify_header.to_string()),
        PopoverMenuItem::action("dock_cfg:magnify:100", s.menu_dock_magnify_off)
            .checked(magnify_percent <= 105),
        PopoverMenuItem::action("dock_cfg:magnify:125", s.menu_dock_magnify_subtle)
            .checked((106..=136).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:148", s.menu_dock_magnify_default)
            .checked((137..=164).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:180", s.menu_dock_magnify_strong)
            .checked(magnify_percent >= 165),
    ]
}

/// Builds localized context menu `(title, items)` for the virtual `rune:apps` Dock icon
/// (`apps:open`, `apps:remove`).
pub fn build_apps_launcher_dock_menu(locale: UiLocale) -> (String, Vec<PopoverMenuItem>) {
    let s = locale.strings();
    let title = s.dock_apps_label.to_string();
    let items = vec![
        PopoverMenuItem::action("apps:open", s.menu_open_apps_launcher),
        PopoverMenuItem::Separator,
        PopoverMenuItem::action("apps:remove", s.menu_remove_from_dock),
    ];
    (title, items)
}

/// Builds localized Dock blank-area preferences context menu covering Auto-Hide, Recent Apps,
/// Downloads Stack, Apps Launcher icon, Multi-Monitor Secondary Docks, Squircle Icon Tiles, and
/// Icon Size / Magnification presets.
#[allow(clippy::too_many_arguments)]
pub fn build_dock_settings_menu_full(
    locale: UiLocale,
    dock_auto_hide: bool,
    show_recents: bool,
    downloads_stack: bool,
    show_apps_launcher: bool,
    secondary_docks: bool,
    icon_tiles: bool,
    icon_size_dip: u32,
    magnify_percent: u32,
) -> Vec<PopoverMenuItem> {
    let s = locale.strings();
    vec![
        PopoverMenuItem::action("dock_cfg:autohide", s.menu_dock_autohide).checked(dock_auto_hide),
        PopoverMenuItem::action("dock_cfg:show_recents", s.menu_show_recents).checked(show_recents),
        PopoverMenuItem::action("dock_cfg:downloads_stack", s.menu_show_downloads_stack)
            .checked(downloads_stack),
        PopoverMenuItem::action("dock_cfg:show_apps_launcher", s.menu_show_apps_launcher)
            .checked(show_apps_launcher),
        PopoverMenuItem::action("dock_cfg:separate_spaces", s.menu_secondary_docks)
            .checked(secondary_docks),
        PopoverMenuItem::action("dock_cfg:icon_tiles", s.menu_squircle_icon_tiles)
            .checked(icon_tiles),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_size_header.to_string()),
        PopoverMenuItem::action("dock_cfg:size:36", s.menu_dock_size_small)
            .checked(icon_size_dip <= 38),
        PopoverMenuItem::action("dock_cfg:size:44", s.menu_dock_size_medium)
            .checked((39..=50).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:56", s.menu_dock_size_large)
            .checked((51..=62).contains(&icon_size_dip)),
        PopoverMenuItem::action("dock_cfg:size:68", s.menu_dock_size_xlarge)
            .checked(icon_size_dip >= 63),
        PopoverMenuItem::Separator,
        PopoverMenuItem::Header(s.menu_dock_magnify_header.to_string()),
        PopoverMenuItem::action("dock_cfg:magnify:100", s.menu_dock_magnify_off)
            .checked(magnify_percent <= 105),
        PopoverMenuItem::action("dock_cfg:magnify:125", s.menu_dock_magnify_subtle)
            .checked((106..=136).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:148", s.menu_dock_magnify_default)
            .checked((137..=164).contains(&magnify_percent)),
        PopoverMenuItem::action("dock_cfg:magnify:180", s.menu_dock_magnify_strong)
            .checked(magnify_percent >= 165),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p1_bilingual_strings_and_menus_cover_recents_stacks_icons_and_sizing() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let s = locale.strings();
            assert!(!s.dock_downloads_label.is_empty());
            assert!(!s.downloads_empty.is_empty());
            assert!(!s.downloads_unreachable.is_empty());
            assert!(!s.menu_open_in_explorer.is_empty());
            assert!(!s.menu_open_downloads.is_empty());
            assert!(!s.menu_show_downloads_stack.is_empty());
            assert!(!s.menu_show_recents.is_empty());
            assert!(!s.menu_remove_from_recents.is_empty());
            assert!(!s.menu_squircle_icon_tiles.is_empty());
            assert!(!s.menu_change_icon.is_empty());
            assert!(!s.menu_reset_icon.is_empty());
            assert!(!s.menu_dock_size_header.is_empty());
            assert!(!s.menu_dock_magnify_header.is_empty());

            let (title, dl_items) = build_downloads_stack_menu(locale);
            assert_eq!(title, s.dock_downloads_label);
            assert_eq!(dl_items[0].effective_id(false), Some("downloads:open"));
            assert_eq!(dl_items[2].effective_id(false), Some("downloads:remove"));

            let cfg_items = build_dock_settings_menu(locale, false, true, true, true, 44, 148);
            assert!(cfg_items.iter().any(|it| it.effective_id(false) == Some("dock_cfg:show_recents")));
            assert!(cfg_items.iter().any(|it| it.effective_id(false) == Some("dock_cfg:size:44")));
            assert!(cfg_items.iter().any(|it| it.effective_id(false) == Some("dock_cfg:magnify:148")));
        }
        assert_ne!(
            ZH_CN_STRINGS.menu_open_in_explorer,
            EN_US_STRINGS.menu_open_in_explorer
        );
        assert_ne!(ZH_CN_STRINGS.menu_change_icon, EN_US_STRINGS.menu_change_icon);
        assert_ne!(
            ZH_CN_STRINGS.menu_remove_from_recents,
            EN_US_STRINGS.menu_remove_from_recents
        );
    }

    #[test]
    fn p2_bilingual_strings_and_menus_cover_window_fan_apps_launcher_and_secondary_docks() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let s = locale.strings();
            assert!(!s.window_fan_active.is_empty());
            assert!(!s.window_fan_minimized.is_empty());
            assert!(!s.window_fan_untitled.is_empty());
            assert!(!s.dock_apps_label.is_empty());
            assert!(!s.apps_launcher_title.is_empty());
            assert!(!s.apps_search_placeholder.is_empty());
            assert!(!s.apps_recent_header.is_empty());
            assert!(!s.apps_all_header.is_empty());
            assert!(!s.apps_pin_to_dock.is_empty());
            assert!(!s.apps_unpin_from_dock.is_empty());
            assert!(!s.apps_cat_all.is_empty());
            assert!(!s.apps_cat_productivity.is_empty());
            assert!(!s.apps_cat_utilities.is_empty());
            assert!(!s.apps_cat_developer.is_empty());
            assert!(!s.apps_cat_media.is_empty());
            assert!(!s.apps_cat_social.is_empty());
            assert!(!s.apps_cat_games.is_empty());
            assert!(!s.apps_cat_system.is_empty());
            assert!(!s.menu_show_apps_launcher.is_empty());
            assert!(!s.menu_secondary_docks.is_empty());
            assert!(!locale.format_window_count(1).is_empty());
            assert!(!locale.format_window_count(4).is_empty());

            let (apps_title, apps_menu) = build_apps_launcher_dock_menu(locale);
            assert_eq!(apps_title, s.dock_apps_label);
            assert_eq!(apps_menu[0].effective_id(false), Some("apps:open"));
            assert_eq!(apps_menu[2].effective_id(false), Some("apps:remove"));

            let full = build_dock_settings_menu_full(
                locale, false, true, true, true, true, true, 44, 148,
            );
            assert!(
                full.iter()
                    .any(|it| it.effective_id(false) == Some("dock_cfg:show_apps_launcher"))
            );
            assert!(
                full.iter()
                    .any(|it| it.effective_id(false) == Some("dock_cfg:separate_spaces"))
            );
        }
        assert_eq!(UiLocale::ZhCn.format_window_count(3), "3 个窗口");
        assert_eq!(UiLocale::EnUs.format_window_count(1), "1 Window");
        assert_eq!(UiLocale::EnUs.format_window_count(3), "3 Windows");
    }
}
