use std::sync::{Arc, Mutex};

use rune::{App, AppSpec, Env, Key, KeyEvent, Runtime};
use shell_ui::tokens::MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP;
use shell_ui::{
    AboutPcState, CC_PAD_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP,
    ControlCenterState, DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_BOTTOM_MARGIN_DIP,
    DOCK_CORNER_RADIUS_DIP, DOCK_DIVIDER_EXTRA_SPAN_DIP, DOCK_DIVIDER_SIDE_MARGIN_DIP,
    DOCK_DIVIDER_WIDTH_DIP, DOCK_DOT_GAP_DIP, DOCK_DOT_SIZE_DIP, DOCK_ICON_BASE_SIZE_DIP,
    DOCK_ICON_GAP_DIP, DOCK_MAX_SCALE, DOCK_PAD_BOTTOM_DIP, DOCK_PAD_TOP_DIP, DOCK_PAD_X_DIP,
    DOCK_PILL_HEIGHT_DIP, DOCK_WINDOW_HEIGHT_DIP, DockBoundsDip, DockCallbacks, DockItemState,
    DockState, MENUBAR_HEIGHT_DIP, MenuBarCallbacks, MenuBarPopoverTrigger, MenuBarState,
    POPOVER_CORNER_RADIUS_DIP, POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_MENU_MAX_WIDTH_DIP,
    POPOVER_MENU_MIN_WIDTH_DIP, PopoverCallbacks, PopoverContent, PopoverState,
    RecycleBinViewState, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks,
    SpotlightResultItem, SpotlightState, TrayClickEvent, TrayIconViewItem, UiLocale,
    build_apple_menu_items, build_trash_menu, build_window_menu_items, build_workspace_menu_items,
    compute_dock_fisheye, compute_dock_fisheye_with_trash, compute_dock_pill_bounds,
    compute_dock_pill_bounds_with_trash, compute_popover_size_dip, compute_spotlight_height_dip,
    dock_divider_offset_x, dock_poll, dock_slot_center_x, dock_view, format_localized_clock,
    gaussian_magnification, menubar_poll, menubar_view, pad_straight_rgba_to_square,
    popover_corner_radius_dip, popover_poll, popover_view, spotlight_view,
};

use crate::helpers::*;

#[test]
fn i18n_locale_toggle_codes_menus_trash_and_clock_formatting() {
    assert_eq!(UiLocale::default(), UiLocale::ZhCn);
    assert_eq!(UiLocale::ZhCn.toggle(), UiLocale::ZhTw);
    assert_eq!(UiLocale::ZhTw.toggle(), UiLocale::ZhHk);
    assert_eq!(UiLocale::ZhHk.toggle(), UiLocale::EnUs);
    assert_eq!(UiLocale::EnUs.toggle(), UiLocale::ZhCn);
    assert_eq!(UiLocale::ZhCn.code(), "zh-CN");
    assert_eq!(UiLocale::ZhTw.code(), "zh-TW");
    assert_eq!(UiLocale::ZhHk.code(), "zh-HK");
    assert_eq!(UiLocale::EnUs.code(), "en-US");

    assert_eq!(UiLocale::from_code("zh"), Some(UiLocale::ZhCn));
    assert_eq!(UiLocale::from_code("ZH-CN"), Some(UiLocale::ZhCn));
    assert_eq!(UiLocale::from_code("中文"), Some(UiLocale::ZhCn));
    assert_eq!(UiLocale::from_code("zh-tw"), Some(UiLocale::ZhTw));
    assert_eq!(UiLocale::from_code("ZH-Hant"), Some(UiLocale::ZhTw));
    assert_eq!(UiLocale::from_code("繁體中文"), Some(UiLocale::ZhTw));
    assert_eq!(UiLocale::from_code("zh-hk"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("zh-MO"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("香港繁體"), Some(UiLocale::ZhHk));
    assert_eq!(UiLocale::from_code("en"), Some(UiLocale::EnUs));
    assert_eq!(UiLocale::from_code("en-US"), Some(UiLocale::EnUs));
    assert_eq!(UiLocale::from_code("fr"), None);

    assert_eq!(UiLocale::ZhCn.trash_label(true, 0), "废纸篓（空）");
    assert_eq!(UiLocale::ZhCn.trash_label(false, 5), "废纸篓（5 项）");
    assert_eq!(UiLocale::ZhTw.trash_label(true, 0), "垃圾桶（空）");
    assert_eq!(UiLocale::ZhTw.trash_label(false, 5), "垃圾桶（5 個項目）");
    assert_eq!(UiLocale::ZhHk.trash_label(true, 0), "廢紙簍（空）");
    assert_eq!(UiLocale::ZhHk.trash_label(false, 5), "廢紙簍（5 個項目）");
    assert_eq!(UiLocale::EnUs.trash_label(true, 0), "Trash (Empty)");
    assert_eq!(UiLocale::EnUs.trash_label(false, 1), "Trash (1 item)");
    assert_eq!(UiLocale::EnUs.trash_label(false, 5), "Trash (5 items)");

    assert_eq!(
        format_localized_clock(UiLocale::ZhCn, 11, 26, 4, 10, 31),
        "11月26日 周四 10:31"
    );
    assert_eq!(
        format_localized_clock(UiLocale::ZhTw, 11, 26, 4, 10, 31),
        "11月26日 週四 10:31"
    );
    assert_eq!(
        format_localized_clock(UiLocale::EnUs, 11, 26, 4, 10, 31),
        "Thu Nov 26  10:31"
    );

    let apple_zh = build_apple_menu_items(UiLocale::ZhCn, true);
    let apple_tw = build_apple_menu_items(UiLocale::ZhTw, true);
    let apple_en = build_apple_menu_items(UiLocale::EnUs, true);
    assert_eq!(apple_zh.len(), apple_en.len());
    assert_eq!(apple_tw.len(), apple_en.len());

    let win_zh = build_window_menu_items(UiLocale::ZhCn, true, true);
    let win_tw = build_window_menu_items(UiLocale::ZhTw, true, true);
    let win_en = build_window_menu_items(UiLocale::EnUs, true, true);
    assert_eq!(win_zh.len(), win_en.len());
    assert_eq!(win_tw.len(), win_en.len());

    let ws_zh = build_workspace_menu_items(UiLocale::ZhCn, "Alt+Space", true, false);
    let ws_tw = build_workspace_menu_items(UiLocale::ZhTw, "Alt+Space", true, false);
    let ws_en = build_workspace_menu_items(UiLocale::EnUs, "Alt+Space", true, false);
    assert_eq!(ws_zh.len(), ws_en.len());
    assert_eq!(ws_tw.len(), ws_en.len());

    let (trash_title_zh, trash_items_zh) = build_trash_menu(UiLocale::ZhCn, false, 3);
    assert_eq!(trash_title_zh, "废纸篓（3 项）");
    assert_eq!(trash_items_zh.len(), 3);
    let (trash_title_tw, trash_items_tw) = build_trash_menu(UiLocale::ZhTw, false, 3);
    assert_eq!(trash_title_tw, "垃圾桶（3 個項目）");
    assert_eq!(trash_items_tw.len(), 3);
}

#[test]
fn dock_pill_bounds_symmetry_and_dimensions() {
    assert_eq!(DOCK_ICON_BASE_SIZE_DIP, 44.0);
    assert_eq!(DOCK_PAD_TOP_DIP, 9.0);
    assert_eq!(DOCK_DOT_GAP_DIP, 3.0);
    assert_eq!(DOCK_DOT_SIZE_DIP, 4.0);
    assert_eq!(DOCK_PAD_BOTTOM_DIP, 4.0);
    assert_eq!(DOCK_PAD_X_DIP, 10.0);
    assert_eq!(DOCK_CORNER_RADIUS_DIP, 19.0);
    assert_eq!(DOCK_PILL_HEIGHT_DIP, 64.0);
    assert_eq!(DOCK_AUTO_HIDE_OFFSET_Y_DIP, 106.0);

    let b = compute_dock_pill_bounds(1000.0, DOCK_WINDOW_HEIGHT_DIP, 7);
    let expected_w =
        DOCK_PAD_X_DIP * 2.0 + 7.0 * DOCK_ICON_BASE_SIZE_DIP + 6.0 * DOCK_ICON_GAP_DIP;
    assert!((b.width - expected_w).abs() < 1e-4);
    assert!((b.height - DOCK_PILL_HEIGHT_DIP).abs() < 1e-4);
    assert!((b.radius - DOCK_CORNER_RADIUS_DIP).abs() < 1e-4);
    assert!((b.x - (1000.0 - expected_w) * 0.5).abs() < 1e-4);
    assert!((b.y + b.height + DOCK_BOTTOM_MARGIN_DIP - DOCK_WINDOW_HEIGHT_DIP).abs() < 1e-4);
    assert!(b.contains(500.0, b.y + 10.0));
    assert!(!b.contains(10.0, 10.0));

    let bt = compute_dock_pill_bounds_with_trash(1000.0, DOCK_WINDOW_HEIGHT_DIP, 7);
    let expected_wt = expected_w
        + DOCK_ICON_GAP_DIP
        + DOCK_DIVIDER_EXTRA_SPAN_DIP
        + DOCK_ICON_BASE_SIZE_DIP;
    assert!((bt.width - expected_wt).abs() < 1e-4);
    let trash_right = dock_slot_center_x(7, 7) + DOCK_ICON_BASE_SIZE_DIP * 0.5;
    assert!(((bt.width - trash_right) - DOCK_PAD_X_DIP).abs() < 1e-4);
}

#[test]
fn dock_non_square_icons_pad_to_square_and_respect_capsule_padding_metrics() {
    // 1. Direct padding verification on tall (128x256) and wide (256x144) straight-alpha icons.
    let tall_raw = make_tall_recycle_bin_rgba(128, 256);
    let (tw, th, tall_sq) = pad_straight_rgba_to_square(128, 256, tall_raw.clone());
    assert_eq!((tw, th), (256, 256));
    assert_eq!(tall_sq.len(), 256 * 256 * 4);
    // Left [0..64) and right [192..256) padding margins must be 100% transparent.
    for y in 0..256usize {
        for x in 0..64usize {
            assert_eq!(&tall_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
        for x in 192..256usize {
            assert_eq!(&tall_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
    }

    let wide_raw = make_wide_terminal_rgba(256, 144);
    let (ww, wh, wide_sq) = pad_straight_rgba_to_square(256, 144, wide_raw.clone());
    assert_eq!((ww, wh), (256, 256));
    // Top [0..56) and bottom [200..256) padding margins must be 100% transparent.
    for x in 0..256usize {
        for y in 0..56usize {
            assert_eq!(&wide_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
        for y in 200..256usize {
            assert_eq!(&wide_sq[(y * 256 + x) * 4..][..4], &[0, 0, 0, 0]);
        }
    }

    // 2. Verify DockItemState + RecycleBinViewState normalize non-square inputs into square Pixels
    //    and exact presented capsule padding metrics (top=8, icon=44, dot_gap=4, dot=4, bottom=4, x=10).
    let mut items = demo_dock_items();
    let mut wide_item = DockItemState::with_straight_rgba("wide-term", "Terminal Wide", 256, 144, wide_raw);
    wide_item.is_running = true;
    assert_eq!(wide_item.icon.size(), (256, 256));
    items[3] = wide_item;

    let mut trash = RecycleBinViewState {
        is_empty: false,
        item_count: 4,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };
    trash.set_straight_rgba(128, 256, tall_raw);
    assert!(trash.has_icon);
    assert_eq!(trash.icon.size(), (256, 256));

    let mut state = DockState::new(items, DockCallbacks::default(), (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    state.set_recycle_bin(trash);

    let mut rt = Runtime::new(
        state,
        dock_view,
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let pill = rt.presented("dock-pill-bg").expect("dock-pill-bg").0;
    let first_img = rt.presented("dock-img-explorer").expect("first icon").0;
    let first_dot = rt.presented("dock-dot-explorer").expect("first dot").0;
    let wide_img = rt.presented("dock-img-wide-term").expect("wide icon").0;
    let trash_btn = rt.presented("dock-btn-recycle-bin").expect("trash button").0;
    let trash_img = rt.presented("dock-img-recycle-bin").expect("trash icon").0;
    let divider = rt.presented("dock-divider").expect("divider").0;

    assert!((pill[3] - 64.0).abs() < 0.1, "pill height must be 64.0, got {}", pill[3]);
    assert!((first_img[2] - 44.0).abs() < 0.1 && (first_img[3] - 44.0).abs() < 0.1);
    assert!((wide_img[2] - 44.0).abs() < 0.1 && (wide_img[3] - 44.0).abs() < 0.1);
    assert!((trash_btn[2] - 44.0).abs() < 0.1 && (trash_btn[3] - 44.0).abs() < 0.1);
    assert!((trash_img[2] - 44.0).abs() < 0.1 && (trash_img[3] - 44.0).abs() < 0.1);

    // Exact vertical padding budget: top=9, icon=44, dot_gap=3, dot=4, bottom=4.
    let top_pad = first_img[1] - pill[1];
    let dot_gap = first_dot[1] - (first_img[1] + first_img[3]);
    let bot_pad = (pill[1] + pill[3]) - (first_dot[1] + first_dot[3]);
    assert!((top_pad - 9.0).abs() < 0.1, "expected 9.0 top pad, got {top_pad}");
    assert!((dot_gap - 3.0).abs() < 0.1, "expected 3.0 dot gap, got {dot_gap}");
    assert!((first_dot[2] - 4.0).abs() < 0.1 && (first_dot[3] - 4.0).abs() < 0.1);
    assert!((bot_pad - 4.0).abs() < 0.1, "expected 4.0 bottom pad, got {bot_pad}");

    // Symmetric horizontal end-cap padding = 10.0 DIP.
    let left_pad = first_img[0] - pill[0];
    let right_pad = (pill[0] + pill[2]) - (trash_btn[0] + trash_btn[2]);
    assert!((left_pad - 10.0).abs() < 0.1, "expected 10.0 left pad, got {left_pad}");
    assert!((right_pad - 10.0).abs() < 0.1, "expected 10.0 right pad, got {right_pad}");

    // Divider vertically centered on the 44x44 icons.
    let icon_cy = first_img[1] + first_img[3] * 0.5;
    let div_cy = divider[1] + divider[3] * 0.5;
    assert!((icon_cy - div_cy).abs() < 0.1, "divider not centered with icons: {div_cy} vs {icon_cy}");
}

#[test]
fn gaussian_fisheye_curve_and_divider_non_overlapping_spread() {
    assert!((gaussian_magnification(0.0) - DOCK_MAX_SCALE).abs() < 1e-5);
    let near = gaussian_magnification(50.0);
    let far = gaussian_magnification(100.0);
    assert!(near < DOCK_MAX_SCALE && near > far && far > 1.0);
    assert!((gaussian_magnification(200.0) - 1.0).abs() < 1e-5);

    let rest = compute_dock_fisheye(7, None);
    assert_eq!(rest.len(), 7);
    assert!(
        rest.iter()
            .all(|&(s, ox, oy)| s == 1.0 && ox == 0.0 && oy == 0.0)
    );

    let trash_cx = dock_slot_center_x(7, 7);
    let mag = compute_dock_fisheye_with_trash(7, Some(trash_cx));
    assert_eq!(mag.len(), 8);
    // Continuous analytical integral averages magnification across the slot span, peaking just
    // below the point maximum and strictly above every neighbor.
    assert!(
        mag[7].0 > 1.44 && mag[7].0 <= DOCK_MAX_SCALE + 1e-5,
        "hovered trash integral scale out of range: {}",
        mag[7].0
    );
    assert!(mag[7].0 > mag[6].0 && mag[6].0 > mag[5].0);

    let div_ox = dock_divider_offset_x(&mag, 7);
    let div_rest_left = DOCK_PAD_X_DIP
        + 7.0 * (DOCK_ICON_BASE_SIZE_DIP + DOCK_ICON_GAP_DIP)
        + (DOCK_DIVIDER_SIDE_MARGIN_DIP - DOCK_ICON_GAP_DIP);
    let div_shifted_left = div_rest_left + div_ox;

    let last_app_right =
        dock_slot_center_x(6, 7) + mag[6].1 + 0.5 * DOCK_ICON_BASE_SIZE_DIP * mag[6].0;
    let trash_left =
        dock_slot_center_x(7, 7) + mag[7].1 - 0.5 * DOCK_ICON_BASE_SIZE_DIP * mag[7].0;

    let left_gap = div_shifted_left - last_app_right;
    let right_gap = trash_left - (div_shifted_left + DOCK_DIVIDER_WIDTH_DIP);
    assert!(
        left_gap > DOCK_DIVIDER_SIDE_MARGIN_DIP - 0.5 && right_gap > DOCK_DIVIDER_SIDE_MARGIN_DIP - 0.5,
        "divider must keep clean positive clearance on both sides under continuous integral: left={left_gap}, right={right_gap}"
    );
    assert!(
        (left_gap - right_gap).abs() < 2.5,
        "divider must stay centered inside its continuously expanded channel: left={left_gap}, right={right_gap}"
    );
}

#[test]
fn dock_click_context_anchor_recycle_bin_i18n_and_autohide_spring() {
    let clicked = Arc::new(Mutex::new(Vec::<String>::new()));
    let sec_clicked = Arc::new(Mutex::new(Vec::<(String, f32)>::new()));
    let trash_clicked = Arc::new(Mutex::new(Vec::<(bool, f32)>::new()));
    let bounds_log = Arc::new(Mutex::new(Vec::<DockBoundsDip>::new()));

    let clicked_cb = clicked.clone();
    let sec_cb = sec_clicked.clone();
    let trash_cb = trash_clicked.clone();
    let bounds_cb = bounds_log.clone();

    let callbacks = DockCallbacks {
        on_click_app: Some(Arc::new(move |id| {
            clicked_cb.lock().unwrap().push(id.to_string());
        })),
        on_secondary_click_app: Some(Arc::new(move |id, anchor_x| {
            sec_cb.lock().unwrap().push((id.to_string(), anchor_x));
        })),
        on_recycle_bin_click: Some(Arc::new(move |is_right, anchor_x| {
            trash_cb.lock().unwrap().push((is_right, anchor_x));
        })),
        on_bounds_changed: Some(Arc::new(move |b| {
            bounds_cb.lock().unwrap().push(b);
        })),
        ..Default::default()
    };

    let mut state = DockState::new(demo_dock_items(), callbacks, (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    state.set_recycle_bin(RecycleBinViewState {
        is_empty: false,
        item_count: 3,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });

    let mut spec = AppSpec::new(
        "Dock Test",
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    );
    spec.poll = Some(dock_poll);
    let mut rt =
        App::new(spec).headless_runtime((1000.0, DOCK_WINDOW_HEIGHT_DIP), Env::new(true, 2.0));
    rt.state = state;
    rt.frame(0.0);

    let (nx, ny) = rt.find("dock-btn-notes").expect("find notes dock button");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(1.0 / 60.0);
    assert_eq!(clicked.lock().unwrap().as_slice(), &["notes"]);
    assert!(
        !rt.state.has_active_bounce(),
        "UI press must defer launch bounce to shell-app on_cold_launch"
    );
    let notes_idx = rt
        .state
        .find_live_app_index("notes")
        .expect("notes live index");
    rt.state.trigger_launch_bounce(notes_idx);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.has_active_bounce());

    let (cx, cy) = rt.find("dock-btn-cursor").expect("find cursor dock button");
    rt.pointer_move(cx, cy);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    let (cx_settled, cy_settled) = rt.find("dock-btn-cursor").expect("find settled cursor btn");
    rt.secondary_down(cx_settled, cy_settled);
    rt.secondary_up(cx_settled, cy_settled);
    rt.frame(1.0 / 60.0);
    let sec = sec_clicked.lock().unwrap().clone();
    assert_eq!(sec.len(), 1);
    assert_eq!(sec[0].0, "cursor");
    assert!((sec[0].1 - cx_settled).abs() < 2.0);

    // Hover Recycle Bin: verifies localized Chinese tooltip + live switch to English!
    let (rx, ry) = rt.find("dock-btn-recycle-bin").expect("find recycle bin");
    rt.pointer_move(rx, ry);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.recycle_bin.tooltip_text(), "废纸篓（3 项）");
    rt.state.set_locale(UiLocale::EnUs);
    assert_eq!(rt.state.recycle_bin.tooltip_text(), "Trash (3 items)");

    let (rx_settled, ry_settled) = rt
        .find("dock-btn-recycle-bin")
        .expect("find settled recycle bin");
    rt.pointer_down(rx_settled, ry_settled);
    rt.pointer_up(rx_settled, ry_settled);
    rt.frame(1.0 / 60.0);
    rt.secondary_down(rx_settled, ry_settled);
    rt.secondary_up(rx_settled, ry_settled);
    rt.frame(1.0 / 60.0);
    let tc = trash_clicked.lock().unwrap().clone();
    assert_eq!(tc.len(), 2);
    assert!(!tc[0].0);
    assert!(tc[1].0);

    let rest_y = rt.state.current_resting_bounds().y;
    bounds_log.lock().unwrap().clear();
    rt.state.set_auto_hidden(true);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    let hidden_bounds = rt.state.current_animated_bounds();
    assert!((hidden_bounds.y - (rest_y + DOCK_AUTO_HIDE_OFFSET_Y_DIP)).abs() < 0.25);
    assert!(bounds_log.lock().unwrap().len() >= 5);

    rt.state.set_auto_hidden(false);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert!((rt.state.current_animated_bounds().y - rest_y).abs() < 0.25);
}

#[test]
fn dock_running_dots_stay_on_baseline_outer_hover_persists_and_pill_springs_incrementally() {
    let bounds_log = Arc::new(Mutex::new(Vec::<DockBoundsDip>::new()));
    let bounds_cb = bounds_log.clone();
    let callbacks = DockCallbacks {
        on_bounds_changed: Some(Arc::new(move |b| {
            bounds_cb.lock().unwrap().push(b);
        })),
        ..Default::default()
    };
    let state = DockState::new(demo_dock_items(), callbacks, (1000.0, DOCK_WINDOW_HEIGHT_DIP));
    let mut rt = Runtime::new(
        state,
        dock_view,
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let rest_bounds = rt.state.current_resting_bounds();
    let dot_rest_y = rt.presented("dock-dot-terminal").expect("terminal dot").0[1];
    bounds_log.lock().unwrap().clear();

    let (tx, ty) = rt.find("dock-btn-terminal").expect("find terminal icon");
    rt.pointer_move(tx, ty);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.hovered_index, Some(3));
    assert!(!rt.state.is_pill_animating());

    let log = bounds_log.lock().unwrap().clone();
    assert!(log.len() >= 5);
    assert!(log.first().unwrap().width < log.last().unwrap().width - 10.0);
    assert!(log.last().unwrap().width > rest_bounds.width + 30.0);

    for key in [
        "dock-dot-explorer",
        "dock-dot-cursor",
        "dock-dot-edge",
        "dock-dot-terminal",
        "dock-dot-music",
    ] {
        let dot_y = rt.presented(key).expect(key).0[1];
        assert!(
            (dot_y - dot_rest_y).abs() < 0.05,
            "dot {key} lifted off baseline: rest={dot_rest_y}, hovered={dot_y}"
        );
    }

    let expanded_left_x = log.last().unwrap().x + 6.0;
    assert!(expanded_left_x < rest_bounds.x);
    rt.pointer_move(expanded_left_x, ty);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.hovered_index, Some(0));

    rt.pointer_move(10.0, 10.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.hovered_index, None);
    assert!((rt.state.current_animated_bounds().width - rest_bounds.width).abs() < 0.2);
}

#[test]
fn menubar_icon_only_right_cluster_tray_and_i18n() {
    let triggers = Arc::new(Mutex::new(Vec::<MenuBarPopoverTrigger>::new()));
    let tray_events = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));

    let t_cb = triggers.clone();
    let tr_cb = tray_events.clone();

    let state = MenuBarState {
        active_app_name: "Cursor".to_string(),
        active_window_title: "shell-ui — menubar.rs".to_string(),
        active_trigger: None,
        tray_items: demo_tray_items(),
        tray_expanded: false,
        volume_percent: 60,
        is_muted: true,
        battery_percent: Some(88),
        is_charging: true,
        memory_percent: 42,
        clock_text: "11月26日 周四 10:31".to_string(),
        dark: true,
        locale: UiLocale::ZhCn,
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |ev| t_cb.lock().unwrap().push(ev))),
            on_tray_click: Some(Arc::new(move |id, ev| {
                tr_cb.lock().unwrap().push((id.to_string(), ev))
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Verify standalone Volume & MEM buttons are absent and Battery sits left of 28x25 Control Center.
    assert!(rt.find("menubar-volume").is_none());
    assert!(rt.find("menubar-volume-text").is_none());
    assert!(rt.find("menubar-mem").is_none());
    let batt_rect = rt.presented("menubar-battery").expect("battery rect").0;
    let cc_rect = rt
        .presented("menubar-control-center")
        .expect("cc rect")
        .0;
    assert!(
        (cc_rect[0] - (batt_rect[0] + batt_rect[2])).abs() < 0.1,
        "battery must sit immediately left of Control Center: batt={batt_rect:?}, cc={cc_rect:?}"
    );
    assert!(
        (cc_rect[2] - 26.0).abs() < 0.1
            && (cc_rect[3] - MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP).abs() < 0.1
    );

    for key in [
        "menubar-shell-btn",
        "menubar-item-Window",
        "menubar-item-Workspace",
        "menubar-control-center",
        "menubar-clock",
    ] {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        if key == "menubar-clock" {
            assert!(rt.state.is_clock_hit_dip(x, y));
        }
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
    assert!(
        triggers.lock().unwrap().is_empty(),
        "MenuBar popover triggers must be driven single-channel via Win32 MenuSessionFsm"
    );

    // Chevron expands >6 tray items.
    assert!(rt.find("menubar-tray-item-onedrive").is_none());
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("find tray chevron");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.tray_expanded);
    let (ox, oy) = rt
        .find("menubar-tray-item-onedrive")
        .expect("onedrive now visible");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);
    rt.secondary_down(ox, oy);
    rt.secondary_up(ox, oy);
    rt.frame(1.0 / 60.0);
    let te = tray_events.lock().unwrap().clone();
    assert_eq!(te[0], ("onedrive".to_string(), TrayClickEvent::LeftClick));
    assert_eq!(te[1], ("onedrive".to_string(), TrayClickEvent::RightClick));
}

#[test]
fn menubar_21_tray_icons_promoted_collapsed_and_expanded_overflow_guard() {
    // Build 21 tray icons: 15 unpromoted overflow icons [0..15] + 6 promoted icons at the tail [15..21]
    // (matching `UiIconStore::build_tray_items`'s reversed tail-promoted order).
    let mut tray_21 = Vec::with_capacity(21);
    for i in 0..15 {
        tray_21.push(TrayIconViewItem::new(
            format!("overflow-{i}"),
            format!("Overflow App {i}"),
        ));
    }
    for p in 0..6 {
        tray_21.push(TrayIconViewItem::new(
            format!("promoted-{p}"),
            format!("Promoted App {p}"),
        ));
    }

    for &bar_w in &[1280.0_f32, 1706.0_f32] {
        let state = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "very_long_workspace_window_title_that_must_never_collide.rs"
                .to_string(),
            active_trigger: None,
            tray_items: tray_21.clone(),
            tray_expanded: false,
            volume_percent: 68,
            is_muted: false,
            battery_percent: Some(92),
            is_charging: true,
            memory_percent: 35,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };

        let mut rt = Runtime::new(
            state,
            menubar_view,
            (bar_w, MENUBAR_HEIGHT_DIP),
            Env::new(true, 1.5),
        );
        rt.poll = Some(menubar_poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            (rt.state.window_width_dip - bar_w).abs() < 0.5,
            "on_layout must record window_width_dip={bar_w}, got {}",
            rt.state.window_width_dip
        );

        // 1. Collapsed: exact 6 promoted tail icons shown, 0..15 hidden!
        for i in 0..15 {
            assert!(
                rt.find(&format!("menubar-tray-item-overflow-{i}"))
                    .is_none(),
                "overflow-{i} should be collapsed on {bar_w}"
            );
        }
        for p in 0..6 {
            assert!(
                rt.find(&format!("menubar-tray-item-promoted-{p}"))
                    .is_some(),
                "promoted-{p} must be visible when collapsed on {bar_w}"
            );
        }

        // 2. Click `[ < ]` chevron to expand on `bar_w` (`1280.0` and `1706.0`) -> zero overlap!
        let (cx, cy) = rt.find("menubar-tray-chevron").expect("find chevron");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.tray_expanded);

        let shell_rect = rt.presented("menubar-shell-btn").expect("shell btn").0;
        let app_rect = rt.presented("menubar-app-name").expect("app name").0;
        let win_rect = rt.presented("menubar-item-Window").expect("window btn").0;
        let ws_rect = rt
            .presented("menubar-item-Workspace")
            .expect("workspace btn")
            .0;
        let left_rect = rt.presented("menubar-left").expect("left cluster").0;
        let right_rect = rt.presented("menubar-right").expect("right cluster").0;

        assert!(shell_rect[2] >= 20.0 && app_rect[2] >= 30.0 && win_rect[2] >= 30.0 && ws_rect[2] >= 40.0);
        let workspace_right = ws_rect[0] + ws_rect[2];
        let left_cluster_right = left_rect[0] + left_rect[2];
        let right_cluster_left = right_rect[0];
        assert!(
            workspace_right <= right_cluster_left,
            "bar_w={bar_w}: workspace_right ({workspace_right}) overlapped right_cluster_left ({right_cluster_left})"
        );
        assert!(
            left_cluster_right <= right_cluster_left,
            "bar_w={bar_w}: left_cluster_right ({left_cluster_right}) overlapped right_cluster_left ({right_cluster_left})"
        );

        // Promoted icons remain visible when expanded too.
        for p in 0..6 {
            assert!(
                rt.find(&format!("menubar-tray-item-promoted-{p}"))
                    .is_some()
            );
        }
    }

    // 3. Stress-test 35 tray icons already expanded on a narrow 1280 DIP bar from frame 0 -> capped cleanly!
    let mut tray_35 = Vec::with_capacity(35);
    for i in 0..29 {
        tray_35.push(TrayIconViewItem::new(format!("ov-{i}"), format!("Ov {i}")));
    }
    for p in 0..6 {
        tray_35.push(TrayIconViewItem::new(format!("pr-{p}"), format!("Pr {p}")));
    }
    let narrow_expanded = MenuBarState {
        active_app_name: "Microsoft Edge".to_string(),
        active_window_title: "Super long document title in narrow 1280 DIP window".to_string(),
        tray_items: tray_35,
        tray_expanded: true,
        battery_percent: Some(100),
        is_charging: true,
        ..Default::default()
    };
    let mut rt_narrow = Runtime::new(
        narrow_expanded,
        menubar_view,
        (1280.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt_narrow.frame(0.0);
    let ws_r = rt_narrow
        .presented("menubar-item-Workspace")
        .expect("ws")
        .0;
    let right_r = rt_narrow.presented("menubar-right").expect("right").0;
    assert!(ws_r[0] + ws_r[2] <= right_r[0]);
    assert!(rt_narrow.find("menubar-tray-item-ov-0").is_none());
    assert!(rt_narrow.find("menubar-tray-item-pr-5").is_some());
}

#[test]
fn popover_bento_control_center_exact_geometry_slider_and_locale_switch() {
    let menu_actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let volumes = Arc::new(Mutex::new(Vec::<u8>::new()));
    let locales = Arc::new(Mutex::new(Vec::<UiLocale>::new()));
    let flags = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    let m_cb = menu_actions.clone();
    let v_cb = volumes.clone();
    let l_cb = locales.clone();
    let f1 = flags.clone();
    let f2 = flags.clone();
    let f3 = flags.clone();

    let callbacks = PopoverCallbacks {
        on_menu_action: Some(Arc::new(move |id| m_cb.lock().unwrap().push(id.to_string()))),
        on_volume_change: Some(Arc::new(move |v| v_cb.lock().unwrap().push(v))),
        on_set_locale: Some(Arc::new(move |loc| l_cb.lock().unwrap().push(loc))),
        on_toggle_autohide: Some(Arc::new(move || f1.lock().unwrap().push("autohide"))),
        on_media_play_pause: Some(Arc::new(move || f2.lock().unwrap().push("play_pause"))),
        on_dismiss: Some(Arc::new(move || f3.lock().unwrap().push("dismiss"))),
        ..Default::default()
    };

    let cc_content = PopoverContent::ControlCenter(ControlCenterState {
        volume_percent: 0,
        is_muted: true,
        media_title: Some("we never beat".to_string()),
        media_artist: Some("秋落雨".to_string()),
        media_artwork: None,
        media_is_playing: false,
        cpu_percent: 2,
        memory_percent: 31,
        dock_auto_hide: true,
        desktop_icons_visible: false,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });
    assert_eq!(popover_corner_radius_dip(&cc_content), POPOVER_CORNER_RADIUS_DIP);
    assert_eq!(POPOVER_CORNER_RADIUS_DIP, 20.0);

    let (cc_w, cc_h) = compute_popover_size_dip(&cc_content);
    assert_eq!(cc_w, CONTROL_CENTER_WIDTH_DIP);
    assert_eq!(cc_w, 320.0);
    assert_eq!(cc_h, CONTROL_CENTER_TOTAL_HEIGHT_DIP);
    assert_eq!(cc_h, 462.0);

    let mut state = PopoverState::new(cc_content.clone(), callbacks);
    state.open(cc_content);

    let mut rt = Runtime::new(state, popover_view, (cc_w, cc_h), Env::new(true, 2.0));
    rt.frame(0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }

    // 1. Exact pixel-budget verification: symmetric 10.0 DIP padding on all 4 sides, zero clipping/slack!
    let row1_rect = rt.presented("cc-bento-row1").expect("row1").0;
    let footer_rect = rt.presented("cc-footer-row").expect("footer").0;
    assert!(
        (row1_rect[0] - CC_PAD_DIP).abs() < 0.1 && (row1_rect[1] - CC_PAD_DIP).abs() < 0.1,
        "expected top-left inset ({CC_PAD_DIP}, {CC_PAD_DIP}), got ({}, {})",
        row1_rect[0],
        row1_rect[1]
    );
    assert!(
        ((row1_rect[0] + row1_rect[2]) - (cc_w - CC_PAD_DIP)).abs() < 0.1,
        "expected right edge {}, got {}",
        cc_w - CC_PAD_DIP,
        row1_rect[0] + row1_rect[2]
    );
    assert!(
        ((footer_rect[1] + footer_rect[3]) - (cc_h - CC_PAD_DIP)).abs() < 0.1,
        "expected bottom edge {} (cc_h - {CC_PAD_DIP}), got {}",
        cc_h - CC_PAD_DIP,
        footer_rect[1] + footer_rect[3]
    );

    // 2. At 0% volume, 20x20 thumb is concentrically inset 2.0 DIP inside left rounded cap!
    let slider_rect = rt.presented("cc-volume-slider").expect("slider").0;
    let thumb0_rect = rt.presented("cc-volume-thumb").expect("thumb at 0%").0;
    assert!(
        (thumb0_rect[0] - (slider_rect[0] + 2.0)).abs() < 0.1,
        "thumb at 0% poked out: thumb_x={} slider_x={}",
        thumb0_rect[0],
        slider_rect[0]
    );

    // 3. Drag volume slider to right end -> 100% thumb stays 2.0 DIP inside right rounded cap!
    let (sx, sy) = rt.find("cc-volume-slider").expect("find slider");
    rt.pointer_down(sx + 60.0, sy);
    rt.pointer_move(sx + 150.0, sy);
    rt.pointer_up(sx + 150.0, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(*volumes.lock().unwrap().last().unwrap(), 100);
    let thumb100_rect = rt.presented("cc-volume-thumb").expect("thumb at 100%").0;
    assert!(
        ((thumb100_rect[0] + thumb100_rect[2]) - (slider_rect[0] + slider_rect[2] - 2.0)).abs()
            < 0.1,
        "thumb at 100% poked out: thumb_right={} slider_right={}",
        thumb100_rect[0] + thumb100_rect[2],
        slider_rect[0] + slider_rect[2]
    );

    // 4. Click Play/Pause, Auto-Hide, and Language Switch (`EN` -> `中文`)!
    let (px, py) = rt.find("cc-media-play-pause").expect("find play/pause");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    let (ax, ay) = rt.find("cc-toggle-autohide").expect("find autohide");
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    let (ex, ey) = rt.find("cc-lang-en").expect("find EN segment");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(1.0 / 60.0);

    assert!(flags.lock().unwrap().contains(&"play_pause"));
    assert!(flags.lock().unwrap().contains(&"autohide"));
    assert_eq!(locales.lock().unwrap().as_slice(), &[UiLocale::EnUs]);
    assert_eq!(rt.state.locale, UiLocale::EnUs);

    let (zx, zy) = rt.find("cc-lang-zh").expect("find ZH segment");
    rt.pointer_down(zx, zy);
    rt.pointer_up(zx, zy);
    rt.frame(1.0 / 60.0);
    let (tx, ty) = rt.find("cc-lang-zh-tw").expect("find ZH-TW segment");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    let (hx, hy) = rt.find("cc-lang-zh-hk").expect("find ZH-HK segment");
    rt.pointer_down(hx, hy);
    rt.pointer_up(hx, hy);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        locales.lock().unwrap().as_slice(),
        &[UiLocale::EnUs, UiLocale::ZhCn, UiLocale::ZhTw, UiLocale::ZhHk]
    );
    assert_eq!(rt.state.locale, UiLocale::ZhHk);

    // 5. Dropdown menu corner radius = 11.0 & confirmation flash + click dispatch.
    let menu_content = PopoverContent::Menu {
        title: Some("窗口".to_string()),
        items: build_window_menu_items(UiLocale::ZhCn, true, true),
    };
    assert_eq!(
        popover_corner_radius_dip(&menu_content),
        POPOVER_MENU_CORNER_RADIUS_DIP
    );
    let (mw, mh) = compute_popover_size_dip(&menu_content);
    assert!((POPOVER_MENU_MIN_WIDTH_DIP..=POPOVER_MENU_MAX_WIDTH_DIP).contains(&mw));
    let mut menu_state = PopoverState::new(menu_content.clone(), rt.state.callbacks.clone());
    menu_state.open(menu_content);
    let mut menu_rt = Runtime::new(menu_state, popover_view, (mw, mh), Env::new(true, 2.0));
    menu_rt.poll = Some(popover_poll);
    menu_rt.frame(0.0);
    for _ in 0..45 {
        menu_rt.frame(1.0 / 60.0);
    }
    let (fx, fy) = menu_rt
        .find("popover-item-win:force_quit")
        .expect("find force quit");
    menu_rt.pointer_down(fx, fy);
    menu_rt.pointer_up(fx, fy);
    for _ in 0..20 {
        menu_rt.frame(1.0 / 60.0);
    }
    assert_eq!(menu_actions.lock().unwrap().as_slice(), &["win:force_quit"]);

    // 6. AboutPc sizing sanity.
    let about_content = PopoverContent::AboutPc(AboutPcState::default());
    assert_eq!(popover_corner_radius_dip(&about_content), 20.0);
    let (aw, ah) = compute_popover_size_dip(&about_content);
    assert_eq!((aw, ah), (336.0, 264.0));
}

#[test]
fn spotlight_keyboard_navigation_calculator_i18n_and_dynamic_height() {
    let activated = Arc::new(Mutex::new(Vec::<String>::new()));
    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let dismissed = Arc::new(Mutex::new(0usize));

    let a_cb = activated.clone();
    let c_cb = copied.clone();
    let d_cb = dismissed.clone();

    let mut state = SpotlightState::new(SpotlightCallbacks {
        on_activate_result: Some(Arc::new(move |id| a_cb.lock().unwrap().push(id.to_string()))),
        on_copy_calculator: Some(Arc::new(move |v| c_cb.lock().unwrap().push(v.to_string()))),
        on_dismiss: Some(Arc::new(move || *d_cb.lock().unwrap() += 1)),
        ..Default::default()
    });
    assert_eq!(state.locale, UiLocale::ZhCn);

    let empty_h = compute_spotlight_height_dip(&state);
    assert!((empty_h - (SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0)).abs() < 0.1);

    state.set_query("24 * 24");
    state.set_results(Vec::new(), Some("576".to_string()));
    let calc_only_h = compute_spotlight_height_dip(&state);
    assert!(calc_only_h > empty_h + 40.0);

    let results = vec![
        SpotlightResultItem::new("calc", "计算器", "应用程序"),
        SpotlightResultItem::new("cursor", "Cursor", "打开的窗口"),
        SpotlightResultItem::new("lock", "锁定屏幕", "系统命令"),
    ];
    state.set_results(results, Some("576".to_string()));
    let full_h = compute_spotlight_height_dip(&state);
    assert!(full_h > calc_only_h + 100.0);

    let mut rt = Runtime::new(
        state,
        spotlight_view,
        (SPOTLIGHT_WIDTH_DIP, full_h),
        Env::new(true, 2.0),
    );
    rt.frame(0.0);

    // Calculator matches -> Down enters Result(0), second Down moves to Result(1) ("cursor").
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected_index, 1);

    rt.key(KeyEvent::from(Key::Enter));
    rt.frame(1.0 / 60.0);
    assert_eq!(activated.lock().unwrap().as_slice(), &["cursor"]);

    let (cx, cy) = rt.find("spotlight-calc-row").expect("find calc banner");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert_eq!(copied.lock().unwrap().as_slice(), &["576"]);

    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert_eq!(*dismissed.lock().unwrap(), 1);
}
