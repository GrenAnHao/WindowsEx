//! Dual-plane window-level overlay host (`ContentModalLayer` + `TopmostFloatingLayer`),
//! layout-driven [`AnchorRect`] / [`AnchorRegistry`], global [`FocusManager`], and
//! per-[`WidgetId`] isolated interactive state controllers (`MenuInstanceState`,
//! `SaveDialogInstanceState`).
//!
//! Pure Rune (`#![forbid(unsafe_code)]`, zero Win32 deps, zero hardcoded screen coordinates).

mod dual_plane_host;
mod focus_anchor;
mod hud_slot;
mod instance_state;
mod lifecycle;
mod notification_lane;
mod transitions;

pub use dual_plane_host::{
    DualPlaneOverlayHost, NOTIFICATION_LANE_HOST_KEY, OverlayPlane, SYSTEM_HUD_SLOT_HOST_KEY,
    TOPMOST_GENERAL_HOST_KEY,
};
pub use focus_anchor::{AnchorRect, AnchorRegistry, FocusManager, WidgetId};
pub use hud_slot::{SystemHudInstance, SystemHudSlot};
pub use instance_state::{MenuInstanceState, SaveDialogInstanceState, SaveDialogPopupKind};
pub use lifecycle::{
    NOTIFICATION_DEFAULT_LIFETIME_SECS, NOTIFICATION_LANE_MARGIN_RIGHT_DIP,
    NOTIFICATION_LANE_SLIDE_X_DIP, NOTIFICATION_LANE_STACK_GAP_DIP, NOTIFICATION_LANE_TOP_GAP_DIP,
    OverlayAnchorMode, OverlayInstanceId, OverlayLifecyclePhase, SPRING_OVERLAY_LANE_ENTER,
    SPRING_OVERLAY_LANE_EXIT, SYSTEM_HUD_BOTTOM_MARGIN_DIP, SYSTEM_HUD_DEFAULT_LIFETIME_SECS,
};
pub use notification_lane::{NotificationInstance, NotificationLane};
pub use transitions::{
    MENU_CLOSE_FADE_MS, MENU_CLOSE_FADE_SECS, OVERLAY_PANEL_ENTER_ALPHA,
    OVERLAY_PANEL_ENTER_SCALE, OVERLAY_PANEL_ENTER_SECS, OVERLAY_PANEL_EXIT_SECS,
    SHEET_SLIDE_OFFSET_Y_DIP, SUBMENU_HOVER_OPEN_DELAY_MS, dismiss_all_page_overlays,
    menu_overlay_transition, notify_overlay_opened, panel_overlay_transition,
    sheet_overlay_transition,
};

#[cfg(test)]
mod tests;
