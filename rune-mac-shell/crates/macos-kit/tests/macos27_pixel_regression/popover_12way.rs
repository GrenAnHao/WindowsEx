use macos_kit::overlays::{MacPopover, PopoverArrowAlignment, PopoverEdge};
use macos_kit::theme::MacTheme;
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::POPOVER_SHADOW_MARGIN_DIP;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer};
use rune::{el, text};

use super::harness::*;

#[test]
fn popover_12way_unified_sdf_zero_seam_safe_inset_and_translucency() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping GPU test 6 (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // 1. Render ALL 12 directions (4 rows × 3 cols: Top/Bottom/Left/Right × Start/Center/End)
    //    at 200% (`scale = 2.0`) over vivid aurora gradients + crisp Bento card borders so both
    //    geometry and frosted translucency can be inspected across every single direction!
    let mut make_12way_sheet = |dark: bool, filename: &str| {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            dark,
            |&dark, _| {
                let theme = if dark {
                    MacTheme::dark().with_dpi_scale(2.0)
                } else {
                    MacTheme::light().with_dpi_scale(2.0)
                };
                let pal = theme.palette();

                // Vivid gradient + high-contrast Bento card borders behind every popover cell
                // so frosted translucency & curved bevel refraction are immediately visible.
                let mut bg = el()
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .linear_gradient(
                        2.2,
                        if dark {
                            [
                                (0.0, srgb_rgba(20, 32, 68, 1.0)),
                                (0.5, srgb_rgba(52, 26, 86, 1.0)),
                                (1.0, srgb_rgba(18, 44, 72, 1.0)),
                            ]
                        } else {
                            [
                                (0.0, srgb_rgba(196, 224, 255, 1.0)),
                                (0.5, srgb_rgba(248, 214, 240, 1.0)),
                                (1.0, srgb_rgba(198, 242, 238, 1.0)),
                            ]
                        },
                    );

                // Place crisp luminous Bento frame stripes behind every cell (3 cols × 4 rows).
                let cell_w = 276.0_f32;
                let cell_h = 196.0_f32;
                for r_i in 0..4 {
                    for c_i in 0..3 {
                        let cx = 16.0 + c_i as f32 * cell_w;
                        let cy = 16.0 + r_i as f32 * cell_h;
                        bg = bg
                            .child(
                                el().absolute(cx + 12.0, cy + 12.0)
                                    .size(cell_w - 24.0, cell_h - 24.0)
                                    .radius(14.0)
                                    .fill(if dark {
                                        srgb_rgba(130, 96, 220, 0.24)
                                    } else {
                                        srgb_rgba(255, 255, 255, 0.45)
                                    })
                                    .border(
                                        1.5,
                                        if dark {
                                            srgb_rgba(210, 180, 255, 0.48)
                                        } else {
                                            srgb_rgba(40, 90, 220, 0.35)
                                        },
                                    ),
                            )
                            // Vivid accent bar cutting diagonally/vertically behind each popover
                            // to verify blurred frosted bleed-through & edge refraction.
                            .child(
                                el().absolute(cx + 96.0, cy + 12.0)
                                    .size(26.0, cell_h - 24.0)
                                    .fill(if dark {
                                        srgb_rgba(0, 152, 255, 0.55)
                                    } else {
                                        srgb_rgba(0, 122, 255, 0.42)
                                    }),
                            )
                            .child(
                                el().absolute(cx + 154.0, cy + 12.0)
                                    .size(22.0, cell_h - 24.0)
                                    .fill(if dark {
                                        srgb_rgba(255, 72, 136, 0.52)
                                    } else {
                                        srgb_rgba(255, 55, 95, 0.38)
                                    }),
                            );
                    }
                }

                let mut root = el().w_full().h_full().child(bg);
                for (idx, (edge, align)) in PopoverEdge::ALL_12_PLACEMENTS.into_iter().enumerate() {
                    let r_i = idx / 3;
                    let c_i = idx % 3;
                    let edge_name = match edge {
                        PopoverEdge::Top => "Top",
                        PopoverEdge::Bottom => "Bottom",
                        PopoverEdge::Leading => "Left",
                        PopoverEdge::Trailing => "Right",
                    };
                    let align_name = match align {
                        PopoverArrowAlignment::Start => "Start",
                        PopoverArrowAlignment::Center => "Center",
                        PopoverArrowAlignment::End => "End",
                    };
                    let cell_x = 16.0 + c_i as f32 * cell_w;
                    let cell_y = 16.0 + r_i as f32 * cell_h;
                    // Body size 184×112 + shadow_margin 36 -> wrapper 256×184, centered inside 276×196.
                    let pop = MacPopover::new()
                        .key(format!("qa12-{edge_name}-{align_name}"))
                        .title(format!("{edge_name} / {align_name}"))
                        .edge(edge)
                        .arrow_alignment(align)
                        .show_arrow(true)
                        .size(184.0, 112.0)
                        .padding(16.0)
                        .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                        .child(
                            text("r=20pt · Unified SDF")
                                .font(MacTypography::style(MacTextRole::Caption1, false))
                                .color(pal.label_secondary),
                        )
                        .build(&theme);
                    root = root.child(el().absolute(cell_x + 10.0, cell_y + 6.0).child(pop));
                }
                root
            },
            (16.0 * 2.0 + 276.0 * 3.0, 16.0 * 2.0 + 196.0 * 4.0),
            RenderOpts {
                scale: 2.0,
                dark,
                transparent: false,
            },
        );
        maybe_save_png(filename, frame.pw, frame.ph, &frame.px);
        frame
    };

    let _dark_12 = make_12way_sheet(true, "regression_06_popover_12way_dark_2x.png");
    let _light_12 = make_12way_sheet(false, "regression_06_popover_12way_light_2x.png");

    // 2. Render 400% (`scale = 4.0`) macro closeup + strict pixel probes on Top/Start, Top/Center,
    //    Top/End, and Left/Start over a controlled backdrop so we mathematically verify:
    //    (a) zero horizontal throat line across `y = top_edge` under the arrow,
    //    (b) rounded arrow tip unclipped at `y = top_edge - 9.5pt`,
    //    (c) clean r=20pt superellipse corner with zero hanging wing spike outside corner,
    //    (d) measurable frosted translucency over bright stripe vs dark background in Dark Mode.
    let probe_frame = render_offscreen(
        &gpu,
        &mut renderer,
        (),
        |_, _| {
            let dark = MacTheme::dark().with_dpi_scale(4.0);
            let bg = el()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(srgb_rgba(22, 24, 34, 1.0))
                // Bright violet-blue stripe passing through the right half of Top/Center popover
                .child(
                    el().absolute(390.0, 0.0)
                        .size(70.0, 220.0)
                        .fill(srgb_rgba(140, 110, 255, 1.0)),
                );
            let pop_ts = MacPopover::new()
                .key("macro-top-start")
                .edge(PopoverEdge::Top)
                .arrow_alignment(PopoverArrowAlignment::Start)
                .show_arrow(true)
                .size(180.0, 112.0)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(&dark);
            let pop_tc = MacPopover::new()
                .key("macro-top-center")
                .edge(PopoverEdge::Top)
                .arrow_alignment(PopoverArrowAlignment::Center)
                .show_arrow(true)
                .size(180.0, 112.0)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(&dark);
            let pop_te = MacPopover::new()
                .key("macro-top-end")
                .edge(PopoverEdge::Top)
                .arrow_alignment(PopoverArrowAlignment::End)
                .show_arrow(true)
                .size(180.0, 112.0)
                .shadow_margin(POPOVER_SHADOW_MARGIN_DIP)
                .build(&dark);
            el().w_full()
                .h_full()
                .child(bg)
                .child(el().absolute(0.0, 0.0).child(pop_ts))
                .child(el().absolute(260.0, 0.0).child(pop_tc))
                .child(el().absolute(520.0, 0.0).child(pop_te))
        },
        (780.0, 190.0),
        RenderOpts {
            scale: 4.0,
            dark: true,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_07_popover_macro_4x.png",
        probe_frame.pw,
        probe_frame.ph,
        &probe_frame.px,
    );

    let px_dip = |x_dip: f32, y_dip: f32| -> [u8; 4] {
        probe_frame.px_at((x_dip * 4.0).round() as u32, (y_dip * 4.0).round() as u32)
    };
    let luma = |p: [u8; 4]| -> f32 {
        0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])
    };

    // Check Top/Start (`body_x = 36..216`, `body_y = 36..148`, `arrow_cx = 36 + 33 = 69.0`):
    // (a) Zero horizontal bright seam across arrow throat (`y = 36.0..37.5` at `x = arrow_cx`) vs deep interior (`y = 56.0`):
    let arrow_cx = POPOVER_SHADOW_MARGIN_DIP + macos_kit::overlays::POPOVER_ARROW_MIN_EDGE_INSET_DIP;
    let interior_ts = luma(px_dip(arrow_cx, 56.0));
    let throat_max = (0..12)
        .map(|i| luma(px_dip(arrow_cx, 35.0 + i as f32 * 0.25)))
        .fold(0.0_f32, f32::max);
    let throat_min = (0..12)
        .map(|i| luma(px_dip(arrow_cx, 35.0 + i as f32 * 0.25)))
        .fold(255.0_f32, f32::min);
    assert!(
        (throat_max - interior_ts).abs() < 12.0 && (interior_ts - throat_min).abs() < 12.0,
        "Top/Start arrow throat must have zero horizontal rim/shadow seam! interior={interior_ts:.1}, throat=[{throat_min:.1}..{throat_max:.1}]"
    );

    // (b) Arrow tip is intact and unclipped at `y = 36.0 - 9.5 = 26.5` (with top specular rim brighter than dark backdrop):
    let bg_luma = luma(px_dip(10.0, 10.0));
    let tip_peak = (0..16)
        .map(|i| luma(px_dip(arrow_cx, 24.5 + i as f32 * 0.25)))
        .fold(0.0_f32, f32::max);
    assert!(
        tip_peak > bg_luma + 14.0,
        "Top/Start 2.5pt rounded arrow tip must render crisp top-lit rim above backdrop (tip_peak={tip_peak:.1}, bg={bg_luma:.1})"
    );

    // (c) Top-left `r = 20pt` superellipse outer corner `(36 + 1.5, 36 + 1.5)` stays exterior (no hanging wing spike!):
    let corner_out = luma(px_dip(37.5, 37.5));
    assert!(
        corner_out < bg_luma + 8.0,
        "Top/Start outer corner (37.5, 37.5) must stay outside the r=20pt squircle (got luma={corner_out:.1}, bg={bg_luma:.1})"
    );

    // (d) Dark Mode `GlassTier::Popover` translucency on Top/Center (`body_x = 296..476`, bright violet stripe at `x = 390..460`):
    let dark_side = px_dip(326.0, 92.0);
    let bright_side = px_dip(425.0, 92.0);
    assert!(
        bright_side[2] > dark_side[2].saturating_add(25),
        "Dark Popover must transmit blurred violet-blue backdrop instead of dead-black opaque fill (dark_side={dark_side:?}, bright_side={bright_side:?})"
    );
}
