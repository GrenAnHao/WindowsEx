//! Shell Hook / WinEvent / SHChangeNotify tracking thread, coalescing, and WndProc dispatch.

mod coalescing;
mod hooks;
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
    ScreenshotWakeCallback, TrayHoverWinEventCallback, dispatch_win_event_for_test,
    is_foreground_location_dirty, is_screenshot_overlay_dirty, is_window_movesize_active,
    set_screenshot_overlay_active_hint, set_screenshot_overlay_wake_callback,
    set_tray_hover_winevent_watch, should_dispatch_tray_hover_winevent,
    take_external_foreground_zorder_dirty, take_foreground_location_dirty,
    take_pending_genie_recapture_hwnd, take_screenshot_overlay_dirty,
};
pub(crate) use hooks::current_process_id_cached;
#[cfg(test)]
pub(super) use hooks::tracker_hwnd_slot;

#[cfg(test)]
pub(super) use state::{
    TrackerMutableState, TrackerWindowState, apply_single_hwnd_record, needs_liveness_rescan,
    store_tracker_state,
};

pub use tracker::WindowTracker;

#[cfg(test)]
pub(super) use wnd_proc::tracker_wnd_proc;
