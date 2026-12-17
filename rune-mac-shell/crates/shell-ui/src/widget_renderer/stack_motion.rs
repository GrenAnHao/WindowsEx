//! Smart Stack dual-layer vertical relay animation and external drag-out preview rendering.

use rune::{El, SurfaceFit, TextStyle, col, el, text};
use shell_widget_ir::{WidgetBackground, WidgetRenderMode};

use crate::colors::{
    widget_card_shadow_color, widget_drop_slot_colors, widget_photo_scrim_gradient,
    widget_semantic_color, widget_stack_relay_shell_colors,
};

use super::card::render_entry_or_fault;
use super::mode_color::{ResolvedWidgetPalette, resolve_widget_palette_with_luma};
use super::tokens::STACK_MERGE_DRAG_SCALE;
use super::{
    DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, ExternalWidgetDragPreview,
    StackRelayTransition,
};

/// Resolves palette for `entry` and renders one rounded card face (`w x h`).
#[allow(clippy::too_many_arguments)]
pub(super) fn render_card_face_for_entry(
    state: &DesktopWidgetsState,
    card: &DesktopWidgetCardView,
    entry: &DesktopWidgetItemView,
    mode: WidgetRenderMode,
    hovered: bool,
    w: f32,
    h: f32,
    outer_r: f32,
) -> (ResolvedWidgetPalette, El) {
    let bg = entry
        .tree
        .as_ref()
        .map(|t| &t.background)
        .unwrap_or(&WidgetBackground::SystemGlass);
    let luma_hint = match bg {
        WidgetBackground::LocalPhoto { path, .. } => state.photo_luma.get(path).copied(),
        _ => None,
    };
    let palette = resolve_widget_palette_with_luma(
        bg,
        mode,
        state.dark,
        state.reduce_transparency,
        hovered,
        state.aod_mode,
        luma_hint,
    );
    let body = render_entry_or_fault(state, card, entry, &palette);
    let rim_w = if mode == WidgetRenderMode::Clear || hovered { 1.2 } else { 1.0 };
    let face = if let WidgetBackground::LocalPhoto { path, scrim_alpha, .. } = bg
        && mode == WidgetRenderMode::FullColor
        && let Some(px) = state.photo_cache.get(path)
    {
        let (scrim_top, scrim_bot) = widget_photo_scrim_gradient(*scrim_alpha);
        el().w(w)
            .h(h)
            .radius(outer_r)
            .continuous_corners()
            .clip_rounded(outer_r)
            .border_gradient(rim_w, palette.rim_top, palette.rim_bottom)
            .child(el().absolute(0.0, 0.0).size(w, h).pixels_fit(px, SurfaceFit::Fill))
            .child(el().absolute(0.0, 0.0).size(w, h).gradient(scrim_top, scrim_bot))
            .child(el().absolute(0.0, 0.0).size(w, h).child(body))
    } else {
        col()
            .w(w)
            .h(h)
            .radius(outer_r)
            .continuous_corners()
            .clip_rounded(outer_r)
            .gradient(palette.bg_top, palette.bg_bottom)
            .border_gradient(rim_w, palette.rim_top, palette.rim_bottom)
            .child(body)
    };
    (palette, face)
}

/// Renders an Apple Smart Stack vertical relay transition with fixed face sizes bound to lock-free
/// `Live<T>` offset/scale/opacity handles for zero per-frame `El` rebuilds.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_stack_relay_body(
    state: &DesktopWidgetsState,
    card: &DesktopWidgetCardView,
    tr: &StackRelayTransition,
    active_entry: Option<&DesktopWidgetItemView>,
    mode: WidgetRenderMode,
    w: f32,
    h: f32,
    outer_r: f32,
) -> El {
    let inset = 3.0_f32;
    let face_w = (w - inset * 2.0).max(24.0);
    let face_h = (h - inset * 2.0).max(24.0);
    let inner_r = (outer_r - 1.5).max(8.0);
    let (shell_top, shell_bot, rim_top, rim_bot) =
        widget_stack_relay_shell_colors(state.dark, state.reduce_transparency);

    let out_face = rune::memo(
        format!("w{}-relay-out-memo-{}", card.card_id, tr.from_entry.instance_id),
        (tr.from_entry.instance_id, mode, state.dark, state.reduce_transparency, card.size),
        || render_card_face_for_entry(state, card, &tr.from_entry, mode, false, face_w, face_h, inner_r).1,
    );
    let in_face = if let Some(next_entry) = active_entry {
        rune::memo(
            format!("w{}-relay-in-memo-{}", card.card_id, next_entry.instance_id),
            (next_entry.instance_id, mode, state.dark, state.reduce_transparency, card.size),
            || render_card_face_for_entry(state, card, next_entry, mode, false, face_w, face_h, inner_r).1,
        )
    } else {
        el().size(face_w, face_h)
    };

    let mut out_layer = el()
        .key(format!("w{}-relay-out", card.card_id))
        .absolute(inset, inset)
        .size(face_w, face_h)
        .child(out_face);
    let mut in_layer = el()
        .key(format!("w{}-relay-in", card.card_id))
        .absolute(inset, inset)
        .size(face_w, face_h)
        .child(in_face);

    if let Some(live) = state.card_live.get(&card.card_id) {
        out_layer = out_layer
            .live_offset(&live.relay_out_offset)
            .live_scale(&live.relay_out_scale)
            .live_opacity(&live.relay_out_opacity);
        in_layer = in_layer
            .live_offset(&live.relay_in_offset)
            .live_scale(&live.relay_in_scale)
            .live_opacity(&live.relay_in_opacity);
    } else {
        let t = tr.spring.pos.clamp(0.0, 1.0);
        let dir = if tr.direction >= 0.0 { 1.0 } else { -1.0 };
        out_layer = out_layer
            .offset(0.0, -dir * t * (h * 0.94))
            .scale((1.0 - 0.08 * t).clamp(0.88, 1.0))
            .opacity((1.0 - t * 1.12).clamp(0.0, 1.0));
        in_layer = in_layer
            .offset(0.0, dir * (1.0 - t) * (h * 0.96))
            .scale((0.92 + 0.08 * t).clamp(0.88, 1.0))
            .opacity((0.28 + 0.72 * t).clamp(0.0, 1.0));
    }

    el().key(format!("w{}-relay-stage", card.card_id))
        .w_full()
        .h_full()
        .radius(outer_r)
        .continuous_corners()
        .clip_rounded(outer_r)
        .gradient(shell_top, shell_bot)
        .border_gradient(1.2, rim_top, rim_bot)
        .child(out_layer)
        .child(in_layer)
}

/// Renders the snapped desktop drop-slot ghost and floating live card preview for external drags.
pub(super) fn render_external_drag_preview(state: &DesktopWidgetsState, preview: &ExternalWidgetDragPreview) -> El {
    let (w, h) = preview.size.dimensions_dip();
    let outer_r = preview.size.outer_radius_dip();
    let mut layer = el().key("widget-external-drag-overlay").w_full().h_full().a11y_hidden();

    if preview.merge_target_card_id.is_none() {
        let (slot_fill, slot_border) = widget_drop_slot_colors(state.dark);
        layer = layer.child(
            el().key("widget-external-drop-slot")
                .absolute(preview.snapped_x, preview.snapped_y)
                .size(w, h)
                .radius(outer_r)
                .continuous_corners()
                .fill(slot_fill)
                .border(1.5, slot_border),
        );
    }

    let dummy_item = DesktopWidgetItemView {
        instance_id: 88_888,
        widget_id: preview.widget_id.clone(),
        display_name: preview.display_name.clone(),
        enabled: true,
        tree: preview.tree.clone(),
        health: shell_widget_ir::WidgetHealthState::Ok { render_us: 0 },
        ui_issues: Vec::new(),
    };
    let dummy_card = DesktopWidgetCardView {
        card_id: 88_888,
        x_dip: preview.live_x,
        y_dip: preview.live_y,
        size: preview.size,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![dummy_item.clone()],
    };
    let mode = state.appearance_policy.resolve(state.desktop_focused);
    let float_body = if preview.tree.is_some() {
        render_card_face_for_entry(state, &dummy_card, &dummy_item, mode, true, w, h, outer_r).1
    } else {
        col()
            .size(w, h)
            .radius(outer_r)
            .continuous_corners()
            .fill(widget_semantic_color(8, state.dark, false))
            .center()
            .child(
                text(preview.display_name.clone())
                    .font(TextStyle::new(13.0, 650.0))
                    .color(widget_semantic_color(0, state.dark, false)),
            )
    };
    let scale = if preview.merge_target_card_id.is_some() { STACK_MERGE_DRAG_SCALE } else { 1.02 };
    layer.child(
        float_body
            .key("widget-external-drag-ghost")
            .absolute(preview.live_x, preview.live_y)
            .scale(scale)
            .shadow(16.0, 36.0, widget_card_shadow_color(state.dark, true))
            .shadow_outside(),
    )
}
