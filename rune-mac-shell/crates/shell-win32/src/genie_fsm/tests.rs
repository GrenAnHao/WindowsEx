use std::sync::Arc;

use super::*;

const MIN_MS: Duration = Duration::from_millis(495);
const UNMIN_MS: Duration = Duration::from_millis(497);
const FRAME: f32 = 1.0 / 60.0;

// -----------------------------------------------------------------------
// FSM core
// -----------------------------------------------------------------------

#[test]
fn flip_preserves_u_and_speed_bumps_generation_and_aims_at_new_target() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
    let gen_before = fsm.generation();
    let flip = fsm.flip(GenieTarget::Restored, UNMIN_MS).expect("flip");
    assert_eq!(flip.generation, gen_before + 1);
    assert!((flip.u - 0.62).abs() < 1e-6, "u must be preserved exactly");
    assert!((flip.speed - 1.0 / 0.495).abs() < 1e-4, "speed must be preserved");
    assert!(flip.velocity < 0.0, "velocity re-aimed toward Restored(0.0)");
    assert_eq!(flip.new_target, GenieTarget::Restored);
    assert_eq!(fsm.flips(), 1);
    assert!(fsm.flip(GenieTarget::Restored, UNMIN_MS).is_none(), "same target is a no-op");
    assert_eq!(fsm.flips(), 1);
}

#[test]
fn forward_leg_matches_configured_duration_and_apple_asymmetric_velocity_profile() {
    // Minimize: gentle funnel-forming start, accelerating cleanly into the Dock slot.
    let mut min_fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut t = 0.0f32;
    let mut guard = 0;
    let mut min_u_quarter = 0.0f32;
    let mut min_v_early = 0.0f32;
    let mut min_v_late = 0.0f32;
    loop {
        let tick = min_fsm.tick(FRAME);
        t += FRAME;
        guard += 1;
        assert!(guard < 120);
        if (t - 0.125).abs() < FRAME * 0.6 {
            min_u_quarter = tick.u;
            min_v_early = tick.velocity;
        }
        if (t - 0.43).abs() < FRAME * 0.6 {
            min_v_late = tick.velocity;
        }
        if tick.converged {
            break;
        }
    }
    assert!((t - 0.495).abs() < FRAME + 1e-3, "minimize converged at {t}");
    assert!(
        min_v_late > min_v_early * 1.4,
        "minimize must accelerate into the Dock slot (early={min_v_early:.3}, late={min_v_late:.3})"
    );
    assert!(
        min_u_quarter < 0.20,
        "minimize eases smoothly while funnel rails form (u@25%={min_u_quarter:.3})"
    );
    let GeniePhase::Animating { u, velocity, .. } = min_fsm.phase() else {
        panic!("animating")
    };
    assert_eq!(u, 1.0);
    assert_eq!(velocity, 0.0);

    // Restore: brisk ease-out launch out of the Dock slot, silky settle at desktop rect.
    let mut res_fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
    let mut rt = 0.0f32;
    let mut res_u_third = 1.0f32;
    let mut res_v_early = 0.0f32;
    let mut res_v_late = 0.0f32;
    loop {
        let tick = res_fsm.tick(FRAME);
        rt += FRAME;
        if (rt - 0.05).abs() < FRAME * 0.6 {
            res_v_early = tick.velocity.abs();
        }
        if (rt - 0.165).abs() < FRAME * 0.6 {
            res_u_third = tick.u;
        }
        if (rt - 0.43).abs() < FRAME * 0.6 {
            res_v_late = tick.velocity.abs();
        }
        if tick.converged {
            break;
        }
    }
    assert!((rt - 0.497).abs() < FRAME + 1e-3, "restore converged at {rt}");
    assert!(
        res_v_early > res_v_late * 2.5,
        "restore must launch briskly and settle softly (early={res_v_early:.3}, late={res_v_late:.3})"
    );
    assert!(
        res_u_third < 0.40,
        "restore must clear the Dock throat quickly (u@33%={res_u_third:.3})"
    );
    assert_eq!(res_fsm.u(), Some(0.0));
}

#[test]
fn reversal_from_minimize_at_062_moves_back_smoothly_without_jumping_to_either_end() {
    // Scenario 1: minimize started at u = 0.0, 150 ms in (u = 0.62) the user clicks again.
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
    let flip = fsm.flip(GenieTarget::Restored, UNMIN_MS).expect("flip");
    assert_eq!(flip.new_target, GenieTarget::Restored);
    let mut prev = flip.u;
    let mut first = true;
    let mut elapsed = 0.0f32;
    let mut converged_at = None;
    for _ in 0..240 {
        let t = fsm.tick(FRAME);
        assert_eq!(t.target, GenieTarget::Restored);
        assert_eq!(t.generation, flip.generation);
        if first {
            assert!(t.u < 0.62, "next frame must strictly decrease from 0.62, got {}", t.u);
            assert!((t.u - 0.62).abs() < 0.08, "no snap: |next_u - 0.62| = {}", (t.u - 0.62).abs());
            first = false;
        }
        assert!(t.u <= prev + 1e-6, "monotonic toward 0.0: {prev} -> {}", t.u);
        assert!(t.u > 0.0 - 1e-6 && t.u < 1.0, "never jumps to 0.0 or 1.0 mid-flight: {}", t.u);
        prev = t.u;
        elapsed += FRAME;
        if t.converged {
            converged_at = Some(elapsed);
            break;
        }
    }
    let at = converged_at.expect("must converge");
    assert!(at < 0.497, "reversal for 62 % completes within the forward unminimize duration: {at}");
    assert_eq!(fsm.u(), Some(0.0));
}

#[test]
fn reversal_from_restore_at_086_grows_back_to_one_even_if_is_iconic_already_false() {
    // Scenario 2: restore started at u = 1.0, 120 ms in (u = 0.86) the user clicks again.
    // (IsIconic is already false here; the FSM never consults it.)
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 0.86, -1.0 / 0.497, UNMIN_MS);
    let flip = fsm.flip(GenieTarget::Minimized, MIN_MS).expect("flip");
    assert_eq!(flip.new_target, GenieTarget::Minimized);
    let mut prev = flip.u;
    let mut first = true;
    let mut elapsed = 0.0f32;
    let mut converged_at = None;
    let mut visual_at = None;
    for _ in 0..120 {
        let t = fsm.tick(FRAME);
        if first {
            assert!(t.u > 0.86, "next frame must strictly increase from 0.86, got {}", t.u);
            assert!((t.u - 0.86).abs() < 0.08, "no snap: |next_u - 0.86| = {}", (t.u - 0.86).abs());
            first = false;
        }
        assert!(t.u >= prev - 1e-6, "monotonic toward 1.0: {prev} -> {}", t.u);
        assert!(t.u > 0.0 + 1e-6 && t.u < 1.0 + 1e-6, "never replays from u = 0.0: {}", t.u);
        prev = t.u;
        elapsed += FRAME;
        if visual_at.is_none() && t.u >= 0.86 + 0.14 * 0.99 {
            visual_at = Some(elapsed);
        }
        if t.converged {
            converged_at = Some(elapsed);
            break;
        }
    }
    // Analytic 99 %-settle for a 14 % distance is 69 ms (< 80 ms by design); at 60 Hz that
    // quantizes to <= 5 frames (83 ms) and at 120 Hz+ it lands inside 80 ms.
    assert_eq!(genie_reversal_settle_duration(0.14, MIN_MS).as_millis(), 69);
    let visual = visual_at.expect("visually settles");
    assert!(visual <= 5.0 * FRAME + 1e-6, "12 % snap-back lands within 5 frames @60Hz: {visual}");
    let at = converged_at.expect("must converge");
    assert!(at <= 0.120, "epsilon convergence trails the visual settle slightly: {at}");
    assert_eq!(fsm.u(), Some(1.0));
}

#[test]
fn reversal_is_monotonic_from_first_frame_at_60_120_144_and_240_hz() {
    for dt in [1.0 / 60.0, 1.0 / 120.0, 1.0 / 144.0, 1.0 / 240.0] {
        let mut a = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
        a.flip(GenieTarget::Restored, UNMIN_MS);
        let t = a.tick(dt);
        assert!(t.u < 0.62 && (t.u - 0.62).abs() < 0.08, "dt={dt}: {}", t.u);
        let mut b = GenieWindowFsm::animating(GenieTarget::Restored, 0.86, -1.0 / 0.497, UNMIN_MS);
        b.flip(GenieTarget::Minimized, MIN_MS);
        let t = b.tick(dt);
        assert!(t.u > 0.86 && (t.u - 0.86).abs() < 0.08, "dt={dt}: {}", t.u);
    }
    // At 30 Hz one frame simply covers more ground, but the direction is still immediate.
    let mut a = GenieWindowFsm::animating(GenieTarget::Minimized, 0.62, 1.0 / 0.495, MIN_MS);
    a.flip(GenieTarget::Restored, UNMIN_MS);
    assert!(a.tick(1.0 / 30.0).u < 0.62);
    let mut b = GenieWindowFsm::animating(GenieTarget::Restored, 0.86, -1.0 / 0.497, UNMIN_MS);
    b.flip(GenieTarget::Minimized, MIN_MS);
    assert!(b.tick(1.0 / 30.0).u > 0.86);
}

#[test]
fn double_reversal_preserves_position_and_speed_again() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.40, 1.0 / 0.495, MIN_MS);
    fsm.flip(GenieTarget::Restored, UNMIN_MS);
    for _ in 0..6 {
        fsm.tick(FRAME);
    }
    let GeniePhase::Animating {
        target: _,
        u,
        velocity,
        generation,
    } = fsm.phase()
    else {
        panic!("animating")
    };
    assert!(u < 0.40);
    let flip = fsm.flip(GenieTarget::Minimized, MIN_MS).expect("second flip");
    assert_eq!(flip.generation, generation + 1);
    assert!((flip.u - u).abs() < 1e-6);
    assert!((flip.speed - velocity.abs()).abs() < 1e-5);
    assert!(flip.velocity > 0.0);
    let t = fsm.tick(FRAME);
    assert!(t.u > u, "second reversal heads back toward 1.0 from the exact u");
}

#[test]
fn hold_cancel_starts_a_minimize_from_zero_with_zero_velocity_and_new_generation() {
    let mut fsm = GenieWindowFsm::holding(7);
    assert!(fsm.flip(GenieTarget::Minimized, MIN_MS).is_none(), "flip only in Animating");
    let flip = fsm.cancel_hold_to_minimize(MIN_MS).expect("cancel");
    assert_eq!(flip.generation, 8);
    assert_eq!(flip.u, 0.0);
    assert_eq!(flip.speed, 0.0);
    assert_eq!(flip.new_target, GenieTarget::Minimized);
    assert_eq!(
        fsm.phase(),
        GeniePhase::Animating {
            target: GenieTarget::Minimized,
            u: 0.0,
            velocity: 0.0,
            generation: 8
        }
    );
    let mut guard = 0;
    while !fsm.tick(FRAME).converged {
        guard += 1;
        assert!(guard < 240);
    }
    assert_eq!(fsm.u(), Some(1.0));
}

#[test]
fn enter_hold_requires_restored_at_zero_and_settle_keeps_generation_monotonic() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    assert!(!fsm.enter_hold(), "Minimized target never holds");
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 0.30, -1.0, UNMIN_MS);
    assert!(!fsm.enter_hold(), "u > epsilon never holds");
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 0.001, 0.0, UNMIN_MS);
    assert!(fsm.enter_hold());
    assert_eq!(fsm.phase(), GeniePhase::HandoffHold { generation: 1, elapsed_ms: 0 });
    let t = fsm.tick(0.016);
    assert!(t.converged && t.u == 0.0 && t.target == GenieTarget::Restored);
    assert_eq!(fsm.phase(), GeniePhase::HandoffHold { generation: 1, elapsed_ms: 16 });
    let now = Instant::now();
    fsm.settle(now);
    assert_eq!(fsm.phase(), GeniePhase::Idle);
    assert_eq!(fsm.generation(), 1, "generation baseline survives settle");
    assert!(fsm.begin(GenieTarget::Minimized, 0.0, MIN_MS));
    assert_eq!(fsm.generation(), 2, "tokens are never reused");
    assert!(!fsm.begin(GenieTarget::Restored, 1.0, UNMIN_MS), "no re-begin while live");
}

#[test]
fn critically_damped_step_matches_closed_form_and_never_overshoots_from_rest() {
    let (y, v) = critically_damped_step(1.0, 0.0, 20.0, 0.05);
    let tau = 1.0f32;
    assert!((y - (1.0 + tau) * (-tau).exp()).abs() < 1e-5);
    assert!(
        (v - (-(20.0f32 * tau) * (-tau).exp())).abs() < 1e-4,
        "v = -w^2 t e^-wt from rest"
    );
    assert!(y > 0.0 && v < 0.0);
    assert_eq!(critically_damped_step(0.3, 1.0, 0.0, 0.01), (0.3, 1.0));
    assert_eq!(critically_damped_step(0.3, 1.0, 20.0, 0.0), (0.3, 1.0));
}

#[test]
fn reversal_settle_duration_scales_with_distance_and_clamps_to_min_and_forward() {
    assert_eq!(
        genie_reversal_settle_duration(0.10, UNMIN_MS),
        Duration::from_millis(GENIE_REVERSAL_MIN_SETTLE_MS as u64)
    );
    assert_eq!(genie_reversal_settle_duration(0.14, UNMIN_MS), Duration::from_millis(70));
    assert_eq!(
        genie_reversal_settle_duration(0.5, MIN_MS),
        Duration::from_millis(248)
    );
    assert_eq!(genie_reversal_settle_duration(1.0, MIN_MS), MIN_MS);
    assert_eq!(genie_reversal_settle_duration(2.0, MIN_MS), MIN_MS);
    assert!(genie_reversal_omega(0.14, UNMIN_MS) > genie_reversal_omega(1.0, UNMIN_MS));
}

// -----------------------------------------------------------------------
// Registry & click intent
// -----------------------------------------------------------------------

#[test]
fn registry_flip_inverts_target_and_returns_generation_tagged_intent() {
    let registry = GenieRegistry::new();
    assert!(!registry.is_active(100));
    assert_eq!(resolve_dock_click_genie_intent(&registry, &[100], MIN_MS, UNMIN_MS, None), GenieClickIntent::Idle);
    assert!(registry.begin_session(100, GenieTarget::Minimized, 0.0, MIN_MS));
    assert!(!registry.begin_session(100, GenieTarget::Restored, 1.0, UNMIN_MS));
    let slot = (10.0, 20.0, 30.0, 40.0);
    let intent = resolve_dock_click_genie_intent(&registry, &[0, 100], MIN_MS, UNMIN_MS, Some(slot));
    let GenieClickIntent::Reversed(flip) = intent else {
        panic!("expected reversal, got {intent:?}")
    };
    assert_eq!(flip.new_target, GenieTarget::Restored);
    assert_eq!(flip.generation, 2);
    assert_eq!(registry.take_dock_slot_override(100), Some(slot));
    assert_eq!(registry.take_dock_slot_override(100), None);
    let intent = resolve_dock_click_genie_intent(&registry, &[100], MIN_MS, UNMIN_MS, None);
    assert!(matches!(intent, GenieClickIntent::Reversed(f) if f.new_target == GenieTarget::Minimized && f.generation == 3));
}

#[test]
fn registry_click_during_hold_cancels_into_minimize() {
    let registry = GenieRegistry::new();
    registry.with(55, |f| *f = GenieWindowFsm::holding(4));
    let intent = resolve_dock_click_genie_intent(&registry, &[55], MIN_MS, UNMIN_MS, None);
    assert!(matches!(intent, GenieClickIntent::HoldCancelled(f) if f.new_target == GenieTarget::Minimized && f.generation == 5));
    assert_eq!(registry.peek(55).target(), Some(GenieTarget::Minimized));
}

#[test]
fn registry_settle_if_unchanged_rejects_stale_generation_and_prunes_idle() {
    let registry = GenieRegistry::new();
    let now = Instant::now();
    registry.begin_session(9, GenieTarget::Minimized, 0.0, MIN_MS);
    let tick = registry.tick(9, 0.5);
    assert_eq!(tick.generation, 1);
    registry.request_flip(9, UNMIN_MS, None);
    assert!(!registry.settle_if_unchanged(9, 1, now), "gen 1 finalizer must be ignored");
    assert!(registry.is_active(9));
    assert!(registry.settle_if_unchanged(9, 2, now));
    assert!(!registry.is_active(9));
    assert_eq!(registry.active_hwnds(), Vec::<isize>::new());
    assert_eq!(registry.prune(now + Duration::from_secs(1), Duration::from_millis(500)), 1);
    assert_eq!(registry.peek(9), GeniePhase::Idle);
}

#[test]
fn bounce_filter_drops_sub_45ms_repeats_per_key() {
    let mut filter = GenieClickBounceFilter::new();
    let t0 = Instant::now();
    assert!(filter.accept("app", t0));
    assert!(!filter.accept("app", t0 + Duration::from_millis(20)));
    assert!(!filter.accept("app", t0 + Duration::from_millis(44)));
    assert!(filter.accept("app", t0 + Duration::from_millis(45)));
    assert!(filter.accept("other", t0 + Duration::from_millis(1)), "per-key");
}

// -----------------------------------------------------------------------
// Snapshot gate
// -----------------------------------------------------------------------

fn snap(w: u32, h: u32, fill: [u8; 4]) -> WindowBgraSnapshot {
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        bgra.extend_from_slice(&fill);
    }
    WindowBgraSnapshot {
        bgra,
        width: w,
        height: h,
        x_px: 0,
        y_px: 0,
        w_px: w as i32,
        h_px: h as i32,
        pid: 0,
        is_maximized: false,
        seq: 1,
        normal_rect_px: None,
    }
}

#[test]
fn black_frame_with_top_left_white_stub_is_rejected_and_keeps_old_texture() {
    // 800x900 all black; only (0..160, 0..28) is pure white (minimized titlebar stub).
    let mut s = snap(800, 900, [0, 0, 0, 255]);
    for y in 0..28usize {
        for x in 0..160usize {
            let i = (y * 800 + x) * 4;
            s.bgra[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    let probe = WindowSnapshotProbe::healthy(800, 900);
    assert_eq!(evaluate_window_snapshot(&probe, &s, Instant::now()), SnapshotVerdict::RejectDeadPixels);
    assert!(window_snapshot_body_is_dead(800, 900, 800, &s.bgra));
    let (dead, total) = window_snapshot_dead_sample_counts(800, 900, 800, &s.bgra);
    // 16x16 lattice on 800x900: x samples 25,75,125,175,225 fall inside the 240 px exclusion
    // for the single y sample 28 (< 50) -> 5 excluded, all 251 body samples dead.
    assert_eq!((dead, total), (251, 251), "stub samples are excluded, every body sample is dead");

    // A healthy frame passes and may overwrite the cache.
    let good = snap(800, 900, [200, 120, 40, 255]);
    assert_eq!(evaluate_window_snapshot(&probe, &good, Instant::now()), SnapshotVerdict::Accept);
}

#[test]
fn gate_rejects_iconic_stub_sized_and_recently_restored_windows() {
    let good = snap(800, 600, [10, 200, 30, 255]);
    let now = Instant::now();
    let mut iconic = WindowSnapshotProbe::healthy(800, 600);
    iconic.is_iconic = true;
    assert_eq!(evaluate_window_snapshot(&iconic, &good, now), SnapshotVerdict::RejectIconic);

    let stub = WindowSnapshotProbe::healthy(160, 28);
    assert_eq!(evaluate_window_snapshot(&stub, &good, now), SnapshotVerdict::RejectStubSize);
    let tiny = snap(160, 28, [1, 2, 3, 255]);
    assert_eq!(evaluate_window_snapshot(&WindowSnapshotProbe::healthy(800, 600), &tiny, now), SnapshotVerdict::RejectStubSize);

    let mut lockout = WindowSnapshotProbe::healthy(800, 600);
    lockout.sc_restore_sent_at = Some(now - Duration::from_millis(150));
    lockout.hold_complete = false;
    assert_eq!(evaluate_window_snapshot(&lockout, &good, now), SnapshotVerdict::RejectRestoreLockout);
    lockout.hold_complete = true;
    assert_eq!(evaluate_window_snapshot(&lockout, &good, now), SnapshotVerdict::Accept);
    lockout.hold_complete = false;
    lockout.sc_restore_sent_at = Some(now - Duration::from_millis(SC_RESTORE_PRINTWINDOW_LOCKOUT_MS));
    assert_eq!(evaluate_window_snapshot(&lockout, &good, now), SnapshotVerdict::Accept);

    let mut malformed = good.clone();
    malformed.bgra.truncate(10);
    assert_eq!(evaluate_window_snapshot(&WindowSnapshotProbe::healthy(800, 600), &malformed, now), SnapshotVerdict::RejectMalformed);
}

#[test]
fn dead_probe_scales_stub_exclusion_for_downscaled_snapshots_and_passes_text_content() {
    // Downscaled 1280-wide image of a 1920 window: exclusion is 160x33 image px.
    let mut s = snap(1280, 720, [0, 0, 0, 255]);
    for y in 0..33usize {
        for x in 0..160usize {
            let i = (y * 1280 + x) * 4;
            s.bgra[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    assert!(window_snapshot_body_is_dead(1280, 720, 1920, &s.bgra));
    // A dark editor with a few 14 px text rows is NOT dead (<= 91 % dead samples).
    let mut dark = snap(800, 600, [0, 0, 0, 255]);
    for top in [86usize, 161, 236, 311, 386, 461] {
        for y in top..top + 14 {
            for x in 40..760usize {
                let i = (y * 800 + x) * 4;
                dark.bgra[i..i + 4].copy_from_slice(&[220, 220, 220, 255]);
            }
        }
    }
    assert!(!window_snapshot_body_is_dead(800, 600, 800, &dark.bgra));
    // Common dark themes (#0C0C0C terminal, #1E1E1E editor) are not "pure black": accepted.
    assert!(!window_snapshot_body_is_dead(800, 600, 800, &snap(800, 600, [12, 12, 12, 255]).bgra));
    assert!(!window_snapshot_body_is_dead(800, 600, 800, &snap(800, 600, [30, 30, 30, 255]).bgra));
    // Fully transparent counts as dead.
    assert!(window_snapshot_body_is_dead(64, 64, 64, &snap(64, 64, [9, 9, 9, 0]).bgra));
    assert!(window_snapshot_body_is_dead(10, 10, 10, &[0u8; 3]));
}

// -----------------------------------------------------------------------
// Handoff planner: exactly-once, generation-tagged Win32 commands
// -----------------------------------------------------------------------

fn run_to_convergence(
    fsm: &mut GenieWindowFsm,
    planner: &mut GenieHandoffPlanner,
    flips_at: &[(f32, GenieTarget, Duration)],
    dt: f32,
) -> Vec<GenieWin32Command> {
    let mut log = Vec::new();
    let mut pending: Vec<(f32, GenieTarget, Duration)> = flips_at.to_vec();
    let mut guard = 0;
    loop {
        let prev = fsm.phase();
        let t = fsm.tick(dt);
        log.extend(planner.on_tick(&t, prev));
        if let Some(pos) = pending.iter().position(|(u, _, _)| (t.u - u).abs() < dt / 0.5) {
            let (_, target, dur) = pending.remove(pos);
            fsm.flip(target, dur).expect("flip");
        }
        guard += 1;
        assert!(guard < 2000, "did not converge");
        if t.converged && pending.is_empty() {
            return log;
        }
    }
}

#[test]
fn path_a_plain_minimize_cloaks_only_after_frame0_then_settles_minimized_once() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
    assert!(
        planner.on_session_start().is_empty(),
        "must not hide visible window before Frame 0 overlay is composed on screen"
    );
    assert_eq!(planner.on_after_frame0(GenieTarget::Minimized, 0.0), vec![GenieWin32Command::CloakWindow]);
    let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathASettleMinimized]);
    assert_eq!(planner.flags(), GenieHandoffFlags { is_iconic: true, restore_committed: false });
}

#[test]
fn path_a_rejected_cloak_after_frame0_downgrades_cleanly_to_path_b() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
    assert!(planner.on_session_start().is_empty());
    assert_eq!(planner.on_after_frame0(GenieTarget::Minimized, 0.0), vec![GenieWin32Command::CloakWindow]);
    planner.downgrade_to_uncloakable(GenieTarget::Minimized);
    assert_eq!(planner.path(), GenieCloakPath::Uncloakable);
    assert_eq!(
        planner.on_after_frame0(GenieTarget::Minimized, 0.0),
        vec![GenieWin32Command::MinimizePrimaryNow]
    );
    let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathBSettleMinimized]);
    assert!(planner.flags().is_iconic);
}

#[test]
fn path_a_plain_restore_commits_once_at_035_then_settles_restored_once() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
    assert_eq!(planner.on_session_start(), vec![GenieWin32Command::CloakWindow]);
    assert!(planner.on_after_frame0(GenieTarget::Restored, 1.0).is_empty());
    let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
    assert_eq!(log, vec![GenieWin32Command::CommitRestore, GenieWin32Command::PathASettleRestored]);
    assert_eq!(planner.flags(), GenieHandoffFlags { is_iconic: false, restore_committed: true });
}

#[test]
fn path_a_restore_reversed_before_commit_emits_zero_sc_commands() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
    assert_eq!(planner.on_session_start(), vec![GenieWin32Command::CloakWindow]);
    // Reverse at u = 0.86 (12 % out of the Dock) -> back to 1.0 with zero SC_RESTORE/SC_MINIMIZE.
    let log = run_to_convergence(&mut fsm, &mut planner, &[(0.86, GenieTarget::Minimized, MIN_MS)], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathASettleMinimized]);
    assert!(planner.flags().is_iconic, "window never left IsIconic");
    assert!(!planner.flags().restore_committed);
}

#[test]
fn path_a_restore_reversed_after_commit_minimizes_once_at_convergence() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
    let log = run_to_convergence(&mut fsm, &mut planner, &[(0.20, GenieTarget::Minimized, MIN_MS)], FRAME);
    assert_eq!(log, vec![GenieWin32Command::CommitRestore, GenieWin32Command::PathASettleMinimized]);
    assert_eq!(planner.flags(), GenieHandoffFlags { is_iconic: true, restore_committed: false });
}

#[test]
fn path_a_minimize_reversed_mid_flight_settles_restored_without_ever_minimizing() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
    let log = run_to_convergence(&mut fsm, &mut planner, &[(0.62, GenieTarget::Restored, UNMIN_MS)], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathASettleRestored]);
    assert!(!log.iter().any(|c| c.may_minimize()));
}

#[test]
fn stale_generation_finalize_is_completely_ignored() {
    // Scenario 3: minimize at t = 0 creates gen = 1 with a deferred SC_MINIMIZE finalize;
    // at t = 150 ms the user reverses (gen = 2). gen = 1's task must never fire.
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
    let stale = planner.deferred().expect("armed");
    assert_eq!(stale, GenieDeferredCommand::new(1, GenieWin32Command::PathASettleMinimized));
    assert!(!stale.is_stale(1));
    assert_eq!(stale.resolve(1), Some(GenieWin32Command::PathASettleMinimized));
    assert!(stale.is_stale(2));
    assert_eq!(stale.resolve(2), None, "gen 1 SC_MINIMIZE finalize is ignored");

    let mut log = Vec::new();
    let mut prev = fsm.phase();
    for _ in 0..9 {
        let t = fsm.tick(FRAME); // 9 frames = 150 ms
        log.extend(planner.on_tick(&t, prev));
        prev = fsm.phase();
    }
    assert!(log.is_empty(), "nothing fires mid-flight: {log:?}");
    let flip = fsm.flip(GenieTarget::Restored, UNMIN_MS).unwrap();
    assert_eq!(flip.generation, 2);
    loop {
        let t = fsm.tick(FRAME);
        log.extend(planner.on_tick(&t, prev));
        prev = fsm.phase();
        if t.converged {
            break;
        }
    }
    assert_eq!(log, vec![GenieWin32Command::PathASettleRestored]);
    assert_eq!(planner.deferred(), None);
    assert_eq!(planner.generation(), 2);
}

#[test]
fn path_b_minimize_minimizes_primary_after_frame0_and_settles_once() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, false, 1, GenieTarget::Minimized);
    assert!(planner.on_session_start().is_empty());
    assert_eq!(planner.on_after_frame0(GenieTarget::Minimized, 0.0), vec![GenieWin32Command::MinimizePrimaryNow]);
    assert!(planner.flags().is_iconic);
    let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathBSettleMinimized]);
}

#[test]
fn path_b_minimize_reversed_mid_flight_holds_at_zero_to_restore() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Minimized, 0.0, 0.0, MIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, false, 1, GenieTarget::Minimized);
    planner.on_after_frame0(GenieTarget::Minimized, 0.0);
    let log = run_to_convergence(&mut fsm, &mut planner, &[(0.55, GenieTarget::Restored, UNMIN_MS)], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathBSettleRestored]);
    assert!(!planner.flags().is_iconic);
}

#[test]
fn path_b_restore_reversed_before_hold_never_wakes_the_window() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, true, 1, GenieTarget::Restored);
    assert!(planner.on_after_frame0(GenieTarget::Restored, 1.0).is_empty());
    let log = run_to_convergence(&mut fsm, &mut planner, &[(0.86, GenieTarget::Minimized, MIN_MS)], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathBSettleMinimized]);
    assert!(planner.flags().is_iconic, "stayed iconic: the settle minimize is a no-op for the controller");
    assert!(!log.iter().any(|c| c.may_restore()));
}

#[test]
fn path_b_cancelled_hold_minimizes_immediately_then_settles_minimized() {
    let mut fsm = GenieWindowFsm::animating(GenieTarget::Restored, 1.0, 0.0, UNMIN_MS);
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, true, 1, GenieTarget::Restored);
    let log = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
    assert_eq!(log, vec![GenieWin32Command::PathBSettleRestored]);
    assert!(!planner.flags().is_iconic, "SC_RESTORE ran under the cover");
    assert!(fsm.enter_hold());
    let flip = fsm.cancel_hold_to_minimize(MIN_MS).unwrap();
    assert_eq!(flip.generation, 2);
    let prev = GeniePhase::HandoffHold { generation: 1, elapsed_ms: 10 };
    let t = fsm.tick(FRAME);
    assert_eq!(
        planner.on_tick(&t, prev),
        vec![GenieWin32Command::MinimizePrimaryLeavingHold],
        "the real window must vanish before the sheet shrinks"
    );
    assert!(planner.flags().is_iconic);
    let rest = run_to_convergence(&mut fsm, &mut planner, &[], FRAME);
    assert_eq!(rest, vec![GenieWin32Command::PathBSettleMinimized]);
}

#[test]
fn reopened_after_blocking_finalize_rearms_for_new_generation() {
    let mut planner = GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
    planner.on_session_start();
    let t = GenieTick { target: GenieTarget::Minimized, u: 1.0, velocity: 0.0, converged: true, generation: 1 };
    assert_eq!(planner.on_tick(&t, GeniePhase::Idle), vec![GenieWin32Command::PathASettleMinimized]);
    assert_eq!(planner.deferred(), None);
    // The user flipped during the blocking wait_until_minimized: window is iconic now.
    planner.on_reopened(2, GenieTarget::Restored, true);
    assert_eq!(planner.deferred(), Some(GenieDeferredCommand::new(2, GenieWin32Command::PathASettleRestored)));
    assert!(planner.flags().is_iconic && !planner.flags().restore_committed);
    let t = GenieTick { target: GenieTarget::Restored, u: 0.35, velocity: -1.0, converged: false, generation: 2 };
    assert_eq!(planner.on_tick(&t, GeniePhase::Idle), vec![GenieWin32Command::CommitRestore]);
    let t = GenieTick { target: GenieTarget::Restored, u: 0.0, velocity: 0.0, converged: true, generation: 2 };
    assert_eq!(planner.on_tick(&t, GeniePhase::Idle), vec![GenieWin32Command::PathASettleRestored]);
}

// -----------------------------------------------------------------------
// Focus Ownership Generation Token
// -----------------------------------------------------------------------

#[test]
fn focus_intent_clock_is_strictly_monotonic_and_invalidates_prior_tokens() {
    let clock = FocusIntentClock::new();
    assert_eq!(clock.current(), 0);
    assert!(!clock.is_current(0), "sentinel 0 never owns focus");

    let g1 = clock.next();
    assert_eq!(g1, 1);
    assert_eq!(clock.current(), 1);
    assert!(clock.is_current(g1));

    let g2 = clock.next();
    assert_eq!(g2, 2);
    assert!(!clock.is_current(g1), "advancing to app B invalidates app A's focus token");
    assert!(clock.is_current(g2));
}

#[test]
fn focus_intent_clock_is_thread_safe_under_concurrent_clicks() {
    let clock = Arc::new(FocusIntentClock::new());
    let mut handles = Vec::new();
    for _ in 0..8 {
        let c = Arc::clone(&clock);
        handles.push(std::thread::spawn(move || {
            let mut prev = 0u64;
            for _ in 0..500 {
                let next = c.next();
                assert!(next > prev);
                prev = next;
            }
        }));
    }
    for h in handles {
        h.join().expect("thread join");
    }
    assert_eq!(clock.current(), 8 * 500);
    assert!(clock.is_current(8 * 500));
    assert!(!clock.is_current(8 * 500 - 1));
}

#[test]
fn dock_click_reversal_with_clock_advances_focus_gen_only_when_flipped() {
    let registry = GenieRegistry::new();
    let clock = FocusIntentClock::new();
    let hwnd_a = 0x1001;
    let hwnd_b = 0x1002;

    // Idle HWND does not advance the focus clock.
    let idle = resolve_dock_click_genie_intent_with_clock(
        &registry,
        &[hwnd_a],
        MIN_MS,
        UNMIN_MS,
        None,
        &clock,
    );
    assert_eq!(idle, GenieClickIntent::Idle);
    assert_eq!(clock.current(), 0);

    // A starts minimizing (token 1); B starts restoring (token 2).
    let _g_a_min = clock.next();
    assert!(registry.begin_session(hwnd_a, GenieTarget::Minimized, 0.0, MIN_MS));
    let g_b_res = clock.next();
    assert!(registry.begin_session(hwnd_b, GenieTarget::Restored, 1.0, UNMIN_MS));
    assert!(clock.is_current(g_b_res));

    // Mid-flight, user clicks A again -> reverses A toward Restored and advances focus clock to 3.
    let intent = resolve_dock_click_genie_intent_with_clock(
        &registry,
        &[hwnd_a],
        MIN_MS,
        UNMIN_MS,
        None,
        &clock,
    );
    assert!(matches!(intent, GenieClickIntent::Reversed(f) if f.new_target == GenieTarget::Restored));
    let g_a_rev = clock.current();
    assert_eq!(g_a_rev, 3);
    assert!(!clock.is_current(g_b_res), "B's restore token is now superseded");
    assert_eq!(
        registry.take_focus_gen_override(hwnd_a),
        Some(g_a_rev),
        "A's FSM carries the updated focus generation for the actor to pick up"
    );
    assert_eq!(registry.take_focus_gen_override(hwnd_a), None);
    assert_eq!(registry.take_focus_gen_override(hwnd_b), None);
}

#[test]
fn pre_minimize_snapshot_validator_accepts_healthy_and_rejects_stub_or_dead() {
    let healthy = crate::genie_hook::WindowBgraSnapshot {
        bgra: vec![180u8; 64 * 64 * 4],
        width: 64,
        height: 64,
        x_px: 100,
        y_px: 80,
        w_px: 1024,
        h_px: 720,
        pid: 123,
        is_maximized: false,
        seq: 1,
        normal_rect_px: None,
    };
    assert_eq!(
        evaluate_pre_minimize_snapshot(&healthy),
        SnapshotVerdict::Accept
    );

    let stub = crate::genie_hook::WindowBgraSnapshot {
        w_px: 160,
        h_px: 28,
        ..healthy.clone()
    };
    assert_eq!(
        evaluate_pre_minimize_snapshot(&stub),
        SnapshotVerdict::RejectStubSize
    );

    let dead = crate::genie_hook::WindowBgraSnapshot {
        bgra: vec![0u8; 64 * 64 * 4],
        ..healthy
    };
    assert_eq!(
        evaluate_pre_minimize_snapshot(&dead),
        SnapshotVerdict::RejectDeadPixels
    );
}
