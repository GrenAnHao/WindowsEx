//! Pure-Rust Apple macOS HIG desktop widgets, Smart Stacks, Accessory Notification Center
//! slots, background sandboxed script worker, Dev Mode inspector, and headless audit CLI.

pub mod actions;
pub mod audit_cli;
pub mod controller;
pub mod dev_mode;
pub mod drag_handoff;
pub mod frame_sync;
pub mod layout_store;
pub mod monitor_surfaces;
pub mod multi_monitor_host;
pub mod popover_routing;
pub mod settings_actions;
pub mod smart_stack;
pub mod telemetry_bridge;
pub mod window_wire;

#[allow(unused_imports)]
pub use audit_cli::run_widget_audit_cli;
#[allow(unused_imports)]
pub use controller::{DesktopWidgetsController, resolve_widgets_controller};
#[allow(unused_imports)]
pub use dev_mode::{build_widget_inspector_content, start_widget_dev_hotkey};
#[allow(unused_imports)]
pub use frame_sync::sync_widgets_visibility_from_ecology;
#[allow(unused_imports)]
pub use multi_monitor_host::SecondaryDesktopWidgetsHost;
#[allow(unused_imports)]
pub use popover_routing::build_desktop_widgets_callbacks_for_monitor;
#[allow(unused_imports)]
pub use window_wire::{
    build_desktop_widgets_callbacks, build_desktop_widgets_window_spec,
    init_desktop_widgets_surface, popover_scene_nc_widgets_dark, popover_scene_nc_widgets_light,
    popover_scene_nc_widgets_rt, popover_scene_stack_editor_dark,
    popover_scene_stack_editor_light, popover_scene_stack_editor_rt,
    popover_scene_widget_gallery_dark, popover_scene_widget_gallery_drag_dark,
    popover_scene_widget_gallery_drag_light, popover_scene_widget_gallery_drag_rt,
    popover_scene_widget_gallery_en, popover_scene_widget_gallery_light,
    popover_scene_widget_gallery_rt, popover_scene_widget_settings_dark,
    popover_scene_widget_settings_en, popover_scene_widget_settings_light,
    popover_scene_widget_settings_rt,
};
