//! Overlays & Dialogs Page: Real interactive macOS 27 overlays mounted via Window-Level
//! Dual-Plane `OverlayHost` (`ContentModalLayer` for `MacSheet`, `TopmostFloatingLayer` for
//! `MacMenu` + cascading submenus, `PopUpButton` dropdowns, anchored `MacPopover`, hover+click
//! `MacTooltip`, `MacNotificationBanner`, and `MacMiniHud`), isolated per-`WidgetId` instance
//! states, and global `FocusManager` text input focus.

mod build;
mod menu;
mod save_dialog;
mod stage_overlays;
mod transient;

pub use build::build;
pub use save_dialog::build_interactive_save_dialog;
pub use stage_overlays::push_stage_overlays;
pub use transient::push_transient_lanes;
