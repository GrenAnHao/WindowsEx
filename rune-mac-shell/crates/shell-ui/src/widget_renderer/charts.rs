//! GPU vector chart & clock primitives (`ProgressRing`, `LinearGauge`, `Sparkline`, `BarChart`, `AnalogClock`).

use std::f32::consts::TAU;
use std::sync::{Arc, atomic::Ordering};

use rune::{Color, El, LineCap, LineJoin, Live, Shape, StrokeStyle, TextStyle, canvas, canvas_with_live, col, el, icon, row, text};
use shell_widget_ir::{SemanticRole, SfSymbol, WidgetRenderMode};

use crate::colors::widget_clock_dial_styled_colors;
use crate::i18n::UiLocale;

use super::mode_color::{ResolvedWidgetPalette, resolve_role_color};
use super::state::ClockLiveHandles;
use super::symbols::icon_for_sf_symbol;

pub(super) struct ProgressRingSpec<'a> {
    pub value_01: f32, pub target_01: f32, pub diameter_dip: f32, pub stroke_dip: f32, pub role: SemanticRole,
    pub center_label: Option<&'a str>, pub center_icon: Option<SfSymbol>, pub live_trim: Option<&'a Live<[f32; 2]>>,
}

const RING_SEGS: usize = 128;

pub(super) fn render_progress_ring(key: &str, spec: ProgressRingSpec<'_>, palette: &ResolvedWidgetPalette, dark: bool) -> El {
    let d = if spec.diameter_dip.is_finite() { spec.diameter_dip.clamp(20.0, 400.0) } else { 44.0 };
    let sw = if spec.stroke_dip.is_finite() { spec.stroke_dip.clamp(2.0, d * 0.28) } else { (d * 0.12).clamp(2.0, d * 0.28) };
    let (c, clamped) = (d * 0.5, if spec.value_01.is_finite() { spec.value_01.clamp(0.0, 1.0) } else { 0.0 });
    let (r, target) = ((c - sw * 0.5).max(2.0), if spec.target_01.is_finite() { spec.target_01.clamp(0.0, 1.0) } else { clamped });
    let (track_col, fg_col) = (resolve_role_color(palette, SemanticRole::PlatterFill, dark), resolve_role_color(palette, spec.role, dark));
    let ring_style = StrokeStyle::new().with_cap(LineCap::Round).with_join(LineJoin::Miter);
    let full_pts = circle_closed_points(c, c, r, RING_SEGS);
    let track_shape = Shape::new().stroke_styled(full_pts.clone(), true, sw, ring_style.clone(), scale_alpha(track_col, if palette.mode == WidgetRenderMode::Vibrant { 0.85 } else { 0.65 }));
    let fg_canvas = if let Some(trim) = spec.live_trim {
        canvas(Shape::new().stroke_styled(full_pts, true, sw, ring_style, fg_col))
            .key(format!("{key}-cv")).size(d, d).absolute(0.0, 0.0).pixel_snap(false).live_trim(trim).a11y_hidden()
    } else {
        let mut s = Shape::new();
        if clamped >= 0.999 {
            s = s.stroke_styled(full_pts, true, sw, ring_style, fg_col);
        } else if clamped > 0.01 {
            s = s.stroke_styled(circle_arc_points(c, c, r, clamped, RING_SEGS), false, sw, ring_style, fg_col);
        }
        canvas(s).key(format!("{key}-cv")).size(d, d).absolute(0.0, 0.0).pixel_snap(false).a11y_hidden()
    };
    let mut root = el().key(key).role("progressbar").a11y_value(format!("{}%", (target * 100.0).round())).size(d, d)
        .child(canvas(track_shape).key(format!("{key}-track-cv")).size(d, d).absolute(0.0, 0.0).pixel_snap(false).a11y_hidden()).child(fg_canvas);
    if spec.center_icon.is_some() || spec.center_label.is_some() {
        let ink = resolve_role_color(palette, SemanticRole::Primary, dark);
        let mut center = col().key(format!("{key}-ctr")).size(d, d).center().gap(1.0);
        if let Some(sym) = spec.center_icon { center = center.child(icon(icon_for_sf_symbol(sym), (d * 0.34).clamp(12.0, 22.0)).color(ink)); }
        if let Some(lbl) = spec.center_label && !lbl.is_empty() {
            let inner = (d - sw * 2.0).max(16.0);
            let (fs, wt) = if d >= 72.0 && spec.center_icon.is_none() { ((inner * 0.235).clamp(14.5, 19.0), 700.0) } else { ((inner * 0.225).clamp(11.0, 13.5), 600.0) };
            center = center.child(text(lbl.to_string()).key(format!("{key}-lbl")).font(TextStyle::new(fs, wt).features("'tnum' 1")).color(ink));
        }
        root = root.child(center);
    }
    root
}

pub(super) fn render_linear_gauge(key: &str, value_01: f32, height_dip: f32, role: SemanticRole, palette: &ResolvedWidgetPalette, dark: bool, live_val: Option<&Live<f32>>) -> El {
    let h = if height_dip.is_finite() { height_dip.clamp(4.0, 14.0) } else { 6.0 };
    let (rad, clamped) = (h * 0.5, if value_01.is_finite() { value_01.clamp(0.0, 1.0) } else { 0.0 });
    let (track_col, fill_col) = (resolve_role_color(palette, SemanticRole::PlatterFill, dark), resolve_role_color(palette, role, dark));
    let track_bg = if palette.mode == WidgetRenderMode::Vibrant { track_col } else { scale_alpha(track_col, 0.72) };
    let base = row().key(key).w_full().h(h).radius(rad).fill(track_bg).pixel_snap(false);
    if let Some(lv) = live_val {
        return base.child(el().w_full().h(h).radius(rad).fill(fill_col).origin(0.0, 0.5).live_w_frac(lv));
    }
    if clamped <= 0.005 { return base; }
    let fg = clamped.clamp(0.04, 1.0);
    base.child(el().h(h).min_w(h).grow(fg).radius(rad).fill(fill_col)).child(el().h(h).grow((1.0 - fg).max(0.001)))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_sparkline(key: &str, points: &[f32], height_dip: f32, role: SemanticRole, show_area: bool, palette: &ResolvedWidgetPalette, dark: bool, in_row: bool) -> El {
    let h = if height_dip.is_finite() { height_dip.clamp(16.0, 88.0) } else { 36.0 };
    let line_col = resolve_role_color(palette, role, dark);
    let clean: Vec<f32> = points.iter().copied().filter(|v| v.is_finite()).collect();
    if clean.len() < 2 {
        let e = el().key(key).h(h);
        return if in_row { e.grow(1.0).min_w(0.0) } else { e.w_full() };
    }
    let (min_v, max_v) = (clean.iter().copied().fold(f32::INFINITY, f32::min), clean.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    let raw_span = max_v - min_v;
    let is_flat = !raw_span.is_finite() || raw_span.abs() < 1e-4;
    let (span, pad_y, vb_w, vb_h, denom) = (if !is_flat { raw_span.max(4.0) } else { 4.0 }, 4.0_f32, 160.0_f32, h.max(20.0), (clean.len() - 1) as f32);
    let anchors: Vec<[f32; 2]> = clean.iter().enumerate().map(|(i, v)| {
        let norm = if is_flat { 0.5 } else { ((*v - min_v) / span).clamp(0.0, 1.0) };
        [(i as f32 / denom) * (vb_w - 3.0) + 1.5, vb_h - pad_y - norm * (vb_h - pad_y * 2.0)]
    }).collect();
    let smooth = catmull_rom_subdivide(&anchors, pad_y, vb_h - pad_y);
    let guide = scale_alpha(resolve_role_color(palette, SemanticRole::Tertiary, dark), 0.16);
    let mut shape = Shape::new().view_box(vb_w, vb_h).line([1.5, vb_h * 0.5], [vb_w - 1.5, vb_h * 0.5], 0.75, LineCap::Round, guide);
    if show_area {
        let mut poly = smooth.clone();
        poly.extend([[vb_w - 1.5, vb_h], [1.5, vb_h]]);
        shape = shape.fill(poly, scale_alpha(line_col, 0.16));
    }
    let spk_style = StrokeStyle::new().with_cap(LineCap::Round).with_join(LineJoin::Miter);
    let cv = canvas(shape.stroke_styled(smooth, false, 2.1, spk_style, line_col)).key(key).h(h).pixel_snap(false).a11y_hidden();
    if in_row { cv.grow(1.0).min_w(0.0) } else { cv.w_full() }
}

pub(super) fn render_bar_chart(key: &str, values: &[f32], labels: &[String], height_dip: f32, role: SemanticRole, palette: &ResolvedWidgetPalette, dark: bool) -> El {
    let h = if height_dip.is_finite() { height_dip.clamp(20.0, 96.0) } else { 48.0 };
    let (bar_col, track_col) = (resolve_role_color(palette, role, dark), scale_alpha(resolve_role_color(palette, SemanticRole::PlatterFill, dark), 0.32));
    let label_col = resolve_role_color(palette, if role == SemanticRole::OnColor { SemanticRole::OnColor } else { SemanticRole::Secondary }, dark);
    let finite: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() || values.is_empty() { return row().key(key).w_full().h(h); }
    let (min_v, max_v) = (finite.iter().copied().fold(f32::INFINITY, f32::min), finite.iter().copied().fold(f32::NEG_INFINITY, f32::max));
    let span = (max_v - min_v).abs().max(0.001);
    let baseline = if min_v < 0.0 { min_v.min(0.0) } else if (min_v - span * 0.30).is_finite() { (min_v - span * 0.30).max(0.0) } else { 0.0 };
    let range = ((if max_v < 0.0 { 0.0 } else { max_v }) - baseline).abs().max(0.001);
    let (vb_w, slot_w) = (160.0_f32, 160.0_f32 / (values.len() as f32));
    let (bar_w, mut shape) = ((slot_w * 0.56).clamp(3.0, 10.0), Shape::new().view_box(vb_w, h));
    let (rad, zero_y) = (bar_w * 0.5, h - ((0.0 - baseline) / range).clamp(0.0, 1.0) * h);
    for (idx, val) in values.iter().enumerate() {
        let bx = idx as f32 * slot_w + (slot_w - bar_w) * 0.5;
        let cx = bx + rad;
        shape = shape.line([cx, rad], [cx, (h - rad).max(rad)], bar_w, LineCap::Round, track_col);
        let norm = (((if val.is_finite() { *val } else { baseline }) - baseline) / range).clamp(0.0, 1.0);
        if min_v < 0.0 {
            let vy = h - norm * h;
            let (y0, y1) = if vy <= zero_y { (vy, zero_y.max(vy + 2.0)) } else { (zero_y, vy.max(zero_y + 2.0)) };
            shape = shape.rect([bx, y0.clamp(0.0, h), bar_w, (y1 - y0).clamp(2.0, h)], bar_col);
        } else {
            let top_y = (h - (h * norm.clamp(0.18, 1.0)).max(6.0) + rad).clamp(rad, h - rad);
            shape = shape.line([cx, top_y], [cx, (h - rad).max(top_y)], bar_w, LineCap::Round, bar_col);
        }
    }
    let chart = canvas(shape).key(format!("{key}-bars-cv")).w_full().h(h).a11y_hidden();
    if labels.is_empty() || !labels.iter().any(|l| !l.is_empty()) { return col().key(key).w_full().h(h).child(chart); }
    let mut lbl_row = row().w_full().gap(2.0);
    for idx in 0..values.len() {
        let txt = labels.get(idx).map(String::as_str).unwrap_or("");
        lbl_row = lbl_row.child(col().grow(1.0).min_w(0.0).center().child(text(txt.to_string()).key(format!("{key}-b{idx}")).font(TextStyle::new(11.0, 500.0)).color(label_col).truncate()));
    }
    col().key(key).w_full().gap(3.0).child(chart).child(lbl_row)
}

pub(super) struct AnalogClockSpec<'a> {
    pub hour: u8, pub minute: u8, pub second: u8, pub diameter_dip: f32, pub show_seconds: bool,
    pub dial_style: &'a str, pub sweep_seconds: bool, pub live: bool, pub live_secs_of_day: Option<f64>,
    pub locale: UiLocale, pub clock_live: Option<&'a ClockLiveHandles>,
}

pub(super) fn render_analog_clock(key: &str, spec: AnalogClockSpec<'_>, palette: &ResolvedWidgetPalette, dark: bool) -> El {
    let d = if spec.diameter_dip.is_finite() { spec.diameter_dip.clamp(36.0, 400.0) } else { 108.0 };
    let (c, is_vibrant) = (d * 0.5, palette.mode == WidgetRenderMode::Vibrant);
    let r = (c - 2.0).max(8.0);
    let (df, dr, nc, tmj, tmn, hc, sc, pc) = widget_clock_dial_styled_colors(spec.dial_style, dark, is_vibrant);
    let dial_el = rune::memo(format!("{key}-dial-memo"), (d.to_bits(), spec.dial_style, dark, is_vibrant), || build_dial(key, d, c, r, df, dr, nc, tmj, tmn));
    let hands = if spec.live && spec.live_secs_of_day.is_some() && let Some(cl) = spec.clock_live {
        let rev = if spec.sweep_seconds { &cl.sweep_rev } else { &cl.tick_rev };
        let sod_bits = Arc::clone(&cl.sod_bits);
        let (show_seconds, sweep_seconds) = (spec.show_seconds, spec.sweep_seconds);
        canvas_with_live(rev, move |_, _, buf| {
            let sod = f64::from_bits(sod_bits.load(Ordering::Relaxed));
            let sec = sod.rem_euclid(60.0) as f32;
            let hr_rad = ((sod.rem_euclid(43200.0) / 3600.0) as f32 / 12.0) * TAU;
            let min_rad = ((sod / 60.0).rem_euclid(60.0) as f32 / 60.0) * TAU;
            let sec_rad = ((if sweep_seconds { sec } else { sec.floor() }) / 60.0) * TAU;
            draw_clock_hands(buf, d, c, r, hr_rad, min_rad, sec_rad, show_seconds, hc, sc)
        })
        .key(format!("{key}-cv"))
        .size(d, d)
        .absolute(0.0, 0.0)
        .pixel_snap(false)
        .a11y_hidden()
    } else {
        let (hf, mf, sf) = resolve_clock_angles(&spec);
        canvas(draw_clock_hands(Shape::new(), d, c, r, (hf / 12.0) * TAU, (mf / 60.0) * TAU, (sf / 60.0) * TAU, spec.show_seconds, hc, sc))
            .key(format!("{key}-cv"))
            .size(d, d)
            .absolute(0.0, 0.0)
            .pixel_snap(false)
            .a11y_hidden()
    };
    let (h24, m60) = (spec.hour % 24, spec.minute % 60);
    let a11y_lbl = match spec.locale {
        UiLocale::ZhCn => format!("模拟时钟 {h24:02}:{m60:02}"), UiLocale::ZhTw | UiLocale::ZhHk => format!("類比時鐘 {h24:02}:{m60:02}"), UiLocale::EnUs => format!("Analog clock {h24:02}:{m60:02}"),
    };
    let po = (d * 0.046).clamp(2.2, 3.6);
    let mut ct = el().key(key).size(d, d).role("img").label(a11y_lbl).child(dial_el).child(hands)
        .child(el().key(format!("{key}-pivot-outer")).absolute(c - po, c - po).size(po * 2.0, po * 2.0).radius(po).fill(pc).pixel_snap(false).a11y_hidden());
    if spec.show_seconds {
        let pi = (d * 0.024).clamp(1.2, 2.0);
        ct = ct.child(el().key(format!("{key}-pivot-inner")).absolute(c - pi, c - pi).size(pi * 2.0, pi * 2.0).radius(pi).fill(sc).pixel_snap(false).a11y_hidden());
    }
    ct
}

#[allow(clippy::too_many_arguments)]
fn draw_clock_hands(
    buf: Shape, d: f32, c: f32, r: f32, hr_rad: f32, min_rad: f32, sec_rad: f32, show_seconds: bool, hc: Color, sc: Color,
) -> Shape {
    let rot_seg = |sin: f32, cos: f32, dy0: f32, dy1: f32| ([c - dy0 * sin, c + dy0 * cos], [c - dy1 * sin, c + dy1 * cos]);
    let (tail, hr_tip, min_tip) = (r * 0.12, if d >= 74.0 { 0.38 } else { 0.52 }, if d >= 74.0 { 0.52 } else { 0.78 });
    let (h_sin, h_cos) = hr_rad.sin_cos();
    let (hs0, he0) = rot_seg(h_sin, h_cos, tail, -r * 0.22);
    let (hs1, he1) = rot_seg(h_sin, h_cos, -r * 0.14, -r * hr_tip);
    let (m_sin, m_cos) = min_rad.sin_cos();
    let (ms0, me0) = rot_seg(m_sin, m_cos, tail, -r * 0.24);
    let (ms1, me1) = rot_seg(m_sin, m_cos, -r * 0.16, -r * min_tip);
    let mut s = buf.view_box(d, d)
        .line(hs0, he0, (d * 0.024).clamp(1.4, 2.2), LineCap::Round, hc)
        .line(hs1, he1, (d * 0.048).clamp(2.4, 4.2), LineCap::Round, hc)
        .line(ms0, me0, (d * 0.020).clamp(1.2, 1.8), LineCap::Round, hc)
        .line(ms1, me1, (d * 0.032).clamp(1.8, 3.0), LineCap::Round, hc);
    if show_seconds {
        let (s_sin, s_cos) = sec_rad.sin_cos();
        let (ss, se) = rot_seg(s_sin, s_cos, r * 0.20, -r * 0.85);
        s = s.line(ss, se, (d * 0.013).clamp(1.0, 1.5), LineCap::Round, sc);
    }
    s
}

#[allow(clippy::too_many_arguments)]
fn build_dial(key: &str, d: f32, c: f32, r: f32, df: Color, dr: Color, nc: Color, tmj: Color, tmn: Color) -> El {
    let mut ticks = Shape::new();
    for tick in 0..60 {
        let (ang, major) = ((tick as f32) * (TAU / 60.0) - std::f32::consts::FRAC_PI_2, tick % 5 == 0);
        let inner = if tick % 15 == 0 { r * 0.865 } else if major { r * 0.88 } else { r * 0.91 };
        let w = if tick % 15 == 0 { (d * 0.022).clamp(1.3, 2.2) } else if major { (d * 0.016).clamp(1.0, 1.6) } else { (d * 0.008).clamp(0.7, 1.0) };
        ticks = ticks.line([c + inner * ang.cos(), c + inner * ang.sin()], [c + r * 0.95 * ang.cos(), c + r * 0.95 * ang.sin()], w, LineCap::Round, if major { tmj } else { tmn });
    }
    let mut face = el().size(d, d).absolute(0.0, 0.0).a11y_hidden()
        .child(el().key(format!("{key}-dial")).absolute(c - r, c - r).size(r * 2.0, r * 2.0).radius(r).fill(df).border(1.1, dr).pixel_snap(false).a11y_hidden())
        .child(canvas(ticks).key(format!("{key}-ticks")).size(d, d).absolute(0.0, 0.0).pixel_snap(false).a11y_hidden());
    if d >= 74.0 {
        let (nr, nf) = (r * 0.65, (d * 0.112).clamp(10.0, 13.5));
        let bs = (nf * 1.65).ceil();
        for num in 1u8..=12 {
            let ang = (f32::from(num) / 12.0) * TAU - std::f32::consts::FRAC_PI_2;
            face = face.child(col().key(format!("{key}-chrome-num-{num}")).absolute(c + nr * ang.cos() - bs * 0.5, c + nr * ang.sin() - bs * 0.5).size(bs, bs).center().a11y_hidden()
                .child(text(num.to_string()).font(TextStyle::new(nf, 650.0).features("'tnum' 1")).color(nc)));
        }
    }
    face
}

fn resolve_clock_angles(spec: &AnalogClockSpec<'_>) -> (f32, f32, f32) {
    if spec.live && let Some(sod) = spec.live_secs_of_day.filter(|v| v.is_finite()) {
        let sec = sod.rem_euclid(60.0) as f32;
        return ((sod.rem_euclid(43200.0) / 3600.0) as f32, (sod / 60.0).rem_euclid(60.0) as f32, if spec.sweep_seconds { sec } else { sec.floor() });
    }
    let (sf, mf) = (f32::from(spec.second % 60), f32::from(spec.minute % 60));
    let mf = mf + sf / 60.0;
    (f32::from(spec.hour % 12) + mf / 60.0, mf, sf)
}

fn catmull_rom_subdivide(pts: &[[f32; 2]], min_y: f32, max_y: f32) -> Vec<[f32; 2]> {
    if pts.len() < 3 { return pts.to_vec(); }
    let (steps, n) = (4usize, pts.len());
    let mut out = Vec::with_capacity((n - 1) * steps + 1);
    for i in 0..(n - 1) {
        let (p0, p1, p2, p3) = (pts[i.saturating_sub(1)], pts[i], pts[i + 1], pts[(i + 2).min(n - 1)]);
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * ((2.0 * b) + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3);
            out.push([f(p0[0], p1[0], p2[0], p3[0]), f(p0[1], p1[1], p2[1], p3[1]).clamp(min_y, max_y)]);
        }
    }
    if let Some(&last) = pts.last() { out.push(last); }
    out
}

fn circle_closed_points(cx: f32, cy: f32, r: f32, steps: usize) -> Vec<[f32; 2]> {
    let n = steps.max(8);
    (0..n).map(|i| { let a = -std::f32::consts::FRAC_PI_2 + TAU * (i as f32 / n as f32); [cx + r * a.cos(), cy + r * a.sin()] }).collect()
}

fn circle_arc_points(cx: f32, cy: f32, r: f32, fraction: f32, base_steps: usize) -> Vec<[f32; 2]> {
    let clamped = fraction.clamp(0.0, 1.0);
    let steps = ((clamped * base_steps as f32).ceil() as usize).max(6);
    let sweep = clamped * TAU;
    (0..=steps).map(|i| { let a = -std::f32::consts::FRAC_PI_2 + sweep * (i as f32 / steps as f32); [cx + r * a.cos(), cy + r * a.sin()] }).collect()
}

#[inline]
fn scale_alpha(c: Color, factor: f32) -> Color { c.alpha((c.a * factor).clamp(0.0, 1.0)) }
