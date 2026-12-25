use super::*;

#[test]
fn dock_hig_capsule_constants_and_auto_hide_clearance() {
    assert_eq!(DOCK_ICON_BASE_SIZE_DIP, 44.0);
    assert_eq!(DOCK_PAD_TOP_DIP, 9.0);
    assert_eq!(DOCK_DOT_GAP_DIP, 3.0);
    assert_eq!(DOCK_DOT_SIZE_DIP, 4.0);
    assert_eq!(DOCK_PAD_BOTTOM_DIP, 4.0);
    const { assert!(DOCK_PAD_BOTTOM_DIP >= 4.0) };
    assert_eq!(DOCK_PAD_X_DIP, 10.0);
    assert_eq!(DOCK_CORNER_RADIUS_DIP, 19.0);
    assert_eq!(DOCK_DIVIDER_HEIGHT_DIP, 36.0);
    assert_eq!(DOCK_DIVIDER_SLOT_SPAN_DIP, 13.0);
    assert_eq!(DOCK_DIVIDER_SIDE_MARGIN_DIP, 9.0);
    assert_eq!(DOCK_PILL_HEIGHT_DIP, 64.0);
    assert_eq!(DOCK_WINDOW_HEIGHT_DIP, 160.0);

    // Resting pill top + auto-hide slide clears full window height plus upward shadow bleed (>= 8 DIP).
    let rest = compute_dock_pill_bounds_with_trash(1440.0, DOCK_WINDOW_HEIGHT_DIP, 8);
    assert_eq!(
        rest.y,
        DOCK_WINDOW_HEIGHT_DIP - DOCK_BOTTOM_MARGIN_DIP - DOCK_PILL_HEIGHT_DIP
    );
    assert_eq!(rest.y, 90.0);
    assert_eq!(rest.height, 64.0);
    assert_eq!(rest.radius, 19.0);
    assert!(
        rest.y + DOCK_AUTO_HIDE_OFFSET_Y_DIP >= DOCK_WINDOW_HEIGHT_DIP + 8.0,
        "auto-hide slide must clear window bottom and upward shadow bleed"
    );

    // Peak 1.48x fisheye icon (bottom-anchored with 0 lift) + 10 DIP tooltip gap + 6 DIP arrow clearance + 24 DIP tooltip + 36 DIP shadow headroom fits inside window.
    let peak_icon_top =
        rest.y + DOCK_PAD_TOP_DIP - DOCK_ICON_BASE_SIZE_DIP * (DOCK_MAX_SCALE - 1.0);
    let peak_tooltip_top = peak_icon_top
        - DOCK_TOOLTIP_GAP_DIP
        - DOCK_TOOLTIP_ARROW_CLEARANCE_DIP
        - DOCK_TOOLTIP_HEIGHT_DIP;
    assert!(
        peak_tooltip_top >= POPOVER_SHADOW_MARGIN_DIP,
        "tooltip headroom too tight at peak fisheye: top={peak_tooltip_top}"
    );
}

#[test]
fn dock_horizontal_padding_is_symmetric_around_apps_divider_and_trash() {
    let bounds = compute_dock_pill_bounds_with_trash(1440.0, DOCK_WINDOW_HEIGHT_DIP, 6);
    let first_left = dock_slot_center_x(0, 6) - DOCK_ICON_BASE_SIZE_DIP * 0.5;
    let last_app_right = dock_slot_center_x(5, 6) + DOCK_ICON_BASE_SIZE_DIP * 0.5;
    let trash_left = dock_slot_center_x(6, 6) - DOCK_ICON_BASE_SIZE_DIP * 0.5;
    let trash_right = dock_slot_center_x(6, 6) + DOCK_ICON_BASE_SIZE_DIP * 0.5;
    assert!((first_left - DOCK_PAD_X_DIP).abs() < 1e-4);
    assert!(((bounds.width - trash_right) - DOCK_PAD_X_DIP).abs() < 1e-4);
    // Divider channel = 8.0 (left margin) + 1.0 (divider) + 8.0 (right margin) = 17.0 DIP.
    assert!((trash_left - last_app_right - (DOCK_DIVIDER_SIDE_MARGIN_DIP * 2.0 + DOCK_DIVIDER_WIDTH_DIP)).abs() < 1e-4);
}

#[test]
fn dock_reduce_motion_disables_fisheye_and_bounce_while_drag_drop_keeps_dot_baseline() {
    let mut items = vec![
        DockItemState::new("finder", "Finder"),
        DockItemState::new("notes", "Notes"),
    ];
    items[0].is_running = true;
    items[1].is_running = true;
    let mut state = DockState::new(
        items,
        crate::state::DockCallbacks::default(),
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_reduce_motion(true);
    let rest = state.current_resting_bounds();

    let mut rt = rune::Runtime::new(
        state,
        dock_view,
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
        rune::Env::new(true, 1.5),
    );
    rt.poll = Some(crate::state::dock_poll);
    rt.frame(0.0);
    let dot0_y = rt.presented("dock-dot-finder").expect("dot0").0[1];

    let (nx, ny) = rt.find("dock-btn-notes").expect("notes btn");
    rt.pointer_move(nx, ny);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    // Fisheye width does not expand under Reduce Motion.
    assert!((rt.state.current_animated_bounds().width - rest.width).abs() < 1e-3);
    rt.state.trigger_launch_bounce(1);
    assert!(!rt.state.has_active_bounce());

    // Drag-drop highlight & unread red badge do not shift running-dot baseline.
    rt.update(|state, _| {
        state.items[0].unread_count = 128;
        state.set_drag_drop_hover_index(Some(0));
    });
    rt.frame(1.0 / 60.0);
    let dot0_after = rt.presented("dock-dot-finder").expect("dot0 after").0[1];
    assert!((dot0_after - dot0_y).abs() < 1e-3);
    assert!(rt.presented("dock-badge-finder").is_some());
    assert_eq!(format_dock_badge_label(0), None);
    assert_eq!(format_dock_badge_label(7).as_deref(), Some("7"));
    assert_eq!(format_dock_badge_label(128).as_deref(), Some("99+"));
}

#[test]
fn dock_autoshrink_10_to_40_items_preserves_concentricity_shadow_margin_and_flat_dot_baseline()
{
    assert_eq!(DOCK_MIN_ICON_SIZE_DIP, 24.0);
    assert_eq!(DOCK_SCREEN_EDGE_MARGIN_DIP, 16.0);
    assert_eq!(DOCK_DRAG_OUT_THRESHOLD_DIP, 60.0);

    for monitor_w in [1280.0_f32, 1440.0, 1920.0] {
        let mut prev_eff = DOCK_ICON_BASE_SIZE_DIP;
        for app_count in 10..=40 {
            let total_slots = app_count + 1;
            let m = DockScaleMetrics::for_monitor(
                DOCK_ICON_BASE_SIZE_DIP,
                total_slots,
                true,
                monitor_w,
            );
            assert!(
                m.effective_icon_dip >= DOCK_MIN_ICON_SIZE_DIP
                    && m.effective_icon_dip <= DOCK_ICON_BASE_SIZE_DIP,
                "monitor={monitor_w}, apps={app_count}: effective={} out of [24, 44]",
                m.effective_icon_dip
            );
            // Monotonically non-increasing as app_count grows.
            assert!(
                m.effective_icon_dip <= prev_eff + 1e-4,
                "monitor={monitor_w}, apps={app_count}: effective grew from {prev_eff} to {}",
                m.effective_icon_dip
            );
            prev_eff = m.effective_icon_dip;

            // Corner Concentricity Law: |R_outer - (R_inner + pad)| <= 1.0 DIP at every size.
            assert!(
                m.concentricity_error_top_dip() <= crate::tokens::CONCENTRICITY_MAX_ERROR_DIP + 1e-4,
                "top concentricity violated at apps={app_count}: err={}",
                m.concentricity_error_top_dip()
            );
            if m.is_shrunk {
                assert!(
                    m.concentricity_error_side_dip()
                        <= crate::tokens::CONCENTRICITY_MAX_ERROR_DIP + 1e-4,
                    "side concentricity violated at apps={app_count}: err={}",
                    m.concentricity_error_side_dip()
                );
            }
            // Continuous squircle radius never collapses into semicircular stadium pill (height / 2).
            assert!(m.pill_radius_dip < m.pill_height_dip * 0.5);

            // Bounds fit within monitor with >= 20.0 DIP transparent outer shadow margin on both sides.
            let bounds =
                compute_dock_pill_bounds_with_trash(monitor_w, DOCK_WINDOW_HEIGHT_DIP, app_count);
            assert!(
                bounds.x >= DOCK_SHADOW_MARGIN_DIP - 1e-3,
                "monitor={monitor_w}, apps={app_count}: left shadow margin clipped (x={})",
                bounds.x
            );
            assert!(
                monitor_w - (bounds.x + bounds.width) >= DOCK_SHADOW_MARGIN_DIP - 1e-3,
                "monitor={monitor_w}, apps={app_count}: right shadow margin clipped (right={})",
                bounds.x + bounds.width
            );
            assert!((bounds.radius - m.pill_radius_dip).abs() < 1e-4);
        }

        // Shrunk at 40 items on 1280 & 1440 DIP displays, and restores cleanly to 44.0 at 10 items.
        if monitor_w <= 1440.0 {
            let shrunk = DockScaleMetrics::for_monitor(DOCK_ICON_BASE_SIZE_DIP, 41, true, monitor_w);
            assert!(shrunk.is_shrunk);
            assert!(shrunk.effective_icon_dip < DOCK_ICON_BASE_SIZE_DIP);
        }
        let restored =
            DockScaleMetrics::for_monitor(DOCK_ICON_BASE_SIZE_DIP, 11, true, monitor_w);
        assert!(!restored.is_shrunk);
        assert_eq!(restored.effective_icon_dip, DOCK_ICON_BASE_SIZE_DIP);
    }

    // Verify flat 4x4 running-dot bottom baseline in Rune layout under heavy auto-shrink (32 items @ 1280 DIP).
    let items: Vec<DockItemState> = (0..32)
        .map(|i| {
            let mut it = DockItemState::new(format!("app-{i}"), format!("App {i}"));
            it.is_pinned = i < 12;
            it.is_running = true;
            it
        })
        .collect();
    let state = DockState::new(
        items,
        crate::state::DockCallbacks::default(),
        (1280.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    assert!(state.effective_icon_dip() < DOCK_ICON_BASE_SIZE_DIP);
    assert!(state.effective_icon_dip() >= DOCK_MIN_ICON_SIZE_DIP);

    let mut rt = rune::Runtime::new(
        state,
        dock_view,
        (1280.0, DOCK_WINDOW_HEIGHT_DIP),
        rune::Env::new(true, 1.5),
    );
    rt.frame(0.0);
    let dot0_y = rt.presented("dock-dot-app-0").expect("dot 0").0[1];
    for i in 1..32 {
        let dot_y = rt
            .presented(&format!("dock-dot-app-{i}"))
            .unwrap_or_else(|| panic!("dot {i}"))
            .0[1];
        assert!(
            (dot_y - dot0_y).abs() < 1e-3,
            "running dot {i} drifted from baseline under auto-shrink: {dot_y} vs {dot0_y}"
        );
    }
}

#[test]
fn dock_p1_sizing_32_to_72_preserves_concentricity_pill_height_window_height_and_dual_dividers()
{
    for base in [32.0_f32, 36.0, 44.0, 56.0, 68.0, 72.0] {
        for max_scale in [1.0_f32, 1.25, 1.48, 2.0] {
            let cfg = DockLayoutConfig {
                base_icon_dip: base,
                max_scale,
                pinned_count: 4,
                trailing_utility_count: 2,
            };
            assert!(cfg.has_pinned_divider(7));
            assert!(cfg.has_trailing_divider(7));
            assert_eq!(cfg.divider_count(7), 2);
            assert_eq!(cfg.total_slots(7), 9);

            let m = DockScaleMetrics::for_layout(7, &cfg, 1920.0);
            assert!(!m.is_shrunk);
            assert!((m.effective_icon_dip - base).abs() < 1e-4);
            assert!(
                (m.pill_height_dip - (m.effective_icon_dip + 20.0)).abs() < 1e-4,
                "pill_height must equal eff + 20.0 at base={base}, got {}",
                m.pill_height_dip
            );
            assert!(m.concentricity_error_top_dip() <= 1.0 + 1e-4);
            if (base - DOCK_ICON_BASE_SIZE_DIP).abs() > 1e-4 {
                assert!(m.concentricity_error_side_dip() <= 1.0 + 1e-4);
            }
            assert!(m.pill_radius_dip < m.pill_height_dip * 0.5);
            assert!((m.divider_side_margin_dip - DOCK_DIVIDER_SIDE_MARGIN_DIP).abs() < 1e-4);

            let win_h = m.window_height_dip(max_scale);
            let expected_h = (m.effective_icon_dip * max_scale + DOCK_WINDOW_HEADROOM_EXTRA_DIP)
                .max(DOCK_MIN_WINDOW_HEIGHT_DIP)
                .ceil();
            assert!((win_h - expected_h).abs() < 1e-4);

            let bounds = compute_dock_pill_bounds_for_layout(1920.0, win_h, 7, &cfg);
            assert!(bounds.x >= DOCK_SHADOW_MARGIN_DIP - 1e-3);
            assert!(1920.0 - (bounds.x + bounds.width) >= DOCK_SHADOW_MARGIN_DIP - 1e-3);
            assert!((bounds.height - (base + 20.0)).abs() < 1e-4);

            // Verify symmetric dual-divider channels and end-cap symmetry.
            let first_left =
                m.slot_center_x_for_layout(0, 7, 4) - m.effective_icon_dip * 0.5;
            let last_pinned_right =
                m.slot_center_x_for_layout(3, 7, 4) + m.effective_icon_dip * 0.5;
            let first_recent_left =
                m.slot_center_x_for_layout(4, 7, 4) - m.effective_icon_dip * 0.5;
            let last_app_right =
                m.slot_center_x_for_layout(6, 7, 4) + m.effective_icon_dip * 0.5;
            let dl_left = m.slot_center_x_for_layout(7, 7, 4) - m.effective_icon_dip * 0.5;
            let trash_right =
                m.slot_center_x_for_layout(8, 7, 4) + m.effective_icon_dip * 0.5;
            let div_channel = m.divider_side_margin_dip * 2.0 + m.divider_width_dip;
            assert!((first_left - m.pad_x_dip).abs() < 1e-3);
            assert!(((bounds.width - trash_right) - m.pad_x_dip).abs() < 1e-3);
            assert!((first_recent_left - last_pinned_right - div_channel).abs() < 1e-3);
            assert!((dl_left - last_app_right - div_channel).abs() < 1e-3);
        }
    }
}

#[test]
fn dock_p1_magnify_1_0_disables_fisheye_cleanly() {
    let centers: Vec<f32> = (0..6).map(dock_icon_center_x).collect();
    let res = compute_dock_fisheye_with_envelope_and_scale(
        &centers,
        Some(centers[2]),
        1.0,
        44.0,
        1.0,
    );
    for &(scale, ox, oy) in &res {
        assert!((scale - 1.0).abs() < 1e-5);
        assert!(ox.abs() < 1e-5);
        assert!(oy.abs() < 1e-5);
    }

    let boosted = compute_dock_fisheye_with_envelope_and_scale(
        &centers,
        Some(centers[2]),
        1.0,
        56.0,
        2.0,
    );
    // Under continuous integral fisheye, the centered slot averages 0.5*(1+cos(pi*v)) across
    // its full resting span `L_i`, yielding `1.95..=2.0` with exact zero horizontal slip.
    assert!(boosted[2].0 > 1.95 && boosted[2].0 <= 2.0);
    assert!(boosted[2].1.abs() < 1e-5);
}

#[test]
fn dock_icons_load_as_linear_light_mipmaps_not_streaming_rgba() {
    let mut raw = vec![0u8; 128 * 128 * 4];
    for y in 0..128u32 {
        for x in 0..128u32 {
            let v = if (x + y) % 2 == 0 { 240u8 } else { 20u8 };
            let idx = ((y * 128 + x) * 4) as usize;
            raw[idx] = v;
            raw[idx + 1] = v;
            raw[idx + 2] = v;
            raw[idx + 3] = 255;
        }
    }
    let item = DockItemState::with_straight_rgba("test.mip", "MipTest", 128, 128, raw);
    assert!(item.has_icon);
    assert_eq!(item.icon.size(), (128, 128));
    // `Pixels::with_rgba` returns `None` exclusively for mip-backed handles (`FrameData::Mips`),
    // while `to_rgba()` decodes back to `(128, 128)` cleanly.
    assert!(
        item.icon.with_rgba(|w, h, _| (w, h)).is_none(),
        "Dock icons must populate mipmapped FrameData::Mips instead of un-mipmapped streaming RGBA"
    );
    let (rw, rh, bytes) = item.icon.to_rgba().expect("mip-backed Pixels::to_rgba");
    assert_eq!((rw, rh), (128, 128));
    assert_eq!(bytes.len(), 128 * 128 * 4);
}

#[test]
fn dock_liquid_glass_spec_matches_symmetric_clear_coat_and_dcomp_frost() {
    for dark in [false, true] {
        let spec = dock_liquid_glass_spec(dark);
        assert_eq!(spec.frost_radius, 0.0, "Win11 HostBackdrop supplies blur");
        assert_eq!(
            spec.corner_smoothing, 0.6,
            "Dock capsule uses continuous squircle smoothing (0.6)"
        );
        assert!(spec.directional_specular_rim);
        assert!(spec.inside_stroke.is_some());
        assert!((spec.refraction - 0.70).abs() < 1e-5);
        assert!((spec.depth - 30.0).abs() < 1e-5);
        let top = spec.inner_shadows[0].expect("top specular band");
        let bot = spec.inner_shadows[1].expect("bottom specular band");
        assert!((top.offset_y - (-2.5)).abs() < 1e-5);
        assert!((bot.offset_y - 2.5).abs() < 1e-5);
        assert!((top.blur_radius - 1.5).abs() < 1e-5 && (bot.blur_radius - 1.5).abs() < 1e-5);
        assert!((top.spread - (-2.5)).abs() < 1e-5 && (bot.spread - (-2.5)).abs() < 1e-5);
        assert_eq!(top.blend, FigmaBlendMode::LinearDodge);
        assert_eq!(bot.blend, FigmaBlendMode::LinearDodge);
        let expected_c = 0x80 as f32 / 255.0;
        assert!((top.color[0] - expected_c).abs() < 1e-4);
        assert!((bot.color[0] - expected_c).abs() < 1e-4);
    }
}

#[test]
fn dock_tooltip_suppressed_for_windowed_apps_and_open_dock_popovers() {
    let mut apps = DockItemState::new_apps_launcher(crate::i18n::UiLocale::EnUs);
    apps.window_count = 4; // Virtual `rune:apps` keeps its tooltip regardless of window_count.
    let mut pinned_idle = DockItemState::new("notes", "Notes");
    pinned_idle.is_pinned = true;
    pinned_idle.is_running = false;
    pinned_idle.window_count = 0;
    let mut single = DockItemState::new("terminal", "Terminal");
    single.is_running = true;
    single.window_count = 1;
    let mut multi = DockItemState::new("explorer", "File Explorer");
    multi.is_running = true;
    multi.window_count = 2;

    let mut state = DockState::new(
        vec![apps, pinned_idle, single, multi],
        crate::state::DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.snap_fisheye_envelope(1.0);
    let bounds = state.current_resting_bounds();

    // Slot 0 (`rune:apps`): tooltip stays visible.
    let cx_apps = bounds.x + dock_slot_center_x(0, 4);
    state.set_hover_window_x(Some(cx_apps));
    assert_eq!(state.hovered_index, Some(0));
    assert!(state.is_tooltip_visible());

    // Slot 1 (0 open windows): tooltip visible; opening any Dock popover hides it cleanly.
    let cx_idle = bounds.x + dock_slot_center_x(1, 4);
    state.set_hover_window_x(Some(cx_idle));
    assert_eq!(state.hovered_index, Some(1));
    assert!(state.is_tooltip_visible());
    assert_eq!(state.tooltip_label(), "Notes");

    assert!(state.set_tooltip_suppressed_by_popover(true));
    assert!(state.is_tooltip_suppressed_by_popover());
    assert!(!state.is_tooltip_visible());
    assert!(!state.set_tooltip_suppressed_by_popover(true));

    assert!(state.set_tooltip_suppressed_by_popover(false));
    assert!(!state.is_tooltip_suppressed_by_popover());
    assert!(state.is_tooltip_visible());

    // Slot 2 (single window `window_count == 1`): fisheye hovered, tooltip suppressed for WindowFan.
    let cx_single = bounds.x + dock_slot_center_x(2, 4);
    state.set_hover_window_x(Some(cx_single));
    assert_eq!(state.hovered_index, Some(2));
    assert!(!state.is_tooltip_visible());
    assert_eq!(state.tooltip_label(), "");

    // Slot 3 (multi-window `window_count >= 2`): fisheye hovered, tooltip strictly hidden.
    let cx_multi = bounds.x + dock_slot_center_x(3, 4);
    state.set_hover_window_x(Some(cx_multi));
    assert_eq!(state.hovered_index, Some(3));
    assert!(!state.is_tooltip_visible());
    assert_eq!(state.tooltip_label(), "");

    // Live window-count transition (idle `0` -> single `1` -> idle `0`) updates tooltip in place.
    state.set_hover_window_x(Some(cx_idle));
    assert!(state.is_tooltip_visible());
    let mut updated = state.items.clone();
    updated[1].window_count = 1;
    state.set_items(updated);
    assert!(
        !state.is_tooltip_visible(),
        "opening >= 1 window on hovered slot must hide inline tooltip for WindowFan"
    );

    let mut reverted = state.items.clone();
    reverted[1].window_count = 0;
    state.set_items(reverted);
    assert!(
        state.is_tooltip_visible(),
        "closing down to 0 windows restores inline tooltip"
    );
}

#[test]
fn dock_remote_hover_smoothing_interpolates_coarse_jumps_and_settles_to_idle() {
    let items: Vec<DockItemState> = (0..6)
        .map(|i| DockItemState::new(format!("app-{i}"), format!("App {i}")))
        .collect();
    let mut state = DockState::new(
        items,
        crate::state::DockCallbacks::default(),
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_remote_hover_smoothing(true);
    assert!(state.remote_hover_smoothing());

    let rest = state.current_resting_bounds();
    let rest_y = rest.y + rest.height * 0.5;
    let cx0 = rest.x + dock_slot_center_x(1, 6);
    let cx1 = rest.x + dock_slot_center_x(4, 6);

    // Initial hover entry snaps immediately under the cursor (zero entry whip).
    state.sample_cursor_for_frame(Some((cx0, rest_y)), 0.0, 1.0);
    let u0 = state.active_u_c.expect("initial u_c");
    assert_eq!(state.hovered_index, Some(1));

    // Settle the enter envelope at cx0.
    for k in 1..=25 {
        state.sample_cursor_for_frame(Some((cx0, rest_y)), 1.0 / 60.0, 1.0 + k as f64 / 60.0);
    }
    assert!(!state.is_animating(), "settled hover must reach 0-FPS idle");

    // Coarse remote jump across multiple icons glides smoothly instead of teleporting in 1 frame.
    let first = state.sample_cursor_for_frame(Some((cx1, rest_y)), 1.0 / 60.0, 2.0);
    let u_mid = state.active_u_c.expect("mid u_c");
    let expected_u1 = u0 + (cx1 - cx0);
    assert!(first.still_animating, "coarse jump must stay animating while gliding");
    assert!(state.is_animating());
    assert!(
        u_mid > u0 + 1.0 && u_mid < expected_u1 - 20.0,
        "remote hover must interpolate smoothly instead of snapping: u0={u0}, u_mid={u_mid}, u1={expected_u1}"
    );
    assert_ne!(
        state.hovered_index,
        Some(4),
        "tooltip/active icon must track smoothed wave peak instead of jumping ahead"
    );

    // Settle smoothly to destination and return to 0-FPS idle.
    for k in 1..=35 {
        state.sample_cursor_for_frame(Some((cx1, rest_y)), 1.0 / 60.0, 2.0 + k as f64 / 60.0);
    }
    let u_end = state.active_u_c.expect("settled u_c");
    assert!(
        (u_end - expected_u1).abs() <= 0.30,
        "smoothed u_c must converge to target: u_end={u_end}, expected={expected_u1}"
    );
    assert_eq!(state.hovered_index, Some(4));
    assert!(!state.is_animating(), "converged remote hover must settle cleanly");
}

#[test]
fn dock_coarse_input_detector_activates_on_repeated_remote_cadence_and_ignores_60hz_local() {
    let make_state = || {
        let items: Vec<DockItemState> = (0..6)
            .map(|i| DockItemState::new(format!("app-{i}"), format!("App {i}")))
            .collect();
        let mut s = DockState::new(
            items,
            crate::state::DockCallbacks::default(),
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        s.set_external_cursor_sampling(true);
        s
    };

    // 1. Local 60 Hz sweep must NEVER engage coarse smoothing (exact 0-lag tracking preserved).
    let mut local = make_state();
    let rest = local.current_resting_bounds();
    let rest_y = rest.y + rest.height * 0.5;
    let start_x = rest.x + dock_slot_center_x(1, 6);
    local.sample_cursor_for_frame(Some((start_x, rest_y)), 0.0, 1.0);
    let u_start = local.active_u_c.expect("u_start");
    for k in 1..=6 {
        let wx = start_x + (k as f32) * 15.0;
        local.sample_cursor_for_frame(Some((wx, rest_y)), 1.0 / 60.0, 1.0 + k as f64 / 60.0);
        assert!(
            !local.effective_hover_x_smoothing(),
            "60 Hz local input must not enable coarse smoothing at step {k}"
        );
        let u_now = local.active_u_c.expect("u_now");
        assert!(
            (u_now - (u_start + (k as f32) * 15.0)).abs() < 1e-2,
            "60 Hz local input must keep 0-lag tracking at step {k}: {u_now}"
        );
    }

    // 2. Repeated 40 ms / >= 12 DIP remote jumps automatically enable temporary smoothing.
    let mut remote = make_state();
    remote.sample_cursor_for_frame(Some((start_x, rest_y)), 0.0, 1.0);
    remote.sample_cursor_for_frame(Some((start_x + 15.0, rest_y)), 0.0, 1.040);
    assert!(!remote.effective_hover_x_smoothing());
    // Matches `dock_poll_with_cursor` waking on a coarse packet (`dt = 0.0`), then gliding on VSync.
    remote.sample_cursor_for_frame(Some((start_x + 45.0, rest_y)), 0.0, 1.080);
    assert!(
        remote.effective_hover_x_smoothing(),
        "two consecutive coarse 40ms/>=12DIP jumps must engage smoothing"
    );
    let u_on_wake = remote.active_u_c.expect("u_on_wake");
    assert!(
        (u_on_wake - (u_start + 15.0)).abs() < 1e-2,
        "coarse jump must not teleport on wake frame: u_start={u_start}, u_on_wake={u_on_wake}"
    );
    remote.sample_cursor_for_frame(Some((start_x + 45.0, rest_y)), 1.0 / 60.0, 1.080 + 1.0 / 60.0);
    let u_after = remote.active_u_c.expect("u_after");
    assert!(
        u_after > u_start + 15.0 && u_after < u_start + 45.0 - 5.0,
        "coarse jump must glide instead of snapping: u_start={u_start}, u_after={u_after}"
    );
    for k in 2..=40 {
        remote.sample_cursor_for_frame(
            Some((start_x + 45.0, rest_y)),
            1.0 / 60.0,
            1.080 + k as f64 / 60.0,
        );
    }
    assert!(!remote.is_animating());
    remote.on_pointer_leave();
    assert!(!remote.effective_hover_x_smoothing());
}

#[test]
fn dock_translucent_dividers_skip_vibrant_blend_without_altering_liquid_glass() {
    let modes = [
        (GlassEffectStyle::LiquidGlass, false),
        (GlassEffectStyle::Translucent, false),
        (GlassEffectStyle::Solid, false),
        (GlassEffectStyle::LiquidGlass, true),
    ];
    for (style, reduce_transparency) in modes {
        let items: Vec<DockItemState> = (0..4)
            .map(|i| {
                let mut item = DockItemState::new(format!("app-{i}"), format!("App {i}"));
                item.is_pinned = i < 2;
                item.is_running = true;
                item
            })
            .collect();
        let mut state = DockState::new(
            items,
            crate::state::DockCallbacks::default(),
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_glass_effect_style(style);
        state.set_reduce_transparency(reduce_transparency);

        let mut rt = rune::Runtime::new(
            state,
            dock_view,
            (800.0, DOCK_WINDOW_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(crate::state::dock_poll);
        rt.frame(0.0);
        assert!(
            rt.presented("dock-divider-pinned").is_some(),
            "pinned divider must render for style={style:?} rt={reduce_transparency}"
        );
        assert!(
            rt.presented("dock-divider").is_some(),
            "trailing divider must render for style={style:?} rt={reduce_transparency}"
        );
    }
}
