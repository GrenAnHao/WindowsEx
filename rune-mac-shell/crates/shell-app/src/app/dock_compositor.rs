//! Singleton migrating Dock compositor attachment, VSync hit-test/poll bridge,
//! atomic multi-monitor Dock repositioning, and Dock click execution.

mod actions;
mod attach;
mod reposition;
mod state;
mod vsync_bridge;

pub(crate) use self::actions::{execute_dock_app_click, execute_dock_app_middle_click};
pub(crate) use self::reposition::{
    DOCK_BLANK_RCLICK_SLOT, DOCK_COMPOSITOR_SLOT, DOCK_ICON_DRAIN_SLOT,
    DOCK_LIVE_MONITOR_WIDTH_DIP_BITS, MULTI_MONITOR_RECONCILE_SLOT, PENDING_DOCK_DPI_SYNC,
    PENDING_DOCK_REPOSITION, PendingDockPostAction, PendingDockReposition, enqueue_dock_reposition,
    flush_pending_menubar_reconfigure_unlocked, has_pending_dock_reposition_or_dpi_sync,
    is_escape_key_down, keep_visible_fullscreen_launchpad_topmost, prepare_dock_hwnd_unlocked,
    prepare_menubar_hwnd_unlocked, publish_live_dock_monitor_width_dip,
    reassert_non_fullscreen_menubars_topmost, reassert_visible_home_indicators_topmost,
};
#[cfg(test)]
pub(crate) use self::reposition::atomic_set_window_rect_px_unlocked;
pub(crate) use self::state::DockCompositorState;
pub(crate) use self::vsync_bridge::{
    DOCK_VSYNC_ENTER_HINT, DOCK_VSYNC_HANDLES, DOCK_VSYNC_HWND, current_dock_vsync_dpi,
    keep_open_popover_above_dock, publish_dock_vsync_dpi, run_registered_multi_monitor_reconcile,
    shell_dock_poll, shell_dock_view,
};
#[cfg(test)]
pub(crate) use self::vsync_bridge::dock_backdrop_region;
