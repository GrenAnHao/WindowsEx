//! Monthly calendar grid and Apple Weather gradient temperature range bar primitives.

use rune::{Color, El, TextStyle, col, el, row, text};
use shell_widget_ir::WidgetRenderMode;

use crate::colors::{widget_calendar_colors, widget_card_rim_color, widget_temp_bar_colors};
use crate::i18n::UiLocale;

use super::mode_color::{ResolvedWidgetPalette, ensure_min_contrast_color};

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
    let aod_scale = |c: Color| {
        if palette.aod_dim_alpha < 0.999 {
            c.alpha((c.a * palette.aod_dim_alpha).clamp(0.0, 1.0))
        } else {
            c
        }
    };
    let fix = |c: Color| aod_scale(ensure_min_contrast_color(c, palette.effective_bg_rgb, dark));
    let (today_circle, today_text, weekend_fg, sun_hdr_fg, day_fg) = (
        aod_scale(today_circle),
        aod_scale(today_text),
        fix(weekend_fg),
        fix(sun_hdr_fg),
        fix(day_fg),
    );
    let weekday_headers = if locale.is_chinese() { WEEKDAY_HEADERS_ZH } else { WEEKDAY_HEADERS_EN };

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
    grid = if in_row { grid.grow(1.0).min_w(0.0) } else { grid.w_full() };

    for wk in 0..weeks {
        let mut r = row().key(format!("{key}-wk-{wk}")).w_full().h(cell_h).gap(2.0);
        for dow in 0..7 {
            let slot = wk * 7 + dow;
            let cell = if slot >= first_wd && (slot - first_wd) < dim {
                let day_num = (slot - first_wd + 1) as u8;
                let is_today = day_num == spec.today;
                let num_col = if is_today {
                    today_text
                } else if dow == 0 || dow == 6 {
                    weekend_fg
                } else {
                    day_fg
                };
                let label_el = text(day_num.to_string())
                    .key(format!("{key}-chrome-d-{day_num}"))
                    .font(TextStyle::new(font_sz, if is_today { 700.0 } else { 500.0 }).features("'tnum' 1"))
                    .color(num_col);
                let inner = if is_today {
                    col()
                        .size(dot_sz, dot_sz)
                        .radius(dot_sz * 0.5)
                        .fill(today_circle)
                        .center()
                        .child(label_el)
                } else {
                    col().grow(1.0).h(cell_h).center().child(label_el)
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
    let lo = if low_01.is_finite() { low_01.clamp(0.0, 0.92) } else { 0.15 };
    let hi = if high_01.is_finite() { high_01.clamp(lo + 0.08, 1.0) } else { (lo + 0.4).min(1.0) };
    let color_at = |t: f32| {
        if t < 0.5 { lerp_temp_color(cool, mid, t * 2.0) } else { lerp_temp_color(mid, warm, (t - 0.5) * 2.0) }
    };
    let (c0, cm, c1) = (color_at(lo), color_at((lo + hi) * 0.5), color_at(hi));

    let mut track = row().w_full().h(5.0).mt(1.5).radius(2.5).fill(track_bg).pixel_snap(false);
    if lo > 0.001 {
        track = track.child(el().h(5.0).grow(lo));
    }
    track = track.child(
        el()
            .h(5.0)
            .grow(hi - lo)
            .min_w(5.0)
            .radius(2.5)
            .fill(cm)
            .linear_gradient(std::f32::consts::FRAC_PI_2, [(0.0, c0), (0.5, cm), (1.0, c1)]),
    );
    if 1.0 - hi > 0.001 {
        track = track.child(el().h(5.0).grow(1.0 - hi));
    }

    let mut root = el().key(key).grow(1.0).min_w(72.0).h(8.0).a11y_hidden().child(track);
    if let Some(cur) = current_01.filter(|v| v.is_finite()) {
        let c = cur.clamp(lo, hi).clamp(0.0, 1.0);
        let mut overlay = row().absolute(0.0, 0.0).w_full().h(8.0).items_center().pixel_snap(false);
        if c > 0.001 {
            overlay = overlay.child(el().h(8.0).grow(c));
        }
        let ring_bg = widget_card_rim_color(false, false, true).alpha(0.28);
        overlay = overlay.child(
            el()
                .size(7.0, 7.0)
                .shrink_by(0.0)
                .radius(3.5)
                .fill(ring_bg)
                .center()
                .child(el().size(5.0, 5.0).radius(2.5).fill(dot_col)),
        );
        if 1.0 - c > 0.001 {
            overlay = overlay.child(el().h(8.0).grow(1.0 - c));
        }
        root = root.child(overlay);
    }
    root
}

fn lerp_temp_color(a: Color, b: Color, t: f32) -> Color {
    let f = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    Color {
        r: a.r + (b.r - a.r) * f,
        g: a.g + (b.g - a.g) * f,
        b: a.b + (b.b - a.b) * f,
        a: a.a + (b.a - a.a) * f,
    }
}
