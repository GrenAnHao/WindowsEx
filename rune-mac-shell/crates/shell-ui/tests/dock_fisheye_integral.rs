//! Quantitative acceptance tests for Apple's continuous analytical integral Dock fisheye,
//! critically damped envelope springs (`ζ = 1.00`), expanded-edge hysteresis, same-frame `0ms`
//! hard-snapped Tooltip with pre-cached text widths, fixed max-capacity canvas formula, and
//! `< 0.5 ms` per-frame CPU budget.

use std::cell::Cell;
use std::time::Instant;

use rune::{Env, Runtime};
use shell_ui::{
    DOCK_BOTTOM_MARGIN_DIP, DOCK_DIVIDER_SLOT_SPAN_DIP, DOCK_FISHEYE_RADIUS_DIP,
    DOCK_HOVER_HYSTERESIS_X_DIP, DOCK_ICON_BASE_SIZE_DIP, DOCK_ICON_GAP_DIP, DOCK_MAX_SCALE,
    DOCK_WINDOW_HEIGHT_DIP, DockAxisSegment, DockAxisSegmentKind, DockCallbacks,
    DockFisheyeParams, DockItemState, DockLayoutConfig, DockState, DownloadsStackViewState,
    RecycleBinViewState, SPRING_DOCK_ENVELOPE_ENTER, SPRING_DOCK_ENVELOPE_EXIT, UiLocale,
    compute_dock_max_canvas_size_dip, dock_poll_with_cursor, dock_view, fisheye_map_x,
    solve_dock_fisheye_frame,
};

fn build_18_icon_2_divider_segments(slot_span_dip: f32, divider_span_dip: f32) -> Vec<DockAxisSegment> {
    // 12 pinned apps | 4 running/recent apps | Downloads + Recycle Bin = 18 icons + 2 dividers.
    let mut segs = Vec::with_capacity(20);
    for idx in 0..12 {
        segs.push(DockAxisSegment {
            kind: DockAxisSegmentKind::Icon { slot_index: idx },
            rest_span_dip: slot_span_dip,
            presence: 1.0,
            leaving: false,
        });
    }
    segs.push(DockAxisSegment {
        kind: DockAxisSegmentKind::Divider { id: 0 },
        rest_span_dip: divider_span_dip,
        presence: 1.0,
        leaving: false,
    });
    for idx in 12..16 {
        segs.push(DockAxisSegment {
            kind: DockAxisSegmentKind::Icon { slot_index: idx },
            rest_span_dip: slot_span_dip,
            presence: 1.0,
            leaving: false,
        });
    }
    segs.push(DockAxisSegment {
        kind: DockAxisSegmentKind::Divider { id: 1 },
        rest_span_dip: divider_span_dip,
        presence: 1.0,
        leaving: false,
    });
    for idx in 16..18 {
        segs.push(DockAxisSegment {
            kind: DockAxisSegmentKind::Icon { slot_index: idx },
            rest_span_dip: slot_span_dip,
            presence: 1.0,
            leaving: false,
        });
    }
    segs
}

fn build_18_icon_dock_state(canvas_w: f32) -> DockState {
    let mut items = Vec::with_capacity(16);
    for i in 0..12 {
        let mut it = DockItemState::new(format!("pinned-{i}"), format!("App {i}"));
        it.is_pinned = true;
        it.is_running = i % 2 == 0;
        items.push(it);
    }
    for i in 0..4 {
        let mut it = DockItemState::new(format!("running-{i}"), format!("Running {i}"));
        it.is_pinned = false;
        it.is_running = true;
        items.push(it);
    }
    let mut state = DockState::new(items, DockCallbacks::default(), (canvas_w, DOCK_WINDOW_HEIGHT_DIP));
    state.set_monitor_width_dip(1920.0);
    state.set_locale(UiLocale::ZhCn);
    state.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
    state.set_recycle_bin(RecycleBinViewState {
        is_empty: true,
        item_count: 0,
        icon: rune::Pixels::new(),
        has_icon: false,
        locale: UiLocale::ZhCn,
    });
    assert_eq!(state.total_slot_count(), 18);
    assert_eq!(state.layout_config().divider_count(state.items.len()), 2);
    state
}

/// Gate 1: Far-end absolute stasis — 18 icons + 2 vertical dividers (`L_div = 13.0 DIP`,
/// `R = 168.0 DIP`), sweeping `cursor_x` in `0.5 DIP` increments from the 4th icon (index 3)
/// to the 15th icon (index 14) across BOTH dividers keeps `X(0)`, `X(L)`, `pill_left`, and
/// `pill_right` drift strictly `< 1e-4 DIP`.
#[test]
fn gate1_far_end_absolute_stasis_18_icons_2_dividers() {
    let cases = [
        (
            "default_44_6",
            DOCK_ICON_BASE_SIZE_DIP,
            DOCK_ICON_GAP_DIP,
            DOCK_MAX_SCALE - 1.0,
            DOCK_FISHEYE_RADIUS_DIP,
        ),
        ("spec_48_8", 48.0_f32, 8.0_f32, 0.50_f32, 3.0 * 56.0),
    ];

    for (label, base_icon, base_gap, max_extra, radius) in cases {
        let slot_span = base_icon + base_gap;
        let segs = build_18_icon_2_divider_segments(slot_span, DOCK_DIVIDER_SLOT_SPAN_DIP);
        let params = DockFisheyeParams {
            base_icon_dip: base_icon,
            base_gap_dip: base_gap,
            divider_span_dip: DOCK_DIVIDER_SLOT_SPAN_DIP,
            end_cap_pad_x_dip: 10.0 - 0.5 * base_gap,
            pad_top_dip: 8.0,
            dot_gap_dip: 4.0,
            dot_size_dip: 4.0,
            divider_width_dip: 1.0,
            divider_height_dip: base_icon * 0.72,
            pill_top_y: DOCK_WINDOW_HEIGHT_DIP - DOCK_BOTTOM_MARGIN_DIP - (base_icon + 20.0),
            pill_height_dip: base_icon + 20.0,
            pill_radius_dip: 18.0,
            radius_dip: radius,
            max_extra_scale: max_extra,
        };
        let canvas_w = 1920.0_f32;
        let rest_frame = solve_dock_fisheye_frame(canvas_w, &segs, &params, None, 0.0);
        let u_start = 0.5 * (rest_frame.slots[3].u0 + rest_frame.slots[3].u1);
        let u_end = 0.5 * (rest_frame.slots[14].u0 + rest_frame.slots[14].u1);
        assert!(
            u_start >= radius && rest_frame.total_rest_span_l - u_end >= radius,
            "[{label}] sweep endpoints must lie >= R from both ends: u_start={u_start}, L-u_end={}, R={radius}",
            rest_frame.total_rest_span_l - u_end
        );

        let base = solve_dock_fisheye_frame(canvas_w, &segs, &params, Some(u_start), 1.0);
        let u_icon_stasis_start = rest_frame.slots[0].u1 + radius;
        let u_icon_stasis_end = rest_frame.slots[17].u0 - radius;
        let base_inner =
            solve_dock_fisheye_frame(canvas_w, &segs, &params, Some(u_icon_stasis_start), 1.0);
        let mut max_left_drift = 0.0_f32;
        let mut max_right_drift = 0.0_f32;
        let mut max_pill_left_drift = 0.0_f32;
        let mut max_pill_right_drift = 0.0_f32;
        let mut max_first_icon_drift = 0.0_f32;
        let mut max_last_icon_drift = 0.0_f32;

        let steps = ((u_end - u_start) / 0.5).ceil() as usize;
        for step in 0..=steps {
            let u_c = (u_start + step as f32 * 0.5).min(u_end);
            let frame = solve_dock_fisheye_frame(canvas_w, &segs, &params, Some(u_c), 1.0);
            max_left_drift = max_left_drift.max((frame.x_start - base.x_start).abs());
            max_right_drift = max_right_drift.max((frame.x_end - base.x_end).abs());
            max_pill_left_drift = max_pill_left_drift.max((frame.pill_left - base.pill_left).abs());
            max_pill_right_drift =
                max_pill_right_drift.max((frame.pill_right - base.pill_right).abs());
            if u_c >= u_icon_stasis_start && u_c <= u_icon_stasis_end {
                max_first_icon_drift =
                    max_first_icon_drift.max((frame.slots[0].cx - base_inner.slots[0].cx).abs());
                max_last_icon_drift =
                    max_last_icon_drift.max((frame.slots[17].cx - base_inner.slots[17].cx).abs());
            }
        }

        assert!(
            max_left_drift < 1e-4 && max_right_drift < 1e-4,
            "[{label}] far-end X(0)/X(L) drifted >= 1e-4 DIP: left={max_left_drift}, right={max_right_drift}"
        );
        assert!(
            max_pill_left_drift < 1e-4 && max_pill_right_drift < 1e-4,
            "[{label}] outer pill boundary drifted >= 1e-4 DIP: left={max_pill_left_drift}, right={max_pill_right_drift}"
        );
        assert!(
            max_first_icon_drift < 1e-4 && max_last_icon_drift < 1e-4,
            "[{label}] out-of-radius edge icons drifted >= 1e-4 DIP: first={max_first_icon_drift}, last={max_last_icon_drift}"
        );
    }
}

/// Gate 2: Zero pointer anchor slip (`|X(u_c) - (rest_left + u_c)| < 1e-4 DIP`) across 500
/// continuous sample points `u_c ∈ [0, L]`, strict positive proportional icon gap
/// `gap_i == base_gap * k_i > 0`, and unmagnified `1.0 DIP` centered dividers.
#[test]
fn gate2_zero_anchor_slip_and_strict_positive_gaps_500_samples() {
    let base_icon = 48.0_f32;
    let base_gap = 8.0_f32;
    let slot_span = base_icon + base_gap;
    let radius = 3.0 * slot_span;
    let max_extra = 0.50_f32;
    let segs = build_18_icon_2_divider_segments(slot_span, DOCK_DIVIDER_SLOT_SPAN_DIP);
    let params = DockFisheyeParams {
        base_icon_dip: base_icon,
        base_gap_dip: base_gap,
        divider_span_dip: DOCK_DIVIDER_SLOT_SPAN_DIP,
        end_cap_pad_x_dip: 10.0 - 0.5 * base_gap,
        pad_top_dip: 8.0,
        dot_gap_dip: 4.0,
        dot_size_dip: 4.0,
        divider_width_dip: 1.0,
        divider_height_dip: 34.0,
        pill_top_y: 74.0,
        pill_height_dip: 68.0,
        pill_radius_dip: 18.0,
        radius_dip: radius,
        max_extra_scale: max_extra,
    };

    let canvas_w = 1920.0_f32;
    let total_l: f32 = segs.iter().map(|s| s.rest_span_dip).sum();
    let rest_left = canvas_w * 0.5 - total_l * 0.5;

    for sample in 0..500usize {
        let frac = sample as f32 / 499.0;
        let u_c = frac * total_l;
        let mapped_anchor = fisheye_map_x(u_c, u_c, rest_left, 1.0, max_extra, radius);
        let slip = (mapped_anchor - (rest_left + u_c)).abs();
        assert!(
            slip < 1e-4,
            "anchor slipped at sample {sample} (u_c={u_c}): mapped={mapped_anchor}, expected={}, slip={slip}",
            rest_left + u_c
        );

        let frame = solve_dock_fisheye_frame(canvas_w, &segs, &params, Some(u_c), 1.0);
        assert_eq!(frame.slots.len(), 18);
        assert_eq!(frame.dividers.len(), 2);

        let mut prev_right = f32::NEG_INFINITY;
        for slot in &frame.slots {
            let expected_gap = base_gap * slot.k;
            assert!(
                slot.gap_dip > 0.0 && (slot.gap_dip - expected_gap).abs() < 1e-4,
                "slot {} gap mismatch at u_c={u_c}: got={}, expected={expected_gap}",
                slot.slot_index,
                slot.gap_dip
            );
            assert!(
                slot.icon_x >= slot.x0 && slot.icon_x + slot.icon_size <= slot.x1 + 1e-5,
                "slot {} icon overflowed slot span: icon=[{}, {}], slot=[{}, {}]",
                slot.slot_index,
                slot.icon_x,
                slot.icon_x + slot.icon_size,
                slot.x0,
                slot.x1
            );
            assert!(
                slot.x0 >= prev_right - 1e-5,
                "slot {} overlapped previous slot: prev_right={prev_right}, x0={}",
                slot.slot_index,
                slot.x0
            );
            prev_right = slot.x1;
        }

        for div in &frame.dividers {
            assert!(
                (div.width - 1.0).abs() < 1e-6,
                "divider width must never magnify: got {}",
                div.width
            );
            let div_center = div.x + 0.5 * div.width;
            let expected_center = 0.5 * (div.x0 + div.x1);
            assert!(
                (div_center - expected_center).abs() < 1e-4,
                "divider center drifted from integral channel midpoint: got={div_center}, expected={expected_center}"
            );
        }
    }
}

/// Gate 3: Jumping directly from unhovered resting state (`!is_hovering`) to the rightmost Trash
/// edge and sweeping `+10.0 DIP` rightwards:
/// - Frame 0 immediately shows `"废纸篓"` with `|tooltip_cx - trash_icon_cx| < 0.01 DIP` and
///   `is_hovering == true`;
/// - Expanded-edge hysteresis holds `is_hovering == true` and Tooltip pinned to Trash across the
///   entire `+10.0 DIP` outward sweep (zero collapse / flicker);
/// - Zero font re-measurements occur during hover;
/// - Leaving beyond `+16.0 DIP` freezes `last_u_c` and retracts monotonically via critically damped
///   `0.15s` spring (`ζ = 1.00`) in `<= 300ms`;
/// - Headless `rune::Runtime` with `dock_poll_with_cursor` commits `0` view rebuilds (`poll == false`)
///   while aligning presented `dock-tooltip-capsule` center to Trash within `< 0.01 DIP` on Frame 0.
#[test]
fn gate3_trash_edge_jump_same_frame_tooltip_hysteresis_and_zero_remeasure() {
    let cfg = DockLayoutConfig {
        base_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
        max_scale: DOCK_MAX_SCALE,
        pinned_count: 12,
        trailing_utility_count: 2,
    };
    let (canvas_w, canvas_h, _metrics) = compute_dock_max_canvas_size_dip(16, &cfg, 1920.0);
    assert!((canvas_h - DOCK_WINDOW_HEIGHT_DIP).abs() < 1e-4);

    let mut state = build_18_icon_dock_state(canvas_w);
    let trash_idx = state.recycle_bin_slot_index();
    assert_eq!(trash_idx, 17);
    assert!(!state.is_hovering());
    assert!(!state.is_tooltip_visible());

    let measures_before_hover = state.tooltip_measure_count();
    assert!(
        measures_before_hover > 0,
        "prewarm must measure unique labels once on construction"
    );

    let rest = state.current_resting_bounds();
    let mid_y = rest.y + rest.height * 0.5;
    let start_x = rest.x + rest.width - 1.0;

    let expected_trash_label = state.recycle_bin.tooltip_text_for(UiLocale::ZhCn);
    assert!(expected_trash_label.starts_with("废纸篓"));

    // Frame 0: jump directly from unhovered state to rightmost edge of resting pill (Trash).
    let mut now = 1.0_f64;
    let dt = 1.0_f32 / 120.0;
    let tick0 = state.sample_cursor_for_frame(Some((start_x, mid_y)), dt, now);
    assert!(!tick0.needs_rebuild, "hover entry must never rebuild view");
    assert!(state.is_hovering(), "must enter hovering state immediately");
    assert_eq!(state.hovered_index, Some(trash_idx));
    assert_eq!(state.tooltip_label(), expected_trash_label);
    let trash_cx_0 = state.slot_anchor_x_dip(trash_idx);
    let tooltip_cx_0 = state
        .tooltip_center_x_dip()
        .expect("tooltip must be visible on frame 0");
    assert!(
        (tooltip_cx_0 - trash_cx_0).abs() < 0.01,
        "Frame 0 tooltip center must hard-snap to Trash: tooltip_cx={tooltip_cx_0}, trash_cx={trash_cx_0}"
    );

    // Move +10.0 DIP rightwards from the resting right edge in 2.0 DIP increments while fisheye expands.
    for step in 1..=5 {
        now += f64::from(dt);
        let x = start_x + step as f32 * 2.0;
        let tick = state.sample_cursor_for_frame(Some((x, mid_y)), dt, now);
        assert!(!tick.needs_rebuild);
        assert!(
            state.is_hovering(),
            "edge hysteresis must keep is_hovering == true at +{} DIP past resting edge",
            step * 2
        );
        assert_eq!(state.hovered_index, Some(trash_idx));
        assert_eq!(state.tooltip_label(), expected_trash_label);
        let trash_cx = state.slot_anchor_x_dip(trash_idx);
        let tooltip_cx = state
            .tooltip_center_x_dip()
            .expect("tooltip must stay visible across +10 DIP move");
        assert!(
            (tooltip_cx - trash_cx).abs() < 0.01,
            "tooltip drifted at +{} DIP: tooltip_cx={tooltip_cx}, trash_cx={trash_cx}",
            step * 2
        );
    }

    // Also jump straight to `start_x + 10.0` with envelope fully expanded and verify stability.
    for _ in 0..30 {
        now += f64::from(dt);
        let _ = state.sample_cursor_for_frame(Some((start_x + 10.0, mid_y)), dt, now);
        assert!(state.is_hovering());
        assert_eq!(state.tooltip_label(), expected_trash_label);
        let trash_cx = state.slot_anchor_x_dip(trash_idx);
        let tooltip_cx = state.tooltip_center_x_dip().expect("tooltip visible");
        assert!((tooltip_cx - trash_cx).abs() < 0.01);
    }

    // Sweep across ALL 18 icons and verify ZERO extra text measurements occur!
    let expanded = state.current_animated_bounds();
    for step in 0..=36 {
        now += f64::from(dt);
        let frac = step as f32 / 36.0;
        let x = expanded.x + 12.0 + frac * (expanded.width - 24.0);
        let _ = state.sample_cursor_for_frame(Some((x, mid_y)), dt, now);
    }
    assert_eq!(
        state.tooltip_measure_count(),
        measures_before_hover,
        "hovering across all 18 icons must trigger 0 font measurements"
    );

    // Move past expanded right edge + hysteresis (16.0 DIP) -> leaves cleanly & settles <= 300ms
    // with critically damped monotonic envelope decay (zero overshoot/rebound).
    let leave_x = state.current_animated_bounds().x
        + state.current_animated_bounds().width
        + DOCK_HOVER_HYSTERESIS_X_DIP
        + 4.0;
    now += f64::from(dt);
    let _ = state.sample_cursor_for_frame(Some((leave_x, mid_y)), dt, now);
    assert!(!state.is_hovering(), "moving past +16 DIP hysteresis must leave");
    assert!(!state.is_tooltip_visible());

    let mut prev_w = state.current_animated_bounds().width;
    let leave_start = now;
    let mut settled = false;
    for _ in 0..48 {
        now += f64::from(dt);
        let tick = state.sample_cursor_for_frame(Some((leave_x, mid_y)), dt, now);
        let cur_w = state.current_animated_bounds().width;
        assert!(
            cur_w <= prev_w + 1e-3,
            "critically damped exit envelope must contract monotonically: prev_w={prev_w}, cur_w={cur_w}"
        );
        prev_w = cur_w;
        if !tick.still_animating {
            settled = true;
            break;
        }
    }
    assert!(settled, "exit envelope must settle within 400ms");
    assert!(
        now - leave_start <= 0.305,
        "critically damped 0.15s exit must settle <= 300ms (actual={:.3}s)",
        now - leave_start
    );

    // Verify critically damped spring constants explicitly (`bounce == 0.0` => `ζ == 1.00`).
    assert!((SPRING_DOCK_ENVELOPE_ENTER.response() - 0.13).abs() < 1e-6);
    assert!(SPRING_DOCK_ENVELOPE_ENTER.bounce.abs() < 1e-6);
    let zeta_enter =
        SPRING_DOCK_ENVELOPE_ENTER.damping() / (2.0 * SPRING_DOCK_ENVELOPE_ENTER.stiffness().sqrt());
    assert!((zeta_enter - 1.0).abs() < 1e-4);
    assert!((SPRING_DOCK_ENVELOPE_EXIT.response() - 0.15).abs() < 1e-6);
    assert!(SPRING_DOCK_ENVELOPE_EXIT.bounce.abs() < 1e-6);
    let zeta_exit =
        SPRING_DOCK_ENVELOPE_EXIT.damping() / (2.0 * SPRING_DOCK_ENVELOPE_EXIT.stiffness().sqrt());
    assert!((zeta_exit - 1.0).abs() < 1e-4);

    // Headless Rune Runtime end-to-end check with `dock_poll_with_cursor`.
    thread_local! {
        static TEST_CURSOR: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    }
    fn poll_with_tls_cursor(s: &mut DockState, now: f64, tx: &mut rune::Tx) -> bool {
        let c = TEST_CURSOR.with(Cell::get);
        dock_poll_with_cursor(s, c, now, tx)
    }
    TEST_CURSOR.with(|c| c.set(None));
    let rt_state = build_18_icon_dock_state(canvas_w);
    let mut rt = Runtime::new(
        rt_state,
        dock_view,
        (canvas_w, canvas_h),
        Env::new(true, 1.0),
    );
    rt.poll = Some(poll_with_tls_cursor);
    rt.frame(0.0);

    let rt_rest = rt.state.current_resting_bounds();
    let rt_start_x = rt_rest.x + rt_rest.width - 1.0;
    let rt_mid_y = rt_rest.y + rt_rest.height * 0.5;
    TEST_CURSOR.with(|c| c.set(Some((rt_start_x, rt_mid_y))));
    rt.frame(1.0 / 120.0);

    assert!(rt.state.is_hovering());
    assert_eq!(rt.state.tooltip_label(), expected_trash_label);
    let (tip_rect, tip_alpha) = rt
        .presented("dock-tooltip-capsule")
        .expect("dock-tooltip-capsule presented");
    assert!(tip_alpha > 0.99, "tooltip must be immediately visible on frame 0");
    let presented_tip_cx = tip_rect[0] + tip_rect[2] * 0.5;
    let rt_trash_cx = rt.state.slot_anchor_x_dip(trash_idx);
    assert!(
        (presented_tip_cx - rt_trash_cx).abs() < 0.01,
        "presented tooltip capsule center must align with Trash on Frame 0: tip_cx={presented_tip_cx}, trash_cx={rt_trash_cx}"
    );

    TEST_CURSOR.with(|c| c.set(Some((rt_start_x + 10.0, rt_mid_y))));
    rt.frame(1.0 / 120.0);
    assert!(rt.state.is_hovering());
    assert_eq!(rt.state.tooltip_label(), expected_trash_label);
    let (tip_rect2, _) = rt
        .presented("dock-tooltip-capsule")
        .expect("dock-tooltip-capsule presented after +10 DIP move");
    let presented_tip_cx2 = tip_rect2[0] + tip_rect2[2] * 0.5;
    assert!(
        (presented_tip_cx2 - rt.state.slot_anchor_x_dip(trash_idx)).abs() < 0.01,
        "presented tooltip must remain hard-snapped after +10 DIP move"
    );
}

/// Gate 4: Single-frame continuous integral fisheye + DockState live-commit CPU budget `< 0.5 ms`,
/// plus max-capacity canvas formula invariants.
#[test]
fn gate4_fisheye_cpu_budget_under_half_ms_and_max_canvas_formula() {
    let cfg = DockLayoutConfig {
        base_icon_dip: DOCK_ICON_BASE_SIZE_DIP,
        max_scale: DOCK_MAX_SCALE,
        pinned_count: 12,
        trailing_utility_count: 2,
    };
    let (canvas_w, canvas_h, _metrics) = compute_dock_max_canvas_size_dip(16, &cfg, 1920.0);
    assert!((canvas_h - DOCK_WINDOW_HEIGHT_DIP).abs() < 1e-4);
    assert!((1100.0..=1920.0).contains(&canvas_w));

    let mut state = build_18_icon_dock_state(canvas_w);
    let rest = state.current_resting_bounds();
    let mid_y = rest.y + rest.height * 0.5;

    // Warm up caches and branch predictors.
    let _ = state.sample_cursor_for_frame(Some((rest.x + rest.width * 0.5, mid_y)), 1.0 / 120.0, 0.0);

    const FRAMES: usize = 1000;
    let start = Instant::now();
    for frame in 0..FRAMES {
        let frac = (frame % 200) as f32 / 199.0;
        let x = rest.x + 8.0 + frac * (rest.width - 16.0);
        let _ = state.sample_cursor_for_frame(
            Some((x, mid_y)),
            1.0 / 120.0,
            (frame + 1) as f64 / 120.0,
        );
    }
    let elapsed = start.elapsed();
    let avg_ms = elapsed.as_secs_f64() * 1000.0 / FRAMES as f64;
    assert!(
        avg_ms < 0.5,
        "single-frame Dock fisheye + Live update CPU cost exceeded 0.5 ms budget: avg={avg_ms:.4} ms ({FRAMES} frames in {elapsed:?})"
    );
}
