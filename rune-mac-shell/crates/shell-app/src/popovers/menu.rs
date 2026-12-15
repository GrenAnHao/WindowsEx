//! MenuBar dropdown menus, Dock context menus, Downloads Stack popover, hover-switch
//! coordination, and tray/network tooltip bubbles.

mod builders;
mod dock_menus;
mod menubar_triggers;
mod tooltips;

#[allow(unused_imports)]
pub(crate) use builders::{
    build_apple_popover_content, build_apps_launcher_menu_content, build_dock_settings_menu_content,
    build_downloads_stack_menu_content, build_recycle_bin_menu_content,
    build_settings_popover_content, build_widgets_popover_content, build_window_popover_content,
    build_workspace_popover_content,
};
#[allow(unused_imports)]
pub use builders::{build_dock_app_menu_content, build_downloads_stack_content};
#[allow(unused_imports)]
pub use dock_menus::{
    open_dock_app_context_menu, open_dock_app_context_menu_on_monitor, open_dock_settings_menu,
    open_dock_settings_menu_on_monitor, open_downloads_stack_context_menu,
    open_downloads_stack_context_menu_on_monitor, open_downloads_stack_popover,
    open_downloads_stack_popover_on_monitor, open_recycle_bin_context_menu,
    open_recycle_bin_context_menu_on_monitor,
};
#[allow(unused_imports)]
pub use menubar_triggers::{
    handle_menubar_hover_switch, handle_menubar_hover_switch_on_monitor, handle_menubar_trigger,
    handle_menubar_trigger_on_monitor, switch_menubar_menu_in_place,
    switch_menubar_menu_in_place_on_monitor, toggle_apple_menu_from_hotkey,
};
#[allow(unused_imports)]
pub(crate) use tooltips::cursor_within_tray_icon;
#[allow(unused_imports)]
pub use tooltips::{
    hard_hide_tray_tooltip_bubble, hide_menubar_network_hover_tooltip, hide_tray_tooltip_bubble,
    show_menubar_network_hover_tooltip_on_monitor, show_tray_tooltip_bubble,
    show_tray_tooltip_bubble_on_monitor,
};
