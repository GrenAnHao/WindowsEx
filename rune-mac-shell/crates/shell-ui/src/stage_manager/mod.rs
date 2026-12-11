//! Pure-Rust Stage Manager kernel (`crates/shell-ui/src/stage_manager/`).
//!
//! Zero `windows*` dependencies (`#![forbid(unsafe_code)]`): houses the interruptible 2nd-order
//! spring physics, Left/Right edge-pivoted single-axis 3D perspective projection, dual-mode card
//! parallax layout, overlapping positive-depth app icon badge solver, deterministic multi-monitor
//! grouping FSM, WGSL shaders, and headless `wgpu` preview renderer.

pub mod fan_layout;
pub mod fsm;
mod fsm_fan_ops;
mod fsm_ops;
pub mod fsm_types;
pub mod layout;
pub mod matrix3d;
pub mod preview_flight;
pub mod preview_renderer;
pub mod spring;

#[cfg(test)]
mod tests;

/// WGSL source for the single-pass 3D window card shader (homogeneous `w_clip`, `fwidth`
/// analytical AA, directional rim highlight, exponential soft shadow with `< 0.012` cutoff).
pub const CARD_3D_WGSL: &str = include_str!("shaders/card_3d.wgsl");

/// WGSL source for the positive-depth `Texture2DArray` app badge shader (14% padded quad +
/// `LOD 2.5` contour silhouette shadow).
pub const BADGE_ICON_WGSL: &str = include_str!("shaders/badge_icon.wgsl");

pub use fan_layout::{
    STAGE_FAN_BASE_CENTER_INSET_DIP, STAGE_FAN_CARD_BASE_H_DIP, STAGE_FAN_CARD_BASE_W_DIP,
    STAGE_FAN_EDGE_PIVOT_INSET_DIP, STAGE_SIDEBAR_DRAG_MAGNET_Y_DIP,
    STAGE_SIDEBAR_DRAG_TO_DESKTOP_DIST_DIP, STAGE_SIDEBAR_GAP_DIVIDER_W_DIP, StageFanCardInput,
    StageFanCardSolved, StageFanGroupParams, StageFanGroupSolved, StageFanHitSlotPx,
    StageFanIconSolved, StageFanWindowHitPx, compute_expanded_sidebar_width_dip,
    hit_test_sidebar_fan_px, sidebar_base_center_x_dip, sidebar_edge_pivot_x_dip,
    solve_stage_fan_group,
};
pub use fsm::StageManagerEngine;
pub use fsm_types::{
    MonitorStageLayoutHint, MonitorWorkspace, STAGE_DESKTOP_REVEAL_MAX_MOVE_PX,
    STAGE_DOCK_SNAP_BAND_DIP, STAGE_DRAG_OUT_MERGE_DIP, STAGE_FLIGHT_LANDING_GUARD_MS,
    STAGE_FLIGHT_START_GUARD_MS, STAGE_SELF_MUTATION_GUARD_MS, STAGE_SIDEBAR_MAX_VISIBLE_GROUPS,
    StageAnimMode, StageEffect, StageGroup, StageId, StageManagerConfig, StageMoveContext,
    StageSpringPreset, StageWindowRecord,
};
pub use layout::{
    PhysicalFlightFrame, STAGE_BADGE_QUAD_PAD_RATIO, STAGE_BADGE_SHADOW_MARGIN_DIP,
    STAGE_CARD_CORNER_RADIUS_DESK_DIP, STAGE_CARD_CORNER_RADIUS_SIDE_DIP,
    STAGE_CARD_SHADOW_MARGIN_DIP, STAGE_FLIGHT_PIXEL_SNAP_TC, STAGE_FLIGHT_PIXEL_SNAP_VEL_EPS,
    STAGE_GROUP_MAX_VISIBLE_BADGES, STAGE_GROUP_MAX_VISIBLE_CARDS, STAGE_MODE_B_MIN_CARD_H_DIP,
    STAGE_MODE_B_MIN_CARD_W_DIP, STAGE_MODE_B_THRESHOLD_DIP, STAGE_SLOT_INNER_H_DIP,
    STAGE_SLOT_INNER_W_DIP, StageBadgeInput, StageBadgeLayout, StageCardInput, StageCardLayout,
    StageStackMode, WindowFlightEndpoints, WindowFlightSample, compute_group_badges_layout,
    compute_group_badges_layout_with_card, compute_group_cards_layout, evaluate_flight_frame,
    evaluate_flight_frame_physical, evaluate_flight_frame_physical_with_arc_amp,
    evaluate_flight_frame_physical_with_motion, evaluate_flight_frame_with_arc_amp,
    hit_test_sidebar_slot, hit_test_sidebar_slot_px,
};
pub use matrix3d::{
    GroupPose3D, Rect2D, STAGE_HOVER_HYSTERESIS_PAD_DIP, STAGE_PERSPECTIVE_D_DIP,
    STAGE_PIVOT_INSET_DIP, STAGE_SIDEBAR_OCCLUSION_BAND_DIP, STAGE_SIDEBAR_SLOT_PITCH_DIP,
    STAGE_SIDEBAR_WAKE_STRIP_HEIGHT_DIP, STAGE_SIDEBAR_WAKE_STRIP_WIDTH_DIP,
    STAGE_SIDEBAR_WINDOW_WIDTH_DIP, STAGE_SLOT_GAP_DIP, STAGE_SLOT_HEIGHT_DIP,
    STAGE_SLOT_OUTER_MARGIN_DIP, STAGE_SLOT_WIDTH_DIP, SidebarEdge, SidebarWindowBoundsDip,
    SidebarWindowMode, adaptive_sidebar_slot_height_dip, build_group_projection_matrix_col_major,
    compute_group_pivot, compute_group_pose, compute_physical_swapchain_size,
    compute_sidebar_local_slot_rects, compute_sidebar_slot_rects,
    compute_sidebar_window_bounds_dip, mul_mat4_col_major, project_explicit_3d_vertex,
    project_local_vertex_to_clip, sidebar_slot_gap_dip, transpose_4x4,
};
pub use preview_flight::{
    render_stage_manager_5groups_preview_rgba, render_stage_manager_flight_sharpness_rgba,
};
pub use preview_renderer::{
    StagePreviewConfig, render_stage_manager_fan_preview_rgba, render_stage_manager_preview_rgba,
};
pub use spring::{STAGE_SPRING_TARGET_DEADZONE_PX, Spring1D};
