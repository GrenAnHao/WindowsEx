//! Animated Liquid Glass placeholder skeletons for unhydrated, loading, or resizing widgets.

use rune::{Color, El, LoopSpec, Transition, col, el, row};
use shell_widget_ir::WidgetSize;

use crate::colors::widget_skeleton_fill;

/// Returns `[0.45..=1.0]` shimmer opacity breathing smoothly at `now_s` (constant when `reduce_motion`).
pub fn skeleton_shimmer_alpha(now_s: f64, phase: f32, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return 0.78;
    }
    let s = ((now_s * 2.2) + f64::from(phase)).sin() * 0.5 + 0.5;
    (0.45 + 0.55 * s) as f32
}

/// Renders a widget-family shimmer skeleton preserving exact desktop card layout geometry while
/// Rune scripts warm up or re-evaluate across a size transition.
pub fn render_widget_skeleton_card(
    instance_id: u64,
    size: WidgetSize,
    widget_id: &str,
    dark: bool,
    reduce_motion: bool,
    _now_s: f64,
) -> El {
    let fill = widget_skeleton_fill(dark);
    let box_el = |suffix: &str, w: Option<f32>, h: f32, r: f32, step: usize| {
        skel_box(format!("w{instance_id}-sk-{suffix}"), fill, w, h, r, step, reduce_motion)
    };
    let spacer_el = || el().grow(1.0);

    let body = match widget_id {
        "clock_calendar" => render_clock_skeleton(&box_el, &spacer_el, size),
        "weather_air" => render_weather_skeleton(&box_el, &spacer_el, size),
        "batteries_devices" | "focus_pomodoro" => render_ring_skeleton(&box_el, &spacer_el, size),
        "reminders_tasks" | "shortcuts_quick" => render_list_skeleton(&box_el, &spacer_el, size),
        "system_pulse" | "stocks_crypto" => render_metrics_skeleton(&box_el, &spacer_el, size),
        _ => render_generic_skeleton(&box_el, &spacer_el, size),
    };

    col()
        .key(format!("w{instance_id}-skeleton-root"))
        .transition(Transition::none())
        .w_full()
        .h_full()
        .padding(size.inner_padding_dip())
        .a11y_hidden()
        .child(body)
}

/// Compact shimmer skeleton rendered inside Notification Center Accessory widget slots.
pub fn render_accessory_skeleton(instance_id: u64, size: WidgetSize, dark: bool) -> El {
    let fill = widget_skeleton_fill(dark);
    let root = col().key(format!("w{instance_id}-acc-skeleton")).transition(Transition::none()).w_full().h_full();
    match size {
        WidgetSize::AccCircular => root
            .center()
            .child(skel_box(format!("w{instance_id}-acc-sk-ring"), fill, Some(34.0), 34.0, 17.0, 0, true)),
        _ => root
            .justify_center()
            .gap(4.0)
            .child(skel_box(format!("w{instance_id}-acc-sk-top"), fill, Some(52.0), 10.0, 5.0, 0, true))
            .child(skel_box(format!("w{instance_id}-acc-sk-bot"), fill, None, 12.0, 6.0, 1, true)),
    }
}

fn skel_box(
    key: String,
    fill: Color,
    w_dip: Option<f32>,
    h_dip: f32,
    r_dip: f32,
    phase_idx: usize,
    reduce_motion: bool,
) -> El {
    let mut node = el()
        .key(key)
        .h(h_dip)
        .radius(r_dip)
        .continuous_corners()
        .fill(fill)
        .a11y_hidden();
    node = if let Some(w) = w_dip { node.w(w) } else { node.w_full() };
    if reduce_motion {
        node.opacity(0.78)
    } else {
        node.looping(LoopSpec::opacity(1.45, (phase_idx % 4) as f64 * 0.16, 0.45, 1.0))
    }
}

type BoxFn<'a> = &'a dyn Fn(&str, Option<f32>, f32, f32, usize) -> El;
type SpacerFn<'a> = &'a dyn Fn() -> El;

fn render_clock_skeleton(b: BoxFn<'_>, sp: SpacerFn<'_>, size: WidgetSize) -> El {
    let dot_grid = |grid: &mut El| {
        for r in 0..5 {
            let mut r_row = row().w_full().justify_between();
            for c in 0..7 {
                r_row = r_row.child(b(&format!("cell-{r}-{c}"), Some(14.0), 14.0, 7.0, r + c));
            }
            *grid = std::mem::replace(grid, col()).child(r_row);
        }
    };
    let mut g = col().w_full().grow(1.0).gap(6.0);
    dot_grid(&mut g);
    match size {
        WidgetSize::Small => col().w_full().h_full().center().child(b("dial", Some(122.0), 122.0, 61.0, 0)),
        WidgetSize::Medium => {
            let left = col().w(86.0).h_full().gap(6.0)
                .child(b("wd", Some(40.0), 12.0, 6.0, 0))
                .child(b("day", Some(56.0), 36.0, 10.0, 1))
                .child(b("tm", Some(72.0), 12.0, 6.0, 2))
                .child(sp())
                .child(b("ev", Some(82.0), 12.0, 6.0, 3));
            let right = col().grow(1.0).min_w(0.0).h_full().gap(7.0)
                .child(b("mo", Some(64.0), 11.0, 5.5, 0))
                .child(g);
            row().w_full().h_full().gap(14.0).child(left).child(right)
        }
        _ => {
            let top = row().w_full().gap(14.0).items_center()
                .child(b("dial", Some(72.0), 72.0, 36.0, 0))
                .child(col().grow(1.0).gap(8.0)
                    .child(b("wd", Some(70.0), 14.0, 7.0, 1))
                    .child(b("tm", Some(120.0), 26.0, 8.0, 2))
                    .child(b("ev", Some(96.0), 12.0, 6.0, 3)));
            col().w_full().h_full().gap(14.0).child(top).child(g)
        }
    }
}

fn render_weather_skeleton(b: BoxFn<'_>, sp: SpacerFn<'_>, size: WidgetSize) -> El {
    let top_bar = row().w_full().justify_between().items_center()
        .child(b("city", Some(64.0), 14.0, 7.0, 0))
        .child(b("ico", Some(22.0), 22.0, 11.0, 1));
    let mut hourly = row().w_full().gap(8.0);
    for i in 0..6 {
        hourly = hourly.child(
            col().grow(1.0).min_w(0.0).items_center().gap(5.0)
                .child(b(&format!("ht-{i}"), Some(26.0), 10.0, 5.0, i))
                .child(b(&format!("hi-{i}"), Some(16.0), 16.0, 8.0, i + 1))
                .child(b(&format!("hv-{i}"), Some(24.0), 11.0, 5.5, i + 2)),
        );
    }
    match size {
        WidgetSize::Small => col().w_full().h_full().gap(8.0)
            .child(top_bar).child(b("temp", Some(72.0), 34.0, 10.0, 1)).child(sp())
            .child(b("cond", Some(82.0), 12.0, 6.0, 2)).child(b("hilo", Some(98.0), 11.0, 5.5, 3)),
        WidgetSize::Medium => col().w_full().h_full().gap(10.0)
            .child(row().w_full().justify_between().items_center()
                .child(col().gap(6.0).child(b("city", Some(78.0), 14.0, 7.0, 0)).child(b("temp", Some(72.0), 32.0, 10.0, 1)))
                .child(col().items_end().gap(6.0).child(b("ico", Some(24.0), 24.0, 12.0, 1)).child(b("cond", Some(68.0), 12.0, 6.0, 2)).child(b("hilo", Some(88.0), 11.0, 5.5, 3))))
            .child(sp()).child(hourly),
        _ => {
            let mut root = col().w_full().h_full().gap(10.0)
                .child(top_bar).child(b("temp", Some(88.0), 36.0, 10.0, 1)).child(hourly).child(sp());
            for d in 0..5 {
                root = root.child(row().w_full().items_center().gap(10.0)
                    .child(b(&format!("dd-{d}"), Some(34.0), 12.0, 6.0, d))
                    .child(b(&format!("di-{d}"), Some(16.0), 16.0, 8.0, d + 1))
                    .child(b(&format!("dbar-{d}"), None, 10.0, 5.0, d + 2)));
            }
            root
        }
    }
}

fn render_ring_skeleton(b: BoxFn<'_>, sp: SpacerFn<'_>, size: WidgetSize) -> El {
    match size {
        WidgetSize::Small => col().w_full().h_full().items_center().child(sp()).child(b("ring", Some(78.0), 78.0, 39.0, 0)).child(sp()).child(b("sub", Some(88.0), 14.0, 7.0, 2)),
        WidgetSize::Medium => row().w_full().h_full().items_center().gap(14.0)
            .child(b("ring", Some(86.0), 86.0, 43.0, 0))
            .child(col().grow(1.0).min_w(0.0).gap(8.0).child(b("t1", Some(110.0), 14.0, 7.0, 1)).child(b("t2", Some(84.0), 12.0, 6.0, 2)).child(b("btn", None, 28.0, 14.0, 3))),
        _ => col().w_full().h_full().gap(12.0).child(b("hdr", Some(128.0), 16.0, 8.0, 0)).child(sp())
            .child(row().w_full().justify_between().child(b("r0", Some(84.0), 84.0, 42.0, 1)).child(b("r1", Some(84.0), 84.0, 42.0, 2)).child(b("r2", Some(84.0), 84.0, 42.0, 3)))
            .child(sp()).child(b("foot", None, 44.0, 12.0, 1)),
    }
}

fn render_list_skeleton(b: BoxFn<'_>, sp: SpacerFn<'_>, size: WidgetSize) -> El {
    let rows_count = if matches!(size, WidgetSize::Small | WidgetSize::Medium) { 3 } else { 6 };
    let mut root = col().w_full().h_full().gap(10.0)
        .child(row().w_full().justify_between().child(b("title", Some(88.0), 16.0, 8.0, 0)).child(b("badge", Some(28.0), 16.0, 8.0, 1)));
    for i in 0..rows_count {
        root = root.child(row().w_full().items_center().gap(8.0)
            .child(b(&format!("chk-{i}"), Some(18.0), 18.0, 9.0, i))
            .child(b(&format!("ln-{i}"), None, 14.0, 7.0, i + 1)));
    }
    root.child(sp())
}

fn render_metrics_skeleton(b: BoxFn<'_>, sp: SpacerFn<'_>, size: WidgetSize) -> El {
    match size {
        WidgetSize::Small => col().w_full().h_full().gap(10.0).child(b("hdr", Some(78.0), 14.0, 7.0, 0)).child(sp())
            .child(b("b1", None, 18.0, 9.0, 1)).child(b("b2", None, 18.0, 9.0, 2)).child(b("b3", None, 18.0, 9.0, 3)),
        WidgetSize::Medium => col().w_full().h_full().gap(10.0).child(b("hdr", Some(120.0), 14.0, 7.0, 0))
            .child(row().w_full().gap(8.0).child(b("p1", None, 40.0, 10.0, 1).grow(1.0)).child(b("p2", None, 40.0, 10.0, 2).grow(1.0)).child(b("p3", None, 40.0, 10.0, 3).grow(1.0)))
            .child(sp()).child(b("chart", None, 44.0, 10.0, 2)),
        _ => col().w_full().h_full().gap(12.0).child(b("hdr", Some(140.0), 16.0, 8.0, 0))
            .child(row().w_full().justify_between().child(b("c1", Some(78.0), 78.0, 39.0, 1)).child(b("c2", Some(78.0), 78.0, 39.0, 2)).child(b("c3", Some(78.0), 78.0, 39.0, 3)))
            .child(b("chart", None, 96.0, 12.0, 1)).child(sp()).child(b("foot", None, 52.0, 12.0, 2)),
    }
}

fn render_generic_skeleton(b: BoxFn<'_>, sp: SpacerFn<'_>, size: WidgetSize) -> El {
    let hero_h = match size { WidgetSize::Small => 44.0, WidgetSize::Medium => 56.0, _ => 112.0 };
    col().w_full().h_full().gap(10.0)
        .child(row().w_full().gap(10.0).items_center().child(b("ico", Some(36.0), 36.0, 10.0, 0))
            .child(col().grow(1.0).gap(6.0).child(b("h1", Some(88.0), 13.0, 6.5, 1)).child(b("h2", Some(62.0), 11.0, 5.5, 2))))
        .child(b("hero", None, hero_h, 12.0, 1)).child(sp()).child(b("bar", None, 22.0, 11.0, 3))
}
