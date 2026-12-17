use std::mem::size_of;

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Color, Env, Runtime, el};

use crate::compositor::shared_cache_for_offscreen;
use crate::spec::{
    SlotFrameUniform, analytic_dot_wgsl, conic_wheel_wgsl, liquid_glass_wgsl,
    progressive_blur_wgsl, squircle_icon_wgsl,
};
use crate::{
    AnalyticDotSpec, AnalyticDotUniform, CartoucheSpec, ConicWheelSpec, ConicWheelUniform,
    FigmaBlendMode, InnerShadowSpec, LiquidGlassSpec, LiquidGlassUniform, MacosOpticalElExt,
    MipmapIconHandle, PhysicalOpticalParams, ProgressiveBlurMode, ProgressiveBlurSpec,
    ProgressiveBlurUniform, SquircleIconSpec, SquircleIconUniform, eval_conjoined_tooltip_sdf,
    evict_device_cache, precompiled_misses, render_runtime_to_offscreen,
};

#[test]
fn uniform_sizes_and_wgsl_layouts_match_rust() {
    assert_eq!(size_of::<LiquidGlassUniform>(), 320);
    assert_eq!(size_of::<ProgressiveBlurUniform>(), 64);
    assert_eq!(size_of::<ConicWheelUniform>(), 32);
    assert_eq!(size_of::<SquircleIconUniform>(), 32);
    assert_eq!(size_of::<AnalyticDotUniform>(), 32);
    assert_eq!(size_of::<SlotFrameUniform>(), 112);

    #[cfg(not(target_arch = "wasm32"))]
    {
        use rune::wgpu::wgsl::{parse_and_validate, struct_layout};

        let check = |label: &str, src: &str, struct_name: &str, expected_size: usize| {
            let module = parse_and_validate(src)
                .unwrap_or_else(|e| panic!("{label}: WGSL validation failed: {e}"));
            let layout = struct_layout(&module, struct_name)
                .unwrap_or_else(|| panic!("{label}: missing struct {struct_name}"));
            assert_eq!(
                layout.size as usize, expected_size,
                "{label} {struct_name} size"
            );
            assert!(
                !module.entry_points().is_empty(),
                "{label}: expected at least one entry point"
            );
            assert!(
                module.entry_point("vs").is_some(),
                "{label}: missing `vs` entry point"
            );
            assert!(
                module.entry_point("fs").is_some(),
                "{label}: missing `fs` entry point"
            );
        };

        let lg = liquid_glass_wgsl();
        let pb = progressive_blur_wgsl();
        let cw = conic_wheel_wgsl();
        let si = squircle_icon_wgsl();
        let ad = analytic_dot_wgsl();
        check("liquid_glass.wgsl", &lg, "LiquidGlassUniform", 320);
        check("liquid_glass.wgsl", &lg, "SlotFrameUniform", 112);
        check("progressive_blur.wgsl", &pb, "ProgressiveBlurUniform", 64);
        check("progressive_blur.wgsl", &pb, "SlotFrameUniform", 112);
        check("conic_wheel.wgsl", &cw, "ConicWheelUniform", 32);
        check("conic_wheel.wgsl", &cw, "SlotFrameUniform", 112);
        check("squircle_icon.wgsl", &si, "SquircleIconUniform", 32);
        check("squircle_icon.wgsl", &si, "SlotFrameUniform", 112);
        check("analytic_dot.wgsl", &ad, "AnalyticDotUniform", 32);
        check("analytic_dot.wgsl", &ad, "SlotFrameUniform", 112);
    }
}

fn render_view_opts<S: 'static>(
    w: u32,
    h: u32,
    scale: f32,
    transparent: bool,
    state: S,
    view: fn(&S, &mut rune::Cx<S>) -> rune::El,
) -> Option<(Vec<u8>, Renderer, Gpu)> {
    let gpu = Gpu::test_headless()?;
    let mut rt = Runtime::new(
        state,
        view,
        (w as f32 / scale, h as f32 / scale),
        Env::new(false, scale),
    );
    if transparent {
        rt.set_transparent(true);
    }
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, w, h);
    rt.frame(0.0);
    render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let rgba = target.read(&gpu.device);
    Some((rgba, renderer, gpu))
}

fn render_view<S: 'static>(
    w: u32,
    h: u32,
    scale: f32,
    state: S,
    view: fn(&S, &mut rune::Cx<S>) -> rune::El,
) -> Option<(Vec<u8>, Renderer, Gpu)> {
    render_view_opts(w, h, scale, false, state, view)
}

fn px_at(rgba: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

#[test]
fn all_four_builtin_effects_render_with_zero_precompiled_misses() {
    let Some((rgba, _renderer, gpu)) = render_view(256, 256, 1.0, (), |_, _| {
        el().w_full()
            .h_full()
            .fill(Color::WHITE)
            .child(
                MacosOpticalElExt::liquid_glass(
                    el().absolute(8.0, 8.0).size(80.0, 50.0).radius(14.0),
                    LiquidGlassSpec {
                        frost_radius: 16.0,
                        refraction: 0.70,
                        depth: 30.0,
                        cartouche: Some(CartoucheSpec {
                            edge: 1,
                            offset: 0.0,
                            corner_anchored: false,
                            compact_tooltip: false,
                        }),
                        ..LiquidGlassSpec::default()
                    },
                ),
            )
            .child(
                MacosOpticalElExt::progressive_blur(
                    el().absolute(110.0, 8.0).size(80.0, 40.0),
                    ProgressiveBlurSpec::default(),
                ),
            )
            .child(
                MacosOpticalElExt::vibrant_blend(
                    el().absolute(8.0, 100.0).size(80.0, 50.0).radius(8.0),
                    Color {
                        r: 0.0,
                        g: 0.5,
                        b: 1.0,
                        a: 0.5,
                    },
                    FigmaBlendMode::LinearBurn,
                ),
            )
            .child(
                MacosOpticalElExt::conic_wheel(
                    el().absolute(120.0, 100.0).size(80.0, 80.0),
                    ConicWheelSpec::default(),
                ),
            )
    }) else {
        return;
    };
    assert_eq!(rgba.len(), 256 * 256 * 4);
    assert_eq!(precompiled_misses(&gpu.device).unwrap_or(0), 0);
}

#[test]
fn magnify_lens_center_has_zero_shadow_muddying_over_white() {
    let lens = LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius: 0.0,
        refraction: 0.90,
        depth: 4.0,
        dispersion: 0.0,
        splay: 0.20,
        light_angle_deg: 0.0,
        light_intensity: 0.0,
        hollow_shadow: Some((7.0, 6.0)),
        unified_drop_shadow: None,
        base_fills: [
            ([1.0, 1.0, 1.0, 0.09], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
        ],
        inner_shadows: [
            Some(InnerShadowSpec {
                offset_y: 3.0,
                blur_radius: 0.5,
                spread: -2.25,
                color: [40.0 / 255.0, 40.0 / 255.0, 40.0 / 255.0, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
            Some(InnerShadowSpec {
                offset_y: -3.0,
                blur_radius: 0.5,
                spread: -2.25,
                color: [40.0 / 255.0, 40.0 / 255.0, 40.0 / 255.0, 1.0],
                blend: FigmaBlendMode::LinearDodge,
            }),
        ],
        inside_stroke: Some((0.5, 1.0, FigmaBlendMode::LinearBurn)),
        cartouche: None,
        reduce_transparency: false,
        high_contrast: false,
        dark_mode: false,
        lip_bezel: false,
        physical: None,
        directional_specular_rim: false,
    };
    let Some((rgba, _renderer, _gpu)) = render_view(200, 160, 2.0, lens, |lens, _| {
        el().w_full().h_full().fill(Color::WHITE).child(
            MacosOpticalElExt::liquid_glass(
                el().absolute(30.0, 24.0).size(40.0, 24.0).radius(12.0),
                *lens,
            ),
        )
    }) else {
        return;
    };
    let center = px_at(&rgba, 200, 100, 72);
    for (ch, &val) in center.iter().enumerate().take(3) {
        let delta = 255u8.abs_diff(val);
        assert!(
            delta < 2,
            "MagnifyLens center pixel {center:?} muddied channel {ch} by {delta} LSB (must be < 2 LSB)"
        );
    }
    let shadow_px = px_at(&rgba, 200, 100, 109);
    assert!(
        shadow_px[0] < 252,
        "expected visible hollow shadow below MagnifyLens, got {shadow_px:?}"
    );
}

#[test]
fn liquid_glass_snell_bevel_shifts_sharp_blue_white_edge() {
    let lens = LiquidGlassSpec {
        corner_smoothing: 0.6,
        frost_radius: 0.0,
        refraction: 0.90,
        depth: 4.0,
        dispersion: 0.0,
        splay: 0.20,
        light_angle_deg: 0.0,
        light_intensity: 0.0,
        hollow_shadow: None,
        unified_drop_shadow: None,
        base_fills: [([0.0; 4], FigmaBlendMode::Normal); 3],
        inner_shadows: [None, None],
        inside_stroke: None,
        cartouche: None,
        reduce_transparency: false,
        high_contrast: false,
        dark_mode: false,
        lip_bezel: false,
        physical: None,
        directional_specular_rim: false,
    };
    let blue = rune::color::hex("#0044ff").unwrap();
    let Some((rgba, _renderer, _gpu)) = render_view(200, 120, 2.0, (lens, blue), |&(lens, blue), _| {
        el().w_full()
            .h_full()
            .fill(Color::WHITE)
            .child(el().absolute(0.0, 0.0).size(22.0, 60.0).fill(blue))
            .child(MacosOpticalElExt::liquid_glass(
                el().absolute(20.0, 10.0).size(60.0, 40.0).radius(8.0),
                lens,
            ))
    }) else {
        return;
    };
    let outside_blue = px_at(&rgba, 200, 35, 60);
    assert!(
        outside_blue[0] < 20 && outside_blue[2] > 230,
        "expected blue backdrop outside, got {outside_blue:?}"
    );
    let mut shifted_white_pixels = 0u32;
    for x in 40..44 {
        let p = px_at(&rgba, 200, x, 60);
        if p[0] > 180 && p[1] > 180 {
            shifted_white_pixels += 1;
        }
    }
    assert!(
        shifted_white_pixels >= 2,
        "expected >= 1.5 px Snell bevel shift pulling white into x=40..44, got {shifted_white_pixels} shifted pixels"
    );
}

#[test]
fn conic_wheel_renders_distinct_rgb_hues_at_0_120_240_degrees() {
    let Some((rgba, _renderer, _gpu)) = render_view(128, 128, 1.0, (), |_, _| {
        el().w_full().h_full().fill(Color::BLACK).child(
            MacosOpticalElExt::conic_wheel(
                el().absolute(14.0, 14.0).size(100.0, 100.0),
                ConicWheelSpec {
                    inner_border_alpha: 0.15,
                    angle_offset_rad: 0.0,
                },
            ),
        )
    }) else {
        return;
    };
    let sample_deg = |deg: f32| {
        let rad = deg.to_radians();
        let x = (64.0 + 42.0 * rad.cos()).round() as u32;
        let y = (64.0 + 42.0 * rad.sin()).round() as u32;
        px_at(&rgba, 128, x, y)
    };
    let p0 = sample_deg(0.0);
    let p120 = sample_deg(120.0);
    let p240 = sample_deg(240.0);
    assert!(
        p0[0] > 220 && p0[0] > p0[1] + 80 && p0[0] > p0[2] + 80,
        "0° should be red-dominant, got {p0:?}"
    );
    assert!(
        p120[2] > 220 && p120[2] > p120[0] + 60,
        "120° should be blue-dominant, got {p120:?}"
    );
    assert!(
        p240[1] > 220 && p240[1] > p240[2] + 80,
        "240° should be green-dominant, got {p240:?}"
    );
}

#[test]
fn reduce_transparency_renders_opaque_matte_with_zero_refraction() {
    let spec = LiquidGlassSpec {
        frost_radius: 25.0,
        refraction: 0.90,
        depth: 30.0,
        reduce_transparency: true,
        high_contrast: true,
        dark_mode: false,
        ..LiquidGlassSpec::default()
    };
    assert!(!spec.needs_backdrop());
    assert!(!spec.needs_pyramid());
    let blue = rune::color::hex("#0044ff").unwrap();
    let Some((rgba, _renderer, _gpu)) =
        render_view_opts(128, 128, 1.0, true, (spec, blue), |&(spec, blue), _| {
            el().w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .child(el().absolute(0.0, 0.0).size(64.0, 128.0).fill(blue))
                .child(MacosOpticalElExt::liquid_glass(
                    el().absolute(24.0, 24.0).size(80.0, 80.0).radius(12.0),
                    spec,
                ))
        })
    else {
        return;
    };
    let left = px_at(&rgba, 128, 44, 64);
    let right = px_at(&rgba, 128, 84, 64);
    assert!(
        right[3] >= 242,
        "Reduce Transparency matte alpha must be >= 242, got {right:?}"
    );
    assert!(
        left[0].abs_diff(right[0]) <= 12 && left[1].abs_diff(right[1]) <= 12,
        "Reduce Transparency must not refract or bleed backdrop: left={left:?}, right={right:?}"
    );
}

#[test]
fn vibrant_blend_matches_w3c_srgb_formulas_within_one_lsb() {
    let bg = rune::color::hex("#806040").unwrap();
    let src = rune::color::hex("#405060").unwrap();
    let Some((rgba, _renderer, _gpu)) = render_view(160, 40, 1.0, (bg, src), |&(bg, src), _| {
        el().w_full()
            .h_full()
            .fill(bg)
            .child(MacosOpticalElExt::vibrant_blend(
                el().absolute(4.0, 4.0).size(32.0, 32.0),
                src,
                FigmaBlendMode::LinearDodge,
            ))
            .child(MacosOpticalElExt::vibrant_blend(
                el().absolute(44.0, 4.0).size(32.0, 32.0),
                src,
                FigmaBlendMode::LinearBurn,
            ))
            .child(MacosOpticalElExt::vibrant_blend(
                el().absolute(84.0, 4.0).size(32.0, 32.0),
                src,
                FigmaBlendMode::Luminosity,
            ))
            .child(MacosOpticalElExt::vibrant_blend(
                el().absolute(124.0, 4.0).size(32.0, 32.0),
                src,
                FigmaBlendMode::Saturation,
            ))
    }) else {
        return;
    };
    let ld = px_at(&rgba, 160, 20, 20);
    for (got, exp) in ld[..3].iter().zip([192u8, 176, 160]) {
        assert!(
            got.abs_diff(exp) <= 1,
            "LINEAR_DODGE mismatch: got={ld:?} expected≈(192,176,160)"
        );
    }
    let lb = px_at(&rgba, 160, 60, 20);
    assert_eq!(&lb[..3], &[0, 0, 0], "LINEAR_BURN mismatch: got={lb:?}");
    let lum = px_at(&rgba, 160, 100, 20);
    for (got, exp) in lum[..3].iter().zip([103u8, 71, 39]) {
        assert!(
            got.abs_diff(exp) <= 1,
            "LUMINOSITY mismatch: got={lum:?} expected≈(103,71,39)"
        );
    }
    let sat = px_at(&rgba, 160, 140, 20);
    for (got, exp) in sat[..3].iter().zip([116u8, 100, 84]) {
        assert!(
            got.abs_diff(exp) <= 1,
            "SATURATION mismatch: got={sat:?} expected≈(116,100,84)"
        );
    }
}

#[test]
fn cpu_boot_flags_effect_slots_and_degraded_does_not_panic() {
    use rune::render::cpu_boot::{CpuPainter, NeedsGpu, Scene, Target};

    let mut rt = Runtime::new(
        (),
        |_, _| MacosOpticalElExt::liquid_glass(el().size(64.0, 64.0), LiquidGlassSpec::default()),
        (64.0, 64.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let scene = Scene::new(
        &rt.instances,
        &rt.text.atlas,
        &rt.images,
        (64, 64),
        rt.clear_color(),
    )
    .compositor(true);
    assert_eq!(scene.needs_gpu(), Some(NeedsGpu::Effect));
    let mut buf = vec![0u8; 64 * 64 * 4];
    let mut painter = CpuPainter::new(1);
    assert!(
        painter
            .paint(&scene.degraded(true), &mut Target::new(&mut buf, 64, 64))
            .is_ok()
    );
}

#[test]
fn liquid_glass_over_transparent_surface_preserves_translucency_for_dcomp() {
    let spec = LiquidGlassSpec {
        frost_radius: 0.0,
        refraction: 0.0,
        depth: 0.0,
        light_intensity: 0.6,
        base_fills: [
            ([0.96, 0.96, 0.96, 0.50], FigmaBlendMode::Luminosity),
            ([0.0; 4], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
        ],
        ..LiquidGlassSpec::default()
    };
    let Some((rgba, _renderer, _gpu)) = render_view_opts(128, 128, 1.0, true, spec, |&spec, _| {
        el().w_full().h_full().fill(Color::TRANSPARENT).child(
            MacosOpticalElExt::liquid_glass(
                el().absolute(24.0, 24.0).size(80.0, 80.0).radius(16.0),
                spec,
            ),
        )
    }) else {
        return;
    };
    let outside = px_at(&rgba, 128, 4, 4);
    assert_eq!(
        outside[3], 0,
        "expected transparent DComp background outside glass, got {outside:?}"
    );
    let center = px_at(&rgba, 128, 64, 64);
    assert!(
        center[3] > 100 && center[3] < 160,
        "LiquidGlass over transparent DComp surface must stay translucent (~128), got {center:?}"
    );
}

#[test]
fn liquid_glass_popover_cartouche_and_ancestor_clip_work() {
    let spec = LiquidGlassSpec {
        frost_radius: 0.0,
        refraction: 0.0,
        depth: 0.0,
        light_intensity: 0.0,
        base_fills: [
            ([0.1, 0.3, 0.9, 1.0], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
        ],
        cartouche: Some(CartoucheSpec {
            edge: 1,
            offset: 0.0,
            corner_anchored: false,
            compact_tooltip: false,
        }),
        ..LiquidGlassSpec::default()
    };
    let Some((rgba, _renderer, _gpu)) = render_view(200, 140, 1.0, spec, |&spec, _| {
        el().w_full()
            .h_full()
            .fill(Color::WHITE)
            .child(MacosOpticalElExt::liquid_glass(
                el().absolute(20.0, 20.0).size(80.0, 60.0).radius(16.0),
                spec,
            ))
            .child(
                el().absolute(110.0, 20.0)
                    .size(40.0, 60.0)
                    .clip_soft(0.0)
                    .child(MacosOpticalElExt::liquid_glass(
                        el().absolute(0.0, 0.0).size(80.0, 60.0).radius(10.0),
                        LiquidGlassSpec {
                            cartouche: None,
                            ..spec
                        },
                    )),
            )
    }) else {
        return;
    };
    let arrow = px_at(&rgba, 200, 60, 85);
    assert!(
        arrow[2] > 180 && arrow[0] < 80,
        "expected blue Cartouche protrusion at (60,85), got {arrow:?}"
    );
    let inside = px_at(&rgba, 200, 130, 50);
    let clipped = px_at(&rgba, 200, 170, 50);
    assert!(
        inside[2] > 180 && inside[0] < 80,
        "expected glass inside clip at (130,50), got {inside:?}"
    );
    assert_eq!(
        clipped,
        [255, 255, 255, 255],
        "expected ancestor clip to mask glass at (170,50)"
    );
}

#[test]
fn progressive_blur_scroll_edge_and_sidebar_dual_blur_render_and_respect_reduce_transparency() {
    let blue = rune::color::hex("#0044ff").unwrap();
    let scroll_spec = ProgressiveBlurSpec {
        axis_start_frac: [0.5, 0.0],
        axis_end_frac: [0.5, 1.0],
        start_sigma: 0.0,
        end_sigma: 10.0,
        screen_alpha: 0.35,
        mode: ProgressiveBlurMode::ScrollEdgeSoft,
        ..ProgressiveBlurSpec::default()
    };
    let sidebar_spec = ProgressiveBlurSpec {
        start_sigma: 40.0,
        end_sigma: 60.0,
        screen_alpha: 0.45,
        sidebar_lum_tint: Some([0.92, 0.92, 0.94]),
        sidebar_sat_tint: Some([0.5, 0.5, 0.5]),
        mode: ProgressiveBlurMode::SidebarDualBlur,
        ..ProgressiveBlurSpec::default()
    };
    let Some((rgba, _renderer, _gpu)) = render_view(
        200,
        120,
        1.0,
        (blue, scroll_spec, sidebar_spec),
        |&(blue, scroll_spec, sidebar_spec), _| {
            el().w_full()
                .h_full()
                .fill(Color::WHITE)
                .child(el().absolute(0.0, 0.0).size(50.0, 120.0).fill(blue))
                .child(MacosOpticalElExt::progressive_blur(
                    el().absolute(10.0, 10.0).size(80.0, 100.0),
                    scroll_spec,
                ))
                .child(el().absolute(110.0, 0.0).size(40.0, 120.0).fill(blue))
                .child(MacosOpticalElExt::progressive_blur(
                    el().absolute(110.0, 10.0).size(80.0, 100.0).radius(12.0),
                    sidebar_spec,
                ))
        },
    ) else {
        return;
    };
    let top_diff = px_at(&rgba, 200, 49, 12)[0].abs_diff(px_at(&rgba, 200, 51, 12)[0]);
    let bot_diff = px_at(&rgba, 200, 49, 104)[0].abs_diff(px_at(&rgba, 200, 51, 104)[0]);
    assert!(
        top_diff > bot_diff + 40,
        "ScrollEdgeSoft should blur progressively: top_diff={top_diff}, bot_diff={bot_diff}"
    );
    let sb_diff = px_at(&rgba, 200, 148, 60)[0].abs_diff(px_at(&rgba, 200, 152, 60)[0]);
    assert!(
        sb_diff < 40,
        "SidebarDualBlur should diffuse sharp split, got diff={sb_diff}"
    );

    let rt_spec = ProgressiveBlurSpec {
        reduce_transparency: true,
        ..sidebar_spec
    };
    assert!(!rt_spec.needs_backdrop());
    assert!(!rt_spec.needs_pyramid());
    let Some((rt_rgba, _rt_renderer, _gpu)) =
        render_view_opts(120, 120, 1.0, true, rt_spec, |&rt_spec, _| {
            el().w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .child(MacosOpticalElExt::progressive_blur(
                    el().absolute(20.0, 20.0).size(80.0, 80.0),
                    rt_spec,
                ))
        })
    else {
        return;
    };
    assert!(px_at(&rt_rgba, 120, 60, 60)[3] >= 242);
}

#[test]
fn physical_snell_3d_path_and_jelly_deform_render_accurately() {
    let air_spec = LiquidGlassSpec {
        frost_radius: 0.0,
        physical: Some(PhysicalOpticalParams {
            profile_mode: 1,
            bezel_width_pt: 12.0,
            glass_thickness_pt: 16.0,
            ior: 1.0,
            dispersion: 0.0,
            lip_mix: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.0,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.0,
            specular_falloff: 5.0,
            specular_saturation: 1.0,
            opposite_rim_gain: 0.0,
            jelly_deform: [1.0, 1.0, 0.0, 0.0],
        }),
        ..LiquidGlassSpec::default()
    };
    let blue = rune::color::hex("#0044ff").unwrap();
    let Some((air_rgba, _, gpu)) =
        render_view(160, 120, 1.0, (air_spec, blue), |&(spec, blue), _| {
            el().w_full()
                .h_full()
                .fill(Color::WHITE)
                .child(el().absolute(0.0, 0.0).size(80.0, 120.0).fill(blue))
                .child(MacosOpticalElExt::liquid_glass(
                    el().absolute(40.0, 30.0).size(80.0, 60.0).radius(18.0),
                    spec,
                ))
        })
    else {
        return;
    };
    assert_eq!(precompiled_misses(&gpu.device).unwrap_or(0), 0);
    let left_air = px_at(&air_rgba, 160, 60, 60);
    let right_air = px_at(&air_rgba, 160, 100, 60);
    assert!(
        left_air[2] > 235 && left_air[0] < 15,
        "IOR=1 left air identity broken: {left_air:?}"
    );
    assert!(
        right_air[0] > 250 && right_air[2] > 250,
        "IOR=1 right air identity broken: {right_air:?}"
    );

    let lens_spec = LiquidGlassSpec {
        frost_radius: 0.0,
        physical: Some(PhysicalOpticalParams {
            profile_mode: 1,
            bezel_width_pt: 12.0,
            glass_thickness_pt: 18.0,
            ior: 1.52,
            dispersion: 0.08,
            lip_mix: 0.0,
            frost_mix: 0.0,
            tint_alpha: 0.02,
            squircle_n: 2.0,
            light_angle_deg: -45.0,
            specular_opacity: 0.65,
            specular_falloff: 5.0,
            specular_saturation: 3.0,
            opposite_rim_gain: 0.45,
            jelly_deform: [1.22, 1.0 / 1.22, 0.14, 0.18],
        }),
        ..LiquidGlassSpec::default()
    };
    let Some((lens_rgba, _, _)) =
        render_view(200, 120, 2.0, (lens_spec, blue), |&(spec, blue), _| {
            el().w_full()
                .h_full()
                .fill(Color::WHITE)
                .child(el().absolute(0.0, 0.0).size(22.0, 60.0).fill(blue))
                .child(MacosOpticalElExt::liquid_glass(
                    el().absolute(20.0, 10.0).size(60.0, 40.0).radius(8.0),
                    spec,
                ))
        })
    else {
        return;
    };
    let center_p = px_at(&lens_rgba, 200, 100, 60);
    assert!(
        center_p[0] > 245 && center_p[1] > 245 && center_p[2] > 245,
        "center={center_p:?}"
    );
    let stretched_outer = px_at(&lens_rgba, 200, 34, 60);
    assert_ne!(
        stretched_outer,
        [0, 68, 255, 255],
        "expected jelly-stretched rim/bezel at x=34, got {stretched_outer:?}"
    );
}

#[test]
fn shared_device_cache_reuses_lg_pipeline_across_renderers_and_skips_unused_shaders() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    evict_device_cache(&gpu.device);
    let shared = shared_cache_for_offscreen(&gpu.device);
    assert!(!shared.lg.is_compiled());
    assert!(!shared.pb.is_compiled());
    assert!(!shared.cw.is_compiled());

    let rt_spec = LiquidGlassSpec {
        frost_radius: 0.0,
        reduce_transparency: true,
        dark_mode: false,
        base_fills: [
            ([0.96, 0.97, 0.98, 0.99], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
        ],
        ..LiquidGlassSpec::default()
    };

    let mut rt_a = Runtime::new(
        rt_spec,
        |&spec, _| {
            el().w_full().h_full().fill(Color::BLACK).child(
                MacosOpticalElExt::liquid_glass(
                    el().absolute(10.0, 10.0).size(40.0, 20.0).radius(10.0),
                    spec,
                ),
            )
        },
        (60.0, 40.0),
        Env::new(true, 1.0),
    );
    rt_a.frame(0.0);

    let mut renderer_a = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target_a = Offscreen::new(&gpu.device, 60, 40);
    render_runtime_to_offscreen(&mut renderer_a, &gpu.device, &gpu.queue, &target_a, &mut rt_a);
    let px_a = target_a.read(&gpu.device);

    assert!(
        shared.lg.is_compiled(),
        "lg shader must compile on first LG draw"
    );
    assert!(
        !shared.pb.is_compiled(),
        "pb shader must remain lazy when unused"
    );
    assert!(
        !shared.cw.is_compiled(),
        "cw shader must remain lazy when unused"
    );
    let mid_a = px_at(&px_a, 60, 30, 20);
    assert!(
        mid_a[0] > 200 && mid_a[1] > 200 && mid_a[2] > 200,
        "unexpected center pixel {mid_a:?}"
    );

    drop(renderer_a);
    let mut rt_b = Runtime::new(
        rt_spec,
        |&spec, _| {
            el().w_full().h_full().fill(Color::BLACK).child(
                MacosOpticalElExt::liquid_glass(
                    el().absolute(10.0, 10.0).size(40.0, 20.0).radius(10.0),
                    spec,
                ),
            )
        },
        (60.0, 40.0),
        Env::new(true, 1.0),
    );
    rt_b.frame(0.0);
    let mut renderer_b = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target_b = Offscreen::new(&gpu.device, 60, 40);
    render_runtime_to_offscreen(&mut renderer_b, &gpu.device, &gpu.queue, &target_b, &mut rt_b);
    let px_b = target_b.read(&gpu.device);
    assert_eq!(
        px_a, px_b,
        "cross-Renderer cached LG pipeline must produce identical pixels"
    );

    drop(renderer_b);
    evict_device_cache(&gpu.device);
}

#[test]
fn isolated_layer_opacity_liquid_glass_renders_correctly() {
    let spec = LiquidGlassSpec {
        frost_radius: 8.0,
        refraction: 0.0,
        depth: 0.0,
        light_intensity: 0.0,
        base_fills: [
            ([0.1, 0.4, 0.9, 1.0], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
        ],
        ..LiquidGlassSpec::default()
    };
    let Some((rgba, _, gpu)) = render_view(160, 120, 1.0, spec, |&spec, _| {
        el().w_full().h_full().fill(Color::WHITE).child(
            el().absolute(20.0, 15.0)
                .size(120.0, 90.0)
                .group_opacity(0.6, 0.6)
                .child(MacosOpticalElExt::liquid_glass(
                    el().absolute(20.0, 15.0).size(80.0, 60.0).radius(12.0),
                    spec,
                )),
        )
    }) else {
        return;
    };
    assert_eq!(precompiled_misses(&gpu.device).unwrap_or(0), 0);
    let center = px_at(&rgba, 160, 80, 60);
    assert!(
        u16::from(center[2]) > u16::from(center[0]) + 40,
        "expected blue-tinted liquid glass inside isolated opacity layer, got {center:?}"
    );
}

#[test]
fn conjoined_tooltip_sdf_is_continuous_across_junction_and_45deg_flanks() {
    let scale = 1.5f32;
    let half = [60.0 * scale, 12.0 * scale]; // 120x24 DIP at 150% DPI
    let r = 7.0 * scale;
    let tip_y = half[1] + 6.0 * scale;

    // Scan vertically through the center axis (`x = 0`) from bubble interior down through the
    // `y = half.y` body-to-arrow junction to the `1.5 DIP` rounded tip (`y = tip_y`): every point
    // strictly inside (`< tip_y`) must stay strictly negative (zero positive interior fracture!).
    let mut y = 0.0f32;
    while y < tip_y - 0.5 {
        let d = eval_conjoined_tooltip_sdf([0.0, y], half, r, 1, 0.0, scale);
        assert!(
            d < 0.0,
            "expected strictly negative interior SDF across junction at y={y}, got {d}"
        );
        y += 0.25;
    }

    // Horizontal scan along the exact bottom body edge (`y = half.y`, neck junction): continuous
    // negative core spanning the pointer root with smooth monotonic transition outward.
    for x in [-3.0, -1.5, 0.0, 1.5, 3.0] {
        let d = eval_conjoined_tooltip_sdf([x * scale, half[1]], half, r, 1, 0.0, scale);
        assert!(
            d < -1.0,
            "neck junction must stay strictly negative at x={x} DIP, got {d}"
        );
    }

    // Apex boundary (`[0.0, tip_y]`): `d == 0.0` within floating-point precision, positive outside.
    let d_tip = eval_conjoined_tooltip_sdf([0.0, tip_y], half, r, 1, 0.0, scale);
    assert!(d_tip.abs() < 1e-4, "expected d == 0 at rounded tip apex, got {d_tip}");
    let d_below = eval_conjoined_tooltip_sdf([0.0, tip_y + 1.0], half, r, 1, 0.0, scale);
    assert!((d_below - 1.0).abs() < 1e-3, "expected Euclidean unit gradient outside tip, got {d_below}");

    // Verify offscreen GPU render produces a clean seamless blue tooltip with pointer at 150% DPI.
    let spec = LiquidGlassSpec {
        corner_smoothing: 0.0,
        frost_radius: 0.0,
        refraction: 0.0,
        depth: 0.0,
        dispersion: 0.0,
        splay: 0.0,
        light_intensity: 0.0,
        base_fills: [
            ([0.10, 0.35, 0.92, 0.96], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
            ([0.0; 4], FigmaBlendMode::Normal),
        ],
        inside_stroke: Some((1.0, 0.18, FigmaBlendMode::Normal)),
        cartouche: Some(CartoucheSpec {
            edge: 1,
            offset: 0.0,
            corner_anchored: false,
            compact_tooltip: true,
        }),
        ..LiquidGlassSpec::default()
    };
    let Some((rgba, _renderer, gpu)) = render_view(240, 120, scale, spec, |&spec, _| {
        el().w_full().h_full().fill(Color::WHITE).child(
            MacosOpticalElExt::liquid_glass(
                el().absolute(20.0, 20.0).size(120.0, 24.0).radius(7.0),
                spec,
            ),
        )
    }) else {
        return;
    };
    assert_eq!(precompiled_misses(&gpu.device).unwrap_or(0), 0);
    // Body center `(80, 32) DIP -> (120, 48) px` and bottom junction `(80, 44) DIP -> (120, 66) px`
    // and arrow interior `(80, 47) DIP -> (120, 70) px` must all be consistently blue without dark seams.
    for (py, label) in [(48u32, "body"), (66u32, "junction"), (70u32, "arrow")] {
        let px = px_at(&rgba, 240, 120, py);
        assert!(
            px[2] > 180 && px[0] < 90,
            "expected continuous blue tooltip fill at {label} y={py}, got {px:?}"
        );
    }
}

#[test]
fn squircle_icon_and_analytic_dot_render_cleanly_with_linear_premul_mipmaps() {
    let size = 256u32;
    let mut src = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            src[i] = 255;
            src[i + 1] = 255;
            src[i + 2] = 255;
            src[i + 3] = 255;
        }
    }
    let handle = MipmapIconHandle::from_straight_rgba(size, size, &src);
    let Some((rgba, _renderer, gpu)) =
        render_view(180, 150, 1.5, handle, |handle, _| {
            el().w_full()
                .h_full()
                .fill(Color {
                    r: 0.08,
                    g: 0.09,
                    b: 0.12,
                    a: 1.0,
                })
                .child(
                    MacosOpticalElExt::squircle_icon(
                        el().absolute(38.0, 16.0).size(44.0, 44.0),
                        SquircleIconSpec::new(handle.clone()).with_squircle_mask(true),
                    ),
                )
                .child(
                    MacosOpticalElExt::analytic_dot(
                        el().absolute(58.0, 66.0).size(4.0, 4.0),
                        AnalyticDotSpec::from_color(Color::WHITE),
                    ),
                )
        })
    else {
        return;
    };
    assert_eq!(precompiled_misses(&gpu.device).unwrap_or(0), 0);

    // Center of 44x44 DIP icon (`60 DIP * 1.5 = 90 px`, `38 DIP * 1.5 = 57 px`) is pure bright white.
    let icon_center = px_at(&rgba, 180, 90, 57);
    assert!(
        icon_center[0] >= 250 && icon_center[1] >= 250 && icon_center[2] >= 250,
        "expected pure white squircle icon center, got {icon_center:?}"
    );
    // Analytic dot center (`(60, 68) DIP * 1.5 = (90, 102) px`) must be pure white.
    let dot_center = px_at(&rgba, 180, 90, 102);
    assert!(
        dot_center[0] >= 240 && dot_center[1] >= 240 && dot_center[2] >= 240,
        "expected bright analytic dot center at (90,102), got {dot_center:?}"
    );
    // Pixel well outside the 3px-radius (`4 DIP * 1.5 / 2 = 3 px`) dot stays dark background.
    let outside_dot = px_at(&rgba, 180, 96, 102);
    assert!(
        outside_dot[0] < 100 && outside_dot[1] < 105,
        "expected background outside dot, got {outside_dot:?}"
    );

    // Default SquircleIconSpec disables white inner rim so dark icons show zero bright edge halo.
    let dark_src: Vec<u8> = [22u8, 24, 28, 255].repeat((size * size) as usize);
    let dark_handle = MipmapIconHandle::from_straight_rgba(size, size, &dark_src);
    let Some((dark_rgba, _, _)) = render_view(140, 140, 1.5, dark_handle, |h, _| {
        el().w_full().h_full().fill(Color::BLACK).child(
            MacosOpticalElExt::squircle_icon(
                el().absolute(20.0, 20.0).size(44.0, 44.0),
                SquircleIconSpec::new(h.clone()).with_squircle_mask(true),
            ),
        )
    }) else {
        return;
    };
    let luma_at = |x: u32, y: u32| -> f32 {
        let p = px_at(&dark_rgba, 140, x, y);
        0.2126 * (f32::from(p[0]) / 255.0)
            + 0.7152 * (f32::from(p[1]) / 255.0)
            + 0.0722 * (f32::from(p[2]) / 255.0)
    };
    let inner_luma = luma_at(63, 63);
    let edge_luma = luma_at(35, 63);
    assert!(
        edge_luma <= inner_luma + 0.03,
        "default squircle icon edge luma ({edge_luma:.4}) must not show bright white rim over inner ({inner_luma:.4})"
    );
}

#[test]
fn squircle_icon_generation_encoding_changes_and_stays_finite() {
    use crate::spec::encode_icon_generation_f32;

    let size = 16u32;
    let handle = MipmapIconHandle::from_straight_rgba(
        size,
        size,
        &[200u8, 120, 60, 255].repeat((size * size) as usize),
    );
    let g1 = handle.generation();
    let enc1 = encode_icon_generation_f32(g1);
    assert!(enc1.0.is_finite() && enc1.1.is_finite());

    handle.set_straight_rgba(
        size,
        size,
        &[30u8, 90, 220, 255].repeat((size * size) as usize),
    );
    let g2 = handle.generation();
    assert!(g2 > g1);
    let enc2 = encode_icon_generation_f32(g2);
    assert!(enc2.0.is_finite() && enc2.1.is_finite());
    assert_ne!(enc1, enc2, "updating icon pixels must change effect_data generation words");

    // Verify full 48-bit boundary transitions never emit NaN/Inf.
    for g in [0u64, 1, 2, (1 << 24) - 1, 1 << 24, (1 << 48) - 1] {
        let (lo, hi) = encode_icon_generation_f32(g);
        assert!(lo.is_finite() && hi.is_finite(), "non-finite encoding for generation {g}");
    }
}

#[test]
fn invisible_or_degenerate_optical_sites_are_skipped_cleanly() {
    let spec = LiquidGlassSpec {
        frost_radius: 18.0,
        ..LiquidGlassSpec::default()
    };
    let Some((rgba, _renderer, _gpu)) = render_view(120, 120, 1.5, spec, |s, _| {
        el().w_full()
            .h_full()
            .fill(Color::BLACK)
            .child(
                MacosOpticalElExt::liquid_glass(
                    el().absolute(10.0, 10.0).size(80.0, 80.0).opacity(0.0),
                    *s,
                ),
            )
            .child(
                MacosOpticalElExt::liquid_glass(
                    el().absolute(20.0, 20.0).size(0.0, 40.0),
                    *s,
                ),
            )
    }) else {
        return;
    };
    let center = px_at(&rgba, 120, 50, 50);
    assert!(
        center[0] <= 2 && center[1] <= 2 && center[2] <= 2,
        "skipped optical sites must leave black background untouched, got {center:?}"
    );
}

#[test]
fn optical_compositor_reopen_after_release_gpu_reprepares_ui_and_text() {
    use std::sync::{Arc, Mutex};

    use crate::OpticalCompositor;
    use rune::tooling::{AppSpec, HeadlessStepperConfig};
    use rune::{App, Compositor, Frame, text};

    if Gpu::test_headless().is_none() {
        return;
    }

    struct SharedOptical(Arc<Mutex<OpticalCompositor>>);
    impl<S: 'static> Compositor<S> for SharedOptical {
        fn draws_own(&self) -> bool {
            <OpticalCompositor as Compositor<S>>::draws_own(&self.0.lock().unwrap())
        }
        fn render(&mut self, frame: &mut Frame<'_, S>) {
            self.0.lock().unwrap().render(frame);
        }
        fn release_gpu(&mut self) {
            <OpticalCompositor as Compositor<S>>::release_gpu(&mut self.0.lock().unwrap());
        }
    }

    fn view(_: &(), _: &mut rune::Cx<()>) -> rune::El {
        let spec = LiquidGlassSpec {
            frost_radius: 0.0,
            light_intensity: 0.0,
            base_fills: [
                ([0.08, 0.24, 0.78, 0.96], FigmaBlendMode::Normal),
                ([0.0; 4], FigmaBlendMode::Normal),
                ([0.0; 4], FigmaBlendMode::Normal),
            ],
            ..LiquidGlassSpec::default()
        };
        el().w_full()
            .h_full()
            .fill(Color {
                r: 0.05,
                g: 0.06,
                b: 0.09,
                a: 1.0,
            })
            .child(
                MacosOpticalElExt::liquid_glass(
                    el().absolute(12.0, 12.0)
                        .size(176.0, 72.0)
                        .radius(12.0)
                        .padding(16.0),
                    spec,
                )
                .child(text("Display & Settings").color(Color::WHITE)),
            )
    }

    let make_app = |comp: SharedOptical| {
        App::new(AppSpec::new("optical-compositor-reopen", (200.0, 96.0), || (), view))
            .compositor(comp)
    };

    let shared = Arc::new(Mutex::new(OpticalCompositor::new()));
    let cfg = HeadlessStepperConfig::default().size(200.0, 96.0).scale(1.0);

    let mut s1 = make_app(SharedOptical(Arc::clone(&shared)))
        .headless_stepper(cfg.clone())
        .expect("stepper1");
    let (frame1, _) = s1.step_and_read_rgba().expect("frame1");
    let _ = s1.finish();
    assert!(
        frame1
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 180 && p[1] > 180 && p[2] > 180),
        "pass 1 must render bright text inside optical card"
    );

    // Park GPU just like `.release_gpu_when_closed()` and reopen on a fresh Device/Renderer/Atlas.
    <OpticalCompositor as Compositor<()>>::release_gpu(&mut *shared.lock().unwrap());

    let mut s2 = make_app(SharedOptical(Arc::clone(&shared)))
        .headless_stepper(cfg)
        .expect("stepper2");
    let (frame2, _) = s2.step_and_read_rgba().expect("frame2 after release_gpu");
    let _ = s2.finish();

    let has_blue_card = frame2
        .bytes
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[2] > 140 && p[0] < 80);
    let has_bright_text = frame2
        .bytes
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[0] > 180 && p[1] > 180 && p[2] > 180);
    assert!(has_blue_card, "expected liquid glass card after GPU park/reopen");
    assert!(
        has_bright_text,
        "expected UI text prepared via f.prepare_ui() after GPU park/reopen"
    );
}

#[test]
fn optical_compositor_release_gpu_preserves_shared_device_cache_for_siblings() {
    use std::sync::Arc;

    use crate::compositor::{OpticalCompositor, OpticalPass, shared_cache_for_compositor};
    use crate::{evict_device_cache, precompiled_misses, prewarm_optical_pipelines};
    use rune::Compositor;

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    evict_device_cache(&gpu.device);
    prewarm_optical_pipelines(&gpu.device);

    let cache_b = shared_cache_for_compositor(&gpu.device);
    let _pass_b = OpticalPass::new(&gpu.device, Arc::clone(&cache_b));
    let mut comp_a = OpticalCompositor::new();
    // Simulate Overlay A closing (`release_gpu_when_closed`): must NOT evict live shared cache.
    <OpticalCompositor as Compositor<()>>::release_gpu(&mut comp_a);

    let cache_c = shared_cache_for_compositor(&gpu.device);
    assert!(
        Arc::ptr_eq(&cache_b, &cache_c),
        "releasing one OpticalCompositor must keep the shared SharedOpticalCache intact for siblings and reopened overlays"
    );
    assert_eq!(precompiled_misses(&gpu.device).unwrap_or(0), 0);
}
