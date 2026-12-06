use super::*;
use shell_compositor::{HandoffPhase, HandoffReleaseReason};
use shell_win32::{
    CLOAK_LAYERED_ALPHA, LWA_ALPHA_FLAG, LayeredCloakLedger, LayeredWindowOps, MinAnimateOps,
    MinAnimateState, SavedLayeredAttributes, WS_EX_LAYERED_BIT,
};

// -----------------------------------------------------------------------
// Deterministic Mock Win32 Ops for Dual-Path & Safety Guard Integration Tests
// -----------------------------------------------------------------------

#[derive(Debug, Clone)]
struct MockLayeredWindow {
    alive: bool,
    ex_style: isize,
    layered_attrs: Option<SavedLayeredAttributes>,
    fail_set_ex_style: bool,
    fail_set_layered: bool,
}

impl MockLayeredWindow {
    fn normal(ex_style: isize) -> Self {
        Self {
            alive: true,
            ex_style,
            layered_attrs: None,
            fail_set_ex_style: false,
            fail_set_layered: false,
        }
    }

    fn update_layered(extra_ex_style: isize) -> Self {
        Self {
            alive: true,
            ex_style: extra_ex_style | WS_EX_LAYERED_BIT,
            // UpdateLayeredWindow (e.g. WeChat): WS_EX_LAYERED is set, yet
            // GetLayeredWindowAttributes returns FALSE/None.
            layered_attrs: None,
            fail_set_ex_style: false,
            fail_set_layered: false,
        }
    }

    fn uipi_fail_set_layered(ex_style: isize) -> Self {
        Self {
            alive: true,
            ex_style,
            layered_attrs: None,
            fail_set_ex_style: false,
            fail_set_layered: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MockLayeredCall {
    GetExStyle(isize),
    SetExStyle(isize, isize),
    GetLayered(isize),
    SetLayered(isize, u32, u8, u32),
}

#[derive(Default)]
struct MockLayeredOps {
    windows: Mutex<HashMap<isize, MockLayeredWindow>>,
    calls: Mutex<Vec<MockLayeredCall>>,
}

impl MockLayeredOps {
    fn with_windows(entries: impl IntoIterator<Item = (isize, MockLayeredWindow)>) -> Self {
        Self {
            windows: Mutex::new(entries.into_iter().collect()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn ex_style(&self, hwnd: isize) -> Option<isize> {
        self.windows
            .lock()
            .unwrap()
            .get(&hwnd)
            .map(|w| w.ex_style)
    }

    fn layered_attrs(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
        self.windows
            .lock()
            .unwrap()
            .get(&hwnd)
            .and_then(|w| w.layered_attrs)
    }

    fn set_layered_call_count(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| matches!(c, MockLayeredCall::SetLayered(..)))
            .count()
    }

    fn set_ex_style_call_count(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| matches!(c, MockLayeredCall::SetExStyle(..)))
            .count()
    }

    fn set_ex_style_history(&self, hwnd: isize) -> Vec<isize> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match *c {
                MockLayeredCall::SetExStyle(h, style) if h == hwnd => Some(style),
                _ => None,
            })
            .collect()
    }

    fn calls(&self) -> Vec<MockLayeredCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl LayeredWindowOps for MockLayeredOps {
    fn is_window(&self, hwnd: isize) -> bool {
        self.windows
            .lock()
            .unwrap()
            .get(&hwnd)
            .is_some_and(|w| w.alive)
    }

    fn get_ex_style(&self, hwnd: isize) -> Option<isize> {
        self.calls.lock().unwrap().push(MockLayeredCall::GetExStyle(hwnd));
        self.windows
            .lock()
            .unwrap()
            .get(&hwnd)
            .filter(|w| w.alive)
            .map(|w| w.ex_style)
    }

    fn set_ex_style(&self, hwnd: isize, ex_style: isize) -> bool {
        self.calls
            .lock()
            .unwrap()
            .push(MockLayeredCall::SetExStyle(hwnd, ex_style));
        let mut map = self.windows.lock().unwrap();
        let Some(win) = map.get_mut(&hwnd).filter(|w| w.alive) else {
            return false;
        };
        if win.fail_set_ex_style {
            return false;
        }
        win.ex_style = ex_style;
        true
    }

    fn get_layered_attributes(&self, hwnd: isize) -> Option<SavedLayeredAttributes> {
        self.calls
            .lock()
            .unwrap()
            .push(MockLayeredCall::GetLayered(hwnd));
        self.windows
            .lock()
            .unwrap()
            .get(&hwnd)
            .filter(|w| w.alive)
            .and_then(|w| w.layered_attrs)
    }

    fn set_layered_attributes(
        &self,
        hwnd: isize,
        color_key: u32,
        alpha: u8,
        flags: u32,
    ) -> bool {
        self.calls.lock().unwrap().push(MockLayeredCall::SetLayered(
            hwnd, color_key, alpha, flags,
        ));
        let mut map = self.windows.lock().unwrap();
        let Some(win) = map.get_mut(&hwnd).filter(|w| w.alive) else {
            return false;
        };
        if win.fail_set_layered {
            return false;
        }
        win.layered_attrs = Some(SavedLayeredAttributes {
            color_key,
            alpha,
            flags,
        });
        true
    }
}

struct MockMinAnimateOps {
    current: Mutex<i32>,
    set_calls: Mutex<Vec<(i32, u32)>>,
}

impl MockMinAnimateOps {
    fn new(initial: i32) -> Self {
        Self {
            current: Mutex::new(initial),
            set_calls: Mutex::new(Vec::new()),
        }
    }

    fn current(&self) -> i32 {
        *self.current.lock().unwrap()
    }

    fn set_calls(&self) -> Vec<(i32, u32)> {
        self.set_calls.lock().unwrap().clone()
    }
}

impl MinAnimateOps for MockMinAnimateOps {
    fn get_min_animate(&self) -> Option<i32> {
        Some(*self.current.lock().unwrap())
    }

    fn set_min_animate(&self, value: i32, update_flags: u32) -> bool {
        self.set_calls.lock().unwrap().push((value, update_flags));
        *self.current.lock().unwrap() = value;
        true
    }
}

// -----------------------------------------------------------------------
// Existing Actor Lifecycle Tests
// -----------------------------------------------------------------------

#[test]
fn genie_overlay_lifecycle_expires_after_idle_timeout_and_resets_on_reuse() {
    let t0 = Instant::now();
    let mut life = GenieOverlayLifecycle::default();
    assert!(life.can_attempt_create(t0));
    assert_eq!(life.idle_deadline(), None);
    assert!(!life.take_expired(t0));

    life.note_used(t0);
    assert_eq!(life.idle_deadline(), Some(t0 + GENIE_OVERLAY_IDLE_TIMEOUT));
    assert!(!life.take_expired(t0 + Duration::from_secs(9)));

    // Reusing refreshes the 10s idle timer from the latest animation end.
    let t_reuse = t0 + Duration::from_secs(8);
    life.note_used(t_reuse);
    assert!(!life.take_expired(t0 + Duration::from_secs(12)));
    assert!(life.take_expired(t_reuse + GENIE_OVERLAY_IDLE_TIMEOUT));
    // Once expired, deadline clears so the actor returns to blocking `rx.recv()` (0 wakeups).
    assert_eq!(life.idle_deadline(), None);
    assert!(!life.take_expired(t_reuse + GENIE_OVERLAY_IDLE_TIMEOUT + Duration::from_secs(1)));
}

#[test]
fn genie_overlay_lifecycle_retries_after_failure_backoff() {
    let t0 = Instant::now();
    let mut life = GenieOverlayLifecycle::default();
    life.note_create_failed(t0);
    assert_eq!(life.idle_deadline(), None);
    assert!(!life.can_attempt_create(t0));
    assert!(!life.can_attempt_create(t0 + Duration::from_secs(29)));
    assert!(life.can_attempt_create(t0 + GENIE_OVERLAY_RETRY_BACKOFF));

    // Succeeding clears retry backoff and arms idle expiry.
    let t_ok = t0 + GENIE_OVERLAY_RETRY_BACKOFF;
    life.note_used(t_ok);
    assert!(life.can_attempt_create(t_ok));
    assert_eq!(life.idle_deadline(), Some(t_ok + GENIE_OVERLAY_IDLE_TIMEOUT));
}

#[test]
fn next_actor_deadline_picks_earliest_and_returns_none_when_idle() {
    let t0 = Instant::now();
    let mut delayed: HashMap<isize, Instant> = HashMap::new();
    assert_eq!(compute_next_actor_deadline(&delayed, None), None);

    let overlay_due = t0 + GENIE_OVERLAY_IDLE_TIMEOUT;
    assert_eq!(
        compute_next_actor_deadline(&delayed, Some(overlay_due)),
        Some(overlay_due)
    );

    let early_capture = t0 + Duration::from_millis(420);
    delayed.insert(0x1001, early_capture);
    assert_eq!(
        compute_next_actor_deadline(&delayed, Some(overlay_due)),
        Some(early_capture)
    );

    delayed.clear();
    delayed.insert(0x1002, overlay_due + Duration::from_secs(5));
    assert_eq!(
        compute_next_actor_deadline(&delayed, Some(overlay_due)),
        Some(overlay_due)
    );
}

#[test]
fn moved_window_recapture_inside_throttle_is_deferred_not_dropped() {
    let t0 = Instant::now();
    let drag_end = t0 + Duration::from_millis(800);
    // Regression: a drag ending 0.8 s after the focus capture was dropped, so the cache kept the
    // old rect and the next Dock restore landed there before jumping to the real window.
    assert_eq!(
        pre_capture_gate(true, Some(t0), drag_end),
        PreCaptureGate::DeferUntil(t0 + PRE_CAPTURE_MOVE_THROTTLE)
    );
    // Plain focus re-captures keep the leading-edge throttle.
    assert_eq!(
        pre_capture_gate(false, Some(t0), drag_end),
        PreCaptureGate::Skip
    );
    assert_eq!(
        pre_capture_gate(true, None, drag_end),
        PreCaptureGate::CaptureNow
    );
    assert_eq!(
        pre_capture_gate(true, Some(t0), t0 + PRE_CAPTURE_MOVE_THROTTLE),
        PreCaptureGate::CaptureNow
    );
    assert_eq!(
        pre_capture_gate(false, Some(t0), t0 + PRE_CAPTURE_THROTTLE),
        PreCaptureGate::CaptureNow
    );
}

#[test]
fn genie_sheet_follows_window_placement_changed_after_capture() {
    // Frame rect (invisible ~7 px border stripped) vs. normal placement (border kept).
    let snap = GenieRect {
        x: 107.0,
        y: 200.0,
        w: 800.0,
        h: 600.0,
    };
    let at_capture = Some((100, 200, 814, 607));

    // Unchanged placement, or no sample (captured maximized / snapped), keeps the cached rect.
    assert_eq!(reanchor_to_placement(snap, at_capture, at_capture), snap);
    assert_eq!(
        reanchor_to_placement(snap, None, Some((400, 260, 814, 607))),
        snap
    );
    assert_eq!(reanchor_to_placement(snap, at_capture, None), snap);

    // Moved and resized after the capture: the sheet lands on the new frame.
    assert_eq!(
        reanchor_to_placement(snap, at_capture, Some((400, 260, 914, 657))),
        GenieRect {
            x: 407.0,
            y: 260.0,
            w: 900.0,
            h: 650.0,
        }
    );
}

// -----------------------------------------------------------------------
// Dual-Path Routing, Path B Zero-Flash HandoffHoldFsm & Safety Guard Tests
// -----------------------------------------------------------------------

#[test]
fn genie_update_layered_window_skips_set_layered_attributes_and_uses_path_b() {
    let hwnd = 0x2001_isize;
    let orig_ex_style = 0x0000_0100 | WS_EX_LAYERED_BIT;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockLayeredWindow::update_layered(0x0000_0100),
    )]));

    // Direct try_cloak must reject UpdateLayeredWindow without mutating anything.
    assert!(
        ledger.try_cloak(hwnd).is_none(),
        "UpdateLayeredWindow (WS_EX_LAYERED set + GetLayeredWindowAttributes None) must not cloak"
    );
    assert_eq!(
        ledger.ops().set_layered_call_count(),
        0,
        "SetLayeredWindowAttributes must NEVER be called on UpdateLayeredWindow"
    );
    assert_eq!(
        ledger.ops().set_ex_style_call_count(),
        0,
        "SetWindowLongPtrW(GWL_EXSTYLE) must NEVER be called on UpdateLayeredWindow"
    );

    // Minimize routing selects Path B (`PathBMinimizeImmediate`).
    let min_path = plan_minimize_with_ledger(&ledger, hwnd, true, false);
    assert_eq!(min_path.strategy(), GenieHandoffStrategy::PathBMinimizeImmediate);

    // Restore routing selects Path B (`PathBRestoreOverlapHold`).
    let restore_plan = plan_restore_with_ledger(&ledger, hwnd, HandoffHoldConfig::default());
    let driver = GenieRestoreDriver::new(restore_plan);
    assert!(driver.is_path_b());
    assert_eq!(
        driver.strategy(),
        GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default())
    );

    // Zero style or layered-attribute mutations across all probes; window style untouched.
    assert_eq!(ledger.ops().set_layered_call_count(), 0);
    assert_eq!(ledger.ops().set_ex_style_call_count(), 0);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    assert_eq!(ledger.active_count(), 0);
}

#[test]
fn genie_uipi_failure_enters_handoff_hold_and_dissolves_after_ready_signal() {
    let hwnd = 0x3001_isize;
    let orig_ex_style = 0x0004_0100_isize;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockLayeredWindow::uipi_fail_set_layered(orig_ex_style),
    )]));

    // UIPI rejects SetLayeredWindowAttributes after WS_EX_LAYERED is added -> must roll back
    // GWL_EXSTYLE cleanly and route restore into Path B `HandoffHoldFsm`.
    let restore_plan = plan_restore_with_ledger(&ledger, hwnd, HandoffHoldConfig::default());
    assert_eq!(
        ledger.ops().set_ex_style_history(hwnd),
        vec![orig_ex_style | WS_EX_LAYERED_BIT, orig_ex_style],
        "GWL_EXSTYLE must be rolled back immediately after SetLayeredWindowAttributes fails"
    );
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    assert_eq!(ledger.active_count(), 0);

    let mut driver = GenieRestoreDriver::new(restore_plan);
    assert!(driver.is_path_b());
    assert_eq!(
        driver.strategy(),
        GenieHandoffStrategy::PathBRestoreOverlapHold(HandoffHoldConfig::default())
    );

    // At t = 1.0 when SW_RESTORE triggers, Genie overlay MUST stay full cover (`opacity == 1.0`,
    // `HandoffPhase::Holding`) — NEVER disappearing early!
    driver.on_t1_restore_triggered();
    let fsm = driver
        .hold_fsm_mut()
        .expect("Path B restore driver must own HandoffHoldFsm");
    assert_eq!(fsm.phase(), HandoffPhase::Holding);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    // Before ready signal / after only 1 DWM flush: must keep holding at `opacity == 1.0`.
    assert_eq!(fsm.on_hold_tick(false, true, 16), HandoffPhase::Holding);
    assert_eq!(fsm.flush_count(), 1);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    // Still before ready signal and below max_hold_ms: still `opacity == 1.0`.
    assert_eq!(fsm.on_hold_tick(false, false, 24), HandoffPhase::Holding);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    // Brand-new WGC frame + DWM composition commit arrive at 28 ms: latched, but the Win11
    // DWM acrylic cover (300 ms) keeps the overlay fully opaque...
    assert_eq!(fsm.on_hold_tick(true, true, 28), HandoffPhase::Holding);
    assert!(fsm.fresh_frame_latched());
    assert_eq!(fsm.on_hold_tick(false, true, 299), HandoffPhase::Holding);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);
    // ...until the cover has elapsed -> transitions to `Dissolving`.
    assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);

    // 2-frame smooth dissolve: `0.5 -> 0.0 -> Complete`.
    let (alpha_frame_1, phase_1) = fsm.advance_dissolve_frame();
    assert!((alpha_frame_1 - 0.5).abs() < 1e-6);
    assert_eq!(phase_1, HandoffPhase::Dissolving);

    let (alpha_frame_2, phase_2) = fsm.advance_dissolve_frame();
    assert!(alpha_frame_2.abs() < 1e-6);
    assert_eq!(phase_2, HandoffPhase::Complete);

    // Further advance stays terminal at `0.0 / Complete`.
    let (alpha_done, phase_done) = fsm.advance_dissolve_frame();
    assert!(alpha_done.abs() < 1e-6);
    assert_eq!(phase_done, HandoffPhase::Complete);
}

#[test]
fn genie_min_animate_and_layered_token_idempotent_normal_and_emergency_restore() {
    let hwnd = 0x4001_isize;
    let orig_ex_style = 0x0000_0100_isize;

    let min_state =
        MinAnimateState::with_idle_exit_grace(MockMinAnimateOps::new(1), Duration::from_millis(10));
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockLayeredWindow::normal(orig_ex_style),
    )]));

    // --- Phase 1: Normal acquire -> cloak -> explicit restore & drop ---
    {
        let guard = min_state.acquire_with_delay(Duration::ZERO);
        assert_eq!(min_state.ops().current(), 0);
        assert!(min_state.is_suppressed());

        let plan = plan_restore_with_ledger(&ledger, hwnd, HandoffHoldConfig::default());
        assert_eq!(plan.strategy(), GenieHandoffStrategy::PathARestoreCloaked);
        let GenieRestorePlan::PathALiveCloaked { cloak_token } = plan else {
            panic!("normal window must route into Path A");
        };
        assert!(ledger.is_cloaked(hwnd));
        assert_eq!(
            ledger.ops().layered_attrs(hwnd),
            Some(SavedLayeredAttributes {
                color_key: 0,
                alpha: CLOAK_LAYERED_ALPHA,
                flags: LWA_ALPHA_FLAG,
            })
        );
        assert_eq!(
            ledger.ops().ex_style(hwnd),
            Some(orig_ex_style | WS_EX_LAYERED_BIT)
        );

        cloak_token.restore();
        drop(guard);
    }

    assert_eq!(min_state.ops().current(), 1);
    assert!(!min_state.is_suppressed());
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    assert_eq!(
        ledger.ops().layered_attrs(hwnd).map(|a| a.alpha),
        Some(255),
        "normal restore must write bAlpha = 255 before clearing WS_EX_LAYERED"
    );
    for &(_, flags) in &min_state.ops().set_calls() {
        assert_eq!(flags, 0, "SPI_SETANIMATION must always pass update_flags == 0");
    }

    // --- Phase 2: Emergency restore invoked TWICE for idempotency while guards live ---
    let guard2 = min_state.acquire_with_delay(Duration::from_millis(60));
    let token2 = ledger.try_cloak(hwnd).expect("second cloak must succeed");
    assert_eq!(min_state.ops().current(), 0);
    assert!(ledger.is_cloaked(hwnd));

    // 1st emergency restore: must immediately restore iMinAnimate = 1, bAlpha = 255, orig GWL_EXSTYLE.
    min_state.emergency_restore();
    ledger.emergency_restore_all();

    assert_eq!(min_state.ops().current(), 1);
    assert!(!min_state.is_suppressed());
    assert!(!min_state.has_pending_restore());
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    assert_eq!(ledger.ops().layered_attrs(hwnd).map(|a| a.alpha), Some(255));

    let min_calls_after_first = min_state.ops().set_calls().len();
    let layered_calls_after_first = ledger.ops().calls().len();

    // 2nd emergency restore + subsequent normal drop of already-recovered tokens must be 100%
    // idempotent no-ops (zero double mutations).
    min_state.emergency_restore();
    ledger.emergency_restore_all();
    drop(token2);
    drop(guard2);

    assert_eq!(min_state.ops().current(), 1);
    assert_eq!(min_state.ops().set_calls().len(), min_calls_after_first);
    assert_eq!(ledger.ops().calls().len(), layered_calls_after_first);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
    for &(_, flags) in &min_state.ops().set_calls() {
        assert_eq!(
            flags, 0,
            "SPI_SETANIMATION must never pass SPIF_SENDCHANGE / SPIF_UPDATEINIFILE"
        );
    }
}

#[test]
fn genie_path_a_normal_window_selects_live_cloaked_minimize_and_restore() {
    let hwnd = 0x5001_isize;
    let orig_ex_style = 0x0000_0300_isize;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockLayeredWindow::normal(orig_ex_style),
    )]));

    let min_path = plan_minimize_with_ledger(&ledger, hwnd, true, false);
    assert_eq!(min_path.strategy(), GenieHandoffStrategy::PathAMinimizeAtEnd);
    let GenieMinimizePath::PathALiveCloaked { cloak_token } = min_path else {
        panic!("normal window minimize must select Path A");
    };
    assert!(ledger.is_cloaked(hwnd));
    cloak_token.restore();
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));

    let restore_driver = GenieRestoreDriver::new(plan_restore_with_ledger(
        &ledger,
        hwnd,
        HandoffHoldConfig::default(),
    ));
    assert!(!restore_driver.is_path_b());
    assert_eq!(
        restore_driver.strategy(),
        GenieHandoffStrategy::PathARestoreCloaked
    );
    let GenieRestorePlan::PathALiveCloaked { cloak_token } = restore_driver.into_plan() else {
        panic!("normal window restore must select Path A");
    };
    assert!(ledger.is_cloaked(hwnd));
    drop(cloak_token);
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
}

#[test]
fn genie_hook_minimize_routes_to_path_b_without_cloaking_or_fresh_wgc() {
    let hwnd = 0x6001_isize;
    let orig_ex_style = 0x0000_0100_isize;
    let ledger = LayeredCloakLedger::new(MockLayeredOps::with_windows([(
        hwnd,
        MockLayeredWindow::normal(orig_ex_style),
    )]));

    // Predicate: only explicit, non-iconic minimizes may enter Path A or attempt 80ms WGC.
    assert!(!minimize_route_allows_live_wgc(false, false));
    assert!(!minimize_route_allows_live_wgc(false, true));
    assert!(!minimize_route_allows_live_wgc(true, true));
    assert!(minimize_route_allows_live_wgc(true, false));

    // OS titlebar `_` / `Win+Down` hook (`is_explicit == false`), even if `IsIconic` is
    // transiently `false`, MUST route directly to Path B without cloaking or mutating styles.
    let hook_path = plan_minimize_with_ledger(&ledger, hwnd, false, false);
    assert_eq!(
        hook_path.strategy(),
        GenieHandoffStrategy::PathBMinimizeImmediate
    );
    assert_eq!(ledger.ops().set_ex_style_call_count(), 0);
    assert_eq!(ledger.ops().set_layered_call_count(), 0);
    assert_eq!(ledger.active_count(), 0);

    // Already-minimized explicit request also bypasses cloaking cleanly.
    let already_min_path = plan_minimize_with_ledger(&ledger, hwnd, true, true);
    assert_eq!(
        already_min_path.strategy(),
        GenieHandoffStrategy::PathBMinimizeImmediate
    );
    assert_eq!(ledger.ops().set_ex_style_call_count(), 0);
    assert_eq!(ledger.ops().set_layered_call_count(), 0);
    assert_eq!(ledger.active_count(), 0);

    // Positive control: explicit non-iconic minimize cloaks and selects Path A.
    let explicit_path = plan_minimize_with_ledger(&ledger, hwnd, true, false);
    assert_eq!(
        explicit_path.strategy(),
        GenieHandoffStrategy::PathAMinimizeAtEnd
    );
    assert!(ledger.is_cloaked(hwnd));
    drop(explicit_path);
    assert_eq!(ledger.active_count(), 0);
    assert_eq!(ledger.ops().ex_style(hwnd), Some(orig_ex_style));
}

#[test]
fn genie_iconic_stub_frames_are_drained_and_rejected_in_path_a_and_path_b() {
    // 1. Lazy WGC start guard never burns its single attempt while `IsIconic`, then allows
    //    exactly one start attempt on the first `!IsIconic` VBlank tick.
    let mut slot = LiveCaptureSlot::default();
    assert!(!slot.should_start_lazy_capture(true));
    assert!(!slot.should_start_lazy_capture(true));
    assert!(slot.should_start_lazy_capture(false));
    assert!(!slot.should_start_lazy_capture(false));

    // 2. Path A live-frame guard: while `is_iconic == true`, a queued `160x28` stub frame MUST
    //    be drained/dropped (preventing 2-buffer pool stall) and rejected without running
    //    visibility probes or latching `first_visible_latched`.
    let mut latched = false;
    let mut drained = 0usize;
    let mut visible_probes = 0usize;
    let mut accepted = 0usize;

    let stub_res = poll_live_frame_with_iconic_guard(
        true,
        true,
        &mut latched,
        || {
            drained += 1;
            Some((160u32, 28u32, false))
        },
        |_| {
            visible_probes += 1;
            true
        },
        |frame| {
            accepted += 1;
            Some(frame)
        },
    );
    assert!(stub_res.is_none());
    assert_eq!(drained, 1, "iconic frame must still be drained from WGC mailbox");
    assert_eq!(visible_probes, 0, "iconic stub must not trigger GPU visibility probe");
    assert_eq!(accepted, 0, "iconic stub must never overwrite Path A flying mesh");
    assert!(!latched);

    // Non-iconic blank first frame: drained + probed -> rejected, still unlatched.
    let blank_res = poll_live_frame_with_iconic_guard(
        false,
        true,
        &mut latched,
        || {
            drained += 1;
            Some((1280u32, 720u32, false))
        },
        |f| {
            visible_probes += 1;
            f.2
        },
        |frame| {
            accepted += 1;
            Some(frame)
        },
    );
    assert!(blank_res.is_none());
    assert_eq!(drained, 2);
    assert_eq!(visible_probes, 1);
    assert_eq!(accepted, 0);
    assert!(!latched);

    // Non-iconic first visible frame: probed once, latches, and hot-swaps.
    let live1 = poll_live_frame_with_iconic_guard(
        false,
        true,
        &mut latched,
        || {
            drained += 1;
            Some((1280u32, 720u32, true))
        },
        |f| {
            visible_probes += 1;
            f.2
        },
        |frame| {
            accepted += 1;
            Some(frame)
        },
    );
    assert_eq!(live1, Some((1280, 720, true)));
    assert!(latched);
    assert_eq!(visible_probes, 2);
    assert_eq!(accepted, 1);

    // Subsequent non-iconic frame after latch: bypasses visibility probe (zero staging cost!).
    let live2 = poll_live_frame_with_iconic_guard(
        false,
        true,
        &mut latched,
        || {
            drained += 1;
            Some((1280u32, 720u32, true))
        },
        |_| {
            visible_probes += 1;
            true
        },
        |frame| {
            accepted += 1;
            Some(frame)
        },
    );
    assert_eq!(live2, Some((1280, 720, true)));
    assert_eq!(visible_probes, 2, "post-latch frames must skip staging probe");
    assert_eq!(accepted, 2);

    // 3. Path B `HandoffHold` readiness guard: iconic `160x28` stub is drained yet returns
    //    `false`, keeping `HandoffHoldFsm` in `Holding` at `opacity == 1.0`; once non-iconic
    //    with visible pixels, transitions to `Dissolving` (`0.5 -> 0.0 -> Complete`).
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
    fsm.begin_hold();
    let mut pb_drained = 0usize;
    let mut pb_probes = 0usize;

    let iconic_ready = poll_fresh_visible_frame_verdict(
        true,
        0,
        || {
            pb_drained += 1;
            Some((160u32, 28u32, true, 9u64))
        },
        |f| f.3,
        |_| {
            pb_probes += 1;
            true
        },
    )
    .is_ready();
    assert!(!iconic_ready, "iconic stub must never end Path B HandoffHold");
    assert_eq!(pb_drained, 1, "iconic stub must still be drained from WGC pool");
    assert_eq!(pb_probes, 0);
    assert_eq!(fsm.on_hold_tick(iconic_ready, true, 16), HandoffPhase::Holding);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    let live_ready = poll_fresh_visible_frame_verdict(
        false,
        0,
        || {
            pb_drained += 1;
            Some((1280u32, 720u32, true, 10u64))
        },
        |f| f.3,
        |f| {
            pb_probes += 1;
            f.2
        },
    )
    .is_ready();
    assert!(live_ready);
    assert_eq!(pb_drained, 2);
    assert_eq!(pb_probes, 1);
    // Fresh visible frame at 24 ms is latched; the 300 ms acrylic cover still holds.
    assert_eq!(
        fsm.on_hold_tick(live_ready, true, 24),
        HandoffPhase::Holding
    );
    assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
    let (a1, p1) = fsm.advance_dissolve_frame();
    assert!((a1 - 0.5).abs() < 1e-6);
    assert_eq!(p1, HandoffPhase::Dissolving);
    let (a2, p2) = fsm.advance_dissolve_frame();
    assert!(a2.abs() < 1e-6);
    assert_eq!(p2, HandoffPhase::Complete);
}

// -----------------------------------------------------------------------
// Path B HandoffHold: WGC frame-delta + DWM composition commit gate (Argus flicker fix)
// -----------------------------------------------------------------------

#[test]
fn genie_path_b_handoff_hold_frame_seq_gate_keeps_full_cover_until_fresh_wgc_frame() {
    // Argus (elevated GPUI / DX12) expands to t = 1.0: SC_RESTORE fires underneath the opaque
    // overlay while the WGC pool still holds the pre-restore frame (seq == pre).
    let pre_restore_frame_seq = 7u64;
    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
    assert_eq!(fsm.config().min_cover_ms, HANDOFF_HOLD_DWM_ACRYLIC_COVER_MS);
    assert_eq!(fsm.config().min_cover_ms, 300);
    fsm.begin_hold();
    assert_eq!(fsm.phase(), HandoffPhase::Holding);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    let probe = |frame_seq: u64, visible: bool| {
        poll_fresh_visible_frame_verdict(
            false,
            pre_restore_frame_seq,
            || Some((1280u32, 720u32, visible, frame_seq)),
            |f| f.3,
            |f| f.2,
        )
        .is_ready()
    };

    // Historical frame (frame_seq == pre_restore_frame_seq) + completed DwmFlush for every
    // tick: MUST stay Holding at opacity == 1.0 (never retreat early).
    for elapsed in [16u32, 33, 50, 66, 83, 99] {
        let wgc_new_frame = probe(pre_restore_frame_seq, true);
        assert!(!wgc_new_frame, "stale pool frame must not signal readiness at {elapsed}ms");
        assert_eq!(fsm.on_hold_tick(wgc_new_frame, true, elapsed), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON, "cover must stay opaque at {elapsed}ms");
        assert!(!fsm.fresh_frame_latched());
    }

    // A brand-new but still-blank frame (swap chain not yet presented) must NOT release either.
    let blank_fresh = probe(pre_restore_frame_seq + 1, false);
    assert!(!blank_fresh);
    assert_eq!(fsm.on_hold_tick(blank_fresh, true, 104), HandoffPhase::Holding);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    // Brand-new visible frame (frame_seq > pre) observed at ~30 ms: latched, but the Win11
    // DWM HostBackdrop / Acrylic re-attach gap (~267 ms) keeps the cover at opacity 1.0.
    let fresh_visible = probe(pre_restore_frame_seq + 2, true);
    assert!(fresh_visible);
    assert_eq!(fsm.on_hold_tick(fresh_visible, true, 30), HandoffPhase::Holding);
    assert!(fsm.fresh_frame_latched());
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);
    for elapsed in [120u32, 200, 266, 299] {
        assert_eq!(fsm.on_hold_tick(false, true, elapsed), HandoffPhase::Holding);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON, "cover must stay opaque at {elapsed}ms");
    }
    // >= 300 ms with the fresh frame composed -> release.
    assert_eq!(fsm.on_hold_tick(false, true, 300), HandoffPhase::Dissolving);
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::FreshFrameComposed);
    assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);

    // 2-frame (32ms) linear dissolve: 1.0 -> 0.5 -> 0.0 -> Complete.
    let (a1, p1) = fsm.advance_dissolve_frame();
    assert!((a1 - 0.5).abs() < 1e-6);
    assert_eq!(p1, HandoffPhase::Dissolving);
    let (a2, p2) = fsm.advance_dissolve_frame();
    assert!(a2.abs() < 1e-6);
    assert_eq!(p2, HandoffPhase::Complete);
}

#[test]
fn genie_path_b_handoff_hold_falls_back_to_max_residence_without_any_fresh_frame() {
    // Silent GDI window that never raises a fresh FrameArrived: hold the full acrylic cover
    // and then the fallback residence (never the old 2-flush / 48ms early retreat), then
    // dissolve at effective_max_hold_ms().
    let cfg = HandoffHoldConfig::default();
    let cap = cfg.effective_max_hold_ms();
    assert!(cap >= cfg.min_cover_ms);
    let mut fsm = HandoffHoldFsm::new(cfg);
    fsm.begin_hold();
    let mut elapsed = 0u32;
    while elapsed < cap {
        elapsed += 16;
        let tick = elapsed.min(cap);
        let phase = fsm.on_hold_tick(false, true, tick);
        assert!((fsm.opacity() - 1.0).abs() < f32::EPSILON);
        if tick < cap {
            assert_eq!(phase, HandoffPhase::Holding, "must keep cover at {tick}ms");
        } else {
            assert_eq!(phase, HandoffPhase::Dissolving);
        }
    }
    assert_eq!(fsm.release_reason(), HandoffReleaseReason::MaxHoldElapsed);
    assert!(fsm.flush_count() >= 6, "flush count alone must never release the hold");
    assert_eq!(fsm.advance_dissolve_frame(), (0.5, HandoffPhase::Dissolving));
    assert_eq!(fsm.advance_dissolve_frame(), (0.0, HandoffPhase::Complete));
}

/// The Path B live hot-swap helper leases EVERY non-iconic frame to the sheet (so the user
/// sees live window content over the opaque underlay) while readiness still requires a
/// brand-new, visible frame — both callbacks observe the same drained frame.
#[test]
fn genie_path_b_live_lease_streams_every_frame_but_only_fresh_visible_is_ready() {
    let pre = 5u64;
    // No frame in the pool.
    let (upd, verdict) = poll_fresh_visible_frame_lease(
        false,
        pre,
        || Option::<(u64, bool)>::None,
        |f| f.0,
        |f| f.1,
        Some,
    );
    assert!(upd.is_none());
    assert_eq!(verdict, HandoffFrameVerdict::NoFrame);

    // Iconic stub: drained + rejected, never leased.
    let (upd, verdict) = poll_fresh_visible_frame_lease(
        true,
        pre,
        || Some((9u64, true)),
        |f| f.0,
        |f| f.1,
        Some,
    );
    assert!(upd.is_none());
    assert_eq!(verdict, HandoffFrameVerdict::IconicStub);

    // Historical frame (seq <= pre): leased for display, NOT ready.
    let (upd, verdict) = poll_fresh_visible_frame_lease(
        false,
        pre,
        || Some((5u64, true)),
        |f| f.0,
        |f| f.1,
        Some,
    );
    assert_eq!(upd, Some((5u64, true)));
    assert_eq!(verdict, HandoffFrameVerdict::HistoricalFrame);

    // Brand-new but blank: leased, NOT ready.
    let (upd, verdict) = poll_fresh_visible_frame_lease(
        false,
        pre,
        || Some((6u64, false)),
        |f| f.0,
        |f| f.1,
        Some,
    );
    assert_eq!(upd, Some((6u64, false)));
    assert_eq!(verdict, HandoffFrameVerdict::BlankFreshFrame);

    // Brand-new + visible: leased AND ready.
    let (upd, verdict) = poll_fresh_visible_frame_lease(
        false,
        pre,
        || Some((7u64, true)),
        |f| f.0,
        |f| f.1,
        Some,
    );
    assert_eq!(upd, Some((7u64, true)));
    assert_eq!(verdict, HandoffFrameVerdict::FreshVisible);
    assert!(verdict.is_ready());
}

#[test]
fn genie_path_b_probe_verdicts_classify_stale_iconic_blank_and_fresh_frames() {
    let pre = 5u64;
    let verdict = |is_iconic: bool, frame: Option<(u32, u32, bool, u64)>| {
        poll_fresh_visible_frame_verdict(
            is_iconic,
            pre,
            || frame,
            |f| f.3,
            |f| f.2,
        )
    };
    assert_eq!(verdict(false, None), HandoffFrameVerdict::NoFrame);
    assert_eq!(
        verdict(true, Some((160, 28, true, 9))),
        HandoffFrameVerdict::IconicStub
    );
    assert_eq!(
        verdict(false, Some((1280, 720, true, 4))),
        HandoffFrameVerdict::HistoricalFrame,
        "frame_seq < pre is historical"
    );
    assert_eq!(
        verdict(false, Some((1280, 720, true, pre))),
        HandoffFrameVerdict::HistoricalFrame,
        "frame_seq == pre is historical"
    );
    assert_eq!(
        verdict(false, Some((1280, 720, false, pre + 1))),
        HandoffFrameVerdict::BlankFreshFrame
    );
    assert_eq!(
        verdict(false, Some((1280, 720, true, pre + 1))),
        HandoffFrameVerdict::FreshVisible
    );

    // With no capture before the restore (pre == 0) every delivered frame is brand-new.
    assert_eq!(
        poll_fresh_visible_frame_verdict(false, 0, || Some((800u32, 600u32, true, 1u64)), |f| f.3, |f| f.2),
        HandoffFrameVerdict::FreshVisible
    );
    // Every frame is drained exactly once (WGC 2-buffer pool never stalls).
    let mut drains = 0usize;
    let _ = poll_fresh_visible_frame_verdict(false, pre, || { drains += 1; Some((1u32, 1u32, true, 1u64)) }, |f| f.3, |f| f.2);
    assert_eq!(drains, 1);
}
