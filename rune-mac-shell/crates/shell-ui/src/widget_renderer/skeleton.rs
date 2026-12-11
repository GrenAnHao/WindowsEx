//! Animated Apple HIG skeleton placeholders for desktop widgets and Notification Center
//! accessories during cold start, size switching, gallery insertion, or live SWR network fetches.

use rune::{Color, El, col, el, row};
use shell_widget_ir::WidgetSize;

use crate::colors::widget_skeleton_fill;

/// Returns `[0.45..=1.0]` shimmer opacity breathing smoothly at `now_s` (constant when `reduce_motion`).
pub fn skeleton_shimmer_alpha(now_s: f64, phase: f32, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return 0.78;
    }
    let wave = ((now_s * std::f64::consts::TAU / 1.45) - f64::from(phase)).sin() as f32;
    0.45 + 0.55 * (0.5 + 0.5 * wave)
}

/// Renders a geometry-matched skeleton screen for a desktop card while real data or a resized tree loads.
pub fn render_widget_skeleton_card(
    instance_id: u64,
    size: WidgetSize,
    widget_id: &str,
    dark: bool,
    reduce_motion: bool,
    now_s: f64,
) -> El {
    let fill = widget_skeleton_fill(dark);
    let pad = size.inner_padding_dip();
    let a0 = skeleton_shimmer_alpha(now_s, 0.0, reduce_motion);
    let a1 = skeleton_shimmer_alpha(now_s, 0.35, reduce_motion);
    let a2 = skeleton_shimmer_alpha(now_s, 0.70, reduce_motion);
    let a3 = skeleton_shimmer_alpha(now_s, 1.05, reduce_motion);

    let body = match widget_id {
        "clock_calendar" => render_clock_skeleton(instance_id, size, fill, [a0, a1, a2, a3]),
        "weather_air" => render_weather_skeleton(instance_id, size, fill, [a0, a1, a2, a3]),
        "batteries_devices" | "focus_pomodoro" => {
            render_ring_skeleton(instance_id, size, fill, [a0, a1, a2, a3])
        }
        "reminders_tasks" | "shortcuts_quick" => {
            render_list_skeleton(instance_id, size, fill, [a0, a1, a2, a3])
        }
        "system_pulse" | "stocks_crypto" => {
            render_metrics_skeleton(instance_id, size, fill, [a0, a1, a2, a3])
        }
        _ => render_generic_skeleton(instance_id, size, fill, [a0, a1, a2, a3]),
    };

    col()
        .key(format!("w{instance_id}-skeleton-root"))
        .w_full()
        .h_full()
        .padding(pad)
        .child(body)
}

/// Renders a compact skeleton placeholder for a Notification Center accessory widget tile.
pub fn render_accessory_skeleton(instance_id: u64, size: WidgetSize, dark: bool) -> El {
    let fill = widget_skeleton_fill(dark);
    match size {
        WidgetSize::AccCircular => col()
            .key(format!("w{instance_id}-acc-skeleton"))
            .w_full()
            .h_full()
            .center()
            .child(skel_box(
                format!("w{instance_id}-acc-sk-ring"),
                fill,
                Some(34.0),
                34.0,
                17.0,
                0.78,
            )),
        _ => col()
            .key(format!("w{instance_id}-acc-skeleton"))
            .w_full()
            .h_full()
            .padding(10.0)
            .justify_center()
            .gap(6.0)
            .child(skel_box(
                format!("w{instance_id}-acc-sk-top"),
                fill,
                Some(52.0),
                11.0,
                5.5,
                0.85,
            ))
            .child(skel_box(
                format!("w{instance_id}-acc-sk-bot"),
                fill,
                None,
                14.0,
                7.0,
                0.65,
            )),
    }
}

fn skel_box(key: String, fill: Color, w_dip: Option<f32>, h_dip: f32, r_dip: f32, alpha: f32) -> El {
    let mut node = el()
        .key(key)
        .h(h_dip)
        .radius(r_dip)
        .continuous_corners()
        .fill(fill)
        .opacity(alpha)
        .a11y_hidden();
    if let Some(w) = w_dip {
        node = node.w(w);
    } else {
        node = node.w_full();
    }
    node
}

fn skel_spacer() -> El {
    el().grow(1.0).min_h(4.0).a11y_hidden()
}

fn render_clock_skeleton(id: u64, size: WidgetSize, fill: Color, a: [f32; 4]) -> El {
    match size {
        WidgetSize::Small => col().w_full().h_full().center().child(skel_box(
            format!("w{id}-sk-dial"),
            fill,
            Some(122.0),
            122.0,
            61.0,
            a[0],
        )),
        WidgetSize::Medium => {
            let left = col()
                .w(86.0)
                .h_full()
                .gap(8.0)
                .child(skel_box(format!("w{id}-sk-wd"), fill, Some(40.0), 12.0, 6.0, a[0]))
                .child(skel_box(format!("w{id}-sk-day"), fill, Some(56.0), 36.0, 10.0, a[1]))
                .child(skel_box(format!("w{id}-sk-tm"), fill, Some(72.0), 12.0, 6.0, a[2]))
                .child(skel_spacer())
                .child(skel_box(format!("w{id}-sk-ev"), fill, Some(78.0), 16.0, 8.0, a[3]));
            let right = col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .gap(7.0)
                .child(skel_box(format!("w{id}-sk-mo"), fill, Some(64.0), 11.0, 5.5, a[0]))
                .child(render_dot_grid(id, fill, a));
            row().w_full().h_full().gap(14.0).child(left).child(right)
        }
        _ => {
            let top = row()
                .w_full()
                .gap(14.0)
                .items_center()
                .child(skel_box(format!("w{id}-sk-dial"), fill, Some(72.0), 72.0, 36.0, a[0]))
                .child(
                    col()
                        .grow(1.0)
                        .gap(8.0)
                        .child(skel_box(format!("w{id}-sk-wd"), fill, Some(70.0), 14.0, 7.0, a[1]))
                        .child(skel_box(format!("w{id}-sk-tm"), fill, Some(120.0), 26.0, 8.0, a[2]))
                        .child(skel_box(format!("w{id}-sk-ev"), fill, Some(96.0), 12.0, 6.0, a[3])),
                );
            col()
                .w_full()
                .h_full()
                .gap(14.0)
                .child(top)
                .child(render_dot_grid(id, fill, a))
        }
    }
}

fn render_dot_grid(id: u64, fill: Color, a: [f32; 4]) -> El {
    let mut grid = col().w_full().grow(1.0).gap(6.0);
    for r in 0..5 {
        let mut r_row = row().w_full().justify_between();
        for c in 0..7 {
            let alpha = a[(r + c) % 4];
            r_row = r_row.child(skel_box(
                format!("w{id}-sk-cell-{r}-{c}"),
                fill,
                Some(14.0),
                14.0,
                7.0,
                alpha,
            ));
        }
        grid = grid.child(r_row);
    }
    grid
}

fn render_weather_skeleton(id: u64, size: WidgetSize, fill: Color, a: [f32; 4]) -> El {
    let top_bar = row()
        .w_full()
        .justify_between()
        .items_center()
        .child(skel_box(format!("w{id}-sk-city"), fill, Some(64.0), 14.0, 7.0, a[0]))
        .child(skel_box(format!("w{id}-sk-ico"), fill, Some(22.0), 22.0, 11.0, a[1]));
    let hourly = {
        let mut hr = row().w_full().gap(8.0);
        for i in 0..6 {
            hr = hr.child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .items_center()
                    .gap(5.0)
                    .child(skel_box(format!("w{id}-sk-ht-{i}"), fill, Some(26.0), 10.0, 5.0, a[i % 4]))
                    .child(skel_box(format!("w{id}-sk-hi-{i}"), fill, Some(16.0), 16.0, 8.0, a[(i + 1) % 4]))
                    .child(skel_box(format!("w{id}-sk-hv-{i}"), fill, Some(24.0), 11.0, 5.5, a[(i + 2) % 4])),
            );
        }
        hr
    };
    match size {
        WidgetSize::Small => col()
            .w_full()
            .h_full()
            .gap(8.0)
            .child(top_bar)
            .child(skel_box(format!("w{id}-sk-temp"), fill, Some(72.0), 34.0, 10.0, a[1]))
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-cond"), fill, Some(82.0), 12.0, 6.0, a[2]))
            .child(skel_box(format!("w{id}-sk-hilo"), fill, Some(98.0), 11.0, 5.5, a[3])),
        WidgetSize::Medium => col()
            .w_full()
            .h_full()
            .gap(10.0)
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        col()
                            .gap(6.0)
                            .child(skel_box(format!("w{id}-sk-city"), fill, Some(78.0), 14.0, 7.0, a[0]))
                            .child(skel_box(format!("w{id}-sk-temp"), fill, Some(72.0), 32.0, 10.0, a[1])),
                    )
                    .child(
                        col()
                            .items_end()
                            .gap(6.0)
                            .child(skel_box(format!("w{id}-sk-ico"), fill, Some(24.0), 24.0, 12.0, a[1]))
                            .child(skel_box(format!("w{id}-sk-cond"), fill, Some(68.0), 12.0, 6.0, a[2]))
                            .child(skel_box(format!("w{id}-sk-hilo"), fill, Some(88.0), 11.0, 5.5, a[3])),
                    ),
            )
            .child(skel_spacer())
            .child(hourly),
        _ => {
            let mut root = col()
                .w_full()
                .h_full()
                .gap(10.0)
                .child(top_bar)
                .child(skel_box(format!("w{id}-sk-temp"), fill, Some(88.0), 36.0, 10.0, a[1]))
                .child(hourly)
                .child(skel_spacer());
            for d in 0..5 {
                let da = a[d % 4];
                root = root.child(
                    row()
                        .w_full()
                        .items_center()
                        .gap(10.0)
                        .child(skel_box(format!("w{id}-sk-dd-{d}"), fill, Some(34.0), 12.0, 6.0, da))
                        .child(skel_box(format!("w{id}-sk-di-{d}"), fill, Some(16.0), 16.0, 8.0, a[(d + 1) % 4]))
                        .child(skel_box(format!("w{id}-sk-dbar-{d}"), fill, None, 10.0, 5.0, a[(d + 2) % 4])),
                );
            }
            root
        }
    }
}

fn render_ring_skeleton(id: u64, size: WidgetSize, fill: Color, a: [f32; 4]) -> El {
    match size {
        WidgetSize::Small => col()
            .w_full()
            .h_full()
            .items_center()
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-ring"), fill, Some(78.0), 78.0, 39.0, a[0]))
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-sub"), fill, Some(88.0), 14.0, 7.0, a[2])),
        WidgetSize::Medium => row()
            .w_full()
            .h_full()
            .items_center()
            .gap(14.0)
            .child(skel_box(format!("w{id}-sk-ring"), fill, Some(86.0), 86.0, 43.0, a[0]))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(8.0)
                    .child(skel_box(format!("w{id}-sk-t1"), fill, Some(110.0), 14.0, 7.0, a[1]))
                    .child(skel_box(format!("w{id}-sk-t2"), fill, Some(84.0), 12.0, 6.0, a[2]))
                    .child(skel_box(format!("w{id}-sk-btn"), fill, None, 28.0, 14.0, a[3])),
            ),
        _ => col()
            .w_full()
            .h_full()
            .gap(12.0)
            .child(skel_box(format!("w{id}-sk-hdr"), fill, Some(128.0), 16.0, 8.0, a[0]))
            .child(skel_spacer())
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(skel_box(format!("w{id}-sk-r0"), fill, Some(84.0), 84.0, 42.0, a[1]))
                    .child(skel_box(format!("w{id}-sk-r1"), fill, Some(84.0), 84.0, 42.0, a[2]))
                    .child(skel_box(format!("w{id}-sk-r2"), fill, Some(84.0), 84.0, 42.0, a[3])),
            )
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-foot"), fill, None, 44.0, 12.0, a[1])),
    }
}

fn render_list_skeleton(id: u64, size: WidgetSize, fill: Color, a: [f32; 4]) -> El {
    let rows_count = match size {
        WidgetSize::Small => 3,
        WidgetSize::Medium => 3,
        _ => 6,
    };
    let mut root = col()
        .w_full()
        .h_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .child(skel_box(format!("w{id}-sk-title"), fill, Some(88.0), 16.0, 8.0, a[0]))
                .child(skel_box(format!("w{id}-sk-badge"), fill, Some(28.0), 16.0, 8.0, a[1])),
        );
    for i in 0..rows_count {
        root = root.child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(skel_box(format!("w{id}-sk-chk-{i}"), fill, Some(18.0), 18.0, 9.0, a[i % 4]))
                .child(skel_box(format!("w{id}-sk-ln-{i}"), fill, None, 14.0, 7.0, a[(i + 1) % 4])),
        );
    }
    root.child(skel_spacer())
}

fn render_metrics_skeleton(id: u64, size: WidgetSize, fill: Color, a: [f32; 4]) -> El {
    match size {
        WidgetSize::Small => col()
            .w_full()
            .h_full()
            .gap(10.0)
            .child(skel_box(format!("w{id}-sk-hdr"), fill, Some(78.0), 14.0, 7.0, a[0]))
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-b1"), fill, None, 18.0, 9.0, a[1]))
            .child(skel_box(format!("w{id}-sk-b2"), fill, None, 18.0, 9.0, a[2]))
            .child(skel_box(format!("w{id}-sk-b3"), fill, None, 18.0, 9.0, a[3])),
        WidgetSize::Medium => col()
            .w_full()
            .h_full()
            .gap(10.0)
            .child(skel_box(format!("w{id}-sk-hdr"), fill, Some(120.0), 14.0, 7.0, a[0]))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(skel_box(format!("w{id}-sk-p1"), fill, None, 40.0, 10.0, a[1]).grow(1.0))
                    .child(skel_box(format!("w{id}-sk-p2"), fill, None, 40.0, 10.0, a[2]).grow(1.0))
                    .child(skel_box(format!("w{id}-sk-p3"), fill, None, 40.0, 10.0, a[3]).grow(1.0)),
            )
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-chart"), fill, None, 44.0, 10.0, a[2])),
        _ => col()
            .w_full()
            .h_full()
            .gap(12.0)
            .child(skel_box(format!("w{id}-sk-hdr"), fill, Some(140.0), 16.0, 8.0, a[0]))
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .child(skel_box(format!("w{id}-sk-c1"), fill, Some(78.0), 78.0, 39.0, a[1]))
                    .child(skel_box(format!("w{id}-sk-c2"), fill, Some(78.0), 78.0, 39.0, a[2]))
                    .child(skel_box(format!("w{id}-sk-c3"), fill, Some(78.0), 78.0, 39.0, a[3])),
            )
            .child(skel_box(format!("w{id}-sk-chart"), fill, None, 96.0, 12.0, a[1]))
            .child(skel_spacer())
            .child(skel_box(format!("w{id}-sk-foot"), fill, None, 52.0, 12.0, a[2])),
    }
}

fn render_generic_skeleton(id: u64, size: WidgetSize, fill: Color, a: [f32; 4]) -> El {
    let hero_h = match size {
        WidgetSize::Small => 44.0,
        WidgetSize::Medium => 56.0,
        _ => 112.0,
    };
    col()
        .w_full()
        .h_full()
        .gap(10.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(skel_box(format!("w{id}-sk-ico"), fill, Some(36.0), 36.0, 10.0, a[0]))
                .child(
                    col()
                        .grow(1.0)
                        .gap(6.0)
                        .child(skel_box(format!("w{id}-sk-h1"), fill, Some(88.0), 13.0, 6.5, a[1]))
                        .child(skel_box(format!("w{id}-sk-h2"), fill, Some(62.0), 11.0, 5.5, a[2])),
                ),
        )
        .child(skel_box(format!("w{id}-sk-hero"), fill, None, hero_h, 12.0, a[1]))
        .child(skel_spacer())
        .child(skel_box(format!("w{id}-sk-bar"), fill, None, 22.0, 11.0, a[3]))
}
