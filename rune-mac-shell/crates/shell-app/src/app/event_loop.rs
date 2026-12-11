//! Background OS services hub bridge, status/media poller, display/DPI relayout helpers,
//! and unified autohide/fullscreen/multi-monitor/window-fan poller loop.

mod autohide_poller;
mod display_layout;
mod dock_autohide;
mod dock_migration;
mod dock_reposition;
mod fullscreen_peek;
mod os_hub;
mod screenshot_yield;
mod status_poller;
mod window_ecology;
mod window_fan_hover;

pub(crate) use self::autohide_poller::spawn_autohide_and_fullscreen_poller;
#[allow(unused_imports)]
pub(crate) use self::display_layout::{
    apply_live_display_layout, display_layout_needs_refresh, hwnd_rect_drifted,
    sync_rune_window_scale,
};
#[allow(unused_imports)]
pub(crate) use self::dock_reposition::{
    dispatch_dock_reposition_to_target, dispatch_dock_wake_from_home_indicator_to_target,
};
pub(crate) use self::os_hub::start_os_services_hub;
pub(crate) use self::status_poller::spawn_status_and_media_poller;
