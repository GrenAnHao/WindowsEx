//! External system-tray custom flyout detector (`ExternalTrayPopupDetector`), pure hover timing
//! protocol orchestrator (`TrayHoverProtocolFsm`), click-triggered MenuBar alignment FSM
//! (`TrayMenuMenubarAlignFsm`), and thin Win32 top-level window snapshot helper.
//!
//! All classification and timing logic in this module is 100% pure and deterministic so every
//! preemption, anti-flash, and `NIN_POPUPCLOSE` cursor-protection rule can be unit-tested without
//! external GUI apps or real sleeps.

mod constants;
mod detector;
mod hover_fsm;
mod menu_align;
#[cfg(test)]
mod tests;
mod win32_snapshot;

pub use constants::{
    EXTERNAL_POPUP_MIN_EXTENT_PX, EXTERNAL_POPUP_REENTER_ABOVE_MENUBAR_TOL_DIP,
    EXTERNAL_POPUP_REENTER_BELOW_MENUBAR_MAX_DIP, EXTERNAL_POPUP_RELOCATED_MAX_DIST_DIP,
    TRAY_HOVER_MOVE_THROTTLE_MS, TRAY_HOVER_NIN_POPUPOPEN_DELAY_MS,
    TRAY_POPUP_WS_CAPTION_OR_THICKFRAME, TRAY_POPUP_WS_EX_APPWINDOW, TRAY_POPUP_WS_EX_NOACTIVATE,
    TRAY_POPUP_WS_EX_TOOLWINDOW, TRAY_POPUP_WS_POPUP, TRAY_TOOLTIP_COLD_DELAY_MS,
    TRAY_TOOLTIP_KNOWN_FLYOUT_DELAY_MS, TRAY_TOOLTIP_SWITCH_DELAY_MS,
    WINEVENT_OBJECT_LOCATIONCHANGE, WINEVENT_OBJECT_SHOW, WINEVENT_SYSTEM_MENUPOPUPSTART,
};
pub use detector::{
    DetectedExternalPopup, ExternalPopupMatchKind, ExternalTrayPopupDetector, HoverGeoContext,
    TopLevelWindowInfo,
};
pub use hover_fsm::{
    TrayHoverEnterInput, TrayHoverProtocolAction, TrayHoverProtocolFsm, TrayHoverTimingConfig,
};
pub use menu_align::{
    TRAY_CLICK_MENU_ALIGN_GAP_PX, TRAY_CLICK_MENU_ALIGN_MAX_MOVES_PER_HWND,
    TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP, TRAY_CLICK_MENU_ALIGN_RECORRECT_WINDOW_MS,
    TRAY_CLICK_MENU_ALIGN_TOLERANCE_PX, TRAY_CLICK_MENU_ALIGN_WINDOW_MS, TrayMenuAlignEvent,
    TrayMenuAlignMove, TrayMenuMenubarAlignFsm, compute_tray_popup_anchor_origin,
    is_tray_menu_align_candidate,
};
pub use win32_snapshot::snapshot_tray_top_level_windows;

#[cfg(test)]
use std::collections::HashSet;
#[cfg(test)]
use crate::tray::TrayStableKey;
#[cfg(test)]
use crate::window_tracker::ScreenRectPx;
