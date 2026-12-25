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
fn downloads_stack_popover_caps_15_items_handles_empty_and_dispatches_clicks() {
    use std::sync::Mutex;

    // 1. Cap at 15 visible entries even if 20 are supplied, and verify concentric corner radius.
    let many_items: Vec<DownloadsStackItem> = (0..20)
        .map(|i| {
            DownloadsStackItem::new(
                format!("report-{i:02}.pdf"),
                format!(r"C:\Users\Demo\Downloads\report-{i:02}.pdf"),
                i % 3 == 0,
                format!("{}m", i + 1),
            )
        })
        .collect();
    let full_content = PopoverContent::DownloadsStack {
        folder_title: "下载".to_string(),
        folder_path: r"C:\Users\Demo\Downloads".to_string(),
        items: many_items,
        error_or_empty_hint: None,
        locale: UiLocale::ZhCn,
    };
    assert_eq!(
        popover_corner_radius_dip(&full_content),
        POPOVER_MENU_CORNER_RADIUS_DIP
    );
    let (fw, fh) = compute_popover_size_dip(&full_content);
    assert_eq!(fw, DOWNLOADS_STACK_POPOVER_WIDTH_DIP);
    let expected_15_h = POPOVER_MENU_PADDING_DIP * 2.0
        + DOWNLOADS_STACK_HEADER_HEIGHT_DIP
        + POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP * 2.0
        + 15.0 * DOWNLOADS_STACK_ROW_HEIGHT_DIP
        + DOWNLOADS_STACK_FOOTER_HEIGHT_DIP;
    assert!((fh - expected_15_h).abs() < 1e-4);

    // 2. Click item row & "Open in Explorer" footer -> emits canonical actions + dismisses.
    let actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let actions_cb = Arc::clone(&actions);
    let dismissed = Arc::new(AtomicUsize::new(0));
    let dismissed_cb = Arc::clone(&dismissed);
    let mut st = PopoverState::new(
        full_content,
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                actions_cb.lock().unwrap().push(id.to_string());
            })),
            on_dismiss: Some(Arc::new(move || {
                dismissed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();
    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("downloads-stack-item-0").is_some());
    assert!(rt.presented("downloads-stack-item-14").is_some());
    assert!(
        rt.presented("downloads-stack-item-15").is_none(),
        "DownloadsStack popover must cap displayed items at 15"
    );

    let (ix, iy) = rt.find("downloads-stack-item-0").expect("item 0");
    rt.pointer_move(ix, iy);
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.016);
    let (fx, fy) = rt.find("downloads-stack-open-explorer").expect("footer");
    rt.pointer_move(fx, fy);
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(0.016);

    let log = actions.lock().unwrap().clone();
    assert_eq!(log.len(), 2);
    assert_eq!(
        parse_downloads_stack_action(&log[0]),
        Some(DownloadsStackAction::OpenItem(
            r"C:\Users\Demo\Downloads\report-00.pdf".to_string()
        ))
    );
    assert_eq!(
        parse_downloads_stack_action(&log[1]),
        Some(DownloadsStackAction::OpenFolder(
            r"C:\Users\Demo\Downloads".to_string()
        ))
    );
    assert_eq!(dismissed.load(Ordering::SeqCst), 2);

    // 3. Empty / unreachable folder renders dimmed disabled empty row above Open in Explorer.
    let empty_content = PopoverContent::DownloadsStack {
        folder_title: "Downloads".to_string(),
        folder_path: r"Z:\Missing".to_string(),
        items: Vec::new(),
        error_or_empty_hint: Some("Folder is unavailable".to_string()),
        locale: UiLocale::EnUs,
    };
    let empty_actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let empty_actions_cb = Arc::clone(&empty_actions);
    let empty_dismisses = Arc::new(AtomicUsize::new(0));
    let empty_dismisses_cb = Arc::clone(&empty_dismisses);
    let mut empty_st = PopoverState::new(
        empty_content,
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                empty_actions_cb.lock().unwrap().push(id.to_string());
            })),
            on_dismiss: Some(Arc::new(move || {
                empty_dismisses_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..PopoverCallbacks::default()
        },
    );
    empty_st.snap_open_settled();
    let esz = empty_st.window_size_dip();
    let mut ert = rune::Runtime::new(empty_st, popover_view, esz, rune::Env::new(true, 1.0));
    ert.frame(0.0);
    let (empty_rect, _) = ert
        .presented("downloads-stack-empty")
        .expect("downloads-stack-empty must be presented");
    assert!(ert.presented("downloads-stack-open-explorer").is_some());
    assert!(
        ert.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("downloads-stack-empty") && el.inert),
        "downloads-stack-empty row must be marked inert"
    );
    let (ex, ey) = (
        empty_rect[0] + empty_rect[2] * 0.5,
        empty_rect[1] + empty_rect[3] * 0.5,
    );
    ert.pointer_move(ex, ey);
    ert.pointer_down(ex, ey);
    ert.pointer_up(ex, ey);
    ert.frame(0.0);
    assert!(
        empty_actions.lock().unwrap().is_empty(),
        "clicking inert empty row must not trigger actions"
    );
    assert_eq!(
        empty_dismisses.load(Ordering::SeqCst),
        0,
        "clicking inert empty row must not dismiss popover"
    );
}

#[test]
fn window_fan_popover_caps_8_cards_hit_tests_hydrates_thumbnails_and_dispatches_select() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // 1. Cap at 8 cards even if 11 windows are provided, keeping arc stage width <= WINDOW_FAN_MAX_WIDTH_DIP.
    let cards_11: Vec<WindowFanCard> = (0..11)
        .map(|i| WindowFanCard::new(1000 + i as isize, format!("Document {i}"), i == 0, i == 2))
        .collect();
    let fan_11 = PopoverContent::WindowFan {
        app_id: "code".to_string(),
        app_name: "VS Code".to_string(),
        windows: cards_11,
        locale: UiLocale::EnUs,
    };
    let (w11, h11) = compute_popover_size_dip(&fan_11);
    assert!(w11 <= WINDOW_FAN_MAX_WIDTH_DIP + 1e-3);
    assert!(h11 >= 150.0);
    assert_eq!(popover_corner_radius_dip(&fan_11), WINDOW_FAN_CORNER_RADIUS_DIP);

    // 2. Render 3-card arc fan (active, minimized, fallback), hydrate thumbnail in place,
    //    test anti-oscillation hover lift & rotated hit-testing with shadow margin, and click cards.
    let sample_thumb = RgbaImage::new(160, 100, vec![90u8; 160 * 100 * 4]).unwrap();
    let sample_icon = RgbaImage::new(64, 64, vec![200u8; 64 * 64 * 4]).unwrap();
    let cards_3 = vec![
        WindowFanCard::new(101, "Main Workspace", true, false),
        WindowFanCard::new(102, "Minimized Notes", false, true)
            .with_thumbnail(Some(sample_thumb.clone())),
        WindowFanCard::new(103, "DRM Protected Video", false, false)
            .with_app_icon(Some(sample_icon)),
    ];
    let arc_layout = compute_window_fan_arc_layout(&cards_3);
    assert_eq!(arc_layout.rest_poses.len(), 3);
    assert!(arc_layout.rest_poses[0].angle_deg < 0.0);
    assert!(arc_layout.rest_poses[2].angle_deg > 0.0);

    let fan_3 = PopoverContent::WindowFan {
        app_id: "edge".to_string(),
        app_name: "Microsoft Edge".to_string(),
        windows: cards_3,
        locale: UiLocale::ZhCn,
    };

    let selected = Arc::new(Mutex::new(Vec::<(isize, bool)>::new()));
    let selected_cb = Arc::clone(&selected);
    let dismissed = Arc::new(AtomicUsize::new(0));
    let dismissed_cb = Arc::clone(&dismissed);

    let mut st = PopoverState::new(
        fan_3,
        PopoverCallbacks {
            on_dismiss: Some(Arc::new(move || {
                dismissed_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.set_on_window_fan_select(Some(Arc::new(move |hwnd, is_min| {
        selected_cb.lock().unwrap().push((hwnd, is_min));
    })));
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();

    // Hydrate card 0 thumbnail dynamically without bumping open_generation.
    let gen_before = st.open_generation;
    assert!(st.update_window_fan_thumbnail(101, sample_thumb));
    assert_eq!(st.open_generation, gen_before);

    // Pure rotated hit-testing accounts for shadow_margin_dip.
    let p1 = arc_layout.rest_poses[1];
    let card1_x = POPOVER_SHADOW_MARGIN_DIP + p1.center_x;
    let card1_y = POPOVER_SHADOW_MARGIN_DIP + p1.center_y - p1.height * 0.5;
    let hit = st
        .hit_test_window_fan_card_at(card1_x, card1_y)
        .expect("hit center arc card 1");
    assert_eq!(hit.index, 1);
    assert_eq!(hit.hwnd, 102);
    assert!(hit.is_minimized);

    // Anti-oscillation hover: hovering card 1 lifts it, and pointer inside lifted bottom stays sticky.
    st.update_window_fan_pointer(p1.center_x, p1.center_y - 10.0, None);
    let lifted = pose_on_arc(arc_layout.pivot_x, arc_layout.pivot_y, p1.angle_deg, p1.width, p1.height, 1.0);
    assert_eq!(
        hover_card_at(&arc_layout, &[0.0, 1.0, 0.0], Some(1), lifted.center_x, lifted.center_y - lifted.height * 0.9),
        Some(1)
    );
    st.snap_window_fan_hovered_for_scene(None);

    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("window-fan-card-0").is_some());
    assert!(rt.presented("window-fan-card-1").is_some());
    assert!(rt.presented("window-fan-card-2").is_some());
    assert!(rt.presented("window-fan-badge-active-0").is_some());
    assert!(rt.presented("window-fan-badge-min-1").is_some());
    assert!(rt.presented("window-fan-fallback-icon-2").is_some());

    let (c0x, c0y) = rt.find("window-fan-card-0").expect("card 0");
    rt.pointer_down(c0x, c0y);
    rt.pointer_up(c0x, c0y);
    rt.frame(1.0 / 60.0);
    let (c1x, c1y) = rt.find("window-fan-card-1").expect("card 1");
    rt.pointer_down(c1x, c1y);
    rt.pointer_up(c1x, c1y);
    rt.frame(1.0 / 60.0);

    assert_eq!(*selected.lock().unwrap(), vec![(101, false), (102, true)]);
    assert_eq!(dismissed.load(Ordering::SeqCst), 2);

    // Action ID parser fallback check.
    assert_eq!(
        parse_window_fan_action("window_fan:select:4242:1"),
        Some(WindowFanSelectAction {
            hwnd: 4242,
            is_minimized: true,
        })
    );
    assert_eq!(
        parse_window_fan_action("window_fan:select:4242:0"),
        Some(WindowFanSelectAction {
            hwnd: 4242,
            is_minimized: false,
        })
    );
}

#[test]
fn window_fan_single_card_upright_pose_and_hover_peek_callback_lifecycle() {
    use std::sync::Mutex;

    // 1. Single-window card sits centered and upright (`angle_deg == 0.0`).
    let single_cards = vec![WindowFanCard::new(701, "Windows PowerShell", true, false)];
    let single_layout = compute_window_fan_arc_layout(&single_cards);
    assert_eq!(single_layout.rest_poses.len(), 1);
    assert!((single_layout.rest_poses[0].angle_deg).abs() < 1e-5);

    // 2. Hover peek callback sequence across card sweep, leave, card click, and popover close.
    let cards = vec![
        WindowFanCard::new(501, "PowerShell 1", false, false),
        WindowFanCard::new(502, "PowerShell 2 (Minimized)", false, true),
        WindowFanCard::new(503, "decision-hub", true, false),
    ];
    let layout = compute_window_fan_arc_layout(&cards);
    let content = PopoverContent::WindowFan {
        app_id: "wt".to_string(),
        app_name: "Windows Terminal".to_string(),
        windows: cards,
        locale: UiLocale::ZhCn,
    };

    let hover_log = Arc::new(Mutex::new(Vec::<Option<(isize, bool)>>::new()));
    let hover_log_cb = Arc::clone(&hover_log);
    let mut st = PopoverState::new(content, PopoverCallbacks::default());
    st.set_on_window_fan_hover(Some(Arc::new(move |target| {
        hover_log_cb.lock().unwrap().push(target);
    })));
    st.snap_open_settled();

    let p2 = layout.rest_poses[2];
    let p1 = layout.rest_poses[1];
    let p0 = layout.rest_poses[0];

    // Enter card 2 -> emits once; duplicate move on card 2 emits nothing.
    assert!(st.update_window_fan_pointer(p2.center_x, p2.center_y - p2.height * 0.5, None));
    assert!(!st.update_window_fan_pointer(p2.center_x, p2.center_y - p2.height * 0.4, None));
    assert_eq!(st.hovered_window_fan_target(), Some((503, false)));

    // Sweep directly to card 1 (minimized) -> card 0 without intermediate `None`.
    assert!(st.update_window_fan_pointer(p1.center_x, p1.center_y - p1.height * 0.5, None));
    assert_eq!(st.hovered_window_fan_target(), Some((502, true)));
    assert!(st.update_window_fan_pointer(p0.center_x, p0.center_y - p0.height * 0.5, None));
    assert_eq!(st.hovered_window_fan_target(), Some((501, false)));

    // Pointer leaves stage -> emits `None` once.
    assert!(st.clear_window_fan_hover(None));
    assert!(!st.clear_window_fan_hover(None));
    assert_eq!(st.hovered_window_fan_target(), None);

    // Re-enter card 2 and close popover -> `close()` guarantees `None` teardown notification.
    assert!(st.update_window_fan_pointer(p2.center_x, p2.center_y - p2.height * 0.5, None));
    st.close();
    assert_eq!(st.hovered_window_fan_target(), None);

    assert_eq!(
        *hover_log.lock().unwrap(),
        vec![
            Some((503, false)),
            Some((502, true)),
            Some((501, false)),
            None,
            Some((503, false)),
            None,
        ]
    );
}

#[test]
fn window_fan_live_thumbnail_stream_replaces_frames_and_recycles_buffers() {
    let cards = vec![WindowFanCard::new(801, "Live Video", true, false)];
    let content = PopoverContent::WindowFan {
        app_id: "mpv".to_string(),
        app_name: "mpv".to_string(),
        windows: cards,
        locale: UiLocale::ZhCn,
    };
    let mut st = PopoverState::new(content, PopoverCallbacks::default());
    st.snap_open_settled();
    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("window-fan-fallback-monogram-0").is_some());
    assert!(rt.presented("window-fan-thumb-img-0").is_none());

    let frame1_bytes = [10u8, 80, 200, 255].repeat(16 * 10);
    let frame1 = RgbaImage::new(16, 10, frame1_bytes.clone()).expect("frame1");
    let bound_slot = Arc::new(std::sync::Mutex::new(None));
    let bound_slot_cb = Arc::clone(&bound_slot);
    rt.update(move |st, _| {
        *bound_slot_cb.lock().unwrap() = st.bind_window_fan_thumbnail_stream(801, frame1);
    });
    let px = bound_slot
        .lock()
        .unwrap()
        .clone()
        .expect("bound live thumbnail pixels");
    rt.frame(1.0 / 60.0);
    assert!(rt.presented("window-fan-thumb-img-0").is_some());
    assert_eq!(px.to_rgba(), Some((16, 10, frame1_bytes.clone())));

    // Streaming updates replace the shared Pixels buffer directly without rebuilding PopoverContent.
    let frame2_bytes = [220u8, 90, 20, 255].repeat(16 * 10);
    let mut spare = px.replace(16, 10, frame2_bytes.clone());
    assert_eq!(px.to_rgba(), Some((16, 10, frame2_bytes)));
    assert_eq!(spare.len(), frame1_bytes.len());

    spare.fill(0);
    for chunk in spare.as_chunks_mut::<4>().0 {
        *chunk = [40, 200, 110, 255];
    }
    let recycled_expected = spare.clone();
    let spare2 = px.replace(16, 10, spare);
    assert_eq!(px.to_rgba(), Some((16, 10, recycled_expected)));
    assert_eq!(spare2.len(), frame1_bytes.len());
}

#[test]
fn window_fan_select_fires_before_hover_clear_notify() {
    use std::sync::Mutex;

    let cards = vec![WindowFanCard::new(901, "Minimized Terminal", false, true)];
    let layout = compute_window_fan_arc_layout(&cards);
    let content = PopoverContent::WindowFan {
        app_id: "wt".to_string(),
        app_name: "Windows Terminal".to_string(),
        windows: cards,
        locale: UiLocale::ZhCn,
    };
    let events = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let ev_sel = Arc::clone(&events);
    let ev_hov = Arc::clone(&events);
    let mut st = PopoverState::new(content, PopoverCallbacks::default());
    st.set_on_window_fan_select(Some(Arc::new(move |_, _| {
        ev_sel.lock().unwrap().push("select");
    })));
    st.set_on_window_fan_hover(Some(Arc::new(move |target| {
        if target.is_none() {
            ev_hov.lock().unwrap().push("hover_none");
        } else {
            ev_hov.lock().unwrap().push("hover_some");
        }
    })));
    st.snap_open_settled();

    let p0 = layout.rest_poses[0];
    assert!(st.update_window_fan_pointer(p0.center_x, p0.center_y - p0.height * 0.5, None));
    st.emit_window_fan_select(901, true);
    assert_eq!(
        *events.lock().unwrap(),
        vec!["hover_some", "select", "hover_none"]
    );
}

#[test]
fn battery_popover_formats_power_flow_renders_all_modes_and_updates_in_place() {
    assert_eq!(format_watts_mw(0), "0 W");
    assert_eq!(format_watts_mw(4_620), "4.6 W");
    assert_eq!(format_watts_mw(16_700), "17 W");
    assert_eq!(format_duration_localized(5_400, false), "1h 30m");
    assert_eq!(format_duration_localized(5_400, true), "1 小时 30 分钟");
    assert_eq!(
        format_duration_for_locale(5_400, UiLocale::ZhTw),
        "1 小時 30 分鐘"
    );
    assert_eq!(
        format_duration_for_locale(5_400, UiLocale::ZhHk),
        "1 小時 30 分鐘"
    );
    assert_eq!(format_duration_for_locale(20, UiLocale::ZhTw), "不足 1 分鐘");
    assert_eq!(format_duration_for_locale(20, UiLocale::ZhHk), "不足 1 分鐘");
    assert_eq!(battery_wear_percent(68_000, 80_000), Some(15));
    assert_eq!(battery_wear_percent(80_000, 80_000), None);

    let discharging = BatteryPopoverState {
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
    };
    let content = PopoverContent::Battery(discharging.clone());
    assert_eq!(popover_corner_radius_dip(&content), POPOVER_CORNER_RADIUS_DIP);
    assert_eq!(
        compute_popover_size_dip(&content),
        (BATTERY_POPOVER_WIDTH_DIP, BATTERY_POPOVER_HEIGHT_DIP)
    );

    for (dark, rt_flag) in [(true, false), (false, false), (true, true)] {
        let mut st = PopoverState::new(content.clone(), PopoverCallbacks::default());
        st.dark = dark;
        st.set_reduce_transparency(rt_flag);
        st.snap_open_settled();
        let gen_before = st.open_generation;
        st.update_battery_popover(BatteryPopoverState {
            percent: Some(73),
            ..discharging.clone()
        });
        assert_eq!(st.open_generation, gen_before);
        let sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, popover_view, sz, rune::Env::new(dark, 1.5));
        rt.frame(0.0);
        assert!(rt.presented("popover-battery").is_some());
        assert!(rt.presented("battery-hero-percent").is_some());
        assert!(rt.presented("battery-tile-dc-in").is_some());
        assert!(rt.presented("battery-tile-total").is_some());
        assert!(rt.presented("battery-tile-flow").is_some());
        assert!(rt.presented("battery-breakdown-bar").is_some());
        assert!(rt.presented("battery-health-line").is_some());
    }
}

#[test]
fn widget_settings_popover_renders_themes_and_emits_weather_and_reminder_actions() {
    use shell_widget_ir::WidgetSize;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    let emitted = Arc::new(Mutex::new(Vec::<WidgetSettingsAction>::new()));
    let captured = Arc::clone(&emitted);

    let mut wx_settings = BTreeMap::new();
    wx_settings.insert("location_mode".to_string(), "auto".to_string());
    wx_settings.insert("city".to_string(), "上海".to_string());
    let ws_weather = WidgetSettingsState {
        card_id: Some(2),
        instance_id: 22,
        widget_id: "weather_air".to_string(),
        display_name: "天气与空气".to_string(),
        current_size: WidgetSize::Medium,
        supported_sizes: vec![
            WidgetSize::Small,
            WidgetSize::Medium,
            WidgetSize::Large,
            WidgetSize::AccCircular,
            WidgetSize::AccRect,
        ],
        settings: wx_settings,
        weather_detecting: false,
        weather_searching: false,
        weather_status_hint: Some("自动定位".to_string()),
        weather_search_results: vec![WidgetSettingsCityItem {
            name: "Tokyo".to_string(),
            subtitle: "Japan".to_string(),
            lat: 35.6762,
            lon: 139.6503,
        }],
        locale: UiLocale::ZhCn,
    };

    let content = PopoverContent::WidgetSettings(ws_weather);
    assert_eq!(
        compute_popover_size_dip(&content),
        (WIDGET_SETTINGS_WIDTH_DIP, WIDGET_SETTINGS_HEIGHT_DIP)
    );

    let cbs = PopoverCallbacks {
        on_widget_settings_action: Some(Arc::new(move |act| {
            captured.lock().unwrap().push(act);
        })),
        ..PopoverCallbacks::default()
    };

    for (dark, rt_flag) in [(true, false), (false, false), (true, true)] {
        let mut st = PopoverState::new(content.clone(), cbs.clone());
        st.dark = dark;
        st.set_reduce_transparency(rt_flag);
        st.snap_open_settled();
        let sz = st.window_size_dip();
        let mut rt = rune::Runtime::new(st, popover_view, sz, rune::Env::new(dark, 1.5));
        rt.frame(0.0);
        assert!(rt.presented("popover-widget-settings").is_some());
        assert!(rt.presented("wset-w-res-0").is_some());
        assert!(rt.presented("wset-sz-0").is_some());
        assert!(rt.presented("wset-sz-1").is_some());
        assert!(rt.presented("wset-sz-2").is_some());
        assert!(rt.presented("wset-sz-3").is_none());
        assert!(rt.presented("wset-done").is_some());
    }

    let mut st_wx = PopoverState::new(content, cbs.clone());
    crate::popover::widget_settings::emit_action(
        &mut st_wx,
        WidgetSettingsAction::SelectWeatherCity {
            instance_id: 22,
            city: "Tokyo".to_string(),
            lat: 35.6762,
            lon: 139.6503,
        },
    );
    if let PopoverContent::WidgetSettings(ws) = &st_wx.content {
        assert_eq!(ws.settings.get("location_mode").map(String::as_str), Some("manual"));
        assert_eq!(ws.settings.get("city").map(String::as_str), Some("Tokyo"));
        assert!(ws.weather_search_results.is_empty());
    } else {
        panic!("expected WidgetSettings content");
    }

    let rem_content = PopoverContent::WidgetSettings(WidgetSettingsState {
        card_id: Some(3),
        instance_id: 33,
        widget_id: "reminders_tasks".to_string(),
        display_name: "待办事项".to_string(),
        current_size: WidgetSize::Medium,
        supported_sizes: vec![
            WidgetSize::Small,
            WidgetSize::Medium,
            WidgetSize::Large,
            WidgetSize::AccCircular,
            WidgetSize::AccRect,
        ],
        settings: BTreeMap::new(),
        weather_detecting: false,
        weather_searching: false,
        weather_status_hint: None,
        weather_search_results: Vec::new(),
        locale: UiLocale::ZhCn,
    });
    let st_rem_render = PopoverState::new(rem_content.clone(), cbs.clone());
    let mut rt_rem = rune::Runtime::new(
        st_rem_render,
        popover_view,
        (WIDGET_SETTINGS_WIDTH_DIP, WIDGET_SETTINGS_HEIGHT_DIP),
        rune::Env::new(true, 1.5),
    );
    rt_rem.frame(0.0);
    assert!(rt_rem.presented("wset-rem-del-0").is_some());
    let mut st_rem_action = PopoverState::new(rem_content, cbs);
    crate::popover::widget_settings::emit_action(
        &mut st_rem_action,
        WidgetSettingsAction::RemoveReminderTask {
            instance_id: 33,
            index: 0,
        },
    );

    let log = emitted.lock().unwrap();
    assert!(matches!(log[0], WidgetSettingsAction::SelectWeatherCity { instance_id: 22, .. }));
    assert!(matches!(log[1], WidgetSettingsAction::RemoveReminderTask { instance_id: 33, index: 0 }));
}

