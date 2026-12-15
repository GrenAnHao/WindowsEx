//! Pure MenuBar WorkArea reservation policies, DPI geometry, atomic establishment state,
//! fullscreen monitor fence, and one-shot startup alignment decisions.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{
    WS_CAPTION, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};

use crate::explorer_guard::are_shell_taskbars_hidden;

/// Default macOS MenuBar logical height in DIPs.
pub const DEFAULT_MENUBAR_HEIGHT_DIP: u32 = 28;

static MENUBAR_WORKAREA_ESTABLISHED: AtomicBool = AtomicBool::new(false);

/// Returns `true` after [`crate::appbar::setup_monitor_workareas_once_with_policy`] completes
/// with `reserve_top_menubar == true`, and resets to `false` on restoration or disabling.
#[inline]
pub fn is_menubar_workarea_established() -> bool {
    MENUBAR_WORKAREA_ESTABLISHED.load(Ordering::Acquire)
}

/// Updates the atomic MenuBar WorkArea establishment state.
#[inline]
pub fn set_menubar_workarea_established(established: bool) {
    MENUBAR_WORKAREA_ESTABLISHED.store(established, Ordering::Release);
}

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

/// Summary report returned by [`crate::appbar::setup_monitor_workareas_once_with_policy`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SetupMonitorWorkAreasReport {
    pub topology_epoch: u64,
    pub aborted: bool,
    pub hidden_tray_count: usize,
    pub applied_spi_monitors: usize,
    pub realigned_zoomed_windows: usize,
    pub realigned_floating_windows: usize,
}

/// Physical & logical geometry reserved by the top MenuBar strip.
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

/// Pure physical MenuBar height computation from logical DIP height and monitor `dpi_scale`.
#[inline]
pub fn compute_menubar_height_px_for_scale(height_dip: f32, dpi_scale: f32) -> i32 {
    let effective_scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    (height_dip.max(0.0) * effective_scale).round().max(1.0) as i32
}

/// Pure DPI-scaling geometry computation for a top-edge MenuBar strip.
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

/// Pure computation of ANY monitor's WorkArea rectangle reserved strictly for its top MenuBar.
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

/// Pure computation of the primary monitor WorkArea rectangle reserved strictly for the top MenuBar.
pub fn compute_primary_workarea_rect(
    monitor: RECT,
    menubar_height_dip: u32,
    dpi_y: u32,
) -> RECT {
    compute_monitor_workarea_rect(monitor, menubar_height_dip, dpi_y)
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

/// Computes the effective desired OS `rcWork` rectangle for a monitor, preserving the native
/// taskbar's `current_work_bottom` in `--keep-taskbar` (`!hide_native_taskbars`) mode when
/// `!reserve_bottom_dock` (and respecting whichever bottom edge is higher if Dock reserve is on).
#[inline]
pub fn compute_effective_workarea_for_monitor(
    mon_rect: RECT,
    dpi: u32,
    hmonitor: isize,
    is_primary: bool,
    current_work_bottom: i32,
    policy: &WorkAreaReservationPolicy,
) -> RECT {
    let mut desired =
        compute_desired_workarea_for_monitor(mon_rect, dpi, hmonitor, is_primary, policy);
    if !policy.hide_native_taskbars {
        desired.bottom = current_work_bottom
            .min(desired.bottom)
            .max(desired.top.saturating_add(1));
    }
    desired
}

/// Pure policy returning `true` when background WorkArea enforcement / drift repair should run.
#[inline]
pub fn should_enforce_policy_workarea(policy: &WorkAreaReservationPolicy) -> bool {
    (policy.hide_native_taskbars && are_shell_taskbars_hidden())
        || (!policy.hide_native_taskbars && policy.reserve_top_menubar)
}

/// Pure fullscreen fence predicate returning `true` if `SPI_SETWORKAREA` repair must skip the
/// display (any of live appbar fullscreen flag, live window ecology mode, or foreground fullscreen).
#[inline]
pub fn should_skip_drift_reconcile_for_fullscreen(
    appbar_fs: bool,
    live_mode_fs: bool,
    fg_entering_or_active_fs: bool,
) -> bool {
    appbar_fs || live_mode_fs || fg_entering_or_active_fs
}

/// Pure drift classification comparing live `current_work` against policy-desired `rcWork`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WorkAreaDriftStatus {
    Aligned,
    SuppressedSelfUpdate,
    SuppressedFullscreen,
    TopResetBySystem { actual_top: i32, required_top: i32 },
    BottomOrSideDrifted { actual: RECT, desired: RECT },
}

impl WorkAreaDriftStatus {
    #[inline]
    pub const fn needs_reapply(self) -> bool {
        matches!(
            self,
            Self::TopResetBySystem { .. } | Self::BottomOrSideDrifted { .. }
        )
    }
}

/// Pure evaluator determining whether `current_work` on a monitor drifted from `desired_work`.
pub fn evaluate_workarea_drift_pure(
    current_work: RECT,
    desired_work: RECT,
    update_in_progress: bool,
    is_fullscreen: bool,
) -> WorkAreaDriftStatus {
    if update_in_progress {
        return WorkAreaDriftStatus::SuppressedSelfUpdate;
    }
    if is_fullscreen {
        return WorkAreaDriftStatus::SuppressedFullscreen;
    }
    if current_work.top < desired_work.top {
        return WorkAreaDriftStatus::TopResetBySystem {
            actual_top: current_work.top,
            required_top: desired_work.top,
        };
    }
    if current_work != desired_work {
        return WorkAreaDriftStatus::BottomOrSideDrifted {
            actual: current_work,
            desired: desired_work,
        };
    }
    WorkAreaDriftStatus::Aligned
}

#[derive(Default)]
pub(super) struct WorkAreaEngineState {
    pub(super) topology_epoch: u64,
    pub(super) active_setup_epoch: u64,
    pub(super) fullscreen_monitors: HashSet<isize>,
    pub(super) zoomed_once: ZoomedPlacementOnceGuard,
    pub(super) active_workarea_policy: Option<WorkAreaReservationPolicy>,
}

static WORKAREA_ENGINE_STATE: OnceLock<Mutex<WorkAreaEngineState>> = OnceLock::new();

pub(super) fn workarea_engine_state() -> &'static Mutex<WorkAreaEngineState> {
    WORKAREA_ENGINE_STATE.get_or_init(|| Mutex::new(WorkAreaEngineState::default()))
}

#[inline]
pub(super) fn is_workarea_setup_aborted(
    topology_epoch: u64,
    hide_native_taskbars: bool,
    stop_flag: Option<&AtomicBool>,
) -> bool {
    if stop_flag.is_some_and(|f| f.load(Ordering::Acquire))
        || (hide_native_taskbars && !are_shell_taskbars_hidden())
    {
        return true;
    }
    workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_setup_epoch
        != topology_epoch
}

/// Mirrors the live set of `HMONITOR` handles currently in `TrueFullscreen` so WorkArea setup
/// and debounced drift repair never mutate `rcWork` on a fullscreen display.
pub fn set_appbar_fullscreen_monitors(monitors: &[isize]) {
    let mut state = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.fullscreen_monitors.clear();
    for &hmon in monitors {
        if hmon != 0 {
            state.fullscreen_monitors.insert(hmon);
        }
    }
}

/// Returns `true` when `hmonitor` is currently marked as hosting a `TrueFullscreen` window.
pub fn is_appbar_monitor_fullscreen(hmonitor: isize) -> bool {
    if hmonitor == 0 {
        return false;
    }
    workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .fullscreen_monitors
        .contains(&hmonitor)
}

pub(crate) fn set_active_workarea_policy(policy: Option<WorkAreaReservationPolicy>) {
    let mut state = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.active_workarea_policy = policy;
}

pub(crate) fn active_workarea_policy() -> Option<WorkAreaReservationPolicy> {
    workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_workarea_policy
}

/// Clears active WorkArea engine state during `emergency_restore_all`, invalidating
/// `active_setup_epoch` so any in-flight startup worker aborts immediately with 0 mutations.
pub(crate) fn emergency_clear_menubar_workareas() {
    set_menubar_workarea_established(false);
    let mut state = workarea_engine_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.active_setup_epoch = 0;
    state.fullscreen_monitors.clear();
    state.active_workarea_policy = None;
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

/// Pure one-shot startup alignment action computed strictly inside
/// [`crate::appbar::setup_monitor_workareas_once_with_policy`] for pre-existing windows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PreExistingStartupAlignAction {
    Skip,
    RealignMaximized {
        target_raw_rect: RECT,
        required_ext_top: i32,
    },
    ShiftFloatingBelowMenuBar {
        target_raw_rect: RECT,
        resize_height: bool,
    },
}

/// Pure eligibility filter for pre-existing non-`IsZoomed` windows overlapping the top MenuBar band.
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
    if (style & WS_POPUP.0) != 0 && (style & WS_CAPTION.0) == 0 {
        return false;
    }
    let ext_w = ext_rect.right.saturating_sub(ext_rect.left);
    let ext_h = ext_rect.bottom.saturating_sub(ext_rect.top);
    if ext_w < 120 || ext_h < 60 {
        return false;
    }
    if ext_rect.top < mon_rect.top.saturating_sub(16) {
        return false;
    }
    let required_top = mon_rect.top.saturating_add(menubar_px.max(1));
    ext_rect.top < required_top.saturating_sub(1)
}

/// Computes the exact one-shot startup alignment action and DWM-frame-compensated `RECT` for a
/// pre-existing window strictly inside [`crate::appbar::setup_monitor_workareas_once_with_policy`].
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

    let pad_left = ext_rect.left.saturating_sub(raw_rect.left).clamp(0, 32);
    let pad_top = ext_rect.top.saturating_sub(raw_rect.top).clamp(0, 32);
    let pad_right = raw_rect.right.saturating_sub(ext_rect.right).clamp(0, 32);
    let pad_bottom = raw_rect.bottom.saturating_sub(ext_rect.bottom).clamp(0, 32);

    if is_zoomed {
        if ext_rect.top >= required_top.saturating_sub(2) {
            return PreExistingStartupAlignAction::Skip;
        }
        return PreExistingStartupAlignAction::RealignMaximized {
            target_raw_rect: RECT {
                left: work_rect.left.saturating_sub(pad_left),
                top: required_top.saturating_sub(pad_top),
                right: work_rect.right.saturating_add(pad_right),
                bottom: work_bottom.saturating_add(pad_bottom),
            },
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
    ) || ext_rect.top >= required_top.saturating_sub(1)
    {
        return PreExistingStartupAlignAction::Skip;
    }

    let dy = required_top.saturating_sub(ext_rect.top);
    let raw_h = raw_rect.bottom.saturating_sub(raw_rect.top).max(1);
    let new_raw_top = raw_rect.top.saturating_add(dy);
    let shifted_raw_bottom = new_raw_top.saturating_add(raw_h);
    let max_raw_bottom = work_bottom.saturating_add(pad_bottom);
    let is_resizable = (style & WS_THICKFRAME.0) != 0;

    let (new_raw_bottom, resize_height) = if is_resizable && shifted_raw_bottom > max_raw_bottom {
        let clamped = max_raw_bottom.max(new_raw_top.saturating_add(64));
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

/// Pure eligibility + one-shot `(hwnd, topology_epoch)` claim check for pre-existing zoomed realign.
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

/// Evaluates `candidate` against [`ZoomedPlacementOnceGuard`] and invokes `align_fn(hwnd)` at most once.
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
