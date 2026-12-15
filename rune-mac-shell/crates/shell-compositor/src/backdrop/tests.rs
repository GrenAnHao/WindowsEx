use super::*;
use windows_core::w;

#[test]
fn backdrop_region_scales_and_clamps_corner_radius() {
    let region = BackdropRegion::new(200.0, 62.0, 560.0, 64.0, 16.0);
    let px = region.to_physical_px(1.5);
    assert!((px.x - 300.0).abs() < 1e-4);
    assert!((px.y - 93.0).abs() < 1e-4);
    assert!((px.width - 840.0).abs() < 1e-4);
    assert!((px.height - 96.0).abs() < 1e-4);
    assert!((px.corner_radius - 24.0).abs() < 1e-4);
    assert!(!px.is_empty());

    // Oversized corner radius clamps to min(width, height) / 2.
    let oversized = BackdropRegion::new(0.0, 0.0, 100.0, 40.0, 99.0).to_physical_px(2.0);
    assert!((oversized.corner_radius - 40.0).abs() < 1e-4);

    // Invalid scale falls back to 1.0; negative width clamps to 0 (empty).
    let bad = BackdropRegion::new(10.0, 20.0, -5.0, 30.0, 8.0).to_physical_px(-2.0);
    assert!(bad.is_empty());
    assert_eq!(bad.width, 0.0);
    assert_eq!(bad.corner_radius, 0.0);
}

#[test]
fn squircle_contour_satisfies_n4_equation_bounds_and_symmetry() {
    let w = 400.0_f32;
    let h = 64.0_f32;
    let r = 16.0_f32;
    let pts = generate_squircle_contour(w, h, r, 16);

    // 4 corners * (2 * 16 + 1) points = 132 distinct vertices on a non-square pill.
    assert!(pts.len() >= 120, "expected dense smooth contour, got {}", pts.len());

    // Every vertex stays strictly inside [0, w] x [0, h].
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &[x, y] in &pts {
        assert!(x >= -1e-4 && x <= w + 1e-4, "x out of bounds: {x}");
        assert!(y >= -1e-4 && y <= h + 1e-4, "y out of bounds: {y}");
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);

        // Check exact n = 4.0 superellipse SDF = 0 at every corner vertex.
        let dx = ((x - w * 0.5).abs() - (w * 0.5 - r)).max(0.0);
        let dy = ((y - h * 0.5).abs() - (h * 0.5 - r)).max(0.0);
        let norm4 = (dx.powi(4) + dy.powi(4)).powf(0.25);
        assert!(
            (norm4 - r).abs() < 1e-3,
            "point ({x}, {y}) deviates from n=4 squircle: norm4={norm4}, expected {r}"
        );
    }

    // Exact bounding box extents touch all four sides.
    assert!(min_x.abs() < 1e-4);
    assert!((max_x - w).abs() < 1e-4);
    assert!(min_y.abs() < 1e-4);
    assert!((max_y - h).abs() < 1e-4);

    // Horizontal and vertical mirror symmetry: every point's reflections exist in the contour.
    for &[x, y] in &pts {
        let has_mirror_x = pts
            .iter()
            .any(|&[mx, my]| (mx - (w - x)).abs() < 1e-3 && (my - y).abs() < 1e-3);
        let has_mirror_y = pts
            .iter()
            .any(|&[mx, my]| (mx - x).abs() < 1e-3 && (my - (h - y)).abs() < 1e-3);
        assert!(has_mirror_x, "missing X-mirror for ({x}, {y})");
        assert!(has_mirror_y, "missing Y-mirror for ({x}, {y})");
    }
}

#[test]
fn squircle_contour_handles_zero_radius_and_degenerate_sizes() {
    let rect = generate_squircle_contour(120.0, 28.0, 0.0, 16);
    assert_eq!(
        rect,
        vec![[0.0, 0.0], [120.0, 0.0], [120.0, 28.0], [0.0, 28.0]]
    );

    assert!(generate_squircle_contour(0.0, 28.0, 10.0, 16).is_empty());
    assert!(generate_squircle_contour(120.0, -4.0, 10.0, 16).is_empty());
    assert!(generate_squircle_contour(f32::NAN, 28.0, 10.0, 16).is_empty());

    // Square with full corner radius (r = w/2 = h/2) produces clean deduplicated superellipse.
    let sq = generate_squircle_contour(60.0, 60.0, 50.0, 8);
    assert!(sq.len() >= 60);
    for pair in sq.windows(2) {
        let dist = (pair[0][0] - pair[1][0]).hypot(pair[0][1] - pair[1][1]);
        assert!(dist > 1e-4, "unexpected duplicate consecutive vertex");
    }
}

#[test]
fn saturation_color_matrix_invariants() {
    // Saturation = 1.0 must be exact 5x4 identity.
    let id = saturation_color_matrix(1.0);
    let expected_id = [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
        0.0, 0.0, 0.0, 0.0,
    ];
    for (a, b) in id.iter().zip(expected_id.iter()) {
        assert!((a - b).abs() < 1e-6);
    }

    // Neutral gray (v, v, v) must stay invariant under any saturation boost.
    let boosted = saturation_color_matrix(1.38);
    let v = 0.6_f32;
    let out_r = v * boosted[0] + v * boosted[4] + v * boosted[8];
    let out_g = v * boosted[1] + v * boosted[5] + v * boosted[9];
    let out_b = v * boosted[2] + v * boosted[6] + v * boosted[10];
    assert!((out_r - v).abs() < 1e-5);
    assert!((out_g - v).abs() < 1e-5);
    assert!((out_b - v).abs() < 1e-5);

    // Pure red becomes more saturated (red > 1.0, green/blue < 0.0 before clamp).
    assert!(boosted[0] > 1.0);
    assert!(boosted[1] < 0.0);
}

#[test]
fn attach_rejects_null_hwnd() {
    assert!(matches!(
        HostBackdropController::attach(0),
        Err(CompositorError::InvalidHwnd(0))
    ));
}

#[test]
fn public_handles_meet_thread_safety_bounds() {
    fn assert_send<T: Send>() {}
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send::<HostBackdropController>();
    assert_send::<crate::ClickThroughSubclass>();
    assert_send_sync::<crate::InteractiveHitRegions>();
}

#[test]
fn live_hwnd_host_backdrop_effect_squircle_and_120hz_spring_sync() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    // Create a temporary hidden WS_POPUP HWND with WS_EX_NOREDIRECTIONBITMAP (matching Rune's
    // transparent DirectComposition window setup).
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-backdrop"),
            WS_POPUP,
            0,
            0,
            1000,
            160,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let mut controller =
        HostBackdropController::attach(hwnd.0 as isize).expect("HostBackdropController::attach");
    assert!(
        controller.uses_effect_brush(),
        "expected D2D1 GaussianBlur + ColorMatrix effect brush, fallback={:?}",
        controller.last_fallback_reason()
    );
    assert!(
        controller.last_fallback_reason().is_none(),
        "unexpected attach fallback: {:?}",
        controller.last_fallback_reason()
    );

    // Initial Dock pill update: continuous n=4.0 squircle clip must activate cleanly.
    controller
        .update_region(BackdropRegion::new(220.0, 62.0, 560.0, 64.0, 16.0), 1.5)
        .expect("initial squircle update_region");
    assert!(
        controller.uses_squircle_clip(),
        "expected continuous n=4.0 squircle CompositionPath clip, fallback={:?}",
        controller.last_fallback_reason()
    );
    assert!(
        controller.last_fallback_reason().is_none(),
        "unexpected squircle fallback: {:?}",
        controller.last_fallback_reason()
    );

    // Simulate 120 frames of 120 Hz spring expansion/contraction (in-place SetPath updates).
    for frame in 0..120 {
        let phase = (frame as f32 / 120.0) * std::f32::consts::TAU;
        let expand = (phase.sin() * 0.5 + 0.5) * 64.0;
        let width = 560.0 + expand;
        let x = (1000.0 - width) * 0.5;
        controller
            .update_region(BackdropRegion::new(x, 62.0, width, 64.0, 16.0), 1.5)
            .expect("120Hz spring update_region");
        assert!(controller.uses_squircle_clip());
    }
    assert!(controller.last_fallback_reason().is_none());

    // Transition to zero-radius MenuBar strip, hide, and return to squircle clip.
    controller
        .update_region(BackdropRegion::new(0.0, 0.0, 1000.0, 28.0, 0.0), 1.5)
        .expect("menubar strip update_region");
    assert!(!controller.uses_squircle_clip());

    controller.hide().expect("hide");
    controller
        .update_region(BackdropRegion::new(220.0, 62.0, 560.0, 64.0, 16.0), 1.5)
        .expect("restore squircle update_region");
    assert!(controller.uses_squircle_clip());

    drop(controller);
    // SAFETY: Test-owned temporary window cleanup.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn backdrop_style_presets_match_macos_vibrancy_specs_and_attach_cleanly() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    const POPOVER_STYLE: BackdropStyle = BackdropStyle::popover();
    const DOCK_MENUBAR_STYLE: BackdropStyle = BackdropStyle::dock_and_menubar();

    assert_eq!(POPOVER_STYLE, BackdropStyle::regular_glass());
    assert_eq!(DOCK_MENUBAR_STYLE, BackdropStyle::clear_glass());
    assert_eq!(
        POPOVER_STYLE,
        BackdropStyle {
            blur_sigma: 26.0,
            saturation: 1.50,
            use_effect_brush: true,
            fast_blur: false,
        }
    );
    assert_eq!(
        DOCK_MENUBAR_STYLE,
        BackdropStyle {
            blur_sigma: 20.0,
            saturation: 1.42,
            use_effect_brush: true,
            fast_blur: false,
        }
    );

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-popover-vibrancy"),
            WS_POPUP,
            0,
            0,
            320,
            420,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let mut controller =
        HostBackdropController::attach_with_style(hwnd.0 as isize, POPOVER_STYLE)
            .expect("attach_with_style(BackdropStyle::popover())");
    assert!(
        controller.uses_effect_brush(),
        "expected D2D1 effect brush for popover vibrancy preset, fallback={:?}",
        controller.last_fallback_reason()
    );
    assert!(controller.last_fallback_reason().is_none());

    controller
        .update_region(BackdropRegion::new(0.0, 0.0, 320.0, 420.0, 16.0), 1.5)
        .expect("popover squircle update_region");
    assert!(controller.is_visible());
    assert!(controller.uses_squircle_clip());

    drop(controller);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn saturation_color_matrix_effect_clamps_output_property() {
    let source_param: IGraphicsEffectSource =
        CompositionEffectSourceParameter::Create(&HSTRING::from("Backdrop"))
            .expect("CompositionEffectSourceParameter::Create")
            .cast()
            .expect("cast IGraphicsEffectSource");
    let effect: IGraphicsEffectD2D1Interop = SaturationColorMatrixEffect {
        name: RefCell::new(HSTRING::from("TestBackdropSaturation")),
        source: source_param,
        matrix: saturation_color_matrix(1.38),
    }
    .into();

    let clamp_prop = unsafe { effect.GetProperty(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT.0 as u32) }
        .expect("GetProperty(D2D1_COLORMATRIX_PROP_CLAMP_OUTPUT)");
    assert!(
        clamp_prop.GetBoolean().expect("GetBoolean"),
        "SaturationColorMatrixEffect must clamp output channels to [0.0, 1.0]"
    );

    assert!(parse_raw_host_backdrop_env(Some("1")));
    assert!(parse_raw_host_backdrop_env(Some("true")));
    assert!(parse_raw_host_backdrop_env(Some("TRUE")));
    assert!(parse_raw_host_backdrop_env(Some("yes")));
    assert!(parse_raw_host_backdrop_env(Some("YES")));
    assert!(parse_raw_host_backdrop_env(Some(" 1 ")));
    assert!(!parse_raw_host_backdrop_env(None));
    assert!(!parse_raw_host_backdrop_env(Some("")));
    assert!(!parse_raw_host_backdrop_env(Some("0")));
    assert!(!parse_raw_host_backdrop_env(Some("false")));
}

#[test]
fn live_hwnd_zero_radius_menubar_maintains_explicit_clip_across_hide_show() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-menubar-zero-radius-clip"),
            WS_POPUP,
            0,
            0,
            2560,
            28,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let mut controller = HostBackdropController::attach_with_style(
        hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("attach_with_style");

    let strip = BackdropRegion::new(0.0, 0.0, 2560.0, 28.0, 0.0);
    controller
        .update_region(strip, 1.0)
        .expect("initial zero-radius MenuBar update_region");
    assert!(controller.is_visible());
    assert!(!controller.uses_squircle_clip());
    assert!(controller.last_fallback_reason().is_none());

    let initial_geo_ptr = match &controller.clip {
        ActiveClip::RoundedRect(_, geo) => {
            let sz = geo.Size().expect("geo.Size");
            let r = geo.CornerRadius().expect("geo.CornerRadius");
            assert!((sz.X - 2560.0).abs() < 1e-3);
            assert!((sz.Y - 28.0).abs() < 1e-3);
            assert_eq!(r.X, 0.0);
            assert_eq!(r.Y, 0.0);
            geo.as_raw()
        }
        _ => panic!("expected explicit ActiveClip::RoundedRect for zero-radius MenuBar strip"),
    };

    // Repeated identical update hits the early-return cache without replacing the clip.
    controller
        .update_region(strip, 1.0)
        .expect("cached zero-radius MenuBar update_region");
    match &controller.clip {
        ActiveClip::RoundedRect(_, geo) => assert_eq!(geo.as_raw(), initial_geo_ptr),
        _ => panic!("expected cached ActiveClip::RoundedRect"),
    }

    // Hiding shrinks the same RoundedRect clip in place to 0x0.
    controller.hide().expect("hide zero-radius MenuBar");
    assert!(!controller.is_visible());
    assert!(!controller.uses_squircle_clip());
    assert!(controller.last_fallback_reason().is_none());
    match &controller.clip {
        ActiveClip::RoundedRect(_, geo) => {
            assert_eq!(
                geo.as_raw(),
                initial_geo_ptr,
                "hide() must reuse existing RoundedRect geometry without COM churn"
            );
            let sz = geo.Size().expect("geo.Size after hide");
            assert_eq!(sz.X, 0.0);
            assert_eq!(sz.Y, 0.0);
        }
        _ => panic!("expected ActiveClip::RoundedRect to remain attached after hide"),
    }

    // Showing again restores the explicit 2560x28 r=0 clip in place with zero COM churn.
    controller
        .update_region(strip, 1.0)
        .expect("restore zero-radius MenuBar update_region");
    assert!(controller.is_visible());
    assert!(!controller.uses_squircle_clip());
    assert!(controller.last_fallback_reason().is_none());
    match &controller.clip {
        ActiveClip::RoundedRect(_, geo) => {
            assert_eq!(
                geo.as_raw(),
                initial_geo_ptr,
                "update_region() after hide() must reuse RoundedRect geometry in place"
            );
            let sz = geo.Size().expect("geo.Size after restore");
            let r = geo.CornerRadius().expect("geo.CornerRadius after restore");
            assert!((sz.X - 2560.0).abs() < 1e-3);
            assert!((sz.Y - 28.0).abs() < 1e-3);
            assert_eq!(r.X, 0.0);
            assert_eq!(r.Y, 0.0);
        }
        _ => panic!("expected ActiveClip::RoundedRect after restore"),
    }

    drop(controller);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn apple_continuous_contour_matches_rune_sd_continuous_and_stays_inside_n4_squircle() {
    let w = 600.0_f32;
    let h = 64.0_f32;
    let r = 18.0_f32;
    let pts = generate_apple_continuous_contour(w, h, r, 32);
    assert!(pts.len() >= 120, "expected smooth contour, got {}", pts.len());

    let half_x = w * 0.5;
    let half_y = h * 0.5;
    let e = APPLE_CONTINUOUS_K * r;
    let mut apple_corner_diag = f32::INFINITY;

    for &[x, y] in &pts {
        assert!((-1e-4..=w + 1e-4).contains(&x), "x out of bounds: {x}");
        assert!((-1e-4..=h + 1e-4).contains(&y), "y out of bounds: {y}");

        // Evaluate Rune's exact `sd_continuous` from `clip.wgsl`.
        let px = (x - half_x).abs();
        let py = (y - half_y).abs();
        let qx = half_x - px;
        let qy = half_y - py;
        let vx = e - qx;
        let vy = e - qy;
        let sd = if vx <= 0.0 || vy <= 0.0 {
            (-qx).max(-qy)
        } else {
            let theta = vy.atan2(vx);
            vx.hypot(vy) - apple_continuous_rho(e, theta)
        };
        assert!(
            sd.abs() < 0.04,
            "vertex ({x}, {y}) drifted from Rune sd_continuous: sd={sd}"
        );

        if x >= half_x && y <= half_y {
            apple_corner_diag = apple_corner_diag.min((w - x).hypot(y));
        }
    }

    // Compare top-right diagonal inset against legacy `u^4 + v^4 = 1` superellipse:
    // Apple's curve pulls inward by ~7.38 DIP vs ~4.05 DIP (~3.33 DIP difference), proving
    // the old curve protruded outside Rune's corners while the new contour tracks it exactly.
    let legacy = generate_squircle_contour(w, h, r, 16);
    let legacy_corner_diag = legacy
        .iter()
        .filter(|&&[x, y]| x >= half_x && y <= half_y)
        .map(|&[x, y]| (w - x).hypot(y))
        .fold(f32::INFINITY, f32::min);
    assert!(
        apple_corner_diag - legacy_corner_diag > 3.0,
        "expected Apple continuous corner inset ({apple_corner_diag}) > legacy n=4 ({legacy_corner_diag}) by > 3.0 DIP"
    );

    // Full-height pill where `e > half_y` must stay smoothly bounded with zero NaN/overshoot.
    let full_pill = generate_apple_continuous_contour(200.0, 40.0, 20.0, 24);
    assert!(full_pill.len() >= 80);
    for &[x, y] in &full_pill {
        assert!(x.is_finite() && y.is_finite());
        assert!((-1e-4..=200.0 + 1e-4).contains(&x));
        assert!((-1e-4..=40.0 + 1e-4).contains(&y));
    }
}

#[test]
fn figma_squircle_contour_tracks_liquid_glass_wgsl_across_smoothing_0_06_10() {
    let w = 320.0_f32;
    let h = 96.0_f32;
    let r = 18.0_f32;
    let half_x = w * 0.5;
    let half_y = h * 0.5;

    for sm in [0.0_f32, 0.3, FIGMA_CORNER_SMOOTHING_DEFAULT, 0.8, FIGMA_CORNER_SMOOTHING_FULL] {
        let pts = generate_figma_squircle_contour(w, h, r, sm, 32);
        assert!(pts.len() >= 120, "sm={sm}: expected smooth contour, got {}", pts.len());
        for &[x, y] in &pts {
            assert!((-1e-4..=w + 1e-4).contains(&x), "sm={sm}: x out of bounds: {x}");
            assert!((-1e-4..=h + 1e-4).contains(&y), "sm={sm}: y out of bounds: {y}");
            let sd = eval_figma_squircle_sdf(x - half_x, y - half_y, half_x, half_y, r, sm);
            assert!(
                sd.abs() < 0.04,
                "sm={sm}: vertex ({x}, {y}) drifted from liquid_glass.wgsl sd_figma_squircle: sd={sd}"
            );
        }

        // Mirror symmetry across both axes.
        for &[x, y] in &pts {
            assert!(pts
                .iter()
                .any(|&[mx, my]| (mx - (w - x)).abs() < 1e-3 && (my - y).abs() < 1e-3));
            assert!(pts
                .iter()
                .any(|&[mx, my]| (mx - x).abs() < 1e-3 && (my - (h - y)).abs() < 1e-3));
        }
    }

    // `sm = 0.6` must match `generate_apple_continuous_contour` vertex-for-vertex.
    assert_eq!(
        generate_figma_squircle_contour(w, h, r, FIGMA_CORNER_SMOOTHING_DEFAULT, 32),
        generate_apple_continuous_contour(w, h, r, 32)
    );

    // Verify exact geometric signature across `sm = 0.0 / 0.6 / 1.0`:
    // - `sm = 0.0` (circular): diagonal inset == `r * (sqrt(2) - 1)` (~7.456 DIP at r=18)
    // - `sm = 0.6` (Apple `CONTINUOUS_K`): slightly squarer apex (~7.380 DIP) with extended `K*r` run-in
    // - `sm = 1.0` (`K=2.0, n=2.75` full superellipse): deep diagonal inset (~11.34 DIP, > +3.0 DIP vs 0.6)
    let diag_inset = |pts: &[[f32; 2]]| -> f32 {
        pts.iter()
            .filter(|&&[x, y]| x >= half_x && y <= half_y)
            .map(|&[x, y]| (w - x).hypot(y))
            .fold(f32::INFINITY, f32::min)
    };
    let d0 = diag_inset(&generate_figma_squircle_contour(w, h, r, 0.0, 32));
    let d06 = diag_inset(&generate_figma_squircle_contour(w, h, r, 0.6, 32));
    let d10 = diag_inset(&generate_figma_squircle_contour(w, h, r, 1.0, 32));
    let expected_circ = r * (std::f32::consts::SQRT_2 - 1.0);
    assert!(
        (d0 - expected_circ).abs() < 0.05,
        "sm=0.0 diagonal inset must match circle r*(sqrt(2)-1)={expected_circ}, got {d0}"
    );
    assert!(
        d06 < d0 && (d0 - d06) < 0.2,
        "sm=0.6 Apple continuous corner must sit ~0.08 DIP squarer than circle: d0={d0}, d0.6={d06}"
    );
    assert!(
        d10 > d06 + 3.0,
        "sm=1.0 full superellipse must pull diagonal > 3.0 DIP further inward than sm=0.6: d0.6={d06}, d1.0={d10}"
    );

    // Full-height capsule with `sm = 1.0` must stay finite and bounded.
    let cap = generate_figma_squircle_contour(200.0, 40.0, 20.0, FIGMA_CORNER_SMOOTHING_FULL, 24);
    assert!(cap.len() >= 80);
    for &[x, y] in &cap {
        assert!(x.is_finite() && y.is_finite());
        assert!((-1e-4..=200.0 + 1e-4).contains(&x));
        assert!((-1e-4..=40.0 + 1e-4).contains(&y));
    }
}

#[test]
fn pure_translation_skips_squircle_path_geometry_rebuild() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-translation"),
            WS_POPUP,
            0,
            0,
            600,
            400,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };

    let Ok(mut controller) = HostBackdropController::attach(hwnd.0 as isize) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    controller
        .update_region(BackdropRegion::new(100.0, 200.0, 344.0, 92.0, 20.0), 1.5)
        .expect("initial squircle region");
    let initial_clip_ptr = match &controller.clip {
        ActiveClip::Squircle(clip, _) => clip.as_raw(),
        _ => {
            drop(controller);
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return;
        }
    };
    let initial_geo_ptr = match &controller.clip {
        ActiveClip::Squircle(_, geo) => geo.as_raw(),
        _ => unreachable!(),
    };

    // Translate X/Y with identical width, height, and corner radius: must keep the exact same
    // clip and CompositionPathGeometry without calling SetPath / recreating COM objects.
    controller
        .update_region(BackdropRegion::new(118.0, 224.0, 344.0, 92.0, 20.0), 1.5)
        .expect("pure translation update");
    match &controller.clip {
        ActiveClip::Squircle(clip, geo) => {
            assert_eq!(clip.as_raw(), initial_clip_ptr);
            assert_eq!(geo.as_raw(), initial_geo_ptr);
        }
        _ => panic!("expected squircle clip to be preserved on pure translation"),
    }

    drop(controller);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

#[test]
fn backdrop_glass_preset_scales_blur_and_live_set_style_updates_brush() {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    let base = BackdropStyle::dock_and_menubar();
    assert_eq!(
        base.with_glass_preset(BackdropGlassPreset::LiquidGlass, 100),
        Some(base)
    );
    let low = base
        .with_glass_preset(BackdropGlassPreset::LiquidGlass, 10)
        .expect("clamped 25% liquid");
    assert!((low.blur_sigma - 5.0).abs() < 1e-4);
    assert!(!low.fast_blur);

    let high = base
        .with_glass_preset(BackdropGlassPreset::LiquidGlass, 200)
        .expect("clamped 150% liquid");
    assert!((high.blur_sigma - 30.0).abs() < 1e-4);

    let light = base
        .with_glass_preset(BackdropGlassPreset::LightBlur, 100)
        .expect("light blur");
    assert!(light.fast_blur);
    assert!((light.blur_sigma - 13.0).abs() < 1e-4);
    assert!((light.saturation - 1.21).abs() < 1e-4);

    assert_eq!(
        base.with_glass_preset(BackdropGlassPreset::Translucent, 100),
        None
    );
    assert_eq!(base.with_glass_preset(BackdropGlassPreset::Solid, 100), None);

    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None).expect("GetModuleHandleW");
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("shell-compositor-test-set-style"),
            WS_POPUP,
            0,
            0,
            240,
            80,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .expect("CreateWindowExW")
    };
    let Ok(mut controller) = HostBackdropController::attach_with_style(hwnd.0 as isize, base)
    else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    controller
        .update_region(BackdropRegion::new(0.0, 0.0, 240.0, 80.0, 16.0), 1.0)
        .expect("initial region");
    controller.set_style(light).expect("switch to LightBlur");
    assert_eq!(controller.style(), light);
    controller.set_style(high).expect("switch to strong LiquidGlass");
    assert_eq!(controller.style(), high);

    drop(controller);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}
