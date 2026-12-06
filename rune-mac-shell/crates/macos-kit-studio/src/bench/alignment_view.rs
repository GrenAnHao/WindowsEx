use macos_kit::controls::{BadgeStyle, MacBadge, MacButton, MacSegmentedControl, MacSlider, SegmentedStyle};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::typography::{MacTextRole, MacTextStyleExt, MacTypography};
use macos_kit::{ControlSize, MacTheme};
use rune::{Color, El, Tx, col, el, row, text};

use crate::state::{CompareMode, StudioState};

use super::pixel_diff::{compute_pixel_diff, lookup_cached_pixel_diff};
use super::reference::load_figma_reference;
use super::specimens::build_specimen;
use super::types::{BenchKind, DiffAsset, RefAsset};

fn framed_board(label: &str, size: (f32, f32), dark: bool, content: El) -> El {
    let border = if dark {
        Color::WHITE.alpha(0.14)
    } else {
        Color::BLACK.alpha(0.12)
    };
    let hdr_fg = if dark {
        Color::WHITE.alpha(0.76)
    } else {
        Color::BLACK.alpha(0.72)
    };
    col()
        .gap(6.0)
        .items_start()
        .child(
            text(label)
                .font(MacTypography::single_line(MacTextRole::Caption1, true))
                .color(hdr_fg),
        )
        .child(
            el().size(size.0, size.1)
                .radius(10.0)
                .clip_rounded(10.0)
                .border(1.0, border)
                .child(content),
        )
}

fn metric_row_el(
    label: &str,
    value: String,
    value_color: Color,
    theme: &MacTheme,
    divider: Color,
) -> El {
    let palette = theme.palette();
    row()
        .w_full()
        .justify_between()
        .center_y()
        .py(6.0)
        .border_sides([0.0, 0.0, theme.hairline_dip(), 0.0], divider)
        .child(
            text(label)
                .font(MacTypography::single_line(MacTextRole::Caption1, false))
                .color(palette.label_secondary),
        )
        .child(
            text(value)
                .font(MacTypography::single_line(MacTextRole::Subheadline, true).tabular_nums())
                .color(value_color),
        )
}

fn build_metrics_pass_body(d: DiffAsset, theme: &MacTheme, divider: Color) -> El {
    let palette = theme.palette();
    let s = d.stats;
    let mae_ok = s.mae_lsb < 4.0;
    let status_color = if mae_ok {
        srgb_rgba(48, 209, 88, 1.0)
    } else if s.mae_lsb <= 8.0 {
        srgb_rgba(255, 159, 10, 1.0)
    } else {
        srgb_rgba(255, 69, 58, 1.0)
    };
    col()
        .w_full()
        .gap(2.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .pb(6.0)
                .child(
                    text(theme.tr("Live Pixel Audit", "实时定量对账指标"))
                        .font(MacTypography::single_line(MacTextRole::Headline, false))
                        .color(palette.label_primary),
                )
                .child(
                    MacBadge::new(if mae_ok {
                        theme.tr("PASS < 4 LSB", "达标 < 4 LSB")
                    } else {
                        theme.tr("CHECK", "待校准")
                    })
                    .badge_style(if mae_ok {
                        BadgeStyle::Success
                    } else {
                        BadgeStyle::Warning
                    })
                    .build(theme),
                ),
        )
        .child(metric_row_el(
            "MAE",
            format!("{:.2} / 255", s.mae_lsb),
            status_color,
            theme,
            divider,
        ))
        .child(metric_row_el(
            "RMSE",
            format!("{:.2} LSB", s.rmse_lsb),
            palette.label_primary,
            theme,
            divider,
        ))
        .child(metric_row_el(
            theme.tr("> 2 LSB Diff", "> 2 LSB 差异占比"),
            format!("{:.2}%", s.over_2_lsb_pct),
            palette.label_primary,
            theme,
            divider,
        ))
        .child(metric_row_el(
            theme.tr("<= 8 LSB Match", "<= 8 LSB 吻合率"),
            format!("{:.1}%", s.within_8_pct),
            palette.label_primary,
            theme,
            divider,
        ))
        .child(metric_row_el(
            theme.tr("> 24 LSB Hot", "> 24 LSB 偏移占比"),
            format!("{:.2}%", s.hot_over_24_pct),
            palette.label_secondary,
            theme,
            divider,
        ))
        .child(metric_row_el(
            theme.tr("Peak Δ", "峰值差"),
            format!("{} LSB", s.max_diff),
            palette.label_secondary,
            theme,
            divider,
        ))
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .pt(6.0)
                .child(
                    text(theme.tr("Board Surface", "基准画板"))
                        .font(MacTypography::single_line(MacTextRole::Caption1, false))
                        .color(palette.label_secondary),
                )
                .child(
                    text(if theme.dark { "#1E1E1E Dark" } else { "#FFFFFF Light" })
                        .font(MacTypography::single_line(MacTextRole::Caption1, true).tabular_nums())
                        .color(palette.label_secondary),
                ),
        )
}

fn build_metrics_uncomputed_body(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
) -> El {
    let palette = theme.palette();
    col()
        .w_full()
        .gap(10.0)
        .child(
            text(theme.tr("Live Pixel Audit", "实时定量对账指标"))
                .font(MacTypography::single_line(MacTextRole::Headline, false))
                .color(palette.label_primary),
        )
        .child(
            text(theme.tr(
                "Compute on demand to avoid spawning an offscreen GPU on startup.",
                "按需执行离屏像素对账，避免启动时额外占用显存。",
            ))
            .font(MacTypography::style(MacTextRole::Caption1, false))
            .color(palette.label_secondary)
            .wrap(),
        )
        .child(
            MacButton::new(theme.tr("Run Pixel Audit", "运行定量对账"))
                .key(format!("bench-run-audit-{kind:?}"))
                .size(ControlSize::Small)
                .on_press_tx(move |s: &mut StudioState, tx: &mut Tx| {
                    let _ = compute_pixel_diff(kind, &s.theme, seg_style);
                    tx.instant();
                })
                .build(theme),
        )
}

fn build_metrics_side_card(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
    card_h: f32,
    auto_compute: bool,
) -> El {
    let palette = theme.palette();
    let diff = if auto_compute {
        Some(compute_pixel_diff(kind, theme, seg_style))
    } else {
        lookup_cached_pixel_diff(kind, theme, seg_style).map(Ok)
    };
    let bg = if theme.dark {
        srgb_rgba(255, 255, 255, 0.04)
    } else {
        srgb_rgba(0, 0, 0, 0.03)
    };
    let border = if theme.dark {
        Color::WHITE.alpha(0.10)
    } else {
        Color::BLACK.alpha(0.08)
    };
    let divider = if theme.dark {
        Color::WHITE.alpha(0.08)
    } else {
        Color::BLACK.alpha(0.07)
    };

    let body = match diff {
        Some(Ok(d)) => build_metrics_pass_body(d, theme, divider),
        Some(Err(err)) => text(format!("Audit unavailable: {err}"))
            .font(MacTypography::style(MacTextRole::Caption1, false))
            .color(palette.label_secondary)
            .wrap(),
        None => build_metrics_uncomputed_body(kind, theme, seg_style),
    };

    col()
        .key(format!("bench-metrics-card-{kind:?}"))
        .grow(1.0)
        .min_w(210.0)
        .max_w(320.0)
        .min_h(card_h)
        .mt(20.0)
        .padding(14.0)
        .radius(12.0)
        .continuous_corners()
        .fill(bg)
        .border(theme.hairline_dip(), border)
        .child(body)
}

fn build_figma_board(kind: BenchKind, theme: &MacTheme, res: &Result<RefAsset, String>) -> El {
    let palette = theme.palette();
    let (bw, bh) = kind.logical_size();
    match res {
        Ok(asset) => el()
            .key(format!("bench-figma-{:?}-{}", kind, theme.dark))
            .size(bw, bh)
            .pixels(&asset.pixels),
        Err(err) => el()
            .size(bw, bh)
            .fill(kind.board_bg(theme.dark))
            .center()
            .child(
                text(format!("Figma PNG unavailable: {err}"))
                    .font(MacTypography::style(MacTextRole::Caption1, false))
                    .color(palette.label_secondary)
                    .wrap(),
            ),
    }
}

fn build_bench_controls_bar(kind: BenchKind, state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let seg_style = state.bench_segmented_style;
    let board_labels = [
        theme.tr("Dark (#1E1E1E)", "暗色 (#1E1E1E)"),
        theme.tr("Light (#F8F7F4)", "亮色 (#F8F7F4)"),
    ];
    let mut right_tools = row()
        .gap(10.0)
        .center_y()
        .child(
            MacSegmentedControl::new(&board_labels, Some(usize::from(!theme.dark)))
                .key("bench-board-polarity-seg")
                .size(ControlSize::Small)
                .on_select(|s: &mut StudioState, idx| {
                    s.set_dark(idx == 0);
                })
                .build(theme),
        );
    if state.compare_mode == CompareMode::OnionSkin {
        let pct = (state.onion_opacity * 100.0).round() as i32;
        right_tools = right_tools
            .child(
                text(format!("{} {pct}%", theme.tr("Figma Overlay", "原厂叠图")))
                    .font(MacTypography::single_line(MacTextRole::Caption1, true).tabular_nums())
                    .color(palette.label_secondary),
            )
            .child(
                MacSlider::new("bench-onion-opacity", state.onion_opacity)
                    .label(theme.tr("Figma Overlay Opacity", "原厂叠图透明度"))
                    .hide_label()
                    .size(ControlSize::Small)
                    .width(120.0)
                    .on_change(|s: &mut StudioState, v, _| {
                        s.onion_opacity = v.clamp(0.0, 1.0);
                    })
                    .build(theme),
            );
    }
    if kind == BenchKind::Sliders && state.compare_mode == CompareMode::SideBySide {
        let strip_idx = usize::from(state.bench_sliders_full);
        let strip_labels = [
            theme.tr("Active Rows (1140×228)", "活跃行聚焦 (1140×228)"),
            theme.tr("Full Matrix (1140×650)", "完整 95 控件 (1140×650)"),
        ];
        right_tools = right_tools.child(
            MacSegmentedControl::new(&strip_labels, Some(strip_idx))
                .key("bench-sliders-strip-toggle")
                .size(ControlSize::Small)
                .on_select(|s: &mut StudioState, idx| {
                    s.bench_sliders_full = idx == 1;
                })
                .build(theme),
        );
    }
    if kind == BenchKind::Segmented {
        let style_idx = usize::from(seg_style != SegmentedStyle::Accent);
        let style_labels = [
            theme.tr("Accent (Figma 207:14492)", "强调蓝 (原厂切片)"),
            theme.tr("Elevated (Standard Capsule)", "悬浮胶囊 (常规默认)"),
        ];
        right_tools = right_tools.child(
            MacSegmentedControl::new(&style_labels, Some(style_idx))
                .key("bench-seg-style-toggle")
                .size(ControlSize::Small)
                .on_select(|s: &mut StudioState, idx| {
                    s.bench_segmented_style = if idx == 0 {
                        SegmentedStyle::Accent
                    } else {
                        SegmentedStyle::Elevated
                    };
                })
                .build(theme),
        );
    }

    row()
        .w_full()
        .gaps(12.0, 8.0)
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(
                    text(kind.title(theme.language))
                        .font(MacTypography::single_line(MacTextRole::Title3, true))
                        .color(palette.label_primary),
                )
                .child(
                    MacBadge::new(kind.figma_node_tag(theme.dark))
                        .badge_style(BadgeStyle::Subtle)
                        .build(theme),
                ),
        )
        .child(right_tools)
}

fn build_side_by_side_body(
    kind: BenchKind,
    state: &StudioState,
    ref_res: &Result<RefAsset, String>,
) -> El {
    let theme = &state.theme;
    let (bw, bh) = kind.logical_size();
    let seg_style = state.bench_segmented_style;
    let sbs_h = if kind == BenchKind::Sliders && !state.bench_sliders_full {
        228.0
    } else {
        bh
    };
    let left = framed_board(
        theme.tr(
            "Figma Official Ground Truth (4x -> 2x WebGPU PNG)",
            "Figma 原厂基准图（figma-native 4x 切片）",
        ),
        (bw, sbs_h),
        theme.dark,
        build_figma_board(kind, theme, ref_res),
    );
    let right = framed_board(
        theme.tr(
            "Rune Live Native Render (1:1 Same Size & Background)",
            "Rune 实时原生渲染（1:1 同尺寸同底色）",
        ),
        (bw, sbs_h),
        theme.dark,
        build_specimen(kind, theme, seg_style),
    );
    if bw > 500.0 {
        // Wide boards (`Sliders 1140×228` Active Focus or `1140×650` Full) stack vertically
        // at true 100% 1:1 scale so every column aligns straight down with zero downscaling!
        col().gap(8.0).items_start().child(left).child(right)
    } else {
        row()
            .w_full()
            .gaps(14.0, 14.0)
            .flex_wrap()
            .items_start()
            .child(left)
            .child(right)
            .child(build_metrics_side_card(kind, theme, seg_style, sbs_h, false))
    }
}

fn build_onion_skin_body(
    kind: BenchKind,
    state: &StudioState,
    ref_res: &Result<RefAsset, String>,
) -> El {
    let theme = &state.theme;
    let (bw, bh) = kind.logical_size();
    let seg_style = state.bench_segmented_style;
    let overlay = build_figma_board(kind, theme, ref_res)
        .absolute(0.0, 0.0)
        .layer_opacity(state.onion_opacity.clamp(0.0, 1.0))
        .a11y_hidden();
    let stacked = el()
        .key(format!("bench-onion-stack-{kind:?}"))
        .size(bw, bh)
        .child(build_specimen(kind, theme, seg_style))
        .child(overlay);
    let pct = (state.onion_opacity * 100.0).round() as i32;
    let main_card = framed_board(
        &format!(
            "{} ({pct}% Figma over 100% Rune Live)",
            theme.tr("Onion-Skin 1:1 Overlay", "1:1 叠图对账")
        ),
        (bw, bh),
        theme.dark,
        stacked,
    );
    if bw <= 500.0 {
        let live_side = framed_board(
            theme.tr("Rune Live (100% Unobscured)", "Rune 实时原图（无遮挡）"),
            (bw, bh),
            theme.dark,
            build_specimen(kind, theme, seg_style),
        );
        row()
            .w_full()
            .gaps(14.0, 14.0)
            .flex_wrap()
            .items_start()
            .child(main_card)
            .child(live_side)
            .child(build_metrics_side_card(kind, theme, seg_style, bh, false))
    } else {
        main_card
    }
}

fn build_pixel_diff_body(kind: BenchKind, state: &StudioState) -> El {
    let theme = &state.theme;
    let palette = theme.palette();
    let (bw, bh) = kind.logical_size();
    let seg_style = state.bench_segmented_style;
    match compute_pixel_diff(kind, theme, seg_style) {
        Ok(diff) => {
            let stats_bar = row()
                .gaps(10.0, 6.0)
                .flex_wrap()
                .items_center()
                .child(
                    MacBadge::new(format!("MAE: {:.2} LSB", diff.stats.mae_lsb))
                        .badge_style(if diff.stats.mae_lsb < 4.0 {
                            BadgeStyle::Success
                        } else if diff.stats.mae_lsb <= 10.0 {
                            BadgeStyle::Warning
                        } else {
                            BadgeStyle::Destructive
                        })
                        .build(theme),
                )
                .child(
                    MacBadge::new(format!("RMSE: {:.2} LSB", diff.stats.rmse_lsb))
                        .badge_style(BadgeStyle::Neutral)
                        .build(theme),
                )
                .child(
                    MacBadge::new(format!(
                        "{}: {:.2}%",
                        theme.tr("> 2 LSB Diff", "> 2 LSB 差异"),
                        diff.stats.over_2_lsb_pct
                    ))
                    .badge_style(BadgeStyle::Subtle)
                    .build(theme),
                )
                .child(
                    MacBadge::new(format!(
                        "{}: {:.1}%",
                        theme.tr("<= 8 LSB Match", "<= 8 LSB 吻合率"),
                        diff.stats.within_8_pct
                    ))
                    .badge_style(BadgeStyle::Success)
                    .build(theme),
                )
                .child(
                    text(theme.tr(
                        "Scale: Black = Exact · Cyan = AA · Amber/Red = |Figma − Rune| × 5.0 Drift",
                        "色标：黑=零误差 · 青=亚像素抗锯齿 · 黄/红=|原厂 − Rune| × 5.0 偏移高亮",
                    ))
                    .font(MacTypography::single_line(MacTextRole::Caption2, false))
                    .color(palette.label_secondary),
                );

            let heatmap = framed_board(
                theme.tr(
                    "Pixel Diff Heatmap: |Figma − Rune| × 5.0",
                    "像素误差热力图：|Figma − Rune| × 5.0",
                ),
                (bw, bh),
                theme.dark,
                el().key(format!("bench-diff-img-{kind:?}"))
                    .size(bw, bh)
                    .pixels(&diff.pixels),
            );
            let live_ref = framed_board(
                theme.tr("Rune Live Render", "Rune 实时渲染"),
                (bw, bh),
                theme.dark,
                build_specimen(kind, theme, seg_style),
            );
            let boards = if bw > 500.0 {
                col().gap(14.0).items_start().child(heatmap).child(live_ref)
            } else {
                row()
                    .w_full()
                    .gaps(14.0, 14.0)
                    .flex_wrap()
                    .items_start()
                    .child(heatmap)
                    .child(live_ref)
                    .child(build_metrics_side_card(kind, theme, seg_style, bh, true))
            };
            col().w_full().gap(10.0).items_start().child(stats_bar).child(boards)
        }
        Err(err) => text(format!("Pixel Diff unavailable: {err}"))
            .font(MacTypography::style(MacTextRole::Callout, false))
            .color(palette.label_secondary),
    }
}

/// Renders the primary 1:1 Figma Slice vs Rune Live Alignment Bench for `kind`.
pub fn build_alignment_bench(kind: BenchKind, state: &StudioState) -> El {
    let theme = &state.theme;
    let ref_res = load_figma_reference(kind, theme.dark);
    let controls_bar = build_bench_controls_bar(kind, state);

    let body = match state.compare_mode {
        CompareMode::SideBySide => build_side_by_side_body(kind, state, &ref_res),
        CompareMode::OnionSkin => build_onion_skin_body(kind, state, &ref_res),
        CompareMode::PixelDiff => build_pixel_diff_body(kind, state),
    };

    let card_bg = if theme.reduce_transparency {
        theme.surface_fill()
    } else if theme.dark {
        srgb_rgba(22, 24, 32, 0.82)
    } else {
        srgb_rgba(255, 255, 255, 0.88)
    };
    let card_border = if theme.dark {
        Color::WHITE.alpha(0.12)
    } else {
        Color::BLACK.alpha(0.10)
    };

    col()
        .key(format!("alignment-bench-card-{kind:?}"))
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(16.0)
        .continuous_corners()
        .fill(card_bg)
        .border(theme.hairline_dip(), card_border)
        .child(controls_bar)
        .child(body)
}
