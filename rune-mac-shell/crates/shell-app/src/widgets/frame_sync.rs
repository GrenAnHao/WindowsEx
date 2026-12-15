//! Frame-drawn layout signature caching and window-ecology visibility sync for `desktop_widgets`.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use shell_compositor::{
    BackdropStyle, DesktopWidgetsSurfaceController, DesktopWidgetsSurfaceWakeHandle,
};
use shell_ui::widget_renderer::DesktopWidgetsState;
use shell_widget_ir::{KeyedWidgetNode, WidgetBackground, WidgetNode};

use crate::state::ShellRuntime;

use super::controller::{DesktopWidgetsController, resolve_widgets_controller};

/// Per-window signature cache preventing redundant `rt.elements()` cloning and DComp updates on
/// clock-sweep and telemetry animation frames when card layout/backdrop/hit regions are unchanged.
#[derive(Default)]
pub struct DesktopWidgetsFrameDrawnCache {
    last_sig: Option<u64>,
    last_surface_visible: bool,
}

#[inline]
fn hash_f32_bits(h: &mut DefaultHasher, v: f32) {
    let bits = if v == 0.0 { 0.0f32.to_bits() } else { v.to_bits() };
    bits.hash(h);
}

fn tree_contains_notepad_sig(node: &KeyedWidgetNode, h: &mut DefaultHasher) -> bool {
    match &node.node {
        WidgetNode::NotePad {
            slot_id,
            min_height_dip,
            title,
            compact,
            ..
        } => {
            node.key.hash(h);
            slot_id.hash(h);
            hash_f32_bits(h, *min_height_dip);
            title.is_empty().hash(h);
            compact.hash(h);
            true
        }
        WidgetNode::Column { children, .. }
        | WidgetNode::Row { children, .. }
        | WidgetNode::ZStack { children } => {
            let mut found = false;
            for c in children {
                found |= tree_contains_notepad_sig(c, h);
            }
            found
        }
        WidgetNode::CardSection { child, .. } => tree_contains_notepad_sig(child, h),
        _ => false,
    }
}

/// Computes a heap-allocation-free signature covering every state field that can alter hit rects,
/// editable notepad rects, or DirectComposition `HostBackdrop` regions, plus whether any visible
/// card contains an active `NotePad` element.
pub fn compute_frame_drawn_signature(
    state: &DesktopWidgetsState,
    ctrl_bd_disabled: bool,
    ctrl_bd_style: Option<BackdropStyle>,
    dpi_scale: f32,
) -> (u64, bool) {
    let mut h = DefaultHasher::new();
    for v in state.work_area {
        hash_f32_bits(&mut h, v);
    }
    state.reduce_transparency.hash(&mut h);
    ctrl_bd_disabled.hash(&mut h);
    ctrl_bd_style
        .map(|s| {
            (
                s.blur_sigma.to_bits(),
                s.saturation.to_bits(),
                s.use_effect_brush,
                s.fast_blur,
            )
        })
        .hash(&mut h);
    hash_f32_bits(&mut h, dpi_scale);
    state.appearance_policy.hash(&mut h);
    state.desktop_focused.hash(&mut h);
    state.focused_notepad_instance.hash(&mut h);

    if let Some(d) = &state.drag_session {
        true.hash(&mut h);
        d.card_id.hash(&mut h);
        hash_f32_bits(&mut h, d.live_x);
        hash_f32_bits(&mut h, d.live_y);
        d.merge_target_card_id.hash(&mut h);
        d.cross_monitor_hidden.hash(&mut h);
    } else {
        false.hash(&mut h);
    }

    if let Some(p) = &state.external_drag_preview {
        true.hash(&mut h);
        p.size.hash(&mut h);
        hash_f32_bits(&mut h, p.live_x);
        hash_f32_bits(&mut h, p.live_y);
        hash_f32_bits(&mut h, p.snapped_x);
        hash_f32_bits(&mut h, p.snapped_y);
        p.merge_target_card_id.hash(&mut h);
        p.tree
            .as_ref()
            .is_some_and(|t| matches!(t.background, WidgetBackground::SystemGlass))
            .hash(&mut h);
    } else {
        false.hash(&mut h);
    }

    let mut any_notepad = false;
    state.cards.len().hash(&mut h);
    for card in &state.cards {
        card.card_id.hash(&mut h);
        let r = state.card_rect_dip(card);
        hash_f32_bits(&mut h, r.x);
        hash_f32_bits(&mut h, r.y);
        hash_f32_bits(&mut h, r.w);
        hash_f32_bits(&mut h, r.h);
        card.size.hash(&mut h);
        card.mode_override.hash(&mut h);
        card.active_index.hash(&mut h);

        let enabled_count = if card.entries.is_empty() {
            0
        } else {
            card.entries.iter().filter(|e| e.enabled).count().max(1)
        };
        enabled_count.hash(&mut h);
        let dots_vis = enabled_count > 1 && state.dots_visible_for(card);
        dots_vis.hash(&mut h);

        if let Some(entry) = card.active_entry() {
            true.hash(&mut h);
            entry.instance_id.hash(&mut h);
            if let Some(tree) = &entry.tree {
                true.hash(&mut h);
                tree.skeleton_loading.hash(&mut h);
                matches!(tree.background, WidgetBackground::SystemGlass).hash(&mut h);
                matches!(tree.background, WidgetBackground::LocalPhoto { .. }).hash(&mut h);
                let has_pad = !tree.skeleton_loading && tree_contains_notepad_sig(&tree.root, &mut h);
                has_pad.hash(&mut h);
                if has_pad {
                    any_notepad = true;
                    state
                        .note_edits
                        .get(&entry.instance_id)
                        .map(|ed| ed.text.len())
                        .hash(&mut h);
                }
            } else {
                false.hash(&mut h);
            }
        } else {
            false.hash(&mut h);
        }
    }

    (h.finish(), any_notepad)
}

/// UI-thread `on_frame_drawn` handler: bypasses `rt.elements()` cloning, region recomputation, and
/// `HostBackdrop` updates whenever layout/hit/backdrop signature matches the previously synced frame.
#[allow(clippy::too_many_arguments)]
pub fn handle_desktop_widgets_frame_drawn_cached(
    rt: &rune::Runtime<DesktopWidgetsState>,
    controller: &Arc<Mutex<DesktopWidgetsController>>,
    surface_slot: &Arc<Mutex<Option<DesktopWidgetsSurfaceController>>>,
    wake: &DesktopWidgetsSurfaceWakeHandle,
    cache: &Arc<Mutex<DesktopWidgetsFrameDrawnCache>>,
) {
    let _stage = crate::watchdog::enter_ui_stage(crate::watchdog::UiStage::BoundsSync);
    let (ctrl_bd_disabled, ctrl_bd_style) = controller
        .try_lock()
        .map(|mut ctrl| {
            if rt.state.dev_mode {
                ctrl.audit_dev_mode_frame(rt);
            }
            (ctrl.backdrop_disabled, ctrl.backdrop_style)
        })
        .unwrap_or((false, None));

    let dpi_scale = wake.cached_dpi_scale();
    let (sig, any_notepad) =
        compute_frame_drawn_signature(&rt.state, ctrl_bd_disabled, ctrl_bd_style, dpi_scale);

    let Ok(mut surf_guard) = surface_slot.try_lock() else {
        return;
    };
    let Some(surf) = surf_guard.as_mut() else {
        return;
    };
    let surf_visible = surf.is_visible();

    if !rt.state.dev_mode
        && let Ok(c) = cache.try_lock()
        && c.last_sig == Some(sig)
        && c.last_surface_visible == surf_visible
    {
        return;
    }

    let show_cards = !rt.state.cards.is_empty();
    let has_preview = rt.state.external_drag_preview.is_some();
    let hit_rects = if show_cards {
        rt.state.compute_hit_rects_dip()
    } else {
        Vec::new()
    };
    let editable_rects: Vec<[f32; 4]> = if show_cards && any_notepad {
        rt.elements()
            .iter()
            .filter_map(|el| {
                let is_pad = el.key.as_deref().is_some_and(|k| k.ends_with("-notepad-box"));
                (is_pad && el.rect[2] > 4.0 && el.rect[3] > 4.0).then_some(el.rect)
            })
            .collect()
    } else {
        Vec::new()
    };
    let backdrop_specs = if show_cards || has_preview {
        rt.state.compute_backdrop_regions()
    } else {
        Vec::new()
    };

    if let Some(style) = ctrl_bd_style {
        surf.set_backdrop_style(style);
    }
    if let Ok(needs_sync) = surf.sync_frame_drawn_ui(
        &hit_rects,
        &editable_rects,
        &backdrop_specs,
        dpi_scale,
        rt.state.reduce_transparency || ctrl_bd_disabled,
    ) {
        if let Ok(mut c) = cache.try_lock() {
            c.last_sig = Some(sig);
            c.last_surface_visible = surf_visible;
        }
        if needs_sync {
            let _ = wake.post_sync();
        }
    }
}

/// Non-blockingly pushes per-monitor occlusion, screenshot yield, and desktop focus state from
/// window ecology into [`DesktopWidgetsController`].
pub fn sync_widgets_visibility_from_ecology(runtime: &ShellRuntime) {
    let Some(ctrl_arc) = resolve_widgets_controller(runtime) else {
        return;
    };
    let Ok(mut ctrl) = ctrl_arc.try_lock() else {
        return;
    };
    let occluded = runtime.occluded_monitors_snapshot();
    let screenshot_yield = runtime.is_screenshot_yield_active();
    let desktop_focused = runtime.active_foreground_hwnd.load(Ordering::Acquire) == 0;
    ctrl.apply_ecology_visibility_state(occluded, screenshot_yield, desktop_focused);
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ui::motion::AnalyticSpring1D;
    use shell_ui::widget_renderer::{DesktopWidgetCardView, DesktopWidgetItemView};
    use shell_widget_ir::{
        SemanticRole, WidgetHealthState, WidgetSize, WidgetTree,
    };

    fn make_card(card_id: u64, x_dip: f32, active_index: usize) -> DesktopWidgetCardView {
        let clock_tree = WidgetTree {
            manifest_id: "clock_calendar".to_string(),
            size: WidgetSize::Small,
            background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60,
            smart_relevance_score: 0.85,
            skeleton_loading: false,
            root: KeyedWidgetNode::new(
                "clk",
                WidgetNode::AnalogClock {
                    hour: 10,
                    minute: 30,
                    second: 15,
                    diameter_dip: 120.0,
                    show_seconds: true,
                    dial_style: "auto".to_string(),
                    sweep_seconds: true,
                    live: true,
                },
            ),
        };
        let note_tree = WidgetTree {
            manifest_id: "notes_quick".to_string(),
            size: WidgetSize::Small,
            background: WidgetBackground::SystemGlass,
            next_refresh_secs: 60,
            smart_relevance_score: 0.7,
            skeleton_loading: false,
            root: KeyedWidgetNode::new(
                "pad",
                WidgetNode::NotePad {
                    text: String::new(),
                    placeholder: "note".to_string(),
                    slot_id: "note".to_string(),
                    font_size_dip: 12.0,
                    min_height_dip: 80.0,
                    role: SemanticRole::Primary,
                    title: "Notes".to_string(),
                    compact: false,
                    show_copy: false,
                    show_clear: false,
                    copied: false,
                    copy_token: None,
                    clear_token: None,
                },
            ),
        };
        DesktopWidgetCardView {
            card_id,
            x_dip,
            y_dip: 44.0,
            size: WidgetSize::Small,
            mode_override: None,
            smart_rotate_enabled: true,
            active_index,
            entries: vec![
                DesktopWidgetItemView {
                    instance_id: 1,
                    widget_id: "clock_calendar".to_string(),
                    display_name: "Clock".to_string(),
                    enabled: true,
                    tree: Some(clock_tree),
                    health: WidgetHealthState::Ok { render_us: 10 },
                    ui_issues: Vec::new(),
                },
                DesktopWidgetItemView {
                    instance_id: 2,
                    widget_id: "notes_quick".to_string(),
                    display_name: "Notes".to_string(),
                    enabled: true,
                    tree: Some(note_tree),
                    health: WidgetHealthState::Ok { render_us: 10 },
                    ui_issues: Vec::new(),
                },
            ],
        }
    }

    #[test]
    fn frame_drawn_signature_ignores_clock_and_value_ticks_but_tracks_layout_and_dots() {
        let mut st = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 800.0], true, false);
        st.sync_cards_preserving_motion(vec![make_card(1, 40.0, 0)]);
        st.value_springs
            .insert("w1-cpu".to_string(), AnalyticSpring1D::normalized(0.25));
        let style = Some(BackdropStyle::clear_glass());

        let (sig0, pad0) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert!(!pad0);

        // Clock ticks and telemetry value spring progress must keep the exact same signature.
        st.live_clock_secs_of_day = Some(12345.2);
        st.value_springs.get_mut("w1-cpu").unwrap().pos = 0.72;
        let (sig1, _) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert_eq!(sig0, sig1);

        // Showing dots, moving card, switching to notepad, or toggling reduce_transparency changes sig.
        st.stack_dots_opacity.get_mut(&1).unwrap().snap_to(1.0);
        let (sig_dots, _) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert_ne!(sig0, sig_dots);

        st.stack_dots_opacity.get_mut(&1).unwrap().snap_to(0.0);
        st.sync_cards_preserving_motion(vec![make_card(1, 220.0, 0)]);
        st.card_pos_springs.get_mut(&1).unwrap().0.snap_to(220.0);
        let (sig_move, _) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert_ne!(sig0, sig_move);

        st.sync_cards_preserving_motion(vec![make_card(1, 40.0, 1)]);
        st.card_pos_springs.get_mut(&1).unwrap().0.snap_to(40.0);
        let (sig_pad, pad1) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert!(pad1);
        assert_ne!(sig0, sig_pad);

        st.sync_cards_preserving_motion(vec![make_card(1, 40.0, 0)]);
        st.card_pos_springs.get_mut(&1).unwrap().0.snap_to(40.0);
        st.reduce_transparency = true;
        let (sig_rt, _) = compute_frame_drawn_signature(&st, false, style, 1.0);
        assert_ne!(sig0, sig_rt);
    }
}
