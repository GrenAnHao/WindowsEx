//! Apple-style Liquid Glass vertical carousel stage, overhanging remove badges, and
//! drag-to-desktop detach gesture handling for [`super::stack_editor`].

use rune::{Color, El, Phase, Spring, TextStyle, col, el, icon, row, text};
use shell_widget_ir::{SfSymbol, WidgetSize, WidgetTree};

use crate::colors::{
    widget_card_shadow_color, widget_stack_carousel_chrome, widget_stack_dot_color,
};
use crate::tokens::CC_PAD_DIP;
use crate::widget_renderer::icon_for_sf_symbol;

use super::model::{
    PopoverContent, PopoverState, PopoverWidgetDragEvent, PopoverWidgetDragSource,
};
use super::stack_editor::{
    StackEditorAction, StackEditorEntryView, StackEditorState, stack_editor_size_dip,
};
use super::widget_gallery_grid::render_widget_preview_card;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_carousel_row(
    s: &PopoverState,
    ed: &StackEditorState,
    active_idx: usize,
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    mut_fg: Color,
    card_border: Color,
    knob_white: Color,
) -> El {
    let total = ed.entries.len();
    let card_id = ed.card_id;
    let (panel_w, panel_h) = stack_editor_size_dip(ed);
    let well_h = (panel_h - 196.0).clamp(210.0, 290.0);
    let well_w = (panel_w - CC_PAD_DIP * 2.0 - 20.0).max(240.0);

    let (raw_w, raw_h) = ed.size.dimensions_dip();
    let fit_scale = ((well_w - 52.0) / raw_w).min((well_h - 76.0) / raw_h).min(0.96);
    let disp_w = raw_w * fit_scale;
    let disp_h = raw_h * fit_scale;
    let stride = disp_h + 46.0;
    let base_top = ((well_h - disp_h) * 0.5 - 10.0).max(18.0);
    let scroll_pos = s.stack_editor_scroll.pos;
    let (well_top, well_bot, rim_top, rim_bot, badge_bg, badge_fg) =
        widget_stack_carousel_chrome(dark, reduce_transparency);

    let mut stage_items = el().key("stack-ed-well-items").w_full().h_full();
    for (idx, entry) in ed.entries.iter().enumerate() {
        let delta = idx as f32 - scroll_pos;
        if delta.abs() > 1.7 {
            continue;
        }
        let card_y = base_top + delta * stride;
        let card_x = (well_w - disp_w) * 0.5;
        let slot_scale = (1.0 - delta.abs() * 0.06).clamp(0.86, 1.0);
        let slot_alpha = (1.0 - (delta.abs() - 0.85).max(0.0) * 0.7).clamp(0.45, 1.0);
        stage_items = stage_items.child(render_carousel_slot(
            s,
            ed,
            idx,
            active_idx,
            entry,
            card_x,
            card_y,
            disp_w,
            disp_h,
            fit_scale,
            slot_scale,
            slot_alpha,
            dark,
            reduce_transparency,
            pri,
            sec,
            mut_fg,
            card_border,
            badge_bg,
            badge_fg,
            knob_white,
        ));
    }

    let glass_well = el()
        .key("stack-ed-glass-well")
        .grow(1.0)
        .h(well_h)
        .radius(28.0)
        .continuous_corners()
        .clip_rounded(28.0)
        .gradient(well_top, well_bot)
        .border_gradient(1.1, rim_top, rim_bot)
        .on_wheel(move |st: &mut PopoverState, ev, tx| {
            if total <= 1 || ev.dy.abs() < 0.01 {
                return false;
            }
            if st.clock_now > 0.0 && st.clock_now < st.stack_wheel_cooldown_until {
                return true;
            }
            st.stack_wheel_cooldown_until = st.clock_now + 0.16;
            let next_idx = if ev.dy < 0.0 {
                (active_idx + 1) % total
            } else {
                (active_idx + total - 1) % total
            };
            st.stack_editor_scroll.retarget(next_idx as f32);
            if let PopoverContent::StackEditor(inner) = &mut st.content {
                inner.active_index = next_idx;
            }
            if let Some(cb) = &st.callbacks.on_stack_editor_action {
                cb(StackEditorAction::SelectActive {
                    card_id,
                    index: next_idx,
                });
            }
            tx.wake_after(std::time::Duration::ZERO);
            true
        })
        .child(stage_items);

    let mut dots_col = col().w(14.0).center().gap(6.0);
    for idx in 0..total {
        let active = idx == active_idx;
        let dot_sz = if active { 6.5 } else { 5.0 };
        let dot_col = widget_stack_dot_color(active, dark);
        dots_col = dots_col.child(
            row()
                .key(format!("stack-ed-dot-{idx}"))
                .role("button")
                .label(format!("Stack item {}", idx + 1))
                .size(12.0, 12.0)
                .center()
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    st.stack_editor_scroll.retarget(idx as f32);
                    if let PopoverContent::StackEditor(inner) = &mut st.content {
                        inner.active_index = idx;
                    }
                    if let Some(cb) = &st.callbacks.on_stack_editor_action {
                        cb(StackEditorAction::SelectActive { card_id, index: idx });
                    }
                })
                .motion(Spring::NONE)
                .child(
                    el().size(dot_sz, dot_sz)
                        .radius(dot_sz * 0.5)
                        .fill(dot_col)
                        .a11y_hidden(),
                ),
        );
    }

    row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(glass_well)
        .child(dots_col)
}

#[allow(clippy::too_many_arguments)]
fn render_carousel_slot(
    s: &PopoverState,
    ed: &StackEditorState,
    idx: usize,
    active_idx: usize,
    entry: &StackEditorEntryView,
    card_x: f32,
    card_y: f32,
    disp_w: f32,
    disp_h: f32,
    fit_scale: f32,
    slot_scale: f32,
    slot_alpha: f32,
    dark: bool,
    reduce_transparency: bool,
    pri: Color,
    sec: Color,
    mut_fg: Color,
    card_border: Color,
    badge_bg: Color,
    badge_fg: Color,
    knob_white: Color,
) -> El {
    let card_id = ed.card_id;
    let total = ed.entries.len();
    let can_remove = total > 1;
    let inst_id = entry.instance_id;
    let is_dragged_here = ed.drag_active_instance == Some(inst_id);
    let (dx, dy) = if is_dragged_here && !ed.drag_outside {
        (ed.drag_offset_dip[0] * 0.35, ed.drag_offset_dip[1] * 0.35)
    } else {
        (0.0, 0.0)
    };

    let face = render_widget_preview_card(
        &s.photo_cache,
        &format!("stack-ed-preview-{inst_id}"),
        inst_id,
        ed.size,
        disp_w,
        disp_h,
        fit_scale,
        entry.tree.as_ref(),
        &entry.display_name,
        ed.locale,
        dark,
        reduce_transparency,
        card_border,
        pri,
        sec,
        mut_fg,
        !entry.enabled,
    )
    .shadow(8.0, 20.0, widget_card_shadow_color(dark, is_dragged_here))
    .shadow_outside();

    let wid_drag = entry.widget_id.clone();
    let name_drag = entry.display_name.clone();
    let tree_drag = entry.tree.clone();
    let sz_drag = ed.size;

    let card_holder = if idx == active_idx {
        el().key(format!("stack-ed-card-drag-{inst_id}"))
            .size(disp_w, disp_h)
            .hit()
            .on_drag(move |st: &mut PopoverState, d, tx| {
                handle_carousel_card_drag(
                    st,
                    d,
                    tx,
                    card_id,
                    inst_id,
                    idx,
                    total,
                    &wid_drag,
                    &name_drag,
                    sz_drag,
                    &tree_drag,
                );
            })
            .motion(Spring::NONE)
            .child(face)
    } else {
        row()
            .key(format!("stack-ed-card-pick-{inst_id}"))
            .role("button")
            .label(entry.display_name.clone())
            .size(disp_w, disp_h)
            .hit()
            .on_press(move |st: &mut PopoverState| {
                st.stack_editor_scroll.retarget(idx as f32);
                if let PopoverContent::StackEditor(inner) = &mut st.content {
                    inner.active_index = idx;
                }
                if let Some(cb) = &st.callbacks.on_stack_editor_action {
                    cb(StackEditorAction::SelectActive { card_id, index: idx });
                }
            })
            .motion(Spring::NONE)
            .child(face)
    };

    let mut slot = el()
        .key(format!("stack-ed-slot-{inst_id}"))
        .absolute(card_x + dx, card_y + dy)
        .size(disp_w, disp_h + 26.0)
        .scale(slot_scale)
        .opacity(slot_alpha)
        .child(card_holder)
        .child(
            row()
                .absolute(0.0, disp_h + 6.0)
                .w(disp_w)
                .center()
                .child(
                    text(entry.display_name.clone())
                        .font(TextStyle::new(12.5, 620.0))
                        .color(if entry.enabled { pri } else { sec })
                        .truncate(),
                ),
        );

    if can_remove {
        slot = slot.child(
            row()
                .key(format!("stack-ed-del-{inst_id}"))
                .role("button")
                .label(format!("Remove {}", entry.display_name))
                .absolute(-7.0, -7.0)
                .size(24.0, 24.0)
                .center()
                .radius(12.0)
                .fill(badge_bg)
                .hover(badge_bg)
                .border(1.0, knob_white.alpha(0.35))
                .hit()
                .on_press(move |st: &mut PopoverState| {
                    if let PopoverContent::StackEditor(inner) = &mut st.content
                        && inner.entries.len() > 1
                    {
                        inner.entries.retain(|e| e.instance_id != inst_id);
                        inner.active_index =
                            inner.active_index.min(inner.entries.len().saturating_sub(1));
                        st.stack_editor_scroll
                            .retarget(inner.active_index as f32);
                    }
                    if let Some(cb) = &st.callbacks.on_stack_editor_action {
                        cb(StackEditorAction::RemoveEntry {
                            card_id,
                            instance_id: inst_id,
                        });
                    }
                })
                .motion(Spring::NONE)
                .child(icon(icon_for_sf_symbol(SfSymbol::Minus), 11.0).color(badge_fg)),
        );
    }
    slot
}

#[allow(clippy::too_many_arguments)]
fn handle_carousel_card_drag(
    st: &mut PopoverState,
    d: &rune::Drag,
    tx: &mut rune::Tx,
    card_id: u64,
    inst_id: u64,
    idx: usize,
    total: usize,
    wid_drag: &str,
    name_drag: &str,
    sz_drag: WidgetSize,
    tree_drag: &Option<WidgetTree>,
) {
    let can_remove = total > 1;
    let moved = (d.dx * d.dx + d.dy * d.dy).sqrt() > 6.0;
    match d.phase {
        Phase::Down => {}
        Phase::Move => {
            if !moved {
                return;
            }
            let [wx, wy] = d.window_point();
            let outside = !st.is_point_in_card_dip(wx, wy);
            st.drag_out_dimmed = outside && can_remove;
            if let PopoverContent::StackEditor(inner) = &mut st.content {
                inner.drag_active_instance = Some(inst_id);
                inner.drag_offset_dip = [d.dx, d.dy];
                inner.drag_outside = outside;
            }
            if can_remove
                && let Some(screen_px) = d.screen_point()
                && let Some(cb) = &st.callbacks.on_widget_drag_event
            {
                cb(PopoverWidgetDragEvent::Move {
                    source: PopoverWidgetDragSource::StackEditor {
                        card_id,
                        instance_id: inst_id,
                    },
                    widget_id: wid_drag.to_string(),
                    display_name: name_drag.to_string(),
                    size: sz_drag,
                    tree: tree_drag.clone().map(Box::new),
                    screen_px,
                });
            }
            tx.wake_after(std::time::Duration::ZERO);
        }
        Phase::Up => {
            let [wx, wy] = d.window_point();
            let outside = !st.is_point_in_card_dip(wx, wy);
            st.drag_out_dimmed = false;
            if let PopoverContent::StackEditor(inner) = &mut st.content {
                inner.drag_active_instance = None;
                inner.drag_offset_dip = [0.0, 0.0];
                inner.drag_outside = false;
            }
            if !d.cancelled() && moved && outside && can_remove {
                if let Some(screen_px) = d.screen_point()
                    && let Some(cb) = &st.callbacks.on_widget_drag_event
                {
                    cb(PopoverWidgetDragEvent::Drop {
                        source: PopoverWidgetDragSource::StackEditor {
                            card_id,
                            instance_id: inst_id,
                        },
                        widget_id: wid_drag.to_string(),
                        size: sz_drag,
                        screen_px,
                    });
                } else if let Some(cb) = &st.callbacks.on_stack_editor_action {
                    cb(StackEditorAction::DetachEntry {
                        card_id,
                        instance_id: inst_id,
                        screen_px: d.screen_point(),
                    });
                }
                return;
            }
            if let Some(cb) = &st.callbacks.on_widget_drag_event {
                cb(PopoverWidgetDragEvent::Cancel);
            }
            if !d.cancelled() && moved && d.dy.abs() > 42.0 && total > 1 {
                let delta_page = if d.dy < 0.0 { 1 } else { -1 };
                let next_idx = ((idx as isize + delta_page).rem_euclid(total as isize)) as usize;
                st.stack_editor_scroll.retarget(next_idx as f32);
                if let PopoverContent::StackEditor(inner) = &mut st.content {
                    inner.active_index = next_idx;
                }
                if let Some(cb) = &st.callbacks.on_stack_editor_action {
                    cb(StackEditorAction::SelectActive {
                        card_id,
                        index: next_idx,
                    });
                }
            }
        }
    }
}
