//! Pure-Rust macOS HIG desktop widget renderer, Smart Stack chrome, color resolution, grid
//! placement, Dev Mode calipers, and automated layout/WCAG audits.

pub mod audit;
mod calendar_chart;
pub mod card;
mod charts;
pub mod dev_overlay;
pub mod grid;
pub mod mode_color;
pub mod notepad;
pub mod primitives;
pub mod skeleton;
mod stack_motion;
pub mod state;
pub mod symbols;
pub mod tokens;

pub use audit::audit_widget_elements;
pub use card::render_desktop_widget_card;
pub use dev_overlay::{render_card_wireframe_and_caliper, render_dev_status_pill};
pub use grid::{
    CardRectDip, compute_stack_dot_center_x, find_merge_target_card, reconcile_cards_to_work_area,
    reflow_cards_after_resize, resolve_non_overlapping_position, snap_card_to_grid,
};
pub use mode_color::{
    ResolvedWidgetPalette, approx_linear_to_srgb_rgb, relative_luminance, resolve_role_color,
    resolve_widget_palette, wcag_contrast_ratio,
};
pub use notepad::WidgetNoteTextChangeCallback;
pub use primitives::{
    WidgetNodeActionCallback, render_widget_tree, render_widget_tree_animated,
    render_widget_tree_animated_with_photos, render_widget_tree_localized,
    render_widget_tree_localized_with_photos,
};
pub use skeleton::{render_accessory_skeleton, render_widget_skeleton_card, skeleton_shimmer_alpha};
pub use state::{
    DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsCallbacks, DesktopWidgetsState,
    ExternalWidgetDragPreview, StackRelayTransition, WidgetCardDragEndCallback,
    WidgetCardDragMoveCallback, WidgetContextMenuCallback, WidgetDragSession,
    WidgetGalleryTemplate, WidgetMoveCommitCallback, desktop_widgets_poll, desktop_widgets_view,
};
pub use symbols::icon_for_sf_symbol;
pub use tokens::*;
