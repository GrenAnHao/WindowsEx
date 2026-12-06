use std::time::{Duration, Instant};

use macos_kit::controls::MacSwitchInteraction;
use macos_kit::icons::PointerKind;
use macos_kit::interaction::{Spring1D, TransientGlassDriver};
use macos_kit::materials::{
    apply_liquid_glass, apply_liquid_glass_dock, apply_scroll_edge_soft, apply_sidebar_material,
    apply_vibrant_blend, liquid_glass_spec_for_tier,
};
use macos_kit::motion::{
    AnalyticSpring1D, MacMotion, MacMotionProfile, REDUCE_MOTION_MAX_FADE_MS, SPRING_CONTROL,
    SPRING_DISCLOSURE, SPRING_DOCK_AUTOHIDE, SPRING_DOCK_ENVELOPE, SPRING_MATERIALIZE_ENTER,
    SPRING_MATERIALIZE_EXIT, SPRING_MENU_OPEN, SPRING_PANEL_POP, SPRING_PRESS_RELEASE,
    SPRING_SEGMENT_GLIDE, SPRING_SHEET, SPRING_SLIDER_MAGNIFY, SPRING_SWITCH_STRETCH,
    container_leads_content_anim,
};
use macos_kit::overlays::{
    PopoverArrowAlignment, PopoverEdge, PopoverMotionMetrics, SheetMotionState,
};
use macos_kit::theme::MacTheme;
use macos_kit::tokens::colors::{FigmaBlendMode, srgb_rgba};
use macos_kit::tokens::glass::GlassTier;
use macos_kit::tokens::typography::{MacTextRole, MacTypography};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer, precompiled_misses};
use rune::{Anim, Color, Spring, col, el, icon, row, text};

use super::harness::*;

#[test]
fn accessibility_reduce_transparency_and_reduce_motion() {
    // Part A: Reduce Transparency = true -> opaque matte (alpha >= 242) with ZERO refraction/blur
    // across all 8 GlassTiers, Dock, Sidebar, ScrollEdgeSoft, and VibrantBlend!
    let rt_light = MacTheme::light().with_reduce_transparency(true).with_dpi_scale(2.0);
    let rt_dark = MacTheme::dark().with_reduce_transparency(true).with_dpi_scale(2.0);

    for theme in [&rt_light, &rt_dark] {
        for tier in GlassTier::ALL {
            let spec = liquid_glass_spec_for_tier(tier, theme, None, 1.0);
            assert!(
                spec.reduce_transparency,
                "{tier:?}: reduce_transparency flag must propagate"
            );
            assert_eq!(spec.frost_radius, 0.0, "{tier:?}: frost_radius must be 0 under RT");
            assert_eq!(spec.refraction, 0.0, "{tier:?}: refraction must be 0 under RT");
            assert_eq!(spec.depth, 0.0, "{tier:?}: depth must be 0 under RT");
            assert!(
                spec.base_fills[0].0[3] >= 0.95,
                "{tier:?}: matte alpha must be >= 0.95, got {}",
                spec.base_fills[0].0[3]
            );
        }
    }

    if let Some(gpu) = Gpu::test_headless() {
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let scale = 2.0_f32;

        // Render all 8 GlassTiers + Dock + Sidebar + ScrollEdgeSoft + VibrantBlend on a transparent
        // canvas where the left half of each swatch has a vivid blue `#0044FF` stripe underneath and
        // the right half is transparent (`alpha == 0`). Under `Reduce Transparency = true`:
        // - Right half over transparent MUST have `alpha >= 242`
        // - Left half (over blue) and right half (over transparent) MUST NOT refract/bleed!
        for (tag, dark) in [("light", false), ("dark", true)] {
            let frame = render_offscreen(
                &gpu,
                &mut renderer,
                dark,
                |&dark, _| {
                    let th = MacTheme::light()
                        .with_dark(dark)
                        .with_reduce_transparency(true)
                        .with_dpi_scale(2.0);
                    let mut root = el().w_full().h_full().fill(Color::TRANSPARENT);
                    // 12 swatches laid out in a single horizontal strip (each 60×60 DIP, pitch 70 DIP).
                    // Left 30 DIP of each swatch has a sharp blue stripe underneath.
                    for i in 0..12usize {
                        let x = 10.0 + i as f32 * 70.0;
                        root = root.child(el().absolute(x, 10.0).size(30.0, 60.0).fill(sharp_blue()));
                    }
                    for (i, tier) in GlassTier::ALL.iter().copied().enumerate() {
                        let x = 10.0 + i as f32 * 70.0;
                        let card = apply_liquid_glass(
                            el().absolute(x, 10.0).size(60.0, 60.0).radius(12.0),
                            tier,
                            &th,
                        );
                        root = root.child(card);
                    }
                    // Slot 8: Dock
                    root = root.child(apply_liquid_glass_dock(
                        el().absolute(10.0 + 8.0 * 70.0, 10.0).size(60.0, 60.0),
                        &th,
                        15.0,
                    ));
                    // Slot 9: Sidebar dual blur
                    root = root.child(apply_sidebar_material(
                        el().absolute(10.0 + 9.0 * 70.0, 10.0).size(60.0, 60.0),
                        &th,
                        12.0,
                    ));
                    // Slot 10: ScrollEdgeSoft
                    root = root.child(apply_scroll_edge_soft(
                        el().absolute(10.0 + 10.0 * 70.0, 10.0).size(60.0, 60.0),
                        &th,
                        true,
                    ));
                    // Slot 11: VibrantBlend
                    root = root.child(apply_vibrant_blend(
                        el().absolute(10.0 + 11.0 * 70.0, 10.0).size(60.0, 60.0).radius(10.0),
                        &th,
                        srgb_rgba(0, 136, 255, 0.45),
                        FigmaBlendMode::LinearBurn,
                    ));
                    root
                },
                (850.0, 80.0),
                RenderOpts {
                    scale,
                    dark,
                    transparent: true,
                },
            );
            maybe_save_png(
                &format!("regression_04_reduce_transparency_{tag}_2x.png"),
                frame.pw,
                frame.ph,
                &frame.px,
            );

            for i in 0..12usize {
                let x0 = 10.0 + i as f32 * 70.0;
                // Slot 10 (`ScrollEdgeSoft`, `from_top = true`) ramps linearly from `0` at y=70 to
                // `0.96` opaque matte at the sticky top edge y=10; sample its opaque edge at y=10.5.
                let sample_y_dip = if i == 10 { 10.5 } else { 40.0 };
                let left_px = frame.px_at(
                    ((x0 + 15.0) * scale) as u32,
                    (sample_y_dip * scale) as u32,
                );
                let right_px = frame.px_at(
                    ((x0 + 45.0) * scale) as u32,
                    (sample_y_dip * scale) as u32,
                );
                assert!(
                    right_px[3] >= 242,
                    "Reduce Transparency ({tag}, slot {i}): expected opaque matte alpha >= 242 over transparent, got {right_px:?}"
                );
                assert!(
                    left_px[0].abs_diff(right_px[0]) <= 16
                        && left_px[1].abs_diff(right_px[1]) <= 16
                        && left_px[2].abs_diff(right_px[2]) <= 16,
                    "Reduce Transparency ({tag}, slot {i}): backdrop bled/refracted across split (left={left_px:?}, right={right_px:?})"
                );
            }
        }
    }

    // Part B: Reduce Motion = true -> all spatial springs collapse to instant snap (`Spring::NONE`)
    // and opacity fades clamp strictly to `<= 80 ms` (`0.080 s`)!
    assert_eq!(REDUCE_MOTION_MAX_FADE_MS, 80);
    let profile = MacMotionProfile::new(true);
    for spring in [
        SPRING_CONTROL,
        SPRING_SWITCH_STRETCH,
        SPRING_SLIDER_MAGNIFY,
        SPRING_SEGMENT_GLIDE,
        SPRING_PANEL_POP,
        SPRING_MENU_OPEN,
        SPRING_DISCLOSURE,
        SPRING_SHEET,
        SPRING_DOCK_ENVELOPE,
        SPRING_DOCK_AUTOHIDE,
        SPRING_MATERIALIZE_ENTER,
        SPRING_MATERIALIZE_EXIT,
    ] {
        assert_eq!(
            MacMotion::resolve(spring, true),
            Spring::NONE,
            "Reduce Motion must collapse spatial spring to Spring::NONE"
        );
        assert_eq!(profile.spring(spring), Spring::NONE);
        assert_eq!(MacMotion::resolve_anim(spring, true), Anim::INSTANT);

        let fade = MacMotion::resolve_opacity(spring, true);
        assert!(
            fade.duration <= 0.080 + 1e-6,
            "Reduce Motion opacity fade exceeded 80ms: {}",
            fade.duration
        );
        let clamped_fade = MacMotion::resolve_opacity_with_ms(spring, true, 450);
        assert!(
            clamped_fade.duration <= 0.080 + 1e-6,
            "Reduce Motion opacity clamp exceeded 80ms: {}",
            clamped_fade.duration
        );
    }

    let (down_anim, up_anim) = MacMotion::press_pair(true);
    let expected_up_spring = MacMotion::resolve_opacity(SPRING_PRESS_RELEASE, true);
    assert_eq!(down_anim, Anim::INSTANT);
    assert!(expected_up_spring.duration <= 0.080 + 1e-6);
    assert_eq!(up_anim, Anim::from(expected_up_spring));
    assert_eq!(container_leads_content_anim(0.032, true), Anim::INSTANT);

    let pop_m = PopoverMotionMetrics::resolve_with_alignment(
        PopoverEdge::Bottom,
        PopoverArrowAlignment::Center,
        true,
        true,
    );
    assert_eq!(pop_m.initial_scale, 1.0);
    assert_eq!(pop_m.container_spring, Spring::NONE);
    assert!(pop_m.container_opacity_spring.duration <= 0.080 + 1e-6);
    assert_eq!(pop_m.content_anim, Anim::INSTANT);

    let mut sp1 = Spring1D::interactive(0.0);
    sp1.set_target_with_motion(1.0, true);
    assert_eq!(sp1.value(), 1.0);
    assert!(!sp1.is_animating());

    let mut asp = AnalyticSpring1D::normalized(0.0);
    asp.set_target_with_motion(1.0, true);
    assert_eq!(asp.pos, 1.0);
    assert!(asp.settled);

    let mut glass_drv = TransientGlassDriver::switch_lens();
    glass_drv.set_active(true, true);
    let sample = glass_drv.step(1.0 / 60.0, true);
    assert!((sample.presence - 1.0).abs() < 1e-5);
    assert_eq!(sample.scale_x, 1.0);
    assert_eq!(sample.scale_y, 1.0);
    assert!(!glass_drv.is_animating());

    let mut sheet_motion = SheetMotionState::new(false, 12.0);
    sheet_motion.set_open(true, true);
    assert_eq!(sheet_motion.progress(), 1.0);
    assert_eq!(sheet_motion.offset_y_dip(), 0.0);
    assert_eq!(sheet_motion.scale(true), 1.0);
    assert!(sheet_motion.is_settled());

    let t0 = Instant::now();
    let mut sw = MacSwitchInteraction::new(false);
    sw.pointer_down_at(t0, [10.0, 10.0], 24.0, false, true);
    let sw_sample = sw.step(1.0 / 60.0, true);
    assert_eq!(sw_sample.position, 0.0);
    assert_eq!(sw_sample.scale_x, 1.0);
    assert_eq!(sw_sample.scale_y, 1.0);
    let _ = sw.pointer_up_at(t0 + Duration::from_millis(50), [10.0, 10.0], true, true);
    assert!(!sw.is_animating());
}

#[test]
fn all_21_pointers_and_precompiled_misses_zero() {
    assert_eq!(PointerKind::ALL.len(), 21, "must expose all 21 official macOS 27 pointers");

    for ptr in PointerKind::ALL {
        let (nw, nh) = ptr.native_size();
        let (hx, hy) = ptr.hotspot();
        assert!(nw > 0.0 && nh > 0.0, "{}: invalid native_size {:?}", ptr.name(), (nw, nh));
        assert!(
            (0.0..=nw).contains(&hx) && (0.0..=nh).contains(&hy),
            "{}: hotspot {:?} outside native viewBox {:?}",
            ptr.name(),
            (hx, hy),
            (nw, nh)
        );
        let svg = ptr.svg();
        let expected_vb = format!(r#"viewBox="0 0 {} {}""#, nw as u32, nh as u32);
        assert!(
            svg.contains(&expected_vb),
            "{}: SVG missing exact `{expected_vb}`",
            ptr.name()
        );
        assert!(
            !svg.contains("scale(0.8330)"),
            "{}: SVG must not carry legacy scale(0.8330) distortion",
            ptr.name()
        );
    }

    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping GPU test 5 (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // Render each of the 21 pointers individually at native viewBox (`scale = 2.0`, transparent)
    // and assert non-empty rendered pixels (plus multi-hue petals for Beachball).
    for ptr in PointerKind::ALL {
        let ic = ptr.icon();
        let view_sz = ic.view;
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            ptr,
            |&ptr, _| {
                let ic = ptr.icon();
                el().w_full()
                    .h_full()
                    .fill(Color::TRANSPARENT)
                    .child(icon(ic, ic.view))
            },
            (view_sz, view_sz),
            RenderOpts {
                scale: 2.0,
                dark: false,
                transparent: true,
            },
        );
        let mut visible = 0usize;
        let mut red_px = 0usize;
        let mut green_px = 0usize;
        let mut blue_px = 0usize;
        for chunk in frame.px.as_chunks::<4>().0 {
            if chunk[3] > 20 {
                visible += 1;
                if chunk[0] > 180 && chunk[2] < 120 {
                    red_px += 1;
                }
                if chunk[1] > 160 && chunk[0] < 140 && chunk[2] < 120 {
                    green_px += 1;
                }
                if chunk[2] > 180 && chunk[0] < 120 {
                    blue_px += 1;
                }
            }
        }
        assert!(
            visible >= 40,
            "{}: rendered pointer has too few visible pixels ({visible})",
            ptr.name()
        );
        if ptr == PointerKind::Beachball {
            assert!(
                red_px >= 10 && green_px >= 10 && blue_px >= 10,
                "Beachball must render multi-hue rainbow gradient petals (r={red_px}, g={green_px}, b={blue_px})"
            );
        }
    }

    // Diagnostic 4x contact sheet of all 21 pointers with exact red hotspot crosshairs over both
    // `#F8F7F4` light and `#1A1D24` dark strips.
    let sheet = render_offscreen(
        &gpu,
        &mut renderer,
        (),
        |_, _| {
            let make_band = |dark: bool| {
                let bg = if dark {
                    srgb_rgba(26, 29, 36, 1.0)
                } else {
                    paper_white()
                };
                let cell_bg = if dark {
                    srgb_rgba(38, 42, 52, 1.0)
                } else {
                    srgb_rgba(235, 234, 230, 1.0)
                };
                let label_fg = if dark {
                    Color::WHITE.alpha(0.85)
                } else {
                    Color::BLACK.alpha(0.80)
                };
                let mut grid = row()
                    .w_full()
                    .padding(12.0)
                    .gaps(8.0, 8.0)
                    .flex_wrap()
                    .fill(bg);
                for ptr in PointerKind::ALL {
                    let ic = ptr.icon();
                    let (hx, hy) = ptr.hotspot();
                    let pad = (44.0 - ic.view) * 0.5;
                    let stage = el()
                        .size(44.0, 44.0)
                        .radius(6.0)
                        .fill(cell_bg)
                        .child(el().absolute(pad, pad).child(icon(ic, ic.view)))
                        // 1px red crosshair pinned at exact hotspot(x, y)
                        .child(
                            el().absolute(pad + hx - 3.0, pad + hy)
                                .size(7.0, 0.5)
                                .fill(srgb_rgba(255, 45, 85, 0.90)),
                        )
                        .child(
                            el().absolute(pad + hx, pad + hy - 3.0)
                                .size(0.5, 7.0)
                                .fill(srgb_rgba(255, 45, 85, 0.90)),
                        );
                    grid = grid.child(
                        col()
                            .w(68.0)
                            .gap(3.0)
                            .items_center()
                            .child(stage)
                            .child(
                                text(ptr.name())
                                    .font(MacTypography::style(MacTextRole::Caption2, false))
                                    .color(label_fg)
                                    .truncate()
                                    .w(68.0),
                            ),
                    );
                }
                grid
            };
            col()
                .w_full()
                .h_full()
                .child(make_band(false))
                .child(make_band(true))
        },
        (560.0, 448.0),
        RenderOpts {
            scale: 2.0,
            dark: false,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_05_all_21_pointers_hotspots_2x.png",
        sheet.pw,
        sheet.ph,
        &sheet.px,
    );

    // Final hard assertion: zero precompiled DXBC/shader cache misses!
    assert_eq!(
        precompiled_misses(&gpu.device).unwrap_or(0),
        0,
        "rune::render::precompiled_misses must be 0 (BLAKE3 precompiled shaders intact)"
    );
    assert_eq!(
        macos_optical::precompiled_misses(&gpu.device).unwrap_or(0),
        0,
        "macos_optical::precompiled_misses must be 0 (BLAKE3 precompiled shaders intact)"
    );
}
