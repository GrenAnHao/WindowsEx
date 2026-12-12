//! Cross-window drag-out handoff from Widget Gallery or Visual Stack Editor onto the
//! transparent `desktop_widgets` surface.

use std::sync::{Arc, Mutex};

use shell_ui::widget_renderer::{
    CardRectDip, ExternalWidgetDragPreview, find_merge_target_card, resolve_non_overlapping_position,
};
use shell_ui::{PopoverContent, PopoverWidgetDragEvent, PopoverWidgetDragSource};
use shell_widget_ir::WidgetSize;

use crate::popovers::PopoverController;
use crate::state::ShellRuntime;

use super::controller::DesktopWidgetsController;
use super::monitor_surfaces::WidgetMonitorTarget;

pub(crate) struct ExternalDropPlacement {
    pub(crate) live_x: f32,
    pub(crate) live_y: f32,
    pub(crate) snapped_x: f32,
    pub(crate) snapped_y: f32,
    pub(crate) merge_target_card_id: Option<u64>,
}

impl DesktopWidgetsController {
    #[allow(dead_code)]
    pub(crate) fn compute_external_drop_target(
        &self,
        sx: i32,
        sy: i32,
        size: WidgetSize,
        exclude_card_id: Option<u64>,
    ) -> ExternalDropPlacement {
        let target = self.primary_monitor_target();
        self.compute_external_drop_target_on_monitor(&target, sx, sy, size, exclude_card_id)
    }

    pub(crate) fn compute_external_drop_target_on_monitor(
        &self,
        target: &WidgetMonitorTarget,
        sx: i32,
        sy: i32,
        size: WidgetSize,
        exclude_card_id: Option<u64>,
    ) -> ExternalDropPlacement {
        let scale = target.dpi_scale.max(0.5);
        let (w, h) = size.dimensions_dip();
        let wx = (sx - target.work_area_origin_px.0) as f32 / scale;
        let wy = (sy - target.work_area_origin_px.1) as f32 / scale;
        let min_x = target.work_area_dip[0] + 8.0;
        let min_y = target.work_area_dip[1] + 8.0;
        let max_x = (target.work_area_dip[0] + target.work_area_dip[2] - w - 8.0).max(min_x);
        let max_y = (target.work_area_dip[1] + target.work_area_dip[3] - h - 8.0).max(min_y);
        let live_x = (wx - w * 0.5).clamp(min_x, max_x);
        let live_y = (wy - h * 0.5).clamp(min_y, max_y);

        let dragged_rect = CardRectDip {
            x: live_x,
            y: live_y,
            w,
            h,
        };
        let displays = self.active_displays();
        let monitor_cards = self.cards_for_monitor(target.monitor_id, &displays);
        let merge_candidates: Vec<(u64, WidgetSize, CardRectDip)> = monitor_cards
            .iter()
            .filter(|c| exclude_card_id != Some(c.card_id))
            .map(|c| {
                let (cw, ch) = c.size.dimensions_dip();
                (
                    c.card_id,
                    c.size,
                    CardRectDip {
                        x: c.x_dip,
                        y: c.y_dip,
                        w: cw,
                        h: ch,
                    },
                )
            })
            .collect();
        let merge_target_card_id =
            find_merge_target_card(u64::MAX, dragged_rect, size, &merge_candidates);

        let occupied: Vec<CardRectDip> = monitor_cards
            .iter()
            .filter(|c| exclude_card_id != Some(c.card_id))
            .map(|c| {
                let (cw, ch) = c.size.dimensions_dip();
                CardRectDip {
                    x: c.x_dip,
                    y: c.y_dip,
                    w: cw,
                    h: ch,
                }
            })
            .collect();
        let (snapped_x, snapped_y) = if size.is_accessory() {
            (live_x, live_y)
        } else {
            resolve_non_overlapping_position(
                live_x,
                live_y,
                size,
                &occupied,
                target.work_area_dip,
            )
        };

        ExternalDropPlacement {
            live_x,
            live_y,
            snapped_x,
            snapped_y,
            merge_target_card_id,
        }
    }
}

/// Processes a cross-window drag move/drop/cancel event from Widget Gallery or Visual Stack Editor.
pub fn handle_popover_widget_drag_event(
    ev: PopoverWidgetDragEvent,
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    match ev {
        PopoverWidgetDragEvent::Move {
            source,
            widget_id,
            display_name,
            size,
            tree,
            screen_px: (sx, sy),
        } => handle_drag_move(
            source,
            widget_id,
            display_name,
            size,
            tree.map(|b| *b),
            (sx, sy),
            runtime,
            popovers,
        ),
        PopoverWidgetDragEvent::Drop {
            source,
            widget_id,
            size,
            screen_px: (sx, sy),
        } => handle_drag_drop(source, widget_id, size, (sx, sy), runtime, popovers),
        PopoverWidgetDragEvent::Cancel => handle_drag_cancel(runtime, popovers),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_drag_move(
    source: PopoverWidgetDragSource,
    widget_id: String,
    display_name: String,
    size: WidgetSize,
    tree: Option<shell_widget_ir::WidgetTree>,
    screen_px: (i32, i32),
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let inside = if let Ok(mut pop) = popovers.lock() {
        pop.set_dismiss_guard_override(true, runtime);
        pop.is_screen_point_inside_card(screen_px.0, screen_px.1)
    } else {
        true
    };

    runtime.popover_handle.update_if(move |st, _| {
        let mut changed = st.set_drag_out_dimmed(!inside);
        if let PopoverContent::StackEditor(ed) = &mut st.content
            && ed.drag_outside != !inside
        {
            ed.drag_outside = !inside;
            changed = true;
        }
        if let PopoverContent::WidgetGallery(gal) = &mut st.content
            && let Some(ref mut drag) = gal.active_drag
            && drag.outside != !inside
        {
            drag.outside = !inside;
            changed = true;
        }
        changed
    });

    if inside {
        if let Some(ctrl_arc) = super::resolve_widgets_controller(runtime)
            && let Ok(mut ctrl) = ctrl_arc.lock()
        {
            ctrl.set_active_external_preview(None, None);
        }
        return;
    }

    let exclude_card = match source {
        PopoverWidgetDragSource::Gallery => None,
        PopoverWidgetDragSource::StackEditor { card_id, .. } => Some(card_id),
    };
    let Some(ctrl_arc) = super::resolve_widgets_controller(runtime) else {
        return;
    };
    if let Ok(mut ctrl) = ctrl_arc.lock() {
        let resolved_tree = tree.or_else(|| match source {
            PopoverWidgetDragSource::StackEditor { card_id, instance_id } => ctrl
                .cards
                .iter()
                .find(|c| c.card_id == card_id)
                .and_then(|c| c.entries.iter().find(|e| e.instance_id == instance_id))
                .and_then(|e| e.tree.clone()),
            PopoverWidgetDragSource::Gallery => {
                if let Some(cached) = ctrl.drag_preview_cache.get(&(widget_id.clone(), size)) {
                    Some(cached.clone())
                } else {
                    let evaluated = DesktopWidgetsController::evaluate_preview_tree_standalone(
                        &widget_id,
                        size,
                        ctrl.locale,
                    );
                    if let Some(ref t) = evaluated {
                        ctrl.drag_preview_cache
                            .insert((widget_id.clone(), size), t.clone());
                    }
                    evaluated
                }
            }
        });
        let target = ctrl.monitor_target_at_screen_px(screen_px.0, screen_px.1, runtime);
        let place = ctrl.compute_external_drop_target_on_monitor(
            &target,
            screen_px.0,
            screen_px.1,
            size,
            exclude_card,
        );
        let preview = ExternalWidgetDragPreview {
            widget_id,
            display_name,
            size,
            tree: resolved_tree,
            live_x: place.live_x,
            live_y: place.live_y,
            snapped_x: place.snapped_x,
            snapped_y: place.snapped_y,
            merge_target_card_id: place.merge_target_card_id,
        };
        ctrl.set_active_external_preview(Some(target.monitor_id), Some(preview));
    }
}

fn handle_drag_drop(
    source: PopoverWidgetDragSource,
    widget_id: String,
    size: WidgetSize,
    screen_px: (i32, i32),
    runtime: &Arc<ShellRuntime>,
    popovers: &Arc<Mutex<PopoverController>>,
) {
    let inside = if let Ok(mut pop) = popovers.lock() {
        let inside_now = pop.is_screen_point_inside_card(screen_px.0, screen_px.1);
        pop.set_dismiss_guard_override(false, runtime);
        inside_now
    } else {
        true
    };

    runtime.popover_handle.update(|st, _| {
        st.set_drag_out_dimmed(false);
        if let PopoverContent::StackEditor(ed) = &mut st.content {
            ed.drag_active_instance = None;
            ed.drag_offset_dip = [0.0, 0.0];
            ed.drag_outside = false;
        }
        if let PopoverContent::WidgetGallery(gal) = &mut st.content {
            gal.active_drag = None;
        }
    });

    if let Some(ctrl_arc) = super::resolve_widgets_controller(runtime)
        && let Ok(mut ctrl) = ctrl_arc.lock()
    {
        ctrl.set_active_external_preview(None, None);
    }

    if inside {
        return;
    }

    let Some(ctrl_arc) = super::resolve_widgets_controller(runtime) else {
        return;
    };
    match source {
        PopoverWidgetDragSource::Gallery => {
            if let Ok(mut ctrl) = ctrl_arc.lock() {
                ctrl.mount_new_widget_at(&widget_id, size, Some(screen_px), runtime);
            }
            if !size.is_accessory()
                && let Ok(mut pop) = popovers.lock()
            {
                pop.close(runtime);
            }
        }
        PopoverWidgetDragSource::StackEditor {
            card_id,
            instance_id,
        } => {
            let (keep_open, next_ed) = if let Ok(mut ctrl) = ctrl_arc.lock() {
                let keep = ctrl.detach_stack_entry(card_id, instance_id, Some(screen_px), runtime);
                let ed = if keep {
                    ctrl.build_stack_editor_state(card_id, runtime.locale())
                } else {
                    None
                };
                (keep, ed)
            } else {
                (false, None)
            };
            if !keep_open || next_ed.is_none() {
                if let Ok(mut pop) = popovers.lock() {
                    pop.close(runtime);
                }
            } else if let Some(ed) = next_ed {
                runtime.popover_handle.update(move |st, _| {
                    if let PopoverContent::StackEditor(cur) = &mut st.content {
                        cur.active_index = ed.active_index;
                        cur.smart_rotate = ed.smart_rotate;
                        cur.entries = ed.entries;
                        st.snap_stack_editor_scroll(ed.active_index as f32);
                    }
                });
            }
        }
    }
}

fn handle_drag_cancel(runtime: &Arc<ShellRuntime>, popovers: &Arc<Mutex<PopoverController>>) {
    if let Ok(mut pop) = popovers.lock() {
        pop.set_dismiss_guard_override(false, runtime);
    }
    runtime.popover_handle.update(|st, _| {
        st.set_drag_out_dimmed(false);
        if let PopoverContent::StackEditor(ed) = &mut st.content {
            ed.drag_active_instance = None;
            ed.drag_offset_dip = [0.0, 0.0];
            ed.drag_outside = false;
        }
        if let PopoverContent::WidgetGallery(gal) = &mut st.content {
            gal.active_drag = None;
        }
    });
    if let Some(ctrl_arc) = super::resolve_widgets_controller(runtime)
        && let Ok(mut ctrl) = ctrl_arc.lock()
    {
        ctrl.set_active_external_preview(None, None);
    }
}
