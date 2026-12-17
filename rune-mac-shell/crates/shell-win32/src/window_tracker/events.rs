//! Shell Hook / WinEvent / SHChangeNotify tracking thread, coalescing, and WndProc dispatch.

mod coalescing;
mod hooks;
mod screenshot_hints;
mod state;
mod tracker;
mod wnd_proc;

pub use coalescing::{
    CoalescedWinEventBatch, HSHELL_FLASH_CODE, WINEVENT_FRAME_COALESCE_MS, WinEventFrameCoalescer,
    WindowFlashEvent, is_focus_or_minimize_win_event, is_shell_flash_code,
    resolve_flash_event_for_snapshot, should_accept_winevent_entry,
};
#[cfg(test)]
pub(super) use coalescing::{
    GEOMETRY_COALESCE_MS, GEOMETRY_TIMER_ID, GeometryCoalescer, HSHELL_RUDEAPPACTIVATED,
    REFRESH_TIMER_ID, WM_TRACKER_GEOMETRY, WM_TRACKER_SHELL_CHANGE, WM_TRACKER_WINEVENT,
    is_geometry_win_event, is_lifecycle_win_event, record_geometry_rect_change,
    should_ignore_win_event_window,
};

pub use hooks::{
    TrayHoverWinEventCallback, dispatch_win_event_for_test, is_effective_drag_active,
    is_foreground_location_dirty, is_window_movesize_active, poll_and_heal_drag_state,
    set_tray_hover_winevent_watch, should_dispatch_tray_hover_winevent,
    take_external_foreground_zorder_dirty, take_foreground_location_dirty,
    take_pending_genie_recapture_hwnd, take_pending_geometry_requires_full_scan,
    take_pending_moved_with_size_flag,
};
pub use screenshot_hints::{
    ScreenshotWakeCallback, active_screenshot_overlay_hwnd_hint,
    is_screenshot_overlay_active_hint, is_screenshot_overlay_dirty,
    set_active_screenshot_overlay_hwnd_hint, set_screenshot_overlay_active_hint,
    set_screenshot_overlay_wake_callback, take_screenshot_overlay_dirty,
};
#[cfg(test)]
pub(super) use screenshot_hints::should_wake_screenshot_overlay_on_teardown_event;
pub(crate) use hooks::current_process_id_cached;
#[cfg(test)]
#[allow(unused_imports)]
pub(super) use hooks::{
    SYNTHETIC_DRAG_WINDOW_MS, is_synthetic_drag_active_for_test, reset_hooks_state_for_test,
    set_synthetic_drag_test_overrides, take_drag_start_size_changed, tracker_hwnd_slot,
    try_advance_synthetic_drag_streak_at,
};

#[cfg(test)]
pub(super) use state::{
    TrackerMutableState, TrackerWindowState, apply_single_hwnd_record, needs_liveness_rescan,
    store_tracker_state,
};

pub use tracker::WindowTracker;

#[cfg(test)]
pub(super) use wnd_proc::tracker_wnd_proc;
