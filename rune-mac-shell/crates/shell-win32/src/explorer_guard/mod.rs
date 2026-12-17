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
    any_tracked_tray_visible, is_explorer_exe_hwnd, is_own_process_hwnd, is_tracked_tray_hwnd,
    notify_tray_guard_display_change, record_tracked_tray_hwnd, rehide_visible_taskbars,
    wait_for_native_taskbar_autohide_settled,
};
pub use workarea::{
    DesktopRestoreReport, broadcast_setting_change_async, capture_original_workarea_once,
    compute_zoomed_window_pos_rect, effective_zoomed_visible_rect, emergency_restore_all,
    is_spi_action_allowed_for_hwnd_broadcast, is_zoomed_window_intruding_reserved_workarea,
    is_zoomed_window_intruding_reserved_workarea_with_raw, is_workarea_update_in_progress,
    query_all_monitor_workareas, query_monitor_workarea, query_primary_workarea,
    realign_intruding_maximized_windows_on_monitor, refresh_maximized_windows,
    refresh_maximized_windows_on_monitor, register_appbar_hwnd,
    register_extra_emergency_restore_hook, restore_all_original_workareas,
    restore_desktop_environment_now, restore_original_tray_state, restore_original_workarea,
    sanitize_captured_monitor_workarea, trim_process_working_set, unregister_appbar_hwnd,
};
pub(crate) use workarea::{
    WorkAreaReentrancyGuard, are_shell_taskbars_hidden, compute_zoomed_frame_insets,
    mark_workarea_modified, query_monitor_info, read_window_raw_and_ext_rects, rect_tuple,
    register_hidden_hwnd, send_workarea_setting_change_and_placement_with,
    set_kernel_workarea_silent, unregister_hidden_hwnd,
};

#[cfg(test)]
#[allow(unused_imports)]
use tray_cloak::{
    SavedTrayCloakBaseline, SavedTrayLayeredAttrs, hide_native_trays_now,
    is_tray_cloak_already_active, repair_orphaned_tray_cloak, sanitize_tray_cloak_baseline,
};
#[cfg(test)]
#[allow(unused_imports)]
use tray_guard::{
    TRAY_GUARD_SKIP_OWN_PROCESS, TRAY_WIN_EVENT_PROMOTE_CALLS, TaskbarKeepHiddenGuard,
    clear_tracked_tray_hwnds, enforce_tray_target_on_win_event, is_discoverable_explorer_tray_hwnd,
    is_explorer_exe_path, resolve_root_tray_target_hwnd,
    resolve_tray_target_hwnd, tray_keep_hidden_win_event_proc, verify_tracked_taskbars_hidden_fast,
};
#[cfg(test)]
#[allow(unused_imports)]
use workarea::{
    EXTRA_EMERGENCY_RESTORE_HOOKS, HID_SHELL_WINDOWS, SETTING_CHANGE_BROADCAST_TIMEOUT_MS,
    registry, run_extra_emergency_restore_hooks, wait_for_tray_guard_exit,
};
