use super::*;
use crate::tokens::sizes::{DOCK_CORNER_RADIUS_DIP, POPOVER_CORNER_RADIUS_DIP};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};
use rune::{Cx, Env, Runtime, col, row};

fn maybe_save_qa_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
    if let Ok(dir) = std::env::var("MACOS_KIT_BATCH2_QA_DIR") {
        let path = std::path::PathBuf::from(dir).join(name);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(file) = std::fs::File::create(&path) {
            let writer = std::io::BufWriter::new(file);
            let mut enc = png::Encoder::new(writer, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            if let Ok(mut pw) = enc.write_header() {
                let _ = pw.write_image_data(rgba);
            }
        }
    }
}

#[test]
fn blend_mode_round_trip_covers_all_11_modes() {
    let all = [
        FigmaBlendMode::Normal,
        FigmaBlendMode::Multiply,
        FigmaBlendMode::Screen,
        FigmaBlendMode::Overlay,
        FigmaBlendMode::Darken,
        FigmaBlendMode::Lighten,
        FigmaBlendMode::ColorDodge,
        FigmaBlendMode::LinearBurn,
        FigmaBlendMode::LinearDodge,
        FigmaBlendMode::Luminosity,
        FigmaBlendMode::Saturation,
    ];
    for mode in all {
        let r: macos_optical::FigmaBlendMode = mode.into();
        let back: FigmaBlendMode = r.into();
        assert_eq!(back, mode);
        assert_eq!(r.as_u32(), mode.as_u32());
    }
}

#[test]
fn liquid_glass_specs_match_all_8_tiers_dock_and_reduce_transparency() {
    let light = MacTheme::light();
    let dark = MacTheme::dark();
    let rt_dark = MacTheme::dark().with_reduce_transparency(true);
    let rt_light = MacTheme::light().with_reduce_transparency(true);
    let ext = MacTheme::dark().with_backdrop_mode(GlassBackdropMode::ExternalHostBackdrop);

    for tier in GlassTier::ALL {
        let spec_l = liquid_glass_spec_for_tier(tier, &light, None, 1.0);
        let spec_d = liquid_glass_spec_for_tier(tier, &dark, None, 1.0);
        let spec_rt_d = liquid_glass_spec_for_tier(tier, &rt_dark, None, 1.0);
        let spec_rt_l = liquid_glass_spec_for_tier(tier, &rt_light, None, 1.0);
        let spec_ext = liquid_glass_spec_for_tier(tier, &ext, None, 1.0);

        assert!(!spec_l.reduce_transparency);
        assert!(spec_d.dark_mode);
        assert!(spec_rt_d.reduce_transparency);
        assert!(!spec_rt_d.needs_backdrop());
        assert!(!spec_rt_d.needs_pyramid());
        assert!(spec_rt_d.base_fills[0].0[3] >= 0.95);
        assert!(spec_rt_l.base_fills[0].0[3] >= 0.95);
        assert_eq!(spec_ext.frost_radius, 0.0);
        assert!(!spec_ext.needs_pyramid());
    }

    // SmallTinted includes White Backing (#FFF@0.94) + accent LINEAR_BURN.
    let tinted = liquid_glass_spec_for_tier(GlassTier::SmallTinted, &light, None, 1.0);
    assert_eq!(tinted.base_fills[1].1, macos_optical::FigmaBlendMode::Normal);
    assert!((tinted.base_fills[1].0[3] - 0.94).abs() < 1e-5);
    assert_eq!(tinted.base_fills[2].1, macos_optical::FigmaBlendMode::LinearBurn);

    // SmallInactive disables refraction & frost completely.
    let inactive = liquid_glass_spec_for_tier(GlassTier::SmallInactive, &light, None, 1.0);
    assert_eq!(inactive.frost_radius, 0.0);
    assert_eq!(inactive.refraction, 0.0);
    assert_eq!(inactive.depth, 0.0);
    assert!((inactive.corner_smoothing - 1.0).abs() < 1e-6);

    // MagnifyLens optical parameters & hollow shadow.
    let lens = liquid_glass_spec_for_tier(GlassTier::MagnifyLens, &light, None, 1.0);
    assert_eq!(lens.frost_radius, 0.0);
    assert!((lens.refraction - 0.90).abs() < 1e-6);
    assert!((lens.depth - 4.0).abs() < 1e-6);
    assert!((lens.splay - 0.20).abs() < 1e-6);
    assert_eq!(lens.hollow_shadow, Some((7.0, 6.0)));
    assert_eq!(
        lens.inside_stroke,
        Some((0.5, 0.22, macos_optical::FigmaBlendMode::LinearBurn))
    );
    let lens_dark = liquid_glass_spec_for_tier(GlassTier::MagnifyLens, &dark, None, 1.0);
    assert_eq!(
        lens_dark.inside_stroke,
        Some((0.5, 0.14, macos_optical::FigmaBlendMode::LinearDodge))
    );
    assert!(lens.inner_shadows[0].is_some() && lens.inner_shadows[1].is_some());
    assert!((lens.inner_shadows[0].unwrap().offset_y + 2.5).abs() < 1e-6);
    assert!((lens.inner_shadows[1].unwrap().offset_y - 2.5).abs() < 1e-6);
    assert!((lens.inner_shadows[0].unwrap().spread + 2.0).abs() < 1e-6);

    // Dock preset uses exact `(0, ±2.5) r=1.5 sp=-2.5 #808080 LD` specular bars.
    let dock = liquid_glass_spec_for_preset(DOCK_GLASS_PRESET, &dark, None, 1.0);
    assert!((dock.frost_radius - 16.0).abs() < 1e-6);
    assert!((dock.light_intensity - 0.10).abs() < 1e-6);
    assert!((dock.inner_shadows[0].unwrap().offset_y + 2.5).abs() < 1e-6);
    assert!((dock.inner_shadows[1].unwrap().offset_y - 2.5).abs() < 1e-6);
}

#[test]
fn liquid_glass_and_material_honor_backdrop_mode_and_reduce_transparency() {
    let in_win = MacTheme::dark().with_backdrop_mode(GlassBackdropMode::InWindowBlur);
    let ext_host = MacTheme::dark().with_backdrop_mode(GlassBackdropMode::ExternalHostBackdrop);
    let red_trans = MacTheme::dark().with_reduce_transparency(true);

    let g_in = liquid_glass_gradient(GlassTier::Popover, &in_win);
    assert!(g_in.0.a >= 0.75 && g_in.0.a < 0.90);
    let g_rt = liquid_glass_gradient(GlassTier::Popover, &red_trans);
    assert!(g_rt.0.a >= 0.95 && g_rt.1.a >= 0.95);

    let mat_rt = material_fill(MaterialThickness::UltraThin, true, true);
    assert!(mat_rt.a >= 0.95);

    fn view(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let card = apply_liquid_glass_with_spec(
            el().size(180.0, 100.0),
            theme,
            GlassTier::Popover,
            POPOVER_CORNER_RADIUS_DIP,
            Some(CartoucheSpec {
                edge: 1,
                offset: 0.0,
                corner_anchored: false,
                compact_tooltip: false,
            }),
            1.0,
        );
        let shadowed = apply_elevation_shadow(card, FloatingElevation::Popover, theme.dark);
        let wrapped = shadow_wrapper_default(shadowed);
        let dock = apply_liquid_glass_dock(el().size(200.0, 55.0), theme, DOCK_CORNER_RADIUS_DIP);
        let lens = apply_magnify_lens(el().size(39.0, 24.0), theme, 12.0, 1.0, true);
        let mat = apply_material_with_radius(
            el().size(120.0, 40.0),
            theme,
            MaterialThickness::UltraThick,
            10.0,
        );
        let bento = apply_bento_card(el().size(120.0, 40.0).radius(10.0), true, theme);
        let ctrl = apply_control_bg(
            el().size(80.0, 24.0).radius(6.0),
            ControlBgRole::Prominent,
            ControlState::Focus,
            false,
            true,
            theme,
        );
        let search = apply_toolbar_focus_ring(
            apply_liquid_glass(el().size(130.0, 24.0).radius(12.0), GlassTier::Small, theme),
            true,
            Some(12.0),
            theme,
        );
        let edge_hard = apply_scroll_edge_hard(el().size(120.0, 28.0), true, theme);
        let edge_soft = apply_scroll_edge_soft(el().size(120.0, 28.0), theme, true);
        let sidebar = apply_sidebar_material(el().size(120.0, 60.0), theme, 12.0);
        let vib = apply_vibrant_blend(
            el().size(60.0, 20.0).radius(6.0),
            theme,
            theme.accent_vibrant().alpha(0.35),
            if theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            },
        );
        let hud = apply_elevation_shadow_level(
            el().size(80.0, 28.0).radius(14.0).fill(theme.window_bg()),
            theme,
            ShadowElevation::Hud,
        );
        let subtle = apply_subtle_shadow(
            el().size(40.0, 20.0).radius(10.0).fill(theme.window_bg()),
            theme.dark,
        );
        col()
            .child(wrapped)
            .child(dock)
            .child(lens)
            .child(mat)
            .child(bento)
            .child(ctrl)
            .child(search)
            .child(edge_hard)
            .child(edge_soft)
            .child(sidebar)
            .child(vib)
            .child(hud)
            .child(subtle)
    }

    for th in [in_win, ext_host, red_trans, MacTheme::light()] {
        let mut rt = Runtime::new(th, view, (420.0, 720.0), Env::new(th.dark, 1.5));
        rt.frame(0.0);
        assert!(!rt.instances.is_empty());
    }
}

#[test]
fn offscreen_gpu_all_8_tiers_magnify_lens_progressive_blur_and_reduce_transparency() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos-kit materials GPU test: skipping (no headless adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // 1. Render all 8 GlassTiers + Dock + MagnifyLens + ScrollEdgeSoft + SidebarDualBlur +
    //    UltraThick Material + VibrantBlend + Focus Rings over a split stripe backdrop.
    fn showcase_view(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let backdrop = row()
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .child(el().w(160.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
            .child(el().w(160.0).h_full().fill(srgb_rgba(0, 136, 255, 1.0)))
            .child(el().w(160.0).h_full().fill(srgb_rgba(255, 56, 60, 1.0)))
            .child(el().grow(1.0).h_full().fill(srgb_rgba(22, 24, 30, 1.0)));

        let mut tiers_row = row().gap(8.0);
        for tier in GlassTier::ALL {
            let cartouche = if tier == GlassTier::Popover {
                Some(CartoucheSpec {
                    edge: 1,
                    offset: 0.0,
                    corner_anchored: false,
                    compact_tooltip: false,
                })
            } else {
                None
            };
            let tile = apply_liquid_glass_with_spec(
                el().size(64.0, 44.0),
                theme,
                tier,
                if tier == GlassTier::Popover { 14.0 } else { 12.0 },
                cartouche,
                1.0,
            );
            tiers_row = tiers_row.child(tile);
        }

        let dock = apply_liquid_glass_dock(el().size(180.0, 52.0), theme, DOCK_CORNER_RADIUS_DIP);
        let lens = apply_magnify_lens(el().size(52.0, 30.0), theme, 15.0, 1.0, true);
        let ultra = apply_material_with_radius(
            el().size(96.0, 44.0),
            theme,
            MaterialThickness::UltraThick,
            8.0,
        );
        let sidebar = apply_sidebar_material(el().size(110.0, 44.0), theme, 12.0);
        let scroll_soft = apply_scroll_edge_soft(el().size(110.0, 44.0), theme, true);
        let vib = apply_vibrant_blend(
            el().size(72.0, 28.0).radius(8.0),
            theme,
            theme.accent_vibrant().alpha(0.85),
            if theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            },
        );
        let focus_box = apply_focus_ring_state(
            el().size(84.0, 24.0)
                .radius(6.0)
                .fill(theme.window_bg()),
            true,
            Some(6.0),
            theme,
        );
        let toolbar_focus = apply_toolbar_focus_ring(
            apply_liquid_glass(el().size(110.0, 24.0).radius(12.0), GlassTier::Small, theme),
            true,
            Some(12.0),
            theme,
        );

        el().w_full()
            .h_full()
            .child(backdrop)
            .child(
                col()
                    .padding(18.0)
                    .gap(16.0)
                    .child(tiers_row)
                    .child(row().gap(14.0).child(dock).child(lens).child(ultra))
                    .child(
                        row()
                            .gap(14.0)
                            .child(sidebar)
                            .child(scroll_soft)
                            .child(vib)
                            .child(focus_box)
                            .child(toolbar_focus),
                    ),
            )
    }

    for (tag, theme) in [
        ("materials_light.png", MacTheme::light()),
        ("materials_dark.png", MacTheme::dark()),
        (
            "materials_dark_rt.png",
            MacTheme::dark().with_reduce_transparency(true),
        ),
        (
            "materials_light_rt.png",
            MacTheme::light().with_reduce_transparency(true),
        ),
    ] {
        let mut rt = Runtime::new(theme, showcase_view, (640.0, 260.0), Env::new(theme.dark, 1.5));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let pw = (640.0_f32 * 1.5).round() as u32;
        let ph = (260.0_f32 * 1.5).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let rgba = target.read(&gpu.device);
        assert_eq!(rgba.len(), (pw * ph * 4) as usize);
        assert!(
            rgba.as_chunks::<4>().0.iter().any(|px| px[0] != px[1] || px[1] != px[2]),
            "rendered frame should contain chromatic content"
        );
        maybe_save_qa_png(tag, pw, ph, &rgba);
    }

    // 2. Verify Reduce Transparency renders opaque matte (>= 0.95 alpha) on transparent canvas.
    fn rt_matte_probe(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        el().w_full().h_full().child(apply_liquid_glass_with_spec(
            el().absolute(20.0, 20.0).size(80.0, 50.0),
            theme,
            GlassTier::Popover,
            14.0,
            None,
            1.0,
        ))
    }
    for dark in [false, true] {
        let th = MacTheme::light()
            .with_dark(dark)
            .with_reduce_transparency(true);
        let mut rt = Runtime::new(th, rt_matte_probe, (120.0, 90.0), Env::new(dark, 1.0));
        rt.set_transparent(true);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let target = Offscreen::new(&gpu.device, 120, 90);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let rgba = target.read(&gpu.device);
        let center_a = rgba[(45 * 120 + 60) * 4 + 3];
        assert!(
            center_a >= 242,
            "Reduce Transparency matte alpha must be >= 0.95 (~242), got {center_a} (dark={dark})"
        );
        let corner_a = rgba[3];
        assert_eq!(corner_a, 0, "outer transparent background must remain 0");
    }

    // 3. Zero precompiled shader cache misses (BLAKE3 lock integrity gate).
    if let Some(misses) = precompiled_misses(&gpu.device) {
        assert_eq!(
            misses, 0,
            "all built-in shaders must hit precompiled DXBC/Metal cache with 0 misses"
        );
    }
    if let Some(misses) = macos_optical::precompiled_misses(&gpu.device) {
        assert_eq!(
            misses, 0,
            "all optical shaders must hit precompiled DXBC/Metal cache with 0 misses"
        );
    }
}

#[test]
fn frame0_density_tiers_melt_high_contrast_stripes_with_zero_bleed_and_instant_shadow_wrapper() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos-kit Frame-0 density GPU test: skipping (no headless adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    #[derive(Clone, Copy)]
    struct ProbeState {
        theme: MacTheme,
        tier: OpticalDensityTier,
    }

    fn probe_view(st: &ProbeState, _: &mut Cx<ProbeState>) -> El {
        // High-contrast 4px alternating pure-white / near-black bars simulating dense text strokes.
        let mut bars = col().absolute(0.0, 0.0).w_full().h_full();
        for idx in 0..45 {
            let c = if idx % 2 == 0 {
                srgb_rgba(255, 255, 255, 1.0)
            } else {
                srgb_rgba(14, 16, 22, 1.0)
            };
            bars = bars.child(el().w_full().h(4.0).fill(c));
        }
        let card = apply_density_glass(
            el().size(180.0, 96.0),
            st.tier,
            16.0,
            None,
            &st.theme,
        );
        let shadowed = apply_elevation_shadow(card, FloatingElevation::Popover, st.theme.dark);
        let wrapped = shadow_wrapper_default(shadowed);
        el().w_full()
            .h_full()
            .child(bars)
            .child(el().absolute(34.0, 6.0).child(wrapped))
    }

    for tier in [
        OpticalDensityTier::FloatingMenuAndPopover,
        OpticalDensityTier::ModalPanelAndSheet,
        OpticalDensityTier::SystemAlert,
    ] {
        let st = ProbeState {
            theme: MacTheme::dark(),
            tier,
        };
        let mut rt = Runtime::new(st, probe_view, (320.0, 180.0), Env::new(true, 1.0));
        // Frame 0 ONLY: verify shadow_wrapper has zero fade-in delay and blur+tint are 100% locked.
        rt.frame(0.0);
        let target = Offscreen::new(&gpu.device, 320, 180);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let rgba = target.read(&gpu.device);

        // Sample vertical column right through the center of the overlay card (x = 160, y = 70..110).
        let mut min_luma = 255u8;
        let mut max_luma = 0u8;
        for y in 70..110 {
            let off = (y * 320 + 160) * 4;
            let luma = ((u16::from(rgba[off]) * 54
                + u16::from(rgba[off + 1]) * 183
                + u16::from(rgba[off + 2]) * 19)
                >> 8) as u8;
            min_luma = min_luma.min(luma);
            max_luma = max_luma.max(luma);
        }
        let ripple = max_luma.saturating_sub(min_luma);
        assert!(
            ripple <= 6,
            "Frame-0 {tier:?} failed to melt 4px white/black bars: luma ripple={ripple} (min={min_luma}, max={max_luma})"
        );
        // Also confirm dark density tint took effect immediately on Frame 0 (not raw average ~135).
        assert!(
            max_luma <= 88,
            "Frame-0 {tier:?} dark tint missing or faded on Frame 0: max_luma={max_luma}"
        );
    }
}

#[test]
fn single_layer_focus_ring_geometry_colors_and_zero_gap_gpu_pixels() {
    // 1. Exact geometry constants & concentric outer radius `r_ring = r_box + 3.0 DIP`.
    assert_eq!(FOCUS_BORDER_WIDTH_DIP, 1.0);
    assert!((FOCUS_BORDER_ALPHA - 0.88).abs() < 1e-6);
    assert_eq!(FOCUS_RING_OUTER_SPREAD_DIP, 3.0);
    assert_eq!(FOCUS_RING_OFFSET_DIP, 0.0);
    assert_eq!(focus_ring_outer_radius_dip(0.0), 0.0);
    assert_eq!(focus_ring_outer_radius_dip(-4.0), 0.0);
    assert_eq!(focus_ring_outer_radius_dip(f32::NAN), 0.0);
    assert!((focus_ring_outer_radius_dip(6.0) - 9.0).abs() < 1e-6);
    assert!((focus_ring_outer_radius_dip(8.0) - 11.0).abs() < 1e-6);
    assert!((focus_ring_outer_radius_dip(12.0) - 15.0).abs() < 1e-6);

    // 2. Dynamic `theme.accent_color()` focused border (`@ 0.88`) and Dark/Light outer halo tokens
    //    (Tahoe Blue `#0091FF` Dark / `#0088FF` Light by default, dynamically following all 13 `MacAccent`s).
    let dark = MacTheme::dark();
    let light = MacTheme::light();
    let dark_hc = MacTheme::dark().with_high_contrast(true);
    let purple = MacTheme::light().with_accent(crate::tokens::colors::MacAccent::Purple);
    assert_eq!(focus_border_color(&dark, false), dark.accent_color().alpha(0.88));
    assert_eq!(focus_border_color(&light, false), light.accent_color().alpha(0.88));
    assert_eq!(focus_border_color(&purple, false), purple.accent_color().alpha(0.88));
    assert!((focus_border_color(&dark_hc, false).a - 1.0).abs() < 1e-6);
    assert_eq!(focus_ring_halo_color(&dark, false), dark.accent_color().alpha(0.42));
    assert_eq!(focus_ring_halo_color(&light, false), light.accent_color().alpha(0.36));
    assert_eq!(focus_ring_halo_color(&purple, false), purple.accent_color().alpha(0.36));

    // 3. GPU pixel-level verification: border at y = 20 (`d in [-1, 0)`) and single uniform
    //    halo at y = 17, 18, 19 (`d in [0, +3)`) meet with ZERO dark gap, ZERO inner grey
    //    border, and ZERO secondary bright cyan ridge.
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn probe_focus_ring(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let bg = if theme.dark {
            srgb_rgba(20, 22, 29, 1.0)
        } else {
            srgb_rgba(248, 247, 244, 1.0)
        };
        let fill = if theme.dark {
            srgb_rgba(34, 36, 46, 0.96)
        } else {
            srgb_rgba(255, 255, 255, 0.98)
        };
        // Deliberately seed a resting grey-white border first to prove `apply_input_focus_ring`
        // replaces it completely instead of stacking a grey inner border under blue.
        let resting_grey = if theme.dark {
            srgb_rgba(255, 255, 255, 0.40)
        } else {
            srgb_rgba(0, 0, 0, 0.40)
        };
        let field = apply_input_focus_ring(
            el().key("focused-probe")
                .absolute(20.0, 20.0)
                .size(120.0, 28.0)
                .continuous_corners()
                .radius(8.0)
                .fill(fill)
                .border(1.0, resting_grey),
            true,
            false,
            8.0,
            theme,
        );
        el().w_full().h_full().fill(bg).child(field)
    }

    for theme in [dark, light] {
        let mut rt = Runtime::new(theme, probe_focus_ring, (160.0, 68.0), Env::new(theme.dark, 1.0));
        rt.frame(0.0);
        let target = Offscreen::new(&gpu.device, 160, 68);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let rgba = target.read(&gpu.device);
        let px = |x: usize, y: usize| -> [u8; 4] {
            let off = (y * 160 + x) * 4;
            [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
        };

        let bg_px = px(80, 10);
        let fill_px = px(80, 34);
        let border_px = px(80, 20);
        let halo_outer = px(80, 17);
        let halo_mid = px(80, 18);
        let halo_inner = px(80, 19);
        let inside_adj = px(80, 21);

        // Border row (`y = 20`) must be vivid blue (`b > r + 100`), never residual grey!
        assert!(
            border_px[2] > border_px[0].saturating_add(100),
            "focused border must replace grey stroke with #007AFF@0.88 (dark={}): {border_px:?}",
            theme.dark
        );
        // Row immediately inside border (`y = 21`) must match box fill (no extra inset ring).
        assert!(
            inside_adj[2].abs_diff(fill_px[2]) <= 3 && inside_adj[0].abs_diff(fill_px[0]) <= 3,
            "row inside focused border must be clean fill (dark={}): inside={inside_adj:?} fill={fill_px:?}",
            theme.dark
        );
        // All 3 outer halo pixels (`y = 17, 18, 19`) must be uniform translucent blue with
        // zero dark gap and zero floating cyan ridge (`max channel diff <= 2`).
        for (label, sample) in [
            ("outer(y=17)", halo_outer),
            ("mid(y=18)", halo_mid),
            ("inner(y=19)", halo_inner),
        ] {
            assert!(
                sample[2] > sample[0].saturating_add(30),
                "halo {label} must be blue-tinted (dark={}): {sample:?} vs bg={bg_px:?}",
                theme.dark
            );
            assert!(
                sample[0].abs_diff(halo_mid[0]) <= 2
                    && sample[1].abs_diff(halo_mid[1]) <= 2
                    && sample[2].abs_diff(halo_mid[2]) <= 2,
                "halo must be strictly single-layer uniform with zero gap/ridge (dark={}): outer={halo_outer:?} mid={halo_mid:?} inner={halo_inner:?}",
                theme.dark
            );
        }
        // Outside `d >= +3.0 DIP` (`y = 16`) must return to clean background.
        let outside_px = px(80, 16);
        assert!(
            outside_px[0].abs_diff(bg_px[0]) <= 2
                && outside_px[1].abs_diff(bg_px[1]) <= 2
                && outside_px[2].abs_diff(bg_px[2]) <= 2,
            "row outside +3.0 DIP halo must be clean background (dark={}): outside={outside_px:?} bg={bg_px:?}",
            theme.dark
        );
    }
}

#[test]
fn liquid_glass_low_presence_0002_vs_0000_within_one_lsb() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    let render_case = |renderer: &mut Renderer, presence: f32, dark: bool, lens_mode: bool| -> Vec<u8> {
        let theme = MacTheme::light().with_dark(dark);
        let mut rt = Runtime::new(
            (theme, presence, lens_mode),
            |&(ref th, p, is_lens), _| {
                let bg_left = srgb_rgba(24, 108, 224, 1.0);
                let bg_right = srgb_rgba(242, 184, 48, 1.0);
                let mut root = el()
                    .size(120.0, 80.0)
                    .fill(bg_left)
                    .child(el().absolute(60.0, 0.0).size(60.0, 80.0).fill(bg_right));
                let patch = el().absolute(24.0, 16.0).size(72.0, 48.0);
                let glass = if is_lens {
                    apply_magnify_lens_for_component(
                        patch,
                        th,
                        OpticalComponentKind::Switch,
                        24.0,
                        p,
                        true,
                        [1.0, 1.0, 0.0, 0.0],
                    )
                } else {
                    apply_liquid_glass_for_component(
                        patch,
                        th,
                        GlassTier::Small,
                        OpticalComponentKind::GlassButton,
                        18.0,
                        None,
                        p,
                        [1.0, 1.0, 0.0, 0.0],
                    )
                };
                root = root.child(glass);
                root
            },
            (120.0, 80.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let target = Offscreen::new(&gpu.device, 120, 80);
        macos_optical::render_runtime_to_offscreen(
            renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        target.read(&gpu.device)
    };

    for dark in [false, true] {
        for lens_mode in [false, true] {
            let p0 = render_case(&mut renderer, 0.0, dark, lens_mode);
            let p002 = render_case(&mut renderer, 0.002, dark, lens_mode);
            let max_diff = p0
                .iter()
                .zip(p002.iter())
                .map(|(&a, &b)| a.abs_diff(b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 1,
                "presence=0.002 vs 0.000 popped > 1 LSB (dark={dark}, lens_mode={lens_mode}): max_diff={max_diff}"
            );
        }
    }
}
