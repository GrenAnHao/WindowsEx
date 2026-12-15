//! Single widget card & native Smart Stack container renderer:
//! - Indistinguishable resting appearance between single widget cards and Smart Stacks
//! - Gutter-centered borderless floating dots on hover / wheel (`dotCx`, auto-hide `1.8s`)
//! - Drag-to-snap & same-size drag-to-merge (`1.035x` halo target / `0.90x` dragged hint)
//! - Inline HIG fault fallback card (`ERR` / `TRAP`) and zero-overhead Dev Mode caliper overlay

use rune::{Cursor, El, Phase, Spring, TextStyle, TxHandler, col, el, icon, row, text};
use shell_widget_ir::{
    KeyedWidgetNode, SfSymbol, WidgetBackground, WidgetHealthState, WidgetNode,
};

use crate::colors::{
    widget_button_interaction_colors, widget_card_shadow_color, widget_merge_halo_colors,
    widget_semantic_color, widget_stack_dot_color,
};
use crate::i18n::UiLocale;
use crate::motion::{
    AnalyticSpring1D, SPRING_WIDGET_HOVER_SCALE, SPRING_WIDGET_MERGE_HALO,
};

use super::dev_overlay::{render_card_wireframe_and_caliper, render_dev_status_pill};
use super::grid::{CardRectDip, compute_stack_dot_center_x, find_merge_target_card, resolve_non_overlapping_position};
use super::mode_color::resolve_widget_palette;
use super::primitives::render_widget_tree_interactive;
use super::skeleton::render_widget_skeleton_card;
use super::stack_motion::{render_card_face_for_entry, render_stack_relay_body};
use super::symbols::icon_for_sf_symbol;
use super::tokens::{
    STACK_DOT_ACTIVE_DIP, STACK_DOT_INACTIVE_DIP, STACK_MERGE_DRAG_SCALE,
    STACK_MERGE_TARGET_SCALE,
};
use super::{
    DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, StackRelayTransition,
    WidgetDragSession,
};

/// Renders one standalone card or Smart Stack on the desktop layer (plus optional floating dots).
pub fn render_desktop_widget_card(state: &DesktopWidgetsState, card: &DesktopWidgetCardView) -> El {
    let rect = state.card_rect_dip(card);
    let mode = card
        .mode_override
        .unwrap_or_else(|| state.appearance_policy.resolve(state.desktop_focused));
    let active_entry = card.active_entry();
    let is_dragging = state
        .drag_session
        .as_ref()
        .is_some_and(|d| d.card_id == card.card_id);
    let is_cross_monitor_hidden = state
        .drag_session
        .as_ref()
        .is_some_and(|d| d.card_id == card.card_id && d.cross_monitor_hidden);
    if is_cross_monitor_hidden {
        return render_cross_monitor_hidden_drag_slot(card.card_id, rect);
    }
    let is_merge_target = state
        .drag_session
        .as_ref()
        .and_then(|d| d.merge_target_card_id)
        == Some(card.card_id)
        || state
            .external_drag_preview
            .as_ref()
            .and_then(|p| p.merge_target_card_id)
            == Some(card.card_id);
    let drag_shrinking = is_dragging
        && state
            .drag_session
            .as_ref()
            .and_then(|d| d.merge_target_card_id)
            .is_some();

    let hovered = state.hovered_card_id == Some(card.card_id);
    let has_interactive_controls = active_entry
        .and_then(|e| e.tree.as_ref())
        .is_some_and(|t| tree_has_interactive_controls(&t.root));
    let lift_on_hover = hovered && !has_interactive_controls;
    let outer_r = card.size.outer_radius_dip();
    let card_scale = resolve_card_scale(drag_shrinking, is_merge_target, is_dragging, lift_on_hover, state.reduce_motion);
    let scale_spring = if is_dragging || is_merge_target || drag_shrinking {
        SPRING_WIDGET_MERGE_HALO
    } else {
        SPRING_WIDGET_HOVER_SCALE
    };

    let mut inner_surface = if let Some(tr) = state.stack_relay_transitions.get(&card.card_id) {
        render_stack_relay_body(state, card, tr, active_entry, mode, rect.w, rect.h, outer_r)
    } else if let Some(entry) = active_entry {
        render_card_face_for_entry(state, card, entry, mode, hovered, rect.w, rect.h, outer_r).1
    } else {
        let palette = resolve_widget_palette(
            &WidgetBackground::SystemGlass,
            mode,
            state.dark,
            state.reduce_transparency,
            hovered,
            state.aod_mode,
        );
        col()
            .w_full()
            .h_full()
            .radius(outer_r)
            .continuous_corners()
            .gradient(palette.bg_top, palette.bg_bottom)
    };

    let card_id = card.card_id;
    let has_multi_pages = card.has_multiple_enabled_pages();
    let contact_shadow_col = widget_card_shadow_color(state.dark, true);
    inner_surface = inner_surface
        .key(format!("w{card_id}-chrome-body"))
        .w_full()
        .h_full();
    let mut surface = el()
        .key(format!("widget-card-{card_id}"))
        .size(rect.w, rect.h)
        .radius(outer_r)
        .continuous_corners()
        .scale(card_scale)
        .scale_motion(scale_spring)
        .shadow(
            if is_dragging { 16.0 } else { 10.0 },
            if is_dragging { 36.0 } else { 24.0 },
            widget_card_shadow_color(state.dark, is_dragging),
        )
        .shadow(2.0, 5.0, contact_shadow_col)
        .shadow_outside()
        .on_hover_change(move |s: &mut DesktopWidgetsState, inside, tx| {
            let needs_sweep_wake = inside && !s.desktop_focused;
            update_card_hover_state(s, card_id, has_multi_pages, inside);
            if has_multi_pages || needs_sweep_wake {
                tx.wake_after(std::time::Duration::ZERO);
            }
        })
        .on_secondary_press(move |s: &mut DesktopWidgetsState, pt, _tx| {
            if let Some(cb) = &s.callbacks.on_open_context_menu {
                cb(card_id, pt.x, pt.y);
            }
        })
        .on_drag(move |s: &mut DesktopWidgetsState, d, tx| {
            let drag_ended = matches!(d.phase, Phase::Up);
            handle_card_drag(s, card_id, d);
            if drag_ended {
                tx.wake_after(std::time::Duration::ZERO);
            }
        })
        .child(inner_surface);

    if has_multi_pages {
        surface = surface.on_wheel(move |s: &mut DesktopWidgetsState, ev, tx| {
            let consumed = handle_stack_wheel(s, card_id, ev.dy);
            if consumed {
                tx.wake_after(std::time::Duration::ZERO);
            }
            consumed
        });
    }

    if is_merge_target {
        let (halo_border, halo_fill) = widget_merge_halo_colors();
        surface = surface.child(
            el().key(format!("w{card_id}-chrome-merge-halo"))
                .absolute(0.0, 0.0)
                .size(rect.w, rect.h)
                .radius(outer_r)
                .continuous_corners()
                .fill(halo_fill)
                .border(2.0, halo_border)
                .a11y_hidden(),
        );
    }

    if state.dev_mode
        && let Some(entry) = active_entry
    {
        surface = attach_dev_chrome(surface, state, rect, entry);
    }

    let mut wrapper = el()
        .key(format!("widget-slot-{card_id}"))
        .absolute(rect.x, rect.y)
        .size(rect.w, rect.h)
        .child(surface);

    if has_multi_pages && state.dots_visible_for(card) {
        wrapper = wrapper.child(render_floating_stack_dots(state, card, rect));
    }
    wrapper
}

fn render_cross_monitor_hidden_drag_slot(card_id: u64, rect: CardRectDip) -> El {
    el().key(format!("widget-slot-{card_id}"))
        .absolute(rect.x, rect.y)
        .size(rect.w, rect.h)
        .child(
            el().key(format!("widget-card-{card_id}"))
                .size(rect.w, rect.h)
                .on_drag(move |s: &mut DesktopWidgetsState, d, tx| {
                    let drag_ended = matches!(d.phase, Phase::Up);
                    handle_card_drag(s, card_id, d);
                    if drag_ended {
                        tx.wake_after(std::time::Duration::ZERO);
                    }
                }),
        )
}

fn resolve_card_scale(
    drag_shrinking: bool,
    is_merge_target: bool,
    is_dragging: bool,
    hovered: bool,
    reduce_motion: bool,
) -> f32 {
    if drag_shrinking {
        STACK_MERGE_DRAG_SCALE
    } else if is_merge_target {
        STACK_MERGE_TARGET_SCALE
    } else if is_dragging {
        1.02
    } else if hovered && !reduce_motion {
        1.012
    } else {
        1.0
    }
}

fn update_card_hover_state(
    s: &mut DesktopWidgetsState,
    card_id: u64,
    is_stack: bool,
    inside: bool,
) {
    if inside {
        s.hovered_card_id = Some(card_id);
        s.dots_visible_until.remove(&card_id);
        if is_stack {
            let sp = s
                .stack_dots_opacity
                .entry(card_id)
                .or_insert_with(|| AnalyticSpring1D::normalized(0.0));
            sp.retarget_unit_progress(1.0);
        }
    } else {
        if s.hovered_card_id == Some(card_id) {
            s.hovered_card_id = None;
        }
        s.dots_visible_until.remove(&card_id);
        if is_stack && s.dots_hovered_card_id != Some(card_id) {
            let sp = s
                .stack_dots_opacity
                .entry(card_id)
                .or_insert_with(|| AnalyticSpring1D::normalized(0.0));
            sp.retarget_unit_progress(0.0);
        }
    }
}

pub(super) fn render_entry_or_fault(
    state: &DesktopWidgetsState,
    card: &DesktopWidgetCardView,
    entry: &DesktopWidgetItemView,
    palette: &super::mode_color::ResolvedWidgetPalette,
) -> El {
    match &entry.health {
        WidgetHealthState::CompileError(_) | WidgetHealthState::RuntimeTrap(_) => {
            render_fault_fallback_card(state, card.size.inner_padding_dip(), entry)
        }
        WidgetHealthState::Ok { .. } | WidgetHealthState::UiWarn { .. } => {
            match &entry.tree {
                Some(tree) if !tree.skeleton_loading && tree.size == card.size => {
                    render_widget_tree_interactive(
                        entry.instance_id,
                        tree,
                        palette,
                        state.dark,
                        state.callbacks.on_node_action.clone(),
                        state.live_clock_secs_of_day,
                        Some(&state.value_springs),
                        state.now_s,
                        state.reduce_motion,
                        state.locale,
                        Some(&state.photo_cache),
                        Some(&state.note_edits),
                        state.focused_notepad_instance,
                    )
                }
                _ => render_widget_skeleton_card(
                    entry.instance_id,
                    card.size,
                    &entry.widget_id,
                    state.dark,
                    state.reduce_motion,
                    state.now_s,
                ),
            }
        }
    }
}

fn render_fault_fallback_card(
    state: &DesktopWidgetsState,
    pad: f32,
    entry: &DesktopWidgetItemView,
) -> El {
    let critical = widget_semantic_color(6, state.dark, false);
    let primary = widget_semantic_color(0, state.dark, false);
    let secondary = widget_semantic_color(1, state.dark, false);
    let platter = widget_semantic_color(8, state.dark, false);

    let (compile_err_fallback, unknown_err_fallback, retry_lbl, details_lbl) =
        match state.locale {
            UiLocale::ZhCn => ("编译失败", "未知故障", "重试", "详情"),
            UiLocale::ZhTw | UiLocale::ZhHk => ("編譯失敗", "未知故障", "重試", "詳情"),
            UiLocale::EnUs => ("Compilation failed", "Unknown fault", "Retry", "Details"),
        };
    let (badge_tag, summary) = match &entry.health {
        WidgetHealthState::CompileError(errs) => {
            if let Some(first) = errs.first() {
                (
                    format!("ERR L{}:{}", first.line, first.col),
                    first.message.clone(),
                )
            } else {
                ("ERR".to_string(), compile_err_fallback.to_string())
            }
        }
        WidgetHealthState::RuntimeTrap(trap) => {
            (trap.kind.badge_tag().to_string(), trap.message.clone())
        }
        _ => ("ERR".to_string(), unknown_err_fallback.to_string()),
    };

    let inst_retry = entry.instance_id;
    let retry_cb = state.callbacks.on_retry_instance.clone();
    let inst_insp = entry.instance_id;
    let insp_cb = state.callbacks.on_open_inspector.clone();
    let (_, btn_hover, btn_press, btn_hover_border, _) =
        widget_button_interaction_colors(state.dark, state.dark, None);

    col()
        .key(format!("w{}-chrome-fault", entry.instance_id))
        .w_full()
        .h_full()
        .padding(pad)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(icon(icon_for_sf_symbol(SfSymbol::ExclamationTriangle), 15.0).color(critical))
                .child(
                    text(entry.display_name.clone())
                        .font(TextStyle::new(13.0, 600.0))
                        .color(primary)
                        .truncate()
                        .grow(1.0),
                )
                .child(
                    text(badge_tag)
                        .font(TextStyle::new(11.0, 700.0))
                        .color(critical),
                ),
        )
        .child(
            text(summary)
                .font(TextStyle::new(11.5, 400.0))
                .color(secondary)
                .max_lines(2)
                .grow(1.0),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(
                    row()
                        .key(format!("w{}-chrome-fault-retry", entry.instance_id))
                        .role("button")
                        .label(retry_lbl)
                        .min_h(24.0)
                        .px(8.0)
                        .center()
                        .radius(7.0)
                        .continuous_corners()
                        .fill(platter)
                        .border(1.0, rune::Color::TRANSPARENT)
                        .hover_fill(btn_hover)
                        .press_fill(btn_press)
                        .hover_border(btn_hover_border)
                        .cursor(Cursor::Pointer)
                        .press_scale(if state.reduce_motion { 1.0 } else { 0.95 })
                        .hit()
                        .on_press(TxHandler::any(move |_| {
                            if let Some(cb) = &retry_cb {
                                cb(inst_retry);
                            }
                        }))
                        .motion(Spring::NONE)
                        .child(
                            text(retry_lbl)
                                .font(TextStyle::new(11.5, 600.0))
                                .color(primary),
                        ),
                )
                .child(
                    row()
                        .key(format!("w{}-chrome-fault-inspect", entry.instance_id))
                        .role("button")
                        .label(details_lbl)
                        .min_h(24.0)
                        .px(8.0)
                        .center()
                        .radius(7.0)
                        .continuous_corners()
                        .fill(platter)
                        .border(1.0, rune::Color::TRANSPARENT)
                        .hover_fill(btn_hover)
                        .press_fill(btn_press)
                        .hover_border(btn_hover_border)
                        .cursor(Cursor::Pointer)
                        .press_scale(if state.reduce_motion { 1.0 } else { 0.95 })
                        .hit()
                        .on_press(TxHandler::any(move |_| {
                            if let Some(cb) = &insp_cb {
                                cb(inst_insp);
                            }
                        }))
                        .motion(Spring::NONE)
                        .child(
                            text(details_lbl)
                                .font(TextStyle::new(11.5, 600.0))
                                .color(primary),
                        ),
                ),
        )
}

fn attach_dev_chrome(
    mut surface: El,
    state: &DesktopWidgetsState,
    rect: CardRectDip,
    entry: &DesktopWidgetItemView,
) -> El {
    let pill = render_dev_status_pill(
        entry.instance_id,
        &entry.health,
        &entry.ui_issues,
        state.callbacks.on_open_inspector.clone(),
    );
    surface = surface.child(
        row()
            .key(format!("widget-{}-dev-pill-row", entry.instance_id))
            .absolute(6.0, 6.0)
            .w((rect.w - 12.0).max(20.0))
            .justify_end()
            .child(pill),
    );

    let flash_match = state.flash_rect.and_then(|(id, fr, deadline)| {
        (id == entry.instance_id && state.now_s <= deadline).then_some(fr)
    });
    let flash_phase_on = ((state.now_s * 2.0).floor() as i64) % 2 == 0;

    if state.wireframe_on || flash_match.is_some() {
        surface = surface.child(render_card_wireframe_and_caliper(
            entry.instance_id,
            [rect.x, rect.y, rect.w, rect.h],
            state.wireframe_on,
            flash_match,
            &state.last_elements,
            flash_phase_on,
        ));
    }
    surface
}

fn render_floating_stack_dots(
    state: &DesktopWidgetsState,
    card: &DesktopWidgetCardView,
    rect: CardRectDip,
) -> El {
    let other_rects: Vec<CardRectDip> = state
        .cards
        .iter()
        .filter(|c| c.card_id != card.card_id)
        .map(|c| state.card_rect_dip(c))
        .collect();
    let dot_cx = compute_stack_dot_center_x(
        rect,
        &other_rects,
        state.work_area[0] + state.work_area[2],
    );
    let col_w = 14.0_f32;
    let enabled_indices = card.enabled_entry_indices();
    let active_eff = card.effective_active_index();
    let n = enabled_indices.len();
    let total_h = (n as f32) * 10.0;
    let rel_x = dot_cx - rect.x - col_w * 0.5;
    let rel_y = (rect.h - total_h) * 0.5;
    let card_id = card.card_id;

    let dot_alpha = state.stack_dots_alpha(card);
    let mut dots = col()
        .key(format!("w{card_id}-chrome-dots"))
        .absolute(rel_x, rel_y)
        .w(col_w)
        .h(total_h)
        .center()
        .gap(4.0)
        .opacity(dot_alpha)
        .offset((1.0 - dot_alpha) * -3.0, 0.0)
        .on_hover_change(move |s: &mut DesktopWidgetsState, inside, tx| {
            if inside {
                s.dots_hovered_card_id = Some(card_id);
                s.stack_dots_opacity
                    .entry(card_id)
                    .or_insert_with(|| AnalyticSpring1D::normalized(0.0))
                    .retarget_unit_progress(1.0);
            } else if s.dots_hovered_card_id == Some(card_id) {
                s.dots_hovered_card_id = None;
                if s.hovered_card_id != Some(card_id) {
                    s.stack_dots_opacity
                        .entry(card_id)
                        .or_insert_with(|| AnalyticSpring1D::normalized(1.0))
                        .retarget_unit_progress(0.0);
                }
            }
            tx.wake_after(std::time::Duration::ZERO);
        });

    for (page_pos, &entry_idx) in enabled_indices.iter().enumerate() {
        let active = active_eff == Some(entry_idx);
        let dot_sz = if active {
            STACK_DOT_ACTIVE_DIP
        } else {
            STACK_DOT_INACTIVE_DIP
        };
        let dot_col = widget_stack_dot_color(active, state.dark);
        dots = dots.child(
            row()
                .key(format!("w{card_id}-chrome-dot-{entry_idx}"))
                .role("button")
                .label(format!("Stack page {}", page_pos + 1))
                .size(12.0, 10.0)
                .radius(5.0)
                .center()
                .cursor(Cursor::Pointer)
                .hover_scale(if state.reduce_motion { 1.0 } else { 1.25 })
                .press_scale(if state.reduce_motion { 1.0 } else { 0.88 })
                .hit()
                .on_press(move |s: &mut DesktopWidgetsState| {
                    s.dots_visible_until.insert(card_id, s.now_s + 1.2);
                    if let Some(cb) = &s.callbacks.on_select_stack_page {
                        cb(card_id, entry_idx);
                    }
                })
                .motion(Spring::NONE)
                .child(
                    el().key(format!("w{card_id}-chrome-dot-inner-{entry_idx}"))
                        .size(dot_sz, dot_sz)
                        .radius(dot_sz * 0.5)
                        .fill(dot_col)
                        .a11y_hidden(),
                ),
        );
    }
    dots
}

fn handle_stack_wheel(
    state: &mut DesktopWidgetsState,
    card_id: u64,
    dy: f32,
) -> bool {
    if dy.abs() < 0.01 {
        return false;
    }
    let has_pages = state
        .cards
        .iter()
        .find(|c| c.card_id == card_id)
        .is_some_and(DesktopWidgetCardView::has_multiple_enabled_pages);
    if !has_pages {
        return false;
    }
    if state
        .wheel_cooldown_until
        .get(&card_id)
        .is_some_and(|&until| state.now_s < until)
    {
        return true;
    }
    state.wheel_cooldown_until.insert(card_id, state.now_s + 0.18);
    state.dots_visible_until.insert(card_id, state.now_s + 1.2);
    let reduce = state.reduce_motion;
    if let Some(card) = state.cards.iter_mut().find(|c| c.card_id == card_id) {
        let enabled = card.enabled_entry_indices();
        if enabled.len() <= 1 {
            return false;
        }
        let prev_entry = card.active_entry().cloned();
        let cur_idx = card.effective_active_index().unwrap_or(enabled[0]);
        let cur_pos = enabled.iter().position(|&i| i == cur_idx).unwrap_or(0);
        let next_pos = if dy < 0.0 {
            (cur_pos + 1) % enabled.len()
        } else {
            (cur_pos + enabled.len() - 1) % enabled.len()
        };
        let next = enabled[next_pos];
        card.active_index = next;
        let next_id = card.active_entry().map(|e| e.instance_id).unwrap_or(0);
        if !reduce
            && let Some(from_entry) = prev_entry
            && from_entry.instance_id != next_id
        {
            let mut sp = AnalyticSpring1D::normalized(0.0);
            sp.retarget_unit_progress(1.0);
            state.stack_relay_transitions.insert(
                card_id,
                StackRelayTransition {
                    from_entry,
                    to_instance_id: next_id,
                    spring: sp,
                    direction: if dy < 0.0 { 1.0 } else { -1.0 },
                },
            );
        }
        if let Some(cb) = &state.callbacks.on_select_stack_page {
            cb(card_id, next);
        }
    }
    true
}

fn handle_card_drag(state: &mut DesktopWidgetsState, card_id: u64, d: &rune::Drag) {
    match d.phase {
        Phase::Down => {
            if let Some(card) = state.cards.iter().find(|c| c.card_id == card_id) {
                state.drag_session = Some(WidgetDragSession {
                    card_id,
                    start_card_x: card.x_dip,
                    start_card_y: card.y_dip,
                    live_x: card.x_dip,
                    live_y: card.y_dip,
                    merge_target_card_id: None,
                    cross_monitor_hidden: false,
                });
            }
        }
        Phase::Move => {
            let cross_hidden = state
                .callbacks
                .on_card_drag_move
                .as_ref()
                .is_some_and(|cb| cb(card_id, d.screen_point()));
            if cross_hidden {
                if let Some(sess) = &mut state.drag_session
                    && sess.card_id == card_id
                {
                    sess.cross_monitor_hidden = true;
                    sess.merge_target_card_id = None;
                }
                return;
            }
            let Some(card) = state.cards.iter().find(|c| c.card_id == card_id).cloned() else {
                return;
            };
            let (cw, ch) = card.size.dimensions_dip();
            let (live_x, live_y) = if let Some(sess) = &state.drag_session
                && sess.card_id == card_id
            {
                (sess.start_card_x + d.dx, sess.start_card_y + d.dy)
            } else {
                (card.x_dip + d.dx, card.y_dip + d.dy)
            };
            let dragged_rect = CardRectDip {
                x: live_x,
                y: live_y,
                w: cw,
                h: ch,
            };
            let candidates: Vec<(u64, shell_widget_ir::WidgetSize, CardRectDip)> = state
                .cards
                .iter()
                .filter(|c| c.card_id != card_id)
                .map(|c| {
                    let (w, h) = c.size.dimensions_dip();
                    (
                        c.card_id,
                        c.size,
                        CardRectDip {
                            x: c.x_dip,
                            y: c.y_dip,
                            w,
                            h,
                        },
                    )
                })
                .collect();
            let merge_target =
                find_merge_target_card(card_id, dragged_rect, card.size, &candidates);
            if let Some(sess) = &mut state.drag_session {
                sess.cross_monitor_hidden = false;
                sess.live_x = live_x;
                sess.live_y = live_y;
                sess.merge_target_card_id = merge_target;
            }
        }
        Phase::Up => {
            let Some(sess) = state.drag_session.take() else {
                return;
            };
            let cancelled = d.cancelled()
                || (!sess.cross_monitor_hidden && d.dx.abs() <= 4.0 && d.dy.abs() <= 4.0);
            let handled_cross = state
                .callbacks
                .on_card_drag_end
                .as_ref()
                .is_some_and(|cb| cb(card_id, d.screen_point(), cancelled));
            if cancelled || handled_cross {
                return;
            }
            if let Some(merge_id) = sess.merge_target_card_id {
                if let Some(cb) = &state.callbacks.on_commit_card_move {
                    cb(card_id, sess.live_x, sess.live_y, Some(merge_id));
                }
                return;
            }
            let Some(card) = state.cards.iter().find(|c| c.card_id == card_id) else {
                return;
            };
            let occupied: Vec<CardRectDip> = state
                .cards
                .iter()
                .filter(|c| c.card_id != card_id)
                .map(|c| {
                    let (w, h) = c.size.dimensions_dip();
                    CardRectDip {
                        x: c.x_dip,
                        y: c.y_dip,
                        w,
                        h,
                    }
                })
                .collect();
            let (sx, sy) = resolve_non_overlapping_position(
                sess.live_x,
                sess.live_y,
                card.size,
                &occupied,
                state.work_area,
            );
            let reduce = state.reduce_motion;
            if let Some((px, py)) = state.card_pos_springs.get_mut(&card_id) {
                px.snap_to(sess.live_x);
                py.snap_to(sess.live_y);
                px.set_target_with_motion(sx, reduce);
                py.set_target_with_motion(sy, reduce);
            } else {
                let mut px = AnalyticSpring1D::new(sess.live_x);
                let mut py = AnalyticSpring1D::new(sess.live_y);
                px.set_target_with_motion(sx, reduce);
                py.set_target_with_motion(sy, reduce);
                state.card_pos_springs.insert(card_id, (px, py));
            }
            if let Some(card_mut) = state.cards.iter_mut().find(|c| c.card_id == card_id) {
                card_mut.x_dip = sx;
                card_mut.y_dip = sy;
            }
            if let Some(cb) = &state.callbacks.on_commit_card_move {
                cb(card_id, sx, sy, None);
            }
        }
    }
}

fn tree_has_interactive_controls(node: &KeyedWidgetNode) -> bool {
    match &node.node {
        WidgetNode::Button { .. } | WidgetNode::Toggle { .. } | WidgetNode::NotePad { .. } => true,
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => children.iter().any(tree_has_interactive_controls),
        WidgetNode::CardSection { child, .. } => tree_has_interactive_controls(child),
        _ => false,
    }
}
