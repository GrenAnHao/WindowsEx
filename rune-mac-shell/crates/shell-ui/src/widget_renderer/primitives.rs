//! Declarative IR -> Rune GPU [`El`] translator with bottom-up O(N) flex classification and `Live<T>` binding.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use rune::{Align, Anim, Easing, El, Live, LoopSpec, Pixels, SurfaceFit, TextEdit, TextStyle, col, el, icon, row, text};
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, SfSymbol,
    TEXT_MAX_LINES_MARQUEE, WidgetNode, WidgetTree,
};

use crate::colors::{widget_inner_platter_rim, widget_skeleton_fill};
use crate::i18n::UiLocale;
use crate::motion::AnalyticSpring1D;

use super::calendar_chart::{CalendarGridSpec, render_calendar_grid, render_temp_range_bar};
use super::charts::{AnalogClockSpec, ProgressRingSpec, render_analog_clock, render_bar_chart, render_linear_gauge, render_progress_ring, render_sparkline};
use super::mode_color::{ResolvedWidgetPalette, resolve_role_color};
use super::notepad::{ButtonSpec, NotePadSpec, render_button, render_notepad_node, render_toggle};
use super::state::ClockLiveHandles;
use super::symbols::icon_for_sf_symbol;

pub type WidgetNodeActionCallback = Arc<dyn Fn(CallbackToken) + Send + Sync>;

pub fn render_widget_tree(instance_id: u64, tree: &WidgetTree, palette: &ResolvedWidgetPalette, dark: bool, on_action: Option<WidgetNodeActionCallback>) -> El {
    render_widget_tree_localized(instance_id, tree, palette, dark, UiLocale::ZhCn, on_action)
}

pub fn render_widget_tree_localized(instance_id: u64, tree: &WidgetTree, palette: &ResolvedWidgetPalette, dark: bool, locale: UiLocale, on_action: Option<WidgetNodeActionCallback>) -> El {
    render_widget_tree_localized_with_photos(instance_id, tree, palette, dark, locale, on_action, None)
}

pub fn render_widget_tree_localized_with_photos(instance_id: u64, tree: &WidgetTree, palette: &ResolvedWidgetPalette, dark: bool, locale: UiLocale, on_action: Option<WidgetNodeActionCallback>, photo_cache: Option<&HashMap<String, Pixels>>) -> El {
    render_widget_tree_animated_with_photos(instance_id, tree, palette, dark, on_action, None, None, 0.0, true, locale, photo_cache)
}

#[allow(clippy::too_many_arguments)]
pub fn render_widget_tree_animated(instance_id: u64, tree: &WidgetTree, palette: &ResolvedWidgetPalette, dark: bool, on_action: Option<WidgetNodeActionCallback>, live_clock_secs_of_day: Option<f64>, value_springs: Option<&BTreeMap<String, AnalyticSpring1D>>, now_s: f64, reduce_motion: bool, locale: UiLocale) -> El {
    render_widget_tree_animated_with_photos(instance_id, tree, palette, dark, on_action, live_clock_secs_of_day, value_springs, now_s, reduce_motion, locale, None)
}

#[allow(clippy::too_many_arguments)]
pub fn render_widget_tree_animated_with_photos(instance_id: u64, tree: &WidgetTree, palette: &ResolvedWidgetPalette, dark: bool, on_action: Option<WidgetNodeActionCallback>, live_clock_secs_of_day: Option<f64>, value_springs: Option<&BTreeMap<String, AnalyticSpring1D>>, now_s: f64, reduce_motion: bool, locale: UiLocale, photo_cache: Option<&HashMap<String, Pixels>>) -> El {
    render_widget_tree_interactive(instance_id, tree, palette, dark, on_action, live_clock_secs_of_day, value_springs, now_s, reduce_motion, locale, photo_cache, None, None, None, None, None)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_widget_tree_interactive(
    instance_id: u64, tree: &WidgetTree, palette: &ResolvedWidgetPalette, dark: bool, on_action: Option<WidgetNodeActionCallback>,
    live_clock_secs_of_day: Option<f64>, value_springs: Option<&BTreeMap<String, AnalyticSpring1D>>, _now_s: f64, reduce_motion: bool,
    locale: UiLocale, photo_cache: Option<&HashMap<String, Pixels>>, note_edits: Option<&HashMap<u64, TextEdit>>,
    focused_notepad_instance: Option<u64>, live_values: Option<&HashMap<String, Live<f32>>>,
    live_trims: Option<&HashMap<String, Live<[f32; 2]>>>, live_clock_hands: Option<&ClockLiveHandles>,
) -> El {
    let ctx = PrimitiveCtx {
        instance_id, palette, dark, locale, on_action: &on_action, live_clock_secs_of_day, value_springs,
        reduce_motion, photo_cache, note_edits, focused_notepad_instance, live_values, live_trims, live_clock_hands,
        avail_w_dip: tree.size.dimensions_dip().0,
    };
    render_keyed_node_in(&tree.root, &ctx, false).0.w_full().h_full()
}

pub(super) struct PrimitiveCtx<'a> {
    pub instance_id: u64, pub palette: &'a ResolvedWidgetPalette, pub dark: bool, pub locale: UiLocale,
    pub on_action: &'a Option<WidgetNodeActionCallback>, pub live_clock_secs_of_day: Option<f64>,
    pub value_springs: Option<&'a BTreeMap<String, AnalyticSpring1D>>, pub reduce_motion: bool,
    pub photo_cache: Option<&'a HashMap<String, Pixels>>, pub note_edits: Option<&'a HashMap<u64, TextEdit>>,
    pub focused_notepad_instance: Option<u64>, pub live_values: Option<&'a HashMap<String, Live<f32>>>,
    pub live_trims: Option<&'a HashMap<String, Live<[f32; 2]>>>, pub live_clock_hands: Option<&'a ClockLiveHandles>,
    pub avail_w_dip: f32,
}

const HINT_COL_FLEX: u8 = 1 << 0;
const HINT_DAILY_FORECAST: u8 = 1 << 1;

fn render_keyed_node_in(node: &KeyedWidgetNode, ctx: &PrimitiveCtx<'_>, in_row: bool) -> (El, u8) {
    let key = format!("w{}-{}", ctx.instance_id, node.key);
    match &node.node {
        WidgetNode::Column { .. } | WidgetNode::Row { .. } | WidgetNode::ZStack { .. } | WidgetNode::Spacer { .. } | WidgetNode::CardSection { .. } => {
            render_layout_node(&key, &node.node, ctx, in_row)
        }
        WidgetNode::ProgressRing { .. } | WidgetNode::LinearGauge { .. } | WidgetNode::Sparkline { .. }
        | WidgetNode::BarChart { .. } | WidgetNode::AnalogClock { .. } | WidgetNode::CalendarGrid { .. } | WidgetNode::TempRangeBar { .. } => {
            let hint = if matches!(node.node, WidgetNode::LinearGauge { .. } | WidgetNode::Sparkline { .. } | WidgetNode::BarChart { .. } | WidgetNode::CalendarGrid { .. } | WidgetNode::TempRangeBar { .. }) { HINT_COL_FLEX } else { 0 };
            (render_visual_node(&key, &node.node, ctx, in_row), hint)
        }
        WidgetNode::Divider | WidgetNode::Toggle { .. } | WidgetNode::NotePad { .. } | WidgetNode::Skeleton { .. } => {
            (render_leaf_node(&key, &node.node, ctx, in_row), HINT_COL_FLEX)
        }
        WidgetNode::Text { max_lines, .. } if *max_lines == TEXT_MAX_LINES_MARQUEE => {
            (render_leaf_node(&key, &node.node, ctx, in_row), HINT_COL_FLEX)
        }
        _ => (render_leaf_node(&key, &node.node, ctx, in_row), 0),
    }
}

fn render_visual_node(key: &str, node: &WidgetNode, ctx: &PrimitiveCtx<'_>, in_row: bool) -> El {
    match node {
        WidgetNode::ProgressRing { value_01, diameter_dip, stroke_dip, role, center_label, center_icon } => render_progress_ring(
            key,
            ProgressRingSpec {
                value_01: ctx.value_springs.and_then(|m| m.get(key)).map_or(*value_01, |s| s.pos),
                target_01: *value_01, diameter_dip: *diameter_dip, stroke_dip: *stroke_dip, role: *role,
                center_label: center_label.as_deref(), center_icon: *center_icon, live_trim: ctx.live_trims.and_then(|m| m.get(key)),
            },
            ctx.palette, ctx.dark,
        ),
        WidgetNode::LinearGauge { value_01, height_dip, role } => render_linear_gauge(
            key, ctx.value_springs.and_then(|m| m.get(key)).map_or(*value_01, |s| s.pos),
            *height_dip, *role, ctx.palette, ctx.dark, ctx.live_values.and_then(|m| m.get(key)),
        ),
        WidgetNode::Sparkline { points, height_dip, role, show_area } => render_sparkline(key, points, *height_dip, *role, *show_area, ctx.palette, ctx.dark, in_row),
        WidgetNode::BarChart { values, labels, height_dip, role } => render_bar_chart(key, values, labels, *height_dip, *role, ctx.palette, ctx.dark),
        WidgetNode::AnalogClock { hour, minute, second, diameter_dip, show_seconds, dial_style, sweep_seconds, live } => render_analog_clock(
            key,
            AnalogClockSpec {
                hour: *hour, minute: *minute, second: *second, diameter_dip: *diameter_dip, show_seconds: *show_seconds,
                dial_style, sweep_seconds: *sweep_seconds, live: *live, live_secs_of_day: ctx.live_clock_secs_of_day,
                locale: ctx.locale, clock_live: ctx.live_clock_hands,
            },
            ctx.palette, ctx.dark,
        ),
        WidgetNode::CalendarGrid { year, month, today, first_weekday_sun0, days_in_month, compact } => render_calendar_grid(
            key, CalendarGridSpec { year: *year, month: *month, today: *today, first_weekday_sun0: *first_weekday_sun0, days_in_month: *days_in_month, compact: *compact },
            ctx.palette, ctx.dark, in_row, ctx.locale,
        ),
        WidgetNode::TempRangeBar { low_01, high_01, current_01 } => render_temp_range_bar(key, *low_01, *high_01, *current_01, ctx.palette, ctx.dark),
        _ => el().key(key),
    }
}

fn render_leaf_node(key: &str, node: &WidgetNode, ctx: &PrimitiveCtx<'_>, in_row: bool) -> El {
    match node {
        WidgetNode::Text { value, font, size_dip, bold, tabular_nums, max_lines, role } => {
            render_text(key, value, *font, *size_dip, *bold, *tabular_nums, *max_lines, *role, ctx, in_row)
        }
        WidgetNode::Icon { symbol, size_dip, role } => {
            let sz = if size_dip.is_finite() && *size_dip > 0.0 { size_dip.clamp(6.0, 128.0) } else { 16.0 };
            icon(icon_for_sf_symbol(*symbol), sz).key(key).color(resolve_role_color(ctx.palette, *role, ctx.dark))
        }
        WidgetNode::Image { source, width_dip, height_dip, radius_dip, fallback_icon } => {
            render_image_leaf(key, source, *width_dip, *height_dip, *radius_dip, *fallback_icon, ctx)
        }
        WidgetNode::Button { label, icon: sym, token, min_width_dip, min_height_dip, role, pill } => render_button(
            key, ButtonSpec { label, sym: *sym, token: token.clone(), min_width_dip: *min_width_dip, min_height_dip: *min_height_dip, role: *role, pill: *pill }, ctx,
        ),
        WidgetNode::Toggle { label, checked, token } => render_toggle(key, label, *checked, token.clone(), ctx),
        WidgetNode::NotePad { text, placeholder, slot_id, font_size_dip, min_height_dip, role, title, compact, show_copy, show_clear, copied, copy_token, clear_token } => render_notepad_node(
            key,
            NotePadSpec {
                text_val: text, placeholder, slot_id, font_size_dip: *font_size_dip, min_height_dip: *min_height_dip,
                role: *role, title, compact: *compact, show_copy: *show_copy, show_clear: *show_clear, copied: *copied,
                copy_token: copy_token.clone(), clear_token: clear_token.clone(),
            },
            ctx,
        ),
        WidgetNode::Badge { text: txt, icon: sym, role } => render_badge(key, txt, *sym, *role, ctx),
        WidgetNode::Divider => el().key(key).w_full().h(1.0).fill(resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark)).a11y_hidden(),
        WidgetNode::Skeleton { width_dip, height_dip, radius_dip } => {
            let h = if height_dip.is_finite() { (*height_dip).clamp(4.0, 400.0) } else { 12.0 };
            let rad = if radius_dip.is_finite() { (*radius_dip).clamp(0.0, 200.0) } else { 4.0 };
            let s = el().key(key).h(h).radius(rad).continuous_corners().fill(widget_skeleton_fill(ctx.dark)).a11y_hidden();
            let s = if ctx.reduce_motion { s.opacity(0.78) } else { s.looping(LoopSpec::opacity(1.45, 0.0, 0.45, 1.0)) };
            if let Some(w) = width_dip.filter(|w| w.is_finite() && *w > 0.0) { s.w(w) } else { s.w_full() }
        }
        _ => el().key(key),
    }
}

fn render_image_leaf(key: &str, source: &str, width_dip: f32, height_dip: f32, radius_dip: f32, fallback_icon: Option<SfSymbol>, ctx: &PrimitiveCtx<'_>) -> El {
    let w = if width_dip.is_finite() { width_dip.clamp(16.0, 256.0) } else { 40.0 };
    let h = if height_dip.is_finite() { height_dip.clamp(16.0, 256.0) } else { 40.0 };
    let rad = if radius_dip.is_finite() { radius_dip.clamp(0.0, 48.0) } else { 8.0 };
    let (rim_top, rim_bot) = widget_inner_platter_rim(ctx.dark, ctx.palette.dark_text_polarity);
    if let Some(px) = (!source.is_empty()).then(|| ctx.photo_cache.and_then(|c| c.get(source))).flatten() {
        el().key(key).size(w, h).shrink_by(0.0).radius(rad).continuous_corners().clip_rounded(rad)
            .child(el().absolute(0.0, 0.0).size(w, h).pixels_fit(px, SurfaceFit::Fill).surface_anchor(Align::Center, Align::Center))
            .child(el().absolute(0.0, 0.0).size(w, h).radius(rad).continuous_corners().border_gradient(0.75, rim_top, rim_bot))
    } else {
        let (fill, fg) = (resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark), resolve_role_color(ctx.palette, SemanticRole::OnColor, ctx.dark));
        el().key(key).size(w, h).shrink_by(0.0).center().radius(rad).continuous_corners().fill(fill).border_gradient(0.75, rim_top, rim_bot)
            .child(icon(icon_for_sf_symbol(fallback_icon.unwrap_or(SfSymbol::MusicNote)), (w.min(h) * 0.45).clamp(14.0, 36.0)).color(fg))
    }
}

fn render_layout_node(key: &str, node: &WidgetNode, ctx: &PrimitiveCtx<'_>, in_row: bool) -> (El, u8) {
    match node {
        WidgetNode::Column { gap_dip, padding_dip, align, children } => {
            let inner_w = (ctx.avail_w_dip - padding_dip.max(0.0) * 2.0).max(0.0);
            let child_ctx = PrimitiveCtx { avail_w_dip: inner_w, ..*ctx };
            let (mut rendered, mut any_flex) = (Vec::with_capacity(children.len()), false);
            let is_forecast = children.len() >= 2 && children.iter().all(|c| matches!(&c.node, WidgetNode::Row { children: rc, .. } if rc.iter().any(|r| matches!(r.node, WidgetNode::TempRangeBar { .. }))));
            for ch in children {
                let (mut cel, ch_hint) = render_keyed_node_in(ch, &child_ctx, false);
                any_flex |= (ch_hint & HINT_COL_FLEX) != 0;
                if matches!(align, CrossAlign::Stretch) && matches!(&ch.node, WidgetNode::Button { label, .. } if !label.is_empty()) { cel = cel.w_full(); }
                else if matches!(&ch.node, WidgetNode::NotePad { .. }) || (ch_hint & HINT_DAILY_FORECAST) != 0 { cel = cel.w_full().grow(1.0); }
                else if matches!(align, CrossAlign::Start) && matches!(&ch.node, WidgetNode::Text { max_lines, .. } if *max_lines != TEXT_MAX_LINES_MARQUEE) { cel = cel.self_stretch(); }
                rendered.push(cel);
            }
            let mut c = apply_cross_align(col().key(key).gap(*gap_dip), *align);
            if !in_row && (matches!(align, CrossAlign::Stretch) || any_flex) { c = c.w_full(); }
            if is_forecast { c = c.justify_between(); }
            if *padding_dip > 0.0 { c = c.padding(*padding_dip); }
            for cel in rendered { c = c.child(cel); }
            (c, (if any_flex { HINT_COL_FLEX } else { 0 }) | (if is_forecast { HINT_DAILY_FORECAST } else { 0 }))
        }
        WidgetNode::Row { gap_dip, padding_dip, align, children } => {
            let col_count = children.iter().filter(|c| matches!(c.node, WidgetNode::Column { .. })).count();
            let has_spacer = children.iter().any(|c| matches!(c.node, WidgetNode::Spacer { .. }));
            let has_special = children.iter().any(|c| matches!(c.node, WidgetNode::CalendarGrid { .. } | WidgetNode::TempRangeBar { .. } | WidgetNode::Sparkline { .. }));
            let equal_btns = children.len() >= 2 && !has_spacer && children.iter().all(|c| matches!(&c.node, WidgetNode::Button { label, .. } if !label.is_empty()));
            let full_w_base = equal_btns || col_count >= 2 || (!has_spacer && col_count == 1 && children.len() >= 2) || children.iter().any(|c| matches!(
                c.node, WidgetNode::Spacer { .. } | WidgetNode::LinearGauge { .. } | WidgetNode::Sparkline { .. } | WidgetNode::BarChart { .. } | WidgetNode::CalendarGrid { .. } | WidgetNode::TempRangeBar { .. } | WidgetNode::Divider | WidgetNode::CardSection { .. }
            ));
            let row_inner_w = (ctx.avail_w_dip - padding_dip.max(0.0) * 2.0).max(0.0);
            let child_widths = row_child_avail_widths(row_inner_w, *gap_dip, equal_btns, children);
            let (mut built, mut any_flex_col) = (Vec::with_capacity(children.len()), false);
            for (idx, ch) in children.iter().enumerate() {
                let child_ctx = PrimitiveCtx { avail_w_dip: child_widths[idx], ..*ctx };
                let (cel, ch_hint) = render_keyed_node_in(ch, &child_ctx, true);
                let flex_col = matches!(ch.node, WidgetNode::Column { .. }) && (ch_hint & HINT_COL_FLEX) != 0;
                any_flex_col |= flex_col;
                built.push((cel, &ch.node, flex_col));
            }
            let full_w = full_w_base || any_flex_col;
            let mut r = apply_cross_align(row().key(key).gap(*gap_dip), *align);
            if full_w { r = r.w_full(); }
            if *padding_dip > 0.0 { r = r.padding(*padding_dip); }
            for (mut cel, raw, flex_col) in built {
                let is_fixed_ctrl = matches!(
                    raw,
                    WidgetNode::Button { .. } | WidgetNode::Icon { .. } | WidgetNode::Badge { .. }
                        | WidgetNode::Image { .. } | WidgetNode::ProgressRing { .. } | WidgetNode::AnalogClock { .. }
                );
                if equal_btns { cel = cel.grow(1.0).min_w(0.0); }
                else if is_fixed_ctrl || (has_special && !matches!(raw, WidgetNode::CalendarGrid { .. } | WidgetNode::TempRangeBar { .. } | WidgetNode::Sparkline { .. } | WidgetNode::Spacer { .. })) { cel = cel.shrink_by(0.0); }
                else if full_w && !has_spacer && matches!(raw, WidgetNode::Column { .. }) && ((col_count == 1 && children.len() >= 2) || col_count >= 3 || (any_flex_col && flex_col) || (!any_flex_col && col_count >= 2 && children.len() == col_count)) {
                    cel = cel.grow(1.0).min_w(0.0);
                } else if has_spacer && matches!(raw, WidgetNode::Column { .. }) {
                    cel = cel.shrink();
                }
                r = r.child(cel);
            }
            (r, if full_w { HINT_COL_FLEX } else { 0 })
        }
        WidgetNode::ZStack { children } => {
            let mut root = col().key(key);
            for (idx, child) in children.iter().enumerate() {
                let (mut c, _) = render_keyed_node_in(child, ctx, false);
                if idx > 0 { c = c.absolute(0.0, 0.0).w_full().h_full(); }
                root = root.child(c);
            }
            (root, 0)
        }
        WidgetNode::Spacer { min_dip } => {
            let s = el().key(key).grow(1.0);
            (if *min_dip > 0.0 { s.min_w(*min_dip).min_h(*min_dip) } else { s }, 0)
        }
        WidgetNode::CardSection { radius_dip, padding_dip, role, child } => {
            let (fill, (rim_top, rim_bot)) = (resolve_role_color(ctx.palette, *role, ctx.dark), widget_inner_platter_rim(ctx.dark, ctx.palette.dark_text_polarity));
            let wraps_icon = matches!(child.node, WidgetNode::Icon { .. });
            let inner_w = (ctx.avail_w_dip - padding_dip.max(0.0) * 2.0).max(0.0);
            let child_ctx = PrimitiveCtx { avail_w_dip: inner_w, ..*ctx };
            let (mut cel, _) = render_keyed_node_in(child, &child_ctx, false);
            let mut sec = col().key(key).padding(*padding_dip).radius(*radius_dip).continuous_corners().fill(fill).border_gradient(0.75, rim_top, rim_bot);
            if wraps_icon { sec = sec.center(); cel = cel.center(); }
            sec = sec.child(cel);
            (if in_row && !wraps_icon { sec.grow(1.0).min_w(0.0) } else if !in_row { sec.w_full() } else { sec.shrink_by(0.0) }, HINT_COL_FLEX)
        }
        _ => (el().key(key), 0),
    }
}

fn row_child_avail_widths(row_inner_w: f32, gap_dip: f32, equal_btns: bool, children: &[KeyedWidgetNode]) -> Vec<f32> {
    if children.is_empty() { return Vec::new(); }
    let net_w = (row_inner_w - gap_dip.max(0.0) * (children.len().saturating_sub(1) as f32)).max(0.0);
    if equal_btns { return vec![net_w / (children.len() as f32); children.len()]; }
    let mut slots = Vec::with_capacity(children.len());
    let (mut fixed_sum, mut flex_nat_sum, mut flex_count) = (0.0_f32, 0.0_f32, 0usize);
    for ch in children {
        let slot = match &ch.node {
            WidgetNode::Image { width_dip, .. } => Ok(if width_dip.is_finite() { width_dip.clamp(16.0, 256.0) } else { 40.0 }),
            WidgetNode::Icon { size_dip, .. } => Ok(if size_dip.is_finite() && *size_dip > 0.0 { size_dip.clamp(6.0, 128.0) } else { 16.0 }),
            WidgetNode::ProgressRing { diameter_dip, .. } => Ok(if diameter_dip.is_finite() { diameter_dip.clamp(20.0, 240.0) } else { 44.0 }),
            WidgetNode::AnalogClock { diameter_dip, .. } => Ok(if diameter_dip.is_finite() { diameter_dip.clamp(36.0, 260.0) } else { 96.0 }),
            WidgetNode::Button { label, icon, min_width_dip, min_height_dip, pill, .. } => Ok(if label.is_empty() && *pill {
                min_width_dip.max(*min_height_dip).max(28.0)
            } else {
                (estimate_text_width_dip(label, 11.5, true) + 18.0 + if icon.is_some() { 17.0 } else { 0.0 }).max(*min_width_dip)
            }),
            WidgetNode::Badge { text, icon, .. } => Ok(14.0 + estimate_text_width_dip(text, 11.0, true) + if icon.is_some() { 15.5 } else { 0.0 }),
            WidgetNode::Spacer { min_dip } => Ok(if min_dip.is_finite() { min_dip.max(0.0) } else { 0.0 }),
            other => Err(estimate_node_natural_width(other)),
        };
        match slot {
            Ok(fw) => { fixed_sum += fw; slots.push(Ok(fw)); }
            Err(nw) => { flex_nat_sum += nw; flex_count += 1; slots.push(Err(nw)); }
        }
    }
    let rem = (net_w - fixed_sum).max(0.0);
    let even = rem / (flex_count.max(1) as f32);
    slots.into_iter().map(|s| match s {
        Ok(fw) => fw,
        Err(nw) => (rem - (flex_nat_sum - nw)).max(even),
    }).collect()
}

fn estimate_node_natural_width(node: &WidgetNode) -> f32 {
    match node {
        WidgetNode::Text { value, font, size_dip, bold, .. } => {
            let sz = if size_dip.is_finite() && *size_dip > 0.0 { size_dip.clamp(6.0, 128.0) } else { font.default_size_dip() };
            estimate_text_width_dip(value, sz, *bold)
        }
        WidgetNode::Column { padding_dip, children, .. } => {
            padding_dip.max(0.0) * 2.0 + children.iter().map(|c| estimate_node_natural_width(&c.node)).fold(0.0_f32, f32::max)
        }
        _ => 48.0,
    }
}

fn estimate_text_width_dip(value: &str, size_dip: f32, bold: bool) -> f32 {
    let units: f32 = value.chars().map(|ch| match ch {
        '\n' | '\r' => 0.0,
        ' ' => 0.30,
        'i' | 'l' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | '`' | 'I' => 0.35,
        'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '{' | '}' | '-' | '/' | '\\' => 0.41,
        'm' | 'w' | '@' | '%' | '&' | 'M' | 'W' => 0.86,
        'A'..='Z' => 0.68,
        '0'..='9' => 0.58,
        '\u{0021}'..='\u{007E}' => 0.55,
        '—' | '…' | '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}' | '\u{FE10}'..='\u{FE6F}' | '\u{FF01}'..='\u{FF60}' | '\u{FFE0}'..='\u{FFE6}' => 1.03,
        _ => 0.65,
    }).sum();
    units * size_dip * if bold { 1.04 } else { 1.0 }
}

fn apply_cross_align(el_in: El, align: CrossAlign) -> El {
    match align { CrossAlign::Start => el_in.items_start(), CrossAlign::Center => el_in.items_center(), CrossAlign::End => el_in.items_end(), CrossAlign::Stretch => el_in.items_stretch() }
}

const MARQUEE_GAP_DIP: f32 = 36.0;
const MARQUEE_STOPS: &[[f32; 2]] = &[[0.0, 0.0], [0.22, 0.0], [1.0, 1.0]];

#[allow(clippy::too_many_arguments)]
fn render_text(key: &str, value: &str, font: FontRole, size_dip: f32, bold: bool, tabular_nums: bool, max_lines: u8, role: SemanticRole, ctx: &PrimitiveCtx<'_>, in_row: bool) -> El {
    let resolved_size = if size_dip.is_finite() && size_dip > 0.0 { size_dip.clamp(6.0, 128.0) } else { font.default_size_dip() };
    let weight = match font {
        FontRole::Display => if bold { 600.0 } else { 300.0 },
        FontRole::Title => if bold { 700.0 } else { 500.0 },
        FontRole::Headline => if bold { 600.0 } else { 500.0 },
        _ => if bold { 600.0 } else { 400.0 },
    };
    let mut style = TextStyle::new(resolved_size, weight);
    if tabular_nums || matches!(font, FontRole::MonoTabular | FontRole::Display) { style = style.features("'tnum' 1"); }
    let fg = resolve_role_color(ctx.palette, role, ctx.dark);

    if max_lines == TEXT_MAX_LINES_MARQUEE && !ctx.reduce_motion && ctx.avail_w_dip > 28.0 {
        let est_w = estimate_text_width_dip(value, resolved_size, bold);
        if est_w > (ctx.avail_w_dip - 6.0).max(20.0) {
            let clean = if value.contains(['\n', '\r']) { value.replace(['\n', '\r'], " ") } else { value.to_string() };
            let line_h = (resolved_size * 1.34).ceil();
            let period = ((f64::from(est_w + MARQUEE_GAP_DIP) / 28.0) / 0.78).clamp(6.5, 28.0);
            let spec = LoopSpec::slide(period, [0.0, 0.0], [-0.5, 0.0]).easing(Easing::Piecewise(MARQUEE_STOPS)).fps(60.0);
            let strip = row()
                .key(format!("{key}-chrome-strip")).gap(0.0).shrink_by(0.0).h(line_h).items_center().looping(spec)
                .child(text(clean.clone()).key(format!("{key}-chrome-m0")).font(style).color(fg).nowrap().shrink_by(0.0).a11y_hidden())
                .child(el().key(format!("{key}-chrome-g0")).w(MARQUEE_GAP_DIP).h(1.0).shrink_by(0.0).a11y_hidden())
                .child(text(clean.clone()).key(format!("{key}-chrome-m1")).font(style).color(fg).nowrap().shrink_by(0.0).a11y_hidden())
                .child(el().key(format!("{key}-chrome-g1")).w(MARQUEE_GAP_DIP).h(1.0).shrink_by(0.0).a11y_hidden());
            let vp = row().key(key).role("marquee").label(clean).h(line_h).items_center().clip_fade_x_edges(0.0, 14.0).child(strip);
            return if in_row { vp.grow(1.0).min_w(0.0) } else { vp.w_full().max_w(ctx.avail_w_dip).min_w(0.0) };
        }
    }

    let mut t = text(value.to_string()).key(key).font(style).color(fg);
    if max_lines == TEXT_MAX_LINES_MARQUEE { t = t.child_exit_motion(Anim::INSTANT); }
    if !in_row && ctx.avail_w_dip > 16.0 { t = t.max_w(ctx.avail_w_dip); }
    if max_lines <= 1 { t.truncate() } else { t.max_lines(usize::from(max_lines)) }
}

fn render_badge(key: &str, txt: &str, sym: Option<SfSymbol>, role: SemanticRole, ctx: &PrimitiveCtx<'_>) -> El {
    let (fg, bg) = (resolve_role_color(ctx.palette, role, ctx.dark), resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark));
    let mut r = row().key(key).h(20.0).px(7.0).gap(4.0).items_center().radius(10.0).continuous_corners().fill(bg);
    if let Some(s) = sym { r = r.child(icon(icon_for_sf_symbol(s), 11.5).color(fg)); }
    if !txt.is_empty() { r = r.child(text(txt.to_string()).key(format!("{key}-txt")).font(TextStyle::new(11.0, 600.0).features("'tnum' 1")).color(fg).truncate()); }
    r
}
