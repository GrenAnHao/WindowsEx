mod enforce;
mod geometry;
mod registry;
mod restore;

pub use enforce::{
    MonitorWorkAreaApplyReport, apply_monitor_workareas, broadcast_setting_change_async,
    compute_zoomed_window_pos_rect, enforce_all_monitors_menubar_workarea,
    enforce_all_monitors_menubar_workarea_verified, enforce_monitor_workarea,
    enforce_primary_workarea, guard_workarea_against_reset,
    is_spi_action_allowed_for_hwnd_broadcast, refresh_maximized_windows,
    refresh_maximized_windows_on_monitor, trim_process_working_set,
};
#[cfg(test)]
pub(super) use enforce::SETTING_CHANGE_BROADCAST_TIMEOUT_MS;
pub use geometry::{
    MonitorWorkAreaTarget, WorkAreaDriftReason, capture_original_workarea_once,
    compute_menubar_height_px, compute_menubar_height_px_for_scale,
    compute_monitor_menubar_work_rect, compute_topology_menubar_work_rects,
    evaluate_monitor_workarea_drift, find_drifted_monitors, query_all_monitor_workareas,
    query_monitor_workarea, query_primary_workarea, sanitize_captured_monitor_workarea,
};
pub(crate) use geometry::refresh_original_workarea_for_display_change;
pub use registry::{
    is_workarea_update_in_progress, register_appbar_hwnd, register_extra_emergency_restore_hook,
    unregister_appbar_hwnd,
};
pub(crate) use registry::{
    WorkAreaReentrancyGuard, are_shell_taskbars_hidden, mark_workarea_modified,
    register_hidden_hwnd, unregister_hidden_hwnd,
};
pub(super) use registry::{HID_SHELL_WINDOWS, HOOKS_INSTALLED, push_unique, registry};
#[cfg(test)]
pub(super) use registry::{
    EXTRA_EMERGENCY_RESTORE_HOOKS, run_extra_emergency_restore_hooks,
};
pub use restore::{
    DesktopRestoreReport, emergency_restore_all, restore_all_original_workareas,
    restore_desktop_environment_now, restore_original_tray_state, restore_original_workarea,
};
#[cfg(test)]
pub(super) use restore::wait_for_tray_guard_exit;
pub(super) use restore::{
    backup_and_enable_native_taskbar_autohide, console_ctrl_handler, restore_single_hwnd,
};
