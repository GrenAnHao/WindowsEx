use std::ffi::c_void;
use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(test)]
use std::sync::Arc;

#[cfg(test)]
use shell_compositor::{GenieHandoffStrategy, HandoffHoldConfig, HandoffHoldFsm};
use shell_compositor::GenieRect;
use shell_win32::{
    WindowActionOps, Win32WindowActionOps, WindowBgraSnapshot, focus_specific_hwnd,
    is_live_window, is_window_minimized, minimize_foreground_app_windows, minimize_window,
    order_minimize_hwnds_secondary_first,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};

/// Maximum time Path A minimize polls `IsIconic(hwnd)` after posting `SC_MINIMIZE` before restoring
/// `LayeredRestoreToken` so a hung app never stalls the Genie actor indefinitely.
pub(super) const MINIMIZE_SETTLE_TIMEOUT: Duration = Duration::from_millis(150);
/// Polling interval while waiting for `IsIconic(hwnd)` during Path A minimize handoff.
pub(super) const MINIMIZE_SETTLE_POLL: Duration = Duration::from_millis(5);

// ---------------------------------------------------------------------------
// Pure, Testable Dual-Path Routing & Restore Orchestration
// ---------------------------------------------------------------------------

// Per-direction routing types kept for the deterministic dual-path unit tests below; the
// unified reversible session selects its cloak path once per session (see run_genie_session).
/// Dual-path minimize route decided purely from the layered-alpha cloak probe.
#[cfg(test)]
#[derive(Debug)]
pub(super) enum GenieMinimizePath<T> {
    /// Path A (Normal windows): cloaked at `LWA_ALPHA = 1` while staying live for 60/120fps WGC
    /// streaming; `SC_MINIMIZE` fires at the u = 1 convergence under `MinAnimateSuppressor`.
    PathALiveCloaked { cloak_token: T },
    /// Path B (UIPI elevated admin windows & `UpdateLayeredWindow` windows like WeChat):
    /// captures a fresh frame and minimizes immediately after Frame 0.
    PathBImmediate,
}

#[cfg(test)]
impl<T> GenieMinimizePath<T> {
    #[inline]
    pub(super) fn from_cloak(cloak_token: Option<T>) -> Self {
        match cloak_token {
            Some(token) => Self::PathALiveCloaked { cloak_token: token },
            None => Self::PathBImmediate,
        }
    }

    #[inline]
    pub(super) fn strategy(&self) -> GenieHandoffStrategy {
        match self {
            Self::PathALiveCloaked { .. } => GenieHandoffStrategy::PathAMinimizeAtEnd,
            Self::PathBImmediate => GenieHandoffStrategy::PathBMinimizeImmediate,
        }
    }
}

/// Dual-path restore route decided purely from the layered-alpha cloak probe.
#[cfg(test)]
#[derive(Debug)]
pub(super) enum GenieRestorePlan<T> {
    /// Path A (Normal windows): cloaked while `IsIconic`, restored after Frame 0, live WGC
    /// hot-swapped mid-flight, uncloaked + focused at the u = 0 convergence.
    PathALiveCloaked { cloak_token: T },
    /// Path B (UIPI elevated admin windows & `UpdateLayeredWindow` windows): keeps Genie overlay
    /// at full `opacity == 1.0` covering target rect at the u = 0 convergence, triggers
    /// `SC_RESTORE` inside [`HandoffHoldFsm`], waits for live WGC frame / `DwmFlush` / cap,
    /// then dissolves `1.0 -> 0.0`.
    PathBOverlapHold { hold_config: HandoffHoldConfig },
}

#[cfg(test)]
impl<T> GenieRestorePlan<T> {
    #[inline]
    pub(super) fn from_cloak(cloak_token: Option<T>, hold_config: HandoffHoldConfig) -> Self {
        match cloak_token {
            Some(token) => Self::PathALiveCloaked { cloak_token: token },
            None => Self::PathBOverlapHold { hold_config },
        }
    }

    #[inline]
    pub(super) fn strategy(&self) -> GenieHandoffStrategy {
        match self {
            Self::PathALiveCloaked { .. } => GenieHandoffStrategy::PathARestoreCloaked,
            Self::PathBOverlapHold { hold_config } => {
                GenieHandoffStrategy::PathBRestoreOverlapHold(*hold_config)
            }
        }
    }
}

/// Unified restore routing & Path B [`HandoffHoldFsm`] driver shared by deterministic
/// mock-ops unit tests.
#[cfg(test)]
#[derive(Debug)]
pub(super) struct GenieRestoreDriver<T> {
    plan: GenieRestorePlan<T>,
    hold_fsm: Option<HandoffHoldFsm>,
    restore_triggered: bool,
}

#[cfg(test)]
impl<T> GenieRestoreDriver<T> {
    pub(super) fn new(plan: GenieRestorePlan<T>) -> Self {
        let hold_fsm = match &plan {
            GenieRestorePlan::PathALiveCloaked { .. } => None,
            GenieRestorePlan::PathBOverlapHold { hold_config } => {
                Some(HandoffHoldFsm::new(*hold_config))
            }
        };
        Self {
            plan,
            hold_fsm,
            restore_triggered: false,
        }
    }

    #[inline]
    pub(super) fn strategy(&self) -> GenieHandoffStrategy {
        self.plan.strategy()
    }

    #[inline]
    pub(super) fn into_plan(self) -> GenieRestorePlan<T> {
        let _ = (&self.hold_fsm, self.restore_triggered);
        self.plan
    }

    #[inline]
    pub(super) fn is_path_b(&self) -> bool {
        matches!(self.plan, GenieRestorePlan::PathBOverlapHold { .. })
    }

    /// Invoked at the u = 0 convergence when Path B fires `SC_RESTORE` underneath the full-cover
    /// Genie overlay, entering [`shell_compositor::HandoffPhase::Holding`] with `opacity == 1.0`.
    pub(super) fn on_t1_restore_triggered(&mut self) {
        self.restore_triggered = true;
        if let Some(fsm) = self.hold_fsm.as_mut() {
            fsm.begin_hold();
        }
    }

    #[inline]
    pub(super) fn hold_fsm_mut(&mut self) -> Option<&mut HandoffHoldFsm> {
        self.hold_fsm.as_mut()
    }
}

/// Pure predicate determining whether a minimize request may enter Path A (cloaked live WGC)
/// and whether Path B may spend up to `80 ms` capturing a fresh single-frame WGC snapshot.
///
/// Hook-originated minimizes (`!is_explicit`, e.g. titlebar `_` button / `Win+Down`) and already-
/// minimized windows (`already_minimized`) MUST route directly to Path B without cloaking or
/// stalling on fresh WGC capture, since the OS is already minimizing the window.
#[inline]
pub(super) const fn minimize_route_allows_live_wgc(
    is_explicit: bool,
    already_minimized: bool,
) -> bool {
    is_explicit && !already_minimized
}

#[cfg(test)]
pub(super) fn plan_minimize_with_ledger<O: shell_win32::LayeredWindowOps + Send + Sync + 'static>(
    ledger: &Arc<shell_win32::LayeredCloakLedger<O>>,
    hwnd: isize,
    is_explicit: bool,
    already_minimized: bool,
) -> GenieMinimizePath<shell_win32::LayeredRestoreGuard<O>> {
    if !minimize_route_allows_live_wgc(is_explicit, already_minimized) {
        return GenieMinimizePath::PathBImmediate;
    }
    GenieMinimizePath::from_cloak(shell_win32::try_cloak_via_layered_alpha_with_ops(
        ledger, hwnd,
    ))
}

#[cfg(test)]
pub(super) fn plan_restore_with_ledger<O: shell_win32::LayeredWindowOps + Send + Sync + 'static>(
    ledger: &Arc<shell_win32::LayeredCloakLedger<O>>,
    hwnd: isize,
    hold_config: HandoffHoldConfig,
) -> GenieRestorePlan<shell_win32::LayeredRestoreGuard<O>> {
    GenieRestorePlan::from_cloak(
        shell_win32::try_cloak_via_layered_alpha_with_ops(ledger, hwnd),
        hold_config,
    )
}

pub(super) fn minimize_hwnd_group(primary_hwnd: isize, all_hwnds: &[isize]) {
    let _ = minimize_foreground_app_windows(primary_hwnd, all_hwnds);
}

/// u = 1 convergence minimize for a Genie session: secondaries first, primary last, skipping
/// windows an earlier commit already minimized (Path B minimizes the primary right after Frame 0),
/// then waits for the primary to settle iconic. Returns the primary's final iconic state.
pub(super) fn minimize_group_at_rest(primary_hwnd: isize, all_hwnds: &[isize]) -> bool {
    for h in order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds) {
        let _ = minimize_window(h);
    }
    wait_until_minimized(primary_hwnd, MINIMIZE_SETTLE_TIMEOUT, MINIMIZE_SETTLE_POLL);
    is_window_minimized(primary_hwnd) || !is_live_window(primary_hwnd)
}

/// Direct physical bypass minimize helper (secondary windows first, primary last; no Genie
/// overlay, no capture, no `WS_EX_LAYERED` cloaking) used when window animations are disabled or
/// Genie is inactive.
pub fn minimize_hwnd_group_direct(primary_hwnd: isize, all_hwnds: &[isize]) {
    minimize_hwnd_group(primary_hwnd, all_hwnds);
}

/// Pure, mockable abstraction over window-transition side effects used by integration tests to
/// verify the 100% physical no-animation bypass (zero overlay activation, zero thumbnail capture,
/// zero `SetLayeredWindowAttributes`, and bidirectional `MinAnimateSuppressor` synchronization).
#[allow(dead_code)]
pub trait WindowTransitionOps {
    type MinAnimateGuard;

    fn suppress_min_animate(&mut self) -> Self::MinAnimateGuard;
    fn capture_thumbnail(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot>;
    #[allow(clippy::too_many_arguments)]
    fn play_genie_overlay(
        &mut self,
        snapshot: &WindowBgraSnapshot,
        icon_rect: GenieRect,
        dock_hwnd: isize,
        duration_ms: u32,
        reverse: bool,
        handoff: &mut dyn FnMut(),
    ) -> Result<(), String>;
    fn set_layered_window_attributes(&mut self, hwnd: isize, alpha: u8);
    fn minimize_single_window(&mut self, hwnd: isize);
    fn restore_or_reopen(&mut self, hwnd: isize, relaunch_path: Option<&Path>);
    fn unhide_and_focus_direct(
        &mut self,
        focus_hwnd: isize,
        unhide_hwnds: &[isize],
        z_order_back_to_front: &[isize],
    );
}

/// Pure helper enforcing zero thumbnail captures when `animations_disabled` is `true`.
#[allow(dead_code)]
pub fn execute_pre_capture_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    hwnd: isize,
) -> Option<WindowBgraSnapshot> {
    if hwnd == 0 || animations_disabled {
        return None;
    }
    ops.capture_thumbnail(hwnd)
}

/// Pure helper executing minimize transitions (or the 100% physical bypass when
/// `animations_disabled` is `true`, minimizing secondary windows before `primary_hwnd`).
#[allow(dead_code, clippy::too_many_arguments)]
pub fn execute_minimize_transition_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    primary_hwnd: isize,
    all_hwnds: &[isize],
    snapshot: Option<WindowBgraSnapshot>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
    is_explicit: bool,
) {
    let minimize_secondary_first = |o: &mut O| {
        for h in order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds) {
            o.minimize_single_window(h);
        }
    };

    if animations_disabled {
        if !is_explicit {
            return;
        }
        let _guard = ops.suppress_min_animate();
        minimize_secondary_first(ops);
        return;
    }

    if let Some(snap) = snapshot {
        let mut handoff_ran = false;
        let _ = ops.play_genie_overlay(&snap, icon_rect, dock_hwnd, duration_ms, false, &mut || {
            handoff_ran = true;
        });
        let _guard = ops.suppress_min_animate();
        minimize_secondary_first(ops);
        let _ = handoff_ran;
    } else {
        let _guard = ops.suppress_min_animate();
        minimize_secondary_first(ops);
    }
}

/// Pure helper executing restore transitions (returning `true` when delayed post-restore
/// pre-capture should be armed, `false` under the no-animation bypass).
#[allow(dead_code, clippy::too_many_arguments)]
pub fn execute_restore_transition_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    hwnd: isize,
    relaunch_path: Option<&Path>,
    snapshot: Option<WindowBgraSnapshot>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
) -> bool {
    if animations_disabled {
        let _guard = ops.suppress_min_animate();
        ops.restore_or_reopen(hwnd, relaunch_path);
        return false;
    }
    if let Some(snap) = snapshot {
        let mut handoff_ran = false;
        let _ = ops.play_genie_overlay(&snap, icon_rect, dock_hwnd, duration_ms, true, &mut || {
            handoff_ran = true;
        });
        let _guard = ops.suppress_min_animate();
        ops.restore_or_reopen(hwnd, relaunch_path);
        let _ = handoff_ran;
    } else {
        let _guard = ops.suppress_min_animate();
        ops.restore_or_reopen(hwnd, relaunch_path);
    }
    true
}

/// Pure helper executing unhide-and-focus transitions (returning `true` when delayed post-unhide
/// pre-capture should be armed, `false` under the no-animation bypass).
#[allow(dead_code, clippy::too_many_arguments)]
pub fn execute_unhide_transition_with<O: WindowTransitionOps>(
    ops: &mut O,
    animations_disabled: bool,
    focus_hwnd: isize,
    unhide_hwnds: &[isize],
    z_order_back_to_front: &[isize],
    snapshot: Option<WindowBgraSnapshot>,
    icon_rect: GenieRect,
    dock_hwnd: isize,
    duration_ms: u32,
) -> bool {
    if animations_disabled {
        let _guard = ops.suppress_min_animate();
        ops.unhide_and_focus_direct(focus_hwnd, unhide_hwnds, z_order_back_to_front);
        return false;
    }
    if let Some(snap) = snapshot {
        let mut handoff_ran = false;
        let _ = ops.play_genie_overlay(&snap, icon_rect, dock_hwnd, duration_ms, true, &mut || {
            handoff_ran = true;
        });
        let _guard = ops.suppress_min_animate();
        ops.unhide_and_focus_direct(focus_hwnd, unhide_hwnds, z_order_back_to_front);
        let _ = handoff_ran;
    } else {
        let _guard = ops.suppress_min_animate();
        ops.unhide_and_focus_direct(focus_hwnd, unhide_hwnds, z_order_back_to_front);
    }
    true
}

/// Polls `IsIconic(hwnd)` briefly after `SC_MINIMIZE` so Path A only uncloaks `LayeredRestoreToken`
/// once the window has settled into its minimized state (or closed / timed out).
pub(super) fn wait_until_minimized(
    hwnd: isize,
    timeout: Duration,
    poll_interval: Duration,
) -> bool {
    if hwnd == 0 || !is_live_window(hwnd) || is_window_minimized(hwnd) {
        return true;
    }
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        std::thread::sleep(poll_interval);
        if !is_live_window(hwnd) || is_window_minimized(hwnd) {
            return true;
        }
    }
    !is_live_window(hwnd) || is_window_minimized(hwnd)
}

/// Activates an already-unminimized, freshly uncloaked window without re-triggering minimize or
/// `SW_RESTORE` animations.
pub(super) fn focus_uncloaked_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let h = HWND(hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return;
    }
    let focused = unsafe { SetForegroundWindow(h) }.as_bool();
    if !focused {
        // Fallback to `focus_specific_hwnd` (`focus_window_hwnd`), which uses `AttachThreadInput`
        // + `BringWindowToTop` without re-triggering minimize/restore when `!IsIconic`.
        let _ = focus_specific_hwnd(hwnd);
    }
}

pub(super) fn run_unhide_handoff(
    focus_hwnd: isize,
    unhide_hwnds: &[isize],
    z_order_back_to_front: &[isize],
) {
    let mut ops = Win32WindowActionOps;
    if !unhide_hwnds.is_empty() {
        let _ = ops.unhide_windows(unhide_hwnds);
    }
    if !z_order_back_to_front.is_empty() {
        let _ = ops.bring_to_front_preserving_z_order(z_order_back_to_front);
    }
    if focus_hwnd != 0 {
        let _ = ops.focus_window(focus_hwnd);
    }
}
