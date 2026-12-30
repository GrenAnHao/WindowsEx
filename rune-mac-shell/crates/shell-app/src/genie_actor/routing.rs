use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(test)]
use shell_compositor::{GenieHandoffStrategy, HandoffHoldConfig, HandoffHoldFsm};
use shell_compositor::{GenieRect, GpuGenieCompositor};
use shell_win32::{
    GenieRegistry, GenieSnapshotCache, GenieTarget, MinAnimateSuppressor, Win32WindowActionOps,
    WindowActionOps, WindowBgraSnapshot, evaluate_pre_minimize_snapshot, focus_specific_hwnd,
    global_focus_intent_clock, is_live_window, is_valid_window_snapshot_with, is_window_minimized,
    launch_reopen_fallback, minimize_foreground_app_windows, minimize_window,
    order_minimize_hwnds_secondary_first, restore_minimized_window_atomic, restore_or_reopen_hwnd,
    try_activate_restored_hwnd,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, SW_SHOWNOACTIVATE, SetForegroundWindow, ShowWindowAsync,
};

use crate::os_services::live_window_capture::capture_single_bgra_frame_with_device;

use super::scheduler::{RestoreFocusDisposition, evaluate_restore_focus, evaluate_unhide_focus};

pub(super) const SELF_MINIMIZE_SUPPRESS_WINDOW: Duration = Duration::from_millis(1200);
pub(super) const PRE_CAPTURE_PRUNE_LIMIT: usize = 128;
/// Maximum time Path B minimize (or cold Path A fallback) waits for a single fresh WGC BGRA frame.
pub(super) const PATH_B_MINIMIZE_CAPTURE_TIMEOUT: Duration = Duration::from_millis(80);
/// Maximum time Path A minimize polls `IsIconic(hwnd)` non-blockingly across frames after posting
/// `SC_MINIMIZE` before releasing `LayeredRestoreToken` so a hung app never stalls or stays cloaked.
pub(super) const MINIMIZE_SETTLE_TIMEOUT: Duration = Duration::from_millis(150);
/// Polling interval used ONLY in emergency shutdown/error cleanup paths.
pub(super) const MINIMIZE_SETTLE_POLL: Duration = Duration::from_millis(5);
/// Maximum wall-clock budget to wait non-blockingly for `IsIconic(hwnd)` to clear after posting a
/// single `WM_SYSCOMMAND(SC_RESTORE)` before invoking UIPI `ShellExecuteExW` reopen fallback.
pub(super) const RESTORE_REOPEN_TIMEOUT: Duration = Duration::from_millis(240);
/// Idle timeout after the last Genie animation before releasing the shared D3D11
/// `GpuGenieCompositor` device.
pub(super) const GENIE_OVERLAY_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Backoff after a failed `GpuGenieCompositor::new()` attempt.
pub(super) const GENIE_OVERLAY_RETRY_BACKOFF: Duration = Duration::from_secs(30);
pub(super) const DELAYED_PRE_CAPTURE_DELAY: Duration = Duration::from_millis(420);
pub(super) const PERIODIC_DEAD_HWND_PRUNE_INTERVAL: Duration = Duration::from_secs(15);
/// Idle FSM entries linger this long (snapshot lockout bookkeeping) before the periodic prune.
pub(super) const GENIE_FSM_IDLE_GRACE: Duration = Duration::from_secs(2);

// ---------------------------------------------------------------------------
// Pure, Testable Dual-Path Routing & Restore Orchestration
// ---------------------------------------------------------------------------

#[cfg(test)]
#[derive(Debug)]
pub(super) enum GenieMinimizePath<T> {
    PathALiveCloaked { cloak_token: T },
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

#[cfg(test)]
#[derive(Debug)]
pub(super) enum GenieRestorePlan<T> {
    PathALiveCloaked { cloak_token: T },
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

// ---------------------------------------------------------------------------
// Lazy GPU Compositor Lifecycle
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub(super) struct GenieOverlayLifecycle {
    idle_deadline: Option<Instant>,
    retry_after: Option<Instant>,
}

impl GenieOverlayLifecycle {
    #[inline]
    pub(super) fn can_attempt_create(&self, now: Instant) -> bool {
        self.retry_after.is_none_or(|until| now >= until)
    }

    #[inline]
    pub(super) fn note_create_failed(&mut self, now: Instant) {
        self.retry_after = Some(now + GENIE_OVERLAY_RETRY_BACKOFF);
        self.idle_deadline = None;
    }

    #[inline]
    pub(super) fn note_used(&mut self, now: Instant) {
        self.retry_after = None;
        self.idle_deadline = Some(now + GENIE_OVERLAY_IDLE_TIMEOUT);
    }

    #[inline]
    pub(super) fn take_expired(&mut self, now: Instant) -> bool {
        if self.idle_deadline.is_some_and(|deadline| now >= deadline) {
            self.idle_deadline = None;
            true
        } else {
            false
        }
    }

    #[inline]
    pub(super) fn idle_deadline(&self) -> Option<Instant> {
        self.idle_deadline
    }
}

#[inline]
pub(super) fn compute_next_actor_deadline(
    delayed_pre_captures: &HashMap<isize, Instant>,
    overlay_idle_deadline: Option<Instant>,
) -> Option<Instant> {
    delayed_pre_captures
        .values()
        .copied()
        .chain(overlay_idle_deadline)
        .min()
}

pub(super) fn ensure_genie_compositor<'a>(
    lifecycle: &mut GenieOverlayLifecycle,
    compositor: &'a mut Option<GpuGenieCompositor>,
    now: Instant,
) -> Option<&'a mut GpuGenieCompositor> {
    if compositor.is_none() {
        if !lifecycle.can_attempt_create(now) {
            return None;
        }
        match GpuGenieCompositor::new() {
            Ok(c) => {
                *compositor = Some(c);
                lifecycle.note_used(now);
            }
            Err(err) => {
                lifecycle.note_create_failed(now);
                eprintln!("[shell-app] GpuGenieCompositor::new failed: {err}");
                return None;
            }
        }
    } else {
        lifecycle.note_used(now);
    }
    compositor.as_mut()
}

// ---------------------------------------------------------------------------
// Win32 Minimize / Restore / Unhide Helpers & Focus-Gated Handoffs
// ---------------------------------------------------------------------------

pub(super) fn minimize_hwnd_group(primary_hwnd: isize, all_hwnds: &[isize]) {
    let _ = minimize_foreground_app_windows(primary_hwnd, all_hwnds);
}

/// Posts non-blocking minimize commands for a Genie session (secondaries first, primary last)
/// without sleeping; returns `true` when the primary is already iconic or dead right away.
pub(super) fn issue_minimize_group_non_blocking(primary_hwnd: isize, all_hwnds: &[isize]) -> bool {
    for h in order_minimize_hwnds_secondary_first(primary_hwnd, all_hwnds) {
        let _ = minimize_window(h);
    }
    is_window_minimized(primary_hwnd) || !is_live_window(primary_hwnd)
}

/// Direct physical bypass minimize helper (secondary windows first, primary last; no Genie
/// overlay, no capture, no `WS_EX_LAYERED` cloaking) used when window animations are disabled or
/// Genie is inactive.
pub fn minimize_hwnd_group_direct(primary_hwnd: isize, all_hwnds: &[isize]) {
    minimize_hwnd_group(primary_hwnd, all_hwnds);
}

/// Pure, mockable abstraction over window-transition side effects used by integration tests to
/// verify the 100% physical no-animation bypass.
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

/// Polls `IsIconic(hwnd)` briefly after `SC_MINIMIZE` during emergency cleanup so Path A only
/// uncloaks `LayeredRestoreToken` once the window settles iconic (or closed / timed out).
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

/// Restores a minimized window WITHOUT stealing foreground focus (`SW_SHOWNOACTIVATE`), used
/// whenever an older restore session's `focus_gen` has been superseded by a newer user click.
pub(crate) fn restore_window_no_activate(hwnd: isize) {
    if hwnd == 0 || !is_live_window(hwnd) || !is_window_minimized(hwnd) {
        return;
    }
    unsafe {
        let _ = ShowWindowAsync(HWND(hwnd as *mut c_void), SW_SHOWNOACTIVATE);
    }
}

/// Issues a strictly non-blocking atomic restore (or `SW_SHOWNOACTIVATE` when `focus_gen` has
/// already been superseded), returning `true` iff `hwnd` is already live and non-iconic. Never
/// calls `thread::sleep` on the Genie actor loop thread.
pub(super) fn issue_restore_non_blocking(hwnd: isize, focus_gen: u64) -> bool {
    if hwnd == 0 || !is_live_window(hwnd) {
        return true;
    }
    match evaluate_restore_focus(global_focus_intent_clock(), focus_gen) {
        RestoreFocusDisposition::RestoreUncloakAndFocus => {
            if let Ok(outcome) = restore_minimized_window_atomic(hwnd)
                && outcome == shell_win32::AtomicRestoreOutcome::AlreadyRestoredFocused
            {
                return true;
            }
            try_activate_restored_hwnd(hwnd)
        }
        RestoreFocusDisposition::RestoreUncloakWithoutFocus => {
            restore_window_no_activate(hwnd);
            !is_window_minimized(hwnd)
        }
    }
}

/// Polls non-blockingly once per compositor frame while waiting for an async `SC_RESTORE` to leave
/// `IsIconic(hwnd)`. Returns:
/// - `Some(true)` once `!IsIconic` (activating `hwnd` iff `focus_gen` is still current),
/// - `Some(false)` when `deadline` expired while still minimized (offloading any `relaunch_path`
///   UIPI fallback onto a dedicated STA thread so the render loop never blocks),
/// - `None` while still settling cleanly without sleeping.
pub(super) fn poll_non_blocking_restore_settle(
    hwnd: isize,
    focus_gen: u64,
    deadline: Instant,
    now: Instant,
    relaunch_path: Option<&Path>,
) -> Option<bool> {
    if hwnd == 0 || !is_live_window(hwnd) {
        return Some(true);
    }
    let should_focus = evaluate_restore_focus(global_focus_intent_clock(), focus_gen).should_focus();
    if !is_window_minimized(hwnd) {
        if should_focus {
            let _ = try_activate_restored_hwnd(hwnd);
        }
        return Some(true);
    }
    if now < deadline {
        return None;
    }
    if should_focus && let Some(target) = relaunch_path {
        let owned = target.to_path_buf();
        let _ = std::thread::Builder::new()
            .name("rune-genie-reopen".to_string())
            .spawn(move || {
                let _ = launch_reopen_fallback(&owned);
            });
    }
    Some(false)
}

/// Synchronous restore used ONLY by emergency/abort cleanup when shutting down a broken slot so
/// a minimized window never remains stuck behind an aborted session.
pub(super) fn restore_sync_with_focus_gate(
    hwnd: isize,
    relaunch_path: Option<&Path>,
    focus_gen: u64,
) {
    match evaluate_restore_focus(global_focus_intent_clock(), focus_gen) {
        RestoreFocusDisposition::RestoreUncloakAndFocus => {
            let _ = restore_or_reopen_hwnd(hwnd, relaunch_path);
        }
        RestoreFocusDisposition::RestoreUncloakWithoutFocus => {
            restore_window_no_activate(hwnd);
        }
    }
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
        let _ = focus_specific_hwnd(hwnd);
    }
}

/// Executes an `UnhideAndFocus` handoff respecting `focus_gen`: ALWAYS unhides every window in
/// `unhide_hwnds` (never leaving hidden zombie windows), yet ONLY raises Z-order and transfers
/// foreground focus when `focus_gen` still matches `current_focus_intent_gen()`.
pub(super) fn run_unhide_handoff_gated(
    focus_hwnd: isize,
    unhide_hwnds: &[isize],
    z_order_back_to_front: &[isize],
    focus_gen: u64,
) {
    let mut ops = Win32WindowActionOps;
    if !unhide_hwnds.is_empty() {
        let _ = ops.unhide_windows(unhide_hwnds);
    }
    if evaluate_unhide_focus(global_focus_intent_clock(), focus_gen).should_focus() {
        if !z_order_back_to_front.is_empty() {
            let _ = ops.bring_to_front_preserving_z_order(z_order_back_to_front);
        }
        if focus_hwnd != 0 {
            let _ = ops.focus_window(focus_hwnd);
        }
    }
}

pub(super) fn arm_delayed_pre_capture(delayed: &mut HashMap<isize, Instant>, hwnd: isize) {
    if hwnd != 0 {
        delayed.insert(hwnd, Instant::now() + DELAYED_PRE_CAPTURE_DELAY);
    }
}

// ---------------------------------------------------------------------------
// Unified Reversible Session Command & Snapshot / Bypass Helpers
// ---------------------------------------------------------------------------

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
        focus_gen: u64,
    },
}

/// Pure predicate deciding whether an idle Genie session request is already satisfied and must
/// settle immediately without animating.
///
/// Hook-originated minimize triggers (`!is_explicit && target == GenieTarget::Minimized`) are
/// exempt when `is_iconic_now == true`: for custom-titlebar apps (e.g. QQ / Electron), Windows
/// delivers out-of-context `EVENT_SYSTEM_MINIMIZESTART` only after the window is already marked
/// `IsIconic`, yet the Genie sheet still needs to animate the pre-minimize snapshot into the Dock.
#[inline]
pub(super) const fn should_skip_already_in_target_state(
    target: GenieTarget,
    is_explicit: bool,
    is_iconic_now: bool,
) -> bool {
    match (target, is_iconic_now) {
        (GenieTarget::Minimized, true) => is_explicit,
        (GenieTarget::Restored, false) => true,
        _ => false,
    }
}

/// Returns `true` when `hwnd` was explicitly minimized within [`SELF_MINIMIZE_SUPPRESS_WINDOW`]
/// of `now_tick` so a duplicate out-of-context WinEvent echo is suppressed without relying on
/// idle housekeeping having pruned stale entries first.
#[inline]
pub(super) fn is_suppressed_by_recent_explicit_min(
    recent_explicit_min: &HashMap<isize, Instant>,
    hwnd: isize,
    now_tick: Instant,
) -> bool {
    recent_explicit_min
        .get_key_value(&hwnd)
        .is_some_and(|(_, ts)| {
            now_tick.saturating_duration_since(*ts) < SELF_MINIMIZE_SUPPRESS_WINDOW
        })
}

pub(super) fn resolve_collapse_snapshot(
    hwnd: isize,
    try_fresh_wgc: bool,
    is_iconic_now: bool,
    caller: Option<WindowBgraSnapshot>,
    registry: &GenieRegistry,
    cache: &Arc<Mutex<GenieSnapshotCache>>,
    dev: &ID3D11Device,
) -> Option<WindowBgraSnapshot> {
    let accept = |snap: WindowBgraSnapshot, store: bool| {
        let valid = if is_iconic_now {
            evaluate_pre_minimize_snapshot(&snap).is_valid()
        } else {
            is_valid_window_snapshot_with(registry, hwnd, &snap).is_valid()
        };
        if !valid {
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
        && !is_iconic_now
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

#[allow(clippy::too_many_arguments)]
pub(super) fn run_genie_session_bypass(
    hwnd: isize,
    all_hwnds: &[isize],
    target: GenieTarget,
    relaunch_path: Option<&Path>,
    focus_gen: u64,
    registry: &GenieRegistry,
    now: Instant,
    delayed_pre_captures: &mut HashMap<isize, Instant>,
) {
    {
        let _min_anim = MinAnimateSuppressor::acquire();
        match target {
            GenieTarget::Minimized => minimize_hwnd_group(hwnd, all_hwnds),
            GenieTarget::Restored => {
                restore_sync_with_focus_gate(hwnd, relaunch_path, focus_gen);
            }
        }
    }
    registry.settle(hwnd, now);
    if target == GenieTarget::Restored {
        arm_delayed_pre_capture(delayed_pre_captures, hwnd);
    }
}
