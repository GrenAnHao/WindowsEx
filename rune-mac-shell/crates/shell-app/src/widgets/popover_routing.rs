//! Multi-monitor popover anchoring, per-monitor desktop widget callbacks, and live cross-monitor
//! card drag-and-drop / Smart Stack merge handoff.

use std::sync::{Arc, Mutex};

use shell_compositor::PopoverAnchor;
use shell_ui::widget_renderer::{
    DesktopWidgetsCallbacks, ExternalWidgetDragPreview, WidgetCardDragEndCallback,
    WidgetCardDragMoveCallback, WidgetContextMenuCallback, WidgetMoveCommitCallback,
    WidgetNoteTextChangeCallback,
};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, PopoverContent, WidgetDevInspectorState, WidgetInspectorTab,
};
use shell_widget_ir::WidgetDevAction;

use crate::layout::compute_shell_layout_from_metrics;
use crate::popovers::{ActivePopoverSource, PopoverController, PopoverMonitorContext};
use crate::state::ShellRuntime;

use super::controller::{DesktopWidgetsController, resolve_widgets_controller};

/// Resolves a [`PopoverMonitorContext`] for `monitor_id` (`None` if primary / unknown so
/// [`PopoverController`] uses its standard primary context).
pub fn resolve_widget_popover_monitor_context(
    monitor_id: Option<isize>,
    runtime: &ShellRuntime,
) -> Option<PopoverMonitorContext> {
    let target_id = monitor_id.filter(|&id| id != 0)?;
    let topo = runtime.current_monitor_topology();
    let desc_opt = topo.find_by_hmonitor(target_id).copied().or_else(|| {
        resolve_widgets_controller(runtime).and_then(|ctrl_arc| {
            ctrl_arc
                .try_lock()
                .ok()
                .and_then(|c| c.active_displays().into_iter().find(|d| d.hmonitor == target_id))
        })
    });
    let desc = desc_opt?;
    if desc.is_primary {
        return Some(PopoverMonitorContext::primary(runtime));
    }
    let sec_layout = compute_shell_layout_from_metrics(desc.metrics);
    let mb_hwnd = runtime.menubar_hwnd_for_monitor(desc.hmonitor);
    Some(PopoverMonitorContext::for_menubar(
        desc.hmonitor,
        desc.metrics,
        sec_layout,
        mb_hwnd,
    ))
}

/// Opens or toggles a widget popover (`WidgetGallery`, `WidgetCardMenu`, `WidgetSettings`,
/// `WidgetStackEditor`, `WidgetInspector`) anchored directly on `monitor_id`.
pub(crate) fn show_popover_content_on_monitor(
    source: ActivePopoverSource,
    anchor: PopoverAnchor,
    monitor_id: Option<isize>,
    content: PopoverContent,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let monitor_ctx = resolve_widget_popover_monitor_context(monitor_id, runtime);
    if let Ok(mut pop) = popovers.try_lock() {
        pop.open_or_toggle_on_monitor(source, anchor, monitor_ctx, content, runtime, popovers);
    }
}

/// Resolves the best target `HMONITOR` for a menu/popover trigger (`explicit -> active popover -> active focus`).
pub(crate) fn resolve_effective_trigger_monitor_id(
    explicit_monitor_id: Option<isize>,
    runtime: &ShellRuntime,
    popovers: &Arc<Mutex<PopoverController>>,
) -> Option<isize> {
    if let Some(id) = explicit_monitor_id.filter(|&id| id != 0) {
        return Some(id);
    }
    if let Ok(pop) = popovers.try_lock()
        && let Some(id) = pop.active_monitor_id()
    {
        return Some(id);
    }
    let focus = runtime.active_focus_monitor();
    (focus != 0).then_some(focus)
}

impl DesktopWidgetsController {
    /// Computes a horizontally centered `BelowMenuBar` anchor on `monitor_id` (falling back to primary).
    pub fn centered_anchor_for_monitor(
        &self,
        monitor_id: Option<isize>,
        panel_w: f32,
    ) -> PopoverAnchor {
        let target = self.monitor_target_for_id(monitor_id);
        let cx = ((target.work_area_dip[2] - panel_w) * 0.5).max(16.0);
        PopoverAnchor::BelowMenuBar {
            anchor_x_dip: cx,
            menubar_height_dip: MENUBAR_HEIGHT_DIP + 24.0,
        }
    }

    /// Resolves which monitor owns `instance_id` (if mounted inside a desktop card).
    pub fn instance_monitor_id(&self, instance_id: u64) -> Option<isize> {
        let pcard = self
            .layout
            .cards
            .iter()
            .find(|c| c.entries.iter().any(|e| e.instance_id == instance_id))?;
        self.card_monitor_id(pcard.card_id)
    }

    /// Updates live cross-monitor preview while dragging desktop card `card_id`.
    /// Returns `true` when the cursor is currently over a DIFFERENT monitor than `card_id`'s owner.
    pub fn handle_card_cross_monitor_drag_move(
        &mut self,
        card_id: u64,
        screen_px_opt: Option<(i32, i32)>,
        runtime: &ShellRuntime,
    ) -> bool {
        let Some((sx, sy)) = screen_px_opt else {
            self.set_active_external_preview(None, None);
            return false;
        };
        let src_mon = self
            .card_monitor_id(card_id)
            .unwrap_or(self.primary_monitor_id);
        let dst_target = self.monitor_target_at_screen_px(sx, sy, runtime);
        if dst_target.monitor_id == src_mon {
            self.set_active_external_preview(None, None);
            return false;
        }
        let Some(card_view) = self.cards.iter().find(|c| c.card_id == card_id).cloned() else {
            self.set_active_external_preview(None, None);
            return false;
        };
        let (widget_id, display_name, tree) = card_view
            .active_entry()
            .map(|e| (e.widget_id.clone(), e.display_name.clone(), e.tree.clone()))
            .unwrap_or_else(|| ("clock_calendar".to_string(), String::new(), None));
        let place = self.compute_external_drop_target_on_monitor(
            &dst_target,
            sx,
            sy,
            card_view.size,
            Some(card_id),
        );
        let preview = ExternalWidgetDragPreview {
            widget_id,
            display_name,
            size: card_view.size,
            tree,
            live_x: place.live_x,
            live_y: place.live_y,
            snapped_x: place.snapped_x,
            snapped_y: place.snapped_y,
            merge_target_card_id: place.merge_target_card_id,
        };
        self.set_active_external_preview(Some(dst_target.monitor_id), Some(preview));
        true
    }

    /// Commits or cancels a cross-monitor desktop card drag on mouse release.
    /// Returns `true` when `card_id` was dropped onto a different monitor and handled here.
    pub fn handle_card_cross_monitor_drag_end(
        &mut self,
        card_id: u64,
        screen_px_opt: Option<(i32, i32)>,
        cancelled: bool,
        runtime: &ShellRuntime,
    ) -> bool {
        self.set_active_external_preview(None, None);
        if cancelled {
            return false;
        }
        let Some((sx, sy)) = screen_px_opt else {
            return false;
        };
        let src_mon = self
            .card_monitor_id(card_id)
            .unwrap_or(self.primary_monitor_id);
        let dst_target = self.monitor_target_at_screen_px(sx, sy, runtime);
        if dst_target.monitor_id == src_mon {
            return false;
        }
        let Some(card_size) = self
            .layout
            .cards
            .iter()
            .find(|c| c.card_id == card_id)
            .map(|c| c.size)
        else {
            return false;
        };
        let place = self.compute_external_drop_target_on_monitor(
            &dst_target,
            sx,
            sy,
            card_size,
            Some(card_id),
        );
        if let Some(target_id) = place.merge_target_card_id
            && target_id != card_id
        {
            let src_idx = self.layout.cards.iter().position(|c| c.card_id == card_id);
            let dst_idx = self.layout.cards.iter().position(|c| c.card_id == target_id);
            if let (Some(si), Some(di)) = (src_idx, dst_idx)
                && self.layout.cards[si].size == self.layout.cards[di].size
            {
                let moved_card = self.layout.cards.remove(si);
                let new_di = if si < di { di - 1 } else { di };
                self.layout.cards[new_di].smart_rotate_enabled = true;
                self.layout.cards[new_di].entries.extend(moved_card.entries);
                self.rebuild_views_from_layout();
                self.persist_layout();
                self.sync_runtime_summary(runtime);
                self.sync_ui_and_surface();
                return true;
            }
        }

        if let Some(pcard) = self.layout.cards.iter_mut().find(|c| c.card_id == card_id) {
            pcard.monitor_key = dst_target.monitor_key.clone();
            pcard.x_dip = place.snapped_x;
            pcard.y_dip = place.snapped_y;
        }
        self.rebuild_views_from_layout();
        self.persist_layout();
        self.sync_runtime_summary(runtime);
        self.sync_ui_and_surface();
        true
    }
}

/// Wires pointer drag (including cross-monitor drag handoff), Smart Stack paging, monitor-aware
/// context menus, and Dev Mode callbacks for a specific display (`surface_monitor_id`).
pub fn build_desktop_widgets_callbacks_for_monitor(
    surface_monitor_id: Option<isize>,
    runtime: Arc<ShellRuntime>,
    controller: Arc<Mutex<DesktopWidgetsController>>,
    popovers: Arc<Mutex<PopoverController>>,
) -> DesktopWidgetsCallbacks {
    let ctrl_node = Arc::clone(&controller);
    let on_node_action = Some(Arc::new(move |token: shell_widget_ir::CallbackToken| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_node.lock() {
            match token.slot_id.as_str() {
                "note_clear" => ctrl.clear_widget_note_text(token.instance_id, None),
                "note_copy" => ctrl.copy_widget_note_text(token.instance_id),
                _ => {}
            }
            ctrl.invoke_callback(token);
        }
    }) as Arc<dyn Fn(shell_widget_ir::CallbackToken) + Send + Sync>);

    let ctrl_page = Arc::clone(&controller);
    let on_select_stack_page = Some(Arc::new(move |card_id, page_idx| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_page.lock() {
            ctrl.select_stack_page(card_id, page_idx);
        }
    }) as Arc<dyn Fn(u64, usize) + Send + Sync>);

    let ctrl_move = Arc::clone(&controller);
    let on_commit_card_move = Some(Arc::new(move |card_id, x, y, merge_target| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_move.lock() {
            ctrl.commit_card_move(card_id, x, y, merge_target);
        }
    }) as WidgetMoveCommitCallback);

    let ctrl_drag_mv = Arc::clone(&controller);
    let rt_drag_mv = Arc::clone(&runtime);
    let on_card_drag_move = Some(Arc::new(move |card_id, screen_px| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        ctrl_drag_mv
            .lock()
            .map(|mut ctrl| ctrl.handle_card_cross_monitor_drag_move(card_id, screen_px, &rt_drag_mv))
            .unwrap_or(false)
    }) as WidgetCardDragMoveCallback);

    let ctrl_drag_end = Arc::clone(&controller);
    let rt_drag_end = Arc::clone(&runtime);
    let on_card_drag_end = Some(Arc::new(move |card_id, screen_px, cancelled| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        ctrl_drag_end
            .lock()
            .map(|mut ctrl| {
                ctrl.handle_card_cross_monitor_drag_end(card_id, screen_px, cancelled, &rt_drag_end)
            })
            .unwrap_or(false)
    }) as WidgetCardDragEndCallback);

    let ctrl_ctx = Arc::clone(&controller);
    let rt_ctx = Arc::clone(&runtime);
    let pop_ctx = Arc::clone(&popovers);
    let on_open_context_menu = Some(Arc::new(move |card_id, x_dip: f32, y_dip: f32| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        let locale = rt_ctx.locale();
        let payload = ctrl_ctx.lock().ok().and_then(|c| {
            let mon_id = surface_monitor_id.or_else(|| c.card_monitor_id(card_id));
            c.build_context_menu_for_card(card_id, locale)
                .map(|content| (content, mon_id))
        });
        if let Some((content, mon_id)) = payload {
            let anchor = PopoverAnchor::BelowMenuBar {
                anchor_x_dip: x_dip.max(8.0),
                menubar_height_dip: y_dip.max(MENUBAR_HEIGHT_DIP),
            };
            show_popover_content_on_monitor(
                ActivePopoverSource::WidgetCardMenu(card_id),
                anchor,
                mon_id,
                content,
                &rt_ctx,
                &pop_ctx,
            );
        }
    }) as WidgetContextMenuCallback);

    let ctrl_insp = Arc::clone(&controller);
    let rt_insp = Arc::clone(&runtime);
    let pop_insp = Arc::clone(&popovers);
    let on_open_inspector = Some(Arc::new(move |inst_id: u64| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        let payload = ctrl_insp.lock().ok().and_then(|c| {
            let mon_id = surface_monitor_id.or_else(|| c.instance_monitor_id(inst_id));
            c.dev_snapshot_for(inst_id).map(|snap| {
                (
                    snap,
                    c.wireframe_on,
                    c.centered_anchor_for_monitor(mon_id, 440.0),
                    mon_id,
                )
            })
        });
        if let Some((snapshot, wireframe_on, anchor, mon_id)) = payload {
            let content = PopoverContent::WidgetInspector(WidgetDevInspectorState {
                snapshot,
                active_tab: WidgetInspectorTab::Diagnostics,
                wireframe_on,
                locale: rt_insp.locale(),
            });
            show_popover_content_on_monitor(
                ActivePopoverSource::WidgetInspector(inst_id),
                anchor,
                mon_id,
                content,
                &rt_insp,
                &pop_insp,
            );
        }
    }) as Arc<dyn Fn(u64) + Send + Sync>);

    let ctrl_note = Arc::clone(&controller);
    let on_note_text_change = Some(Arc::new(move |inst_id: u64, _slot_id: String, text: String| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_note.lock() {
            ctrl.set_widget_note_text(inst_id, text);
        }
    }) as WidgetNoteTextChangeCallback);

    let ctrl_rel = Arc::clone(&controller);
    let on_release_keyboard_focus = Some(Arc::new(move || {
        if let Ok(ctrl) = ctrl_rel.lock() {
            let wake = surface_monitor_id
                .and_then(|id| ctrl.secondary_surfaces.get(&id).map(|s| s.surface_wake.clone()))
                .unwrap_or_else(|| ctrl.surface_wake());
            wake.release_keyboard_focus();
        }
    }) as Arc<dyn Fn() + Send + Sync>);

    let ctrl_retry = controller;
    let rt_retry = runtime;
    let on_retry_instance = Some(Arc::new(move |inst_id: u64| {
        let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::WindowLifecycle);
        if let Ok(mut ctrl) = ctrl_retry.lock() {
            ctrl.apply_dev_action(WidgetDevAction::ReloadScript(inst_id), &rt_retry);
        }
    }) as Arc<dyn Fn(u64) + Send + Sync>);

    DesktopWidgetsCallbacks {
        on_node_action,
        on_select_stack_page,
        on_commit_card_move,
        on_card_drag_move,
        on_card_drag_end,
        on_open_context_menu,
        on_open_inspector,
        on_retry_instance,
        on_note_text_change,
        on_release_keyboard_focus,
    }
}
