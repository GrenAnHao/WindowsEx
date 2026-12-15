//! GPU vector chart & clock primitives (`ProgressRing`, `LinearGauge`, `Sparkline`, `BarChart`,
//! and `AnalogClock`) for `shell-ui` desktop widgets.

use std::f32::consts::FRAC_PI_2;

use rune::{Color, El, LineCap, Shape, TextStyle, canvas, col, el, icon, row, text};
use shell_widget_ir::{SemanticRole, SfSymbol, WidgetRenderMode};

use crate::colors::widget_clock_dial_styled_colors;

use super::mode_color::{ResolvedWidgetPalette, resolve_role_color};
use super::symbols::icon_for_sf_symbol;

pub(super) struct ProgressRingSpec<'a> {
    pub value_01: f32,
    pub diameter_dip: f32,
    pub stroke_dip: f32,
    pub role: SemanticRole,
    pub center_label: Option<&'a str>,
    pub center_icon: Option<SfSymbol>,
}

pub(super) fn render_progress_ring(
    key: &str,
    spec: ProgressRingSpec<'_>,
    palette: &ResolvedWidgetPalette,
    dark: bool,
) -> El {
    let d = if spec.diameter_dip.is_finite() {
        spec.diameter_dip.clamp(20.0, 400.0)
    } else {
        44.0
    };
    let sw = if spec.stroke_dip.is_finite() {
        spec.stroke_dip.clamp(2.0, d * 0.28)
    } else {
        (d * 0.12).clamp(2.0, d * 0.28)
    };
    let c = d * 0.5;
    let r = (c - sw * 0.5).max(2.0);
    let clamped = if spec.value_01.is_finite() {
        spec.value_01.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let track_col = resolve_role_color(palette, SemanticRole::PlatterFill, dark);
    let fg_col = resolve_role_color(palette, spec.role, dark);
    let track_alpha = if palette.mode == WidgetRenderMode::Vibrant {
        0.85
    } else {
        0.65
    };

    let track_pts = circle_arc_points(c, c, r, 1.0, 48);
    let mut shape = Shape::new().stroke_with(
        track_pts,
        true,
        sw,
        LineCap::Round,
        scale_alpha(track_col, track_alpha),
    );
    if clamped > 0.01 {
        let arc_segs = ((clamped * 48.0).ceil() as usize).clamp(6, 48);
        let arc_pts = circle_arc_points(c, c, r, clamped, arc_segs);
        shape = shape.stroke_with(arc_pts, clamped >= 0.999, sw, LineCap::Round, fg_col);
    }

    let mut root = el()
        .key(key)
        .role("progressbar")
        .a11y_value(format!("{}%", (clamped * 100.0).round()))
        .size(d, d)
        .child(
            canvas(shape)
                .key(format!("{key}-cv"))
                .size(d, d)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        );

    if spec.center_icon.is_some() || spec.center_label.is_some() {
        let ink = resolve_role_color(palette, SemanticRole::Primary, dark);
        let mut center = col().key(format!("{key}-ctr")).size(d, d).center().gap(1.0);
        if let Some(sym) = spec.center_icon {
            let ico_sz = (d * 0.34).clamp(12.0, 22.0);
            center = center.child(icon(icon_for_sf_symbol(sym), ico_sz).color(ink));
        }
        if let Some(lbl) = spec.center_label
            && !lbl.is_empty()
        {
            let inner_d = (d - sw * 2.0).max(16.0);
            let (font_sz, weight) = if d >= 72.0 && spec.center_icon.is_none() {
                ((inner_d * 0.235).clamp(14.5, 19.0), 700.0)
            } else {
                ((inner_d * 0.225).clamp(10.5, 13.5), 600.0)
            };
            center = center.child(
                text(lbl.to_string())
                    .key(format!("{key}-lbl"))
                    .font(TextStyle::new(font_sz, weight).features("'tnum' 1"))
                    .color(ink),
            );
        }
        root = root.child(center);
    }
    root
}

pub(super) fn render_linear_gauge(
    key: &str,
    value_01: f32,
    height_dip: f32,
    role: SemanticRole,
    palette: &ResolvedWidgetPalette,
    dark: bool,
) -> El {
    let h = if height_dip.is_finite() {
        height_dip.clamp(4.0, 14.0)
    } else {
        6.0
    };
    let rad = h * 0.5;
    let clamped = if value_01.is_finite() {
        value_01.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let track_col = resolve_role_color(palette, SemanticRole::PlatterFill, dark);
    let fill_col = resolve_role_color(palette, role, dark);
    let track_bg = if palette.mode == WidgetRenderMode::Vibrant {
        track_col
    } else {
        scale_alpha(track_col, 0.72)
    };

    let base = row()
        .key(key)
        .w_full()
        .h(h)
        .radius(rad)
        .continuous_corners()
        .fill(track_bg)
        .clip_rounded(rad);

    if clamped <= 0.005 {
        return base;
    }
    let fill_grow = clamped.clamp(0.04, 1.0);
    base.child(
        el().h(h)
            .grow(fill_grow)
            .radius(rad)
            .continuous_corners()
            .fill(fill_col),
    )
    .child(el().h(h).grow((1.0 - fill_grow).max(0.001)))
}

pub(super) fn render_sparkline(
    key: &str,
    points: &[f32],
    height_dip: f32,
    role: SemanticRole,
    show_area: bool,
    palette: &ResolvedWidgetPalette,
    dark: bool,
) -> El {
    let h = if height_dip.is_finite() {
        height_dip.clamp(16.0, 88.0)
    } else {
        36.0
    };
    let line_col = resolve_role_color(palette, role, dark);
    let clean_pts: Vec<f32> = points.iter().copied().filter(|v| v.is_finite()).collect();
    if clean_pts.len() < 2 {
        return el().key(key).w_full().h(h);
    }

    let min_v = clean_pts.iter().copied().fold(f32::INFINITY, f32::min);
    let max_v = clean_pts.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let raw_span = max_v - min_v;
    let span = if raw_span.is_finite() {
        raw_span.max(4.0)
    } else {
        4.0
    };
    let pad_y = 4.0_f32;
    let vb_w = 160.0_f32;
    let vb_h = h.max(20.0);
    let denom = (clean_pts.len() - 1) as f32;

    let anchors: Vec<[f32; 2]> = clean_pts
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = (i as f32 / denom) * (vb_w - 3.0) + 1.5;
            let ratio = if raw_span.is_finite() {
                (*v - min_v) / span
            } else {
                0.5
            };
            let norm = if ratio.is_finite() {
                ratio.clamp(0.0, 1.0)
            } else {
                0.5
            };
            let y = vb_h - pad_y - norm * (vb_h - pad_y * 2.0);
            [x, y]
        })
        .collect();

    let smooth = catmull_rom_subdivide(&anchors, pad_y, vb_h - pad_y);
    let guide_col = scale_alpha(
        resolve_role_color(palette, SemanticRole::Tertiary, dark),
        0.16,
    );
    let mid_y = vb_h * 0.5;
    let mut shape = Shape::new()
        .view_box(vb_w, vb_h)
        .line([1.5, mid_y], [vb_w - 1.5, mid_y], 0.75, LineCap::Round, guide_col);

    if show_area {
        let mut poly = smooth.clone();
        poly.push([vb_w - 1.5, vb_h]);
        poly.push([1.5, vb_h]);
        shape = shape.fill(poly, scale_alpha(line_col, 0.16));
    }

    shape = shape.stroke_with(smooth, false, 2.1, LineCap::Round, line_col);

    canvas(shape).key(key).w_full().h(h).a11y_hidden()
}

pub(super) fn render_bar_chart(
    key: &str,
    values: &[f32],
    labels: &[String],
    height_dip: f32,
    role: SemanticRole,
    palette: &ResolvedWidgetPalette,
    dark: bool,
) -> El {
    let h = if height_dip.is_finite() {
        height_dip.clamp(20.0, 96.0)
    } else {
        48.0
    };
    let bar_col = resolve_role_color(palette, role, dark);
    let track_col = resolve_role_color(palette, SemanticRole::PlatterFill, dark);
    let label_role = if role == SemanticRole::OnColor {
        SemanticRole::OnColor
    } else {
        SemanticRole::Secondary
    };
    let label_col = resolve_role_color(palette, label_role, dark);

    let finite_vals: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite_vals.is_empty() {
        return row().key(key).w_full().h(h);
    }
    let min_v = finite_vals.iter().copied().fold(f32::INFINITY, f32::min);
    let max_v = finite_vals.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let raw_span = max_v - min_v;
    let span = if raw_span.is_finite() {
        raw_span.max(0.001)
    } else {
        1.0
    };
    let baseline = if (min_v - span * 0.30).is_finite() {
        (min_v - span * 0.30).max(0.0)
    } else {
        0.0
    };
    let raw_range = max_v - baseline;
    let range = if raw_range.is_finite() && raw_range > 0.001 {
        raw_range
    } else {
        1.0
    };

    let mut bars = row().key(key).w_full().gap(4.0).items_end();
    for (idx, val) in values.iter().enumerate() {
        let safe_val = if val.is_finite() { *val } else { baseline };
        let ratio = (safe_val - baseline) / range;
        let norm = if ratio.is_finite() {
            ratio.clamp(0.18, 1.0)
        } else {
            0.18
        };
        let fill_h = (h * norm).max(6.0);
        let bar_w = 10.0_f32;
        let bar_r = bar_w * 0.5;
        let mut item = col().grow(1.0).gap(3.0).items_center();
        item = item.child(
            col()
                .w(bar_w)
                .h(h)
                .radius(bar_r)
                .continuous_corners()
                .fill(scale_alpha(track_col, 0.32))
                .items_stretch()
                .child(el().grow(1.0))
                .child(
                    el().w(bar_w)
                        .h(fill_h)
                        .radius(bar_r)
                        .continuous_corners()
                        .fill(bar_col),
                ),
        );
        if let Some(lbl) = labels.get(idx)
            && !lbl.is_empty()
        {
            item = item.child(
                text(lbl.clone())
                    .key(format!("{key}-b{idx}"))
                    .font(TextStyle::new(11.0, 500.0))
                    .color(label_col)
                    .truncate(),
            );
        }
        bars = bars.child(item);
    }
    bars
}

pub(super) struct AnalogClockSpec<'a> {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub diameter_dip: f32,
    pub show_seconds: bool,
    pub dial_style: &'a str,
    pub sweep_seconds: bool,
    pub live: bool,
    pub live_secs_of_day: Option<f64>,
}

pub(super) fn render_analog_clock(
    key: &str,
    spec: AnalogClockSpec<'_>,
    palette: &ResolvedWidgetPalette,
    dark: bool,
) -> El {
    let d = if spec.diameter_dip.is_finite() {
        spec.diameter_dip.clamp(36.0, 400.0)
    } else {
        108.0
    };
    let c = d * 0.5;
    let r = (c - 2.0).max(8.0);
    let is_vibrant = palette.mode == WidgetRenderMode::Vibrant;
    let (dial_fill, dial_rim, num_col, tick_major, tick_minor, hand_col, second_col, pivot_col) =
        widget_clock_dial_styled_colors(spec.dial_style, dark, is_vibrant);

    let (hr_f, min_f, sec_f) = resolve_clock_angles(&spec);
    let ticks_shape = build_clock_ticks_shape(d, c, r, tick_major, tick_minor);
    let hands_shape = build_clock_hands_shape(
        d,
        c,
        r,
        spec.show_seconds,
        hr_f,
        min_f,
        sec_f,
        hand_col,
        second_col,
    );

    let mut container = el()
        .key(key)
        .size(d, d)
        .role("img")
        .label(format!("Analog clock {:02}:{:02}", spec.hour, spec.minute))
        .child(
            el().key(format!("{key}-dial"))
                .absolute(c - r, c - r)
                .size(r * 2.0, r * 2.0)
                .radius(r)
                .fill(dial_fill)
                .border(1.1, dial_rim)
                .a11y_hidden(),
        )
        .child(
            canvas(ticks_shape)
                .key(format!("{key}-ticks"))
                .size(d, d)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        );

    if d >= 74.0 {
        let num_r = r * 0.65;
        let num_font = (d * 0.112).clamp(10.0, 13.5);
        let box_sz = (num_font * 1.65).ceil();
        for num in 1u8..=12 {
            let ang = (f32::from(num) / 12.0) * std::f32::consts::TAU - FRAC_PI_2;
            let nx = c + num_r * ang.cos() - box_sz * 0.5;
            let ny = c + num_r * ang.sin() - box_sz * 0.5;
            container = container.child(
                col()
                    .key(format!("{key}-chrome-num-{num}"))
                    .absolute(nx, ny)
                    .size(box_sz, box_sz)
                    .center()
                    .a11y_hidden()
                    .child(
                        text(num.to_string())
                            .font(TextStyle::new(num_font, 650.0).features("'tnum' 1"))
                            .color(num_col),
                    ),
            );
        }
    }

    let pivot_outer_r = (d * 0.046).clamp(2.2, 3.6);
    container = container
        .child(
            canvas(hands_shape)
                .key(format!("{key}-cv"))
                .size(d, d)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        )
        .child(
            el().key(format!("{key}-pivot-outer"))
                .absolute(c - pivot_outer_r, c - pivot_outer_r)
                .size(pivot_outer_r * 2.0, pivot_outer_r * 2.0)
                .radius(pivot_outer_r)
                .fill(pivot_col)
                .a11y_hidden(),
        );
    if spec.show_seconds {
        let pivot_inner_r = (d * 0.024).clamp(1.2, 2.0);
        container = container.child(
            el().key(format!("{key}-pivot-inner"))
                .absolute(c - pivot_inner_r, c - pivot_inner_r)
                .size(pivot_inner_r * 2.0, pivot_inner_r * 2.0)
                .radius(pivot_inner_r)
                .fill(second_col)
                .a11y_hidden(),
        );
    }
    container
}

fn resolve_clock_angles(spec: &AnalogClockSpec<'_>) -> (f32, f32, f32) {
    if spec.live
        && let Some(sod) = spec.live_secs_of_day.filter(|v| v.is_finite())
    {
        let raw_sec = sod.rem_euclid(60.0) as f32;
        let sec_f = if spec.sweep_seconds {
            raw_sec
        } else {
            raw_sec.floor()
        };
        let min_f = (sod / 60.0).rem_euclid(60.0) as f32;
        let hr_f = (sod.rem_euclid(43200.0) / 3600.0) as f32;
        return (hr_f, min_f, sec_f);
    }
    let sec_f = f32::from(spec.second % 60);
    let min_f = f32::from(spec.minute % 60) + sec_f / 60.0;
    let hr_f = f32::from(spec.hour % 12) + min_f / 60.0;
    (hr_f, min_f, sec_f)
}

fn build_clock_ticks_shape(
    d: f32,
    c: f32,
    r: f32,
    tick_major: Color,
    tick_minor: Color,
) -> Shape {
    let mut shape = Shape::new();
    // 60 crisp minute/hour tick marks around perimeter (Apple Watch / macOS Clock craft).
    for tick in 0..60 {
        let ang = (tick as f32) * (std::f32::consts::TAU / 60.0) - FRAC_PI_2;
        let major = tick % 5 == 0;
        let cardinal = tick % 15 == 0;
        let inner = if cardinal {
            r * 0.865
        } else if major {
            r * 0.88
        } else {
            r * 0.91
        };
        let outer = r * 0.95;
        let tick_w = if cardinal {
            (d * 0.022).clamp(1.3, 2.2)
        } else if major {
            (d * 0.016).clamp(1.0, 1.6)
        } else {
            (d * 0.008).clamp(0.7, 1.0)
        };
        shape = shape.line(
            [c + inner * ang.cos(), c + inner * ang.sin()],
            [c + outer * ang.cos(), c + outer * ang.sin()],
            tick_w,
            LineCap::Round,
            if major { tick_major } else { tick_minor },
        );
    }
    shape
}

#[allow(clippy::too_many_arguments)]
fn build_clock_hands_shape(
    d: f32,
    c: f32,
    r: f32,
    show_seconds: bool,
    hr_f: f32,
    min_f: f32,
    sec_f: f32,
    hand_col: Color,
    second_col: Color,
) -> Shape {
    let mut shape = Shape::new();
    let hr_ang = (hr_f / 12.0) * std::f32::consts::TAU - FRAC_PI_2;
    let min_ang = (min_f / 60.0) * std::f32::consts::TAU - FRAC_PI_2;
    let tail = r * 0.12;

    let has_numerals = d >= 74.0;
    let hr_tip = if has_numerals { 0.38 } else { 0.52 };
    let min_tip = if has_numerals { 0.52 } else { 0.78 };

    // Apple Clock tapered hand silhouette (slim neck + bold capsule blade).
    shape = shape
        .line(
            [c - tail * hr_ang.cos(), c - tail * hr_ang.sin()],
            [c + r * 0.22 * hr_ang.cos(), c + r * 0.22 * hr_ang.sin()],
            (d * 0.024).clamp(1.4, 2.2),
            LineCap::Round,
            hand_col,
        )
        .line(
            [c + r * 0.14 * hr_ang.cos(), c + r * 0.14 * hr_ang.sin()],
            [c + r * hr_tip * hr_ang.cos(), c + r * hr_tip * hr_ang.sin()],
            (d * 0.048).clamp(2.4, 4.2),
            LineCap::Round,
            hand_col,
        )
        .line(
            [c - tail * min_ang.cos(), c - tail * min_ang.sin()],
            [c + r * 0.24 * min_ang.cos(), c + r * 0.24 * min_ang.sin()],
            (d * 0.020).clamp(1.2, 1.8),
            LineCap::Round,
            hand_col,
        )
        .line(
            [c + r * 0.16 * min_ang.cos(), c + r * 0.16 * min_ang.sin()],
            [c + r * min_tip * min_ang.cos(), c + r * min_tip * min_ang.sin()],
            (d * 0.032).clamp(1.8, 3.0),
            LineCap::Round,
            hand_col,
        );

    if show_seconds {
        let sec_ang = (sec_f / 60.0) * std::f32::consts::TAU - FRAC_PI_2;
        let sec_tail = r * 0.20;
        shape = shape.line(
            [c - sec_tail * sec_ang.cos(), c - sec_tail * sec_ang.sin()],
            [c + r * 0.85 * sec_ang.cos(), c + r * 0.85 * sec_ang.sin()],
            (d * 0.013).clamp(1.0, 1.5),
            LineCap::Round,
            second_col,
        );
    }
    shape
}

fn catmull_rom_subdivide(pts: &[[f32; 2]], min_y: f32, max_y: f32) -> Vec<[f32; 2]> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let steps = 4usize;
    let n = pts.len();
    let mut out = Vec::with_capacity((n - 1) * steps + 1);
    for i in 0..(n - 1) {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(n - 1)];
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let t2 = t * t;
            let t3 = t2 * t;
            let x = 0.5
                * ((2.0 * p1[0])
                    + (-p0[0] + p2[0]) * t
                    + (2.0 * p0[0] - 5.0 * p1[0] + 4.0 * p2[0] - p3[0]) * t2
                    + (-p0[0] + 3.0 * p1[0] - 3.0 * p2[0] + p3[0]) * t3);
            let y = 0.5
                * ((2.0 * p1[1])
                    + (-p0[1] + p2[1]) * t
                    + (2.0 * p0[1] - 5.0 * p1[1] + 4.0 * p2[1] - p3[1]) * t2
                    + (-p0[1] + 3.0 * p1[1] - 3.0 * p2[1] + p3[1]) * t3);
            out.push([x, y.clamp(min_y, max_y)]);
        }
    }
    if let Some(&last) = pts.last() {
        out.push(last);
    }
    out
}

fn circle_arc_points(cx: f32, cy: f32, r: f32, fraction: f32, base_steps: usize) -> Vec<[f32; 2]> {
    let clamped = fraction.clamp(0.0, 1.0);
    let steps = ((clamped * (base_steps as f32)).ceil() as usize).max(4);
    let sweep = clamped * std::f32::consts::TAU;
    (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = -FRAC_PI_2 + sweep * t;
            [cx + r * a.cos(), cy + r * a.sin()]
        })
        .collect()
}

#[inline]
fn scale_alpha(c: Color, factor: f32) -> Color {
    c.alpha((c.a * factor).clamp(0.0, 1.0))
}
