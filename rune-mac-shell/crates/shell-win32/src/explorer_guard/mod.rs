//! Safety Guard #1 (`ExplorerGuard`): safely hides Windows Explorer taskbar and
//! optional desktop icon list without EVER terminating `explorer.exe`, and guarantees
//! idempotent restoration on drop, panic, console Ctrl+C/close/logoff/shutdown, and
//! global `Ctrl + Alt + Shift + Q` escape hotkey.

mod guard;
mod hotkeys;
#[cfg(test)]
pub(crate) mod tests;
mod tray_cloak;
mod tray_guard;
mod workarea;

pub use guard::{
    DiscoveredTrayCandidate, ExplorerGuard, ExplorerGuardOptions, TrayHideRestoreLedger,
    capture_desktop_wallpaper_bgra, collect_explorer_tray_hwnds_pure, compute_bgra_mean_luma,
    find_all_tray_hwnds, find_desktop_listview_hwnd,
};
pub use hotkeys::{
    ESCAPE_HOTKEY_ID, ESCAPE_HOTKEY_VK, EscapeHotkeyListener, GlobalHotkeyListener, HotkeySpec,
    InstanceReplaceListener, InstanceStartupLock, SPOTLIGHT_DEFAULT_VK, SPOTLIGHT_HOTKEY_ID,
    is_previous_shell_instance_active, parse_hotkey_spec, register_escape_hotkey,
    signal_previous_shell_instance, unregister_escape_hotkey,
};
pub use tray_guard::{find_explorer_primary_tray_hwnd, shell_owner_pid, workarea_epoch};
pub(crate) use tray_cloak::{
    cloak_tray_hwnd_transparent, is_native_tray_borrowed, with_native_tray_borrow,
};
pub(crate) use tray_guard::{
    is_discoverable_explorer_tray_hwnd, is_own_process_hwnd, notify_tray_guard_display_change,
    record_tracked_tray_hwnd, rehide_visible_taskbars, wait_for_native_taskbar_autohide_settled,
};
pub use workarea::{
    DesktopRestoreReport, MonitorWorkAreaApplyReport, MonitorWorkAreaTarget, WorkAreaDriftReason,
    apply_monitor_workareas, broadcast_setting_change_async, capture_original_workarea_once,
    compute_menubar_height_px, compute_menubar_height_px_for_scale,
    compute_monitor_menubar_work_rect, compute_topology_menubar_work_rects,
    compute_zoomed_window_pos_rect, emergency_restore_all, enforce_all_monitors_menubar_workarea,
    enforce_all_monitors_menubar_workarea_verified, enforce_monitor_workarea,
    enforce_primary_workarea, evaluate_monitor_workarea_drift, find_drifted_monitors,
    guard_workarea_against_reset, is_spi_action_allowed_for_hwnd_broadcast,
    is_workarea_update_in_progress, query_all_monitor_workareas, query_monitor_workarea,
    query_primary_workarea, refresh_maximized_windows, refresh_maximized_windows_on_monitor,
    register_appbar_hwnd, register_extra_emergency_restore_hook, restore_all_original_workareas,
    restore_desktop_environment_now, restore_original_tray_state, restore_original_workarea,
    sanitize_captured_monitor_workarea, trim_process_working_set, unregister_appbar_hwnd,
};
pub(crate) use workarea::{
    WorkAreaReentrancyGuard, are_shell_taskbars_hidden, mark_workarea_modified,
    refresh_original_workarea_for_display_change, register_hidden_hwnd, unregister_hidden_hwnd,
};

#[cfg(test)]
#[allow(unused_imports)]
use tray_cloak::{
    SavedTrayCloakBaseline, SavedTrayLayeredAttrs, hide_native_trays_now,
    repair_orphaned_tray_cloak, sanitize_tray_cloak_baseline,
};
#[cfg(test)]
#[allow(unused_imports)]
use tray_guard::{
    TRAY_GUARD_LOCATION_PID, TRAY_GUARD_SKIP_OWN_PROCESS, TRAY_WIN_EVENT_PROMOTE_CALLS,
    TaskbarKeepHiddenGuard, clear_tracked_tray_hwnds, enforce_tray_target_on_win_event,
    is_explorer_exe_path, is_tracked_tray_hwnd, resolve_root_tray_target_hwnd,
    resolve_tray_target_hwnd, tray_keep_hidden_win_event_proc,
    verify_tracked_taskbars_hidden_fast,
};
#[cfg(test)]
#[allow(unused_imports)]
use workarea::{
    EXTRA_EMERGENCY_RESTORE_HOOKS, HID_SHELL_WINDOWS, SETTING_CHANGE_BROADCAST_TIMEOUT_MS,
    registry, run_extra_emergency_restore_hooks, wait_for_tray_guard_exit,
};
