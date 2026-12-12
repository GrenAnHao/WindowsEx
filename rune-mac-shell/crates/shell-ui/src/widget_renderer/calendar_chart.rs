//! Monthly calendar grid and Apple Weather gradient temperature range bar primitives.

use rune::{Color, El, LineCap, Shape, TextStyle, canvas, col, row, text};
use shell_widget_ir::WidgetRenderMode;

use crate::colors::{widget_calendar_colors, widget_temp_bar_colors};
use crate::i18n::UiLocale;

use super::mode_color::ResolvedWidgetPalette;

pub(super) struct CalendarGridSpec {
    pub year: u16,
    pub month: u8,
    pub today: u8,
    pub first_weekday_sun0: u8,
    pub days_in_month: u8,
    pub compact: bool,
}

const WEEKDAY_HEADERS_ZH: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];
const WEEKDAY_HEADERS_EN: [&str; 7] = ["S", "M", "T", "W", "T", "F", "S"];

pub(super) fn render_calendar_grid(
    key: &str,
    spec: CalendarGridSpec,
    palette: &ResolvedWidgetPalette,
    dark: bool,
    in_row: bool,
    locale: UiLocale,
) -> El {
    let is_monochrome = matches!(
        palette.mode,
        WidgetRenderMode::Vibrant | WidgetRenderMode::Clear
    );
    let (today_circle, today_text, weekend_fg, sun_hdr_fg, day_fg) =
        widget_calendar_colors(dark, palette.dark_text_polarity, is_monochrome);
    let weekday_headers = if locale.is_chinese() {
        WEEKDAY_HEADERS_ZH
    } else {
        WEEKDAY_HEADERS_EN
    };

    let first_wd = usize::from(spec.first_weekday_sun0 % 7);
    let dim = usize::from(spec.days_in_month.clamp(28, 31));
    let weeks = (first_wd + dim).div_ceil(7).clamp(4, 6);

    let cell_h: f32 = if spec.compact {
        if weeks >= 6 { 17.0 } else { 19.0 }
    } else if weeks >= 6 {
        22.0
    } else {
        25.0
    };
    let row_gap = if spec.compact {
        if weeks >= 6 { 1.5 } else { 2.0 }
    } else {
        3.0
    };
    let font_sz = if spec.compact { 11.0 } else { 12.0 };
    let dot_sz = (cell_h - 1.0).max(16.0);

    let mut hdr = row().key(format!("{key}-hdr")).w_full().h(15.0).gap(2.0);
    for (col_idx, label) in weekday_headers.iter().enumerate() {
        let col_c = if col_idx == 0 { sun_hdr_fg } else { weekend_fg };
        hdr = hdr.child(
            col().grow(1.0).h(15.0).center().child(
                text(*label)
                    .key(format!("{key}-wd-{col_idx}"))
                    .font(TextStyle::new(11.0, 600.0))
                    .color(col_c),
            ),
        );
    }

    let mut grid = col()
        .key(key)
        .role("grid")
        .label(format!("{:04}-{:02}", spec.year, spec.month))
        .gap(row_gap)
        .child(hdr);
    grid = if in_row {
        grid.grow(1.0).min_w(0.0)
    } else {
        grid.w_full()
    };

    for wk in 0..weeks {
        let mut r = row().key(format!("{key}-wk-{wk}")).w_full().h(cell_h).gap(2.0);
        for dow in 0..7 {
            let slot = wk * 7 + dow;
            let cell = if slot >= first_wd && (slot - first_wd) < dim {
                let day_num = (slot - first_wd + 1) as u8;
                let is_today = day_num == spec.today;
                let is_weekend = dow == 0 || dow == 6;
                let num_col = if is_today {
                    today_text
                } else if is_weekend {
                    weekend_fg
                } else {
                    day_fg
                };
                let label_el = text(day_num.to_string())
                    .key(format!("{key}-chrome-d-{day_num}"))
                    .font(
                        TextStyle::new(font_sz, if is_today { 700.0 } else { 500.0 })
                            .features("'tnum' 1"),
                    )
                    .color(num_col);

                let inner = if is_today {
                    col()
                        .size(dot_sz, dot_sz)
                        .radius(dot_sz * 0.5)
                        .fill(today_circle)
                        .center()
                        .child(label_el)
                } else {
                    label_el
                };
                col().grow(1.0).h(cell_h).center().child(inner)
            } else {
                col().grow(1.0).h(cell_h)
            };
            r = r.child(cell);
        }
        grid = grid.child(r);
    }
    grid
}

pub(super) fn render_temp_range_bar(
    key: &str,
    low_01: f32,
    high_01: f32,
    current_01: Option<f32>,
    palette: &ResolvedWidgetPalette,
    dark: bool,
) -> El {
    let is_monochrome = matches!(
        palette.mode,
        WidgetRenderMode::Vibrant | WidgetRenderMode::Clear
    );
    let (track_bg, cool, mid, warm, dot_col) = widget_temp_bar_colors(is_monochrome, dark);
    let safe_low = if low_01.is_finite() { low_01 } else { 0.25 };
    let lo = safe_low.clamp(0.0, 0.96);
    let hi_floor = (lo + 0.04).min(1.0);
    let safe_high = if high_01.is_finite() {
        high_01
    } else {
        0.75_f32.max(hi_floor)
    };
    let hi = safe_high.clamp(hi_floor, 1.0);

    let vb_w = 100.0_f32;
    let vb_h = 8.0_f32;
    let y = 4.0_f32;
    let x_pad = 3.0_f32;
    let span_w = vb_w - x_pad * 2.0;

    let mut shape = Shape::new().view_box(vb_w, vb_h).line(
        [x_pad, y],
        [vb_w - x_pad, y],
        4.5,
        LineCap::Round,
        track_bg,
    );

    let segs = 6usize;
    let x0 = x_pad + lo * span_w;
    let x1 = x_pad + hi * span_w;
    for s in 0..segs {
        let t0 = s as f32 / segs as f32;
        let t1 = (s + 1) as f32 / segs as f32;
        let sx0 = x0 + (x1 - x0) * t0;
        let sx1 = x0 + (x1 - x0) * t1;
        let tm = (lo + (hi - lo) * ((t0 + t1) * 0.5)).clamp(0.0, 1.0);
        let seg_col = if tm < 0.5 {
            lerp_temp_color(cool, mid, tm * 2.0)
        } else {
            lerp_temp_color(mid, warm, (tm - 0.5) * 2.0)
        };
        shape = shape.line([sx0, y], [sx1, y], 4.5, LineCap::Round, seg_col);
    }

    if let Some(cur) = current_01.filter(|v| v.is_finite()) {
        let cx = x_pad + cur.clamp(lo, hi) * span_w;
        let pts = dot_circle_pts(cx, y, 2.8, 12);
        shape = shape.fill(pts, dot_col);
    }

    canvas(shape).key(key).grow(1.0).min_w(72.0).h(8.0).a11y_hidden()
}

fn lerp_temp_color(a: Color, b: Color, t: f32) -> Color {
    let f = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    Color {
        r: a.r + (b.r - a.r) * f,
        g: a.g + (b.g - a.g) * f,
        b: a.b + (b.b - a.b) * f,
        a: a.a + (b.a - a.a) * f,
    }
}

fn dot_circle_pts(cx: f32, cy: f32, r: f32, steps: usize) -> Vec<[f32; 2]> {
    (0..steps)
        .map(|i| {
            let ang = (i as f32 / steps as f32) * std::f32::consts::TAU;
            [cx + r * ang.cos(), cy + r * ang.sin()]
        })
        .collect()
}
