//! Zero-lag `WM_NCHITTEST` air click-through via `comctl32` `SetWindowSubclass`.
//!
//! Full-width transparent Dock windows reserve vertical headroom above the floating Dock pill
//! for spring magnification and hover tooltips. Without custom hit-testing, the empty transparent
//! "air" above and beside the pill would intercept clicks meant for underlying desktop windows.
//!
//! [`ClickThroughSubclass`] intercepts `WM_NCHITTEST` directly on the UI thread, converts screen
//! coordinates to client coordinates via `ScreenToClient`, and immediately returns
//! `HTTRANSPARENT` (`-1`) whenever the cursor lies outside [`InteractiveHitRegions`].


mod dock_subclass;
mod geometry;
mod guards;
mod menu_surface;
mod menu_surface_handlers;
mod setting_change;
#[cfg(test)]
mod tests;

pub use dock_subclass::{
    ClickThroughSubclass, DockDragCancelHook, DockDragCaptureCancelReason, DockDragCaptureHandle,
    DockDropFilesEvent, DockSurfaceEvent, DockSurfaceEventHook, set_drag_accept_files,
};
pub use geometry::{
    InteractiveHitRegions, PointerModifiers, RectPx, current_pointer_modifiers,
    decode_lparam_screen_xy, is_alt_key_down, is_any_mouse_button_down, is_left_mouse_button_down,
    sample_cursor_client_dip, sample_cursor_client_px, sync_cursor_screen_point,
};
pub(crate) use geometry::validate_and_complete_paint;
pub use guards::{
    DOCK_ANIM_TIMER_ID, DOCK_ANIM_TIMER_INTERVAL_MS, DOCK_LONG_PRESS_DRAG_THRESHOLD_DIP,
    DOCK_LONG_PRESS_MS, DOCK_LONG_PRESS_TIMER_ID, PendingDpiReposition, PendingDpiSlot,
    PendingGeometryChange, RepositionGuard, WM_APP_STATE_UPDATED, is_repositioning_hwnd,
    post_wm_app_state_updated,
};
pub(crate) use guards::{DpiSyncGuard, is_applying_dpi_sync};
pub use menu_surface::{
    DisplayChangeHook, MenuSurfaceEvent, MenuSurfaceEventHook, MenuSurfaceSubclass,
};
pub use setting_change::{
    DisplayChangeKind, SettingChangeEvent, SettingChangeKind, is_client_area_animation_enabled,
};

#[cfg(test)]
#[allow(unused_imports)]
use dock_subclass::{decode_utf16_nul_truncated, decode_utf16_ptr_bounded, exceeds_drag_threshold};
#[cfg(test)]
#[allow(unused_imports)]
use geometry::{AtomicHitCache, modifiers_from_mouse_wparam};
#[cfg(test)]
#[allow(unused_imports)]
use guards::{
    AtomicOptionalRectPx, HWND_GUARD_SLOTS, HwndGuardTable, MK_CONTROL_MASK, MK_LBUTTON_MASK,
    MK_RBUTTON_MASK, MK_SHIFT_MASK, decode_wm_dpichanged, decode_wm_windowpos,
    normalize_client_rect_for_hwnd,
};
#[cfg(test)]
#[allow(unused_imports)]
use menu_surface::decode_setting_change_area;
