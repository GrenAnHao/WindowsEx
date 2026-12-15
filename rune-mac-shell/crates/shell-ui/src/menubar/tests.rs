use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};

use crate::state::MenuBarCallbacks;

use super::*;

/// Serializes unit tests that read the module-level `MENUBAR_TRIGGER_RECTS` layout cache.
static MENUBAR_RECTS_TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn menubar_triggers_are_single_channel_and_hit_test_rects_match_all_buttons() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let events = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let ev_cb = Arc::clone(&events);

    let state = MenuBarState {
        active_app_name: "Cursor".to_string(),
        clock_text: "11月26日 周四 10:31".to_string(),
        volume_percent: 65,
        battery_percent: Some(84),
        is_charging: false,
        memory_percent: 42,
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |trig| {
                ev_cb.lock().unwrap().push(trig.kind());
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    clear_menubar_toggle_consumed();

    // Single-channel MenuSessionFsm invariant: Rune pointer_down / pointer_up on MenuBar
    // trigger buttons MUST NOT fire `on_popover_trigger`, while `hit_test_menubar_trigger_dip`
    // accurately identifies every trigger rect (distinguishing Clock from ControlCenter).
    assert!(rt.find("menubar-volume").is_none());
    assert!(rt.find("menubar-mem").is_none());

    for (key, expected) in [
        ("menubar-shell-btn", MenuBarTriggerKind::AppleMenu),
        ("menubar-item-Window", MenuBarTriggerKind::WindowMenu),
        ("menubar-item-Workspace", MenuBarTriggerKind::WorkspaceMenu),
        ("menubar-item-Widgets", MenuBarTriggerKind::Widgets),
        ("menubar-item-Settings", MenuBarTriggerKind::Settings),
        ("menubar-battery", MenuBarTriggerKind::Battery),
        ("menubar-control-center", MenuBarTriggerKind::ControlCenter),
        ("menubar-clock", MenuBarTriggerKind::Clock),
    ] {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        let hit = hit_test_menubar_trigger_dip(x, y)
            .unwrap_or_else(|| panic!("hit_test_menubar_trigger_dip({key})"));
        assert_eq!(hit.kind(), expected, "hit kind mismatch for {key}");

        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(
            events.lock().unwrap().is_empty(),
            "{key} must NOT emit duplicate Rune on_popover_trigger"
        );
    }

    // Out-of-bounds y or non-trigger areas must return None.
    assert!(hit_test_menubar_trigger_dip(10.0, MENUBAR_HEIGHT_DIP + 2.0).is_none());
    assert!(hit_test_menubar_trigger_dip(10.0, -1.0).is_none());

    // Verify Rune layout rects were captured for every trigger group.
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::AppleMenu, 20.0).len(),
        1
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::WindowMenu, 140.0).len(),
        1
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::WorkspaceMenu, 210.0).len(),
        1
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::Widgets, 268.0).len(),
        1
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::Settings, 324.0).len(),
        1
    );
    let widgets_r = menubar_trigger_rects_dip(MenuBarTriggerKind::Widgets, 268.0)[0];
    let settings_r = menubar_trigger_rects_dip(MenuBarTriggerKind::Settings, 324.0)[0];
    assert!(
        settings_r[0] >= widgets_r[0] + widgets_r[2] - 0.5,
        "Settings trigger ({settings_r:?}) must sit immediately right of Widgets ({widgets_r:?})"
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::Battery, 1210.0).len(),
        1
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::ControlCenter, 1250.0).len(),
        1
    );
    assert_eq!(
        menubar_trigger_rects_dip(MenuBarTriggerKind::Clock, 1380.0).len(),
        1
    );

    // Clearing battery on desktops removes stale battery trigger hit rects.
    rt.update(|st, _| {
        st.battery_percent = None;
    });
    rt.frame(1.0 / 60.0);
    assert!(menubar_trigger_rects_dip(MenuBarTriggerKind::Battery, f32::NAN).is_empty());
}

#[test]
fn menubar_hover_to_switch_and_tray_hover_and_clicks() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let hover_switches = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let hover_switches_cb = Arc::clone(&hover_switches);
    let tray_hovers = Arc::new(Mutex::new(Vec::<Option<(String, String)>>::new()));
    let tray_hovers_cb = Arc::clone(&tray_hovers);
    let tray_clicks = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));
    let tray_clicks_cb = Arc::clone(&tray_clicks);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "11月26日 周四 14:20".to_string(),
        tray_items: vec![TrayIconViewItem::new("wechat", "WeChat")],
        callbacks: MenuBarCallbacks {
            on_popover_hover: Some(Arc::new(move |trig| {
                hover_switches_cb.lock().unwrap().push(trig.kind());
            })),
            on_tray_hover: Some(Arc::new(move |ev| {
                tray_hovers_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, tip, _)| (id.to_string(), tip.to_string())));
            })),
            on_tray_click: Some(Arc::new(move |id, ev| {
                tray_clicks_cb.lock().unwrap().push((id.to_string(), ev));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(crate::state::menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // 1. Rune pointer_move over MenuBar triggers must NOT emit on_popover_hover (Win32
    // MenuSessionFsm handles hover-to-switch via `hit_test_menubar_trigger_dip`).
    let (wx, wy) = rt.find("menubar-item-Window").expect("find Window");
    rt.pointer_move(wx, wy);
    rt.frame(1.0 / 60.0);
    assert!(hover_switches.lock().unwrap().is_empty());

    rt.state.active_trigger = Some(MenuBarTriggerKind::AppleMenu);
    rt.frame(1.0 / 60.0);
    let (wsx, wsy) = rt.find("menubar-item-Workspace").expect("find Workspace");
    rt.pointer_move(wsx, wsy);
    rt.frame(1.0 / 60.0);
    assert!(hover_switches.lock().unwrap().is_empty());
    assert_eq!(
        hit_test_menubar_trigger_dip(wsx, wsy).map(|t| t.kind()),
        Some(MenuBarTriggerKind::WorkspaceMenu)
    );

    // 3. Hovering a tray icon waits 550ms cold dwell before emitting Some(("wechat", "WeChat"));
    // primary press immediately hard-hides & locks the current hover cycle.
    let (tx, ty) = rt.find("menubar-tray-item-wechat").expect("find tray item");
    rt.pointer_move(tx, ty);
    rt.frame(1.0 / 60.0);
    assert!(
        !tray_hovers
            .lock()
            .unwrap()
            .iter()
            .any(Option::is_some),
        "tooltip must NOT show immediately on pointer_move"
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        !tray_hovers
            .lock()
            .unwrap()
            .iter()
            .any(Option::is_some),
        "tooltip must NOT show before 550ms cold dwell (~517ms elapsed)"
    );
    for _ in 0..6 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        tray_hovers.lock().unwrap().last(),
        Some(&Some(("wechat".to_string(), "WeChat".to_string())))
    );

    // Primary click & secondary click on tray icon: pointer_down immediately hard-hides and locks.
    rt.pointer_down(tx, ty);
    rt.frame(0.0);
    assert_eq!(tray_hovers.lock().unwrap().last(), Some(&None));
    assert!(rt.state.tray_tooltip.is_suppressed_for_current_hover());
    rt.frame(2.5 / 60.0);
    rt.pointer_up(tx, ty);
    rt.frame(3.0 / 60.0);
    rt.secondary_down(tx, ty);
    rt.frame(3.5 / 60.0);
    rt.secondary_up(tx, ty);
    rt.frame(4.0 / 60.0);
    let clicks = tray_clicks.lock().unwrap().clone();
    assert!(clicks.contains(&("wechat".to_string(), TrayClickEvent::LeftClick)));
    assert!(clicks.contains(&("wechat".to_string(), TrayClickEvent::RightClick)));

    // Staying hovered after click must never re-show tooltip.
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(tray_hovers.lock().unwrap().last(), Some(&None));

    // Leaving the MenuBar completely keeps tooltip cleared and resets hover lock.
    rt.pointer_leave();
    rt.frame(5.0 / 60.0);
    assert_eq!(tray_hovers.lock().unwrap().last(), Some(&None));
    assert!(!rt.state.tray_tooltip.is_suppressed_for_current_hover());
}

#[test]
fn menubar_tray_double_click_does_not_emit_duplicate_left_click() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tray_clicks = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));
    let tray_clicks_cb = Arc::clone(&tray_clicks);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "11月26日 周四 14:20".to_string(),
        tray_items: vec![TrayIconViewItem::new("wechat", "WeChat")],
        callbacks: MenuBarCallbacks {
            on_tray_click: Some(Arc::new(move |id, ev| {
                tray_clicks_cb.lock().unwrap().push((id.to_string(), ev));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);

    let (tx, ty) = rt.find("menubar-tray-item-wechat").expect("find tray item");

    // Rapid double-click within `double_click_interval`:
    // Click 1 -> LeftClick, Click 2 -> ONLY DoubleClick (never LeftClick + DoubleClick!).
    rt.pointer_down(tx, ty);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(tx, ty);
    rt.frame(2.0 / 60.0);
    rt.pointer_down(tx, ty);
    rt.frame(3.0 / 60.0);
    rt.pointer_up(tx, ty);
    rt.frame(4.0 / 60.0);

    assert_eq!(
        tray_clicks.lock().unwrap().as_slice(),
        &[
            ("wechat".to_string(), TrayClickEvent::LeftClick),
            ("wechat".to_string(), TrayClickEvent::DoubleClick),
        ],
        "second click of a tray double-click must emit DoubleClick exclusively"
    );
}

#[test]
fn menubar_clock_alt_click_toggles_dnd_and_shows_moon_icon() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dnd_clicks = Arc::new(Mutex::new(0usize));
    let dnd_cb = Arc::clone(&dnd_clicks);
    let popovers = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let pop_cb = Arc::clone(&popovers);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "Thu Nov 26  10:31".to_string(),
        option_alt_held: true,
        callbacks: MenuBarCallbacks {
            on_clock_alt_click: Some(Arc::new(move || {
                *dnd_cb.lock().unwrap() += 1;
            })),
            on_popover_trigger: Some(Arc::new(move |trig| {
                pop_cb.lock().unwrap().push(trig.kind());
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1280.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("menubar-dnd-moon").is_none());

    let (cx, cy) = rt.find("menubar-clock").expect("clock btn");
    assert!(rt.state.is_clock_hit_dip(cx, cy));
    assert_eq!(
        hit_test_menubar_trigger_dip(cx, cy).map(|t| t.kind()),
        Some(MenuBarTriggerKind::Clock)
    );
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert_eq!(*dnd_clicks.lock().unwrap(), 0);
    assert!(popovers.lock().unwrap().is_empty());

    // MenuSessionFsm routes Clock Alt+Click directly to `handle_clock_alt_click()`.
    rt.update(|state, _tx| state.handle_clock_alt_click());
    rt.frame(1.0 / 60.0);

    assert_eq!(*dnd_clicks.lock().unwrap(), 1);
    assert!(rt.state.do_not_disturb);
    assert!(popovers.lock().unwrap().is_empty());
    let moon_rect = rt.presented("menubar-dnd-moon").expect("moon glyph").0;
    let text_rect = rt.presented("menubar-clock-text").expect("clock text").0;
    assert!(moon_rect[0] + moon_rect[2] <= text_rect[0] + 1.0);
}

#[test]
fn menubar_tray_promoted_pins_right_and_hover_contrast_and_rect_cb() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert!(menubar_tray_hover_fill(true).a >= 0.20);
    assert!(menubar_tray_press_fill(true).a >= 0.28);
    assert!(menubar_tray_hover_border(true).a >= 0.18);
    assert!(menubar_tray_press_border(true).a >= 0.26);

    let recorded_rects = Arc::new(Mutex::new(Vec::<(Option<String>, [f32; 4])>::new()));
    let rects_cb = Arc::clone(&recorded_rects);

    // Pass promoted item FIRST and overflow items AFTER to verify promoted icons are pinned rightmost.
    let items = vec![
        TrayIconViewItem::new("pin-clash", "Clash Verge").with_promoted(true),
        TrayIconViewItem::new("ov-steam", "Steam"),
        TrayIconViewItem::new("ov-qq", "QQ"),
        TrayIconViewItem::new("pin-sec", "Security").with_promoted(true),
    ];
    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: false,
        dark: true,
        callbacks: MenuBarCallbacks {
            on_tray_rect: Some(Arc::new(move |id, rect| {
                rects_cb
                    .lock()
                    .unwrap()
                    .push((id.map(str::to_string), rect));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let chev = rt.presented("menubar-tray-chevron").expect("chevron must show when overflow exists").0;
    let p0 = rt.presented("menubar-tray-item-pin-clash").expect("promoted 0 visible").0;
    let p1 = rt.presented("menubar-tray-item-pin-sec").expect("promoted 1 visible").0;
    assert!(chev[0] < p0[0] && p0[0] < p1[0], "promoted icons must be pinned right of chevron");
    assert!(rt.presented("menubar-tray-item-ov-steam").is_none(), "non-promoted must collapse");
    assert!(rt.presented("menubar-tray-item-ov-qq").is_none(), "non-promoted must collapse");
    assert!(rt.state.tray_chevron_rect.is_some());
    assert!(rt.state.tray_rects.contains_key("pin-clash"));
    assert!(rt.state.tray_rects.contains_key("pin-sec"));

    let emitted = recorded_rects.lock().unwrap();
    assert!(emitted.iter().any(|(k, r)| k.is_none() && r[2] > 0.0));
    assert!(emitted.iter().any(|(k, r)| k.as_deref() == Some("pin-clash") && r[2] > 0.0));
}

#[test]
fn menubar_tray_pointer_move_streams_live_hover_and_zone_exit_before_dwell() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let moves = Arc::new(Mutex::new(Vec::<Option<(String, f32)>>::new()));
    let moves_cb = Arc::clone(&moves);
    let dwells = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let dwells_cb = Arc::clone(&dwells);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "11月27日 周五 15:40".to_string(),
        tray_items: vec![
            TrayIconViewItem::new("wechat", "WeChat").with_promoted(true),
            TrayIconViewItem::new("todesk", "ToDesk").with_promoted(true),
        ],
        callbacks: MenuBarCallbacks {
            on_tray_pointer_move: Some(Arc::new(move |ev| {
                moves_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, ax)| (id.to_string(), ax)));
            })),
            on_tray_hover: Some(Arc::new(move |ev| {
                dwells_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, _, _)| id.to_string()));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(crate::state::menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let (wx, wy) = rt.find("menubar-tray-item-wechat").expect("wechat tray item");
    rt.pointer_move(wx, wy);
    rt.frame(0.020);
    {
        let recorded = moves.lock().unwrap();
        assert!(
            recorded
                .iter()
                .any(|m| matches!(m, Some((id, ax)) if id == "wechat" && *ax > 0.0)),
            "on_tray_pointer_move must fire immediately before 380ms dwell: {recorded:?}"
        );
        assert!(
            dwells.lock().unwrap().is_empty(),
            "dwell tooltip must not have fired at 20ms"
        );
    }

    // Primary & secondary clicking a hovered tray icon must NOT emit `on_tray_pointer_move(None)`
    // before `on_tray_click` (preventing the 85ms hover-leave race against newly opened menus).
    moves.lock().unwrap().clear();
    rt.pointer_down(wx, wy);
    rt.frame(0.030);
    rt.pointer_up(wx, wy);
    rt.frame(0.040);
    rt.secondary_down(wx, wy);
    rt.frame(0.050);
    rt.secondary_up(wx, wy);
    rt.frame(0.060);
    assert!(
        !moves.lock().unwrap().contains(&None),
        "clicking or right-clicking a tray icon must not emit spurious on_tray_pointer_move(None): {:?}",
        moves.lock().unwrap()
    );

    // Move out of tray strip onto Control Center -> immediate None!
    let (ccx, ccy) = rt
        .find("menubar-control-center")
        .expect("control center item");
    rt.pointer_move(ccx, ccy);
    rt.frame(0.080);
    assert_eq!(
        moves.lock().unwrap().last(),
        Some(&None),
        "exiting tray strip before dwell must emit on_tray_pointer_move(None)"
    );
}

#[test]
fn menubar_macos27_capsule_height_zero_gap_and_clock_8pt_separation() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        split_clock_date_time("11月26日 周四 10:31"),
        Some(("11月26日 周四", "10:31"))
    );
    assert_eq!(
        split_clock_date_time("Thu Nov 26  10:31"),
        Some(("Thu Nov 26", "10:31"))
    );
    assert_eq!(
        split_clock_date_time("Thu Nov 26 10:31 AM"),
        Some(("Thu Nov 26", "10:31 AM"))
    );
    assert_eq!(split_clock_date_time("10:31"), None);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "Thu Nov 26  10:31".to_string(),
        active_trigger: Some(MenuBarTriggerKind::WindowMenu),
        volume_percent: 72,
        memory_percent: 38,
        ..Default::default()
    };
    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let win_rect = rt.presented("menubar-item-Window").expect("window item").0;
    let ws_rect = rt
        .presented("menubar-item-Workspace")
        .expect("workspace item")
        .0;
    assert!(
        (win_rect[3] - MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP).abs() < 0.1,
        "selection capsule height must match MENUBAR_SELECTION_CAPSULE_HEIGHT_DIP, got {}",
        win_rect[3]
    );
    assert!(
        (ws_rect[0] - (win_rect[0] + win_rect[2])).abs() < 0.1,
        "MenuBar left menu items must abut with 0.0 DIP dead-zone gap: win={win_rect:?}, ws={ws_rect:?}"
    );

    assert!(rt.presented("menubar-volume").is_none());
    assert!(rt.presented("menubar-mem").is_none());
    let cc_rect = rt.presented("menubar-control-center").expect("cc item").0;
    let clk_rect = rt.presented("menubar-clock").expect("clock item").0;
    assert!(
        (clk_rect[0] - (cc_rect[0] + cc_rect[2])).abs() < 0.1,
        "MenuBar right cluster triggers must abut with 0.0 DIP gap"
    );

    let date_rect = rt.presented("menubar-clock-date").expect("clock date").0;
    let time_rect = rt.presented("menubar-clock-time").expect("clock time").0;
    let clock_gap = time_rect[0] - (date_rect[0] + date_rect[2]);
    assert!(
        (clock_gap - MENUBAR_CLOCK_DATE_TIME_GAP_DIP).abs() < 0.25,
        "clock date/time separation must be 8.0pt, got {clock_gap}"
    );
}

#[test]
fn menubar_dnd_moon_icon_is_centered_24x24_crescent() {
    assert_eq!(DND_MOON_ICON.view, 24.0);
    if let Some(gpu) = rune::render::Gpu::test_headless() {
        let mut renderer =
            rune::render::Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
        let mut icon_rt = Runtime::new(
            (),
            |_: &(), _: &mut Cx<()>| {
                el().size(24.0, 24.0)
                    .center()
                    .child(icon(&DND_MOON_ICON, 24.0).color(Color::WHITE))
            },
            (24.0, 24.0),
            Env::new(true, 2.0),
        );
        icon_rt.set_transparent(true);
        icon_rt.frame(0.0);
        let target = rune::render::Offscreen::new(&gpu.device, 48, 48);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut icon_rt,
        );
        let rgba = target.read(&gpu.device);
        let (mut x_min, mut x_max, mut y_min, mut y_max) = (48u32, 0u32, 48u32, 0u32);
        for y in 0..48u32 {
            for x in 0..48u32 {
                if rgba[((y * 48 + x) * 4 + 3) as usize] >= 16 {
                    x_min = x_min.min(x);
                    x_max = x_max.max(x);
                    y_min = y_min.min(y);
                    y_max = y_max.max(y);
                }
            }
        }
        assert!(x_max > x_min && y_max > y_min, "menubar DND_MOON_ICON rendered empty");
        let cx = (x_min as f32 + x_max as f32 + 1.0) * 0.5;
        let cy = (y_min as f32 + y_max as f32 + 1.0) * 0.5;
        assert!(
            (cx - 24.0).abs() <= 0.5 && (cy - 24.0).abs() <= 0.5,
            "menubar DND_MOON_ICON bbox center ({cx:.2}, {cy:.2}) deviated from (24.0, 24.0)"
        );
    }
}

#[test]
fn menubar_tray_tooltip_cross_icon_hard_hide_known_flyout_and_click_lock() {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomOrd};

    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let shows = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let shows_cb = Arc::clone(&shows);
    let hard_hides = Arc::new(AtomicUsize::new(0));
    let hard_hides_cb = Arc::clone(&hard_hides);

    let mut state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "11月26日 周四 14:20".to_string(),
        tray_items: vec![
            TrayIconViewItem::new("wechat", "WeChat").with_promoted(true),
            TrayIconViewItem::new("argus", "Argus Monitor").with_promoted(true),
            TrayIconViewItem::new("todesk", "ToDesk").with_promoted(true),
        ],
        callbacks: MenuBarCallbacks {
            on_tray_hover: Some(Arc::new(move |ev| {
                shows_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, _, _)| id.to_string()));
            })),
            on_tray_tooltip_hard_hide: Some(Arc::new(move || {
                hard_hides_cb.fetch_add(1, AtomOrd::SeqCst);
            })),
            ..Default::default()
        },
        ..Default::default()
    };
    state.mark_known_custom_flyout_id("argus", true);

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(crate::state::menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // 1. Cold hover on "wechat" -> opens at 550ms.
    let (wx, wy) = rt.find("menubar-tray-item-wechat").expect("wechat");
    rt.pointer_move(wx, wy);
    rt.frame(0.0);
    for _ in 0..23 {
        rt.frame(0.025);
    }
    assert_eq!(shows.lock().unwrap().as_slice(), &[Some("wechat".to_string())]);
    assert_eq!(hard_hides.load(AtomOrd::SeqCst), 0);

    // 2. Slide to known custom flyout "argus" -> immediate HardHide callback (not None) and
    //    750ms fallback dwell (must NOT open at 480ms / 550ms / 725ms).
    let (ax, ay) = rt.find("menubar-tray-item-argus").expect("argus");
    rt.pointer_move(ax, ay);
    rt.frame(0.0);
    assert_eq!(hard_hides.load(AtomOrd::SeqCst), 1);
    assert_eq!(shows.lock().unwrap().len(), 1);
    for _ in 0..29 {
        rt.frame(0.025);
    }
    assert_eq!(
        shows.lock().unwrap().len(),
        1,
        "known custom flyout icon must stay suppressed through 725ms"
    );
    rt.frame(0.025);
    rt.frame(0.025);
    assert_eq!(
        shows.lock().unwrap().last(),
        Some(&Some("argus".to_string())),
        "known custom flyout icon falls back at >= 750ms when no custom panel preempts"
    );

    // 3. Secondary press (right-click down) immediately hard-hides & locks current hover cycle
    //    on the down frame (before secondary_up).
    rt.secondary_down(ax, ay);
    rt.frame(0.0);
    assert_eq!(hard_hides.load(AtomOrd::SeqCst), 2);
    assert!(rt.state.tray_tooltip.is_suppressed_for_current_hover());
    rt.secondary_up(ax, ay);
    rt.frame(0.0);
    assert_eq!(hard_hides.load(AtomOrd::SeqCst), 2);
    for _ in 0..40 {
        rt.frame(0.025);
    }
    assert_eq!(shows.lock().unwrap().len(), 2);

    // 4. Slide onto adjacent normal icon "todesk" -> unlocks & opens at 480ms, then external
    //    preemption immediately hard-hides & locks.
    let (tx, ty) = rt.find("menubar-tray-item-todesk").expect("todesk");
    rt.pointer_move(tx, ty);
    rt.frame(0.0);
    assert!(!rt.state.tray_tooltip.is_suppressed_for_current_hover());
    for _ in 0..18 {
        rt.frame(0.025);
    }
    assert_eq!(shows.lock().unwrap().len(), 2);
    rt.frame(0.025);
    rt.frame(0.025);
    assert_eq!(shows.lock().unwrap().last(), Some(&Some("todesk".to_string())));

    assert!(rt.state.suppress_current_tray_tooltip_hover());
    assert_eq!(hard_hides.load(AtomOrd::SeqCst), 3);
    assert!(rt.state.tray_tooltip.is_suppressed_for_current_hover());
    for _ in 0..30 {
        rt.frame(0.025);
    }
    assert_eq!(shows.lock().unwrap().len(), 3);
}

#[test]
fn menubar_dual_stack_network_icon_respects_wifi_ethernet_offline_priority() {
    use crate::state::resolve_menubar_network_icon;
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Priority 1: Wi-Fi connected beats Ethernet -> Wi-Fi signal bars icon.
    assert_eq!(
        resolve_menubar_network_icon(true, Some(2), true),
        MenuBarNetworkIconState::Wifi { bars: 2 }
    );
    // Priority 2: Wired Ethernet connected & Wi-Fi not connected -> Ethernet RJ45 icon.
    assert_eq!(
        resolve_menubar_network_icon(false, None, true),
        MenuBarNetworkIconState::Ethernet
    );
    // Priority 3: Both disconnected -> Disconnected icon.
    assert_eq!(
        resolve_menubar_network_icon(false, None, false),
        MenuBarNetworkIconState::Disconnected
    );

    let mut rt = Runtime::new(
        MenuBarState {
            network_icon: MenuBarNetworkIconState::Wifi { bars: 3 },
            clock_text: "12月3日 周四 10:30".into(),
            ..Default::default()
        },
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("menubar-network").is_some());
    assert!(rt.find("menubar-network-wifi").is_some());

    rt.update(|st, _| {
        st.network_icon = MenuBarNetworkIconState::Ethernet;
    });
    rt.frame(0.02);
    assert!(rt.find("menubar-network-ethernet").is_some());

    rt.update(|st, _| {
        st.network_icon = MenuBarNetworkIconState::Disconnected;
    });
    rt.frame(0.04);
    assert!(rt.find("menubar-network-disconnected").is_some());
}

#[test]
fn menubar_network_trigger_hit_tests_and_emits_focus_hover_tooltip() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use std::sync::atomic::{AtomicUsize, Ordering};
    const TEST_MON_ID: isize = 0x7711_0001;
    let hover_events: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let hover_sink = Arc::clone(&hover_events);
    let popover_hits = Arc::new(AtomicUsize::new(0));
    let pop_sink = Arc::clone(&popover_hits);

    let mut rt = Runtime::new(
        MenuBarState {
            monitor_id: TEST_MON_ID,
            network_icon: MenuBarNetworkIconState::Wifi { bars: 3 },
            network_tooltip: "无线网络：Studio-5G".into(),
            clock_text: "12月3日 周四 10:30".into(),
            callbacks: MenuBarCallbacks {
                on_popover_trigger: Some(Arc::new(move |_| {
                    pop_sink.fetch_add(1, Ordering::SeqCst);
                })),
                on_network_hover: Some(Arc::new(move |ev| {
                    hover_sink
                        .lock()
                        .unwrap()
                        .push(ev.map(|(tip, _)| tip.to_string()));
                })),
                ..Default::default()
            },
            ..Default::default()
        },
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let (nx, ny) = rt.find("menubar-network").expect("menubar-network button");
    let hit = hit_test_menubar_trigger_dip_for_monitor(TEST_MON_ID, nx, ny)
        .expect("hit-test menubar-network");
    assert_eq!(hit.kind(), MenuBarTriggerKind::Network);

    // Single-channel rule: direct Rune press never fires `on_popover_trigger`.
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(1.0 / 60.0);
    assert_eq!(popover_hits.load(Ordering::SeqCst), 0);

    // Idle hover enter emits focus tooltip summary; leave emits `None`.
    rt.pointer_move(nx, ny);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        hover_events.lock().unwrap().last(),
        Some(&Some("无线网络：Studio-5G".to_string()))
    );

    rt.pointer_move(20.0, ny);
    rt.frame(1.0 / 60.0);
    assert_eq!(hover_events.lock().unwrap().last(), Some(&None));

    // When a MenuBar popover is open (`active_trigger.is_some()`), hover does NOT emit duplicate tooltip.
    hover_events.lock().unwrap().clear();
    rt.update(|st, _| {
        st.active_trigger = Some(MenuBarTriggerKind::Network);
    });
    rt.frame(1.0 / 60.0);
    rt.pointer_move(nx, ny);
    rt.frame(1.0 / 60.0);
    assert!(
        hover_events.lock().unwrap().is_empty(),
        "hover tooltip must stay silent while a MenuBar popover is active"
    );
    clear_menubar_trigger_rects_for_monitor(TEST_MON_ID);
}

#[test]
fn menubar_tray_default_6dip_spacing_and_custom_spacing_geometry() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let default_state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_expanded: true,
        tray_items: vec![
            TrayIconViewItem::new("a", "A").with_promoted(true),
            TrayIconViewItem::new("b", "B").with_promoted(true),
        ],
        ..Default::default()
    };
    assert!((default_state.effective_tray_item_gap_dip() - 6.0).abs() < 1e-4);
    assert!(!default_state.tray_hover_bg);

    let mut rt = Runtime::new(
        default_state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let a = rt.presented("menubar-tray-item-a").expect("a").0;
    let b = rt.presented("menubar-tray-item-b").expect("b").0;
    let default_gap = b[0] - (a[0] + a[2]);
    assert!(
        (default_gap - 6.0).abs() < 0.25,
        "expected default tray gap ~6.0 DIP, got {default_gap}"
    );

    rt.update(|st, _| {
        st.set_tray_item_gap_dip(12.0);
    });
    rt.frame(1.0 / 60.0);
    let a2 = rt.presented("menubar-tray-item-a").expect("a2").0;
    let b2 = rt.presented("menubar-tray-item-b").expect("b2").0;
    let custom_gap = b2[0] - (a2[0] + a2[2]);
    assert!(
        (custom_gap - 12.0).abs() < 0.25,
        "expected custom tray gap ~12.0 DIP, got {custom_gap}"
    );
}

#[test]
fn menubar_frosted_bar_liquid_glass_stays_flat_gradient_with_zero_capsule_bevel_effects() {
    let _guard = MENUBAR_RECTS_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use crate::appearance::GlassEffectStyle;

    for dark in [true, false] {
        let mut rt = Runtime::new(
            MenuBarState {
                active_app_name: "Finder".to_string(),
                dark,
                backdrop_mode: MenuBarBackdropMode::FrostedBar,
                glass_effect_style: GlassEffectStyle::LiquidGlass,
                reduce_transparency: false,
                ..Default::default()
            },
            menubar_view,
            (1920.0, MENUBAR_HEIGHT_DIP),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let optical_count = rt
            .effect_slots()
            .filter(|slot| macos_optical::is_optical_effect_mark(slot.mark))
            .count();
        assert_eq!(
            optical_count, 0,
            "full-width 28 DIP FrostedBar MenuBar must never attach curved 3D liquid_glass bevel shader (dark={dark})"
        );
    }

    let base = MenuBarState {
        dark: true,
        backdrop_mode: MenuBarBackdropMode::FrostedBar,
        reduce_transparency: false,
        ..Default::default()
    };
    let (lg_top, lg_bot, lg_line) = menubar_backdrop_surface_colors(&MenuBarState {
        glass_effect_style: GlassEffectStyle::LiquidGlass,
        ..base.clone()
    });
    let (lb_top, lb_bot, lb_line) = menubar_backdrop_surface_colors(&MenuBarState {
        glass_effect_style: GlassEffectStyle::LightBlur,
        ..base.clone()
    });
    let (tr_top, tr_bot, tr_line) = menubar_backdrop_surface_colors(&MenuBarState {
        glass_effect_style: GlassEffectStyle::Translucent,
        ..base.clone()
    });
    let (so_top, so_bot, so_line) = menubar_backdrop_surface_colors(&MenuBarState {
        glass_effect_style: GlassEffectStyle::Solid,
        ..base.clone()
    });
    let (rt_top, rt_bot, _rt_line) = menubar_backdrop_surface_colors(&MenuBarState {
        reduce_transparency: true,
        ..base
    });
    assert!(lg_top.a < tr_top.a && tr_top.a < so_top.a);
    assert!(lg_bot.a < tr_bot.a && tr_bot.a < so_bot.a);
    assert_eq!(lg_top, lb_top);
    assert_eq!(lg_bot, lb_bot);
    assert_eq!((so_top, so_bot), (rt_top, rt_bot));
    assert!(so_bot.a >= 0.90);
    assert!(lg_line.a > 0.0 && lb_line.a > 0.0 && tr_line.a > 0.0 && so_line.a > 0.0);
}
