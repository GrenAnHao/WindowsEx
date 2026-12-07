mod bounce;
mod drag;
mod frame_step;
mod hover_and_poll;
mod transforms;

pub(super) const DOCK_REDUCE_MOTION_FADE_BASE_SPRING: rune::Spring = rune::Spring::new(0.08, 0.0);

pub(super) use bounce::trim_bounce_to_end_of_current_hop;
pub use hover_and_poll::{dock_poll, dock_poll_with_cursor};
