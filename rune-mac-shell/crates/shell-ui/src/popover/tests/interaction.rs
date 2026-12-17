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
fn visual_effects_tile_and_sheet_preserve_reduce_motion_toggle_and_emit_callbacks() {
    let rm_hits = Arc::new(AtomicUsize::new(0));
    let mag_hits = Arc::new(AtomicUsize::new(0));
    let anim_vals = Arc::new(Mutex::new(Vec::<crate::WindowAnimationStyle>::new()));
    let glass_vals = Arc::new(Mutex::new(Vec::<crate::GlassEffectStyle>::new()));
    let blur_vals = Arc::new(Mutex::new(Vec::<u32>::new()));
    let settings_hits = Arc::new(AtomicUsize::new(0));

    let rm_cb = Arc::clone(&rm_hits);
    let mag_cb = Arc::clone(&mag_hits);
    let anim_cb = Arc::clone(&anim_vals);
    let glass_cb = Arc::clone(&glass_vals);
    let blur_cb = Arc::clone(&blur_vals);
    let settings_cb = Arc::clone(&settings_hits);

    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState::default()),
        PopoverCallbacks {
            on_toggle_reduce_motion: Some(Arc::new(move || {
                rm_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_dock_magnify: Some(Arc::new(move || {
                mag_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_set_window_animation_style: Some(Arc::new(move |style| {
                anim_cb.lock().unwrap().push(style);
            })),
            on_set_glass_effect_style: Some(Arc::new(move |style| {
                glass_cb.lock().unwrap().push(style);
            })),
            on_set_glass_blur_strength: Some(Arc::new(move |val| {
                blur_cb.lock().unwrap().push(val);
            })),
            on_open_settings: Some(Arc::new(move || {
                settings_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
    );
    st.snap_open_settled();
    let size = st.size_dip();
    let mut rt = Runtime::new(st, popover_view, size, Env::new(true, 1.5));
    rt.frame(0.0);

    let click_key = |rt: &mut Runtime<PopoverState>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };

    // 1. Center of `cc-toggle-reduce-motion` toggles reduce_motion and does NOT open sheet.
    click_key(&mut rt, "cc-toggle-reduce-motion");
    assert_eq!(rm_hits.load(Ordering::SeqCst), 1);
    assert_eq!(rt.state.active_floating_sheet, None);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(cc) if cc.reduce_motion
    ));

    // 2. Trailing chevron opens VisualEffects floating sheet without toggling reduce_motion.
    click_key(&mut rt, "cc-visual-effects-expand");
    assert_eq!(
        rt.state.active_floating_sheet,
        Some(ControlCenterSheetKind::VisualEffects)
    );
    assert_eq!(rm_hits.load(Ordering::SeqCst), 1);

    // 3. Settle VisualEffects sheet and exercise animation, glass, blur & switches.
    rt.update(|s, _| {
        s.snap_cc_floating_sheet_settled(ControlCenterSheetKind::VisualEffects);
    });
    rt.frame(0.0);

    click_key(&mut rt, "cc-ve-anim-scale");
    click_key(&mut rt, "cc-ve-glass-light");
    click_key(&mut rt, "cc-ve-blur-low");
    click_key(&mut rt, "cc-ve-opt-reduce-motion");
    click_key(&mut rt, "cc-ve-opt-dock-magnify");

    assert_eq!(
        anim_vals.lock().unwrap().as_slice(),
        &[crate::WindowAnimationStyle::Scale]
    );
    assert_eq!(
        glass_vals.lock().unwrap().as_slice(),
        &[crate::GlassEffectStyle::LightBlur]
    );
    assert_eq!(blur_vals.lock().unwrap().as_slice(), &[60]);
    assert_eq!(rm_hits.load(Ordering::SeqCst), 2);
    assert_eq!(mag_hits.load(Ordering::SeqCst), 1);
    assert!(matches!(
        &rt.state.content,
        PopoverContent::ControlCenter(cc)
            if cc.window_animation_style == crate::WindowAnimationStyle::Scale
                && cc.glass_effect_style == crate::GlassEffectStyle::LightBlur
                && cc.glass_blur_strength == 60
                && !cc.reduce_motion
                && !cc.dock_magnify_enabled
    ));

    click_key(&mut rt, "cc-sheet-settings-footer");
    assert_eq!(settings_hits.load(Ordering::SeqCst), 1);
}

#[test]
fn popover_open_reveal_self_heals_without_on_mount_and_clears_to_zero_hz() {
    fn no_mount_view(_state: &PopoverState, _cx: &mut Cx<PopoverState>) -> rune::El {
        el().size(200.0, 200.0)
    }

    let mut st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState::default()),
        PopoverCallbacks::default(),
    );
    st.open(PopoverContent::ControlCenter(ControlCenterState::default()));
    assert!(st.is_open);
    assert!(st.is_open_reveal_stuck());
    assert!(st.open_reveal_pending);

    let size = st.size_dip();
    let mut rt = Runtime::new(st, no_mount_view, size, Env::new(true, 1.5));
    rt.frame(0.0);

    // Drive `popover_poll` across `>= 0.16s` (self-heal snap) and `>= 0.22s` (idle cleanup).
    for step in 0..16 {
        let t = (step as f64) * 0.02;
        rt.update_if(|state, tx| popover_poll(state, t, tx));
        rt.frame(0.02);
    }

    assert!(rt.state.is_open);
    assert!(
        rt.state.content_opacity_value() >= 0.99,
        "content_opacity should self-heal to 1.0 even if on_mount never ran, got {}",
        rt.state.content_opacity_value()
    );
    assert!(!rt.state.is_open_reveal_stuck());
    assert!(!rt.state.should_trigger_blank_guard());
    assert!(!rt.state.open_reveal_pending);
}

#[test]
fn open_while_confirm_flash_active_uses_flushed_callback_without_closing_new_popover() {
    let normal_closes = Arc::new(AtomicUsize::new(0));
    let flushed_actions = Arc::new(Mutex::new(Vec::<String>::new()));
    let n_cb = Arc::clone(&normal_closes);
    let f_cb = Arc::clone(&flushed_actions);

    let mut st = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: vec![PopoverMenuItem::action("settings:open", "Settings")],
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |_| {
                n_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_flushed_menu_action: Some(Arc::new(move |action_id| {
                f_cb.lock().unwrap().push(action_id.to_string());
            })),
            ..Default::default()
        },
    );
    st.snap_open_settled();
    st.begin_menu_confirm_flash("settings:open");
    assert!(st.active_confirm_flash().is_some());

    // Immediately opening another menu/popover flushes via `on_flushed_menu_action` without
    // triggering `on_menu_action` (`ctrl.close()`), leaving the new popover open and unblanked.
    st.open(PopoverContent::Menu {
        title: None,
        items: vec![PopoverMenuItem::action("dock:prefs", "Dock Preferences")],
    });

    assert_eq!(normal_closes.load(Ordering::SeqCst), 0);
    assert_eq!(
        flushed_actions.lock().unwrap().as_slice(),
        &["settings:open"]
    );
    assert!(st.is_open);
    assert!(st.active_confirm_flash().is_none());
}

#[test]
fn advance_confirm_flash_completion_clears_is_open_and_avoids_blank_guard() {
    for reduce_motion in [false, true] {
        let fired = Arc::new(Mutex::new(Vec::<String>::new()));
        let fired_cb = Arc::clone(&fired);
        let mut st = PopoverState::new(
            PopoverContent::Menu {
                title: None,
                items: vec![PopoverMenuItem::action("dock:activate", "Activate")],
            },
            PopoverCallbacks {
                on_menu_action: Some(Arc::new(move |id| {
                    fired_cb.lock().unwrap().push(id.to_string());
                })),
                ..Default::default()
            },
        );
        st.set_reduce_motion(reduce_motion);
        st.snap_open_settled();
        st.begin_menu_confirm_flash("dock:activate");
        assert!(st.advance_confirm_flash(1.0));
        assert!(!st.advance_confirm_flash(2.0));
        assert_eq!(fired.lock().unwrap().as_slice(), &["dock:activate"]);
        assert!(!st.is_open, "reduce_motion={reduce_motion}");
        assert!(
            !st.should_trigger_blank_guard(),
            "confirm-flash completion must not leave blank_guard armed (reduce_motion={reduce_motion})"
        );
    }
}

