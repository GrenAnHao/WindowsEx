//! Declarative IR -> Rune GPU [`El`] translator for all 17 sandboxed [`WidgetNode`]
//! primitives, enforcing tabular numbers, WCAG-checked mode ink, and concentric Liquid Glass platters.

use std::collections::BTreeMap;
use std::sync::Arc;

use rune::{Color, El, Spring, TextStyle, TxHandler, col, el, icon, row, text};
use shell_widget_ir::{
    CallbackToken, CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, SfSymbol, WidgetNode,
    WidgetRenderMode, WidgetTree,
};

use crate::colors::{
    widget_calendar_colors, widget_inner_platter_rim, widget_skeleton_fill,
};
use crate::i18n::UiLocale;
use crate::motion::AnalyticSpring1D;

use super::calendar_chart::{CalendarGridSpec, render_calendar_grid, render_temp_range_bar};
use super::charts::{
    AnalogClockSpec, ProgressRingSpec, render_analog_clock, render_bar_chart,
    render_linear_gauge, render_progress_ring, render_sparkline,
};
use super::mode_color::{ResolvedWidgetPalette, resolve_role_color};
use super::skeleton::skeleton_shimmer_alpha;
use super::symbols::icon_for_sf_symbol;

/// Host-dispatched interactive control trigger from a rendered widget primitive.
pub type WidgetNodeActionCallback = Arc<dyn Fn(CallbackToken) + Send + Sync>;

/// Renders a complete [`WidgetTree`] using `palette`, optional interactive action dispatch,
/// defaulting calendar headers to Simplified Chinese (`zh-CN`).
pub fn render_widget_tree(
    instance_id: u64,
    tree: &WidgetTree,
    palette: &ResolvedWidgetPalette,
    dark: bool,
    on_action: Option<WidgetNodeActionCallback>,
) -> El {
    render_widget_tree_localized(instance_id, tree, palette, dark, UiLocale::ZhCn, on_action)
}

/// Renders a complete [`WidgetTree`] with explicit UI `locale` (e.g. calendar weekday headers).
pub fn render_widget_tree_localized(
    instance_id: u64,
    tree: &WidgetTree,
    palette: &ResolvedWidgetPalette,
    dark: bool,
    locale: UiLocale,
    on_action: Option<WidgetNodeActionCallback>,
) -> El {
    render_widget_tree_animated(
        instance_id,
        tree,
        palette,
        dark,
        on_action,
        None,
        None,
        0.0,
        true,
        locale,
    )
}

/// Renders a [`WidgetTree`] with optional live wall-clock drive (`live_clock_secs_of_day`),
/// spring-interpolated gauge/ring values (`value_springs`), shimmer phase (`now_s`), and `locale`.
#[allow(clippy::too_many_arguments)]
pub fn render_widget_tree_animated(
    instance_id: u64,
    tree: &WidgetTree,
    palette: &ResolvedWidgetPalette,
    dark: bool,
    on_action: Option<WidgetNodeActionCallback>,
    live_clock_secs_of_day: Option<f64>,
    value_springs: Option<&BTreeMap<String, AnalyticSpring1D>>,
    now_s: f64,
    reduce_motion: bool,
    locale: UiLocale,
) -> El {
    let ctx = PrimitiveCtx {
        instance_id,
        palette,
        dark,
        locale,
        on_action: &on_action,
        live_clock_secs_of_day,
        value_springs,
        now_s,
        reduce_motion,
    };
    render_keyed_node_in(&tree.root, &ctx, false).w_full().h_full()
}

struct PrimitiveCtx<'a> {
    instance_id: u64,
    palette: &'a ResolvedWidgetPalette,
    dark: bool,
    locale: UiLocale,
    on_action: &'a Option<WidgetNodeActionCallback>,
    live_clock_secs_of_day: Option<f64>,
    value_springs: Option<&'a BTreeMap<String, AnalyticSpring1D>>,
    now_s: f64,
    reduce_motion: bool,
}

fn render_keyed_node_in(node: &KeyedWidgetNode, ctx: &PrimitiveCtx<'_>, in_row: bool) -> El {
    let key = format!("w{}-{}", ctx.instance_id, node.key);
    match &node.node {
        WidgetNode::Column { .. }
        | WidgetNode::Row { .. }
        | WidgetNode::ZStack { .. }
        | WidgetNode::Spacer { .. }
        | WidgetNode::CardSection { .. } => render_layout_node(&key, &node.node, ctx, in_row),
        WidgetNode::ProgressRing { .. }
        | WidgetNode::LinearGauge { .. }
        | WidgetNode::Sparkline { .. }
        | WidgetNode::BarChart { .. }
        | WidgetNode::AnalogClock { .. }
        | WidgetNode::CalendarGrid { .. }
        | WidgetNode::TempRangeBar { .. } => render_visual_node(&key, &node.node, ctx, in_row),
        _ => render_leaf_node(&key, &node.node, ctx),
    }
}

fn render_visual_node(key: &str, node: &WidgetNode, ctx: &PrimitiveCtx<'_>, in_row: bool) -> El {
    match node {
        WidgetNode::ProgressRing {
            value_01,
            diameter_dip,
            stroke_dip,
            role,
            center_label,
            center_icon,
        } => {
            let eff_val = ctx
                .value_springs
                .and_then(|m| m.get(key))
                .map_or(*value_01, |s| s.pos);
            render_progress_ring(
                key,
                ProgressRingSpec {
                    value_01: eff_val,
                    diameter_dip: *diameter_dip,
                    stroke_dip: *stroke_dip,
                    role: *role,
                    center_label: center_label.as_deref(),
                    center_icon: *center_icon,
                },
                ctx.palette,
                ctx.dark,
            )
        }
        WidgetNode::LinearGauge {
            value_01,
            height_dip,
            role,
        } => {
            let eff_val = ctx
                .value_springs
                .and_then(|m| m.get(key))
                .map_or(*value_01, |s| s.pos);
            render_linear_gauge(key, eff_val, *height_dip, *role, ctx.palette, ctx.dark)
        }
        WidgetNode::Sparkline {
            points,
            height_dip,
            role,
            show_area,
        } => render_sparkline(
            key,
            points,
            *height_dip,
            *role,
            *show_area,
            ctx.palette,
            ctx.dark,
        ),
        WidgetNode::BarChart {
            values,
            labels,
            height_dip,
            role,
        } => render_bar_chart(
            key,
            values,
            labels,
            *height_dip,
            *role,
            ctx.palette,
            ctx.dark,
        ),
        WidgetNode::AnalogClock {
            hour,
            minute,
            second,
            diameter_dip,
            show_seconds,
            dial_style,
            sweep_seconds,
            live,
        } => render_analog_clock(
            key,
            AnalogClockSpec {
                hour: *hour,
                minute: *minute,
                second: *second,
                diameter_dip: *diameter_dip,
                show_seconds: *show_seconds,
                dial_style,
                sweep_seconds: *sweep_seconds,
                live: *live,
                live_secs_of_day: ctx.live_clock_secs_of_day,
            },
            ctx.palette,
            ctx.dark,
        ),
        WidgetNode::CalendarGrid {
            year,
            month,
            today,
            first_weekday_sun0,
            days_in_month,
            compact,
        } => render_calendar_grid(
            key,
            CalendarGridSpec {
                year: *year,
                month: *month,
                today: *today,
                first_weekday_sun0: *first_weekday_sun0,
                days_in_month: *days_in_month,
                compact: *compact,
            },
            ctx.palette,
            ctx.dark,
            in_row,
            ctx.locale,
        ),
        WidgetNode::TempRangeBar {
            low_01,
            high_01,
            current_01,
        } => render_temp_range_bar(
            key,
            *low_01,
            *high_01,
            *current_01,
            ctx.palette,
            ctx.dark,
        ),
        _ => el().key(key),
    }
}

fn render_leaf_node(key: &str, node: &WidgetNode, ctx: &PrimitiveCtx<'_>) -> El {
    match node {
        WidgetNode::Text {
            value,
            font,
            size_dip,
            bold,
            tabular_nums,
            max_lines,
            role,
        } => render_text(
            key,
            TextSpec {
                value,
                font: *font,
                size_dip: *size_dip,
                bold: *bold,
                tabular_nums: *tabular_nums,
                max_lines: *max_lines,
                role: *role,
            },
            ctx,
        ),
        WidgetNode::Icon {
            symbol,
            size_dip,
            role,
        } => {
            let fg = resolve_role_color(ctx.palette, *role, ctx.dark);
            let sz = if size_dip.is_finite() && *size_dip > 0.0 {
                size_dip.clamp(6.0, 128.0)
            } else {
                16.0
            };
            icon(icon_for_sf_symbol(*symbol), sz).key(key).color(fg)
        }
        WidgetNode::Button {
            label,
            icon: sym,
            token,
            min_width_dip,
            min_height_dip,
            role,
            pill,
        } => render_button(
            key,
            ButtonSpec {
                label,
                sym: *sym,
                token: token.clone(),
                min_width_dip: *min_width_dip,
                min_height_dip: *min_height_dip,
                role: *role,
                pill: *pill,
            },
            ctx,
        ),
        WidgetNode::Toggle {
            label,
            checked,
            token,
        } => render_toggle(key, label, *checked, token.clone(), ctx),
        WidgetNode::Badge {
            text: txt,
            icon: sym,
            role,
        } => render_badge(key, txt, *sym, *role, ctx),
        WidgetNode::Divider => {
            let col_line = resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark);
            el().key(key).w_full().h(1.0).fill(col_line).a11y_hidden()
        }
        WidgetNode::Skeleton {
            width_dip,
            height_dip,
            radius_dip,
        } => {
            let fill = widget_skeleton_fill(ctx.dark);
            let alpha = skeleton_shimmer_alpha(ctx.now_s, 0.0, ctx.reduce_motion);
            let h = if height_dip.is_finite() {
                (*height_dip).clamp(4.0, 400.0)
            } else {
                12.0
            };
            let rad = if radius_dip.is_finite() {
                (*radius_dip).clamp(0.0, 200.0)
            } else {
                4.0
            };
            let mut s = el()
                .key(key)
                .h(h)
                .radius(rad)
                .continuous_corners()
                .fill(fill)
                .opacity(alpha)
                .a11y_hidden();
            if let Some(w) = width_dip.filter(|w| w.is_finite() && *w > 0.0) {
                s = s.w(w);
            } else {
                s = s.w_full();
            }
            s
        }
        _ => el().key(key),
    }
}

fn is_equal_button_grid_row(children: &[KeyedWidgetNode]) -> bool {
    children.len() >= 2
        && !children
            .iter()
            .any(|c| matches!(c.node, WidgetNode::Spacer { .. }))
        && children
            .iter()
            .all(|c| matches!(&c.node, WidgetNode::Button { label, .. } if !label.is_empty()))
}

fn node_wants_flex_in_column(node: &WidgetNode) -> bool {
    match node {
        WidgetNode::CardSection { .. }
        | WidgetNode::LinearGauge { .. }
        | WidgetNode::Sparkline { .. }
        | WidgetNode::BarChart { .. }
        | WidgetNode::CalendarGrid { .. }
        | WidgetNode::TempRangeBar { .. }
        | WidgetNode::Divider
        | WidgetNode::Toggle { .. }
        | WidgetNode::Skeleton { .. } => true,
        WidgetNode::Column { children, .. } => {
            children.iter().any(|c| node_wants_flex_in_column(&c.node))
        }
        WidgetNode::Row { children, .. } => row_wants_full_width(children),
        _ => false,
    }
}

fn row_wants_full_width(children: &[KeyedWidgetNode]) -> bool {
    let col_count = children
        .iter()
        .filter(|c| matches!(c.node, WidgetNode::Column { .. }))
        .count();
    children.iter().any(|c| {
        matches!(
            c.node,
            WidgetNode::Spacer { .. }
                | WidgetNode::LinearGauge { .. }
                | WidgetNode::Sparkline { .. }
                | WidgetNode::BarChart { .. }
                | WidgetNode::CalendarGrid { .. }
                | WidgetNode::TempRangeBar { .. }
                | WidgetNode::Divider
                | WidgetNode::CardSection { .. }
        )
    }) || col_count >= 2
        || is_equal_button_grid_row(children)
}

fn render_layout_node(
    key: &str,
    node: &WidgetNode,
    ctx: &PrimitiveCtx<'_>,
    in_row: bool,
) -> El {
    match node {
        WidgetNode::Column {
            gap_dip,
            padding_dip,
            align,
            children,
        } => {
            let mut c = apply_cross_align(col().key(key).gap(*gap_dip), *align);
            if !in_row && (matches!(align, CrossAlign::Stretch) || node_wants_flex_in_column(node)) {
                c = c.w_full();
            }
            if *padding_dip > 0.0 {
                c = c.padding(*padding_dip);
            }
            for child in children {
                let mut child_el = render_keyed_node_in(child, ctx, false);
                if matches!(align, CrossAlign::Stretch)
                    && matches!(&child.node, WidgetNode::Button { label, .. } if !label.is_empty())
                {
                    child_el = child_el.w_full();
                }
                c = c.child(child_el);
            }
            c
        }
        WidgetNode::Row {
            gap_dip,
            padding_dip,
            align,
            children,
        } => {
            let mut r = apply_cross_align(row().key(key).gap(*gap_dip), *align);
            if row_wants_full_width(children) {
                r = r.w_full();
            }
            if *padding_dip > 0.0 {
                r = r.padding(*padding_dip);
            }
            let has_spacer = children
                .iter()
                .any(|c| matches!(c.node, WidgetNode::Spacer { .. }));
            let has_calendar = children
                .iter()
                .any(|c| matches!(c.node, WidgetNode::CalendarGrid { .. }));
            let has_temp_bar = children
                .iter()
                .any(|c| matches!(c.node, WidgetNode::TempRangeBar { .. }));
            let equal_buttons = is_equal_button_grid_row(children);
            let col_count = children
                .iter()
                .filter(|c| matches!(c.node, WidgetNode::Column { .. }))
                .count();
            let flex_cols: Vec<bool> = children
                .iter()
                .map(|c| {
                    matches!(c.node, WidgetNode::Column { .. })
                        && node_wants_flex_in_column(&c.node)
                })
                .collect();
            let any_flex_col = flex_cols.iter().any(|&v| v);

            for (idx, child) in children.iter().enumerate() {
                let mut child_el = render_keyed_node_in(child, ctx, true);
                if equal_buttons {
                    child_el = child_el.grow(1.0).min_w(0.0);
                } else if (has_calendar || has_temp_bar)
                    && !matches!(
                        child.node,
                        WidgetNode::CalendarGrid { .. }
                            | WidgetNode::TempRangeBar { .. }
                            | WidgetNode::Spacer { .. }
                    )
                {
                    child_el = child_el.shrink_by(0.0);
                } else if !has_spacer && matches!(child.node, WidgetNode::Column { .. }) {
                    let expand = if col_count >= 3 {
                        true
                    } else if any_flex_col {
                        flex_cols[idx]
                    } else {
                        col_count >= 2 && children.len() == col_count
                    };
                    if expand {
                        child_el = child_el.grow(1.0).min_w(0.0);
                    }
                }
                r = r.child(child_el);
            }
            r
        }
        WidgetNode::ZStack { children } => render_zstack(key, children, ctx),
        WidgetNode::Spacer { min_dip } => {
            let mut s = el().key(key).grow(1.0);
            if *min_dip > 0.0 {
                s = s.min_w(*min_dip).min_h(*min_dip);
            }
            s
        }
        WidgetNode::CardSection {
            radius_dip,
            padding_dip,
            role,
            child,
        } => {
            let fill = resolve_role_color(ctx.palette, *role, ctx.dark);
            let (rim_top, rim_bot) =
                widget_inner_platter_rim(ctx.dark, ctx.palette.dark_text_polarity);
            let wraps_icon_only = matches!(child.node, WidgetNode::Icon { .. });
            let mut child_el = render_keyed_node_in(child, ctx, false);
            let mut sec = col()
                .key(key)
                .padding(*padding_dip)
                .radius(*radius_dip)
                .continuous_corners()
                .fill(fill)
                .border_gradient(0.75, rim_top, rim_bot);
            if wraps_icon_only {
                sec = sec.center();
                child_el = child_el.center();
            }
            sec = sec.child(child_el);
            sec = if in_row && !wraps_icon_only {
                sec.grow(1.0).min_w(0.0)
            } else if !in_row {
                sec.w_full()
            } else {
                sec.shrink_by(0.0)
            };
            sec
        }
        _ => el().key(key),
    }
}

fn apply_cross_align(el_in: El, align: CrossAlign) -> El {
    match align {
        CrossAlign::Start => el_in.items_start(),
        CrossAlign::Center => el_in.items_center(),
        CrossAlign::End => el_in.items_end(),
        CrossAlign::Stretch => el_in.items_stretch(),
    }
}

fn render_zstack(key: &str, children: &[KeyedWidgetNode], ctx: &PrimitiveCtx<'_>) -> El {
    let mut root = col().key(key);
    for (idx, child) in children.iter().enumerate() {
        let mut c = render_keyed_node_in(child, ctx, false);
        if idx > 0 {
            c = c.absolute(0.0, 0.0).w_full().h_full();
        }
        root = root.child(c);
    }
    root
}

struct TextSpec<'a> {
    value: &'a str,
    font: FontRole,
    size_dip: f32,
    bold: bool,
    tabular_nums: bool,
    max_lines: u8,
    role: SemanticRole,
}

fn render_text(key: &str, spec: TextSpec<'_>, ctx: &PrimitiveCtx<'_>) -> El {
    let resolved_size = if spec.size_dip.is_finite() && spec.size_dip > 0.0 {
        spec.size_dip.clamp(6.0, 128.0)
    } else {
        spec.font.default_size_dip()
    };
    let weight = match spec.font {
        FontRole::Display => {
            if spec.bold {
                600.0
            } else {
                300.0
            }
        }
        FontRole::Title => {
            if spec.bold {
                700.0
            } else {
                500.0
            }
        }
        FontRole::Headline => {
            if spec.bold {
                600.0
            } else {
                500.0
            }
        }
        _ => {
            if spec.bold {
                600.0
            } else {
                400.0
            }
        }
    };
    let mut style = TextStyle::new(resolved_size, weight);
    if spec.tabular_nums || matches!(spec.font, FontRole::MonoTabular | FontRole::Display) {
        style = style.features("'tnum' 1");
    }
    let fg = resolve_role_color(ctx.palette, spec.role, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha);
    let mut t = text(spec.value.to_string()).key(key).font(style).color(fg);
    if spec.max_lines <= 1 {
        t = t.truncate();
    } else {
        t = t.max_lines(usize::from(spec.max_lines));
    }
    t
}

struct ButtonSpec<'a> {
    label: &'a str,
    sym: Option<SfSymbol>,
    token: CallbackToken,
    min_width_dip: f32,
    min_height_dip: f32,
    role: SemanticRole,
    pill: bool,
}

fn render_button(key: &str, spec: ButtonSpec<'_>, ctx: &PrimitiveCtx<'_>) -> El {
    let bg = resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark);
    let fg = resolve_role_color(ctx.palette, spec.role, ctx.dark);
    let (rim_top, rim_bot) = widget_inner_platter_rim(ctx.dark, ctx.palette.dark_text_polarity);
    let is_icon_circle = spec.label.is_empty() && spec.pill;
    let circle_dim = spec.min_width_dip.max(spec.min_height_dip).max(28.0);
    let radius = if is_icon_circle {
        circle_dim * 0.5
    } else if spec.pill {
        (spec.min_height_dip * 0.5).max(12.0)
    } else {
        8.0
    };
    let cb = ctx.on_action.clone();
    let label_str = if spec.label.is_empty() {
        spec.sym.map_or("Button", |s| s.as_name()).to_string()
    } else {
        spec.label.to_string()
    };

    let token = spec.token;
    let mut btn = row()
        .key(key)
        .role("button")
        .label(label_str)
        .center()
        .radius(radius)
        .continuous_corners()
        .fill(bg)
        .border_gradient(0.75, rim_top, rim_bot)
        .hover_brightness(1.12)
        .hit()
        .on_press(TxHandler::any(move |_| {
            if let Some(handler) = &cb {
                handler(token.clone());
            }
        }))
        .motion(Spring::NONE);

    btn = if is_icon_circle {
        btn.size(circle_dim, circle_dim)
    } else {
        btn.min_w(spec.min_width_dip.max(1.0))
            .min_h(spec.min_height_dip.max(1.0))
            .px(9.0)
            .gap(4.0)
    };

    if let Some(s) = spec.sym {
        btn = btn.child(
            icon(icon_for_sf_symbol(s), 13.0)
                .key(format!("{key}-ico"))
                .color(fg),
        );
    }
    if !spec.label.is_empty() {
        btn = btn.child(
            text(spec.label.to_string())
                .key(format!("{key}-lbl"))
                .font(TextStyle::new(11.5, 600.0))
                .color(fg)
                .truncate(),
        );
    }
    btn
}

fn render_toggle(
    key: &str,
    label: &str,
    checked: bool,
    token: CallbackToken,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let pri = resolve_role_color(ctx.palette, SemanticRole::Primary, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha);
    let sec = resolve_role_color(ctx.palette, SemanticRole::Secondary, ctx.dark)
        .alpha_scale(ctx.palette.aod_dim_alpha);
    let hover_bg = resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark);
    let is_monochrome = matches!(
        ctx.palette.mode,
        WidgetRenderMode::Vibrant | WidgetRenderMode::Clear
    );
    let (circle_col, check_ink) = if is_monochrome {
        let (today_c, today_fg, _, _, _) =
            widget_calendar_colors(ctx.dark, ctx.palette.dark_text_polarity, true);
        (today_c, today_fg)
    } else {
        (
            resolve_role_color(ctx.palette, SemanticRole::Accent, ctx.dark),
            resolve_role_color(ctx.palette, SemanticRole::OnColor, ctx.dark),
        )
    };
    let ring_col = resolve_role_color(ctx.palette, SemanticRole::Tertiary, ctx.dark);
    let cb = ctx.on_action.clone();
    let a11y_label = if label.is_empty() {
        "Toggle".to_string()
    } else {
        label.to_string()
    };

    let mut checkbox_circle = col()
        .key(format!("{key}-box"))
        .size(18.0, 18.0)
        .radius(9.0)
        .center()
        .shrink_by(0.0);
    checkbox_circle = if checked {
        checkbox_circle
            .fill(circle_col)
            .border(1.5, circle_col)
            .child(icon(icon_for_sf_symbol(SfSymbol::Checkmark), 10.5).color(check_ink))
    } else {
        checkbox_circle.border(1.5, ring_col)
    };

    let mut container = row()
        .key(key)
        .role("checkbox")
        .label(a11y_label)
        .w_full()
        .min_h(26.0)
        .px(4.0)
        .gap(8.0)
        .radius(8.0)
        .continuous_corners()
        .hover(hover_bg)
        .items_center()
        .hit()
        .on_press(TxHandler::any(move |_| {
            if let Some(handler) = &cb {
                handler(token.clone());
            }
        }))
        .motion(Spring::NONE)
        .child(checkbox_circle);

    if !label.is_empty() {
        container = container.child(
            text(label.to_string())
                .key(format!("{key}-lbl"))
                .font(TextStyle::new(12.0, if checked { 450.0 } else { 520.0 }))
                .color(if checked { sec } else { pri })
                .truncate(),
        );
    }
    container
}

fn render_badge(
    key: &str,
    txt: &str,
    sym: Option<SfSymbol>,
    role: SemanticRole,
    ctx: &PrimitiveCtx<'_>,
) -> El {
    let fg = resolve_role_color(ctx.palette, role, ctx.dark);
    let bg = resolve_role_color(ctx.palette, SemanticRole::PlatterFill, ctx.dark);
    let mut r = row()
        .key(key)
        .h(20.0)
        .px(7.0)
        .gap(4.0)
        .items_center()
        .radius(10.0)
        .continuous_corners()
        .fill(bg);
    if let Some(s) = sym {
        r = r.child(icon(icon_for_sf_symbol(s), 11.5).color(fg));
    }
    if !txt.is_empty() {
        r = r.child(
            text(txt.to_string())
                .key(format!("{key}-txt"))
                .font(TextStyle::new(11.0, 600.0).features("'tnum' 1"))
                .color(fg)
                .truncate(),
        );
    }
    r
}

trait AlphaScaleExt {
    fn alpha_scale(self, factor: f32) -> Self;
}

impl AlphaScaleExt for Color {
    fn alpha_scale(self, factor: f32) -> Self {
        self.alpha((self.a * factor).clamp(0.0, 1.0))
    }
}
