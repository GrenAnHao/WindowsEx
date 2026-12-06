use macos_kit::controls::{MacColorWheel, MacSwitch};
use macos_kit::materials::{
    apply_liquid_glass_dock, apply_liquid_glass_with_spec, apply_magnify_lens,
};
use macos_kit::theme::{ControlState, MacTheme};
use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::tokens::glass::GlassTier;
use macos_kit::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, DOCK_CORNER_RADIUS_DIP, MENU_CORNER_RADIUS_DIP,
    SwitchSizeMetrics,
};
use macos_kit::{OpticalComponentKind, OpticalTuningHandle};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer};
use rune::{Color, Cx, El, el};

use super::harness::*;

#[test]
fn magnify_lens_clear_center_and_snell_refraction() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping GPU test 1 (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let metrics = SwitchSizeMetrics::for_size(ControlSize::Large);
    let (_, clicked_off) = MacSwitch::knob_geometries(metrics, false);
    assert!(
        (clicked_off[0] - (-6.5)).abs() < 0.01,
        "Large switch clicked overhang should be -6.5 DIP, got {}",
        clicked_off[0]
    );

    // Part A: `scale = 4.0` over bright `#F8F7F4` checking hollow shadow zero-muddying center (< 2 LSB)
    // on standalone `MagnifyLens` AND real pressed `MacSwitch` (Off & On) with hollow shadow outside.
    let clear_frame = render_offscreen(
        &gpu,
        &mut renderer,
        (clicked_off[2], clicked_off[3]),
        |&(lens_w, lens_h), _| {
            let light = MacTheme::light().with_dpi_scale(4.0);
            let sw_metrics = SwitchSizeMetrics::for_size(ControlSize::Large);
            let bare_track_fill = Color::BLACK.alpha(0.85 * 0.19);
            el().w_full()
                .h_full()
                .fill(paper_white())
                // 1) Pure MagnifyLens with exact Large pressed switch dimensions directly over #F8F7F4.
                .child(apply_magnify_lens(
                    el().absolute(24.0, 24.0).size(lens_w, lens_h),
                    &light,
                    CAPSULE_RADIUS_DIP,
                    1.0,
                    true,
                ))
                // 2) Bare pressed Off track reference (no knob) at (110, 28).
                .child(
                    el().absolute(110.0, 28.0)
                        .size(sw_metrics.track_width, sw_metrics.track_height)
                        .radius(CAPSULE_RADIUS_DIP)
                        .continuous_corners()
                        .fill(bare_track_fill),
                )
                // 3) Real pressed MacSwitch (Off) at (200, 28).
                .child(
                    el().absolute(200.0, 28.0).child(
                        MacSwitch::new(false)
                            .key("qa-sw-off-pressed")
                            .label("Off Pressed")
                            .hide_label()
                            .size(ControlSize::Large)
                            .state(ControlState::Pressed)
                            .build(&light),
                    ),
                )
                // 4) Real pressed MacSwitch (On) at (290, 28).
                .child(
                    el().absolute(290.0, 28.0).child(
                        MacSwitch::new(true)
                            .key("qa-sw-on-pressed")
                            .label("On Pressed")
                            .hide_label()
                            .size(ControlSize::Large)
                            .state(ControlState::Pressed)
                            .build(&light),
                    ),
                )
        },
        (380.0, 96.0),
        RenderOpts {
            scale: 4.0,
            dark: false,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_01_magnify_lens_clear_4x.png",
        clear_frame.pw,
        clear_frame.ph,
        &clear_frame.px,
    );

    let bg = clear_frame.px_at(8, 8);
    assert_eq!(
        &bg[..3],
        &[PAPER_WHITE_RGB.0, PAPER_WHITE_RGB.1, PAPER_WHITE_RGB.2],
        "expected bare #F8F7F4 paper backdrop"
    );

    // Center of MagnifyLens at (24 + lens_w/2, 24 + lens_h/2) * 4.0:
    let cx = ((24.0 + clicked_off[2] * 0.5) * 4.0).round() as u32;
    let cy = ((24.0 + clicked_off[3] * 0.5) * 4.0).round() as u32;
    let lens_center = clear_frame.px_at(cx, cy);
    for ch in 0..3 {
        let delta = bg[ch].abs_diff(lens_center[ch]);
        assert!(
            delta < 2,
            "MagnifyLens center over #F8F7F4 muddied channel {ch} by {delta} LSB (bg={bg:?}, center={lens_center:?})"
        );
    }

    // Hollow drop shadow outside below the lens (offset +7.0 DIP = +28 px below bottom edge) MUST darken #F8F7F4.
    let shadow_y = ((24.0 + clicked_off[3] + 6.5) * 4.0).round() as u32;
    let lens_shadow = clear_frame.px_at(cx, shadow_y);
    assert!(
        lens_shadow[0] < bg[0].saturating_sub(2),
        "expected visible hollow shadow below MagnifyLens over #F8F7F4, got {lens_shadow:?} vs bg={bg:?}"
    );

    // Real pressed MacSwitch (Off): interior center over track must NOT be darkened by solid shadow
    // compared to bare pressed track (hollow shadow leaves interior crystal clear, slight white glaze lifts it).
    let bare_track_px = clear_frame.px_at(((110.0 + 23.0) * 4.0) as u32, ((28.0 + 14.0) * 4.0) as u32);
    let sw_lens_cx = ((200.0 + clicked_off[0] + clicked_off[2] * 0.5) * 4.0).round() as u32;
    let sw_lens_cy = ((28.0 + metrics.track_height * 0.5) * 4.0).round() as u32;
    let sw_lens_center = clear_frame.px_at(sw_lens_cx, sw_lens_cy);
    for ch in 0..3 {
        assert!(
            sw_lens_center[ch] + 1 >= bare_track_px[ch],
            "Real MacSwitch pressed MagnifyLens center darkened channel {ch} below bare track (center={sw_lens_center:?}, bare_track={bare_track_px:?})"
        );
    }
    let sw_shadow_y = ((28.0 + clicked_off[1] + clicked_off[3] + 6.5) * 4.0).round() as u32;
    let sw_shadow = clear_frame.px_at(sw_lens_cx, sw_shadow_y);
    assert!(
        sw_shadow[0] < bg[0].saturating_sub(2),
        "expected visible hollow shadow below real pressed MacSwitch, got {sw_shadow:?}"
    );

    // Part B: Sharp blue/white split backdrop at `scale = 2.0` proving Snell refraction >= 1.5 px
    // on BOTH standalone `apply_magnify_lens` AND real pressed `MacSwitch` overhanging the split!
    let split_frame = render_offscreen(
        &gpu,
        &mut renderer,
        (clicked_off[2], clicked_off[3]),
        |&(lens_w, lens_h), _| {
            let light = MacTheme::light().with_dpi_scale(2.0);
            let dark = MacTheme::dark().with_dpi_scale(2.0);
            el().w_full()
                .h_full()
                .fill(paper_white())
                // Top band: sharp vertical split at x = 42.0 DIP (84 px @ 2x) -> 2.0 DIP inside lens left edge (x = 40.0).
                .child(el().absolute(0.0, 0.0).size(42.0, 80.0).fill(sharp_blue()))
                .child(apply_magnify_lens(
                    el().absolute(40.0, 22.0).size(lens_w, lens_h),
                    &light,
                    8.0,
                    1.0,
                    true,
                ))
                // Top-right band: real pressed MacSwitch (Off) positioned at x = 146.5 DIP so its
                // `-6.5 DIP` MagnifyLens left edge lands at x = 140.0 DIP, straddling a blue/white split at x = 142.0 DIP.
                .child(el().absolute(120.0, 0.0).size(22.0, 80.0).fill(sharp_blue()))
                .child(
                    el().absolute(146.5, 26.0).child(
                        MacSwitch::new(false)
                            .key("qa-sw-snell-split")
                            .label("Snell Split")
                            .hide_label()
                            .size(ControlSize::Large)
                            .state(ControlState::Pressed)
                            .build(&light),
                    ),
                )
                // Bottom dark split band for visual inspection over dark/colorful backdrop.
                .child(
                    el().absolute(0.0, 80.0)
                        .size(260.0, 80.0)
                        .fill(srgb_rgba(22, 24, 30, 1.0)),
                )
                .child(el().absolute(0.0, 80.0).size(42.0, 80.0).fill(sharp_blue()))
                .child(apply_magnify_lens(
                    el().absolute(40.0, 102.0).size(lens_w, lens_h),
                    &dark,
                    8.0,
                    1.0,
                    true,
                ))
                .child(
                    el().absolute(146.5, 106.0).child(
                        MacSwitch::new(true)
                            .key("qa-sw-dark-pressed")
                            .label("Dark Pressed")
                            .hide_label()
                            .size(ControlSize::Large)
                            .state(ControlState::Pressed)
                            .build(&dark),
                    ),
                )
        },
        (260.0, 160.0),
        RenderOpts {
            scale: 2.0,
            dark: false,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_01_magnify_lens_snell_split_2x.png",
        split_frame.pw,
        split_frame.ph,
        &split_frame.px,
    );

    // Measure Snell refraction shift at `y = (22 + lens_h/2) * 2 = 80 px`:
    // Without refraction, `x = 80..84` are pure blue (`r < 20, b > 230`).
    // With Snell inward refraction (`refraction = 0.90, depth = 4.0`), white (`#F8F7F4`) is pulled left across `x = 84` into `x = 80..84`!
    let probe_y = ((22.0 + clicked_off[3] * 0.5) * 2.0).round() as u32;
    let outside_blue = split_frame.px_at(70, probe_y);
    assert!(
        outside_blue[0] < 20 && outside_blue[2] > 230,
        "expected pure blue backdrop outside lens at (70, {probe_y}), got {outside_blue:?}"
    );
    let mut shifted_px_lens = 0u32;
    for x in 80..84 {
        let p = split_frame.px_at(x, probe_y);
        if p[0] > 170 && p[1] > 170 {
            shifted_px_lens += 1;
        }
    }
    assert!(
        shifted_px_lens >= 2,
        "MagnifyLens Snell bevel shift must be >= 1.5 px (>= 2 shifted px in 80..84), got {shifted_px_lens}"
    );

    // Verify measurable Snell bevel shift on the real pressed `MacSwitch` overhang at x = 280..284 (140..142 DIP @ 2x):
    let sw_y = ((26.0 + metrics.track_height * 0.5) * 2.0).round() as u32;
    let mut shifted_px_switch = 0u32;
    for x in 280..284 {
        let p = split_frame.px_at(x, sw_y);
        if p[0] > 170 && p[1] > 170 {
            shifted_px_switch += 1;
        }
    }
    assert!(
        shifted_px_switch >= 2,
        "Real pressed MacSwitch MagnifyLens Snell shift must be >= 1.5 px (>= 2 shifted px in 280..284), got {shifted_px_switch}"
    );
}

#[test]
fn specular_rim_linear_dodge_and_conic_wheel() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping GPU test 2 (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // Render Menu, Dock, and Small over controlled mid-slate `#3A3D45` (top half, Dark) AND
    // bright `#F8F7F4` (bottom half, Light), plus `MacColorWheel` (full & selected-swatch variants).
    let frame = render_offscreen(
        &gpu,
        &mut renderer,
        (),
        |_, _| {
            let dark = MacTheme::dark().with_dpi_scale(2.0);
            let light = MacTheme::light().with_dpi_scale(2.0);

            el().w_full()
                .h_full()
                .child(
                    el().absolute(0.0, 0.0)
                        .size(640.0, 140.0)
                        .fill(mid_slate()),
                )
                .child(
                    el().absolute(0.0, 140.0)
                        .size(640.0, 140.0)
                        .fill(paper_white()),
                )
                // Dark half (y = 24..104): Menu, Dock, Small, ColorWheel (64 DIP full + 28 DIP ring)
                .child(apply_liquid_glass_with_spec(
                    el().absolute(20.0, 24.0).size(140.0, 80.0),
                    &dark,
                    GlassTier::Menu,
                    MENU_CORNER_RADIUS_DIP,
                    None,
                    1.0,
                ))
                .child(apply_liquid_glass_dock(
                    el().absolute(180.0, 36.0).size(160.0, 56.0),
                    &dark,
                    DOCK_CORNER_RADIUS_DIP,
                ))
                .child(apply_liquid_glass_with_spec(
                    el().absolute(360.0, 36.0).size(140.0, 56.0),
                    &dark,
                    GlassTier::Small,
                    18.0,
                    None,
                    1.0,
                ))
                .child(
                    el().absolute(528.0, 28.0).child(
                        MacColorWheel::new("qa-wheel-full")
                            .diameter(64.0)
                            .build(&dark),
                    ),
                )
                .child(
                    el().absolute(598.0, 46.0).child(
                        MacColorWheel::new("qa-wheel-ring-dark")
                            .color(Some(srgb_rgba(0, 145, 255, 1.0)))
                            .build(&dark),
                    ),
                )
                // Light half (y = 164..244): Menu, Dock, Small, ColorWheel
                .child(apply_liquid_glass_with_spec(
                    el().absolute(20.0, 164.0).size(140.0, 80.0),
                    &light,
                    GlassTier::Menu,
                    MENU_CORNER_RADIUS_DIP,
                    None,
                    1.0,
                ))
                .child(apply_liquid_glass_dock(
                    el().absolute(180.0, 176.0).size(160.0, 56.0),
                    &light,
                    DOCK_CORNER_RADIUS_DIP,
                ))
                .child(apply_liquid_glass_with_spec(
                    el().absolute(360.0, 176.0).size(140.0, 56.0),
                    &light,
                    GlassTier::Small,
                    18.0,
                    None,
                    1.0,
                ))
                .child(
                    el().absolute(528.0, 168.0).child(
                        MacColorWheel::new("qa-wheel-full-light")
                            .diameter(64.0)
                            .build(&light),
                    ),
                )
                .child(
                    el().absolute(598.0, 186.0).child(
                        MacColorWheel::new("qa-wheel-ring-light")
                            .color(Some(srgb_rgba(255, 56, 60, 1.0)))
                            .build(&light),
                    ),
                )
        },
        (640.0, 280.0),
        RenderOpts {
            scale: 2.0,
            dark: true,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_02_specular_rims_and_conic_wheel_2x.png",
        frame.pw,
        frame.ph,
        &frame.px,
    );

    // Probe LINEAR_DODGE specular rim luminance lift on Dark Menu, Dock, and Small top & bottom edges:
    let scale = 2.0_f32;
    let panels = [
        ("Menu", 20.0_f32, 24.0_f32, 140.0_f32, 80.0_f32),
        ("Dock", 180.0, 36.0, 160.0, 56.0),
        ("Small", 360.0, 36.0, 140.0, 56.0),
    ];
    for (name, x_dip, y_dip, w_dip, h_dip) in panels {
        let cx = ((x_dip + w_dip * 0.5) * scale).round() as u32;
        let cy = ((y_dip + h_dip * 0.5) * scale).round() as u32;
        let top_y = (y_dip * scale).round() as u32;
        let bot_y = ((y_dip + h_dip) * scale).round() as u32;
        let center_l = luma(frame.px_at(cx, cy));
        let top_peak = (top_y..top_y + 10)
            .map(|y| luma(frame.px_at(cx, y)))
            .fold(0.0_f32, f32::max);
        let bot_peak = (bot_y.saturating_sub(10)..bot_y)
            .map(|y| luma(frame.px_at(cx, y)))
            .fold(0.0_f32, f32::max);
        assert!(
            top_peak > center_l + 3.0,
            "{name}: top edge LINEAR_DODGE specular luminance lift missing (top_peak={top_peak:.1}, center={center_l:.1})"
        );
        assert!(
            bot_peak > center_l + 2.0,
            "{name}: bottom edge LINEAR_DODGE specular luminance lift missing (bot_peak={bot_peak:.1}, center={center_l:.1})"
        );
    }

    // Probe MacColorWheel (`64 DIP -> 128 px` diameter centered at (528+32)*2 = 1120, (28+32)*2 = 120):
    let wheel_cx = (528.0 + 32.0) * scale;
    let wheel_cy = (28.0 + 32.0) * scale;
    let sample_r = 52.0_f32; // ~81% of 64px radius (vivid chroma ring inside 1px inner border)
    let sample_deg = |deg: f32| -> [u8; 4] {
        let rad = deg.to_radians();
        let x = (wheel_cx + sample_r * rad.cos()).round() as u32;
        let y = (wheel_cy + sample_r * rad.sin()).round() as u32;
        frame.px_at(x, y)
    };
    let p0 = sample_deg(0.0);
    let p120 = sample_deg(120.0);
    let p240 = sample_deg(240.0);
    assert!(
        p0[0] > 210 && p0[0] > p0[1].saturating_add(70) && p0[0] > p0[2].saturating_add(70),
        "MacColorWheel 0° should be red-dominant, got {p0:?}"
    );
    assert!(
        p120[2] > 210 && p120[2] > p120[0].saturating_add(50),
        "MacColorWheel 120° should be blue-dominant, got {p120:?}"
    );
    assert!(
        p240[1] > 210 && p240[1] > p240[2].saturating_add(70),
        "MacColorWheel 240° should be green-dominant, got {p240:?}"
    );
    let wheel_center = frame.px_at(wheel_cx.round() as u32, wheel_cy.round() as u32);
    assert!(
        wheel_center[0] > 235 && wheel_center[1] > 235 && wheel_center[2] > 235,
        "MacColorWheel center white highlight expected >235, got {wheel_center:?}"
    );
}

#[test]
fn live_optical_tuning_handle_syncs_component_library_gpu_output() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping OpticalTuningHandle GPU test (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn view(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(24, 26, 34, 1.0))
            .child(el().absolute(0.0, 0.0).size(72.0, 96.0).fill(sharp_blue()))
            .child(el().absolute(72.0, 0.0).size(72.0, 96.0).fill(paper_white()))
            .child(
                el().absolute(48.0, 30.0).child(
                    MacSwitch::new(false)
                        .key("live-sync-probe-sw")
                        .label("Sync Probe")
                        .hide_label()
                        .size(ControlSize::Large)
                        .state(ControlState::Pressed)
                        .build(theme),
                ),
            )
    }

    let bank = OpticalTuningHandle::new();
    let synced_theme = MacTheme::dark()
        .with_dpi_scale(2.0)
        .with_optical_profile(bank.id());
    let isolated_theme = MacTheme::dark().with_dpi_scale(2.0);

    let baseline_synced = render_offscreen(
        &gpu,
        &mut renderer,
        synced_theme,
        view,
        (160.0, 96.0),
        RenderOpts {
            scale: 2.0,
            dark: true,
            transparent: false,
        },
    );
    let baseline_isolated = render_offscreen(
        &gpu,
        &mut renderer,
        isolated_theme,
        view,
        (160.0, 96.0),
        RenderOpts {
            scale: 2.0,
            dark: true,
            transparent: false,
        },
    );

    let mut custom = synced_theme.resolve_component_tuning(OpticalComponentKind::Switch);
    custom.optical.ior = 2.05;
    custom.optical.dispersion = 0.22;
    custom.optical.tint_alpha = 0.34;
    custom.optical.glass_thickness_px = 32.0;
    bank.set(custom);

    let updated_synced = render_offscreen(
        &gpu,
        &mut renderer,
        synced_theme,
        view,
        (160.0, 96.0),
        RenderOpts {
            scale: 2.0,
            dark: true,
            transparent: false,
        },
    );
    let after_isolated = render_offscreen(
        &gpu,
        &mut renderer,
        isolated_theme,
        view,
        (160.0, 96.0),
        RenderOpts {
            scale: 2.0,
            dark: true,
            transparent: false,
        },
    );

    let mut changed_px = 0usize;
    for (a, b) in baseline_synced
        .px
        .as_chunks::<4>()
        .0
        .iter()
        .zip(updated_synced.px.as_chunks::<4>().0.iter())
    {
        let diff = a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])).max(a[2].abs_diff(b[2]));
        if diff > 8 {
            changed_px += 1;
        }
    }
    assert!(
        changed_px > 20,
        "OpticalTuningHandle edit must measurably alter macos-kit GPU pixels (changed_px={changed_px})"
    );
    assert_eq!(
        baseline_isolated.px, after_isolated.px,
        "sibling MacTheme without optical_profile_id must remain completely isolated"
    );
}
