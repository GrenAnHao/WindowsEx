//! Popover monitor anchoring, active source tracking, dismiss-guard targeting, and
//! `PopoverController` window/backdrop lifecycle.

mod dismiss_guard;
mod lifecycle;
mod monitor_context;
mod presentation;
mod refresh;
mod source;
mod state;
mod submenu;

#[cfg(test)]
pub(super) use dismiss_guard::build_popover_dismiss_target;
pub use monitor_context::{PopoverMonitorContext, compute_dock_popover_rects_px};
pub(crate) use source::MENUBAR_NETWORK_TOOLTIP_ID;
pub use source::ActivePopoverSource;
pub use state::PopoverController;
