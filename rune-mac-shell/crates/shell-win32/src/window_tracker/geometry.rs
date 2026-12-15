//! Pure and Win32-backed window geometry for the macOS-style shell: screen rectangles and resize
//! animation (`resize`), and usable-desktop placement plus pure Smart Dodge predicates (`placement`).

mod placement;
mod resize;

pub use placement::{
    DesktopWindowPlacement, DockDodgeContext, DodgeWindowCandidate,
    apply_window_placement_on_usable_desktop, compute_usable_desktop_window_rect,
    evaluate_should_dodge_maximized_windows, evaluate_should_dodge_windows,
    query_primary_usable_desktop_rect, query_usable_desktop_rect_for_hwnd,
    query_usable_desktop_rect_for_hwnd_on_active_dock, rect_overlaps_dock_resting_zone,
    rect_spans_workarea_height, usable_desktop_rect, usable_desktop_rect_for_monitor,
};
pub use resize::{
    DEFAULT_WINDOW_RESIZE_MAX_MS, DEFAULT_WINDOW_RESIZE_MIN_MS, OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX,
    ScreenRectPx, WindowResizeAnimator, compute_window_resize_duration_ms,
    compute_window_resize_duration_ms_from_rects, get_cursor_pos_px, interpolate_window_rect,
};
