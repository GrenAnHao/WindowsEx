//! Pure top-MenuBar AppBar geometry, DPI scaling, work-area drift, and startup alignment policies.

use std::collections::HashSet;
use std::mem::size_of;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Shell::{ABE_TOP, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{
    WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

/// Default macOS MenuBar logical height in DIPs.
pub const DEFAULT_MENUBAR_HEIGHT_DIP: u32 = 28;

/// Declarative multi-monitor WorkArea reservation policy governing both the top MenuBar inset and
/// optional bottom Dock inset (strictly zero bottom inset whenever the Dock is hidden / auto-hide).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkAreaReservationPolicy {
    /// Whether the top MenuBar reserves physical top `rcWork` inset across monitors.
    pub reserve_top_menubar: bool,
    /// Top MenuBar height in DIPs when `reserve_top_menubar` is enabled.
    pub menubar_height_dip: u32,
    /// Whether a visible resting Dock reserves bottom `rcWork` inset on `dock_monitor_hmon`.
    /// Must always be `false` when the Dock is hidden (`dock_auto_hide == true`).
    pub reserve_bottom_dock: bool,
    /// Monitor hosting the singleton Dock (`0` falls back to primary monitor).
    pub dock_monitor_hmon: isize,
    /// Physical Dock resting reserve in pixels when `reserve_bottom_dock` is active.
    pub dock_reserve_px: i32,
    /// Whether Windows native taskbars (`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`) are hidden.
    pub hide_native_taskbars: bool,
}

impl Default for WorkAreaReservationPolicy {
    fn default() -> Self {
        Self {
            reserve_top_menubar: true,
            menubar_height_dip: DEFAULT_MENUBAR_HEIGHT_DIP,
            reserve_bottom_dock: false,
            dock_monitor_hmon: 0,
            dock_reserve_px: 0,
            hide_native_taskbars: true,
        }
    }
}

/// Pure computation of a monitor's desired OS `rcWork` rectangle from [`WorkAreaReservationPolicy`],
/// guaranteeing `bottom == mon_rect.bottom` whenever `reserve_bottom_dock == false` (or on
/// non-Dock displays) and `top == mon_rect.top` whenever `reserve_top_menubar == false`.
pub fn compute_desired_workarea_for_monitor(
    mon_rect: RECT,
    dpi: u32,
    hmon: isize,
    is_primary: bool,
    policy: &WorkAreaReservationPolicy,
) -> RECT {
    if mon_rect.right <= mon_rect.left || mon_rect.bottom <= mon_rect.top {
        return mon_rect;
    }
    let effective_dpi = if dpi == 0 { 96 } else { dpi };
    let top_px = if policy.reserve_top_menubar {
        ((policy.menubar_height_dip as f32) * (effective_dpi as f32) / 96.0)
            .round()
            .max(1.0) as i32
    } else {
        0
    };
    let has_dock = policy.dock_monitor_hmon == hmon
        || (policy.dock_monitor_hmon == 0 && is_primary);
    let bottom_px = if policy.reserve_bottom_dock && has_dock {
        policy.dock_reserve_px.max(0)
    } else {
        0
    };
    let top = mon_rect
        .top
        .saturating_add(top_px)
        .min(mon_rect.bottom.saturating_sub(1));
    let bottom = mon_rect
        .bottom
        .saturating_sub(bottom_px)
        .max(top.saturating_add(1));
    RECT {
        left: mon_rect.left,
        top,
        right: mon_rect.right,
        bottom,
    }
}

/// Cooldown window suppressing self-echoed `ABN_POSCHANGED` bursts after `ABM_SETPOS` or
/// `SPI_SETWORKAREA` so Explorer and our top MenuBar AppBar can never enter an oscillation loop.
pub(super) const ABN_POSCHANGED_COOLDOWN: Duration = Duration::from_millis(500);
/// Anti-spin burst window capping immediate `TopResetBySystem` rewrites per second.
pub(super) const TOP_RESET_BURST_WINDOW: Duration = Duration::from_secs(1);
pub(super) const MAX_IMMEDIATE_TOP_RESET_REWRITES_PER_WINDOW: u32 = 4;
/// Pure policy returning `true` ONLY when `SHAppBarMessage(ABM_QUERYPOS / ABM_SETPOS)` should
/// be used for a monitor:
/// - **Secondary monitors (`!is_primary`)**: ALWAYS `false` (calling `ABM_SETPOS` on secondary
///   monitors when native taskbars are hidden causes `explorer.exe` to asynchronously wipe
///   negative-X / stacked secondary `rcWork.top` back to `rcMonitor.top`).
/// - **Primary monitor with hidden native taskbars (`native_taskbars_hidden == true`)**: `false`
///   (govern ALL displays exclusively via kernel-level `SPI_SETWORKAREA` under `PER_MONITOR_AWARE_V2`).
/// - **Primary monitor with visible native taskbar (`--keep-taskbar`)**: `true`.
#[inline]
pub const fn should_register_abm_appbar_for_monitor(
    is_primary: bool,
    _native_taskbars_hidden: bool,
) -> bool {
    // Primary monitor always registers an official ABM top AppBar so Explorer
    // respects the top MenuBar clearance even when native taskbars are hidden or awoken.
    is_primary
}

/// Physical & logical geometry reserved by the top MenuBar AppBar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppBarRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub dpi: u32,
    pub height_dip: u32,
}

impl AppBarRect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn scale_factor(&self) -> f32 {
        (self.dpi as f32) / 96.0
    }
}

/// Pure DPI-scaling geometry computation for a top-edge AppBar.
pub fn compute_top_appbar_rect(
    monitor_left: i32,
    monitor_top: i32,
    monitor_right: i32,
    height_dip: u32,
    dpi_y: u32,
) -> AppBarRect {
    let effective_dpi = if dpi_y == 0 { 96 } else { dpi_y };
    let height_px = ((height_dip as f32) * (effective_dpi as f32) / 96.0)
        .round()
        .max(1.0) as i32;
    AppBarRect {
        left: monitor_left,
        top: monitor_top,
        right: monitor_right,
        bottom: monitor_top + height_px,
        dpi: effective_dpi,
        height_dip,
    }
}

/// Pure computation of ANY monitor's WorkArea rectangle reserved strictly for its top MenuBar
/// (`left = monitor.left`, `top = monitor.top + menubar_height_phys`, `right = monitor.right`,
/// `bottom = monitor.bottom`), preserving negative `left` and positive stacked `top` origins.
pub fn compute_monitor_workarea_rect(
    monitor: RECT,
    menubar_height_dip: u32,
    dpi_y: u32,
) -> RECT {
    let top_bar = compute_top_appbar_rect(
        monitor.left,
        monitor.top,
        monitor.right,
        menubar_height_dip,
        dpi_y,
    );
    RECT {
        left: monitor.left,
        top: top_bar.bottom.min(monitor.bottom.saturating_sub(1)),
        right: monitor.right,
        bottom: monitor.bottom,
    }
}

/// Pure computation of the primary monitor WorkArea rectangle reserved strictly for the top
/// MenuBar (`top = monitor.top + menubar_height_phys`, `bottom = monitor.bottom`).
///
/// The bottom Dock MUST NEVER claim system WorkArea or push maximized windows upward by even 1px.
pub fn compute_primary_workarea_rect(
    monitor: RECT,
    menubar_height_dip: u32,
    dpi_y: u32,
) -> RECT {
    compute_monitor_workarea_rect(monitor, menubar_height_dip, dpi_y)
}

/// Verifies that an `SHAppBarMessage(ABM_QUERYPOS)` output rectangle remained strictly within
/// `target_monitor` (preventing Explorer from redirecting an interior stacked-monitor AppBar
/// onto the primary monitor and double-deducting the primary top edge).
#[inline]
pub fn is_appbar_query_rect_on_target_monitor(queried: RECT, target_monitor: RECT) -> bool {
    queried.right > queried.left
        && queried.bottom > queried.top
        && queried.left >= target_monitor.left
        && queried.right <= target_monitor.right
        && queried.top >= target_monitor.top
        && queried.top < target_monitor.bottom
}

/// Multi-monitor anti-reset decision evaluated on `WM_SETTINGCHANGE(SPI_SETWORKAREA)` and
/// `ABN_POSCHANGED` callbacks across all attached non-fullscreen displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkAreaGuardAction {
    /// Suppressed (self-update in progress, all monitors aligned, or inside cooldown/burst cap).
    NoOp,
    /// Re-apply verified `SPI_SETWORKAREA` on drifted non-fullscreen monitors without re-running
    /// `ABM_SETPOS` (prevents taskbar ping-pong while immediately repairing Explorer resets).
    RewriteWorkAreaOnly,
    /// Display topology / resolution / DPI changed: re-sync all per-monitor AppBars + `rcWork`.
    FullRepositionAll,
}

/// Pure multi-monitor anti-reset guard policy combining self-update suppression, topology change
/// detection, immediate repair on `TopResetBySystem` (`rcWork.top < mon.top + menubar_px`), and
/// oscillation cooldown on bottom/side drift.
pub fn decide_workarea_guard_action(
    topology_changed: bool,
    any_top_reset: bool,
    any_other_drift: bool,
    update_in_progress: bool,
    elapsed_since_last_apply: Option<Duration>,
    top_reset_burst_exceeded: bool,
) -> WorkAreaGuardAction {
    if update_in_progress {
        return WorkAreaGuardAction::NoOp;
    }
    if topology_changed {
        return WorkAreaGuardAction::FullRepositionAll;
    }
    if any_top_reset {
        return if top_reset_burst_exceeded {
            WorkAreaGuardAction::NoOp
        } else {
            WorkAreaGuardAction::RewriteWorkAreaOnly
        };
    }
    if any_other_drift {
        if elapsed_since_last_apply.is_some_and(|e| e < ABN_POSCHANGED_COOLDOWN) {
            return WorkAreaGuardAction::NoOp;
        }
        return WorkAreaGuardAction::RewriteWorkAreaOnly;
    }
    WorkAreaGuardAction::NoOp
}

/// Anti-oscillation decision for `ABN_POSCHANGED` callbacks on the top MenuBar AppBar.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AbnAction {
    /// Monitor/DPI unchanged and WorkArea already matches (or within echo cooldown): do nothing.
    NoOp,
    /// Monitor/DPI unchanged, cooldown expired, and WorkArea drifted: re-assert `SPI_SETWORKAREA`
    /// once WITHOUT calling `ABM_SETPOS` (which would cause Explorer's hidden taskbar to re-claim
    /// the bottom 48 DIP and bounce maximized windows).
    EnforceWorkAreaOnly,
    /// Monitor bounds or DPI changed: re-query `ABM_QUERYPOS`/`ABM_SETPOS` for `ABE_TOP` and
    /// enforce the updated primary WorkArea.
    FullReposition,
}

#[cfg(test)]
pub(crate) fn decide_abn_poschanged_action(
    last_applied_monitor: Option<(RECT, u32)>,
    current_monitor: (RECT, u32),
    current_workarea: Option<RECT>,
    desired_workarea: RECT,
    elapsed_since_last_apply: Option<Duration>,
) -> AbnAction {
    if last_applied_monitor != Some(current_monitor) {
        return AbnAction::FullReposition;
    }
    if current_workarea == Some(desired_workarea) {
        return AbnAction::NoOp;
    }
    if elapsed_since_last_apply.is_some_and(|e| e < ABN_POSCHANGED_COOLDOWN) {
        return AbnAction::NoOp;
    }
    AbnAction::EnforceWorkAreaOnly
}

/// Pure `ABN_POSCHANGED` idempotency & anti-loop decision per `(hmonitor, topology_epoch)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbnPosChangedDecision {
    /// `mi.rcWork.top == mon.top + menubar_px`: immediate equality short-circuit (0 syscalls).
    ShortCircuitAlreadyAligned,
    /// Monitor currently hosts a `TrueFullscreen` window (Iron Law 2: zero `rcWork` mutation
    /// and zero retry-budget consumption during fullscreen).
    SuppressedTrueFullscreen,
    /// Re-entrant `ABN_POSCHANGED` or active workarea update in flight: 0 operations.
    BlockedReentrancy,
    /// Already retried once in this `topology_epoch` on `hmonitor`: capped at `<= 1` retry.
    CappedMaxOncePerEpoch,
    /// WorkArea top drifted (`mi.rcWork.top != mon.top + menubar_px`) and 0 retries used so far
    /// in `topology_epoch`: execute single retry.
    RetryOnce,
}

/// Tracks per-`(hmonitor, topology_epoch)` `ABN_POSCHANGED` retry budget (strictly `<= 1` per epoch).
#[derive(Debug, Default, Clone)]
pub struct AbnPosChangedGuard {
    pub(super) retried_in_epoch: HashSet<(isize, u64)>,
}

impl AbnPosChangedGuard {
    pub fn reset_for_epoch(&mut self, topology_epoch: u64) {
        self.retried_in_epoch
            .retain(|&(_, epoch)| epoch == topology_epoch);
    }

    pub fn decide(
        &mut self,
        hmonitor: isize,
        topology_epoch: u64,
        current_work_top: i32,
        mon_top: i32,
        menubar_px: i32,
        reentrant_or_updating: bool,
    ) -> AbnPosChangedDecision {
        self.decide_with_fullscreen(
            hmonitor,
            topology_epoch,
            current_work_top,
            mon_top,
            menubar_px,
            reentrant_or_updating,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn decide_with_fullscreen(
        &mut self,
        hmonitor: isize,
        topology_epoch: u64,
        current_work_top: i32,
        mon_top: i32,
        menubar_px: i32,
        reentrant_or_updating: bool,
        is_fullscreen: bool,
    ) -> AbnPosChangedDecision {
        let expected_top = mon_top.saturating_add(menubar_px.max(1));
        if current_work_top == expected_top {
            return AbnPosChangedDecision::ShortCircuitAlreadyAligned;
        }
        if is_fullscreen {
            return AbnPosChangedDecision::SuppressedTrueFullscreen;
        }
        if reentrant_or_updating {
            return AbnPosChangedDecision::BlockedReentrancy;
        }
        if !self.retried_in_epoch.insert((hmonitor, topology_epoch)) {
            return AbnPosChangedDecision::CappedMaxOncePerEpoch;
        }
        AbnPosChangedDecision::RetryOnce
    }

    /// Evaluates full 4-edge workarea equality (`current_work == desired_work`) so residual
    /// bottom Explorer taskbar claims trigger repair even when `top` already matches.
    pub fn decide_with_workarea_rect(
        &mut self,
        hmonitor: isize,
        topology_epoch: u64,
        current_work: RECT,
        desired_work: RECT,
        reentrant_or_updating: bool,
        is_fullscreen: bool,
    ) -> AbnPosChangedDecision {
        if current_work == desired_work {
            return AbnPosChangedDecision::ShortCircuitAlreadyAligned;
        }
        if is_fullscreen {
            return AbnPosChangedDecision::SuppressedTrueFullscreen;
        }
        if reentrant_or_updating {
            return AbnPosChangedDecision::BlockedReentrancy;
        }
        if !self.retried_in_epoch.insert((hmonitor, topology_epoch)) {
            return AbnPosChangedDecision::CappedMaxOncePerEpoch;
        }
        AbnPosChangedDecision::RetryOnce
    }
}

/// Mathematical zero-loop guard recording `(hwnd, topology_epoch)` so pre-existing maximized
/// windows are realigned via `SetWindowPlacement` **at most 1 time** per display topology epoch,
/// with a monotonic `min_valid_epoch` watermark so pruned historical epochs can NEVER be re-claimed.
#[derive(Debug, Default, Clone)]
pub struct ZoomedPlacementOnceGuard {
    pub(super) touched: HashSet<(isize, u64)>,
    min_valid_epoch: u64,
}

impl ZoomedPlacementOnceGuard {
    /// Returns `true` strictly on the first claim for `(hwnd, topology_epoch)` when
    /// `topology_epoch >= self.min_valid_epoch`; every subsequent attempt in the same epoch or any
    /// pruned historical epoch (`< min_valid_epoch`) returns `false` forever.
    #[inline]
    pub fn try_claim(&mut self, hwnd: isize, topology_epoch: u64) -> bool {
        hwnd != 0
            && topology_epoch >= self.min_valid_epoch
            && self.touched.insert((hwnd, topology_epoch))
    }

    #[inline]
    pub fn was_claimed(&self, hwnd: isize, topology_epoch: u64) -> bool {
        self.touched.contains(&(hwnd, topology_epoch))
    }

    #[inline]
    pub fn min_valid_epoch(&self) -> u64 {
        self.min_valid_epoch
    }

    pub fn prune_older_epochs(&mut self, min_epoch: u64) {
        self.min_valid_epoch = self.min_valid_epoch.max(min_epoch);
        let floor = self.min_valid_epoch;
        self.touched.retain(|&(_, epoch)| epoch >= floor);
    }
}

/// Pure candidate metadata for one-shot pre-existing maximized window alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreExistingZoomedCandidate {
    pub hwnd: isize,
    pub topology_epoch: u64,
    pub was_zoomed_before_setup: bool,
    pub is_zoomed: bool,
    pub is_true_fullscreen: bool,
    pub ext_top: i32,
    pub mon_top: i32,
    pub menubar_px: i32,
}

/// Pure one-shot startup alignment action computed strictly inside Step 4 of
/// [`setup_monitor_workareas_once`] for windows that were already open before the shell launched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreExistingStartupAlignAction {
    /// Window is already below the MenuBar, is `TrueFullscreen`, or belongs to another monitor.
    Skip,
    /// Pre-existing `IsZoomed` non-`TrueFullscreen` window overlapping `[mon.top, required_top)`:
    /// align cleanly into `work_rect` while preserving DWM invisible frame border overhang.
    RealignMaximized {
        target_raw_rect: RECT,
        required_ext_top: i32,
    },
    /// Pre-existing non-`IsZoomed` (floating / left-right half-snapped) window whose visible top
    /// edge intrudes above the MenuBar (`ext.top < required_top - 1` and `ext.top >= mon.top - 16`):
    /// shift down by `dy = required_top - ext.top`, clamping height to `work_rect.bottom` only for
    /// resizable (`WS_THICKFRAME`) windows.
    ShiftFloatingBelowMenuBar {
        target_raw_rect: RECT,
        resize_height: bool,
    },
}

/// Pure eligibility filter for pre-existing non-`IsZoomed` (floating / half-snapped) windows
/// overlapping the top MenuBar band before `setup_monitor_workareas_once` runs.
///
/// Rejects toolbars/popups/overlays (`WS_EX_TOOLWINDOW`, `WS_EX_NOACTIVATE`, `WS_EX_TRANSPARENT`,
/// captionless `WS_POPUP`), tiny utility widgets (`< 120×60` px), windows whose visible top sits
/// on an upper monitor (`ext.top < mon.top - 16`), and windows already clear of the MenuBar.
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn is_preexisting_floating_overlap_candidate(
    is_zoomed: bool,
    is_true_fullscreen: bool,
    style: u32,
    ex_style: u32,
    ext_rect: RECT,
    mon_rect: RECT,
    menubar_px: i32,
) -> bool {
    if is_zoomed || is_true_fullscreen {
        return false;
    }
    if (ex_style & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0 {
        return false;
    }
    // Skip captionless floating popups / splash / HUD surfaces.
    if (style & WS_POPUP.0) != 0 && (style & WS_CAPTION.0) == 0 {
        return false;
    }
    let ext_w = ext_rect.right.saturating_sub(ext_rect.left);
    let ext_h = ext_rect.bottom.saturating_sub(ext_rect.top);
    if ext_w < 120 || ext_h < 60 {
        return false;
    }
    // Skip windows whose top edge belongs to an upper stacked display (only tail hangs down).
    if ext_rect.top < mon_rect.top.saturating_sub(16) {
        return false;
    }
    let required_top = mon_rect.top.saturating_add(menubar_px.max(1));
    ext_rect.top < required_top.saturating_sub(1)
}

/// Computes the exact one-shot startup alignment action and DWM-frame-compensated `RECT` for a
/// pre-existing window (either `IsZoomed` maximized or non-`IsZoomed` floating/half-snapped)
/// strictly inside Step 4 of [`setup_monitor_workareas_once`].
#[allow(clippy::too_many_arguments)]
pub fn compute_preexisting_startup_align_action(
    is_zoomed: bool,
    is_true_fullscreen: bool,
    style: u32,
    ex_style: u32,
    raw_rect: RECT,
    ext_rect: RECT,
    mon_rect: RECT,
    work_rect: RECT,
    menubar_px: i32,
) -> PreExistingStartupAlignAction {
    if is_true_fullscreen {
        return PreExistingStartupAlignAction::Skip;
    }
    let eff_menubar = menubar_px.max(1);
    let required_top = work_rect
        .top
        .max(mon_rect.top.saturating_add(eff_menubar))
        .min(mon_rect.bottom.saturating_sub(1));
    let work_bottom = work_rect
        .bottom
        .max(required_top.saturating_add(1))
        .min(mon_rect.bottom);

    // DWM invisible resize border insets around the visible extended frame (`clamped 0..=32 px`).
    let pad_left = ext_rect.left.saturating_sub(raw_rect.left).clamp(0, 32);
    let pad_top = ext_rect.top.saturating_sub(raw_rect.top).clamp(0, 32);
    let pad_right = raw_rect.right.saturating_sub(ext_rect.right).clamp(0, 32);
    let pad_bottom = raw_rect.bottom.saturating_sub(ext_rect.bottom).clamp(0, 32);

    if is_zoomed {
        if ext_rect.top >= required_top.saturating_sub(2) {
            return PreExistingStartupAlignAction::Skip;
        }
        let target_raw_rect = RECT {
            left: work_rect.left.saturating_sub(pad_left),
            top: required_top.saturating_sub(pad_top),
            right: work_rect.right.saturating_add(pad_right),
            bottom: work_bottom.saturating_add(pad_bottom),
        };
        return PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect,
            required_ext_top: required_top,
        };
    }

    if !is_preexisting_floating_overlap_candidate(
        false,
        false,
        style,
        ex_style,
        ext_rect,
        mon_rect,
        eff_menubar,
    ) {
        return PreExistingStartupAlignAction::Skip;
    }
    if ext_rect.top >= required_top.saturating_sub(1) {
        return PreExistingStartupAlignAction::Skip;
    }

    let dy = required_top.saturating_sub(ext_rect.top);
    let raw_h = raw_rect.bottom.saturating_sub(raw_rect.top).max(1);
    let new_raw_top = raw_rect.top.saturating_add(dy);
    let shifted_raw_bottom = new_raw_top.saturating_add(raw_h);
    let max_raw_bottom = work_bottom.saturating_add(pad_bottom);
    let is_resizable = (style & WS_THICKFRAME.0) != 0;

    let (new_raw_bottom, resize_height) = if is_resizable && shifted_raw_bottom > max_raw_bottom {
        let min_bottom = new_raw_top.saturating_add(64);
        let clamped = max_raw_bottom.max(min_bottom);
        (clamped, clamped != shifted_raw_bottom)
    } else {
        (shifted_raw_bottom, false)
    };

    PreExistingStartupAlignAction::ShiftFloatingBelowMenuBar {
        target_raw_rect: RECT {
            left: raw_rect.left,
            top: new_raw_top,
            right: raw_rect.right,
            bottom: new_raw_bottom,
        },
        resize_height,
    }
}

/// Pure eligibility + one-shot `(hwnd, topology_epoch)` claim check for Step 4 of
/// [`setup_monitor_workareas_once`].
///
/// Returns `true` strictly once per `(hwnd, topology_epoch)` when `candidate` qualifies for
/// `GetWindowPlacement` + `SetWindowPlacement`, allowing callers to drop all mutexes **before**
/// invoking cross-process Win32 APIs.
#[inline]
pub fn try_claim_preexisting_zoomed_realign(
    guard: &mut ZoomedPlacementOnceGuard,
    candidate: PreExistingZoomedCandidate,
) -> bool {
    if candidate.hwnd == 0
        || !candidate.was_zoomed_before_setup
        || !candidate.is_zoomed
        || candidate.is_true_fullscreen
    {
        return false;
    }
    let clearance_threshold = candidate
        .mon_top
        .saturating_add(candidate.menubar_px.max(1))
        .saturating_sub(2);
    if candidate.ext_top >= clearance_threshold {
        return false;
    }
    guard.try_claim(candidate.hwnd, candidate.topology_epoch)
}

/// Evaluates `candidate` against [`ZoomedPlacementOnceGuard`] and invokes `align_fn(hwnd)` at most
/// once per `(hwnd, topology_epoch)` strictly when `was_zoomed_before_setup && is_zoomed &&
/// !is_true_fullscreen && ext_top < mon_top + menubar_px - 2`.
pub fn realign_preexisting_zoomed_window_once_with<F>(
    guard: &mut ZoomedPlacementOnceGuard,
    candidate: PreExistingZoomedCandidate,
    align_fn: F,
) -> bool
where
    F: FnOnce(isize),
{
    if !try_claim_preexisting_zoomed_realign(guard, candidate) {
        return false;
    }
    align_fn(candidate.hwnd);
    true
}

/// Executes `ABM_QUERYPOS` followed by **mandatory restoration of the full `bar_rect`** before
/// `ABM_SETPOS` so Explorer cannot zero out negative-X left-monitor coordinates (e.g. `-1920`) or
/// interior stacked-monitor top coordinates (e.g. `top = 1440`).
pub fn apply_abm_query_and_setpos_with<Q, S>(
    hwnd: HWND,
    callback_msg: u32,
    bar_rect: RECT,
    mut abm_query: Q,
    mut abm_setpos: S,
) -> APPBARDATA
where
    Q: FnMut(&mut APPBARDATA),
    S: FnMut(&mut APPBARDATA),
{
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback_msg,
        uEdge: ABE_TOP,
        rc: bar_rect,
        lParam: LPARAM(0),
    };
    abm_query(&mut abd);
    // Iron Law 3.3: forcibly reassign full `bar_rect` after `ABM_QUERYPOS` so negative-X or
    // stacked interior-seam coordinates can never be clamped/zeroed before `ABM_SETPOS`!
    abd.uEdge = ABE_TOP;
    abd.rc = bar_rect;
    abm_setpos(&mut abd);
    abd
}