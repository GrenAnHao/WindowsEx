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

