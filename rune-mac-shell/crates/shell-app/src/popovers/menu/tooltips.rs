//! Tray icon and MenuBar external network hover tooltip bubbles.

use std::sync::{Arc, Mutex};

use shell_ui::{MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_ITEM_W_DIP};

use crate::state::ShellRuntime;

use super::super::controller::{
    MENUBAR_NETWORK_TOOLTIP_ID, PopoverController, PopoverMonitorContext,
};

/// Returns `true` if `cursor_px` lies within the MenuBar tray icon hit-box centered at
/// `anchor_x_dip` (plus `1.0 DIP` tolerance).
pub(crate) fn cursor_within_tray_icon(
    cursor_px: (i32, i32),
    menubar_pos_px: (i32, i32),
    scale: f32,
    anchor_x_dip: f32,
) -> bool {
    let eff_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let local_x = (cursor_px.0 - menubar_pos_px.0) as f32 / eff_scale;
    let local_y = (cursor_px.1 - menubar_pos_px.1) as f32 / eff_scale;
    (local_x - anchor_x_dip).abs() <= MENUBAR_TRAY_ITEM_W_DIP * 0.5 + 1.0
        && (0.0..=MENUBAR_HEIGHT_DIP).contains(&local_y)
}

/// Shows a lightweight floating tooltip bubble below a MenuBar system tray icon when no menu
/// or Control Center popover is currently open.
#[allow(dead_code)]
pub fn show_tray_tooltip_bubble(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    show_tray_tooltip_bubble_on_monitor(tray_id, tooltip, anchor_x_dip, None, runtime, popovers);
}

/// Monitor-aware variant of [`show_tray_tooltip_bubble`].
#[allow(dead_code)]
pub fn show_tray_tooltip_bubble_on_monitor(
    tray_id: &str,
    tooltip: &str,
    anchor_x_dip: f32,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.show_tray_tooltip_on_monitor(
            tray_id.to_string(),
            tooltip.to_string(),
            anchor_x_dip,
            monitor_ctx,
            runtime,
            popovers,
        );
    }
}

/// Dismisses any visible tray tooltip bubble without disturbing open menus or Control Center.
pub fn hide_tray_tooltip_bubble(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_tooltip_only(runtime);
    }
}

/// Immediately hard-hides any visible tray tooltip bubble in `0 ms` (`hide_overlay_window` +
/// `PopoverState::hard_hide`) without disturbing open menus, Control Center, or Spotlight.
pub fn hard_hide_tray_tooltip_bubble(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_tooltip_hard(runtime);
    }
}

/// Shows the MenuBar external network icon's frosted hover focus-tooltip bubble directly below
/// `menubar-network` when no MenuBar popover or menu is currently open.
pub fn show_menubar_network_hover_tooltip_on_monitor(
    tooltip: &str,
    anchor_x_dip: f32,
    monitor_ctx: Option<PopoverMonitorContext>,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if runtime.is_menubar_popover_open() {
        return;
    }
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.show_tray_tooltip_on_monitor(
            MENUBAR_NETWORK_TOOLTIP_ID.to_string(),
            tooltip.to_string(),
            anchor_x_dip,
            monitor_ctx,
            runtime,
            popovers,
        );
    }
}

/// Hard-hides the MenuBar external network icon's hover focus-tooltip without disturbing open
/// Network Switcher popovers, Control Center, menus, or third-party tray tooltips.
pub fn hide_menubar_network_hover_tooltip(
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    if let Ok(mut ctrl) = popovers.lock() {
        ctrl.close_network_tooltip_hard(runtime);
    }
}
