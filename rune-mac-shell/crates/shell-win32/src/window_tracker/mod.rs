//! Live Windows Taskbar Window Model, Shell Hook / WinEvent Tracking, Pinned `.lnk`
//! Shortcut Merging, Window Activation/Minimize Toggle, and System Status APIs.

mod actions;
mod enumerate;
mod events;
mod fullscreen;
mod geometry;
mod registry;
mod system_status;

pub use actions::{
    CycleWindowCandidate, activate_or_toggle_app, close_all_windows,
    close_all_windows_for_app_hwnd, cycle_foreground_app_windows, force_grant_window_foreground,
    force_quit_app, force_quit_app_by_hwnd, launch_new_window, launch_new_window_with_result,
    launch_path_deelevated, launch_path_deelevated_with_result, minimize_all_windows,
    minimize_all_windows_for_app_hwnd, promote_launched_window_to_foreground, quit_app,
    quit_pids_safely, restore_window_preserve_others, select_next_cycle_window,
};
pub(crate) use actions::{
    activate_non_minimized_hwnd, focus_window_hwnd, post_polite_close_to_hwnd,
};

pub use enumerate::{
    DockAppEntry, DockOrderTracker, DockSnapshot, DockWindowItem, ForegroundInfo,
    ForegroundWindowProps, PinnedShortcut, RunningWindowInfo, ShortcutTargetMeta,
    WindowFilterInput, best_pinned_match, canonical_app_family_stem, enumerate_taskbar_windows,
    extract_app_install_dirs, extract_msix_package_family_name, extract_profile_directory_arg,
    extract_squirrel_process_start_arg, get_foreground_hwnd_fast, get_foreground_info,
    has_tasklist_deleted_prop,
    is_eligible_foreground_menubar_window, is_empty_immersive_shell_host,
    is_file_explorer_identity, is_manageable_foreground_window, is_packaged_msix_aumid,
    is_protected_windows_apps_package_path, is_shell_desktop_or_taskbar_class,
    is_taskbar_eligible_window, is_taskbar_eligible_window_with_props,
    load_pinned_shortcuts_from_dir, load_pinned_taskbar_shortcuts, merge_pinned_and_running,
    native_file_explorer_name, normalize_explorer_display_title, normalize_helper_exe_path,
    normalize_path_key, pinned_match_score, query_hwnd_exe_path_cached,
    query_process_exe_path_cached, resolve_app_family_stem, resolve_shortcut_target_meta,
    safe_dock_launch_path, squirrel_stub_matches,
};
pub(crate) use enumerate::{
    has_window_title_nonblocking, normalize_app_id, query_process_exe_and_aumid,
    query_window_aumid, read_window_class,
};
#[allow(unused_imports)]
pub(crate) use enumerate::read_window_title_nonblocking;

pub use events::{
    CoalescedWinEventBatch, HSHELL_FLASH_CODE, ScreenshotWakeCallback, TrayHoverWinEventCallback,
    WINEVENT_FRAME_COALESCE_MS, WinEventFrameCoalescer, WindowFlashEvent, WindowTracker,
    active_screenshot_overlay_hwnd_hint, dispatch_win_event_for_test, is_effective_drag_active,
    is_focus_or_minimize_win_event, is_foreground_location_dirty,
    is_screenshot_overlay_active_hint, is_screenshot_overlay_dirty, is_shell_flash_code,
    is_window_movesize_active, poll_and_heal_drag_state, resolve_flash_event_for_snapshot,
    set_active_screenshot_overlay_hwnd_hint, set_screenshot_overlay_active_hint,
    set_screenshot_overlay_wake_callback, set_tray_hover_winevent_watch,
    should_accept_winevent_entry, should_dispatch_tray_hover_winevent,
    take_external_foreground_zorder_dirty, take_foreground_location_dirty,
    take_pending_genie_recapture_hwnd, take_pending_geometry_requires_full_scan,
    take_pending_moved_with_size_flag, take_screenshot_overlay_dirty,
};
pub(crate) use events::current_process_id_cached;

pub use fullscreen::{
    ForegroundWindowDiag, ImmersiveHideInput, MonitorEcologySnapshot, MonitorWindowMode,
    MonitorWindowProbe, ScreenshotOverlayProbe, ScreenshotOverlayState,
    classify_monitor_window_modes, classify_window_ecology, detect_active_screenshot_overlay,
    evaluate_immersive_hide, has_maximized_dwm_frame_overhang, is_bottom_aero_snap_rect,
    is_capture_tool_exe, is_clip_rect_confined_to_window, is_foreground_maximized_on_primary,
    is_fullscreen_capture_overlay_candidate, is_known_screenshot_tool_exe,
    is_menubar_workarea_established, is_monitor_fullscreen, is_native_popup_menu_open,
    is_non_screenshot_system_shell_exe, is_primary_monitor_fullscreen,
    is_screenshot_or_overlay_exe, is_screenshot_overlay_class,
    is_screenshot_overlay_hwnd_still_active, is_transient_unreserved_maximized_window,
    is_true_fullscreen_window_on_monitor, is_true_fullscreen_window_on_monitor_for_class,
    is_true_fullscreen_window_on_monitor_with_policy, probe_foreground_window_mode,
    query_active_focus_monitor, query_active_screenshot_overlay, query_foreground_window_diag,
    query_immersive_hide_snapshot, query_monitor_window_modes, query_window_ecology,
    rect_covers_monitor, rect_covers_monitor_with_tolerance, set_menubar_workarea_established,
};
pub(crate) use fullscreen::{is_wallpaper_engine_or_lively_exe, query_visible_external_pid};

pub use geometry::{
    DEFAULT_WINDOW_RESIZE_MAX_MS, DEFAULT_WINDOW_RESIZE_MIN_MS, DesktopWindowPlacement,
    DockDodgeContext, DodgeWindowCandidate, OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX, ScreenRectPx,
    WindowResizeAnimator, apply_window_placement_on_usable_desktop,
    compute_usable_desktop_window_rect, compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_from_rects, evaluate_should_dodge_maximized_windows,
    evaluate_should_dodge_windows, get_cursor_pos_px, interpolate_window_rect,
    query_primary_usable_desktop_rect, query_usable_desktop_rect_for_hwnd,
    query_usable_desktop_rect_for_hwnd_on_active_dock, rect_overlaps_dock_resting_zone,
    rect_spans_workarea_height, usable_desktop_rect, usable_desktop_rect_for_monitor,
};

pub use registry::{
    TrackedWindowRecord, WindowLifecycleCallback, WindowLifecycleEvent, WindowRegistry,
    WindowUpsertOutcome,
};

pub use system_status::{
    FastTelemetrySample, SystemLocale, SystemStatus, detect_system_locale,
    detect_system_locale_is_zh, format_macos_datetime, format_macos_datetime_for_locale,
    format_macos_datetime_localized, format_macos_datetime_parts,
    format_macos_datetime_parts_for_locale, get_system_status, get_system_status_for_locale,
    get_system_status_localized, local_timezone_city_label, local_utc_offset_secs,
    query_user_preferred_ui_languages, sample_fast_cpu_memory_battery,
};

#[cfg(test)]
mod tests;
