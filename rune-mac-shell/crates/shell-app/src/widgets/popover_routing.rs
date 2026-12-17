//! Multi-monitor popover anchoring, per-monitor desktop widget callbacks, and cross-monitor card drag handoff.

use std::sync::{Arc, Mutex};

use shell_compositor::PopoverAnchor;
use shell_ui::widget_renderer::{
    DesktopWidgetsCallbacks, ExternalWidgetDragPreview, WidgetCardDragEndCallback,
    WidgetCardDragMoveCallback, WidgetContextMenuCallback, WidgetMoveCommitCallback, WidgetNoteTextChangeCallback,
};
use shell_ui::{MENUBAR_HEIGHT_DIP, PopoverContent, WidgetDevInspectorState, WidgetInspectorTab};
use shell_widget_ir::{CallbackToken, WidgetDevAction};

use crate::layout::compute_shell_layout_from_metrics;
use crate::popovers::{ActivePopoverSource, PopoverController, PopoverMonitorContext};
use crate::state::ShellRuntime;

use super::controller::{DesktopWidgetsController, resolve_widgets_controller};

pub fn resolve_widget_popover_monitor_context(monitor_id: Option<isize>, runtime: &ShellRuntime) -> Option<PopoverMonitorContext> {
    let target_id = monitor_id.filter(|&id| id != 0)?;
    let desc = runtime.current_monitor_topology().find_by_hmonitor(target_id).copied().or_else(|| {
        resolve_widgets_controller(runtime).and_then(|arc| arc.try_lock().ok().and_then(|c| c.active_displays().into_iter().find(|d| d.hmonitor == target_id)))
    })?;
    if desc.is_primary { return Some(PopoverMonitorContext::primary(runtime)); }
    Some(PopoverMonitorContext::for_menubar(desc.hmonitor, desc.metrics, compute_shell_layout_from_metrics(desc.metrics), runtime.menubar_hwnd_for_monitor(desc.hmonitor)))
}

pub(crate) fn show_popover_content_on_monitor(
    source: ActivePopoverSource, anchor: PopoverAnchor, monitor_id: Option<isize>,
    content: PopoverContent, runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>,
) {
    let monitor_ctx = resolve_widget_popover_monitor_context(monitor_id, runtime);
    if let Ok(mut pop) = popovers.try_lock() { pop.open_or_toggle_on_monitor(source, anchor, monitor_ctx, content, runtime, popovers); }
}

pub(crate) fn resolve_effective_trigger_monitor_id(explicit_monitor_id: Option<isize>, runtime: &ShellRuntime, popovers: &Arc<Mutex<PopoverController>>) -> Option<isize> {
    if let Some(id) = explicit_monitor_id.filter(|&id| id != 0) { return Some(id); }
    if let Ok(pop) = popovers.try_lock() && let Some(id) = pop.active_monitor_id() { return Some(id); }
    let focus = runtime.active_focus_monitor();
    (focus != 0).then_some(focus)
}

impl DesktopWidgetsController {
    pub fn centered_anchor_for_monitor(&self, monitor_id: Option<isize>, panel_w: f32) -> PopoverAnchor {
        let target = self.monitor_target_for_id(monitor_id);
        PopoverAnchor::BelowMenuBar { anchor_x_dip: ((target.work_area_dip[2] - panel_w) * 0.5).max(16.0), menubar_height_dip: MENUBAR_HEIGHT_DIP + 24.0 }
    }

    pub fn instance_monitor_id(&self, instance_id: u64) -> Option<isize> {
        self.layout.cards.iter().find(|c| c.entries.iter().any(|e| e.instance_id == instance_id)).and_then(|c| self.card_monitor_id(c.card_id))
    }

    pub fn handle_card_cross_monitor_drag_move(&mut self, card_id: u64, screen_px_opt: Option<(i32, i32)>, runtime: &ShellRuntime) -> bool {
        let Some((sx, sy)) = screen_px_opt else {
            self.set_active_external_preview(None, None);
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        };
        let (src_mon, dst_target) = (self.card_monitor_id(card_id).unwrap_or(self.primary_monitor_id), self.monitor_target_at_screen_px(sx, sy, runtime));
        if dst_target.monitor_id == src_mon {
            self.set_active_external_preview(None, None);
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        }
        let Some(card_view) = self.cards.iter().find(|c| c.card_id == card_id).cloned() else {
            self.set_active_external_preview(None, None);
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        };
        let (widget_id, display_name, tree) = card_view.active_entry().map(|e| (e.widget_id.clone(), e.display_name.clone(), e.tree.clone()))
            .unwrap_or_else(|| ("clock_calendar".into(), String::new(), None));
        let place = self.compute_external_drop_target_on_monitor(&dst_target, sx, sy, card_view.size, Some(card_id));
        self.set_active_external_preview(Some(dst_target.monitor_id), Some(ExternalWidgetDragPreview {
            widget_id, display_name, size: card_view.size, tree, live_x: place.live_x, live_y: place.live_y,
            snapped_x: place.snapped_x, snapped_y: place.snapped_y, merge_target_card_id: place.merge_target_card_id,
        }));
        self.reconcile_secondary_surfaces_if_needed(runtime);
        true
    }

    pub fn handle_card_cross_monitor_drag_end(&mut self, card_id: u64, screen_px_opt: Option<(i32, i32)>, cancelled: bool, runtime: &ShellRuntime) -> bool {
        self.set_active_external_preview(None, None);
        if cancelled {
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        }
        let Some((sx, sy)) = screen_px_opt else {
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        };
        let (src_mon, dst_target) = (self.card_monitor_id(card_id).unwrap_or(self.primary_monitor_id), self.monitor_target_at_screen_px(sx, sy, runtime));
        if dst_target.monitor_id == src_mon {
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        }
        let Some(card_size) = self.layout.cards.iter().find(|c| c.card_id == card_id).map(|c| c.size) else {
            self.reconcile_secondary_surfaces_if_needed(runtime);
            return false;
        };
        let place = self.compute_external_drop_target_on_monitor(&dst_target, sx, sy, card_size, Some(card_id));
        if !(place.merge_target_card_id.is_some_and(|dst| self.merge_card_into_target(card_id, dst)))
            && let Some(pcard) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id)
        {
            pcard.monitor_key = dst_target.monitor_key.clone();
            (pcard.x_dip, pcard.y_dip) = (place.snapped_x, place.snapped_y);
        }
        self.rebuild_views_from_layout(); self.persist_layout(); self.sync_runtime_summary(runtime); self.sync_ui_and_surface();
        self.reconcile_secondary_surfaces_if_needed(runtime);
        true
    }
}

pub fn build_desktop_widgets_callbacks_for_monitor(
    surface_monitor_id: Option<isize>, runtime: Arc<ShellRuntime>, controller: Arc<Mutex<DesktopWidgetsController>>, popovers: Arc<Mutex<PopoverController>>,
) -> DesktopWidgetsCallbacks {
    let (c_act, c_page, c_mv, c_dmv, c_dend, c_ctx, c_insp, c_note, c_rel, c_retry) = (
        Arc::clone(&controller), Arc::clone(&controller), Arc::clone(&controller), Arc::clone(&controller), Arc::clone(&controller),
        Arc::clone(&controller), Arc::clone(&controller), Arc::clone(&controller), Arc::clone(&controller), controller,
    );
    let (rt_dmv, rt_dend, rt_ctx, rt_insp, rt_retry) = (Arc::clone(&runtime), Arc::clone(&runtime), Arc::clone(&runtime), Arc::clone(&runtime), runtime);
    let (pop_ctx, pop_insp) = (Arc::clone(&popovers), popovers);

    DesktopWidgetsCallbacks {
        on_node_action: Some(Arc::new(move |token: CallbackToken| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            if let Ok(mut c) = c_act.lock() {
                match token.slot_id.as_str() { "note_clear" => c.clear_widget_note_text(token.instance_id, None), "note_copy" => c.copy_widget_note_text(token.instance_id), _ => {} }
                c.invoke_callback(token);
            }
        })),
        on_select_stack_page: Some(Arc::new(move |card_id, page_idx| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            if let Ok(mut c) = c_page.lock() { c.select_stack_page(card_id, page_idx); }
        })),
        on_commit_card_move: Some(Arc::new(move |card_id, x, y, merge_target| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            if let Ok(mut c) = c_mv.lock() { c.commit_card_move(card_id, x, y, merge_target); }
        }) as WidgetMoveCommitCallback),
        on_card_drag_move: Some(Arc::new(move |card_id, screen_px| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            c_dmv.lock().map(|mut c| c.handle_card_cross_monitor_drag_move(card_id, screen_px, &rt_dmv)).unwrap_or(false)
        }) as WidgetCardDragMoveCallback),
        on_card_drag_end: Some(Arc::new(move |card_id, screen_px, cancelled| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            c_dend.lock().map(|mut c| c.handle_card_cross_monitor_drag_end(card_id, screen_px, cancelled, &rt_dend)).unwrap_or(false)
        }) as WidgetCardDragEndCallback),
        on_open_context_menu: Some(Arc::new(move |card_id, x_dip: f32, y_dip: f32| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            let payload = c_ctx.lock().ok().and_then(|c| c.build_context_menu_for_card(card_id, rt_ctx.locale()).map(|ct| (ct, surface_monitor_id.or_else(|| c.card_monitor_id(card_id)))));
            if let Some((content, mon_id)) = payload {
                let anchor = PopoverAnchor::BelowMenuBar { anchor_x_dip: x_dip.max(8.0), menubar_height_dip: y_dip.max(MENUBAR_HEIGHT_DIP) };
                show_popover_content_on_monitor(ActivePopoverSource::WidgetCardMenu(card_id), anchor, mon_id, content, &rt_ctx, &pop_ctx);
            }
        }) as WidgetContextMenuCallback),
        on_open_inspector: Some(Arc::new(move |inst_id: u64| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            let payload = c_insp.lock().ok().and_then(|c| {
                let mon_id = surface_monitor_id.or_else(|| c.instance_monitor_id(inst_id));
                c.dev_snapshot_for(inst_id).map(|snap| (snap, c.wireframe_on, c.centered_anchor_for_monitor(mon_id, 440.0), mon_id))
            });
            if let Some((snapshot, wireframe_on, anchor, mon_id)) = payload {
                let content = PopoverContent::WidgetInspector(WidgetDevInspectorState { snapshot, active_tab: WidgetInspectorTab::Diagnostics, wireframe_on, locale: rt_insp.locale() });
                show_popover_content_on_monitor(ActivePopoverSource::WidgetInspector(inst_id), anchor, mon_id, content, &rt_insp, &pop_insp);
            }
        })),
        on_retry_instance: Some(Arc::new(move |inst_id: u64| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            if let Ok(mut c) = c_retry.lock() { c.apply_dev_action(WidgetDevAction::ReloadScript(inst_id), &rt_retry); }
        })),
        on_note_text_change: Some(Arc::new(move |inst_id: u64, slot_id: String, text: String| {
            let _s = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
            if let Ok(mut c) = c_note.lock() { c.set_widget_note_text_for_slot(inst_id, &slot_id, text, false); }
        }) as WidgetNoteTextChangeCallback),
        on_release_keyboard_focus: Some(Arc::new(move || {
            if let Ok(c) = c_rel.lock() {
                surface_monitor_id.and_then(|id| c.secondary_surfaces.get(&id).map(|s| s.surface_wake.clone())).unwrap_or_else(|| c.surface_wake()).release_keyboard_focus();
            }
        })),
    }
}
