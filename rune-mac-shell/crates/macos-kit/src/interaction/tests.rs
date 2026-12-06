use super::*;
use std::time::{Duration, Instant};

#[test]
fn pointer_session_and_velocity_tracker_cover_armed_cancel_drag_and_flick() {
    let t0 = Instant::now();
    let mut s = PointerSession::new();
    assert_eq!(s.phase(), PointerPhase::Idle);
    assert!(!s.is_active());

    // Press -> leave hit zone -> re-enter -> click.
    s.begin_at(t0, [10.0, 10.0]);
    assert_eq!(s.phase(), PointerPhase::ArmedInside);
    assert!(s.is_armed_inside());

    let p1 = s.update_at(t0 + Duration::from_millis(10), [11.0, 10.5], false, true);
    assert_eq!(p1, PointerPhase::ArmedOutside);
    let p2 = s.update_at(t0 + Duration::from_millis(20), [10.5, 10.5], true, true);
    assert_eq!(p2, PointerPhase::ArmedInside);
    assert_eq!(
        s.end_at(t0 + Duration::from_millis(30), [10.5, 10.5], true),
        PointerEndOutcome::Clicked
    );
    assert_eq!(s.phase(), PointerPhase::Idle);

    // Press -> release outside -> Cancelled.
    s.begin_at(t0, [10.0, 10.0]);
    assert_eq!(
        s.update_at(t0 + Duration::from_millis(10), [12.0, 10.0], false, false),
        PointerPhase::ArmedOutside
    );
    assert_eq!(
        s.end_at(t0 + Duration::from_millis(20), [50.0, 10.0], false),
        PointerEndOutcome::Cancelled
    );

    // Drag past DRAG_SLOP_PX (3.0) + 80ms sliding window velocity pruning.
    s.begin_at(t0, [0.0, 0.0]);
    s.update_at(t0 + Duration::from_millis(20), [10.0, 0.0], true, true);
    assert!(s.is_dragging());
    s.update_at(t0 + Duration::from_millis(120), [60.0, 0.0], true, true);
    s.update_at(t0 + Duration::from_millis(160), [100.0, 20.0], true, true);
    // Samples at t0 and t0+20ms are >80ms older than t0+160ms and pruned;
    // remaining window spans 40ms from (60, 0) -> (100, 20) => vx = 1000 px/s, vy = 500 px/s.
    let vel = s.velocity_px_per_sec();
    assert!((vel[0] - 1000.0).abs() < 1.0, "expected vx=1000, got {}", vel[0]);
    assert!((vel[1] - 500.0).abs() < 1.0, "expected vy=500, got {}", vel[1]);
    assert_eq!(
        s.end_at(t0 + Duration::from_millis(160), [100.0, 20.0], true),
        PointerEndOutcome::DragEnded
    );

    // Cancel aborts active session cleanly.
    s.begin_at(t0, [5.0, 5.0]);
    assert_eq!(s.cancel(), PointerEndOutcome::Cancelled);
    assert_eq!(s.cancel(), PointerEndOutcome::None);
}

#[test]
fn spring1d_and_spring2d_verify_apple_constants_zero_hitch_and_reduce_motion() {
    // Verify exact Apple SwiftUI physics conversion (SKILL.md §4.2):
    // INTERACTIVE: 0.15s / 0.860 -> k ≈ 1754.6, c ≈ 72.05
    let interactive = Spring1D::interactive(0.0);
    assert!((interactive.stiffness - 1754.6).abs() < 0.2);
    assert!((interactive.damping - 72.05).abs() < 0.1);

    // SNAPPY_CONTROL: 0.28s / 0.840 -> k ≈ 503.7, c ≈ 37.70
    let snappy = Spring1D::snappy(0.0);
    assert!((snappy.stiffness - 503.55).abs() < 0.3);
    assert!((snappy.damping - 37.70).abs() < 0.1);

    // DEFAULT_SYSTEM: 0.55s / 0.825 -> k ≈ 130.5, c ≈ 18.85
    let system = Spring1D::default_system(0.0);
    assert!((system.stiffness - 130.51).abs() < 0.2);
    assert!((system.damping - 18.85).abs() < 0.1);

    // Zero-hitch velocity-inheriting interruption: reversing target mid-flight preserves momentum.
    let mut s = Spring1D::snappy(0.0);
    s.set_target(1.0);
    assert!(s.is_animating());
    for _ in 0..5 {
        s.step(1.0 / 60.0);
    }
    let mid_v = s.value();
    let mid_vel = s.velocity();
    assert!(mid_v > 0.1 && mid_v < 1.0);
    assert!(mid_vel > 1.0);

    s.set_target(0.0);
    assert_eq!(s.value(), mid_v);
    assert_eq!(s.velocity(), mid_vel);
    for _ in 0..180 {
        s.step(1.0 / 60.0);
    }
    assert!(!s.is_animating());
    assert_eq!(s.value(), 0.0);
    assert_eq!(s.velocity(), 0.0);

    // Clamped dt (e.g. 5.0s hitch) never diverges.
    let mut s_hitch = Spring1D::interactive(0.0);
    s_hitch.set_target(1.0);
    let after_hitch = s_hitch.step(5.0);
    assert!(after_hitch.is_finite() && after_hitch > 0.0 && after_hitch < 2.0);

    // Spring2D + Reduce Motion instant snap.
    let mut s2 = Spring2D::snappy([0.0, 0.0]);
    s2.set_target([100.0, 40.0]);
    s2.set_velocity([250.0, -50.0]);
    assert!(s2.is_animating());
    let snapped = s2.step_with_motion(1.0 / 60.0, true);
    assert_eq!(snapped, [100.0, 40.0]);
    assert!(!s2.is_animating());
}

#[test]
fn rubber_band_is_monotonic_asymptotic_and_clamps_non_positive() {
    assert_eq!(rubber_band(0.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF), 0.0);
    assert_eq!(rubber_band(-0.5, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF), 0.0);

    let a = rubber_band(0.1, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
    let b = rubber_band(1.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
    let c = rubber_band(100.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
    assert!(a > 0.0 && a < b && b < c && c < RUBBER_BAND_CONTROL_LIMIT);

    let clamped_hi = rubber_band_signed(1.5, 0.0, 1.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
    let clamped_lo = rubber_band_signed(-0.5, 0.0, 1.0, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_CONTROL_COEFF);
    assert!(clamped_hi > 1.0 && clamped_hi < 1.0 + RUBBER_BAND_CONTROL_LIMIT);
    assert!(clamped_lo < 0.0 && clamped_lo > -RUBBER_BAND_CONTROL_LIMIT);
    assert_eq!(rubber_band_signed(0.4, 0.0, 1.0, 0.09, 0.25), 0.4);
}

#[test]
fn hold_repeater_follows_400ms_90ms_1500ms_35ms_and_pauses_outside() {
    let t0 = Instant::now();
    let mut rep = HoldRepeater::new();

    // Immediate first fire on MouseDown.
    assert!(rep.start_at(t0));
    assert!(rep.is_active());

    // Silent during 400ms initial delay.
    assert!(!rep.tick_at(t0 + Duration::from_millis(200)));
    assert!(!rep.tick_at(t0 + Duration::from_millis(399)));

    // Fires once 400ms delay elapses.
    assert!(rep.tick_at(t0 + Duration::from_millis(400)));
    // Silent before 90ms repeat interval.
    assert!(!rep.tick_at(t0 + Duration::from_millis(489)));
    assert!(rep.tick_at(t0 + Duration::from_millis(490)));

    // Leaving hit zone pauses both firing and held accumulation.
    rep.set_armed_inside_at(t0 + Duration::from_millis(500), false);
    assert!(!rep.tick_at(t0 + Duration::from_millis(2500)));
    // Re-entering resumes without jumping prematurely into turbo.
    rep.set_armed_inside_at(t0 + Duration::from_millis(2500), true);
    assert!(rep.held_active_ms() < HOLD_TURBO_THRESHOLD_MS);
    assert!(!rep.tick_at(t0 + Duration::from_millis(2540)));
    assert!(rep.tick_at(t0 + Duration::from_millis(2590)));

    // Advance active hold past 1500ms -> enters 35ms turbo mode.
    assert!(rep.tick_at(t0 + Duration::from_millis(3600)));
    assert!(rep.held_active_ms() >= HOLD_TURBO_THRESHOLD_MS);
    assert!(!rep.tick_at(t0 + Duration::from_millis(3634)));
    assert!(rep.tick_at(t0 + Duration::from_millis(3635)));

    rep.stop();
    assert!(!rep.is_active());
    assert!(!rep.tick_at(t0 + Duration::from_millis(4000)));
}

#[test]
fn transient_glass_driver_interpolates_optics_velocity_stretch_and_honors_reduce_motion() {
    let mut drv = TransientGlassDriver::switch_lens();
    let rest = drv.sample(false);
    assert_eq!(rest.presence, 0.0);
    assert_eq!(rest.refraction, 0.0);
    assert_eq!(rest.frost_mix, 1.0);
    assert_eq!(rest.overhang_factor, 0.0);
    assert_eq!((rest.scale_x, rest.scale_y), (1.0, 1.0));

    // Activate lens + drag velocity + pointer tracking UV.
    drv.set_active(true, false);
    drv.set_pointer_uv([0.25, 0.80]);
    drv.set_drag_velocity(500.0, false);
    assert!(drv.is_animating());

    // Mid-flight continuous interpolation.
    let mid = drv.step(1.0 / 60.0, false);
    assert!(mid.presence > 0.0 && mid.presence < 1.0);
    assert!(mid.refraction > 0.0 && mid.refraction < 0.90);
    assert!(mid.frost_mix < 1.0 && mid.frost_mix > 0.20);
    assert!(mid.overhang_factor > 0.0 && mid.overhang_factor < 1.0);
    assert_eq!(mid.local_pointer_uv, [0.25, 0.80]);

    // Settle active lens + verify velocity stretch cap (1.14 max) & area conservation.
    drv.set_drag_velocity(2000.0, false);
    assert!((TransientGlassDriver::stretch_x(2000.0) - 1.14).abs() < 1e-6);
    let [sx, sy] = TransientGlassDriver::stretch_xy(500.0, false);
    assert!((sx - 1.09).abs() < 1e-6);
    assert!((sx * sy * sy - 1.0).abs() < 1e-5);

    for _ in 0..60 {
        drv.step(1.0 / 60.0, false);
    }
    let settled = drv.sample(false);
    assert!((settled.presence - 1.0).abs() < 1e-4);
    assert!((settled.refraction - 0.90).abs() < 1e-4);
    assert!((settled.frost_mix - 0.20).abs() < 1e-4);
    assert!((settled.rim_intensity - 0.50).abs() < 1e-4);
    assert!((settled.scale_x - 1.14).abs() < 1e-4);

    // Reduce Motion snaps immediately and suppresses velocity stretch.
    drv.set_active(false, true);
    let rm = drv.step(1.0 / 60.0, true);
    assert_eq!(rm.presence, 0.0);
    assert_eq!(rm.refraction, 0.0);
    assert_eq!((rm.scale_x, rm.scale_y), (1.0, 1.0));
    assert!(!drv.is_animating());
}

#[test]
fn caret_breathing_alpha_and_input_surface_transition_match_contract() {
    // Unfocused hides caret and requests zero redraws.
    assert_eq!(caret_breathing_alpha(0.0, false, true, false), 0.0);
    assert_eq!(caret_breathing_alpha(0.75, false, true, false), 0.0);
    assert!(!caret_needs_redraw(false, true, false));

    // Solid typing hold for dt < 0.50s.
    assert_eq!(caret_breathing_alpha(0.0, true, true, false), 1.0);
    assert_eq!(caret_breathing_alpha(0.499, true, true, false), 1.0);
    assert!(caret_needs_redraw(true, true, false));

    // Cosine breathing after 0.50s:
    // dt = 0.50 -> 1.00, dt = 0.75 -> 0.53, dt = 1.00 -> 0.06, dt = 1.25 -> 0.53, dt = 1.50 -> 1.00
    assert!((caret_breathing_alpha(0.50, true, true, false) - 1.0).abs() < 1e-5);
    assert!((caret_breathing_alpha(0.75, true, true, false) - 0.53).abs() < 1e-4);
    assert!((caret_breathing_alpha(1.00, true, true, false) - 0.06).abs() < 1e-5);
    assert!((caret_breathing_alpha(1.25, true, true, false) - 0.53).abs() < 1e-4);
    assert!((caret_breathing_alpha(1.50, true, true, false) - 1.0).abs() < 1e-5);

    // Reduce motion or OS blink disabled locks solid 1.0 with zero redraws.
    assert_eq!(caret_breathing_alpha(1.00, true, false, false), 1.0);
    assert_eq!(caret_breathing_alpha(1.00, true, true, true), 1.0);
    assert!(!caret_needs_redraw(true, false, false));
    assert!(!caret_needs_redraw(true, true, true));

    // 3-state InputSurfaceTransition contracts outer ring 1.04x -> 1.00x and settles to idle.
    let mut tr = InputSurfaceTransition::new();
    assert!(!tr.is_animating());
    assert!((tr.focus_ring_scale(false) - 1.04).abs() < 1e-5);
    tr.set_state(false, true, false);
    assert!(tr.is_animating());
    for _ in 0..60 {
        tr.step(1.0 / 60.0, false);
    }
    assert!(!tr.is_animating());
    assert!((tr.focus_factor() - 1.0).abs() < 1e-4);
    assert!((tr.focus_ring_scale(false) - 1.0).abs() < 1e-4);

    // Exclusive focus blur settles cleanly back to 0.0 (zero idle frames after convergence).
    tr.blur(false, false);
    assert!(tr.is_animating());
    for _ in 0..60 {
        tr.step(1.0 / 60.0, false);
    }
    assert!(!tr.is_animating());
    assert_eq!(tr.focus_factor(), 0.0);
}
