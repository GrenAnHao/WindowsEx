//! Top-level `build_popover_callbacks` assembly wiring all popover callback suites.

use std::sync::{Arc, Mutex};

use shell_ui::PopoverCallbacks;

use crate::spotlight::SpotlightController;
use crate::state::ShellRuntime;

use super::super::controller::PopoverController;
use super::control_center::{wire_audio_media_callbacks, wire_system_toggle_callbacks};
use super::menu_actions::dispatch_menu_action;
use super::network_bluetooth::{
    wire_bluetooth_callbacks, wire_sheet_and_settings_callbacks, wire_wifi_callbacks,
    wire_wired_callbacks,
};
use super::notifications::wire_notification_callbacks;

fn wire_menu_and_dismiss_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
    spotlight: &Arc<Mutex<SpotlightController>>,
) {
    // Unified menu item dispatch
    let rt_menu = Arc::clone(runtime);
    let pop_menu = Arc::clone(popovers);
    let sp_menu = Arc::clone(spotlight);
    callbacks.on_menu_action = Some(Arc::new(move |action_id: &str| {
        if action_id == "apple:about" {
            if let Ok(mut ctrl) = pop_menu.lock() {
                ctrl.switch_to_about_pc(&rt_menu, &pop_menu);
            }
            return;
        }

        // Capture monitor context before closing so monitor-aware actions (e.g. "apps:open",
        // "ws:spotlight") open on the triggering display.
        let (trigger_monitor, trigger_monitor_id) = pop_menu
            .lock()
            .ok()
            .map(|ctrl| (ctrl.active_monitor_metrics(), ctrl.active_monitor_id()))
            .unwrap_or((None, None));

        // Dismiss popover cleanly before executing the selected menu action.
        if let Ok(mut ctrl) = pop_menu.lock() {
            ctrl.close(&rt_menu);
        }

        dispatch_menu_action(
            action_id,
            trigger_monitor,
            trigger_monitor_id,
            &rt_menu,
            &pop_menu,
            &sp_menu,
        );
    }));

    // Dismiss callback (Escape / Done inside Rune view)
    let rt_dismiss = Arc::clone(runtime);
    let pop_dismiss = Arc::clone(popovers);
    callbacks.on_dismiss = Some(Arc::new(move || {
        if let Ok(mut ctrl) = pop_dismiss.lock() {
            ctrl.close(&rt_dismiss);
        }
    }));
}

/// Builds the full [`PopoverCallbacks`] wired to all MenuBar menus, Dock context menus,
/// Recycle Bin actions, Control Center controls, and one-click `中文 | EN` language switching.
pub fn build_popover_callbacks(
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
) -> PopoverCallbacks {
    let mut callbacks = PopoverCallbacks::default();
    wire_menu_and_dismiss_callbacks(&mut callbacks, &runtime, &popovers, &spotlight);
    wire_audio_media_callbacks(&mut callbacks, &runtime);
    wire_system_toggle_callbacks(&mut callbacks, &runtime, &popovers, &spotlight);
    wire_wired_callbacks(&mut callbacks, &runtime);
    wire_wifi_callbacks(&mut callbacks, &runtime, &popovers);
    wire_bluetooth_callbacks(&mut callbacks, &runtime);
    wire_sheet_and_settings_callbacks(&mut callbacks, &runtime, &popovers);
    wire_notification_callbacks(&mut callbacks, &runtime, &popovers);
    callbacks
}
