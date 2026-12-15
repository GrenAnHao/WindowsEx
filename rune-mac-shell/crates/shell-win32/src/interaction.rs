//! Deterministic interaction state machines shared between `shell-app` runtime orchestration
//! and automated Layer-3 verification tests (`interaction_fsm.rs`).

mod dock_autohide;
mod dock_long_press;
mod edge_seam;
mod edge_summon;
mod fullscreen;
mod home_indicator;
mod menu_session;
mod menubar_gesture;
#[cfg(test)]
mod tests;

pub use dock_autohide::{
    DockAutoHideDecision, DockAutoHideInput, DockAutoHideMachine,
    compute_expanded_dock_keep_open_rect_px, compute_expanded_dock_keep_open_rect_px_with_margin,
};
pub use dock_long_press::{
    DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP, DOCK_LONG_PRESS_MS, DockLongPressTracker,
};
pub use edge_seam::{
    COVERED_SEAM_STRIP_DIP, CURSOR_VELOCITY_MAX_DT_MS, CoveredSeamMotion, CoveredSeamRecallConfig,
    DEFAULT_DOCK_AUTOHIDE_DELAY_MS, DOCK_FISHEYE_HEADROOM_DIP, DOCK_PEEK_STRIP_DIP,
    HOME_INDICATOR_DOCK_HIDE_DELAY_MS, HOME_INDICATOR_FAST_FLING_VY_DIP_PER_SEC,
    HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP, HOME_INDICATOR_SEAM_RECHECK_MS, MENU_PEEK_STRIP_DIP,
    PEEK_HIDE_DELAY_MS, PEEK_KEEP_OPEN_BUFFER_DIP, PEEK_WAKE_DWELL_MS, PEEK_WAKE_STRIP_DIP,
    SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC, SEAM_RECALL_DWELL_MS, SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC,
    SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC, classify_covered_seam_motion,
    classify_covered_seam_motion_with_config, compute_cursor_velocity_dip_per_sec,
    is_cursor_at_bottom_wake_edge, is_cursor_at_top_wake_edge, is_cursor_in_covered_seam_band,
    is_cursor_in_covered_seam_band_with_dip,
};
pub use edge_summon::{
    EdgeSummonChannel, EdgeSummonConfig, EdgeSummonGate, EdgeSummonInput, EdgeSummonResult,
    EdgeSummonScenario, EdgeSummonSeamInput, SUB_OVERLAY_RELEASE_GRACE_MS, SubOverlayHoldLock,
};
pub use fullscreen::{
    FULLSCREEN_SLIDE_SETTLE_MS, FullscreenOverlayPeek, FullscreenOverlayPeekDecision,
    FullscreenOverlayPeekInput, FullscreenTransitionEvent, FullscreenTransitionMachine,
    GameModeLockState,
};
pub use home_indicator::{
    HomeIndicatorMonitorGeometry, HomeIndicatorMoveInput, HomeIndicatorWakeDecision,
    HomeIndicatorWakeMachine, compute_home_indicator_geometry,
};
pub use menu_session::{
    DragTarget, HOVER_SWITCH_CLICK_GRACE_MS, MenuSessionAction, MenuSessionEvent, MenuSessionFsm,
    MenuSessionState, MenuSessionTrigger, PopoverReleaseHit, PopoverToggleDecision,
    decide_toggle_transition,
};
pub use menubar_gesture::{
    MENU_CLICK_VS_DRAG_THRESHOLD_MS, MenuBarGestureAction, MenuBarGestureEvent, MenuBarGestureFsm,
    MenuBarGestureState,
};

#[cfg(test)]
use crate::dpi::DisplayDescriptor;
#[cfg(test)]
use crate::monitor_topology::MonitorTopology;
#[cfg(test)]
use crate::window_tracker::ScreenRectPx;
