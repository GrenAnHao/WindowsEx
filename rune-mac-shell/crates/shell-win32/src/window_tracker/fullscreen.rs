//! Fullscreen, maximized/snap, focus-monitor, and immersive cursor/D3D detection.

mod focus_and_monitors;
mod immersive;
mod monitor_modes;
mod predicates;
mod screenshot_overlay;

pub use focus_and_monitors::{
    FullscreenMonitorWindow, evaluate_fullscreen_monitor_ids, fullscreen_monitor_ids,
    fullscreen_monitor_ids_ignoring, is_foreground_maximized_on_primary, is_monitor_fullscreen,
    is_native_popup_menu_open, is_primary_monitor_fullscreen, probe_foreground_window_mode,
    query_active_focus_monitor,
};
pub use immersive::{
    ImmersiveHideInput, evaluate_immersive_hide, is_clip_rect_confined_to_window,
    query_immersive_hide_snapshot,
};
pub use monitor_modes::{
    MonitorEcologySnapshot, MonitorWindowMode, MonitorWindowProbe, classify_monitor_window_modes,
    classify_window_ecology, query_monitor_window_modes, query_window_ecology,
};
pub use predicates::{
    is_bottom_aero_snap_rect, is_known_screenshot_tool_exe, is_menubar_workarea_established,
    is_screenshot_or_overlay_exe, is_transient_unreserved_maximized_window,
    is_true_fullscreen_window_on_monitor, is_true_fullscreen_window_on_monitor_with_policy,
    rect_covers_monitor, rect_covers_monitor_with_tolerance, set_menubar_workarea_established,
};
pub use screenshot_overlay::{
    ScreenshotOverlayProbe, ScreenshotOverlayState, detect_active_screenshot_overlay,
    is_screenshot_overlay_class, is_screenshot_overlay_hwnd_still_active,
    query_active_screenshot_overlay,
};
#[allow(unused_imports)]
pub(crate) use predicates::is_wallpaper_engine_or_lively_exe;
