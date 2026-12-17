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

    let rt_flush = Arc::clone(runtime);
    let pop_flush = Arc::clone(popovers);
    let sp_flush = Arc::clone(spotlight);
    callbacks.on_flushed_menu_action = Some(Arc::new(move |action_id: &str| {
        if action_id == "apple:about" {
            return;
        }
        let (trigger_monitor, trigger_monitor_id) = pop_flush
            .try_lock()
            .ok()
            .map(|ctrl| (ctrl.active_monitor_metrics(), ctrl.active_monitor_id()))
            .unwrap_or_else(|| {
                let topo = rt_flush.current_monitor_topology();
                let primary = topo.monitors().iter().find(|d| d.is_primary).copied();
                (primary.map(|d| d.metrics), primary.map(|d| d.hmonitor))
            });
        // Never call `ctrl.close()` when flushing from `open()`/`switch_content()`: doing so
        // would immediately hide or blank the newly opening popover. Defer via UI queue if `popovers`
        // is already held on this thread to avoid a same-thread mutex deadlock.
        if pop_flush.try_lock().is_err() {
            let aid = action_id.to_string();
            let rt_d = Arc::clone(&rt_flush);
            let pop_d = Arc::clone(&pop_flush);
            let sp_d = Arc::clone(&sp_flush);
            rt_flush.dock_handle.update(move |_, _| {
                dispatch_menu_action(
                    &aid,
                    trigger_monitor,
                    trigger_monitor_id,
                    &rt_d,
                    &pop_d,
                    &sp_d,
                );
            });
            rt_flush.dock_handle.wake();
            return;
        }
        dispatch_menu_action(
            action_id,
            trigger_monitor,
            trigger_monitor_id,
            &rt_flush,
            &pop_flush,
            &sp_flush,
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
    wire_widget_popover_callbacks(&mut callbacks, &runtime, &popovers);
    callbacks
}

fn wire_widget_popover_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    wire_widget_gallery_callbacks(callbacks, runtime, popovers);
    wire_widget_stack_and_settings_callbacks(callbacks, runtime, popovers);
}

fn wire_widget_gallery_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let rt_add = Arc::clone(runtime);
    let pop_add = Arc::clone(popovers);
    callbacks.on_widget_gallery_add = Some(Arc::new(move |widget_id, size| {
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_add)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.mount_new_widget(widget_id, size, &rt_add);
        }
        if !size.is_accessory()
            && let Ok(mut p) = pop_add.try_lock()
        {
            p.close(&rt_add);
        }
    }));

    let rt_cat = Arc::clone(runtime);
    callbacks.on_widget_gallery_select_category = Some(Arc::new(move |cat| {
        let loc = rt_cat.locale();
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_cat)
            && let Ok(ctrl) = ctrl_arc.lock()
        {
            let first = ctrl
                .collect_templates(loc)
                .into_iter()
                .find(|t| cat.is_none_or(|c| t.category == c));
            let preview = first
                .as_ref()
                .and_then(|t| ctrl.evaluate_preview_tree(&t.widget_id, t.default_size, loc));
            drop(ctrl);
            rt_cat.popover_handle.update(move |st, _| {
                if let shell_ui::PopoverContent::WidgetGallery(gal) = &mut st.content {
                    gal.preview_tree = preview;
                }
            });
        }
    }));

    let rt_sz = Arc::clone(runtime);
    callbacks.on_widget_gallery_select_size = Some(Arc::new(move |widget_id, size| {
        let preview = crate::widgets::DesktopWidgetsController::evaluate_preview_tree_standalone(
            widget_id,
            size,
            rt_sz.locale(),
        );
        let key = (widget_id.to_string(), size);
        rt_sz.popover_handle.update(move |st, _| {
            if let shell_ui::PopoverContent::WidgetGallery(gal) = &mut st.content {
                if let Some(ref tree) = preview {
                    gal.preview_cache.insert(key, tree.clone());
                }
                gal.preview_tree = preview;
            }
        });
    }));

    let rt_previews = Arc::clone(runtime);
    callbacks.on_widget_gallery_request_previews = Some(Arc::new(move |reqs| {
        if reqs.is_empty() {
            return;
        }
        let rt_bg = Arc::clone(&rt_previews);
        let loc = rt_bg.locale();
        let _ = std::thread::Builder::new()
            .name("widget-gallery-previews".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut built = Vec::with_capacity(reqs.len().min(12));
                for (wid, sz) in reqs.into_iter().take(12) {
                    if let Some(tree) =
                        crate::widgets::DesktopWidgetsController::evaluate_preview_tree_standalone(
                            &wid, sz, loc,
                        )
                    {
                        built.push(((wid, sz), tree));
                    }
                }
                if built.is_empty() {
                    return;
                }
                rt_bg.popover_handle.update(move |st, tx| {
                    if let shell_ui::PopoverContent::WidgetGallery(gal) = &mut st.content {
                        for (k, tree) in built {
                            gal.preview_cache.insert(k, tree);
                        }
                        tx.wake_after(std::time::Duration::ZERO);
                    }
                });
            });
    }));

    let rt_drag = Arc::clone(runtime);
    let pop_drag = Arc::clone(popovers);
    callbacks.on_widget_drag_event = Some(Arc::new(move |ev| {
        crate::widgets::drag_handoff::handle_popover_widget_drag_event(ev, &rt_drag, &pop_drag);
    }));
}

fn wire_widget_stack_and_settings_callbacks(
    callbacks: &mut PopoverCallbacks,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let rt_stack = Arc::clone(runtime);
    let pop_stack = Arc::clone(popovers);
    callbacks.on_stack_editor_action = Some(Arc::new(move |action| {
        let is_detach_or_remove = matches!(
            action,
            shell_ui::StackEditorAction::DetachEntry { .. }
                | shell_ui::StackEditorAction::RemoveEntry { .. }
        );
        let card_id = match &action {
            shell_ui::StackEditorAction::ToggleSmartRotate(id, _)
            | shell_ui::StackEditorAction::SelectActive { card_id: id, .. }
            | shell_ui::StackEditorAction::ToggleEntryEnabled { card_id: id, .. }
            | shell_ui::StackEditorAction::RemoveEntry { card_id: id, .. }
            | shell_ui::StackEditorAction::DetachEntry { card_id: id, .. }
            | shell_ui::StackEditorAction::MoveEntry { card_id: id, .. }
            | shell_ui::StackEditorAction::AddWidget { card_id: id, .. } => *id,
        };
        let next_ed = if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_stack)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.apply_stack_editor_action(action, &rt_stack);
            ctrl.build_stack_editor_state(card_id, rt_stack.locale())
        } else {
            None
        };
        if is_detach_or_remove && next_ed.as_ref().is_none_or(|ed| ed.entries.len() <= 1) {
            if let Ok(mut p) = pop_stack.lock() {
                p.close(&rt_stack);
            }
            return;
        }
        if let Some(ed) = next_ed {
            rt_stack.popover_handle.update(move |st, _| {
                if let shell_ui::PopoverContent::StackEditor(cur) = &mut st.content {
                    cur.active_index = ed.active_index;
                    cur.smart_rotate = ed.smart_rotate;
                    cur.entries = ed.entries;
                    st.retarget_stack_editor_scroll(ed.active_index as f32);
                }
            });
        }
    }));

    let rt_dev = Arc::clone(runtime);
    callbacks.on_widget_dev_action = Some(Arc::new(move |action| {
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_dev)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            let target_id = match &action {
                shell_widget_ir::WidgetDevAction::ReloadScript(id)
                | shell_widget_ir::WidgetDevAction::SingleStepTick(id)
                | shell_widget_ir::WidgetDevAction::SetOverride { instance_id: id, .. }
                | shell_widget_ir::WidgetDevAction::InjectStress { instance_id: id, .. }
                | shell_widget_ir::WidgetDevAction::FlashAuditRect { instance_id: id, .. } => {
                    Some(*id)
                }
                shell_widget_ir::WidgetDevAction::ClearKv(_)
                | shell_widget_ir::WidgetDevAction::ToggleWireframe => None,
            };
            ctrl.apply_dev_action(action, &rt_dev);
            let wireframe_on = ctrl.wireframe_on;
            let snap = target_id.and_then(|id| ctrl.dev_snapshot_for(id));
            drop(ctrl);
            rt_dev.popover_handle.update(move |st, _| {
                if let shell_ui::PopoverContent::WidgetInspector(insp) = &mut st.content {
                    insp.wireframe_on = wireframe_on;
                    if let Some(s) = snap {
                        insp.snapshot = s;
                    }
                }
            });
        }
    }));

    let rt_node = Arc::clone(runtime);
    callbacks.on_widget_node_action = Some(Arc::new(move |token| {
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_node)
            && let Ok(ctrl) = ctrl_arc.lock()
        {
            ctrl.invoke_callback(token);
        }
    }));

    let rt_wset = Arc::clone(runtime);
    let pop_wset = Arc::clone(popovers);
    callbacks.on_widget_settings_action = Some(Arc::new(move |action| {
        if let Some(ctrl_arc) = crate::widgets::resolve_widgets_controller(&rt_wset)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.apply_widget_settings_action(&ctrl_arc, action, &rt_wset, &pop_wset);
        }
    }));

    let pop_wfocus = Arc::clone(popovers);
    callbacks.on_widget_settings_focus_changed = Some(Arc::new(move |wants_focus: bool| {
        if let Ok(ctrl) = pop_wfocus.lock() {
            ctrl.set_keyboard_focusable(wants_focus);
        }
    }));
}
