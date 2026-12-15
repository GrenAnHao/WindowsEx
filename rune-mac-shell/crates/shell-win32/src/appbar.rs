//! Top MenuBar System AppBar (`MenuBarAppBar`).
//!
//! Reserves a top-edge DPI-scaled AppBar (default `28 DIP`) across **every** attached display
//! monitor via per-monitor `SHAppBarMessage(ABM_NEW -> ABM_QUERYPOS -> ABM_SETPOS)` with `ABE_TOP`
//! plus dual-insurance per-monitor `SPI_SETWORKAREA` + immediate `GetMonitorInfoW` read-back
//! verification, so maximized Windows applications dock cleanly below the macOS-style MenuBar on
//! primary AND secondary displays (including negative-X left monitors and vertically stacked lower
//! monitors) without overlap.
//!
//! Handles `ABN_POSCHANGED`, `WM_SETTINGCHANGE(SPI_SETWORKAREA)`, and `WM_DISPLAYCHANGE`
//! automatically with self-update suppression, and registers every AppBar HWND (primary + all
//! secondary displays) with [`crate::explorer_guard::register_appbar_hwnd`] so panic / Ctrl+C /
//! escape hotkey ALWAYS executes `ABM_REMOVE` for every monitor.

mod geometry;
mod host;
mod startup_align;
mod startup_setup;
mod subclass;
mod wnd_proc;
mod workarea_drift;

#[cfg(test)]
mod tests;

pub use geometry::{
    AbnPosChangedDecision, AbnPosChangedGuard, AppBarRect, DEFAULT_MENUBAR_HEIGHT_DIP,
    PreExistingStartupAlignAction, PreExistingZoomedCandidate, WorkAreaGuardAction,
    WorkAreaReservationPolicy, ZoomedPlacementOnceGuard, apply_abm_query_and_setpos_with,
    compute_desired_workarea_for_monitor, compute_monitor_workarea_rect,
    compute_preexisting_startup_align_action, compute_primary_workarea_rect,
    compute_top_appbar_rect, decide_workarea_guard_action, is_appbar_query_rect_on_target_monitor,
    is_preexisting_floating_overlap_candidate, realign_preexisting_zoomed_window_once_with,
    should_register_abm_appbar_for_monitor, try_claim_preexisting_zoomed_realign,
};
pub use host::MenuBarAppBar;
pub use startup_setup::{
    SetupMonitorWorkAreasReport, is_preexisting_zoomed_true_fullscreen_after_workarea_setup,
    setup_monitor_workareas_once, setup_monitor_workareas_once_with_policy,
};
pub use workarea_drift::{
    is_active_workarea_drifted, reconcile_active_workareas_if_drifted,
    schedule_debounced_workarea_drift_check,
};
pub use subclass::{
    WM_MENUBAR_APPBAR_CALLBACK, install_menubar_appbar_subclass, is_appbar_monitor_fullscreen,
    set_appbar_fullscreen_monitors, unregister_menubar_appbar_hwnd,
};

pub(crate) use subclass::emergency_clear_menubar_appbars;

#[cfg(test)]
use geometry::{AbnAction, decide_abn_poschanged_action};
#[cfg(test)]
use host::{
    AppBarAppliedState, AppBarWindowState, GeometryCallback, WM_APPBAR_CALLBACK,
    borrow_appbar_state, destroy_appbar_hwnd_and_reclaim_state, invoke_appbar_callback,
    run_appbar_thread_with_abm_new, run_appbar_thread_with_abm_ops, store_appbar_state,
    take_appbar_state,
};
#[cfg(test)]
pub(crate) use workarea_drift::WORKAREA_DRIFT_RECONCILE_CALLS;
#[cfg(test)]
use workarea_drift::{
    compute_expected_drift_workarea, should_enforce_policy_workarea,
    should_skip_drift_reconcile_for_fullscreen,
};
#[cfg(test)]
use subclass::{
    claim_and_realign_zoomed_for_active_epoch_with, claim_and_realign_zoomed_unlocked_with,
    handle_menubar_abn_poschanged, is_workarea_setup_aborted, menubar_appbar_registry,
};
#[cfg(test)]
use wnd_proc::appbar_wnd_proc;