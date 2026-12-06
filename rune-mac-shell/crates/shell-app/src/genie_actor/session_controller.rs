use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shell_compositor::{
    GenieRect, GenieSessionController, GenieSessionFrame, GenieSessionStep, HandoffHoldConfig,
    HandoffHoldFsm, HandoffPhase, LiveTextureUpdate,
};
use shell_win32::{
    GENIE_SETTLE_EPS_U, GenieCloakPath, GenieHandoffPlanner, GeniePhase, GenieRegistry,
    GenieSnapshotCache, GenieTarget, GenieWin32Command, LayeredRestoreToken, MinAnimateSuppressor,
    WindowBgraSnapshot, is_live_window, is_valid_window_snapshot_with, is_window_minimized,
    minimize_window, restore_minimized_window_atomic, restore_or_reopen_hwnd,
    try_cloak_via_layered_alpha,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11DeviceContext};

use crate::os_services::live_window_capture::{
    LiveWindowCapture, capture_single_bgra_frame_with_device,
};

use super::capture_slot::{LiveCaptureSlot, ensure_path_b_wgc_probe};
use super::client::snapshot_to_genie_rect;
use super::routing::{
    focus_uncloaked_window, minimize_group_at_rest, minimize_hwnd_group, wait_until_minimized,
};

/// Maximum time Path B minimize (or cold Path A fallback) waits for a single fresh WGC BGRA frame.
const PATH_B_MINIMIZE_CAPTURE_TIMEOUT: Duration = Duration::from_millis(80);
const DELAYED_PRE_CAPTURE_DELAY: Duration = Duration::from_millis(420);

pub(super) fn arm_delayed_pre_capture(delayed: &mut HashMap<isize, Instant>, hwnd: isize) {
    if hwnd != 0 {
        delayed.insert(hwnd, Instant::now() + DELAYED_PRE_CAPTURE_DELAY);
    }
}

#[inline]
fn to_genie_rect(rect_px: (f64, f64, f64, f64)) -> GenieRect {
    GenieRect {
        x: rect_px.0,
        y: rect_px.1,
        w: rect_px.2,
        h: rect_px.3,
    }
}

// ---------------------------------------------------------------------------
// Unified reversible Genie session (Path A cloaked / Path B uncloakable)
// ---------------------------------------------------------------------------

/// Win32 command the actor attaches a Genie session driver to. Both variants run the SAME
/// normalized `u in [0.0, 1.0]` session; the variant only picks the origin `u` (0.0 for a
/// collapse from the visible window, 1.0 for an expansion out of the Dock) and the texture source.
pub(super) enum GenieSessionCommand {
    Minimize {
        primary_hwnd: isize,
        all_hwnds: Vec<isize>,
        snapshot: Option<WindowBgraSnapshot>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        is_explicit: bool,
    },
    Restore {
        hwnd: isize,
        relaunch_path: Option<PathBuf>,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
    },
}

/// Resolves a gated snapshot for a session collapsing from the visible desktop window (u = 0):
/// caller capture -> RAM/disk cache -> fresh single-frame WGC. Every candidate must pass the
/// four-fold [`is_valid_window_snapshot_with`] gate before it may become the session texture or
/// overwrite `last_valid_snapshot`; the first accepted capture is also stored as the pre-capture.
pub(super) fn resolve_collapse_snapshot(
    hwnd: isize,
    try_fresh_wgc: bool,
    caller: Option<WindowBgraSnapshot>,
    registry: &GenieRegistry,
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    dev: &ID3D11Device,
) -> Option<WindowBgraSnapshot> {
    let accept = |snap: WindowBgraSnapshot, store: bool| {
        if !is_valid_window_snapshot_with(registry, hwnd, &snap).is_valid() {
            if store {
                eprintln!(
                    "[shell-app] Genie snapshot for 0x{hwnd:X} rejected by the integrity gate; keeping the previous texture"
                );
            }
            return None;
        }
        if store {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert_pre_capture(hwnd, snap.clone());
        }
        Some(snap)
    };
    if let Some(snap) = caller
        && let Some(accepted) = accept(snap, true)
    {
        return Some(accepted);
    }
    let cached = cache.lock().unwrap_or_else(|e| e.into_inner()).lookup(hwnd);
    if let Some(snap) = cached
        && let Some(accepted) = accept(snap, false)
    {
        return Some(accepted);
    }
    if try_fresh_wgc
        && let Some(snap) = capture_single_bgra_frame_with_device(
            hwnd,
            Some(dev),
            PATH_B_MINIMIZE_CAPTURE_TIMEOUT,
        )
        && let Some(accepted) = accept(snap, true)
    {
        return Some(accepted);
    }
    None
}

/// Physical bypass when no valid texture exists: perform the target action directly under
/// `MinAnimateSuppressor` (zero overlay, zero stale texture) and settle the FSM.
pub(super) fn run_genie_session_bypass(
    hwnd: isize,
    all_hwnds: &[isize],
    target: GenieTarget,
    relaunch_path: Option<&Path>,
    registry: &GenieRegistry,
    now: Instant,
    delayed_pre_captures: &mut HashMap<isize, Instant>,
) {
    {
        let _min_anim = MinAnimateSuppressor::acquire();
        match target {
            GenieTarget::Minimized => minimize_hwnd_group(hwnd, all_hwnds),
            GenieTarget::Restored => {
                let _ = restore_or_reopen_hwnd(hwnd, relaunch_path);
            }
        }
    }
    registry.settle(hwnd, now);
    if target == GenieTarget::Restored {
        arm_delayed_pre_capture(delayed_pre_captures, hwnd);
    }
}

pub(super) struct GenieSessionInit<'a> {
    pub(super) hwnd: isize,
    pub(super) all_hwnds: Vec<isize>,
    pub(super) relaunch_path: Option<PathBuf>,
    pub(super) registry: &'a GenieRegistry,
    pub(super) cloak_token: Option<LayeredRestoreToken>,
    pub(super) start_u: f32,
    pub(super) is_iconic: bool,
    pub(super) generation: u64,
    pub(super) target: GenieTarget,
    pub(super) icon_rect: GenieRect,
    pub(super) now: Instant,
}

/// Session controller state shared by every Win32 commit of one reversible Genie session.
pub(super) struct GenieSessionControllerImpl<'a> {
    hwnd: isize,
    all_hwnds: Vec<isize>,
    relaunch_path: Option<PathBuf>,
    registry: &'a GenieRegistry,
    pub(super) planner: GenieHandoffPlanner,
    start_u: f32,
    icon_rect: Cell<GenieRect>,
    cloak_token: RefCell<Option<LayeredRestoreToken>>,
    pub(super) capture_slot: RefCell<LiveCaptureSlot>,
    /// `MinAnimateSuppressor` held for the whole Path B `HandoffHold` (SC_RESTORE + cover).
    pub(super) hold_min_anim: RefCell<Option<MinAnimateSuppressor>>,
    hold_fsm: RefCell<Option<HandoffHoldFsm>>,
    hold_started: Cell<Option<Instant>>,
    pre_restore_frame_seq: AtomicU64,
    last_tick: Cell<Instant>,
    prev_phase: Cell<GeniePhase>,
    /// Path A restore: keep the cached sheet until the first non-empty live frame latches.
    needs_first_visible_check: Cell<bool>,
    /// A convergence finalize executed; the next step atomically settles the FSM.
    pending_finish: Cell<bool>,
    final_target: Cell<Option<GenieTarget>>,
}

impl<'a> GenieSessionControllerImpl<'a> {
    pub(super) fn new(init: GenieSessionInit<'a>) -> Self {
        let path = if init.cloak_token.is_some() {
            GenieCloakPath::LayeredAlpha
        } else {
            GenieCloakPath::Uncloakable
        };
        Self {
            hwnd: init.hwnd,
            all_hwnds: init.all_hwnds,
            relaunch_path: init.relaunch_path,
            registry: init.registry,
            planner: GenieHandoffPlanner::new(
                path,
                init.is_iconic,
                init.generation,
                init.target,
            ),
            start_u: init.start_u,
            icon_rect: Cell::new(init.icon_rect),
            cloak_token: RefCell::new(init.cloak_token),
            capture_slot: RefCell::new(LiveCaptureSlot::default()),
            hold_min_anim: RefCell::new(None),
            hold_fsm: RefCell::new(None),
            hold_started: Cell::new(None),
            pre_restore_frame_seq: AtomicU64::new(0),
            last_tick: Cell::new(init.now),
            prev_phase: Cell::new(GeniePhase::Animating {
                target: init.target,
                u: init.start_u,
                velocity: 0.0,
                generation: init.generation,
            }),
            needs_first_visible_check: Cell::new(false),
            pending_finish: Cell::new(false),
            final_target: Cell::new(None),
        }
    }

    // Cell accessors use Cell::get(&field) explicitly: the architecture lint forbids bare
    // no-argument .get() calls in production sources (WinRT blocking-completion redline).
    fn hold_started(&self) -> Option<Instant> {
        Cell::get(&self.hold_started)
    }

    fn needs_first_visible_check(&self) -> bool {
        Cell::get(&self.needs_first_visible_check)
    }

    fn is_pending_finish(&self) -> bool {
        Cell::get(&self.pending_finish)
    }

    fn current_icon_rect(&self) -> GenieRect {
        Cell::get(&self.icon_rect)
    }

    pub(super) fn settled_target(&self) -> Option<GenieTarget> {
        Cell::get(&self.final_target)
    }

    fn ensure_cloak(&self) {
        if self.cloak_token.borrow().is_none() {
            *self.cloak_token.borrow_mut() = try_cloak_via_layered_alpha(self.hwnd);
        }
    }

    fn release_cloak(&self) {
        if let Some(token) = self.cloak_token.borrow_mut().take() {
            token.restore();
        }
    }

    fn acquire_hold_min_anim(&self) {
        if self.hold_min_anim.borrow().is_none() {
            *self.hold_min_anim.borrow_mut() = Some(MinAnimateSuppressor::acquire());
        }
    }

    /// Executes planner commands with real Win32 side effects (exactly-once per generation).
    pub(super) fn execute(&mut self, commands: Vec<GenieWin32Command>, dev: &ID3D11Device) {
        for command in commands {
            match command {
                GenieWin32Command::CloakWindow => self.ensure_cloak(),
                GenieWin32Command::MinimizePrimaryNow
                | GenieWin32Command::MinimizePrimaryLeavingHold => {
                    // Path B: the primary vanishes under the opaque Frame 0 / hold cover before the
                    // sheet ever shrinks; secondary windows wait for the u = 1 convergence.
                    self.hold_fsm.borrow_mut().take();
                    self.hold_started.set(None);
                    if command == GenieWin32Command::MinimizePrimaryLeavingHold {
                        self.capture_slot.borrow_mut().close();
                    }
                    self.acquire_hold_min_anim();
                    let _ = minimize_window(self.hwnd);
                    self.planner.set_iconic(true);
                }
                GenieWin32Command::CommitRestore => {
                    // Path A at u <= 0.35: strictly non-blocking (< 0.1 ms) atomic restore so the
                    // sheet never stalls on the target UI thread. The window stays cloaked
                    // (LWA_ALPHA = 1) and only becomes the live WGC source from here on.
                    let _guard = MinAnimateSuppressor::acquire();
                    self.registry
                        .note_sc_restore_sent(self.hwnd, Instant::now());
                    let _ = restore_minimized_window_atomic(self.hwnd);
                    self.needs_first_visible_check.set(true);
                }
                GenieWin32Command::PathASettleMinimized => {
                    let guard = MinAnimateSuppressor::acquire();
                    let iconic = minimize_group_at_rest(self.hwnd, &self.all_hwnds);
                    self.planner.set_iconic(iconic);
                    drop(guard);
                    self.capture_slot.borrow_mut().close();
                    self.release_cloak();
                    self.pending_finish.set(true);
                }
                GenieWin32Command::PathASettleRestored => {
                    let guard = MinAnimateSuppressor::acquire();
                    if is_window_minimized(self.hwnd) {
                        self.registry
                            .note_sc_restore_sent(self.hwnd, Instant::now());
                        let _ = restore_or_reopen_hwnd(
                            self.hwnd,
                            self.relaunch_path.as_deref(),
                        );
                    }
                    drop(guard);
                    self.capture_slot.borrow_mut().close();
                    self.release_cloak();
                    focus_uncloaked_window(self.hwnd);
                    self.pending_finish.set(true);
                }
                GenieWin32Command::PathBSettleMinimized => {
                    let guard = MinAnimateSuppressor::acquire();
                    let iconic = minimize_group_at_rest(self.hwnd, &self.all_hwnds);
                    drop(guard);
                    self.planner.set_iconic(iconic);
                    self.pending_finish.set(true);
                }
                GenieWin32Command::PathBSettleRestored => {
                    // Enter HandoffHold: the opaque u = 0 cover stays HWND_TOPMOST while a single
                    // SC_RESTORE runs underneath; WGC proves the real window painted before the
                    // dissolve. pre_restore_frame_seq is sampled strictly BEFORE the restore.
                    self.registry.enter_hold(self.hwnd);
                    let mut fsm = HandoffHoldFsm::new(HandoffHoldConfig::default());
                    fsm.begin_hold();
                    *self.hold_fsm.borrow_mut() = Some(fsm);
                    self.hold_started.set(Some(Instant::now()));
                    self.pre_restore_frame_seq.store(
                        self.capture_slot
                            .borrow()
                            .capture
                            .as_ref()
                            .map_or(0, LiveWindowCapture::frame_seq),
                        Ordering::Release,
                    );
                    self.acquire_hold_min_anim();
                    self.registry
                        .note_sc_restore_sent(self.hwnd, Instant::now());
                    let _ = restore_or_reopen_hwnd(self.hwnd, self.relaunch_path.as_deref());
                    ensure_path_b_wgc_probe(&self.capture_slot, self.hwnd, dev);
                }
            }
        }
    }

    /// After a convergence finalize: settle atomically iff the generation is still current,
    /// otherwise the user flipped during the blocking Win32 work and the sheet keeps flying.
    fn try_finish(&mut self, target: GenieTarget, now: Instant) -> GenieSessionStep {
        self.pending_finish.set(false);
        if self.registry.settle_if_unchanged(self.hwnd, self.planner.generation(), now) {
            self.final_target.set(Some(target));
            return GenieSessionStep::Finish;
        }
        let next = match self.registry.peek(self.hwnd) {
            GeniePhase::Animating {
                target,
                generation,
                ..
            } => Some((generation, target)),
            _ => None,
        };
        let Some((generation, new_target)) = next else {
            self.final_target.set(Some(target));
            return GenieSessionStep::Finish;
        };
        let iconic_now = is_window_minimized(self.hwnd) || !is_live_window(self.hwnd);
        self.planner.on_reopened(generation, new_target, iconic_now);
        if self.planner.path() == GenieCloakPath::LayeredAlpha {
            // iconic -> zero-flash cloak; otherwise the opaque u = 0 sheet hides the re-cloak.
            self.ensure_cloak();
        }
        self.hold_fsm.borrow_mut().take();
        self.hold_started.set(None);
        self.hold_min_anim.borrow_mut().take();
        self.last_tick.set(now);
        let u = self.registry.peek(self.hwnd).u().unwrap_or(self.start_u);
        GenieSessionStep::Render { u, opacity: 1.0 }
    }

    /// Readiness verdict of the WGC frame drained by this tick's `poll_live_frame` (never a
    /// second drain: both observe the same frame).
    fn poll_handoff_ready(&mut self) -> bool {
        self.capture_slot.borrow_mut().take_handoff_ready()
    }

    fn hold_tick(&mut self, frame: GenieSessionFrame) -> GenieSessionStep {
        let now = frame.now;
        self.last_tick.set(now);
        let Some(hold_started) = self.hold_started() else {
            return GenieSessionStep::Hold { opacity: 1.0 };
        };
        let wgc_new_frame = self.poll_handoff_ready();
        let elapsed_ms = now
            .saturating_duration_since(hold_started)
            .as_millis()
            .min(u128::from(u32::MAX)) as u32;
        let (step, complete) = {
            let mut slot = self.hold_fsm.borrow_mut();
            let Some(fsm) = slot.as_mut() else {
                return GenieSessionStep::Hold { opacity: 1.0 };
            };
            match fsm.phase() {
                HandoffPhase::Holding => {
                    // WGC FIRST (latched by this tick's live poll), then the previous DwmFlush:
                    // the fresh frame has been drawn and flushed before any dissolve frame.
                    fsm.on_hold_tick(wgc_new_frame, frame.dwm_flushed, elapsed_ms);
                    (GenieSessionStep::Hold { opacity: fsm.opacity() }, false)
                }
                HandoffPhase::Dissolving => {
                    let (alpha, next) = fsm.advance_dissolve_frame();
                    (
                        GenieSessionStep::Hold { opacity: alpha },
                        next == HandoffPhase::Complete,
                    )
                }
                HandoffPhase::Animating | HandoffPhase::Complete => {
                    (GenieSessionStep::Hold { opacity: fsm.opacity() }, true)
                }
            }
        };
        if complete {
            self.hold_min_anim.borrow_mut().take();
            return self.try_finish(GenieTarget::Restored, now);
        }
        step
    }

    /// Error-path cleanup after a failed play: never leave a window cloaked, stuck mid-transition,
    /// or with a live FSM entry.
    pub(super) fn emergency_cleanup(&mut self) {
        self.hold_fsm.borrow_mut().take();
        self.hold_started.set(None);
        self.capture_slot.borrow_mut().close();
        let target = self.registry.peek(self.hwnd).target();
        let iconic = is_window_minimized(self.hwnd);
        {
            let _guard = MinAnimateSuppressor::acquire();
            match target {
                Some(GenieTarget::Minimized) if !iconic => {
                    minimize_hwnd_group(self.hwnd, &self.all_hwnds);
                    wait_until_minimized(
                        self.hwnd,
                        super::routing::MINIMIZE_SETTLE_TIMEOUT,
                        super::routing::MINIMIZE_SETTLE_POLL,
                    );
                }
                Some(GenieTarget::Restored) if iconic => {
                    let _ = restore_or_reopen_hwnd(self.hwnd, self.relaunch_path.as_deref());
                }
                _ => {}
            }
        }
        self.release_cloak();
        if target == Some(GenieTarget::Restored) && !is_window_minimized(self.hwnd) {
            focus_uncloaked_window(self.hwnd);
        }
        self.registry.settle(self.hwnd, Instant::now());
    }
}

impl GenieSessionController for GenieSessionControllerImpl<'_> {
    fn initial_u(&self) -> f32 {
        self.start_u
    }

    fn waits_vblank_after_frame0(&self) -> bool {
        self.planner.path() == GenieCloakPath::Uncloakable
            && self.start_u <= GENIE_SETTLE_EPS_U
            && !self.planner.flags().is_iconic
    }

    fn on_after_frame0(&mut self, dev: &ID3D11Device) {
        let target = self
            .registry
            .peek(self.hwnd)
            .target()
            .unwrap_or(GenieTarget::Minimized);
        let commands = self.planner.on_after_frame0(target, self.start_u);
        self.execute(commands, dev);
    }

    fn poll_live_frame(
        &mut self,
        dev: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
    ) -> Option<LiveTextureUpdate> {
        match self.planner.path() {
            GenieCloakPath::LayeredAlpha => {
                // Path A: stream live WGC whenever the real window is non-iconic (cloaked at
                // LWA_ALPHA = 1, invisible). IsIconic here is only the WGC bind precondition
                // (WGC cannot attach to a minimized window); never a click-intent input.
                let iconic = is_window_minimized(self.hwnd);
                let should_start = self
                    .capture_slot
                    .borrow_mut()
                    .should_start_lazy_capture(iconic);
                if should_start {
                    match LiveWindowCapture::start(self.hwnd, Some(dev)) {
                        Ok(cap) => self.capture_slot.borrow_mut().set_capture(cap),
                        Err(err) => eprintln!(
                            "[shell-app] Genie Path A WGC start failed for 0x{:X}: {err}",
                            self.hwnd as usize
                        ),
                    }
                }
                self.capture_slot.borrow_mut().poll_live_update(
                    self.hwnd,
                    self.needs_first_visible_check(),
                    dev,
                    ctx,
                )
            }
            GenieCloakPath::Uncloakable => {
                if self.hold_fsm.borrow().is_none() {
                    return None;
                }
                ensure_path_b_wgc_probe(&self.capture_slot, self.hwnd, dev);
                self.capture_slot.borrow_mut().poll_live_update_for_handoff(
                    self.hwnd,
                    self.pre_restore_frame_seq.load(Ordering::Acquire),
                    dev,
                    ctx,
                )
            }
        }
    }

    fn tick(
        &mut self,
        dev: &ID3D11Device,
        _ctx: &ID3D11DeviceContext,
        frame: GenieSessionFrame,
    ) -> GenieSessionStep {
        let now = frame.now;
        let phase = self.registry.peek(self.hwnd);
        let prev = self.prev_phase.replace(phase);
        if let Some(slot) = self.registry.take_dock_slot_override(self.hwnd) {
            self.icon_rect.set(to_genie_rect(slot));
        }
        match phase {
            GeniePhase::Idle => GenieSessionStep::Finish,
            GeniePhase::HandoffHold { .. } => self.hold_tick(frame),
            GeniePhase::Animating { .. } => {
                let dt = now
                    .saturating_duration_since(self.last_tick.replace(now))
                    .as_secs_f32();
                let tick = self.registry.tick(self.hwnd, dt);
                let commands = self.planner.on_tick(&tick, prev);
                self.execute(commands, dev);
                if self.is_pending_finish() {
                    return self.try_finish(tick.target, now);
                }
                if matches!(
                    self.registry.peek(self.hwnd),
                    GeniePhase::HandoffHold { .. }
                ) {
                    return GenieSessionStep::Hold { opacity: 1.0 };
                }
                GenieSessionStep::Render {
                    u: tick.u,
                    opacity: 1.0,
                }
            }
        }
    }

    fn dock_slot(&self) -> Option<GenieRect> {
        Some(self.current_icon_rect())
    }
}

pub(super) fn snapshot_rect_for_session(snapshot: &WindowBgraSnapshot) -> GenieRect {
    snapshot_to_genie_rect(snapshot)
}
