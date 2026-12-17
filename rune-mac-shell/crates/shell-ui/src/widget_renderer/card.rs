//! Single widget card & native Smart Stack container renderer:
//! floating gutter dots, drag-to-snap/merge, HIG fault fallback card, and Dev chrome.

use rune::{Cursor, El, Phase, Spring, TextStyle, TxHandler, col, el, icon, row, text};
use shell_widget_ir::{KeyedWidgetNode, SfSymbol, WidgetBackground, WidgetHealthState, WidgetNode};

use crate::colors::{widget_button_interaction_colors, widget_card_shadow_color, widget_merge_halo_colors, widget_semantic_color, widget_stack_dot_color};
use crate::i18n::UiLocale;
use crate::motion::{AnalyticSpring1D, SPRING_WIDGET_HOVER_SCALE, SPRING_WIDGET_MERGE_HALO};

use super::dev_overlay::{render_card_wireframe_and_caliper, render_dev_status_pill};
use super::grid::{CardRectDip, compute_stack_dot_center_x, find_merge_target_card, resolve_non_overlapping_position};
use super::mode_color::resolve_widget_palette;
use super::primitives::render_widget_tree_interactive;
use super::skeleton::render_widget_skeleton_card;
use super::stack_motion::{render_card_face_for_entry, render_stack_relay_body};
use super::state::card_memo_signature;
use super::symbols::icon_for_sf_symbol;
use super::tokens::{STACK_DOT_ACTIVE_DIP, STACK_DOT_HIDE_TIMEOUT_S, STACK_DOT_INACTIVE_DIP, STACK_MERGE_DRAG_SCALE, STACK_MERGE_TARGET_SCALE};
use super::{DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, StackRelayTransition, WidgetDragSession};

/// Renders one standalone card or Smart Stack on the desktop layer (plus optional floating dots).
pub fn render_desktop_widget_card(state: &DesktopWidgetsState, card: &DesktopWidgetCardView) -> El {
    let (rect, (cw, ch), outer_r) = (state.card_rect_dip(card), card.size.dimensions_dip(), card.size.outer_radius_dip());
    let mode = card.mode_override.unwrap_or_else(|| state.appearance_policy.resolve(state.desktop_focused));
    let active_entry = card.active_entry();
    let is_dragging = state.drag_session.as_ref().is_some_and(|d| d.card_id == card.card_id);
    if state.drag_session.as_ref().is_some_and(|d| d.card_id == card.card_id && d.cross_monitor_hidden) {
        return el().key(format!("widget-slot-{}", card.card_id)).absolute(card.x_dip, card.y_dip).size(cw, ch)
            .child(el().key(format!("widget-card-{}", card.card_id)).size(cw, ch).on_drag({ let cid = card.card_id; move |s: &mut DesktopWidgetsState, d, tx| handle_card_drag(s, cid, d, tx) }));
    }
    let is_merge_target = state.drag_session.as_ref().and_then(|d| d.merge_target_card_id) == Some(card.card_id)
        || state.external_drag_preview.as_ref().and_then(|p| p.merge_target_card_id) == Some(card.card_id);
    let drag_shrinking = is_dragging && state.drag_session.as_ref().and_then(|d| d.merge_target_card_id).is_some();
    let hovered = state.hovered_card_id == Some(card.card_id);
    let has_controls = active_entry.and_then(|e| e.tree.as_ref()).is_some_and(|t| tree_has_interactive_controls(&t.root));
    let card_scale = if state.reduce_motion { 1.0 }
        else if drag_shrinking { STACK_MERGE_DRAG_SCALE }
        else if is_merge_target { STACK_MERGE_TARGET_SCALE }
        else if is_dragging { 1.02 }
        else if hovered && !has_controls { 1.012 }
        else { 1.0 };
    let scale_spring = if state.reduce_motion { Spring::NONE }
        else if is_dragging || is_merge_target || drag_shrinking { SPRING_WIDGET_MERGE_HALO }
        else { SPRING_WIDGET_HOVER_SCALE };

    let card_id = card.card_id;
    let inner_surface = if let Some(tr) = state.stack_relay_transitions.get(&card_id) {
        render_stack_relay_body(state, card, tr, active_entry, mode, cw, ch, outer_r)
    } else {
        rune::memo(format!("w{card_id}-body-memo"), card_memo_signature(state, card, hovered), || {
            if let Some(entry) = active_entry { render_card_face_for_entry(state, card, entry, mode, hovered, cw, ch, outer_r).1 }
            else {
                let p = resolve_widget_palette(&WidgetBackground::SystemGlass, mode, state.dark, state.reduce_transparency, hovered, state.aod_mode);
                col().w_full().h_full().radius(outer_r).continuous_corners().gradient(p.bg_top, p.bg_bottom)
            }
        })
    }.key(format!("w{card_id}-chrome-body")).w_full().h_full();

    let has_multi_pages = card.has_multiple_enabled_pages();
    let contact_shadow = widget_card_shadow_color(state.dark, true);
    let mut surface = el().key(format!("widget-card-{card_id}")).size(cw, ch).radius(outer_r).continuous_corners()
        .scale(card_scale).scale_motion(scale_spring)
        .shadow(if is_dragging { 16.0 } else { 10.0 }, if is_dragging { 36.0 } else { 24.0 }, widget_card_shadow_color(state.dark, is_dragging))
        .shadow(2.0, 5.0, contact_shadow).shadow_outside()
        .on_hover_change(move |s: &mut DesktopWidgetsState, inside, tx| {
            let need_wake = inside && !s.desktop_focused;
            update_card_hover_state(s, card_id, has_multi_pages, inside);
            if has_multi_pages || need_wake { tx.wake_after(std::time::Duration::ZERO); }
        })
        .on_secondary_press(move |s: &mut DesktopWidgetsState, pt, _| {
            if let Some(cb) = &s.callbacks.on_open_context_menu { cb(card_id, pt.x, pt.y); }
        })
        .on_drag(move |s: &mut DesktopWidgetsState, d, tx| handle_card_drag(s, card_id, d, tx))
        .child(inner_surface);

    if has_multi_pages {
        surface = surface.on_wheel(move |s: &mut DesktopWidgetsState, ev, tx| {
            let consumed = handle_stack_wheel(s, card_id, ev.dy);
            if consumed { tx.wake_after(std::time::Duration::ZERO); }
            consumed
        });
    }
    if is_merge_target {
        let (hb, hf) = widget_merge_halo_colors();
        surface = surface.child(el().key(format!("w{card_id}-chrome-merge-halo")).absolute(0.0, 0.0).size(cw, ch).radius(outer_r).continuous_corners().fill(hf).border(2.0, hb).a11y_hidden());
    }
    if state.dev_mode && let Some(entry) = active_entry { surface = attach_dev_chrome(surface, state, rect, entry); }

    let mut wrapper = el().key(format!("widget-slot-{card_id}")).size(cw, ch).child(surface);
    let card_moving = is_dragging || state.card_pos_springs.get(&card_id).is_some_and(|(sx, sy)| !sx.settled || !sy.settled);
    wrapper = if card_moving && let Some(live) = state.card_live.get(&card_id) {
        wrapper.absolute(card.x_dip, card.y_dip).live_offset(&live.pos_offset)
    } else {
        wrapper.absolute(rect.x, rect.y)
    };
    if has_multi_pages && state.dots_visible_for(card) { wrapper = wrapper.child(render_floating_stack_dots(state, card, rect)); }
    wrapper
}

fn update_card_hover_state(s: &mut DesktopWidgetsState, card_id: u64, is_stack: bool, inside: bool) {
    if inside {
        s.hovered_card_id = Some(card_id);
        s.dots_visible_until.remove(&card_id);
        if is_stack { s.stack_dots_opacity.entry(card_id).or_insert_with(|| AnalyticSpring1D::normalized(0.0)).retarget_unit_progress(1.0); }
    } else {
        if s.hovered_card_id == Some(card_id) { s.hovered_card_id = None; }
        s.dots_visible_until.remove(&card_id);
        if is_stack && s.dots_hovered_card_id != Some(card_id) {
            s.stack_dots_opacity.entry(card_id).or_insert_with(|| AnalyticSpring1D::normalized(0.0)).retarget_unit_progress(0.0);
        }
    }
}

pub(super) fn render_entry_or_fault(state: &DesktopWidgetsState, card: &DesktopWidgetCardView, entry: &DesktopWidgetItemView, palette: &super::mode_color::ResolvedWidgetPalette) -> El {
    match &entry.health {
        WidgetHealthState::CompileError(_) | WidgetHealthState::RuntimeTrap(_) => render_fault_fallback_card(state, card.size.inner_padding_dip(), entry),
        WidgetHealthState::Ok { .. } | WidgetHealthState::UiWarn { .. } => match &entry.tree {
            Some(tree) if !tree.skeleton_loading && tree.size == card.size => render_widget_tree_interactive(
                entry.instance_id, tree, palette, state.dark, state.callbacks.on_node_action.clone(), state.live_clock_secs_of_day,
                Some(&state.value_springs), state.now_s, state.reduce_motion || state.aod_mode || state.surface_occluded, state.locale, Some(&state.photo_cache), Some(&state.note_edits),
                state.focused_notepad_instance, Some(&state.live_values), Some(&state.live_trims), Some(&state.live_clock_hands),
            ),
            _ => render_widget_skeleton_card(entry.instance_id, card.size, &entry.widget_id, state.dark, state.reduce_motion || state.aod_mode, state.now_s),
        },
    }
}

fn render_fault_fallback_card(state: &DesktopWidgetsState, pad: f32, entry: &DesktopWidgetItemView) -> El {
    let (crit, pri, sec, plat) = (widget_semantic_color(6, state.dark, false), widget_semantic_color(0, state.dark, false), widget_semantic_color(1, state.dark, false), widget_semantic_color(8, state.dark, false));
    let (comp_fb, unk_fb, retry_lbl, details_lbl) = match state.locale {
        UiLocale::ZhCn => ("编译失败", "未知故障", "重试", "详情"),
        UiLocale::ZhTw | UiLocale::ZhHk => ("編譯失敗", "未知故障", "重試", "詳情"),
        UiLocale::EnUs => ("Compilation failed", "Unknown fault", "Retry", "Details"),
    };
    let (badge_tag, summary) = match &entry.health {
        WidgetHealthState::CompileError(errs) => errs.first().map_or_else(|| ("ERR".into(), comp_fb.into()), |f| (format!("ERR L{}:{}", f.line, f.col), f.message.clone())),
        WidgetHealthState::RuntimeTrap(trap) => (trap.kind.badge_tag().into(), trap.message.clone()),
        _ => ("ERR".into(), unk_fb.into()),
    };
    let (inst_id, (_, bh, bp, bhb, _)) = (entry.instance_id, widget_button_interaction_colors(state.dark, state.dark, None));
    let fault_btn = |ks: &str, lbl: &str, cb: Option<std::sync::Arc<dyn Fn(u64) + Send + Sync>>| {
        row().key(format!("w{inst_id}-chrome-fault-{ks}")).role("button").label(lbl).min_h(24.0).px(8.0).center().radius(7.0).continuous_corners()
            .fill(plat).border(1.0, rune::Color::TRANSPARENT).hover_fill(bh).press_fill(bp).hover_border(bhb).cursor(Cursor::Pointer)
            .press_scale(if state.reduce_motion { 1.0 } else { 0.95 }).hit()
            .on_press(TxHandler::any(move |_| { if let Some(c) = &cb { c(inst_id); } })).motion(Spring::NONE)
            .child(text(lbl).font(TextStyle::new(11.5, 600.0)).color(pri))
    };
    col().key(format!("w{inst_id}-chrome-fault")).w_full().h_full().padding(pad).gap(6.0)
        .child(row().w_full().gap(6.0).items_center().child(icon(icon_for_sf_symbol(SfSymbol::ExclamationTriangle), 15.0).color(crit))
            .child(text(entry.display_name.clone()).font(TextStyle::new(13.0, 600.0)).color(pri).truncate().grow(1.0))
            .child(text(badge_tag).font(TextStyle::new(11.0, 700.0)).color(crit)))
        .child(text(summary).font(TextStyle::new(11.5, 400.0)).color(sec).max_lines(2).grow(1.0))
        .child(row().w_full().gap(6.0).child(fault_btn("retry", retry_lbl, state.callbacks.on_retry_instance.clone())).child(fault_btn("inspect", details_lbl, state.callbacks.on_open_inspector.clone())))
}

fn attach_dev_chrome(mut surface: El, state: &DesktopWidgetsState, rect: CardRectDip, entry: &DesktopWidgetItemView) -> El {
    let pill = render_dev_status_pill(entry.instance_id, &entry.health, &entry.ui_issues, state.callbacks.on_open_inspector.clone());
    surface = surface.child(row().key(format!("widget-{}-dev-pill-row", entry.instance_id)).absolute(6.0, 6.0).w((rect.w - 12.0).max(20.0)).justify_end().child(pill));
    let flash_match = state.flash_rect.and_then(|(id, fr, dl)| (id == entry.instance_id && state.now_s <= dl).then_some(fr));
    if state.wireframe_on || flash_match.is_some() {
        surface = surface.child(render_card_wireframe_and_caliper(entry.instance_id, [rect.x, rect.y, rect.w, rect.h], state.wireframe_on, flash_match, &state.last_elements, ((state.now_s * 2.0).floor() as i64) % 2 == 0));
    }
    surface
}

fn extend_dot_timeout(s: &mut DesktopWidgetsState, card_id: u64) {
    let dl = s.now_s + STACK_DOT_HIDE_TIMEOUT_S;
    s.dots_visible_until.entry(card_id).and_modify(|u| *u = (*u).max(dl)).or_insert(dl);
}

fn render_floating_stack_dots(state: &DesktopWidgetsState, card: &DesktopWidgetCardView, rect: CardRectDip) -> El {
    let others: Vec<CardRectDip> = state.cards.iter().filter(|c| c.card_id != card.card_id).map(|c| state.card_rect_dip(c)).collect();
    let dot_cx = compute_stack_dot_center_x(rect, &others, state.work_area[0] + state.work_area[2]);
    let (col_w, enabled, active_eff) = (14.0_f32, card.enabled_entry_indices(), card.effective_active_index());
    let total_h = (enabled.len() as f32) * 10.0;
    let (card_id, alpha) = (card.card_id, state.stack_dots_alpha(card));
    let mut dots = col().key(format!("w{card_id}-chrome-dots")).absolute(dot_cx - rect.x - col_w * 0.5, (rect.h - total_h) * 0.5).w(col_w).h(total_h).center().gap(4.0);
    dots = if let Some(live) = state.card_live.get(&card_id) { dots.live_opacity(&live.dots_alpha).live_offset(&live.dots_offset) } else { dots.opacity(alpha).offset((1.0 - alpha) * -3.0, 0.0) };
    dots = dots.on_hover_change(move |s: &mut DesktopWidgetsState, inside, tx| {
        if inside {
            s.dots_hovered_card_id = Some(card_id);
            s.stack_dots_opacity.entry(card_id).or_insert_with(|| AnalyticSpring1D::normalized(0.0)).retarget_unit_progress(1.0);
        } else if s.dots_hovered_card_id == Some(card_id) {
            s.dots_hovered_card_id = None;
            if s.hovered_card_id != Some(card_id) { s.stack_dots_opacity.entry(card_id).or_insert_with(|| AnalyticSpring1D::normalized(1.0)).retarget_unit_progress(0.0); }
        }
        tx.wake_after(std::time::Duration::ZERO);
    });
    for (pos, &entry_idx) in enabled.iter().enumerate() {
        let active = active_eff == Some(entry_idx);
        let dot_sz = if active { STACK_DOT_ACTIVE_DIP } else { STACK_DOT_INACTIVE_DIP };
        let lbl = match state.locale { UiLocale::ZhCn => format!("堆叠第 {} 页", pos + 1), UiLocale::ZhTw | UiLocale::ZhHk => format!("堆疊第 {} 頁", pos + 1), UiLocale::EnUs => format!("Stack page {}", pos + 1) };
        dots = dots.child(
            row().key(format!("w{card_id}-chrome-dot-{entry_idx}")).role("button").label(lbl).size(12.0, 10.0).radius(5.0).center()
                .cursor(Cursor::Pointer).hover_scale(if state.reduce_motion { 1.0 } else { 1.25 }).press_scale(if state.reduce_motion { 1.0 } else { 0.88 }).hit()
                .on_press(move |s: &mut DesktopWidgetsState| { extend_dot_timeout(s, card_id); if let Some(cb) = &s.callbacks.on_select_stack_page { cb(card_id, entry_idx); } })
                .motion(Spring::NONE)
                .child(el().key(format!("w{card_id}-chrome-dot-inner-{entry_idx}")).size(dot_sz, dot_sz).radius(dot_sz * 0.5).fill(widget_stack_dot_color(active, state.dark)).a11y_hidden()),
        );
    }
    dots
}

fn handle_stack_wheel(state: &mut DesktopWidgetsState, card_id: u64, dy: f32) -> bool {
    if state.drag_session.is_some() || dy.abs() < 0.01 || !state.cards.iter().find(|c| c.card_id == card_id).is_some_and(DesktopWidgetCardView::has_multiple_enabled_pages) { return false; }
    if state.wheel_cooldown_until.get(&card_id).is_some_and(|&u| state.now_s < u) { return true; }
    state.wheel_cooldown_until.insert(card_id, state.now_s + 0.18);
    extend_dot_timeout(state, card_id);
    let reduce = state.reduce_motion;
    if let Some(card) = state.cards.iter_mut().find(|c| c.card_id == card_id) {
        let enabled = card.enabled_entry_indices();
        if enabled.len() <= 1 { return false; }
        let (prev_entry, cur_idx) = (card.active_entry().cloned(), card.effective_active_index().unwrap_or(enabled[0]));
        let cur_pos = enabled.iter().position(|&i| i == cur_idx).unwrap_or(0);
        let next = enabled[if dy < 0.0 { (cur_pos + 1) % enabled.len() } else { (cur_pos + enabled.len() - 1) % enabled.len() }];
        card.active_index = next;
        let (next_id, card_h) = (card.active_entry().map_or(0, |e| e.instance_id), card.size.dimensions_dip().1);
        if !reduce && let Some(from_entry) = prev_entry && from_entry.instance_id != next_id {
            let mut sp = AnalyticSpring1D::normalized(0.0);
            if let Some(old_tr) = state.stack_relay_transitions.get(&card_id) { sp.vel = old_tr.spring.vel * 0.4; }
            sp.retarget_unit_progress(1.0);
            let tr = StackRelayTransition { from_entry, to_instance_id: next_id, spring: sp, direction: if dy < 0.0 { 1.0 } else { -1.0 } };
            if let Some(live) = state.card_live.get(&card_id) { live.sync_relay(&tr, card_h); }
            state.stack_relay_transitions.insert(card_id, tr);
        }
        if let Some(cb) = &state.callbacks.on_select_stack_page { cb(card_id, next); }
    }
    true
}

fn handle_card_drag(state: &mut DesktopWidgetsState, card_id: u64, d: &rune::Drag, tx: &mut rune::Tx) {
    match d.phase {
        Phase::Down => {
            state.prune_settled_live_values();
            state.drag_exceeded_deadzone = false;
            if let Some(c) = state.cards.iter().find(|c| c.card_id == card_id) {
                state.drag_session = Some(WidgetDragSession { card_id, start_card_x: c.x_dip, start_card_y: c.y_dip, live_x: c.x_dip, live_y: c.y_dip, merge_target_card_id: None, cross_monitor_hidden: false });
            }
        }
        Phase::Move => {
            state.drag_exceeded_deadzone |= d.dx.abs() > 4.0 || d.dy.abs() > 4.0;
            if state.callbacks.on_card_drag_move.as_ref().is_some_and(|cb| cb(card_id, d.screen_point())) {
                if let Some(sess) = &mut state.drag_session && sess.card_id == card_id { sess.cross_monitor_hidden = true; sess.merge_target_card_id = None; }
                return;
            }
            let Some(card) = state.cards.iter().find(|c| c.card_id == card_id).cloned() else { return; };
            let (cw, ch) = card.size.dimensions_dip();
            let (lx, ly) = state.drag_session.as_ref().filter(|s| s.card_id == card_id).map_or((card.x_dip + d.dx, card.y_dip + d.dy), |s| (s.start_card_x + d.dx, s.start_card_y + d.dy));
            let cands: Vec<_> = state.cards.iter().filter(|c| c.card_id != card_id).map(|c| { let (w, h) = c.size.dimensions_dip(); (c.card_id, c.size, CardRectDip { x: c.x_dip, y: c.y_dip, w, h }) }).collect();
            let merge_target = find_merge_target_card(card_id, CardRectDip { x: lx, y: ly, w: cw, h: ch }, card.size, &cands);
            let mut structural = false;
            if let Some(sess) = &mut state.drag_session {
                structural = sess.cross_monitor_hidden || sess.merge_target_card_id != merge_target;
                sess.cross_monitor_hidden = false; sess.live_x = lx; sess.live_y = ly; sess.merge_target_card_id = merge_target;
            }
            if let Some((sx, sy)) = state.card_pos_springs.get_mut(&card_id) { sx.snap_to(lx); sy.snap_to(ly); }
            if !structural && let Some(live) = state.card_live.get(&card_id) { live.pos_offset.set([lx - card.x_dip, ly - card.y_dip]); tx.live_only(); }
        }
        Phase::Up => {
            state.prune_settled_live_values();
            let exceeded = state.drag_exceeded_deadzone;
            state.drag_exceeded_deadzone = false;
            let Some(sess) = state.drag_session.take() else { return; };
            let cancelled = d.cancelled() || (!sess.cross_monitor_hidden && !exceeded);
            let handled_cross = state.callbacks.on_card_drag_end.as_ref().is_some_and(|cb| cb(card_id, d.screen_point(), cancelled));
            if cancelled || handled_cross {
                if let Some(live) = state.card_live.get(&card_id) { live.pos_offset.set([0.0, 0.0]); }
                tx.wake_after(std::time::Duration::ZERO);
                return;
            }
            if let Some(merge_id) = sess.merge_target_card_id {
                if let Some(cb) = &state.callbacks.on_commit_card_move { cb(card_id, sess.live_x, sess.live_y, Some(merge_id)); }
                tx.wake_after(std::time::Duration::ZERO);
                return;
            }
            let Some(sz) = state.cards.iter().find(|c| c.card_id == card_id).map(|c| c.size) else { return; };
            let occ: Vec<CardRectDip> = state.cards.iter().filter(|c| c.card_id != card_id).map(|c| { let (w, h) = c.size.dimensions_dip(); CardRectDip { x: c.x_dip, y: c.y_dip, w, h } }).collect();
            let (sx, sy) = resolve_non_overlapping_position(sess.live_x, sess.live_y, sz, &occ, state.work_area);
            let reduce = state.reduce_motion;
            if let Some((px, py)) = state.card_pos_springs.get_mut(&card_id) {
                px.snap_to(sess.live_x); py.snap_to(sess.live_y); px.set_target_with_motion(sx, reduce); py.set_target_with_motion(sy, reduce);
            } else {
                let (mut px, mut py) = (AnalyticSpring1D::new(sess.live_x), AnalyticSpring1D::new(sess.live_y));
                px.set_target_with_motion(sx, reduce); py.set_target_with_motion(sy, reduce);
                state.card_pos_springs.insert(card_id, (px, py));
            }
            if let Some(live) = state.card_live.get(&card_id) { live.pos_offset.set([sess.live_x - sx, sess.live_y - sy]); }
            if let Some(c) = state.cards.iter_mut().find(|c| c.card_id == card_id) { c.x_dip = sx; c.y_dip = sy; }
            if let Some(cb) = &state.callbacks.on_commit_card_move { cb(card_id, sx, sy, None); }
            tx.wake_after(std::time::Duration::ZERO);
        }
    }
}

fn tree_has_interactive_controls(node: &KeyedWidgetNode) -> bool {
    match &node.node {
        WidgetNode::Button { .. } | WidgetNode::Toggle { .. } | WidgetNode::NotePad { .. } => true,
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => children.iter().any(tree_has_interactive_controls),
        WidgetNode::CardSection { child, .. } => tree_has_interactive_controls(child),
        _ => false,
    }
}
