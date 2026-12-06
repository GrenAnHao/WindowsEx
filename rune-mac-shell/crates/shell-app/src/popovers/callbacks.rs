//! `PopoverCallbacks` wiring, smooth window placement animation, and Win32 menu/Dock action
//! dispatch.

mod control_center;
mod dock_actions;
mod menu_actions;
mod network_bluetooth;
mod notifications;
mod window_placement;
mod wiring;

pub use window_placement::animate_window_placement;
pub use wiring::build_popover_callbacks;
