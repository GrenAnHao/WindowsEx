//! Pure-kernel multi-monitor MenuBar WorkArea engine (`SPI_SETWORKAREA(flags = 0)`),
//! reservation policy, atomic establishment state, and one-shot startup alignment.

mod engine;
mod policy;
mod startup_align;

#[cfg(test)]
mod tests;

pub use engine::{
    reconcile_active_workareas_if_drifted, schedule_debounced_workarea_drift_check,
    setup_monitor_workareas_once, setup_monitor_workareas_once_with_policy,
};
pub use policy::{
    AppBarRect, DEFAULT_MENUBAR_HEIGHT_DIP, PreExistingStartupAlignAction,
    PreExistingZoomedCandidate, SetupMonitorWorkAreasReport, WorkAreaDriftStatus,
    WorkAreaReservationPolicy, ZoomedPlacementOnceGuard, compute_desired_workarea_for_monitor,
    compute_effective_workarea_for_monitor, compute_menubar_height_px_for_scale,
    compute_monitor_workarea_rect, compute_preexisting_startup_align_action,
    compute_primary_workarea_rect, compute_top_appbar_rect, evaluate_workarea_drift_pure,
    is_appbar_monitor_fullscreen, is_menubar_workarea_established,
    is_preexisting_floating_overlap_candidate, realign_preexisting_zoomed_window_once_with,
    set_appbar_fullscreen_monitors, set_menubar_workarea_established,
    should_enforce_policy_workarea, should_skip_drift_reconcile_for_fullscreen,
    try_claim_preexisting_zoomed_realign,
};
pub use startup_align::is_preexisting_zoomed_true_fullscreen_after_workarea_setup;

pub(crate) use policy::emergency_clear_menubar_workareas;

#[cfg(test)]
pub(crate) use engine::WORKAREA_DRIFT_RECONCILE_CALLS;
#[cfg(test)]
use policy::{is_workarea_setup_aborted, workarea_engine_state};
#[cfg(test)]
use startup_align::{
    claim_and_realign_zoomed_for_active_epoch_with, claim_and_realign_zoomed_unlocked_with,
};
