#![allow(unused_imports)]
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::{Env, Key, KeyEvent, Runtime};

use std::sync::Arc;

use rune::{Color, Cx, TextEdit, el, icon};

use crate::i18n::UiLocale;

use super::super::icons::DND_MOON_ICON;
use super::super::*;

#[test]
fn popover_hard_hide_clears_tooltip_visibility_and_opacity_on_same_frame() {
    // 1. Direct state check from fully settled tooltip -> hard_hide() clears immediately.
    let mut st = PopoverState::new(
        PopoverContent::Tooltip("Argus Monitor".into()),
        PopoverCallbacks::default(),
    );
    st.open(PopoverContent::Tooltip("Argus Monitor".into()));
    assert!(st.is_tooltip_visible());
    st.snap_open_settled();
    assert!(st.is_open);
    assert!(st.is_tooltip_visible());
    assert_eq!(st.enter_opacity_value(), 1.0);

    // 2. Runtime frame check: after hard_hide(), same-frame card opacity MUST be 0.0 with zero
    //    80/90ms fade-out tail (unlike close(), which animates via smooth opacity spring).
    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.5));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let card_key = format!("popover-card-{}", rt.state.open_generation);
    let open_card = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(card_key.as_str()))
        .expect("open tooltip card");
    assert!((open_card.opacity - 1.0).abs() < 1e-5);

    rt.state.hard_hide();
    assert!(!rt.state.is_open);
    assert!(!rt.state.is_tooltip_visible());
    assert_eq!(rt.state.enter_opacity_value(), 0.0);

    rt.frame(0.0);
    let hidden_card = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(card_key.as_str()))
        .expect("hard-hidden tooltip card");
    assert_eq!(
        hidden_card.opacity, 0.0,
        "hard_hide() must land opacity at 0.0 on the very same frame"
    );
    assert!(
        !hidden_card.moving,
        "hard_hide() must never schedule an 80/90ms fade-out animation"
    );
    assert!(
        rt.wake_deadline().is_none(),
        "hard_hide() must leave zero pending wakeups"
    );

    // 3. Contrast with normal close(): close() animates an 80ms fade-out (opacity > 0 at 16ms),
    //    and calling hard_hide() mid-fade-out cancels it to 0.0 on the very same frame.
    let mut close_st = PopoverState::new(
        PopoverContent::Tooltip("Fade Contrast".into()),
        PopoverCallbacks::default(),
    );
    close_st.open(PopoverContent::Tooltip("Fade Contrast".into()));
    close_st.snap_open_settled();
    let close_sz = close_st.size_dip();
    let mut close_rt = Runtime::new(close_st, popover_view, close_sz, Env::new(true, 1.5));
    close_rt.frame(0.0);
    close_rt.frame(1.0 / 60.0);
    let close_key = format!("popover-card-{}", close_rt.state.open_generation);
    close_rt.state.close();
    close_rt.frame(0.016);
    let closing_card = close_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(close_key.as_str()))
        .expect("closing tooltip card");
    assert!(
        closing_card.opacity > 0.05 && closing_card.moving,
        "normal close() should still be mid-fade at 16ms (opacity={})",
        closing_card.opacity
    );
    close_rt.state.hard_hide();
    close_rt.frame(0.0);
    let close_hard_hidden = close_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(close_key.as_str()))
        .expect("hard-hidden mid-close tooltip card");
    assert_eq!(close_hard_hidden.opacity, 0.0);
    assert!(!close_hard_hidden.moving);
    assert!(close_rt.wake_deadline().is_none());

    // 4. Hard-hide mid-fade-in (while enter_opacity is animating 0->1):
    //    cancels in-flight fade and lands at visible==false && opacity==0.0 on the same frame.
    let mut mid_st = PopoverState::new(
        PopoverContent::Tooltip("Slow Panel App".into()),
        PopoverCallbacks::default(),
    );
    mid_st.open(PopoverContent::Tooltip("Slow Panel App".into()));
    let mid_sz = mid_st.size_dip();
    let mut mid_rt = Runtime::new(mid_st, popover_view, mid_sz, Env::new(true, 1.5));
    mid_rt.frame(0.0);
    mid_rt.state.enter_opacity.snap(0.0);
    mid_rt.frame(0.0);
    mid_rt.state.enter_opacity.set(1.0);
    mid_rt.frame(0.020);
    let mid_key = format!("popover-card-{}", mid_rt.state.open_generation);
    let mid_open = mid_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(mid_key.as_str()))
        .expect("mid-fade open card");
    assert!(
        mid_open.opacity > 0.0 && mid_open.opacity < 1.0,
        "expected mid-fade-in opacity in (0, 1), got {}",
        mid_open.opacity
    );
    assert!(mid_rt.state.is_tooltip_visible());

    mid_rt.state.hard_hide();
    assert!(!mid_rt.state.is_open);
    assert!(!mid_rt.state.is_tooltip_visible());
    assert_eq!(mid_rt.state.enter_opacity_value(), 0.0);
    mid_rt.frame(0.0);
    let mid_hidden = mid_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(mid_key.as_str()))
        .expect("mid-fade hard-hidden card");
    assert_eq!(mid_hidden.opacity, 0.0);
    assert!(!mid_hidden.moving);
    assert!(mid_rt.wake_deadline().is_none());

    // 5. Non-tooltip popover open -> is_tooltip_visible() is strictly false.
    rt.state.open(PopoverContent::Menu {
        title: None,
        items: Vec::new(),
    });
    assert!(rt.state.is_open);
    assert!(!rt.state.is_tooltip_visible());
}

#[test]
fn control_center_sound_outputs_switcher_and_power_night_tiles_work_optimistically() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let toggle_outputs_hits = Arc::new(AtomicUsize::new(0));
    let selected_device = Arc::new(Mutex::new(Option::<String>::None));
    let night_hits = Arc::new(AtomicUsize::new(0));
    let saver_hits = Arc::new(AtomicUsize::new(0));

    let callbacks = PopoverCallbacks {
        on_toggle_sound_outputs: Some(Arc::new({
            let c = Arc::clone(&toggle_outputs_hits);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_select_audio_output: Some(Arc::new({
            let sel = Arc::clone(&selected_device);
            move |id: &str| {
                *sel.lock().unwrap() = Some(id.to_string());
            }
        })),
        on_toggle_night_light: Some(Arc::new({
            let c = Arc::clone(&night_hits);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_toggle_energy_saver: Some(Arc::new({
            let c = Arc::clone(&saver_hits);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        ..Default::default()
    };

    let cc = ControlCenterState {
        volume_percent: 64,
        audio_output_devices: vec![
            AudioOutputDeviceItem {
                id: "{dev-speakers}".into(),
                name: "Speakers (Realtek)".into(),
                is_default: true,
            },
            AudioOutputDeviceItem {
                id: "{dev-dp-monitor}".into(),
                name: "DELL U2723QE (DP Audio)".into(),
                is_default: false,
            },
        ],
        sound_outputs_expanded: false,
        night_light_enabled: Some(false),
        energy_saver_enabled: Some(false),
        ..Default::default()
    };

    let collapsed_sz = compute_popover_size_dip(&PopoverContent::ControlCenter(cc.clone()));
    assert_eq!(
        collapsed_sz,
        (
            CONTROL_CENTER_WIDTH_DIP,
            CONTROL_CENTER_TOTAL_HEIGHT_DIP + CC_TOGGLE_CARD_HEIGHT_DIP + CC_GAP_DIP
        )
    );

    let mut st = PopoverState::new(PopoverContent::ControlCenter(cc), callbacks);
    st.snap_open_settled();
    let mut rt = Runtime::new(st, popover_view, collapsed_sz, Env::new(true, 1.0));
    rt.frame(0.0);

    let click = |rt: &mut Runtime<PopoverState>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };

    // Click Night Shift & Energy Saver -> 0ms optimistic state flip + callback fire.
    click(&mut rt, "cc-toggle-night-light");
    assert_eq!(night_hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(inner) if inner.night_light_enabled == Some(true)
    ));

    click(&mut rt, "cc-toggle-energy-saver");
    assert_eq!(saver_hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(inner) if inner.energy_saver_enabled == Some(true)
    ));

    // Click `›` expand button -> opens Sound iOS floating sheet without resizing window.
    click(&mut rt, "cc-sound-outputs-toggle");
    assert_eq!(toggle_outputs_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Sound)
    );
    rt.update(|st, _| {
        st.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Sound);
    });
    rt.frame(1.0 / 30.0);

    // Click second output device inside Sound floating sheet -> 0ms optimistic switch.
    click(&mut rt, "cc-sound-output-1");
    assert_eq!(
        selected_device.lock().unwrap().as_deref(),
        Some("{dev-dp-monitor}")
    );
    if let PopoverContent::ControlCenter(inner) = &rt.state.content {
        assert!(!inner.audio_output_devices[0].is_default);
        assert!(inner.audio_output_devices[1].is_default);
    } else {
        panic!("expected ControlCenter");
    }
}

#[test]
fn notification_center_optimistic_dismiss_clear_all_dnd_and_dynamic_height() {
    let activated_ids = Arc::new(Mutex::new(Vec::<u32>::new()));
    let dismissed_ids = Arc::new(Mutex::new(Vec::<u32>::new()));
    let dismissed_groups = Arc::new(Mutex::new(Vec::<String>::new()));
    let toggled_groups = Arc::new(Mutex::new(Vec::<String>::new()));
    let cleared_hits = Arc::new(AtomicUsize::new(0));
    let dnd_hits = Arc::new(AtomicUsize::new(0));
    let settings_hits = Arc::new(AtomicUsize::new(0));

    let callbacks = PopoverCallbacks {
        on_activate_notification: Some({
            let ids = Arc::clone(&activated_ids);
            Arc::new(move |id| ids.lock().unwrap().push(id))
        }),
        on_dismiss_notification: Some({
            let ids = Arc::clone(&dismissed_ids);
            Arc::new(move |id| ids.lock().unwrap().push(id))
        }),
        on_dismiss_notification_group: Some({
            let gs = Arc::clone(&dismissed_groups);
            Arc::new(move |g| gs.lock().unwrap().push(g.to_string()))
        }),
        on_toggle_notification_group: Some({
            let gs = Arc::clone(&toggled_groups);
            Arc::new(move |g| gs.lock().unwrap().push(g.to_string()))
        }),
        on_clear_all_notifications: Some({
            let c = Arc::clone(&cleared_hits);
            Arc::new(move || {
                c.fetch_add(1, Ordering::SeqCst);
            })
        }),
        on_toggle_do_not_disturb: Some({
            let c = Arc::clone(&dnd_hits);
            Arc::new(move || {
                c.fetch_add(1, Ordering::SeqCst);
            })
        }),
        on_open_notification_settings: Some({
            let c = Arc::clone(&settings_hits);
            Arc::new(move || {
                c.fetch_add(1, Ordering::SeqCst);
            })
        }),
        ..Default::default()
    };

    let sample_icon = RgbaImage::new(2, 2, vec![255; 16]);
    let nc = NotificationCenterState {
        items: vec![
            NotificationItemView {
                id: 101,
                group_key: "electron.app.antigravity".into(),
                app_name: "Antigravity".into(),
                attribution: String::new(),
                title: "Antigravity".into(),
                body: "Agent finished: Task 1".into(),
                relative_time: "刚刚".into(),
                icon_key: "app:electron.app.antigravity".into(),
                icon: sample_icon.clone(),
            },
            NotificationItemView {
                id: 102,
                group_key: "electron.app.antigravity".into(),
                app_name: "Antigravity".into(),
                attribution: String::new(),
                title: "Antigravity".into(),
                body: "Agent finished: Task 2".into(),
                relative_time: "3 分钟前".into(),
                icon_key: "app:electron.app.antigravity".into(),
                icon: sample_icon,
            },
            NotificationItemView {
                id: 202,
                group_key: "edge:127.0.0.1".into(),
                app_name: "127.0.0.1".into(),
                attribution: "通过 Microsoft Edge".into(),
                title: "cef-rs-component".into(),
                body: "仓库变更提醒".into(),
                relative_time: "5 分钟前".into(),
                icon_key: "app:edge:127.0.0.1".into(),
                icon: None,
            },
        ],
        expanded_groups: Vec::new(),
        do_not_disturb: false,
        accessory_widgets: Vec::new(),
        aod_mode: false,
        locale: UiLocale::ZhCn,
    };

    let collapsed_sz =
        compute_popover_size_dip(&PopoverContent::NotificationCenter(nc.clone()));
    let empty_sz = compute_popover_size_dip(&PopoverContent::NotificationCenter(
        NotificationCenterState::default(),
    ));
    assert_eq!(collapsed_sz.0, NOTIFICATION_CENTER_WIDTH_DIP);
    assert!(collapsed_sz.1 > empty_sz.1);

    let mut st = PopoverState::new(PopoverContent::NotificationCenter(nc), callbacks);
    assert!(st.notification_icons.contains_key("app:electron.app.antigravity"));
    st.snap_open_settled();
    let mut rt = Runtime::new(st, popover_view, collapsed_sz, Env::new(true, 1.0));
    rt.frame(0.0);

    let click = |rt: &mut Runtime<PopoverState>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };

    // 1. Clicking notification body fires native activation callback without dismissing or expanding.
    click(&mut rt, "nc-card-open-0-0");
    assert_eq!(activated_ids.lock().unwrap().as_slice(), &[101]);

    // 2. Clicking `+1 个通知` expands the Antigravity group and grows popover height.
    click(&mut rt, "nc-group-expand-0");
    assert_eq!(
        toggled_groups.lock().unwrap().as_slice(),
        &["electron.app.antigravity"]
    );
    let expanded_sz = rt.state.size_dip();
    assert!(expanded_sz.1 > collapsed_sz.1);

    // 3. Rebuild runtime at expanded size and click single dismiss on second Antigravity card.
    let mut rt = Runtime::new(rt.state, popover_view, expanded_sz, Env::new(true, 1.0));
    rt.frame(0.0);
    click(&mut rt, "nc-dismiss-0-1");
    assert_eq!(dismissed_ids.lock().unwrap().as_slice(), &[102]);

    // 4. Toggle DND optimistically.
    click(&mut rt, "nc-toggle-dnd");
    assert_eq!(dnd_hits.load(Ordering::SeqCst), 1);

    // 5. Dismiss entire group 0 optimistically.
    click(&mut rt, "nc-group-dismiss-0");
    assert_eq!(
        dismissed_groups.lock().unwrap().as_slice(),
        &["electron.app.antigravity"]
    );
    assert!(matches!(
        &rt.state.content,
        PopoverContent::NotificationCenter(inner)
            if inner.items.len() == 1 && inner.items[0].id == 202
    ));

    // 6. Clear all optimistically -> transitions cleanly to empty state.
    let one_sz = rt.state.size_dip();
    let mut rt = Runtime::new(rt.state, popover_view, one_sz, Env::new(true, 1.0));
    rt.frame(0.0);
    click(&mut rt, "nc-clear-all");
    assert_eq!(cleared_hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::NotificationCenter(inner) if inner.items.is_empty()
    ));

    // 7. Open notification settings button fires callback.
    let mut rt_empty = Runtime::new(rt.state, popover_view, empty_sz, Env::new(true, 1.0));
    rt_empty.frame(0.0);
    click(&mut rt_empty, "nc-open-settings");
    assert_eq!(settings_hits.load(Ordering::SeqCst), 1);
}

#[test]
fn standalone_menubar_network_menu_supports_tab_switch_wifi_connect_password_and_wired_copy() {
    let saved_connects: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let pw_connects: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let disconnects = Arc::new(AtomicUsize::new(0));
    let wifi_toggles = Arc::new(AtomicUsize::new(0));
    let copied_ips: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sheet_changes: Arc<Mutex<Vec<Option<ControlCenterSheetKind>>>> =
        Arc::new(Mutex::new(Vec::new()));
    let wifi_settings_hits = Arc::new(AtomicUsize::new(0));
    let eth_settings_hits = Arc::new(AtomicUsize::new(0));

    let sc = Arc::clone(&saved_connects);
    let pc = Arc::clone(&pw_connects);
    let dc = Arc::clone(&disconnects);
    let wt = Arc::clone(&wifi_toggles);
    let ci = Arc::clone(&copied_ips);
    let sh = Arc::clone(&sheet_changes);
    let ws = Arc::clone(&wifi_settings_hits);
    let es = Arc::clone(&eth_settings_hits);

    let cc = ControlCenterState {
        ethernet_adapters: vec![EthernetAdapterViewItem {
            interface_index: 7,
            name: "Realtek Gaming 2.5GbE".into(),
            friendly_name: "以太网".into(),
            connected: true,
            admin_enabled: true,
            link_speed_bps: 2_500_000_000,
            speed_compact: "2.5 Gbps".into(),
            speed_detail: "2.5 Gbps".into(),
            ipv4_address: Some("192.168.1.42".into()),
            gateway_ipv4: Some("192.168.1.1".into()),
            dns_servers: vec!["223.5.5.5".into()],
            dhcp_enabled: true,
        }],
        ethernet_connected: true,
        ethernet_admin_enabled: true,
        ethernet_speed_label: Some("2.5 Gbps".into()),
        ethernet_tun_proxy_active: true,
        ethernet_tun_proxy_name: Some("Meta".into()),
        wifi_adapter_present: true,
        wifi_connected: true,
        wifi_ssid: Some("Studio-5G".into()),
        wifi_radio_on: true,
        wifi_signal_bars: Some(3),
        wifi_networks: vec![
            WifiNetworkViewItem {
                ssid: "Studio-5G".into(),
                signal_quality: 94,
                signal_bars: 3,
                secured: true,
                security_tag: "WPA3".into(),
                cipher_tag: "AES".into(),
                phy_generation: "Wi-Fi 6".into(),
                connected: true,
                has_profile: true,
                interface_guid_u128: 11,
            },
            WifiNetworkViewItem {
                ssid: "Home-Mesh".into(),
                signal_quality: 78,
                signal_bars: 3,
                secured: true,
                security_tag: "WPA2".into(),
                cipher_tag: "AES".into(),
                phy_generation: "Wi-Fi 5".into(),
                connected: false,
                has_profile: true,
                interface_guid_u128: 11,
            },
            WifiNetworkViewItem {
                ssid: "Guest-Lab".into(),
                signal_quality: 64,
                signal_bars: 2,
                secured: true,
                security_tag: "WPA2".into(),
                cipher_tag: "AES".into(),
                phy_generation: "Wi-Fi 6".into(),
                connected: false,
                has_profile: false,
                interface_guid_u128: 11,
            },
        ],
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let content = PopoverContent::NetworkMenu(NetworkMenuState {
        active_tab: NetworkMenuTab::Wifi,
        cc,
    });
    let sz = compute_popover_size_dip(&content);
    assert_eq!(sz, (NETWORK_POPOVER_WIDTH_DIP, NETWORK_POPOVER_HEIGHT_DIP));
    assert_eq!(popover_corner_radius_dip(&content), POPOVER_CORNER_RADIUS_DIP);

    let callbacks = PopoverCallbacks {
        on_wifi_connect_saved: Some(Arc::new(move |ssid, _| {
            sc.lock().unwrap().push(ssid.to_string());
        })),
        on_wifi_connect_password: Some(Arc::new(move |ssid, pw, _, _, _| {
            pc.lock()
                .unwrap()
                .push((ssid.to_string(), String::from_utf8_lossy(pw).into_owned()));
        })),
        on_wifi_disconnect: Some(Arc::new(move || {
            dc.fetch_add(1, Ordering::SeqCst);
        })),
        on_toggle_wifi: Some(Arc::new(move || {
            wt.fetch_add(1, Ordering::SeqCst);
        })),
        on_copy_ip: Some(Arc::new(move |ip| {
            ci.lock().unwrap().push(ip.to_string());
        })),
        on_cc_sheet_changed: Some(Arc::new(move |kind| {
            sh.lock().unwrap().push(kind);
        })),
        on_open_wifi_settings: Some(Arc::new(move || {
            ws.fetch_add(1, Ordering::SeqCst);
        })),
        on_open_ethernet_settings: Some(Arc::new(move || {
            es.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    };

    let mut st = PopoverState::new(content, callbacks);
    st.snap_open_settled();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);

    let click = |rt: &mut Runtime<PopoverState>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };

    // 1. Clicking saved Wi-Fi row invokes `on_wifi_connect_saved`.
    click(&mut rt, "cc-wifi-known-1");
    assert_eq!(saved_connects.lock().unwrap().as_slice(), &["Home-Mesh"]);

    // 2. Clicking secured unsaved Wi-Fi expands inline password drawer; Escape closes ONLY drawer.
    click(&mut rt, "cc-wifi-other-0");
    assert!(rt.state.is_wifi_password_open());
    assert!(rt.find("cc-wifi-password-drawer").is_some());
    assert!(rt.state.handle_escape_key(None));
    assert!(!rt.state.is_wifi_password_open());
    assert!(!rt.state.handle_escape_key(None));

    // 3. Re-open password drawer, enter password, click Join -> submits & zeroizes edit buffer.
    click(&mut rt, "cc-wifi-other-0");
    rt.update(|s, _| {
        s.wifi_password_edit = TextEdit::new("supersecret99");
    });
    rt.frame(1.0 / 60.0);
    click(&mut rt, "cc-wifi-password-join");
    assert_eq!(
        pw_connects.lock().unwrap().as_slice(),
        &[("Guest-Lab".to_string(), "supersecret99".to_string())]
    );
    assert!(!rt.state.is_wifi_password_open());
    assert!(rt.state.wifi_password_edit.text.is_empty());

    // 4. Disconnect button & footer Wi-Fi settings work directly inside standalone NetworkMenu.
    click(&mut rt, "cc-wifi-disconnect-0");
    assert_eq!(disconnects.load(Ordering::SeqCst), 1);
    click(&mut rt, "cc-sheet-settings-footer");
    assert_eq!(wifi_settings_hits.load(Ordering::SeqCst), 1);

    // 5. Switch to Wired tab via `[ 有线网络 ]` pill -> shows TUN badge, Copy IP, Ethernet footer.
    click(&mut rt, "cc-net-tab-wired");
    assert!(matches!(
        &rt.state.content,
        PopoverContent::NetworkMenu(nm) if nm.active_tab == NetworkMenuTab::Wired
    ));
    assert_eq!(
        sheet_changes.lock().unwrap().last(),
        Some(&Some(ControlCenterSheetKind::Wired))
    );
    assert!(rt.find("cc-wired-tun-badge").is_some());
    click(&mut rt, "cc-wired-copy-ip-0");
    assert_eq!(copied_ips.lock().unwrap().as_slice(), &["192.168.1.42"]);
    click(&mut rt, "cc-sheet-settings-footer");
    assert_eq!(eth_settings_hits.load(Ordering::SeqCst), 1);

    // 6. Switch back to Wi-Fi tab and toggle master switch.
    click(&mut rt, "cc-net-tab-wifi");
    click(&mut rt, "cc-sheet-master-toggle");
    assert_eq!(wifi_toggles.load(Ordering::SeqCst), 1);
}

#[test]
fn notification_center_bento_accessory_widgets_do_not_overlap_and_are_interactive() {
    use shell_widget_ir::{
        CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, WidgetBackground, WidgetHealthState,
        WidgetNode, WidgetSize, WidgetTree,
    };

    let menu_hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let aod_states: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let mut callbacks = PopoverCallbacks::default();
    let mh = Arc::clone(&menu_hits);
    callbacks.on_menu_action = Some(Arc::new(move |act: &str| {
        mh.lock().unwrap().push(act.to_string());
    }));
    let ah = Arc::clone(&aod_states);
    callbacks.on_toggle_nc_aod = Some(Arc::new(move |aod: bool| {
        ah.lock().unwrap().push(aod);
    }));

    let make_acc = |id: u64, wid: &str, title: &str| crate::widget_renderer::DesktopWidgetItemView {
        instance_id: id,
        widget_id: wid.to_string(),
        display_name: title.to_string(),
        enabled: true,
        tree: Some(std::sync::Arc::new(WidgetTree {
            manifest_id: wid.to_string(),
            size: WidgetSize::AccRect,
            background: if wid == "weather_air" {
                WidgetBackground::Gradient {
                    from_rgb: [20, 74, 156],
                    to_rgb: [44, 114, 198],
                    angle_deg: 160.0,
                }
            } else {
                WidgetBackground::SystemGlass
            },
            root: KeyedWidgetNode::new(
                "r",
                WidgetNode::Column {
                    gap_dip: 2.0,
                    padding_dip: 8.0,
                    align: CrossAlign::Start,
                    children: vec![KeyedWidgetNode::new(
                        "t",
                        WidgetNode::Text {
                            value: title.to_string(),
                            font: FontRole::Caption,
                            size_dip: 12.0,
                            bold: true,
                            tabular_nums: false,
                            max_lines: 1,
                            role: if wid == "weather_air" {
                                SemanticRole::OnColor
                            } else {
                                SemanticRole::Primary
                            },
                        },
                    )],
                },
            ),
            next_refresh_secs: 60,
            smart_relevance_score: 0.7,
            skeleton_loading: false,
        })),
        health: WidgetHealthState::Ok { render_us: 200 },
        ui_issues: Vec::new(),
    };

    let nc = NotificationCenterState {
        items: vec![NotificationItemView {
            id: 101,
            group_key: "electron.app.antigravity".into(),
            app_name: "Antigravity".into(),
            attribution: String::new(),
            title: "Antigravity".into(),
            body: "Agent finished: Rune Mac Shell Plan".into(),
            relative_time: "25 分钟前".into(),
            icon_key: "app:antigravity".into(),
            icon: None,
        }],
        expanded_groups: Vec::new(),
        do_not_disturb: false,
        accessory_widgets: vec![
            make_acc(201, "clock_calendar", "时钟与日程"),
            make_acc(202, "weather_air", "天气与空气"),
            make_acc(203, "batteries_devices", "电池与外设"),
            make_acc(204, "system_pulse", "系统遥测"),
        ],
        aod_mode: false,
        locale: UiLocale::ZhCn,
    };

    let sz = compute_popover_size_dip(&PopoverContent::NotificationCenter(nc.clone()));
    let mut st = PopoverState::new(PopoverContent::NotificationCenter(nc), callbacks);
    st.snap_open_settled();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);

    let els = rt.elements();
    let rect_of = |key: &str| {
        els.iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };

    let shelf = rect_of("nc-accessory-widgets");
    let list = rect_of("nc-list-viewport");
    assert!(
        shelf[1] + shelf[3] <= list[1] + 0.5,
        "accessory shelf bottom ({}) must never overlap notification list top ({})",
        shelf[1] + shelf[3],
        list[1]
    );

    for idx in 0..4 {
        let tile = rect_of(&format!("nc-acc-{idx}"));
        assert!(tile[0] >= shelf[0] - 0.5 && tile[0] + tile[2] <= shelf[0] + shelf[2] + 0.5);
        assert!(tile[1] >= shelf[1] - 0.5 && tile[1] + tile[3] <= shelf[1] + shelf[3] + 0.5);
    }

    let click = |rt: &mut Runtime<PopoverState>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };
    click(&mut rt, "nc-acc-1");
    click(&mut rt, "nc-edit-widgets");
    click(&mut rt, "nc-toggle-aod");
    assert_eq!(
        menu_hits.lock().unwrap().as_slice(),
        &["widgets:nc_tap:weather_air", "widgets:gallery"]
    );
    assert_eq!(aod_states.lock().unwrap().as_slice(), &[true]);
}

