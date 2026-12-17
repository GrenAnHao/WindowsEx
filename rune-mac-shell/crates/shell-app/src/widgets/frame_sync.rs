//! Frame-drawn layout signature caching and window-ecology visibility sync for `desktop_widgets`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_compositor::{BackdropStyle, DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceWakeHandle};
use shell_ui::widget_renderer::DesktopWidgetsState;
use shell_widget_ir::{KeyedWidgetNode, WidgetBackground, WidgetNode};

use crate::state::ShellRuntime;

use super::controller::{DesktopWidgetsController, resolve_widgets_controller};

#[derive(Default)]
pub struct DesktopWidgetsFrameDrawnCache {
    last_sig: Option<u64>,
    last_surface_visible: bool,
}

fn hash_f32(h: &mut DefaultHasher, v: f32) { (if v == 0.0 { 0.0f32.to_bits() } else { v.to_bits() }).hash(h); }

fn tree_contains_notepad_sig(node: &KeyedWidgetNode, h: &mut DefaultHasher) -> bool {
    match &node.node {
        WidgetNode::NotePad { slot_id, min_height_dip, title, compact, .. } => {
            node.key.hash(h); slot_id.hash(h); hash_f32(h, *min_height_dip); title.is_empty().hash(h); compact.hash(h); true
        }
        WidgetNode::Column { children, .. } | WidgetNode::Row { children, .. } | WidgetNode::ZStack { children } => children.iter().fold(false, |acc, c| acc | tree_contains_notepad_sig(c, h)),
        WidgetNode::CardSection { child, .. } => tree_contains_notepad_sig(child, h),
        _ => false,
    }
}

/// Computes an allocation-free signature covering layout, hit rects, editable note rects, and `HostBackdrop`.
pub fn compute_frame_drawn_signature(
    state: &DesktopWidgetsState,
    ctrl_bd_disabled: bool,
    ctrl_bd_style: Option<BackdropStyle>,
    dpi_scale: f32,
) -> (u64, bool) {
    let mut h = DefaultHasher::new();
    for v in state.work_area { hash_f32(&mut h, v); }
    state.reduce_transparency.hash(&mut h);
    ctrl_bd_disabled.hash(&mut h);
    ctrl_bd_style.map(|s| (s.blur_sigma.to_bits(), s.saturation.to_bits(), s.use_effect_brush, s.fast_blur)).hash(&mut h);
    hash_f32(&mut h, dpi_scale);
    (state.appearance_policy, state.desktop_focused, state.focused_notepad_instance, state.wireframe_on).hash(&mut h);

    if let Some(d) = &state.drag_session {
        (true, d.card_id, d.merge_target_card_id, d.cross_monitor_hidden).hash(&mut h);
        hash_f32(&mut h, d.live_x); hash_f32(&mut h, d.live_y);
    } else { false.hash(&mut h); }

    if let Some(p) = &state.external_drag_preview {
        (true, p.size, p.merge_target_card_id, p.tree.as_ref().is_some_and(|t| matches!(t.background, WidgetBackground::SystemGlass))).hash(&mut h);
        hash_f32(&mut h, p.live_x); hash_f32(&mut h, p.live_y); hash_f32(&mut h, p.snapped_x); hash_f32(&mut h, p.snapped_y);
    } else { false.hash(&mut h); }

    let mut any_notepad = false;
    state.cards.len().hash(&mut h);
    for card in &state.cards {
        card.card_id.hash(&mut h);
        let r = state.card_rect_dip(card);
        for v in [r.x, r.y, r.w, r.h] { hash_f32(&mut h, v); }
        (card.size, card.mode_override, card.active_index).hash(&mut h);
        let enabled = if card.entries.is_empty() { 0 } else { card.entries.iter().filter(|e| e.enabled).count().max(1) };
        (enabled, enabled > 1 && state.dots_visible_for(card)).hash(&mut h);
        if let Some(entry) = card.active_entry() {
            (true, entry.instance_id).hash(&mut h);
            if let Some(tree) = &entry.tree {
                (true, tree.skeleton_loading, matches!(tree.background, WidgetBackground::SystemGlass), matches!(tree.background, WidgetBackground::LocalPhoto { .. })).hash(&mut h);
                let has_pad = !tree.skeleton_loading && tree_contains_notepad_sig(&tree.root, &mut h);
                has_pad.hash(&mut h);
                if has_pad {
                    any_notepad = true;
                    state.note_edits.get(&entry.instance_id).map(|ed| ed.text.len()).hash(&mut h);
                }
            } else { false.hash(&mut h); }
        } else { false.hash(&mut h); }
    }
    (h.finish(), any_notepad)
}

#[allow(clippy::too_many_arguments)]
pub fn handle_desktop_widgets_frame_drawn_cached(
    rt: &rune::Runtime<DesktopWidgetsState>,
    controller: &Arc<Mutex<DesktopWidgetsController>>,
    surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>,
    wake: &DesktopWidgetsSurfaceWakeHandle,
    cache: &Arc<Mutex<DesktopWidgetsFrameDrawnCache>>,
) {
    let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::BoundsSync);
    let (ctrl_bd_disabled, ctrl_bd_style) = controller.try_lock().map(|c| (c.backdrop_disabled, c.backdrop_style)).unwrap_or((false, None));

    let dpi_scale = wake.cached_dpi_scale();
    let (sig, any_notepad) = compute_frame_drawn_signature(&rt.state, ctrl_bd_disabled, ctrl_bd_style, dpi_scale);
    {
        let Ok(surf_guard) = surface_slot.try_lock() else { return; };
        let Some(surf) = surf_guard.as_ref() else { return; };
        let surf_visible = surf.is_visible();
        if let Ok(c) = cache.try_lock()
            && c.last_sig == Some(sig)
            && c.last_surface_visible == surf_visible
            && !(rt.state.dev_mode && rt.state.wireframe_on && rt.state.last_elements.is_empty())
        {
            return;
        }
    }
    if rt.state.dev_mode && let Ok(mut c) = controller.try_lock() {
        c.audit_dev_mode_frame(rt);
    }
    let Ok(mut surf_guard) = surface_slot.try_lock() else { return; };
    let Some(surf) = surf_guard.as_mut() else { return; };
    let surf_visible = surf.is_visible();

    let (show_cards, has_preview) = (!rt.state.cards.is_empty(), rt.state.external_drag_preview.is_some());
    let hit_rects = if show_cards { rt.state.compute_hit_rects_dip() } else { Vec::new() };
    let editable_rects: Vec<[f32; 4]> = if show_cards && any_notepad {
        rt.elements().into_iter()
            .filter(|el| el.key.as_deref().is_some_and(|k| k.ends_with("-notepad-box")) && el.rect[2] > 4.0 && el.rect[3] > 4.0)
            .map(|el| el.rect)
            .collect()
    } else { Vec::new() };
    let backdrop_specs = if show_cards || has_preview { rt.state.compute_backdrop_regions() } else { Vec::new() };

    if let Some(style) = ctrl_bd_style { surf.set_backdrop_style(style); }
    if let Ok(needs_sync) = surf.sync_frame_drawn_ui(&hit_rects, &editable_rects, &backdrop_specs, dpi_scale, rt.state.reduce_transparency || ctrl_bd_disabled) {
        if let Ok(mut c) = cache.try_lock() { c.last_sig = Some(sig); c.last_surface_visible = surf_visible; }
        if needs_sync { let _ = wake.post_sync(); }
    }
}

pub fn sync_widgets_visibility_from_ecology(runtime: &ShellRuntime) {
    let Some(ctrl_arc) = resolve_widgets_controller(runtime) else { return; };
    let Ok(mut ctrl) = ctrl_arc.try_lock() else { return; };
    let desktop_focused = runtime.active_foreground_hwnd.load(Ordering::Acquire) == 0;
    ctrl.apply_ecology_visibility_state(runtime.occluded_monitors_snapshot(), runtime.is_screenshot_yield_active(), desktop_focused);
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ui::motion::AnalyticSpring1D;
    use shell_ui::widget_renderer::{DesktopWidgetCardView, DesktopWidgetItemView};
    use shell_widget_ir::{SemanticRole, WidgetHealthState, WidgetSize, WidgetTree};

    fn make_card(card_id: u64, x_dip: f32, active_index: usize) -> DesktopWidgetCardView {
        let clock_tree = Arc::new(WidgetTree {
            manifest_id: "clock_calendar".into(), size: WidgetSize::Small, background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60, smart_relevance_score: 0.85, skeleton_loading: false,
            root: KeyedWidgetNode::new("clk", WidgetNode::AnalogClock {
                hour: 10, minute: 30, second: 15, diameter_dip: 120.0, show_seconds: true,
                dial_style: "auto".into(), sweep_seconds: true, live: true,
            }),
        });
        let note_tree = Arc::new(WidgetTree {
            manifest_id: "notes_quick".into(), size: WidgetSize::Small, background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60, smart_relevance_score: 0.7, skeleton_loading: false,
            root: KeyedWidgetNode::new("pad", WidgetNode::NotePad {
                text: String::new(), placeholder: "note".into(), slot_id: "note".into(), font_size_dip: 12.0,
                min_height_dip: 80.0, role: SemanticRole::Primary, title: "Notes".into(), compact: false,
                show_copy: false, show_clear: false, copied: false, copy_token: None, clear_token: None,
            }),
        });
        DesktopWidgetCardView {
            card_id, x_dip, y_dip: 44.0, size: WidgetSize::Small, mode_override: None,
            smart_rotate_enabled: true, active_index,
            entries: vec![
                DesktopWidgetItemView { instance_id: 1, widget_id: "clock_calendar".into(), display_name: "Clock".into(), enabled: true, tree: Some(clock_tree), health: WidgetHealthState::Ok { render_us: 10 }, ui_issues: Vec::new() },
                DesktopWidgetItemView { instance_id: 2, widget_id: "notes_quick".into(), display_name: "Notes".into(), enabled: true, tree: Some(note_tree), health: WidgetHealthState::Ok { render_us: 10 }, ui_issues: Vec::new() },
            ],
        }
    }

    #[test]
    fn frame_drawn_signature_ignores_clock_and_value_ticks_but_tracks_layout_and_dots() {
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.sync_cards_preserving_motion(vec![make_card(1, 40.0, 0)]);
        st.value_springs.insert("w1-cpu".into(), AnalyticSpring1D::normalized(0.25));
        let style = Some(BackdropStyle::clear_glass());
        let (sig0, pad0) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert!(!pad0);
        st.live_clock_secs_of_day = Some(12345.2);
        st.value_springs.get_mut("w1-cpu").unwrap().pos = 0.72;
        assert_eq!(sig0, compute_frame_drawn_signature(&st, false, style, 1.0).0);
        st.stack_dots_opacity.get_mut(&1).unwrap().snap_to(1.0);
        assert_ne!(sig0, compute_frame_drawn_signature(&st, false, style, 1.0).0);
        st.stack_dots_opacity.get_mut(&1).unwrap().snap_to(0.0);
        st.sync_cards_preserving_motion(vec![make_card(1, 220.0, 0)]);
        st.card_pos_springs.get_mut(&1).unwrap().0.snap_to(220.0);
        assert_ne!(sig0, compute_frame_drawn_signature(&st, false, style, 1.0).0);
        st.sync_cards_preserving_motion(vec![make_card(1, 40.0, 1)]);
        st.card_pos_springs.get_mut(&1).unwrap().0.snap_to(40.0);
        let (sig_pad, pad1) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert!(pad1 && sig0 != sig_pad);
        st.sync_cards_preserving_motion(vec![make_card(1, 40.0, 0)]);
        st.card_pos_springs.get_mut(&1).unwrap().0.snap_to(40.0);
        st.reduce_transparency = true;
        assert_ne!(sig0, compute_frame_drawn_signature(&st, false, style, 1.0).0);
    }
}
