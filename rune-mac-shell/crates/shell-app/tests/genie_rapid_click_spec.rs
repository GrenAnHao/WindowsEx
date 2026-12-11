//! Rapid-click Genie regression specification (single authoritative `GenieWindowFsm`).
//!
//! 1. **Mid-flight reversal continuity** — a Dock click while the sheet is animing reverses the
//!    target in place: `u` and the current speed are preserved, the generation is bumped, and the
//!    next frame moves the right way (`|next_u - u| < 0.08`, never a snap to 0.0 / 1.0). The old
//!    pipeline replayed an independent minimize from `u = 0.0` because it blind-queried the
//!    already-flipped `IsIconic`.
//! 2. **Black frame + top-left white stub rejection** — a `800x900` all-black frame whose only lit
//!    pixels are the `(0..160, 0..28)` minimized titlebar stub never overwrites the previous valid
//!    cached texture.
//! 3. **Generation tokens** — the deferred `SC_MINIMIZE` finalize armed by the first click
//!    (`gen = 1`) is completely ignored once the second click (`gen = 2`) reversed the session.

#[allow(dead_code)]
#[path = "../src/apps_launcher.rs"]
mod apps_launcher;
#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_win32::{
    DOCK_CLICK_BOUNCE_FILTER_MS, GENIE_SETTLE_EPS_U, GenieClickBounceFilter, GenieClickIntent,
    GenieCloakPath, GenieDeferredCommand, GenieHandoffFlags, GenieHandoffPlanner, GeniePhase,
    GenieRegistry, GenieSnapshotCache, GenieTarget, GenieTick, GenieWin32Command, GenieWindowFsm,
    SnapshotVerdict, WindowBgraSnapshot, WindowSnapshotProbe, evaluate_window_snapshot,
    resolve_dock_click_genie_intent, window_snapshot_body_is_dead,
};
use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::core::w;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, IsIconic, SW_SHOWNOACTIVATE, ShowWindow, WINDOW_EX_STYLE,
    WS_OVERLAPPEDWINDOW,
};

use genie_actor::store_gated_pre_capture;

const MIN_MS: Duration = Duration::from_millis(495);
const UNMIN_MS: Duration = Duration::from_millis(497);
const FRAME: f32 = 1.0 / 60.0;
const FORWARD_SPEED_MIN: f32 = 1.0 / 0.495;
const FORWARD_SPEED_UNMIN: f32 = 1.0 / 0.497;
const SLOT: (f64, f64, f64, f64) = (1200.0, 1040.0, 64.0, 64.0);
const HWND_A: isize = 0x1000_0001;

// ---------------------------------------------------------------------------
// Frame-by-frame session driver (mirrors the GPU actor: registry.tick -> planner.on_tick)
// ---------------------------------------------------------------------------

struct SimulatedSession {
    registry: Arc<GenieRegistry>,
    hwnd: isize,
    planner: GenieHandoffPlanner,
    log: Vec<GenieWin32Command>,
    frames: Vec<f32>,
    converged: bool,
}

impl SimulatedSession {
    fn start(path: GenieCloakPath, is_iconic: bool, target: GenieTarget, hwnd: isize) -> Self {
        let registry = Arc::new(GenieRegistry::new());
        let origin = target.origin_u();
        registry.begin_session(
            hwnd,
            target,
            origin,
            if target == GenieTarget::Minimized { MIN_MS } else { UNMIN_MS },
        );
        let generation = registry.peek(hwnd).generation().expect("live session");
        let mut planner = GenieHandoffPlanner::new(path, is_iconic, generation, target);
        let mut log = planner.on_session_start();
        log.extend(planner.on_after_frame0(target, origin));
        Self {
            registry,
            hwnd,
            planner,
            log,
            frames: Vec::new(),
            converged: false,
        }
    }

    /// Overwrites the in-flight state exactly as the actor would observe it mid-animation.
    fn teleport(&mut self, u: f32, velocity: f32) {
        let target = self.current_target();
        let duration = if target == GenieTarget::Minimized { MIN_MS } else { UNMIN_MS };
        self.registry.with(self.hwnd, |f| {
            *f = GenieWindowFsm::animating(target, u, velocity, duration);
        });
    }

    fn current_target(&self) -> GenieTarget {
        self.registry.peek(self.hwnd).target().expect("animating")
    }

    fn u(&self) -> f32 {
        self.registry.peek(self.hwnd).u().unwrap_or(0.0)
    }

    /// Dock icon click: resolved against the FSM before any Win32 probe.
    fn click(&mut self) -> GenieClickIntent {
        resolve_dock_click_genie_intent(&self.registry, &[self.hwnd], MIN_MS, UNMIN_MS, Some(SLOT))
    }

    fn step(&mut self) -> GenieTick {
        let prev = self.registry.peek(self.hwnd);
        let tick = self.registry.tick(self.hwnd, FRAME);
        self.log.extend(self.planner.on_tick(&tick, prev));
        self.frames.push(tick.u);
        self.converged = tick.converged;
        tick
    }

    fn run_until_converged(&mut self) {
        let mut guard = 0;
        while !self.converged {
            self.step();
            guard += 1;
            assert!(guard < 2_000, "session did not converge");
        }
    }

    fn sc_minimize_count(&self) -> usize {
        self.log.iter().filter(|c| c.may_minimize()).count()
    }

    /// Explicit mid-flight SC_RESTORE commits (the convergence `*`SettleRestored` commands only
    /// restore if the window is still iconic, which the planner flags exclude here).
    fn commit_restore_count(&self) -> usize {
        self.log
            .iter()
            .filter(|c| **c == GenieWin32Command::CommitRestore)
            .count()
    }

    fn hold_restore_count(&self) -> usize {
        self.log
            .iter()
            .filter(|c| **c == GenieWin32Command::PathBSettleRestored)
            .count()
    }
}

fn assert_smooth_reversal(frames: &[f32], reversal_index: usize, u_at_reversal: f32, toward: f32) {
    // frames[reversal_index] is the FIRST integrated frame after the click.
    let next = frames[reversal_index];
    assert!(
        (next - u_at_reversal).abs() < 0.08,
        "next frame must stay within 0.08 of the reversal point: {u_at_reversal} -> {next}"
    );
    let dir = (toward - u_at_reversal).signum();
    assert!(
        (next - u_at_reversal) * dir > 0.0,
        "next frame must move toward the new target: {u_at_reversal} -> {next}"
    );
    for &u in &frames[reversal_index + 1..frames.len() - 1] {
        assert!(
            (u - GENIE_SETTLE_EPS_U).abs() > 1e-6 && (u - 1.0).abs() > 1e-6,
            "never snaps to 0.0 or 1.0 mid-flight: {u}"
        );
    }
}

// ---------------------------------------------------------------------------
// 1. Mid-flight reversal continuity
// ---------------------------------------------------------------------------

#[test]
fn rapid_click_minimize_reversed_at_062_shrinks_back_smoothly_without_full_size_flash() {
    // Scenario: minimize started at u = 0.0 (gen = 1); 150 ms in (u = 0.62) the user clicks again.
    let mut s = SimulatedSession::start(GenieCloakPath::LayeredAlpha, false, GenieTarget::Minimized, HWND_A);
    assert_eq!(s.log, vec![GenieWin32Command::CloakWindow]);
    s.teleport(0.62, FORWARD_SPEED_MIN);
    let frames_before = s.frames.len();
    let intent = s.click();
    let GenieClickIntent::Reversed(flip) = intent else {
        panic!("a live Animating session must reverse in place, got {intent:?}")
    };
    assert_eq!(flip.new_target, GenieTarget::Restored);
    assert_eq!(flip.generation, 2, "reversal bumps the generation");
    assert!((flip.u - 0.62).abs() < 1e-6, "u preserved exactly");
    assert!((flip.speed - FORWARD_SPEED_MIN).abs() < 1e-4, "speed preserved");
    assert!(flip.velocity < 0.0, "re-aimed toward Restored(0.0)");
    assert_eq!(s.registry.take_dock_slot_override(HWND_A), Some(SLOT));

    s.run_until_converged();
    assert_smooth_reversal(&s.frames, frames_before, 0.62, 0.0);
    assert_eq!(s.u(), 0.0, "settles at Restored(0.0)");
    assert_eq!(s.log, vec![GenieWin32Command::CloakWindow, GenieWin32Command::PathASettleRestored]);
    assert_eq!(s.sc_minimize_count(), 0, "the window was never minimized: nothing to replay from u = 0");
    assert_eq!(s.planner.generation(), 2);
    assert_eq!(s.registry.peek(HWND_A).generation(), Some(2));
}

#[test]
fn rapid_click_restore_reversed_at_086_sucks_back_to_dock_even_if_is_iconic_already_false() {
    // Scenario: restore started at u = 1.0 (gen = 1); 120 ms in (u = 0.86, only 12 % out of the
    // Dock) the user clicks again. The external IsIconic may already be false (old pipeline posted
    // SC_RESTORE at Frame 0); the FSM never consults it.
    for path in [GenieCloakPath::LayeredAlpha, GenieCloakPath::Uncloakable] {
        for is_iconic_now in [true, false] {
            let mut s = SimulatedSession::start(path, true, GenieTarget::Restored, HWND_A);
            s.teleport(0.86, -FORWARD_SPEED_UNMIN);
            // Simulate "SC_RESTORE already posted": the planner believes the window is restored.
            if !is_iconic_now {
                s.planner.set_iconic(false);
                s.planner.set_restore_committed(true);
            }
            let frames_before = s.frames.len();
            let intent = s.click();
            let GenieClickIntent::Reversed(flip) = intent else {
                panic!("must reverse, got {intent:?}")
            };
            assert_eq!(flip.new_target, GenieTarget::Minimized);
            assert_eq!(flip.generation, 2);
            assert!((flip.u - 0.86).abs() < 1e-6);

            s.run_until_converged();
            assert_smooth_reversal(&s.frames, frames_before, 0.86, 1.0);
            assert_eq!(s.u(), 1.0, "sucks back into the Dock instead of replaying from u = 0.0");
            let settle = if path == GenieCloakPath::LayeredAlpha {
                GenieWin32Command::PathASettleMinimized
            } else {
                GenieWin32Command::PathBSettleMinimized
            };
            assert_eq!(s.log.last().copied(), Some(settle), "{path:?}/{is_iconic_now}");
            assert_eq!(s.commit_restore_count(), 0, "no SC_RESTORE is ever posted for a reversed restore");
            // Window stayed iconic -> the settle minimize is a controller no-op; otherwise the
            // controller posts exactly one SC_MINIMIZE at convergence (never mid-flight).
            assert!(s.planner.flags().is_iconic);
            assert!(s.sc_minimize_count() <= 1);
            // Visual bound: 12 % snap-back lands within 5 frames @ 60 Hz.
            let tail = &s.frames[frames_before + 1..];
            let frames_to_99 = tail
                .iter()
                .position(|&u| u >= 0.86 + 0.14 * 0.99)
                .expect("visually settles")
                + 1;
            assert!(frames_to_99 <= 5, "{frames_to_99} frames");
        }
    }
}

#[test]
fn rapid_click_double_reversal_round_trip_keeps_position_and_speed_continuous() {
    let mut s = SimulatedSession::start(GenieCloakPath::LayeredAlpha, true, GenieTarget::Restored, HWND_A);
    s.teleport(0.86, -FORWARD_SPEED_UNMIN);
    assert!(matches!(s.click(), GenieClickIntent::Reversed(f) if f.new_target == GenieTarget::Minimized));
    for _ in 0..4 {
        s.step();
    }
    let u_mid = s.u();
    assert!(u_mid > 0.86 && u_mid < 1.0);
    let GenieClickIntent::Reversed(second) = s.click() else { panic!("second reversal") };
    assert_eq!(second.new_target, GenieTarget::Restored);
    assert_eq!(second.generation, 3);
    assert!((second.u - u_mid).abs() < 1e-6);
    let t = s.step();
    assert!(t.u < u_mid, "third leg heads back out of the Dock from the exact u: {u_mid} -> {}", t.u);
    assert!((t.u - u_mid).abs() < 0.08);
    s.run_until_converged();
    assert_eq!(s.log.last().copied(), Some(GenieWin32Command::PathASettleRestored));
    assert_eq!(s.commit_restore_count(), 1, "exactly one SC_RESTORE across the whole round trip");
    assert_eq!(s.sc_minimize_count(), 0);
}

#[test]
fn bounce_filter_drops_sub_45ms_double_clicks_before_they_reach_the_fsm() {
    let mut filter = GenieClickBounceFilter::new();
    let t0 = Instant::now();
    assert!(filter.accept("app.a", t0));
    assert!(!filter.accept("app.a", t0 + Duration::from_millis(DOCK_CLICK_BOUNCE_FILTER_MS - 1)));
    assert!(filter.accept("app.a", t0 + Duration::from_millis(DOCK_CLICK_BOUNCE_FILTER_MS)));
    assert!(filter.accept("app.b", t0 + Duration::from_millis(1)), "per-key");

    // The Dock click handler returns early for a bounced click, so the FSM is never touched.
    let registry = GenieRegistry::new();
    registry.begin_session(HWND_A, GenieTarget::Minimized, 0.0, MIN_MS);
    let before = registry.peek(HWND_A);
    let bounced = !filter.accept("app.a", t0 + Duration::from_millis(DOCK_CLICK_BOUNCE_FILTER_MS + 10));
    assert!(bounced);
    assert_eq!(registry.peek(HWND_A), before, "a bounce-filtered click never reverses the session");
    // A genuine second click (>= 45 ms later) reverses exactly once.
    assert!(filter.accept("app.a", t0 + Duration::from_millis(2 * DOCK_CLICK_BOUNCE_FILTER_MS)));
    assert!(matches!(
        resolve_dock_click_genie_intent(&registry, &[HWND_A], MIN_MS, UNMIN_MS, None),
        GenieClickIntent::Reversed(_)
    ));
    assert_ne!(registry.peek(HWND_A), before);
}

// ---------------------------------------------------------------------------
// 2. Black frame + top-left white stub rejection keeps the previous valid texture
// ---------------------------------------------------------------------------

fn make_snapshot(w: u32, h: u32, fill: [u8; 4]) -> WindowBgraSnapshot {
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
        pid: std::process::id(),
        is_maximized: false,
        seq: 1,
        normal_rect_px: None,
    }
}

/// Creates an off-screen real top-level window so live IsIconic / DWMWA_EXTENDED_FRAME_BOUNDS
/// probes behave exactly as in production (never iconic, real-sized frame).
struct LiveWindowGuard(HWND);

impl LiveWindowGuard {
    fn create(w: i32, h: i32) -> Self {
        let hinstance = unsafe { GetModuleHandleW(None) }.expect("hinstance");
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("rune-genie-rapid-click-spec"),
                WS_OVERLAPPEDWINDOW,
                -20_000,
                -20_000,
                w,
                h,
                None,
                None,
                Some(HINSTANCE(hinstance.0)),
                None,
            )
        }
        .expect("CreateWindowExW");
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Self(hwnd)
    }
}

impl Drop for LiveWindowGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

#[test]
fn black_frame_with_top_left_white_stub_is_rejected_and_previous_cache_texture_survives() {
    // 800x900 all black; only (0..160, 0..28) is pure white (minimized titlebar stub on black).
    let mut bad = make_snapshot(800, 900, [0, 0, 0, 255]);
    for y in 0..28usize {
        for x in 0..160usize {
            let i = (y * 800 + x) * 4;
            bad.bgra[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    let probe = WindowSnapshotProbe::healthy(800, 900);
    assert_eq!(
        evaluate_window_snapshot(&probe, &bad, Instant::now()),
        SnapshotVerdict::RejectDeadPixels
    );
    assert!(window_snapshot_body_is_dead(800, 900, 800, &bad.bgra));

    // Cache preservation through the real actor write path against a live window.
    let window = LiveWindowGuard::create(800, 600);
    let hwnd = window.0 .0 as isize;
    assert!(!unsafe { IsIconic(window.0) }.as_bool());
    let cache = Arc::new(Mutex::new(GenieSnapshotCache::new(8, 16 * 1024 * 1024, None)));
    let registry = GenieRegistry::new();

    let good = make_snapshot(800, 600, [12, 200, 230, 255]);
    assert!(store_gated_pre_capture(&cache, &registry, hwnd, good.clone()), "healthy frame is stored");
    let before = cache.lock().unwrap().peek_ram(hwnd).expect("cached");
    assert_eq!(before.bgra[0..4], [12, 200, 230, 255]);

    let mut stale = bad.clone();
    stale.w_px = 800;
    stale.h_px = 600;
    assert!(!store_gated_pre_capture(&cache, &registry, hwnd, stale), "black + stub frame is dropped");
    let after = cache.lock().unwrap().peek_ram(hwnd).expect("previous texture kept");
    assert_eq!(after.bgra, before.bgra, "previous valid texture is not overwritten");

    // Gate 2: a frame captured < 220 ms after SC_RESTORE (hold not complete) is rejected too.
    let mut lockout = WindowSnapshotProbe::healthy(800, 600);
    lockout.sc_restore_sent_at = Some(Instant::now() - Duration::from_millis(100));
    lockout.hold_complete = false;
    assert_eq!(
        evaluate_window_snapshot(&lockout, &good, Instant::now()),
        SnapshotVerdict::RejectRestoreLockout
    );
    // Gate 1: the 160x28 minimized stub size is rejected before any pixel is inspected.
    let mut stub = good.clone();
    stub.w_px = 160;
    stub.h_px = 28;
    assert_eq!(
        evaluate_window_snapshot(&WindowSnapshotProbe::healthy(160, 28), &stub, Instant::now()),
        SnapshotVerdict::RejectStubSize
    );
}

// ---------------------------------------------------------------------------
// 3. Generation tokens: stale finalize short-circuits
// ---------------------------------------------------------------------------

#[test]
fn stale_generation_finalize_from_first_minimize_is_ignored_after_second_click() {
    // First click at t = 0: minimize from u = 0.0 arms gen = 1 with a deferred SC_MINIMIZE.
    let mut s = SimulatedSession::start(GenieCloakPath::LayeredAlpha, false, GenieTarget::Minimized, HWND_A);
    assert_eq!(
        s.planner.deferred(),
        Some(GenieDeferredCommand::new(1, GenieWin32Command::PathASettleMinimized))
    );
    for _ in 0..9 {
        let t = s.step(); // 9 frames = 150 ms
        assert!(!t.converged);
    }
    let u_at_click = s.u();
    assert!(
        u_at_click > 0.05 && u_at_click < 0.25,
        "Apple ease-in minimize leg at 150 ms: {u_at_click}"
    );
    assert!(s.log.iter().all(|c| !c.may_minimize()), "nothing fires mid-flight");

    // Second click at t = 150 ms reverses the session -> gen = 2.
    let GenieClickIntent::Reversed(flip) = s.click() else { panic!("reversal") };
    assert_eq!(flip.generation, 2);
    let stale = GenieDeferredCommand::new(1, GenieWin32Command::PathASettleMinimized);
    assert!(stale.is_stale(2));
    assert_eq!(stale.resolve(2), None, "gen = 1 deferred SC_MINIMIZE is completely ignored");
    let now = Instant::now();
    assert!(!s.registry.settle_if_unchanged(HWND_A, 1, now), "a gen = 1 finalizer cannot settle the session");
    // The next actor tick re-arms the deferred finalize for gen = 2.
    let t = s.step();
    assert!(!t.converged);
    assert_eq!(
        s.planner.deferred(),
        Some(GenieDeferredCommand::new(2, GenieWin32Command::PathASettleRestored)),
        "re-armed for the new generation"
    );

    s.run_until_converged();
    assert_eq!(s.u(), 0.0);
    assert_eq!(s.log, vec![GenieWin32Command::CloakWindow, GenieWin32Command::PathASettleRestored]);
    assert_eq!(s.sc_minimize_count(), 0, "SC_MINIMIZE never fires for the reversed session");
    assert_eq!(s.planner.generation(), 2);
    assert!(s.registry.settle_if_unchanged(HWND_A, 2, now), "the current generation settles exactly once");
    assert!(!s.registry.is_active(HWND_A));
}

#[test]
fn path_b_cancelled_hold_minimizes_primary_once_then_settles_minimized() {
    // WeChat-style (UpdateLayeredWindow) restore converges at u = 0 under the opaque cover, then
    // the user clicks during HandoffHold ("expanded in the foreground" -> collapse).
    let mut s = SimulatedSession::start(GenieCloakPath::Uncloakable, true, GenieTarget::Restored, HWND_A);
    s.run_until_converged();
    assert_eq!(s.log, vec![GenieWin32Command::PathBSettleRestored]);
    assert!(s.registry.enter_hold(HWND_A), "enters HandoffHold at u = 0");
    assert_eq!(s.registry.peek(HWND_A), GeniePhase::HandoffHold { generation: 1, elapsed_ms: 0 });

    let GenieClickIntent::HoldCancelled(flip) = s.click() else { panic!("hold cancel") };
    assert_eq!(flip.generation, 2);
    assert_eq!(flip.u, 0.0);
    assert_eq!(flip.speed, 0.0);
    assert_eq!(flip.new_target, GenieTarget::Minimized);
    assert_eq!(
        s.registry.peek(HWND_A),
        GeniePhase::Animating {
            target: GenieTarget::Minimized,
            u: 0.0,
            velocity: 0.0,
            generation: 2
        }
    );
    let prev = GeniePhase::HandoffHold { generation: 1, elapsed_ms: 0 };
    let t = s.registry.tick(HWND_A, FRAME);
    let commands = s.planner.on_tick(&t, prev);
    assert_eq!(
        commands,
        vec![GenieWin32Command::MinimizePrimaryLeavingHold],
        "the real window vanishes under the cover before the sheet shrinks"
    );
    s.log.extend(commands);
    assert!(s.planner.flags().is_iconic);
    s.converged = false;
    s.run_until_converged();
    assert_eq!(s.u(), 1.0);
    assert_eq!(s.log.last().copied(), Some(GenieWin32Command::PathBSettleMinimized));
    assert_eq!(s.hold_restore_count(), 1, "exactly one SC_RESTORE (under the hold cover)");
    assert_eq!(
        s.log.iter().filter(|c| matches!(c, GenieWin32Command::MinimizePrimaryLeavingHold | GenieWin32Command::MinimizePrimaryNow)).count(),
        1,
        "exactly one SC_MINIMIZE to the primary"
    );
    assert_eq!(s.planner.flags(), GenieHandoffFlags { is_iconic: true, restore_committed: false });
}

#[test]
fn path_a_restore_commit_threshold_defers_sc_restore_until_u_035() {
    let mut s = SimulatedSession::start(GenieCloakPath::LayeredAlpha, true, GenieTarget::Restored, HWND_A);
    let mut commit_frame = None;
    let mut guard = 0;
    while !s.converged {
        let before = s.commit_restore_count();
        let t = s.step();
        if s.commit_restore_count() > before {
            commit_frame = Some((guard, t.u));
            assert!(t.u <= 0.35 + 1e-6, "commit only once u <= 0.35, got {}", t.u);
        }
        guard += 1;
        assert!(guard < 2_000);
    }
    let (frame, u) = commit_frame.expect("CommitRestore fires once");
    assert!(
        frame >= 8,
        "early reversals (before ~{} ms) never wake the window",
        frame * 16
    );
    assert_eq!(s.log, vec![GenieWin32Command::CloakWindow, GenieWin32Command::CommitRestore, GenieWin32Command::PathASettleRestored]);
    assert!(u > 0.15, "commit happens near the threshold: {u}");
}

#[test]
fn genie_fsm_and_compositor_asymmetric_curves_stay_identical() {
    for step in 0..=40 {
        let t = step as f64 / 40.0;
        let (fsm_min, _) = shell_win32::genie_forward_curve(GenieTarget::Minimized, t as f32);
        let comp_min = shell_compositor::genie::eval_genie_asymmetric_bezier(t, false);
        assert!(
            (f64::from(fsm_min) - comp_min).abs() < 1e-4,
            "minimize Bezier mismatch at t={t}: fsm={fsm_min} vs compositor={comp_min}"
        );

        let (fsm_res, _) = shell_win32::genie_forward_curve(GenieTarget::Restored, t as f32);
        let comp_res = shell_compositor::genie::eval_genie_asymmetric_bezier(t, true);
        assert!(
            (f64::from(fsm_res) - comp_res).abs() < 1e-4,
            "restore Bezier mismatch at t={t}: fsm={fsm_res} vs compositor={comp_res}"
        );
    }
}

#[test]
fn visible_minimize_never_cloaks_or_minimizes_before_frame0_is_on_screen() {
    let mut planner_a =
        GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, false, 1, GenieTarget::Minimized);
    assert!(
        planner_a.on_session_start().is_empty(),
        "Path A minimize must keep real window visible until Frame 0 overlay is presented and flushed"
    );
    assert_eq!(
        planner_a.on_after_frame0(GenieTarget::Minimized, 0.0),
        vec![GenieWin32Command::CloakWindow]
    );

    let mut planner_b =
        GenieHandoffPlanner::new(GenieCloakPath::Uncloakable, false, 1, GenieTarget::Minimized);
    assert!(planner_b.on_session_start().is_empty());
    assert_eq!(
        planner_b.on_after_frame0(GenieTarget::Minimized, 0.0),
        vec![GenieWin32Command::MinimizePrimaryNow]
    );

    // Restoring an already-iconic window CAN cloak cleanly before Frame 0 with zero desktop flash.
    let mut restore_a =
        GenieHandoffPlanner::new(GenieCloakPath::LayeredAlpha, true, 1, GenieTarget::Restored);
    assert_eq!(restore_a.on_session_start(), vec![GenieWin32Command::CloakWindow]);
}

// ---------------------------------------------------------------------------
// 4. Multi-window concurrent switching & focus-generation anti-stealing spec
// ---------------------------------------------------------------------------

#[test]
fn concurrent_two_window_registry_and_focus_clock_prevent_stale_focus_steal() {
    let registry = GenieRegistry::new();
    let clock = shell_win32::FocusIntentClock::new();
    let hwnd_a: isize = 0x2000_0001;
    let hwnd_b: isize = 0x2000_0002;

    // 1) User clicks Dock icon A (minimized) -> A starts restoring with focus_gen = 1.
    let gen_a = clock.next();
    assert!(registry.begin_session(hwnd_a, GenieTarget::Restored, 1.0, UNMIN_MS));
    assert!(clock.is_current(gen_a));

    // Advance A by 4 frames (~66 ms).
    for _ in 0..4 {
        let t = registry.tick(hwnd_a, FRAME);
        assert!(!t.converged);
    }

    // 2) Before A finishes, user clicks Dock icon B (minimized) -> focus_gen advances to 2,
    //    and B opens concurrently while A stays animating in the same registry.
    let gen_b = clock.next();
    assert!(registry.begin_session(hwnd_b, GenieTarget::Restored, 1.0, UNMIN_MS));
    assert_eq!(registry.active_hwnds().len(), 2);
    assert!(
        !clock.is_current(gen_a),
        "clicking B immediately supersedes A's focus token so A will NOT steal focus on handoff"
    );
    assert!(clock.is_current(gen_b));

    // 3) Both A and B tick concurrently on the shared frame loop; A converges first.
    let mut a_settled = false;
    let mut b_settled = false;
    for _ in 0..120 {
        if !a_settled {
            let ta = registry.tick(hwnd_a, FRAME);
            if ta.converged {
                assert!(!clock.is_current(gen_a), "A settles without claiming focus");
                assert!(registry.settle_if_unchanged(hwnd_a, ta.generation, Instant::now()));
                a_settled = true;
            }
        }
        if !b_settled {
            let tb = registry.tick(hwnd_b, FRAME);
            if tb.converged {
                assert!(clock.is_current(gen_b), "B settles WITH foreground focus");
                assert!(registry.settle_if_unchanged(hwnd_b, tb.generation, Instant::now()));
                b_settled = true;
            }
        }
        if a_settled && b_settled {
            break;
        }
    }
    assert!(a_settled && b_settled);
    assert!(registry.active_hwnds().is_empty());
}

#[test]
fn reversing_window_a_mid_flight_claims_focus_gen_without_touching_concurrent_window_b() {
    let registry = GenieRegistry::new();
    let clock = shell_win32::FocusIntentClock::new();
    let hwnd_a: isize = 0x3000_0001;
    let hwnd_b: isize = 0x3000_0002;

    // A minimizes (gen 1) and B restores (gen 2) concurrently.
    let _gen_a_min = clock.next();
    assert!(registry.begin_session(hwnd_a, GenieTarget::Minimized, 0.0, MIN_MS));
    let gen_b_res = clock.next();
    assert!(registry.begin_session(hwnd_b, GenieTarget::Restored, 1.0, UNMIN_MS));

    for _ in 0..5 {
        registry.tick(hwnd_a, FRAME);
        registry.tick(hwnd_b, FRAME);
    }
    let b_phase_before = registry.peek(hwnd_b);

    // User clicks A again mid-flight -> A reverses toward Restored, clock advances to 3,
    // B's FSM state is untouched, and B's focus_gen is superseded.
    let intent = shell_win32::resolve_dock_click_genie_intent_with_clock(
        &registry,
        &[hwnd_a],
        MIN_MS,
        UNMIN_MS,
        Some(SLOT),
        &clock,
    );
    assert!(matches!(intent, GenieClickIntent::Reversed(f) if f.new_target == GenieTarget::Restored));
    assert_eq!(registry.peek(hwnd_b), b_phase_before, "reversing A never perturbs concurrent B");
    assert!(!clock.is_current(gen_b_res), "B's focus_gen is superseded by A's reversal click");
    let a_override = registry
        .take_focus_gen_override(hwnd_a)
        .expect("A carries updated focus_gen");
    assert!(clock.is_current(a_override));
}
