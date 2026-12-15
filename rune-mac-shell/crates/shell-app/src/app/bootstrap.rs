//! Initial MenuBar/Dock state builders, headless snapshot scenes, Win32 window option
//! factories, and HUD / Control Center / Notification Center in-place refresh helpers.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use rune::raw_window_handle::RawWindowHandle;
use rune::{Display, WindowHandle, WindowOptions};
use shell_ui::{
    AudioOutputDeviceItem, BatteryPopoverState, BluetoothDeviceViewItem, ControlCenterSheetKind,
    ControlCenterState, DockItemState, DockState, EthernetAdapterViewItem, GlassEffectStyle,
    MenuBarCallbacks, MenuBarState, NetworkMenuState, NetworkMenuTab, PopoverContent,
    PopoverMenuItem, PopoverState, RgbaImage, UiLocale, WifiNetworkViewItem, WindowAnimationStyle,
    WindowFanCard, build_apple_menu_items_with_search_hotkey,
};
use shell_win32::{
    DockAppEntry, DockOrderTracker, PinStore, RecentAppStore, SystemStatus, TrayIconEntry,
    enumerate_taskbar_windows, format_macos_datetime_for_locale, get_foreground_info,
    get_system_status_for_locale, is_manageable_foreground_window,
};

use crate::layout::{ShellWindowLayout, compute_shell_layout};
use crate::popovers::{
    PopoverController, VolumeHudController, build_control_center_state,
};
use crate::state::{ShellRuntime, UiIconStore, ui_to_system_locale};
use crate::watchdog::{UiStage, enter_ui_stage, monotonic_now_ms};

pub(crate) fn extract_win32_hwnd(handle: &WindowHandle) -> Option<isize> {
    handle
        .with_raw_handle(|raw| match raw.as_raw() {
            RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
            _ => None,
        })
        .ok()
        .flatten()
}

pub(crate) fn select_primary_display(displays: &[Display]) -> ShellWindowLayout {
    let primary = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first());
    match primary {
        Some(d) => compute_shell_layout(d.position, d.size, d.scale),
        None => compute_shell_layout((0, 0), (1920, 1080), 1.0),
    }
}

pub(crate) fn apply_system_status(state: &mut MenuBarState, status: &SystemStatus, locale: UiLocale) -> bool {
    let vol = status.volume_percent.unwrap_or(state.volume_percent);
    let mem = status.memory_load_percent.min(100) as u8;
    let visual_changed = state.locale != locale
        || state.battery_percent != status.battery_percent
        || state.is_charging != status.is_charging
        || state.clock_text != status.formatted_datetime;

    state.locale = locale;
    state.volume_percent = vol;
    state.is_muted = status.is_muted;
    state.battery_percent = status.battery_percent;
    state.is_charging = status.is_charging;
    state.memory_percent = mem;
    if visual_changed {
        state.clock_text = status.formatted_datetime.clone();
    }
    visual_changed
}

/// Zero-blocking Frame-0 [`MenuBarState`] builder used for live startup and secondary monitors.
///
/// Calls ONLY local `GetLocalTime` (`format_macos_datetime_for_locale`, `< 0.05 ms`) and leaves
/// `active_app_name` empty (cleanly rendering localized `"桌面"` / `"Desktop"`) until `WindowTracker`
/// and `spawn_status_and_media_poller` deliver live OS data asynchronously after Frame 0.
pub(crate) fn build_fast_initial_menubar_state(
    callbacks: MenuBarCallbacks,
    locale: UiLocale,
    icon_store: &UiIconStore,
    seeded_tray: &[TrayIconEntry],
) -> MenuBarState {
    MenuBarState {
        callbacks,
        locale,
        clock_text: format_macos_datetime_for_locale(ui_to_system_locale(locale)),
        tray_items: icon_store.build_tray_items(seeded_tray),
        ..Default::default()
    }
}

pub(crate) fn build_initial_menubar_state(
    callbacks: MenuBarCallbacks,
    locale: UiLocale,
    icon_store: &UiIconStore,
    seeded_tray: &[TrayIconEntry],
) -> MenuBarState {
    let mut state = MenuBarState {
        callbacks,
        locale,
        tray_items: icon_store.build_tray_items(seeded_tray),
        ..Default::default()
    };
    let mut status = get_system_status_for_locale(ui_to_system_locale(locale));
    if status.volume_percent.is_none()
        && let Some(audio) = crate::os_services::read_current_audio()
    {
        status.volume_percent = Some(audio.volume_percent);
        status.is_muted = audio.muted;
    }
    apply_system_status(&mut state, &status, locale);
    let fg = get_foreground_info();
    let manageable = fg.hwnd != 0 && is_manageable_foreground_window(fg.hwnd);
    if let Some((app_name, window_title)) =
        ShellRuntime::resolve_menubar_foreground_labels(&fg, false, manageable)
    {
        state.active_app_name = app_name;
        state.active_window_title = window_title;
    }
    state
}

pub(crate) fn build_fallback_demo_items() -> Vec<DockItemState> {
    let defs = [
        ("demo.finder", "Finder", true, true, true),
        ("demo.edge", "Microsoft Edge", true, true, false),
        ("demo.terminal", "Terminal", true, true, false),
        ("demo.code", "Visual Studio Code", true, false, false),
        ("demo.settings", "Settings", true, false, false),
    ];
    defs.into_iter()
        .map(|(id, title, pinned, running, active)| {
            let mut item = DockItemState::new(id, title);
            item.is_pinned = pinned;
            item.is_running = running;
            item.is_active = active;
            item
        })
        .collect()
}

/// Zero-blocking Frame-0 Dock entry builder using ONLY local `PinStore` + `RecentAppStore`
/// (zero `EnumWindows` / `OpenProcess` / cross-process `GetWindowTextW` on startup).
/// Live running dots and unpinned running apps arrive asynchronously from `WindowTracker` right
/// after Dock Frame 0 presents.
pub(crate) fn build_fast_initial_dock_entries_with_recents(
    pin_store: &PinStore,
    recent_store: &RecentAppStore,
    show_recents: bool,
) -> (Vec<DockAppEntry>, std::collections::HashSet<String>) {
    let recents = if show_recents {
        recent_store.recents()
    } else {
        &[]
    };
    let mut tracker = DockOrderTracker::default();
    let entries = tracker.merge_with_recents(
        pin_store.pins(),
        recents,
        &[],
        0,
        &std::collections::HashSet::new(),
    );
    let recent_ids: std::collections::HashSet<String> = if show_recents {
        entries
            .iter()
            .filter(|e| !e.is_pinned && !e.is_running)
            .map(|e| e.app_id.trim().to_ascii_lowercase())
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    (entries, recent_ids)
}

pub(crate) fn build_initial_dock_entries_with_recents(
    pin_store: &PinStore,
    recent_store: &RecentAppStore,
    show_recents: bool,
) -> (Vec<DockAppEntry>, std::collections::HashSet<String>) {
    let running = enumerate_taskbar_windows();
    let fg = get_foreground_info();
    let recents = if show_recents {
        recent_store.recents()
    } else {
        &[]
    };
    let mut tracker = DockOrderTracker::default();
    let entries = tracker.merge_with_recents(
        pin_store.pins(),
        recents,
        &running,
        fg.hwnd,
        &std::collections::HashSet::new(),
    );
    let recent_ids: std::collections::HashSet<String> = if show_recents {
        entries
            .iter()
            .filter(|e| !e.is_pinned && !e.is_running)
            .map(|e| e.app_id.trim().to_ascii_lowercase())
            .collect()
    } else {
        std::collections::HashSet::new()
    };
    (entries, recent_ids)
}

pub(crate) fn dock_scene_hover(state: &mut DockState) {
    let bounds = state.current_resting_bounds();
    state.set_hover_window_x(Some(bounds.x + bounds.width * 0.5));
}

fn apply_dock_hover_multi_scene(state: &mut DockState, dark: bool, reduce_transparency: bool) {
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    if state.items.len() < 3 {
        state.set_items(build_fallback_demo_items());
    }
    let mut next_items = state.items.clone();
    for item in &mut next_items {
        if !item.is_virtual_apps_launcher() {
            item.is_running = true;
            item.window_count = 3;
        }
    }
    state.set_items(next_items);
    let bounds = state.current_resting_bounds();
    state.set_hover_window_x(Some(bounds.x + bounds.width * 0.42));
    state.snap_fisheye_envelope(1.0);
}

pub(crate) fn dock_scene_hover_multi_dark(state: &mut DockState) {
    apply_dock_hover_multi_scene(state, true, false);
}

pub(crate) fn dock_scene_hover_multi_light(state: &mut DockState) {
    apply_dock_hover_multi_scene(state, false, false);
}

pub(crate) fn dock_scene_hover_multi_rt(state: &mut DockState) {
    apply_dock_hover_multi_scene(state, true, true);
}

pub(crate) fn sample_cc_state_for_snap() -> ControlCenterState {
    ControlCenterState {
        volume_percent: 68,
        is_muted: false,
        audio_output_devices: vec![
            AudioOutputDeviceItem {
                id: "out-1".to_string(),
                name: "Studio Display 扬声器".to_string(),
                is_default: true,
            },
            AudioOutputDeviceItem {
                id: "out-2".to_string(),
                name: "AirPods Pro 2".to_string(),
                is_default: false,
            },
        ],
        sound_outputs_expanded: false,
        ethernet_adapters: vec![
            EthernetAdapterViewItem {
                interface_index: 12,
                name: "Realtek Gaming 2.5GbE".to_string(),
                friendly_name: "以太网".to_string(),
                connected: true,
                admin_enabled: true,
                link_speed_bps: 2_500_000_000,
                speed_compact: "2.5 Gbps".to_string(),
                speed_detail: "2.5 Gbps".to_string(),
                ipv4_address: Some("192.168.1.100".to_string()),
                gateway_ipv4: Some("192.168.1.1".to_string()),
                dns_servers: vec!["223.5.5.5".to_string(), "119.29.29.29".to_string()],
                dhcp_enabled: true,
            },
            EthernetAdapterViewItem {
                interface_index: 18,
                name: "USB-C 千兆有线网卡".to_string(),
                friendly_name: "以太网 2".to_string(),
                connected: false,
                admin_enabled: true,
                link_speed_bps: 0,
                speed_compact: String::new(),
                speed_detail: String::new(),
                ipv4_address: None,
                gateway_ipv4: None,
                dns_servers: Vec::new(),
                dhcp_enabled: true,
            },
        ],
        ethernet_connected: true,
        ethernet_admin_enabled: true,
        ethernet_speed_label: Some("2.5 Gbps".to_string()),
        ethernet_tun_proxy_active: true,
        ethernet_tun_proxy_name: Some("Meta".to_string()),
        wired_permission_hint: None,
        wifi_adapter_present: true,
        wifi_connected: false,
        wifi_ssid: None,
        wifi_radio_on: true,
        wifi_signal_bars: None,
        wifi_networks: vec![
            WifiNetworkViewItem {
                ssid: "Studio-5G".to_string(),
                signal_quality: 94,
                signal_bars: 3,
                secured: true,
                security_tag: "WPA3".to_string(),
                cipher_tag: "AES".to_string(),
                phy_generation: "Wi-Fi 6".to_string(),
                connected: true,
                has_profile: true,
                interface_guid_u128: 1,
            },
            WifiNetworkViewItem {
                ssid: "家庭光纤-5G".to_string(),
                signal_quality: 82,
                signal_bars: 3,
                secured: true,
                security_tag: "WPA2".to_string(),
                cipher_tag: "AES".to_string(),
                phy_generation: "Wi-Fi 6".to_string(),
                connected: false,
                has_profile: true,
                interface_guid_u128: 1,
            },
            WifiNetworkViewItem {
                ssid: "会议室-极速".to_string(),
                signal_quality: 76,
                signal_bars: 2,
                secured: true,
                security_tag: "WPA3".to_string(),
                cipher_tag: "AES".to_string(),
                phy_generation: "Wi-Fi 7".to_string(),
                connected: false,
                has_profile: false,
                interface_guid_u128: 1,
            },
            WifiNetworkViewItem {
                ssid: "Guest-Lounge".to_string(),
                signal_quality: 48,
                signal_bars: 2,
                secured: false,
                security_tag: "Open".to_string(),
                cipher_tag: "None".to_string(),
                phy_generation: "Wi-Fi 5".to_string(),
                connected: false,
                has_profile: false,
                interface_guid_u128: 1,
            },
        ],
        wifi_scanning: false,
        wifi_connecting_ssid: None,
        wifi_status_error: None,
        network_is_ethernet: true,
        network_kind: shell_ui::ControlCenterNetworkKind::Ethernet,
        bluetooth_available: true,
        bluetooth_enabled: true,
        bluetooth_name: None,
        bluetooth_paired_devices: Vec::new(),
        bluetooth_nearby_devices: Vec::new(),
        bluetooth_scanning_nearby: false,
        bluetooth_status_hint: None,
        brightness_percent: None,
        night_light_enabled: None,
        energy_saver_enabled: Some(false),
        media_title: Some("夜曲".to_string()),
        media_artist: Some("周杰伦".to_string()),
        media_artwork: Some(crate::popovers::sample_media_artwork_for_snap()),
        media_is_playing: true,
        media_can_prev: true,
        media_can_next: true,
        cpu_percent: 18,
        memory_percent: 44,
        dock_auto_hide: false,
        desktop_icons_visible: true,
        reduce_motion: false,
        do_not_disturb: false,
        window_animation_style: WindowAnimationStyle::Genie,
        glass_effect_style: GlassEffectStyle::LiquidGlass,
        glass_blur_strength: 100,
        glass_refraction_strength: 100,
        dock_magnify_enabled: true,
        locale: UiLocale::ZhCn,
        stage_manager: Some(shell_ui::StageManagerCcState::default()),
    }
}

fn apply_cc_main_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool) {
    let locale = state.locale;
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.locale = locale;
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
}

pub(crate) fn popover_scene_cc_main(state: &mut PopoverState) {
    apply_cc_main_scene(state, true, false);
}

pub(crate) fn popover_scene_cc_main_light(state: &mut PopoverState) {
    apply_cc_main_scene(state, false, false);
}

pub(crate) fn popover_scene_cc_main_rt(state: &mut PopoverState) {
    apply_cc_main_scene(state, true, true);
}

pub(crate) fn popover_scene_cc_wired(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::ControlCenter(sample_cc_state_for_snap()));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wired);
}

pub(crate) fn popover_scene_cc_wifi(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.wifi_connected = true;
    cc.wifi_ssid = Some("Studio-5G".to_string());
    cc.wifi_signal_bars = Some(3);
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wifi);
    state.snap_wifi_password_drawer_open("会议室-极速", "WPA3", "AES", "12345678", None);
}

pub(crate) fn popover_scene_menubar_network_wifi(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.wifi_connected = true;
    cc.wifi_ssid = Some("Studio-5G".to_string());
    cc.wifi_signal_bars = Some(3);
    state.open(PopoverContent::NetworkMenu(NetworkMenuState {
        active_tab: NetworkMenuTab::Wifi,
        cc,
    }));
    state.snap_open_settled();
    state.snap_wifi_password_drawer_open("会议室-极速", "WPA3", "AES", "12345678", None);
}

pub(crate) fn popover_scene_menubar_network_wired(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let cc = sample_cc_state_for_snap();
    state.open(PopoverContent::NetworkMenu(NetworkMenuState {
        active_tab: NetworkMenuTab::Wired,
        cc,
    }));
    state.snap_open_settled();
}

/// `--window menubar --scene battery-full-charging`: laptop plugged in and FULL (WinRT
/// `BatteryStatus::Idle`): the glyph must still show the green fill + lightning bolt.
pub(crate) fn menubar_scene_battery_full_charging(state: &mut MenuBarState) {
    state.battery_percent = Some(100);
    state.is_charging = true;
}

/// `--window menubar --scene battery-80-on-battery`: on battery, no charging mark.
pub(crate) fn menubar_scene_battery_80_on_battery(state: &mut MenuBarState) {
    state.battery_percent = Some(80);
    state.is_charging = false;
}

pub(crate) fn popover_scene_cc_bluetooth(state: &mut PopoverState) {
    state.dark = true;
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.bluetooth_paired_devices = vec![
        BluetoothDeviceViewItem {
            id: "bt-1".to_string(),
            container_id: Some("{11111111-1111-1111-1111-111111111111}".to_string()),
            name: "AirPods Pro 2".to_string(),
            is_paired: true,
            is_connected: true,
            is_audio: true,
            is_connecting: false,
            battery_percent: Some(86),
        },
        BluetoothDeviceViewItem {
            id: "bt-2".to_string(),
            container_id: Some("{22222222-2222-2222-2222-222222222222}".to_string()),
            name: "MX Master 3S".to_string(),
            is_paired: true,
            is_connected: false,
            is_audio: false,
            is_connecting: false,
            battery_percent: None,
        },
    ];
    cc.bluetooth_nearby_devices = vec![
        BluetoothDeviceViewItem {
            id: "bt-n1".to_string(),
            container_id: None,
            name: "Sony WH-1000XM5".to_string(),
            is_paired: false,
            is_connected: false,
            is_audio: true,
            is_connecting: false,
            battery_percent: None,
        },
        BluetoothDeviceViewItem {
            id: "bt-n2".to_string(),
            container_id: None,
            name: "Keychron Q1 Pro".to_string(),
            is_paired: false,
            is_connected: false,
            is_audio: false,
            is_connecting: false,
            battery_percent: None,
        },
    ];
    cc.bluetooth_scanning_nearby = true;
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Bluetooth);
}

fn apply_cc_stage_manager_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(locale);
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.locale = locale;
    cc.stage_manager = Some(shell_ui::StageManagerCcState {
        enabled: true,
        show_recent_apps_sidebar: true,
        click_wallpaper_to_reveal_desktop: true,
        group_same_app_windows_together: true,
        force_left_on_all_monitors: false,
        anim_mode: shell_ui::StageAnimMode::Strip,
        spring_preset: shell_ui::StageSpringPreset::Apple,
    });
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::StageManager);
}

pub(crate) fn popover_scene_cc_stage_manager_dark(state: &mut PopoverState) {
    apply_cc_stage_manager_scene(state, true, false, UiLocale::ZhCn);
}

pub(crate) fn popover_scene_cc_stage_manager_light(state: &mut PopoverState) {
    apply_cc_stage_manager_scene(state, false, false, UiLocale::ZhCn);
}

pub(crate) fn popover_scene_cc_stage_manager_rt(state: &mut PopoverState) {
    apply_cc_stage_manager_scene(state, true, true, UiLocale::ZhCn);
}

fn apply_cc_visual_effects_scene(
    state: &mut PopoverState,
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
) {
    let glass = if reduce_transparency {
        GlassEffectStyle::Solid
    } else {
        GlassEffectStyle::LiquidGlass
    };
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_glass_effect_style(glass);
    state.set_locale(locale);
    state.set_shadow_margin_dip(0.0);
    let mut cc = sample_cc_state_for_snap();
    cc.locale = locale;
    cc.window_animation_style = WindowAnimationStyle::Scale;
    cc.glass_effect_style = glass;
    cc.glass_blur_strength = 100;
    cc.dock_magnify_enabled = true;
    state.open(PopoverContent::ControlCenter(cc));
    state.snap_open_settled();
    state.snap_cc_floating_sheet_settled(ControlCenterSheetKind::VisualEffects);
}

pub(crate) fn popover_scene_cc_visual_effects_dark(state: &mut PopoverState) {
    apply_cc_visual_effects_scene(state, true, false, UiLocale::ZhCn);
}

pub(crate) fn popover_scene_cc_visual_effects_light(state: &mut PopoverState) {
    apply_cc_visual_effects_scene(state, false, false, UiLocale::ZhCn);
}

pub(crate) fn popover_scene_cc_visual_effects_rt(state: &mut PopoverState) {
    apply_cc_visual_effects_scene(state, true, true, UiLocale::ZhCn);
}

fn find_apple_submenu_index(items: &[PopoverMenuItem], action_id: &str) -> usize {
    items
        .iter()
        .position(|item| matches!(item, PopoverMenuItem::Submenu { id, .. } if id == action_id))
        .unwrap_or(0)
}

pub(crate) fn popover_scene_apple_menu(state: &mut PopoverState) {
    state.dark = true;
    state.set_reduce_transparency(false);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    let items = build_apple_menu_items_with_search_hotkey(UiLocale::ZhCn, true, "Alt+Space");
    state.open(PopoverContent::Menu { title: None, items });
    state.snap_open_settled();
}

pub(crate) fn popover_scene_apple_menu_tools(state: &mut PopoverState) {
    state.dark = true;
    state.set_reduce_transparency(false);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    let items = build_apple_menu_items_with_search_hotkey(UiLocale::ZhCn, true, "Alt+Space");
    let sub_idx = find_apple_submenu_index(&items, "apple:sub:system_tools");
    state.open(PopoverContent::Menu { title: None, items });
    state.snap_submenu_open(sub_idx);
}

pub(crate) fn popover_scene_apple_menu_power(state: &mut PopoverState) {
    state.dark = true;
    state.set_reduce_transparency(false);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    let items = build_apple_menu_items_with_search_hotkey(UiLocale::ZhCn, true, "Alt+Space");
    let sub_idx = find_apple_submenu_index(&items, "apple:sub:power");
    state.open(PopoverContent::Menu { title: None, items });
    state.snap_submenu_open(sub_idx);
}

pub(crate) fn popover_scene_apple_menu_light(state: &mut PopoverState) {
    state.dark = false;
    state.set_reduce_transparency(false);
    state.set_locale(UiLocale::EnUs);
    state.set_shadow_margin_dip(0.0);
    let items = build_apple_menu_items_with_search_hotkey(UiLocale::EnUs, true, "Alt+Space");
    let sub_idx = find_apple_submenu_index(&items, "apple:sub:system_tools");
    state.open(PopoverContent::Menu { title: None, items });
    state.snap_submenu_open(sub_idx);
}

pub(crate) fn popover_scene_apple_menu_rt(state: &mut PopoverState) {
    state.dark = true;
    state.set_reduce_transparency(true);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    let items = build_apple_menu_items_with_search_hotkey(UiLocale::ZhCn, true, "Alt+Space");
    let sub_idx = find_apple_submenu_index(&items, "apple:sub:power");
    state.open(PopoverContent::Menu { title: None, items });
    state.snap_submenu_open(sub_idx);
}

fn synthetic_fan_thumbnail(w: u32, h: u32, top: [u8; 3], bot: [u8; 3], header_tint: [u8; 3]) -> RgbaImage {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let header = y < 18;
        let t = y as f32 / (h.max(2) - 1) as f32;
        for x in 0..w {
            let stripe = (x / 24 + y / 24) % 2 == 0;
            let [r, g, b] = if header {
                header_tint
            } else {
                let d = if stripe { 6 } else { 0 };
                [
                    ((f32::from(top[0]) * (1.0 - t) + f32::from(bot[0]) * t) as u8).saturating_add(d),
                    ((f32::from(top[1]) * (1.0 - t) + f32::from(bot[1]) * t) as u8).saturating_add(d),
                    ((f32::from(top[2]) * (1.0 - t) + f32::from(bot[2]) * t) as u8).saturating_add(d),
                ]
            };
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    RgbaImage::new(w, h, rgba).expect("synthetic thumbnail")
}

fn apply_window_fan_scene(state: &mut PopoverState, dark: bool, reduce_transparency: bool, locale: UiLocale) {
    state.dark = dark;
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(locale);
    state.set_shadow_margin_dip(0.0);
    let minimized_label = match locale {
        UiLocale::ZhCn | UiLocale::ZhTw | UiLocale::ZhHk => "README.md (已最小化)",
        UiLocale::EnUs => "README.md (Minimized)",
    };
    let protected_label = match locale {
        UiLocale::ZhCn => "受保护窗口",
        UiLocale::ZhTw | UiLocale::ZhHk => "受保護視窗",
        UiLocale::EnUs => "Protected Window",
    };
    let content = PopoverContent::WindowFan {
        app_id: "app.code".to_string(),
        app_name: "Visual Studio Code".to_string(),
        windows: vec![
            WindowFanCard::new(101, "Terminal — cargo gc test", false, false)
                .with_thumbnail(Some(synthetic_fan_thumbnail(320, 200, [28, 34, 46], [16, 20, 28], [44, 52, 68]))),
            WindowFanCard::new(102, minimized_label, false, true)
                .with_thumbnail(Some(synthetic_fan_thumbnail(320, 200, [36, 86, 94], [20, 44, 52], [48, 98, 108]))),
            WindowFanCard::new(103, "power_meter.rs — Visual Studio Code", false, false)
                .with_thumbnail(Some(synthetic_fan_thumbnail(320, 200, [38, 72, 134], [20, 32, 64], [52, 92, 162]))),
            WindowFanCard::new(104, protected_label, false, false),
            WindowFanCard::new(105, "MacDock — GitHub", true, false)
                .with_thumbnail(Some(synthetic_fan_thumbnail(320, 200, [238, 242, 248], [212, 220, 232], [250, 251, 254]))),
        ],
        locale,
    };
    state.open(content);
    state.snap_window_fan_hovered_for_scene(Some(2));
}

pub(crate) fn popover_scene_window_fan_dark(state: &mut PopoverState) {
    apply_window_fan_scene(state, true, false, UiLocale::ZhCn);
}

pub(crate) fn popover_scene_window_fan_light(state: &mut PopoverState) {
    apply_window_fan_scene(state, false, false, UiLocale::EnUs);
}

pub(crate) fn popover_scene_window_fan_rt(state: &mut PopoverState) {
    apply_window_fan_scene(state, true, true, UiLocale::ZhCn);
}

pub(crate) fn popover_scene_battery_dark(state: &mut PopoverState) {
    state.dark = true;
    state.set_reduce_transparency(false);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::Battery(BatteryPopoverState {
        locale: UiLocale::ZhCn,
        sample_ready: true,
        present: true,
        on_ac: false,
        charging: false,
        discharging: true,
        percent: Some(74),
        seconds_left: Some(9_480),
        capacity_mwh: Some(56_400),
        full_mwh: Some(70_100),
        design_mwh: Some(76_200),
        cycles: Some(142),
        cpu_mw: Some(8_400),
        gpu_mw: Some(3_200),
        gpu_asleep: false,
        rest_mw: 5_100,
        rest_learned: true,
        total_mw: Some(16_700),
        total_measured: true,
        dc_in_mw: None,
        flow_mw: -16_700,
    }));
    state.snap_open_settled();
}

pub(crate) fn popover_scene_battery_light(state: &mut PopoverState) {
    state.dark = false;
    state.set_reduce_transparency(false);
    state.set_locale(UiLocale::EnUs);
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::Battery(BatteryPopoverState {
        locale: UiLocale::EnUs,
        sample_ready: true,
        present: true,
        on_ac: true,
        charging: true,
        discharging: false,
        percent: Some(82),
        seconds_left: Some(2_040),
        capacity_mwh: Some(57_500),
        full_mwh: Some(70_100),
        design_mwh: Some(76_200),
        cycles: Some(142),
        cpu_mw: Some(9_200),
        gpu_mw: Some(0),
        gpu_asleep: true,
        rest_mw: 12_800,
        rest_learned: false,
        total_mw: Some(22_000),
        total_measured: false,
        dc_in_mw: Some(65_000),
        flow_mw: 43_000,
    }));
    state.snap_open_settled();
}

pub(crate) fn popover_scene_battery_rt(state: &mut PopoverState) {
    state.dark = true;
    state.set_reduce_transparency(true);
    state.set_locale(UiLocale::ZhCn);
    state.set_shadow_margin_dip(0.0);
    state.open(PopoverContent::Battery(BatteryPopoverState {
        locale: UiLocale::ZhCn,
        sample_ready: true,
        present: true,
        on_ac: false,
        charging: false,
        discharging: true,
        percent: Some(18),
        seconds_left: Some(2_520),
        capacity_mwh: Some(12_600),
        full_mwh: Some(70_100),
        design_mwh: Some(76_200),
        cycles: Some(142),
        cpu_mw: Some(6_100),
        gpu_mw: Some(2_400),
        gpu_asleep: false,
        rest_mw: 4_800,
        rest_learned: true,
        total_mw: Some(13_300),
        total_measured: true,
        dc_in_mw: None,
        flow_mw: -13_300,
    }));
    state.snap_open_settled();
}

pub(crate) fn shell_overlay_window_options(
    pos_px: (i32, i32),
    size_px: Option<(u32, u32)>,
    no_activate: bool,
    visible: bool,
) -> WindowOptions {
    let mut opts = WindowOptions::default()
        .transparent(true)
        .borderless(true)
        .always_on_top(true)
        .visible(visible)
        .resizable(false)
        .position(pos_px)
        .min_size((0.0, 0.0))
        .windows(|w| {
            w.tool_window(true)
                .no_activate(no_activate)
                .composition_topmost(true)
        });
    opts.physical_size = size_px;
    opts
}

pub(crate) fn enqueue_volume_hud_show(
    runtime: &Arc<ShellRuntime>,
    volume_hud: &Arc<Mutex<VolumeHudController>>,
    vol: u8,
    muted: bool,
) {
    let hud_ref = Arc::clone(volume_hud);
    let rt_hud = Arc::clone(runtime);
    let shown_ms = monotonic_now_ms();
    runtime.menubar_handle.update(move |_, _| {
        if !rt_hud.is_control_center_open()
            && let Ok(mut hud) = hud_ref.lock()
        {
            hud.show(vol, muted, &rt_hud, shown_ms);
        }
    });
    runtime.wake_menubar_surface();
}

pub(crate) fn push_control_center_update_if_open(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if (runtime.is_control_center_open() || runtime.is_network_menu_open())
        && runtime
            .cc_ui_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    {
        let rt_cc = Arc::clone(runtime);
        let pop_cc = Arc::clone(popovers);
        runtime.popover_handle.update(move |state, _| {
            let _stage = enter_ui_stage(UiStage::StatusApply);
            rt_cc.cc_ui_pending.store(false, Ordering::Release);
            if let Ok(mut ctrl) = pop_cc.try_lock() {
                if ctrl.is_network_menu_open() {
                    ctrl.refresh_open_network_menu_in_place_with_state(Some(state), &rt_cc);
                } else {
                    ctrl.refresh_open_control_center_in_place_with_state(
                        Some(state),
                        &rt_cc,
                        &pop_cc,
                    );
                }
            } else {
                let next_cc = build_control_center_state(&rt_cc);
                state.update_control_center(next_cc.clone());
                state.update_network_menu(next_cc);
            }
        });
    }
}

pub(crate) fn push_notification_center_update_if_open(
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_notification_center_open() {
        let rt_nc = Arc::clone(runtime);
        let pop_nc = Arc::clone(popovers);
        runtime.popover_handle.update(move |state, _| {
            let _stage = enter_ui_stage(UiStage::StatusApply);
            if let Ok(mut ctrl) = pop_nc.try_lock() {
                ctrl.refresh_open_notification_center_in_place_with_state(
                    Some(state),
                    &rt_nc,
                    &pop_nc,
                );
            } else {
                let next_nc = crate::popovers::build_notification_center_state(&rt_nc);
                state.update_notification_center(next_nc);
            }
        });
        let rt_warm = Arc::clone(runtime);
        let pop_warm = Arc::clone(popovers);
        runtime.warm_missing_notification_icons_async(move || {
            if rt_warm.is_notification_center_open() {
                let rt_ui = Arc::clone(&rt_warm);
                let pop_ui = Arc::clone(&pop_warm);
                rt_warm.popover_handle.update(move |state, _| {
                    if let Ok(mut ctrl) = pop_ui.try_lock() {
                        ctrl.refresh_open_notification_center_in_place_with_state(
                            Some(state),
                            &rt_ui,
                            &pop_ui,
                        );
                    } else {
                        let next_nc = crate::popovers::build_notification_center_state(&rt_ui);
                        state.update_notification_center(next_nc);
                    }
                });
            }
        });
    }
}

pub(crate) fn home_indicator_scene_white_bg(state: &mut shell_ui::HomeIndicatorState) {
    state.light_background = true;
    state.fullscreen_mode = false;
    state.reduce_transparency = false;
    state.preview_backdrop = Some(shell_ui::home_indicator_preview_white_bg());
    state.snap_active();
}

pub(crate) fn home_indicator_scene_dark_bg(state: &mut shell_ui::HomeIndicatorState) {
    state.light_background = false;
    state.fullscreen_mode = false;
    state.reduce_transparency = false;
    state.preview_backdrop = Some(shell_ui::home_indicator_preview_dark_bg());
    state.snap_active();
}

pub(crate) fn home_indicator_scene_white_idle(state: &mut shell_ui::HomeIndicatorState) {
    state.light_background = true;
    state.fullscreen_mode = false;
    state.reduce_transparency = false;
    state.preview_backdrop = Some(shell_ui::home_indicator_preview_white_bg());
    state.snap_idle();
}

pub(crate) fn home_indicator_scene_white_rt(state: &mut shell_ui::HomeIndicatorState) {
    state.light_background = true;
    state.fullscreen_mode = false;
    state.reduce_transparency = true;
    state.preview_backdrop = Some(shell_ui::home_indicator_preview_white_bg());
    state.snap_active();
}

pub(crate) fn home_indicator_scene_dark_fs_idle(state: &mut shell_ui::HomeIndicatorState) {
    state.light_background = false;
    state.fullscreen_mode = true;
    state.reduce_transparency = false;
    state.preview_backdrop = Some(shell_ui::home_indicator_preview_dark_bg());
    state.snap_idle();
}

