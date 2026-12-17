//! Pure-kernel multi-monitor MenuBar WorkArea engine (`SPI_SETWORKAREA(flags = 0)`),
//! reservation policy, atomic establishment state, and one-shot startup alignment.

mod engine;
mod policy;
mod primary_abm;
mod startup_align;

#[cfg(test)]
mod tests;

pub use engine::{
    is_active_workarea_drifted_fast, reconcile_active_workareas_if_drifted,
    schedule_debounced_workarea_drift_check, setup_monitor_workareas_once,
    setup_monitor_workareas_once_with_policy,
};
pub use policy::{
    AppBarRect, DEFAULT_MENUBAR_HEIGHT_DIP, PreExistingStartupAlignAction,
    PreExistingZoomedCandidate, SetupMonitorWorkAreasReport, WORKAREA_CONTEST_BACKOFF_MS,
    WORKAREA_CONTEST_WINDOW_MS, WORKAREA_MAX_REPAIRS_PER_WINDOW, WorkAreaDriftCircuitBreaker,
    WorkAreaDriftStatus, WorkAreaReservationPolicy, ZoomedPlacementOnceGuard,
    compute_desired_workarea_for_monitor, compute_effective_workarea_for_monitor,
    compute_menubar_height_px_for_scale, compute_monitor_workarea_rect,
    compute_preexisting_startup_align_action, compute_primary_workarea_rect,
    compute_top_appbar_rect, evaluate_workarea_drift_pure, is_appbar_monitor_fullscreen,
    is_menubar_workarea_established, is_preexisting_floating_overlap_candidate,
    realign_preexisting_zoomed_window_once_with, set_appbar_fullscreen_monitors,
    set_menubar_workarea_established, should_enforce_policy_workarea,
    should_run_startup_align_for_monitor, should_skip_drift_reconcile_for_fullscreen,
    try_claim_preexisting_zoomed_realign,
};
pub use primary_abm::{
    WM_MENUBAR_APPBAR_CALLBACK, apply_abm_query_and_setpos_with, install_menubar_appbar_subclass,
    needs_primary_abm_reregister, should_use_primary_abm_appbar,
    unregister_primary_menubar_appbar,
};
pub use startup_align::is_preexisting_zoomed_true_fullscreen_after_workarea_setup;

pub(crate) use engine::{notify_observed_monitor_workarea, schedule_workarea_drift_check_after_ms};
pub(crate) use policy::emergency_clear_menubar_workareas;

#[cfg(test)]
pub(crate) use engine::{
    WORKAREA_DRIFT_RECONCILE_CALLS, compute_trailing_drift_deadline_ms,
    swap_last_workarea_drift_reconcile_ms_for_test,
};
#[cfg(test)]
pub(crate) use policy::set_active_workarea_policy;
#[cfg(test)]
use policy::{is_workarea_setup_aborted, workarea_engine_state};
#[cfg(test)]
use startup_align::{
    claim_and_realign_zoomed_for_active_epoch_with, claim_and_realign_zoomed_unlocked_with,
};
