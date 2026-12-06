use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::{Env, Key, KeyEvent, Runtime};

use std::sync::Arc;

use rune::{Color, Cx, TextEdit, el, icon};

use crate::i18n::UiLocale;

use super::icons::DND_MOON_ICON;
use super::*;

#[test]
fn popover_ignores_window_focus_loss_and_dismisses_only_on_escape_or_explicit_action() {
    let dismisses = Arc::new(AtomicUsize::new(0));
    let volumes = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let d_cb = Arc::clone(&dismisses);
    let v_cb = Arc::clone(&volumes);

    let mut state = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 40,
            ..Default::default()
        }),
        PopoverCallbacks {
            on_dismiss: Some(Arc::new(move || {
                d_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_volume_change: Some(Arc::new(move |v| {
                v_cb.lock().unwrap().push(v);
            })),
            ..Default::default()
        },
    );
    state.snap_open_settled();

    let size = state.size_dip();
    let mut rt = Runtime::new(state, popover_view, size, Env::new(true, 1.5));
    rt.frame(0.0);

    // Simulated OS window deactivation / focus loss MUST NOT auto-dismiss PopoverWindow.
    rt.window_focus(false);
    rt.frame(1.0 / 60.0);
    rt.window_focus(true);
    rt.window_focus(false);
    rt.frame(1.0 / 60.0);
    assert_eq!(dismisses.load(Ordering::SeqCst), 0);

    // Dragging the Control Center volume slider MUST update volume without dismissing.
    let slider_rect = rt.presented("cc-volume-slider").expect("volume slider").0;
    let sy = slider_rect[1] + slider_rect[3] * 0.5;
    let sx1 = slider_rect[0] + slider_rect[2] * 0.25;
    let sx2 = slider_rect[0] + slider_rect[2] * 0.85;
    rt.pointer_down(sx1, sy);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(sx2, sy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(sx2, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(dismisses.load(Ordering::SeqCst), 0);
    assert!(!volumes.lock().unwrap().is_empty());

    // Escape key explicitly dismisses PopoverWindow.
    rt.window_focus(true);
    rt.update(|_, tx| tx.focus("popover-root", true));
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert_eq!(dismisses.load(Ordering::SeqCst), 1);
}

#[test]
fn menu_click_executes_2_pulse_flash_and_fadeout_before_action() {
    let fired = Arc::new(Mutex::new(Vec::<String>::new()));
    let fired_cb = Arc::clone(&fired);
    let mut st = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: vec![PopoverMenuItem::action("about", "About")],
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                fired_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    st.snap_open_settled();
    // Simulate an idle 0-FPS gap: `clock_now` stayed at 1.0 while the click lands at 5.0.
    st.clock_now = 1.0;

    st.begin_menu_confirm_flash("about");
    assert_eq!(
        st.active_confirm_flash(),
        Some(("about", MenuConfirmFlashPhase::Off))
    );
    // First tick at t=5.000 anchors `started_at = Some(5.000)` rather than skipping the blink.
    assert!(st.advance_confirm_flash(5.000));
    assert_eq!(
        st.active_confirm_flash(),
        Some(("about", MenuConfirmFlashPhase::Off))
    );
    assert!(st.advance_confirm_flash(5.030));
    assert_eq!(
        st.active_confirm_flash(),
        Some(("about", MenuConfirmFlashPhase::Off))
    );

    // Single pulse On (45..90ms)
    assert!(st.advance_confirm_flash(5.050));
    assert_eq!(
        st.active_confirm_flash(),
        Some(("about", MenuConfirmFlashPhase::On))
    );

    // FadeOut (90..190ms)
    assert!(st.advance_confirm_flash(5.130));
    assert_eq!(
        st.active_confirm_flash(),
        Some(("about", MenuConfirmFlashPhase::FadeOut))
    );
    let fade_alpha = st.enter_opacity.get();
    assert!(fade_alpha > 0.0 && fade_alpha < 1.0, "fade alpha={fade_alpha}");
    assert!(fired.lock().unwrap().is_empty());

    // Completes at >= 190ms (1 * 90 + 100), invokes action, and stops polling.
    assert!(!st.advance_confirm_flash(5.195));
    assert_eq!(st.active_confirm_flash(), None);
    assert_eq!(fired.lock().unwrap().as_slice(), &["about"]);
    assert!(!st.advance_confirm_flash(5.250));
}

#[test]
fn confirm_flash_decouples_content_fadeout_ahead_of_glass_shell() {
    let mut st = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: vec![PopoverMenuItem::action("about", "About")],
        },
        PopoverCallbacks::default(),
    );
    // Fresh open: container leads content (`enter_opacity == 0.0`, `content_opacity == 0.0`).
    st.open(PopoverContent::ControlCenter(ControlCenterState::default()));
    assert_eq!(st.enter_opacity.get(), 0.0);
    assert_eq!(st.content_opacity.get(), 0.0);

    // Under Reduce Motion: content stays 1.0 so card performs a single unified <= 80ms fade.
    st.set_reduce_motion(true);
    st.open(PopoverContent::ControlCenter(ControlCenterState::default()));
    assert_eq!(st.enter_opacity.get(), 0.0);
    assert_eq!(st.content_opacity.get(), 1.0);

    st.set_reduce_motion(false);
    st.open(PopoverContent::Menu {
        title: None,
        items: vec![PopoverMenuItem::action("about", "About")],
    });
    st.switch_content(PopoverContent::Menu {
        title: None,
        items: vec![PopoverMenuItem::action("about", "About")],
    });
    assert_eq!(st.content_opacity.get(), 1.0);

    // Begin confirm flash: pulses (0..90ms) keep both opacities at 1.0, then FadeOut (90..190ms)
    // clears inner content in the first 60ms (`content_opacity == 0.0` at 5.150) while the glass
    // container lingers at 40% (`enter_opacity == 0.40`).
    st.begin_menu_confirm_flash("about");
    assert!(st.advance_confirm_flash(5.000));
    assert_eq!(st.content_opacity.get(), 1.0);
    assert!(st.advance_confirm_flash(5.120));
    assert!((st.content_opacity.get() - 0.5).abs() < 0.02);
    assert!(st.content_opacity.get() < st.enter_opacity.get());

    assert!(st.advance_confirm_flash(5.150));
    assert_eq!(st.content_opacity.get(), 0.0);
    assert!(
        st.enter_opacity.get() >= 0.35,
        "glass shell should remain visible while content finishes early (got {})",
        st.enter_opacity.get()
    );

    assert!(!st.advance_confirm_flash(5.195));
    assert_eq!(st.enter_opacity.get(), 0.0);
    assert_eq!(st.content_opacity.get(), 0.0);

    // Reduce Motion keeps content_opacity = 1.0 during card-level opacity fade and clears on end.
    st.set_reduce_motion(true);
    st.snap_open_settled();
    st.begin_menu_confirm_flash("about");
    assert!(st.advance_confirm_flash(6.000));
    assert!(st.advance_confirm_flash(6.030));
    assert_eq!(st.content_opacity.get(), 1.0);
    assert!(st.enter_opacity.get() > 0.0 && st.enter_opacity.get() < 1.0);
    assert!(!st.advance_confirm_flash(6.090));
    assert_eq!(st.enter_opacity.get(), 0.0);
    assert_eq!(st.content_opacity.get(), 0.0);
}

#[test]
fn menu_disabled_item_option_alternates_and_press_drag_release_hit_test() {
    let mut items = crate::i18n::build_window_menu_items(UiLocale::EnUs, false, false);
    items.push(
        PopoverMenuItem::action("dock:quit", "Quit")
            .alt("dock:force_quit", "Force Quit")
            .alt_destructive(true),
    );
    let content = PopoverContent::Menu {
        title: None,
        items,
    };
    let (w, _) = compute_popover_size_dip(&content);
    let mut st = PopoverState::new(content, PopoverCallbacks::default());
    st.snap_open_settled();

    // Row 0 is disabled `win:tile_left`: hit test returns it with enabled=false, drag hover does NOT highlight.
    let hit_disabled = st.set_drag_hover_point(Some((w * 0.5, POPOVER_MENU_PADDING_DIP + 10.0)));
    assert!(hit_disabled.as_ref().is_some_and(|h| !h.enabled && h.id == "win:tile_left"));
    assert_eq!(st.hovered_menu_index, None);
    assert!(!st.execute_menu_hit_with_flash(hit_disabled.as_ref().unwrap()));

    // Last row is enabled `dock:quit` -> switches to `dock:force_quit` (destructive) under Option/Alt.
    let (_, h) = st.size_dip();
    let last_y = h - POPOVER_MENU_PADDING_DIP - 10.0;
    let hit_normal = st.set_drag_hover_point(Some((w * 0.5, last_y))).expect("quit row");
    assert!(hit_normal.enabled);
    assert_eq!(hit_normal.id, "dock:quit");
    assert!(!hit_normal.destructive);
    assert!(st.hovered_menu_index.is_some());

    st.set_option_alt_held(true);
    let hit_alt = st.hit_test_menu_item_at(w * 0.5, last_y).expect("alt quit row");
    assert_eq!(hit_alt.id, "dock:force_quit");
    assert!(hit_alt.destructive);
}

#[test]
fn control_center_row2_toggles_and_volume_hud_render_cleanly() {
    let rm_hits = Arc::new(AtomicUsize::new(0));
    let dnd_hits = Arc::new(AtomicUsize::new(0));
    let rm_cb = Arc::clone(&rm_hits);
    let dnd_cb = Arc::clone(&dnd_hits);
    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState::default()),
        PopoverCallbacks {
            on_toggle_reduce_motion: Some(Arc::new(move || {
                rm_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_do_not_disturb: Some(Arc::new(move || {
                dnd_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.snap_open_settled();
    let size = st.size_dip();
    assert_eq!(size, (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP));

    let mut rt = Runtime::new(st, popover_view, size, Env::new(true, 1.5));
    rt.frame(0.0);

    let (rx, ry) = rt.find("cc-toggle-reduce-motion").expect("reduce motion tile");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    let (dx, dy) = rt.find("cc-toggle-dnd").expect("dnd tile");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rm_hits.load(Ordering::SeqCst), 1);
    assert_eq!(dnd_hits.load(Ordering::SeqCst), 1);

    let hud_content = PopoverContent::VolumeHud {
        level: 64,
        muted: false,
        locale: UiLocale::EnUs,
    };
    assert_eq!(
        compute_popover_size_dip(&hud_content),
        (VOLUME_HUD_WIDTH_DIP, VOLUME_HUD_HEIGHT_DIP)
    );
    let mut hud_st = PopoverState::new(hud_content, PopoverCallbacks::default());
    hud_st.snap_open_settled();
    let hud_size = hud_st.size_dip();
    let mut hud_rt = Runtime::new(hud_st, popover_view, hud_size, Env::new(true, 2.0));
    hud_rt.frame(0.0);
    assert!(hud_rt.find("popover-volume-hud").is_some());
    assert!(hud_rt.find("volume-hud-fill").is_some());
}

#[test]
fn shadow_margin_offsets_menu_hit_test_card_bounds_and_slider_lock() {
    let content = PopoverContent::Menu {
        title: None,
        items: vec![
            PopoverMenuItem::action("one", "First Action"),
            PopoverMenuItem::action("two", "Second Action"),
        ],
    };
    let mut menu_st = PopoverState::new(content, PopoverCallbacks::default());
    menu_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    let (cw, ch) = menu_st.card_size_dip();
    assert_eq!(
        menu_st.window_size_dip(),
        (
            cw + 2.0 * POPOVER_SHADOW_MARGIN_DIP,
            ch + 2.0 * POPOVER_SHADOW_MARGIN_DIP
        )
    );
    assert!(!menu_st.is_point_in_card_dip(10.0, 10.0));
    assert!(menu_st.is_point_in_card_dip(
        POPOVER_SHADOW_MARGIN_DIP + 10.0,
        POPOVER_SHADOW_MARGIN_DIP + 10.0
    ));
    assert!(menu_st.hit_test_menu_item_at(10.0, 10.0).is_none());
    let hit = menu_st
        .hit_test_menu_item_at(
            POPOVER_SHADOW_MARGIN_DIP + cw * 0.5,
            POPOVER_SHADOW_MARGIN_DIP + POPOVER_MENU_PADDING_DIP + 10.0,
        )
        .expect("offset menu item hit");
    assert_eq!(hit.id, "one");

    // Control Center slider lock & window DIP coordinate mapping
    let autohide_hits = Arc::new(AtomicUsize::new(0));
    let ah_cb = Arc::clone(&autohide_hits);
    let desktop_hits = Arc::new(AtomicUsize::new(0));
    let dt_cb = Arc::clone(&desktop_hits);
    let mut cc_st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState::default()),
        PopoverCallbacks {
            on_toggle_autohide: Some(Arc::new(move || {
                ah_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_desktop_icons: Some(Arc::new(move || {
                dt_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    cc_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    cc_st.snap_open_settled();
    let win_size = cc_st.window_size_dip();
    let mut rt = Runtime::new(cc_st, popover_view, win_size, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let (sx, sy, sw, sh) = rt
        .state
        .volume_slider_rect_in_window_dip()
        .expect("slider rect recorded");
    assert!(sx > POPOVER_SHADOW_MARGIN_DIP && sy > POPOVER_SHADOW_MARGIN_DIP);
    assert!(sw > 200.0 && (sh - 24.0).abs() < 0.1);
    let s0 = rt.state.volume_scalar_from_window_x_dip(sx).unwrap();
    let s1 = rt.state.volume_scalar_from_window_x_dip(sx + sw).unwrap();
    assert_eq!(s0, 0.0);
    assert_eq!(s1, 1.0);

    // Locking active_slider_drag blocks Auto-Hide & Desktop Icons activations.
    rt.state.set_active_slider_drag(true);
    rt.frame(1.0 / 60.0);
    let (ax, ay) = rt.find("cc-toggle-autohide").expect("autohide tile");
    let (dx, dy) = rt.find("cc-toggle-desktop-icons").expect("desktop icons tile");
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(autohide_hits.load(Ordering::SeqCst), 0);
    assert_eq!(desktop_hits.load(Ordering::SeqCst), 0);

    // Unlocking restores normal presses.
    rt.state.set_active_slider_drag(false);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    rt.frame(1.0 / 60.0);
    assert_eq!(autohide_hits.load(Ordering::SeqCst), 1);

    // Optional Display Brightness card expands height strictly by card + gap and fires callback.
    let default_size = compute_popover_size_dip(&PopoverContent::ControlCenter(
        ControlCenterState::default(),
    ));
    assert_eq!(
        default_size,
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP)
    );
    let with_brightness = PopoverContent::ControlCenter(ControlCenterState {
        brightness_percent: Some(72),
        wifi_connected: true,
        wifi_ssid: Some("StudioWiFi".to_string()),
        ..Default::default()
    });
    assert_eq!(
        compute_popover_size_dip(&with_brightness),
        (
            CONTROL_CENTER_WIDTH_DIP,
            CONTROL_CENTER_TOTAL_HEIGHT_DIP + CC_FULL_CARD_HEIGHT_DIP + CC_GAP_DIP
        )
    );

    let bright_reported = Arc::new(AtomicUsize::new(0));
    let bright_cb = Arc::clone(&bright_reported);
    let mut bright_st = PopoverState::new(
        with_brightness,
        PopoverCallbacks {
            on_brightness_change: Some(Arc::new(move |pct| {
                bright_cb.store(usize::from(pct), Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    bright_st.apply_brightness_from_fraction(0.5);
    assert_eq!(bright_reported.load(Ordering::SeqCst), 50);
    assert!(matches!(
        bright_st.content,
        PopoverContent::ControlCenter(ControlCenterState {
            brightness_percent: Some(50),
            ..
        })
    ));
}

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
        is_zh: true,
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
        is_zh: false,
    };
    let mut empty_st = PopoverState::new(empty_content, PopoverCallbacks::default());
    empty_st.snap_open_settled();
    let esz = empty_st.window_size_dip();
    let mut ert = rune::Runtime::new(empty_st, popover_view, esz, rune::Env::new(true, 1.0));
    ert.frame(0.0);
    assert!(ert.presented("downloads-stack-empty").is_some());
    assert!(ert.presented("downloads-stack-open-explorer").is_some());
}

#[test]
fn window_fan_popover_caps_8_cards_hit_tests_hydrates_thumbnails_and_dispatches_select() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // 1. Cap at 8 cards even if 11 windows are provided, keeping width <= WINDOW_FAN_MAX_WIDTH_DIP.
    let cards_11: Vec<WindowFanCard> = (0..11)
        .map(|i| WindowFanCard::new(1000 + i as isize, format!("Document {i}"), i == 0, i == 2))
        .collect();
    let fan_11 = PopoverContent::WindowFan {
        app_id: "code".to_string(),
        app_name: "VS Code".to_string(),
        windows: cards_11,
        is_zh: false,
    };
    let (w11, h11) = compute_popover_size_dip(&fan_11);
    assert!(w11 <= WINDOW_FAN_MAX_WIDTH_DIP + 1e-3);
    let expected_h = WINDOW_FAN_PADDING_DIP * 2.0
        + WINDOW_FAN_HEADER_HEIGHT_DIP
        + WINDOW_FAN_HEADER_GAP_DIP
        + WINDOW_FAN_CARD_HEIGHT_DIP;
    assert!((h11 - expected_h).abs() < 1e-4);
    assert_eq!(popover_corner_radius_dip(&fan_11), WINDOW_FAN_CORNER_RADIUS_DIP);

    // 2. Render 3-card fan (active, minimized, fallback), hydrate thumbnail in place,
    //    hit-test cards with shadow margin, and click both dedicated callback & fallback action.
    let sample_thumb = RgbaImage::new(160, 100, vec![90u8; 160 * 100 * 4]).unwrap();
    let sample_icon = RgbaImage::new(64, 64, vec![200u8; 64 * 64 * 4]).unwrap();
    let fan_3 = PopoverContent::WindowFan {
        app_id: "edge".to_string(),
        app_name: "Microsoft Edge".to_string(),
        windows: vec![
            WindowFanCard::new(101, "Main Workspace", true, false),
            WindowFanCard::new(102, "Minimized Notes", false, true)
                .with_thumbnail(Some(sample_thumb.clone())),
            WindowFanCard::new(103, "DRM Protected Video", false, false)
                .with_app_icon(Some(sample_icon)),
        ],
        is_zh: true,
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

    // Pure hit-testing accounts for shadow_margin_dip.
    let card1_x = POPOVER_SHADOW_MARGIN_DIP
        + WINDOW_FAN_PADDING_DIP
        + WINDOW_FAN_CARD_WIDTH_DIP
        + WINDOW_FAN_CARD_GAP_DIP
        + 20.0;
    let card_y = POPOVER_SHADOW_MARGIN_DIP
        + WINDOW_FAN_PADDING_DIP
        + WINDOW_FAN_HEADER_HEIGHT_DIP
        + WINDOW_FAN_HEADER_GAP_DIP
        + 40.0;
    let hit = st
        .hit_test_window_fan_card_at(card1_x, card_y)
        .expect("hit card 1");
    assert_eq!(hit.index, 1);
    assert_eq!(hit.hwnd, 102);
    assert!(hit.is_minimized);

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
fn dock_context_menu_click_and_mid_flash_dismiss_still_dispatch_hide_close_and_quit() {
    use std::sync::Mutex;

    let dispatched = Arc::new(Mutex::new(Vec::<String>::new()));
    let dispatched_cb = Arc::clone(&dispatched);

    let app_id = r"c:\program files\clash verge\clash-verge.exe";
    let make_menu = |id: &str| PopoverContent::Menu {
        title: Some("Clash Verge".to_string()),
        items: vec![
            PopoverMenuItem::action(format!("dock:hide:{id}"), "隐藏")
                .enabled(true)
                .alt(format!("dock:hide_others:{id}"), "隐藏其他"),
            PopoverMenuItem::action(format!("dock:close_all:{id}"), "关闭全部窗口")
                .enabled(true),
            PopoverMenuItem::action(format!("dock:quit:{id}"), "退出")
                .enabled(true)
                .alt(format!("dock:force_quit:{id}"), "强制退出")
                .alt_destructive(true),
        ],
    };

    let mut st = PopoverState::new(
        make_menu(app_id),
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                dispatched_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    st.snap_open_settled();

    let win_sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, win_sz, rune::Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Click `dock:hide:...` and advance the real `popover_poll` through the 190ms confirm flash.
    let hide_key = format!("popover-item-dock:hide:{app_id}");
    let (hx, hy) = rt.find(&hide_key).expect("hide menu item rect");
    rt.pointer_move(hx, hy);
    rt.pointer_down(hx, hy);
    rt.pointer_up(hx, hy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.active_confirm_flash().is_some());
    for step in 1..=25 {
        let t = 0.01 + step as f64 * 0.015;
        rt.update_if(|st, tx| popover_poll(st, t, tx));
        rt.frame(0.015);
    }
    assert_eq!(
        *dispatched.lock().unwrap(),
        vec![format!("dock:hide:{app_id}")]
    );

    // 2. Re-open menu via `rt.update`, click `dock:close_all:...`, then simulate an outside
    //    click mid-flash via `flush_confirm_flash_action()` — the action MUST still execute.
    rt.update(|st, _| {
        st.open(make_menu(app_id));
        st.snap_open_settled();
    });
    rt.frame(1.0 / 60.0);
    let close_key = format!("popover-item-dock:close_all:{app_id}");
    let (cx, cy) = rt.find(&close_key).expect("close_all menu item rect");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.active_confirm_flash().is_some());
    assert!(rt.state.flush_confirm_flash_action());
    assert!(rt.state.active_confirm_flash().is_none());
    assert_eq!(
        *dispatched.lock().unwrap(),
        vec![
            format!("dock:hide:{app_id}"),
            format!("dock:close_all:{app_id}"),
        ]
    );

    // 3. Action IDs containing `/` are key-sanitized for Rune path safety while preserving the
    //    exact original `action_id` payload passed to `on_menu_action`.
    let slash_id = "vendor/clash";
    rt.update(|st, _| {
        st.open(make_menu(slash_id));
        st.snap_open_settled();
    });
    rt.frame(1.0 / 60.0);
    let (qx, qy) = rt
        .find("popover-item-dock:quit:vendor_clash")
        .expect("sanitized quit item rect");
    rt.pointer_move(qx, qy);
    rt.pointer_down(qx, qy);
    rt.pointer_up(qx, qy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.flush_confirm_flash_action());
    assert_eq!(
        dispatched.lock().unwrap().last().map(String::as_str),
        Some("dock:quit:vendor/clash")
    );
}

#[test]
fn popover_macos27_menu_radii_hover_key_and_cc_stadium_magnify_lens_thumbs() {
    // 1. Menu concentric 12/8 radii, 11pt separator slot, keycap shortcut grid, & live Hover+Key.
    let menu = PopoverContent::Menu {
        title: Some("Edit".to_string()),
        items: vec![
            PopoverMenuItem::Header("Clipboard".to_string()),
            PopoverMenuItem::action("copy", "Copy").shortcut("⌘C").checked(true),
            PopoverMenuItem::action("paste", "Paste and Match Style").shortcut("⇧⌘V"),
            PopoverMenuItem::Separator,
            PopoverMenuItem::action("close", "Close Window").shortcut("Alt+F4"),
        ],
    };
    assert_eq!(popover_corner_radius_dip(&menu), 12.0);
    assert_eq!(POPOVER_MENU_ROW_RADIUS_DIP, 8.0);
    assert_eq!(POPOVER_MENU_SEPARATOR_SLOT_HEIGHT_DIP, 11.0);

    let mut st = PopoverState::new(menu.clone(), PopoverCallbacks::default());
    st.open(menu);
    st.snap_open_settled();
    let sz = st.window_size_dip();
    let mut rt = rune::Runtime::new(st, popover_view, sz, rune::Env::new(true, 1.5));
    rt.frame(0.0);

    let sep_rect = rt.presented("popover-sep-3").expect("separator slot").0;
    assert!((sep_rect[3] - 11.0).abs() < 0.1);
    let (px, py) = rt.find("popover-item-paste").expect("paste item");
    rt.pointer_move(px, py);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.hovered_menu_index,
        Some(2),
        "pointer hover must activate Hover+Key row index for #0069F9 + white ink"
    );

    // 2. Control Center horizontal stadium capsule thumbs (28x18) + active MagnifyLens (36x26).
    let cc = PopoverContent::ControlCenter(ControlCenterState {
        volume_percent: 64,
        brightness_percent: Some(72),
        ..Default::default()
    });
    let mut cc_st = PopoverState::new(cc.clone(), PopoverCallbacks::default());
    cc_st.open(cc);
    cc_st.snap_open_settled();
    let cc_sz = cc_st.window_size_dip();
    let mut cc_rt = rune::Runtime::new(cc_st, popover_view, cc_sz, rune::Env::new(true, 1.5));
    cc_rt.frame(0.0);

    let vol_thumb_rest = cc_rt.presented("cc-volume-thumb").expect("volume thumb").0;
    let br_thumb_rest = cc_rt
        .presented("cc-brightness-thumb")
        .expect("brightness thumb")
        .0;
    assert!(
        vol_thumb_rest[2] > vol_thumb_rest[3] + 6.0
            && (vol_thumb_rest[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1
            && (vol_thumb_rest[3] - CC_SLIDER_THUMB_REST_H_DIP).abs() < 0.1,
        "volume thumb must be a horizontal stadium capsule at rest, got {vol_thumb_rest:?}"
    );
    assert!(
        (br_thumb_rest[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1
            && (br_thumb_rest[3] - CC_SLIDER_THUMB_REST_H_DIP).abs() < 0.1,
        "brightness thumb must be a horizontal stadium capsule at rest, got {br_thumb_rest:?}"
    );

    // Engaging Volume slider drag morphs ONLY volume thumb into MagnifyLens (36x26).
    cc_rt.update(|s, _| s.set_active_slider_drag(true));
    for step in 1..=36 {
        cc_rt.frame(step as f64 / 60.0);
    }
    let vol_thumb_drag = cc_rt.presented("cc-volume-thumb").expect("volume lens").0;
    let br_thumb_idle = cc_rt
        .presented("cc-brightness-thumb")
        .expect("brightness thumb stays resting")
        .0;
    assert!(
        (vol_thumb_drag[2] - CC_SLIDER_LENS_W_DIP).abs() < 0.25
            && (vol_thumb_drag[3] - CC_SLIDER_LENS_H_DIP).abs() < 0.25,
        "active volume drag must expand thumb into MagnifyLens, got {vol_thumb_drag:?}"
    );
    assert!(
        (br_thumb_idle[2] - CC_SLIDER_THUMB_REST_W_DIP).abs() < 0.1,
        "brightness thumb must stay at rest during volume drag"
    );

    // Reduce Transparency also keeps clean layout with opaque matte fallback (zero panic).
    cc_rt.update(|s, _| s.set_reduce_transparency(true));
    cc_rt.frame(37.0 / 60.0);
    let vol_thumb_rt = cc_rt.presented("cc-volume-thumb").expect("rt thumb").0;
    assert!((vol_thumb_rt[2] - CC_SLIDER_LENS_W_DIP).abs() < 0.25);
}

#[test]
fn dnd_moon_icon_is_centered_24x24_and_cc_circular_buttons_settle_monotonically() {
    assert_eq!(DND_MOON_ICON.view, 24.0);

    // 1. Verify exact rasterized bounding-box centering of `DND_MOON_ICON` on a 24×24 canvas @ 2x.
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
        assert!(x_max > x_min && y_max > y_min, "DND_MOON_ICON rendered empty");
        let cx = (x_min as f32 + x_max as f32 + 1.0) * 0.5;
        let cy = (y_min as f32 + y_max as f32 + 1.0) * 0.5;
        assert!(
            (cx - 24.0).abs() <= 0.5 && (cy - 24.0).abs() <= 0.5,
            "DND_MOON_ICON bbox center ({cx:.2}, {cy:.2}) deviated from (24.0, 24.0) (x={x_min}..={x_max}, y={y_min}..={y_max})"
        );
        assert!(
            ((x_max - x_min) as i32 - (y_max - y_min) as i32).abs() <= 1,
            "DND_MOON_ICON must be symmetric square bbox (x={x_min}..={x_max}, y={y_min}..={y_max})"
        );
    }

    // 2. Verify Control Center circular transport buttons & mute pill:
    //    - Click-through through isolated `.inert()` icon overlay fires callbacks cleanly
    //    - Fixed layout box size across press & release (zero Flex mutation)
    //    - Critically damped monotonic release (p[i+1] <= p[i], zero bounce) within <= 200ms
    //    - Isolated icon overlay stays strictly at scale == 1.0 and !moving throughout
    let play_hits = Arc::new(AtomicUsize::new(0));
    let mute_hits = Arc::new(AtomicUsize::new(0));
    let p_cb = Arc::clone(&play_hits);
    let m_cb = Arc::clone(&mute_hits);

    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 50,
            ..Default::default()
        }),
        PopoverCallbacks {
            on_media_play_pause: Some(Arc::new(move || {
                p_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_mute: Some(Arc::new(move || {
                m_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.snap_open_settled();
    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    for (wrap_key, btn_key, icon_key, expected_w, expected_h, counter) in [
        (
            "cc-media-play-pause-wrap",
            "cc-media-play-pause",
            "cc-media-play-pause-icon",
            28.0_f32,
            28.0_f32,
            &play_hits,
        ),
        (
            "cc-mute-btn-wrap",
            "cc-mute-btn",
            "cc-mute-btn-icon",
            26.0_f32,
            24.0_f32,
            &mute_hits,
        ),
    ] {
        let (bx, by) = rt.find(btn_key).unwrap_or_else(|| panic!("find {btn_key}"));
        let dt = 0.0166_f64;

        // PointerDown & hold 6 frames (~100ms)
        rt.pointer_down(bx, by);
        for _ in 0..6 {
            rt.frame(dt);
            let elems = rt.elements();
            let wrap = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(wrap_key))
                .unwrap_or_else(|| panic!("element {wrap_key}"));
            let btn = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(btn_key))
                .unwrap_or_else(|| panic!("element {btn_key}"));
            let ic = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(icon_key))
                .unwrap_or_else(|| panic!("element {icon_key}"));
            assert!(
                (wrap.rect[2] - expected_w).abs() < 0.05
                    && (wrap.rect[3] - expected_h).abs() < 0.05
                    && (btn.target[2] - expected_w).abs() < 0.05
                    && (btn.target[3] - expected_h).abs() < 0.05,
                "{btn_key} layout box mutated during press: wrap={:?} target={:?}",
                wrap.rect,
                btn.target
            );
            assert!(
                (ic.scale - 1.0).abs() < 1e-5,
                "{icon_key} must stay unscaled during press, got {}",
                ic.scale
            );
        }

        // PointerUp -> step 0..500ms @ 16.6ms
        rt.pointer_up(bx, by);
        let mut prev_press = f32::INFINITY;
        let mut prev_scale = f32::INFINITY;
        let mut settled_ms: Option<f64> = None;
        let total_steps = (0.500 / dt).ceil() as usize;
        for step in 1..=total_steps {
            rt.frame(dt);
            if step == 1 {
                assert_eq!(
                    counter.load(Ordering::SeqCst),
                    1,
                    "{btn_key} click-through callback must fire cleanly on release"
                );
            }
            let elems = rt.elements();
            let wrap = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(wrap_key))
                .unwrap();
            let btn = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(btn_key))
                .unwrap();
            let ic = elems
                .iter()
                .find(|e| e.key.as_deref() == Some(icon_key))
                .unwrap();
            assert!(
                (wrap.rect[2] - expected_w).abs() < 0.05
                    && (wrap.rect[3] - expected_h).abs() < 0.05
                    && (btn.target[2] - expected_w).abs() < 0.05
                    && (btn.target[3] - expected_h).abs() < 0.05,
                "{btn_key} layout box mutated during release step={step}: wrap={:?} target={:?}",
                wrap.rect,
                btn.target
            );
            assert!(
                btn.press <= prev_press + 1e-6,
                "{btn_key} step={step}: press bounced upward (prev={prev_press}, now={})",
                btn.press
            );
            assert!(
                btn.scale >= 1.0 - 1e-5 && btn.scale <= prev_scale + 1e-5,
                "{btn_key} step={step}: scale bounced (prev={prev_scale}, now={})",
                btn.scale
            );
            assert!(
                (ic.scale - 1.0).abs() < 1e-5 && !ic.moving,
                "{icon_key} step={step}: isolated icon moved or scaled (scale={}, moving={})",
                ic.scale,
                ic.moving
            );
            prev_press = btn.press;
            prev_scale = btn.scale;

            if !btn.moving && btn.press == 0.0 && (btn.scale - 1.0).abs() < 1e-5 && settled_ms.is_none() {
                settled_ms = Some(step as f64 * dt * 1000.0);
            }
        }
        let ms = settled_ms.unwrap_or_else(|| panic!("{btn_key} did not settle within 500ms"));
        assert!(
            ms <= 200.0,
            "{btn_key} release settled in {ms:.2}ms (must be <= 200ms)"
        );
        assert!(
            rt.wake_deadline().is_none(),
            "{btn_key} left stale wake_deadline after settle"
        );
    }
}

#[test]
fn control_center_ios_hotzone_separation_pull_down_push_up_scrim_and_zero_settings_jump() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let wifi_toggles = Arc::new(AtomicUsize::new(0));
    let bt_toggles = Arc::new(AtomicUsize::new(0));
    let wired_toggles = Arc::new(AtomicUsize::new(0));
    let legacy_net_opens = Arc::new(AtomicUsize::new(0));
    let legacy_bt_opens = Arc::new(AtomicUsize::new(0));
    let eth_settings_opens = Arc::new(AtomicUsize::new(0));
    let wifi_settings_opens = Arc::new(AtomicUsize::new(0));
    let bt_settings_opens = Arc::new(AtomicUsize::new(0));
    let sound_settings_opens = Arc::new(AtomicUsize::new(0));
    let prev_clicks = Arc::new(AtomicUsize::new(0));
    let next_clicks = Arc::new(AtomicUsize::new(0));

    let callbacks = PopoverCallbacks {
        on_toggle_wired: Some(Arc::new({
            let c = Arc::clone(&wired_toggles);
            move |_, _| {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_toggle_wifi: Some(Arc::new({
            let c = Arc::clone(&wifi_toggles);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_toggle_bluetooth: Some(Arc::new({
            let c = Arc::clone(&bt_toggles);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_network: Some(Arc::new({
            let c = Arc::clone(&legacy_net_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_bluetooth: Some(Arc::new({
            let c = Arc::clone(&legacy_bt_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_ethernet_settings: Some(Arc::new({
            let c = Arc::clone(&eth_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_wifi_settings: Some(Arc::new({
            let c = Arc::clone(&wifi_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_bluetooth_settings: Some(Arc::new({
            let c = Arc::clone(&bt_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_open_sound_settings: Some(Arc::new({
            let c = Arc::clone(&sound_settings_opens);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_media_prev: Some(Arc::new({
            let c = Arc::clone(&prev_clicks);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        on_media_next: Some(Arc::new({
            let c = Arc::clone(&next_clicks);
            move || {
                c.fetch_add(1, Ordering::SeqCst);
            }
        })),
        ..Default::default()
    };

    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            ethernet_connected: true,
            ethernet_admin_enabled: true,
            ethernet_speed_label: Some("2.5 Gbps".into()),
            wifi_adapter_present: true,
            wifi_radio_on: false,
            wifi_connected: false,
            bluetooth_available: true,
            bluetooth_enabled: false,
            media_title: Some("Song".into()),
            media_can_prev: false,
            media_can_next: true,
            ..Default::default()
        }),
        callbacks,
    );
    st.snap_open_settled();
    let sz = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);

    let total_settings_opens = || {
        legacy_net_opens.load(Ordering::SeqCst)
            + legacy_bt_opens.load(Ordering::SeqCst)
            + eth_settings_opens.load(Ordering::SeqCst)
            + wifi_settings_opens.load(Ordering::SeqCst)
            + bt_settings_opens.load(Ordering::SeqCst)
            + sound_settings_opens.load(Ordering::SeqCst)
    };

    let settle_frames = |rt: &mut Runtime<PopoverState>, base_t: f64| {
        for i in 1..=60 {
            let t = base_t + i as f64 / 60.0;
            rt.update_if(|st, tx| popover_poll(st, t, tx));
            rt.frame(1.0 / 60.0);
        }
    };

    // 1. Click Wi-Fi CircleToggleZone (< 5 DIP travel): flips radio ONLY, never opens sheet or Settings!
    let (wx, wy) = rt.find("cc-circle-wifi").expect("find cc-circle-wifi");
    rt.pointer_down(wx, wy);
    rt.pointer_move(wx + 1.5, wy + 1.5);
    rt.pointer_up(wx + 1.5, wy + 1.5);
    rt.frame(0.02);
    assert_eq!(wifi_toggles.load(Ordering::SeqCst), 1);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(cc) if cc.wifi_radio_on
    ));
    assert_eq!(total_settings_opens(), 0);

    // 2. Click Bluetooth CircleToggleZone: flips Bluetooth ONLY, never opens sheet or Settings!
    let (bx, by) = rt.find("cc-circle-bluetooth").expect("find cc-circle-bluetooth");
    rt.pointer_down(bx, by);
    rt.pointer_move(bx + 1.0, by + 1.0);
    rt.pointer_up(bx + 1.0, by + 1.0);
    rt.frame(0.04);
    assert_eq!(bt_toggles.load(Ordering::SeqCst), 1);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(cc) if cc.bluetooth_enabled
    ));
    assert_eq!(total_settings_opens(), 0);

    // 3. Click Wi-Fi OuterExpandZone (< 5 DIP travel): opens Wi-Fi floating sheet WITHOUT toggling Wi-Fi!
    let (ox, oy) = rt.find("cc-outer-wifi").expect("find cc-outer-wifi");
    rt.pointer_down(ox, oy);
    rt.pointer_move(ox + 1.0, oy);
    rt.pointer_up(ox + 1.0, oy);
    settle_frames(&mut rt, 0.05);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Wifi)
    );
    assert_eq!(
        wifi_toggles.load(Ordering::SeqCst),
        1,
        "clicking OuterExpandZone must NOT toggle Wi-Fi switch"
    );
    assert_eq!(total_settings_opens(), 0);

    // 4. Switch in place between `[ 无线网络 | 有线网络 ]` inside the Network floating sheet.
    let (tx, ty) = rt.find("cc-net-tab-wired").expect("find cc-net-tab-wired");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.75);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Wired)
    );

    // 5. Dismiss Method ①: click dimmed backdrop scrim outside sheet (`(3.0, 3.0)`).
    rt.pointer_down(3.0, 3.0);
    rt.pointer_up(3.0, 3.0);
    settle_frames(&mut rt, 0.80);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(rt.find("cc-floating-sheet").is_none());

    // 6. Pull-Down Gesture starting INSIDE CircleToggleZone (`dy = 16.0 >= 12.0`):
    //    MUST cancel toggle flip and expand Bluetooth floating sheet!
    let (bx, by) = rt.find("cc-circle-bluetooth").expect("find cc-circle-bluetooth");
    rt.pointer_down(bx, by);
    rt.pointer_move(bx, by + 6.0);
    rt.frame(1.50);
    assert!(
        rt.state.cc_pull_preview.is_some(),
        "0 < dy < 12 DIP should activate rubber-band pull preview"
    );
    rt.pointer_move(bx, by + 16.0);
    rt.pointer_up(bx, by + 16.0);
    settle_frames(&mut rt, 1.55);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Bluetooth)
    );
    assert_eq!(
        bt_toggles.load(Ordering::SeqCst),
        1,
        "pull-down gesture starting on circle must cancel switch toggle"
    );

    // 7. Dismiss Method ②: push up >= 14 DIP on floating sheet top drag zone (`dy = -18.0`).
    let (dx, dy) = rt
        .find("cc-sheet-drag-zone")
        .expect("find cc-sheet-drag-zone");
    rt.pointer_down(dx, dy);
    rt.pointer_move(dx, dy - 18.0);
    rt.pointer_up(dx, dy - 18.0);
    settle_frames(&mut rt, 2.30);
    assert_eq!(rt.state.active_floating_sheet, None);

    // 8. Downward wheel scroll over Wired row expands Wired sheet; Escape dismisses sheet first.
    let (rx, ry) = rt.find("cc-row-wired").expect("find cc-row-wired");
    rt.wheel_event(rune::WheelEvent::new(0.0, -24.0).at(rx, ry));
    settle_frames(&mut rt, 3.10);
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::Wired)
    );
    assert!(
        rt.state.handle_escape_key(None),
        "Escape must consume and close floating sheet first"
    );
    settle_frames(&mut rt, 3.80);
    assert_eq!(rt.state.active_floating_sheet, None);

    // 9. Verify disabled media_can_prev stays inert while media_can_next fires.
    let (px, py) = rt.find("cc-media-prev").expect("find cc-media-prev");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(4.60);
    assert_eq!(prev_clicks.load(Ordering::SeqCst), 0);
    let (nx, ny) = rt.find("cc-media-next").expect("find cc-media-next");
    rt.pointer_down(nx, ny);
    rt.pointer_up(nx, ny);
    rt.frame(4.62);
    assert_eq!(next_clicks.load(Ordering::SeqCst), 1);

    // Primary view MUST have triggered ZERO settings jumps throughout all interactions!
    assert_eq!(
        total_settings_opens(),
        0,
        "primary Control Center view must NEVER open ms-settings"
    );

    // 10. Only the bottom footer row inside an expanded sheet may launch Settings.
    rt.update(|st, _| {
        st.snap_cc_floating_sheet_settled(ControlCenterSheetKind::Wired);
    });
    rt.frame(4.70);
    let (fx, fy) = rt
        .find("cc-sheet-settings-footer")
        .expect("find cc-sheet-settings-footer");
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    rt.frame(4.72);
    assert_eq!(eth_settings_opens.load(Ordering::SeqCst), 1);
}

#[test]
fn control_center_dual_network_coexistence_and_bluetooth_subtitle_and_bento_symmetry() {
    // Wired 1 Gbps connected + Wi-Fi on & unconnected + Bluetooth on with 0 connected devices
    // (even if legacy radio_name contains "蓝牙").
    let cc = ControlCenterState {
        ethernet_connected: true,
        ethernet_admin_enabled: true,
        ethernet_speed_label: Some("1 Gbps".into()),
        wifi_adapter_present: true,
        wifi_radio_on: true,
        wifi_connected: false,
        wifi_ssid: None,
        bluetooth_available: true,
        bluetooth_enabled: true,
        bluetooth_name: Some("蓝牙".into()),
        bluetooth_paired_devices: Vec::new(),
        energy_saver_enabled: Some(false),
        locale: UiLocale::ZhCn,
        ..Default::default()
    };
    assert_eq!(format_wired_subtitle(&cc), "已连接 · 1 Gbps");
    assert_eq!(format_wifi_subtitle(&cc), "未连接");
    assert_eq!(
        format_bluetooth_subtitle(&cc),
        "已开启",
        "Bluetooth subtitle with 0 connected devices must be '已开启' and NEVER '蓝牙'"
    );

    // Additional states: no Wi-Fi adapter, Wi-Fi connected, BT 1 & 2 connected devices.
    let mut cc2 = cc.clone();
    cc2.wifi_adapter_present = false;
    cc2.ethernet_connected = false;
    cc2.ethernet_admin_enabled = true;
    cc2.bluetooth_paired_devices = vec![BluetoothDeviceViewItem {
        id: "b1".into(),
        container_id: None,
        name: "AirPods Pro".into(),
        is_paired: true,
        is_connected: true,
        is_audio: true,
        is_connecting: false,
        battery_percent: None,
    }];
    assert_eq!(format_wired_subtitle(&cc2), "未插网线");
    assert_eq!(format_wifi_subtitle(&cc2), "无无线网卡");
    assert_eq!(format_bluetooth_subtitle(&cc2), "AirPods Pro");

    cc2.bluetooth_paired_devices.push(BluetoothDeviceViewItem {
        id: "b2".into(),
        container_id: None,
        name: "MX Master 3S".into(),
        is_paired: true,
        is_connected: true,
        is_audio: false,
        is_connecting: false,
        battery_percent: None,
    });
    assert_eq!(format_bluetooth_subtitle(&cc2), "已连接 2 台");

    // Verify Bento pixel-exact symmetry:
    // Left connectivity card height == Right 3 stacked tiles height (`178.0 DIP`),
    // Row 2 Reduce Motion width == Energy Saver width (`146.0 DIP`).
    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(cc),
        PopoverCallbacks::default(),
    );
    st.snap_open_settled();
    let sz = st.size_dip();
    assert_eq!(sz, (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP));
    let mut rt = Runtime::new(st, popover_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);
    let elems = rt.elements();
    let rect_of = |key: &str| {
        elems
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element {key}"))
            .rect
    };
    let conn_r = rect_of("cc-connectivity-card");
    let toggles_r = rect_of("cc-toggles-col");
    assert!(
        (conn_r[3] - toggles_r[3]).abs() < 0.01 && (conn_r[3] - 178.0).abs() < 0.01,
        "Row 1 left/right must be strictly equal height 178 DIP: left={conn_r:?}, right={toggles_r:?}"
    );
    let rm_r = rect_of("cc-toggle-reduce-motion");
    let es_r = rect_of("cc-toggle-energy-saver");
    assert!(
        (rm_r[2] - es_r[2]).abs() < 0.01 && (rm_r[2] - CC_BENTO_COL_W_DIP).abs() < 0.01,
        "Row 2 Reduce Motion & Energy Saver must be symmetric 2-column (146 DIP each): rm={rm_r:?}, es={es_r:?}"
    );
}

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
fn apple_menu_covers_all_win_x_entries_and_submenus_bilingually() {
    use crate::i18n::build_apple_menu_items_with_search_hotkey;
    use crate::state::ShellAction;

    let zh = build_apple_menu_items_with_search_hotkey(UiLocale::ZhCn, true, "Alt+Space");
    let en = build_apple_menu_items_with_search_hotkey(UiLocale::EnUs, false, "Win+S");
    assert_eq!(zh.len(), en.len());
    assert_eq!(zh[0].effective_id(false), Some("apple:about"));
    assert_eq!(zh[0].effective_id(true), Some("apple:system_info"));

    for id in [
        "apple:settings",
        "apple:taskmgr",
        "apple:explorer",
        "apple:terminal",
        "apple:terminal_admin",
        "apple:sub:system_tools",
        "apple:search",
        "apple:run",
        "apple:desktop",
        "apple:autohide",
        "apple:lock",
        "apple:sub:power",
        "apple:quit",
    ] {
        assert!(
            zh.iter().any(|it| it.effective_id(false) == Some(id)),
            "missing top-level zh item {id}"
        );
        assert!(
            en.iter().any(|it| it.effective_id(false) == Some(id)),
            "missing top-level en item {id}"
        );
    }

    let search_item = zh
        .iter()
        .find(|it| it.effective_id(false) == Some("apple:search"))
        .expect("apple:search");
    assert_eq!(search_item.effective_id(true), Some("apple:win_search"));

    let tools_sub = zh
        .iter()
        .find_map(|it| match it {
            PopoverMenuItem::Submenu { id, items, .. } if id == "apple:sub:system_tools" => {
                Some(items)
            }
            _ => None,
        })
        .expect("apple:sub:system_tools");
    for id in [
        "apple:installed_apps",
        "apple:power_options",
        "apple:system_about",
        "apple:network_connections",
        "apple:device_manager",
        "apple:disk_management",
        "apple:event_viewer",
        "apple:computer_management",
    ] {
        assert!(
            tools_sub.iter().any(|it| it.effective_id(false) == Some(id)),
            "missing system tools submenu item {id}"
        );
    }

    let power_sub = en
        .iter()
        .find_map(|it| match it {
            PopoverMenuItem::Submenu { id, items, .. } if id == "apple:sub:power" => Some(items),
            _ => None,
        })
        .expect("apple:sub:power");
    for id in ["apple:sleep", "apple:restart", "apple:shutdown", "apple:sign_out"] {
        assert!(
            power_sub.iter().any(|it| it.effective_id(false) == Some(id)),
            "missing power submenu item {id}"
        );
    }

    assert_eq!(
        ShellAction::from_menu_action_id("apple:sign_out", false),
        Some(ShellAction::SignOut { skip_confirm: false })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:sign_out", true),
        Some(ShellAction::SignOut { skip_confirm: true })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:restart", false),
        Some(ShellAction::Restart { skip_confirm: false })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:shutdown", true),
        Some(ShellAction::ShutDown { skip_confirm: true })
    );
}

#[test]
fn cascading_submenu_layout_hit_test_hover_flash_and_layered_escape() {
    let items = crate::i18n::build_apple_menu_items(UiLocale::ZhCn, true);
    let tools_idx = items
        .iter()
        .position(|it| matches!(it, PopoverMenuItem::Submenu { id, .. } if id == "apple:sub:system_tools"))
        .expect("tools submenu index");

    let fired = Arc::new(Mutex::new(Vec::<String>::new()));
    let fired_cb = Arc::clone(&fired);
    let sub_events = Arc::new(Mutex::new(Vec::<Option<usize>>::new()));
    let sub_cb = Arc::clone(&sub_events);

    let mut st = PopoverState::new(
        PopoverContent::Menu { title: None, items },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                fired_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    st.set_shadow_margin_dip(20.0);
    st.set_on_submenu_changed(Some(Arc::new(move |idx| {
        sub_cb.lock().unwrap().push(idx);
    })));
    st.snap_open_settled();

    let base_layout = st.active_menu_layout_dip().expect("base layout");
    assert!(base_layout.submenu_rect.is_none());

    // Hovering onto submenu trigger row opens cascading submenu cleanly.
    let sub_hit = super::hit_test_menu_with_submenu_at(
        &st.content,
        None,
        MenuSubmenuSide::Right,
        base_layout.parent_rect[2] * 0.5,
        base_layout.trigger_row_y + 12.0,
        false,
    );
    // Compute exact trigger row y by opening once and checking hit-test row rect.
    st.open_submenu(tools_idx);
    let expanded = st.active_menu_layout_dip().expect("expanded layout");
    let sr = expanded.submenu_rect.expect("submenu_rect");
    let br = expanded.bridge_rect.expect("bridge_rect");
    assert!((sr[0] - (expanded.parent_rect[2] + POPOVER_SUBMENU_GAP_DIP)).abs() < 0.01);
    assert!((br[2] - POPOVER_SUBMENU_GAP_DIP).abs() < 0.01);
    assert_eq!(sub_events.lock().unwrap().as_slice(), &[Some(tools_idx)]);

    // Transparent air directly above submenu card must NOT count as inside card!
    let margin = 20.0;
    assert!(!st.is_point_in_card_dip(margin + sr[0] + 20.0, margin + 4.0));
    // Inside parent, bridge, and submenu cards MUST count as inside card.
    assert!(st.is_point_in_card_dip(margin + sr[0] + 20.0, margin + sr[1] + 20.0));
    assert!(st.is_point_in_card_dip(margin + br[0] + 2.0, margin + expanded.trigger_row_y + 10.0));

    // Clicking parent submenu trigger row MUST keep menu open without triggering flash!
    let parent_trig_hit = st
        .hit_test_menu_item_at(
            margin + expanded.parent_rect[0] + 40.0,
            margin + expanded.trigger_row_y + 10.0,
        )
        .expect("parent trigger hit");
    assert!(parent_trig_hit.is_submenu);
    assert!(!st.execute_menu_hit_with_flash(&parent_trig_hit));
    assert!(st.active_confirm_flash().is_none());

    // Dragging into submenu card highlights child item and leaves open_submenu_index intact.
    let child_hit = st
        .set_drag_hover_point(Some((margin + sr[0] + 40.0, margin + sr[1] + 15.0)))
        .expect("submenu first child");
    assert_eq!(child_hit.id, "apple:installed_apps");
    assert_eq!(child_hit.submenu_parent_index, Some(tools_idx));
    assert_eq!(st.hovered_menu_index, None);
    assert_eq!(st.hovered_submenu_item_index, Some(0));
    assert_eq!(st.open_submenu_index, Some(tools_idx));

    // Left-flips place submenu at x = 0 and shift parent to x = sr[2] + gap.
    st.set_submenu_side(MenuSubmenuSide::Left);
    let left_layout = st.active_menu_layout_dip().expect("left layout");
    let left_sr = left_layout.submenu_rect.expect("left sr");
    assert_eq!(left_sr[0], 0.0);
    assert!((left_layout.parent_rect[0] - (left_sr[2] + POPOVER_SUBMENU_GAP_DIP)).abs() < 0.01);

    // Layered Escape: first Escape collapses ONLY the submenu; second returns false.
    assert!(st.handle_escape_key(None));
    assert_eq!(st.open_submenu_index, None);
    assert_eq!(sub_events.lock().unwrap().as_slice(), &[Some(tools_idx), None]);
    assert!(!st.handle_escape_key(None));

    // Executing child item triggers 2-pulse confirmation flash and invokes action callback cleanly.
    st.set_submenu_side(MenuSubmenuSide::Right);
    assert!(st.execute_menu_hit_with_flash(&child_hit));
    assert!(st.advance_confirm_flash(1.0));
    assert!(!st.advance_confirm_flash(1.3));
    assert_eq!(fired.lock().unwrap().as_slice(), &["apple:installed_apps"]);
    let _ = sub_hit;
}
