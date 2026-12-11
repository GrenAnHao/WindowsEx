//! Notification Center activation, dismissal, group expand/collapse, and settings callbacks.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_ui::PopoverCallbacks;
use shell_win32::open_settings_uri;

use crate::state::ShellRuntime;

use super::super::controller::PopoverController;

pub(super) fn wire_notification_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let rt_nc_activate = Arc::clone(runtime);
    let pop_nc_activate = Arc::clone(popovers);
    callbacks.on_activate_notification = Some(Arc::new(move |id: u32| {
        let _ = rt_nc_activate.advance_focus_intent_gen();
        if let Ok(mut ctrl) = pop_nc_activate.lock() {
            ctrl.close(&rt_nc_activate);
        }
        rt_nc_activate.activate_notification(id);
    }));

    let rt_nc_dismiss = Arc::clone(runtime);
    let pop_nc_dismiss = Arc::clone(popovers);
    callbacks.on_dismiss_notification = Some(Arc::new(move |id: u32| {
        rt_nc_dismiss.dismiss_notification(id);
        if let Ok(mut ctrl) = pop_nc_dismiss.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_dismiss, &pop_nc_dismiss);
        }
    }));

    let rt_nc_dismiss_group = Arc::clone(runtime);
    let pop_nc_dismiss_group = Arc::clone(popovers);
    callbacks.on_dismiss_notification_group = Some(Arc::new(move |group_key: &str| {
        rt_nc_dismiss_group.dismiss_notification_group(group_key);
        if let Ok(mut ctrl) = pop_nc_dismiss_group.lock() {
            ctrl.refresh_open_notification_center_in_place(
                &rt_nc_dismiss_group,
                &pop_nc_dismiss_group,
            );
        }
    }));

    let rt_nc_toggle_group = Arc::clone(runtime);
    let pop_nc_toggle_group = Arc::clone(popovers);
    callbacks.on_toggle_notification_group = Some(Arc::new(move |group_key: &str| {
        rt_nc_toggle_group.toggle_notification_group_expanded(group_key);
        if let Ok(mut ctrl) = pop_nc_toggle_group.lock() {
            ctrl.refresh_open_notification_center_in_place(
                &rt_nc_toggle_group,
                &pop_nc_toggle_group,
            );
        }
    }));

    let rt_nc_clear = Arc::clone(runtime);
    let pop_nc_clear = Arc::clone(popovers);
    callbacks.on_clear_all_notifications = Some(Arc::new(move || {
        rt_nc_clear.clear_all_notifications();
        if let Ok(mut ctrl) = pop_nc_clear.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_clear, &pop_nc_clear);
        }
    }));

    let rt_nc_settings = Arc::clone(runtime);
    let pop_nc_settings = Arc::clone(popovers);
    callbacks.on_open_notification_settings = Some(Arc::new(move || {
        if let Ok(mut ctrl) = pop_nc_settings.lock() {
            ctrl.close(&rt_nc_settings);
        }
        thread::spawn(|| {
            if let Err(err) = open_settings_uri("ms-settings:notifications") {
                eprintln!("[shell-app] open Notification settings failed: {err}");
            }
        });
    }));

    let rt_nc_aod = Arc::clone(runtime);
    let pop_nc_aod = Arc::clone(popovers);
    callbacks.on_toggle_nc_aod = Some(Arc::new(move |aod: bool| {
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_nc_aod)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.set_aod_mode(aod, &rt_nc_aod);
        }
        if let Ok(mut ctrl) = pop_nc_aod.lock() {
            ctrl.refresh_open_notification_center_in_place(&rt_nc_aod, &pop_nc_aod);
        }
    }));
}
