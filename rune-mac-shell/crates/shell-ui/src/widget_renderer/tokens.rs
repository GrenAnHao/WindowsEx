//! Apple macOS Sequoia/Tahoe desktop widget layout, slot-grid, and concentric geometry tokens.

/// Standard desktop widget outer squircle corner radius (`R_outer = 22.0 DIP`).
pub const WIDGET_OUTER_RADIUS_DIP: f32 = 22.0;
/// Standard desktop widget edge safe margin (`Padding = 14.0 DIP`).
pub const WIDGET_INNER_PADDING_DIP: f32 = 14.0;
/// Concentric nested platter radius (`R_inner = 22.0 - 14.0 = 8.0 DIP`).
pub const WIDGET_INNER_RADIUS_DIP: f32 = 8.0;

/// Desktop system grid horizontal/vertical slot pitch (`164 + 16 = 180.0 DIP`).
pub const WIDGET_SLOT_STEP_DIP: f32 = 180.0;
/// Desktop work-area grid origin X (`24.0 DIP`).
pub const WIDGET_GRID_ORIGIN_X_DIP: f32 = 24.0;
/// Desktop work-area grid origin Y below MenuBar (`44.0 DIP`).
pub const WIDGET_GRID_ORIGIN_Y_DIP: f32 = 44.0;
/// Minimum collision clearance margin between adjacent non-overlapping cards (`15.0 DIP`).
pub const WIDGET_COLLISION_GAP_DIP: f32 = 15.0;
/// Accessory-family alignment grid step (`16.0 DIP`).
pub const WIDGET_ACCESSORY_STEP_DIP: f32 = 16.0;

/// Minimum legible typography floor across all desktop widgets (`11.0 DIP`).
pub const WIDGET_MIN_FONT_DIP: f32 = 11.0;
/// Minimum interactive button/toggle hit target dimension (`24.0 DIP`).
pub const WIDGET_MIN_HIT_DIP: f32 = 24.0;
/// Minimum spacing between interactive siblings (`6.0 DIP`).
pub const WIDGET_MIN_CONTROL_GAP_DIP: f32 = 6.0;

/// Active floating Smart Stack dot diameter (`6.0 DIP`).
pub const STACK_DOT_ACTIVE_DIP: f32 = 6.0;
/// Inactive floating Smart Stack dot diameter (`5.0 DIP`).
pub const STACK_DOT_INACTIVE_DIP: f32 = 5.0;
/// Idle timeout before floating Smart Stack dots fade away (`1.8 s`).
pub const STACK_DOT_HIDE_TIMEOUT_S: f64 = 1.8;
/// Merge hover scale factor on destination card (`1.035x`).
pub const STACK_MERGE_TARGET_SCALE: f32 = 1.035;
/// Dragged card scale factor when hovering a merge candidate (`0.90x`).
pub const STACK_MERGE_DRAG_SCALE: f32 = 0.90;
/// Minimum overlap ratio between same-size cards to qualify as drag-to-merge (`38%`).
pub const STACK_MERGE_MIN_OVERLAP: f32 = 0.38;

/// Dev Mode card status pill height (`20.0 DIP`).
pub const DEV_PILL_HEIGHT_DIP: f32 = 20.0;
/// WCAG AA normal-text minimum contrast ratio (`4.5:1`).
pub const WIDGET_MIN_WCAG_CONTRAST: f32 = 4.5;
