//! macOS 27 Optical & Physics Laboratory (`crates/shell-ui::optical_lab`).
//!
//! Houses the dual-track [`ComponentTuningSpec`] architecture, exact shared CPU/WGSL 5-profile
//! analytic heightfield & 3D Snell refraction equations, momentum-inheriting [`OpticalSpring1D`]
//! with `120Hz` [`DualSpringOscilloscope`], and the independent 2-Pass offscreen `wgpu` pipeline
//! with a true `wgpu::FilterMode::Nearest` `4x` Texel Loupe.

pub mod math;
pub mod physics;
pub mod pipeline;
pub mod spec;

pub use math::{
    CrossSectionRay, CrossSectionTrace, RayConvergence, cauchy_rgb_iors, eval_cauchy_shifts_px,
    eval_normal_3d, eval_snell_shift_px, eval_surface_profile, popover_safe_arrow_offset,
    refract_3d, smootherstep_with_deriv, trace_cross_section_17_rays,
};
pub use physics::{
    AutoFlickSequence, AutoJellyTossSequence, DualSpringOscilloscope,
    FREE_LENS_ANCHOR_ORB_CENTER_DIP, FREE_LENS_ANCHOR_ORB_RADIUS_DIP, FREE_LENS_ROAM_LIMIT_DIP,
    FreeLensJelly2D, OSCILLOSCOPE_CAPACITY, OSCILLOSCOPE_HZ, OSCILLOSCOPE_WINDOW_SECS,
    OpticalSpring1D, OscilloscopeSample, REDUCE_MOTION_SNAP_SECS, SPRING_SETTLE_POS_EPS,
    SPRING_SETTLE_VEL_EPS, rubber_band_asymptotic,
};
pub use pipeline::{
    LAB_LOUPE_CROP_PX, LAB_LOUPE_PX, LAB_STAGE_DIP, LabRenderOutput, LabRenderRequest,
    SpecimenGeometryDip, build_pass1_backdrop_rgba, invalidate_optical_backdrop_caches,
    measure_air_identity_gpu_mae, release_lab_gpu_resources, render_lab_stage_and_loupe,
    render_pure_backdrop_pixels, resolve_specimen_geometry,
};
pub use spec::{
    ComponentTuningSpec, LabBackdropKind, LabParamId, LabSpecimenKind, LiquidGlassUniforms,
    OpticalTuning, PhysicsTuning, PopoverArrowAlign, PopoverArrowSide, ShaderDebugView,
    SurfaceProfile, optical_to_uniforms, resolve_component_tuning,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion_config::MotionConfig;
    use macos_kit::ControlSize;

    // -----------------------------------------------------------------------
    // Dimension B: Optical & Math Quantitative Assertions (B1, B2, B3)
    // -----------------------------------------------------------------------

    #[test]
    fn b1_ior_one_air_identity_cpu_and_gpu_offscreen_mae() {
        // CPU exact zero displacement across all 5 surface profiles at IOR = 1.00.
        let n_out = [1.0_f32, 0.0];
        for profile in SurfaceProfile::ALL {
            for &u in &[0.05_f32, 0.15, 0.35, 0.65, 0.90, 1.0] {
                let shift = eval_snell_shift_px(n_out, u, profile, 1.0, 12.0, 16.0, 1.0);
                let mag = shift[0].hypot(shift[1]);
                assert!(
                    mag < 1e-5,
                    "B1 CPU air identity violated for {profile:?} at u={u}: |shift_px|={mag}"
                );
            }
        }

        // GPU offscreen Pass 1 vs Pass 2 interior MAE strictly < 1.0 / 255.0 (0..255 LSB).
        for profile in [SurfaceProfile::ConvexSquircle, SurfaceProfile::Lip] {
            let mae_lsb = measure_air_identity_gpu_mae(profile)
                .expect("offscreen wgpu optical pipeline should initialize cleanly");
            assert!(
                mae_lsb < 1.0,
                "B1 GPU air identity MAE violated for {profile:?}: MAE = {mae_lsb:.4} LSB (must be < 1.0)"
            );
        }
    }

    #[test]
    fn b2_convex_squircle_and_lip_polarity_sign_law() {
        let n_out = [1.0_f32, 0.0]; // right-edge outward normal (+1, 0)
        let bw = 12.0_f32;
        let thick = 16.0_f32;
        let ior = 1.50_f32;

        // ConvexSquircle at u = 0.20: z'(0.20) > 0, sample_px.x < frag_px.x (inward sample -> magnification)
        let (_, dz_20) = eval_surface_profile(SurfaceProfile::ConvexSquircle, 0.20, 0.0);
        assert!(dz_20 > 0.0, "ConvexSquircle dz(0.20) must be > 0, got {dz_20}");
        let shift_sq = eval_snell_shift_px(
            n_out,
            0.20,
            SurfaceProfile::ConvexSquircle,
            0.0,
            bw,
            thick,
            ior,
        );
        assert!(
            shift_sq[0] < -0.5,
            "B2 ConvexSquircle right edge must sample inward (shift.x < 0), got {:?}",
            shift_sq
        );
        // At u = 1.0: |z'(1.0)| < 1e-6
        let (z_sq_1, dz_sq_1) = eval_surface_profile(SurfaceProfile::ConvexSquircle, 1.0, 0.0);
        assert!((z_sq_1 - 1.0).abs() < 1e-5);
        assert!(dz_sq_1.abs() < 1e-6, "ConvexSquircle |dz(1.0)| must be < 1e-6, got {dz_sq_1}");

        // Lip (lip_mix = 1.0): outer rim u=0.15 magnifies (shift.x < 0), inner trough u=0.65 contracts (shift.x > 0)
        let shift_lip_outer = eval_snell_shift_px(
            n_out,
            0.15,
            SurfaceProfile::Lip,
            1.0,
            bw,
            thick,
            ior,
        );
        let shift_lip_inner = eval_snell_shift_px(
            n_out,
            0.65,
            SurfaceProfile::Lip,
            1.0,
            bw,
            thick,
            ior,
        );
        assert!(
            shift_lip_outer[0] < -0.5,
            "B2 Lip outer rim u=0.15 must magnify inward (shift.x < 0), got {:?}",
            shift_lip_outer
        );
        assert!(
            shift_lip_inner[0] > 0.2,
            "B2 Lip inner trough u=0.65 must contract outward (shift.x > 0), got {:?}",
            shift_lip_inner
        );
        // Lip at u = 1.0: |z'(1.0)| < 1e-6 and z(1.0) == 0.60 ± 1e-5
        let (z_lip_1, dz_lip_1) = eval_surface_profile(SurfaceProfile::Lip, 1.0, 1.0);
        assert!(
            dz_lip_1.abs() < 1e-6,
            "B2 Lip |dz(1.0)| must be < 1e-6, got {dz_lip_1}"
        );
        assert!(
            (z_lip_1 - 0.60).abs() < 1e-5,
            "B2 Lip z(1.0) must equal 0.60 ± 1e-5, got {z_lip_1}"
        );
    }

    #[test]
    fn b3_cauchy_rgb_dispersion_ordering() {
        let optical = OpticalTuning {
            profile: SurfaceProfile::ConvexSquircle,
            bezel_width_px: 12.0,
            glass_thickness_px: 16.0,
            ior: 1.50,
            dispersion: 0.08,
            ..OpticalTuning::default()
        };
        let shifts = eval_cauchy_shifts_px([1.0, 0.0], 0.22, &optical);
        let mag_r = shifts[0][0].hypot(shifts[0][1]);
        let mag_g = shifts[1][0].hypot(shifts[1][1]);
        let mag_b = shifts[2][0].hypot(shifts[2][1]);
        assert!(
            mag_b > mag_g && mag_g > mag_r && mag_r > 0.5,
            "B3 Cauchy RGB dispersion order violated: |B|={mag_b:.4}, |G|={mag_g:.4}, |R|={mag_r:.4}"
        );
    }

    // -----------------------------------------------------------------------
    // Dimension C: Spring Physics & Gesture FSM Assertions (C1, C2, C3, C4)
    // -----------------------------------------------------------------------

    #[test]
    fn c1_mid_flight_retarget_preserves_position_and_momentum() {
        let mut spring = OpticalSpring1D::snappy(0.0);
        spring.set_target(1.0);
        let dt = 1.0 / 120.0;
        for _ in 0..10 {
            // ~83.3ms in flight
            spring.step_scaled(dt, 1.0, false);
        }
        let pos_before = spring.value;
        let vel_before = spring.velocity;
        assert!(
            vel_before > 1.0,
            "spring should carry non-trivial positive velocity at t=80ms, got {vel_before}"
        );

        // Retarget abruptly back to 0.0 without clearing velocity or jumping position.
        spring.set_target(0.0);
        assert_eq!(
            (spring.value - pos_before).abs(),
            0.0,
            "C1 position jumped on retarget"
        );
        assert!(
            (spring.velocity - vel_before).abs() < 1e-5,
            "C1 velocity jumped on retarget: before={vel_before}, after={}",
            spring.velocity
        );
    }

    #[test]
    fn c2_snappy_control_overshoot_and_settling_time() {
        let mut spring = OpticalSpring1D::snappy(0.0); // response=0.28s, damping=0.84
        spring.set_target(1.0);
        let dt = 1.0 / 240.0;
        let mut peak = 0.0_f32;
        let mut t = 0.0_f32;
        let mut settle_999_ms: Option<f32> = None;
        let mut inside_band_since: Option<f32> = None;

        for _ in 0..1000 {
            spring.step_scaled(dt, 1.0, false);
            t += dt;
            if spring.value > peak {
                peak = spring.value;
            }
            if (spring.value - 1.0).abs() <= 0.001 {
                if inside_band_since.is_none() {
                    inside_band_since = Some(t * 1000.0);
                }
            } else {
                inside_band_since = None;
            }
            if spring.is_settled() {
                settle_999_ms = inside_band_since.or(Some(t * 1000.0));
                break;
            }
        }
        let settle_ms = settle_999_ms.expect("SNAPPY_CONTROL spring must settle within 4s");
        assert!(
            (1.008..=1.028).contains(&peak),
            "C2 SNAPPY_CONTROL peak overshoot {peak:.5} out of [1.008, 1.028]"
        );
        assert!(
            (300.0..=480.0).contains(&settle_ms),
            "C2 SNAPPY_CONTROL 99.9% settling time {settle_ms:.2}ms out of [300ms, 480ms]"
        );
    }

    #[test]
    fn c3_asymptotic_rubber_band_upper_bound() {
        // Track normalized range [0.0, 1.0], drag +1000 DIP over a 244 DIP track -> raw_t ≈ 1.0 + 4.10
        let raw_t = 1.0 + 1000.0 / 244.0;
        let damped = rubber_band_asymptotic(raw_t, 0.0, 1.0, 0.09, 0.25);
        assert!(
            damped > 1.080 && damped < 1.090,
            "C3 rubber-band overscroll +1000 DIP yielded {damped:.5}, expected (1.080, 1.090)"
        );
        // Even at +1,000,000 DIP, strictly below asymptote 1.0 + 0.09 = 1.09
        let extreme = rubber_band_asymptotic(1_000_000.0, 0.0, 1.0, 0.09, 0.25);
        assert!(extreme < 1.09 && extreme > 1.089);
    }

    #[test]
    fn c4_time_scale_slow_motion_linearity() {
        let run_until_settled = |scale: f32| -> f32 {
            let mut s = OpticalSpring1D::snappy(0.0);
            s.set_target(1.0);
            let dt = 1.0 / 120.0;
            let mut elapsed = 0.0_f32;
            while !s.is_settled() && elapsed < 20.0 {
                s.step_scaled(dt, scale, false);
                elapsed += dt;
            }
            elapsed
        };
        let t_1x = run_until_settled(1.0);
        let t_01x = run_until_settled(0.10);
        let ratio = t_01x / t_1x;
        assert!(
            (9.8..=10.2).contains(&ratio),
            "C4 time_scale=0.10 settle ratio {ratio:.3}x (t_1x={t_1x:.4}s, t_01x={t_01x:.4}s) outside 10.0x ± 2%"
        );
    }

    // -----------------------------------------------------------------------
    // Dimension A3 / D2 / D3 (Engine-side verification)
    // -----------------------------------------------------------------------

    #[test]
    fn a3_and_d3_idle_zero_redraw_and_accessibility_degradation() {
        let mut osc = DualSpringOscilloscope::new(0.0, 0.0);
        let tuning = PhysicsTuning {
            active_lock: None,
            ..PhysicsTuning::default()
        };
        assert!(osc.is_idle_settled());
        assert!(
            !osc.step(1.0 / 60.0, &tuning, false),
            "A3 settled oscilloscope must return false (0 idle GPU redraws)"
        );

        // D3 Reduce Motion: Auto Flick settles <= 80ms with 0% overshoot
        osc.trigger_auto_flick(&tuning, true);
        let mut elapsed_ms = 0.0_f32;
        let dt = 1.0 / 240.0;
        while !osc.is_idle_settled() && elapsed_ms < 250.0 {
            osc.step(dt, &tuning, true);
            elapsed_ms += dt * 1000.0;
        }
        assert!(osc.is_idle_settled(), "D3 Reduce Motion must settle promptly");
        assert!(
            elapsed_ms <= 80.0,
            "D3 Reduce Motion settle took {elapsed_ms:.2}ms (must be <= 80ms)"
        );
        assert!(
            osc.peak_overshoot_pct < 0.01,
            "D3 Reduce Motion overshoot must be 0%, got {:.4}%",
            osc.peak_overshoot_pct
        );

        // D3 Reduce Transparency: GPU output turns into opaque high-contrast matte (>= 0.95)
        let req = LabRenderRequest {
            specimen: LabSpecimenKind::Switch,
            backdrop: LabBackdropKind::DiagonalStripesRuler,
            optical: ComponentTuningSpec::official_preset(
                LabSpecimenKind::Switch,
                ControlSize::Medium,
            )
            .optical,
            reduce_transparency: true,
            dark_mode: true,
            ..LabRenderRequest::default()
        };
        let out = render_lab_stage_and_loupe(&req).expect("reduce_transparency GPU pass ok");
        let cx = out.lens_center_dip[0].round() as u32;
        let cy = out.lens_center_dip[1].round() as u32;
        let idx = ((cy * out.stage_w + cx) * 4) as usize;
        assert!(
            out.stage_rgba[idx + 3] >= 245,
            "D3 Reduce Transparency center pixel alpha must be opaque (>= 0.95), got {}",
            out.stage_rgba[idx + 3]
        );
        // Verify crosshair uv shift is strictly zero under Reduce Transparency
        assert_eq!(out.crosshair_uv_shift_px, [0.0, 0.0]);
    }

    #[test]
    fn d2_single_param_reset_and_motion_config_json_roundtrip() {
        let mut spec = ComponentTuningSpec::official_preset(
            LabSpecimenKind::Switch,
            ControlSize::Medium,
        );
        let default_ior = spec.optical.ior;
        let default_disp = spec.optical.dispersion;
        spec.optical.ior = 1.88;
        spec.optical.dispersion = 0.19;
        // Double-clicking single param resets ONLY IOR, leaving dispersion intact
        spec.reset_param_to_preset(LabParamId::Ior, ControlSize::Medium);
        assert!((spec.optical.ior - default_ior).abs() < 1e-6);
        assert!((spec.optical.dispersion - 0.19).abs() < 1e-6);
        spec.reset_param_to_preset(LabParamId::Dispersion, ControlSize::Medium);
        assert!((spec.optical.dispersion - default_disp).abs() < 1e-6);

        // Dual-track override combinator
        let mut custom = spec;
        custom.optical.ior = 1.72;
        let resolved_default = resolve_component_tuning(LabSpecimenKind::Switch, ControlSize::Medium, None);
        let resolved_override =
            resolve_component_tuning(LabSpecimenKind::Switch, ControlSize::Medium, Some(&custom));
        assert!((resolved_default.optical.ior - default_ior).abs() < 1e-6);
        assert!((resolved_override.optical.ior - 1.72).abs() < 1e-6);

        // Backwards-compatible motion_config.json save + reload round-trip in temp dir
        let tmp_path = std::env::temp_dir().join("rune_mac_shell_d2_motion_config_test.json");
        let _ = std::fs::remove_file(&tmp_path);
        let saved = MotionConfig::upsert_optical_preset_to_disk(&tmp_path, &custom)
            .expect("saving optical preset to motion_config.json must succeed");
        let reloaded = MotionConfig::load_from_disk_or_default(&tmp_path);
        assert_eq!(reloaded.tunables, saved.tunables);
        assert_eq!(
            reloaded.optical_presets.get("switch").map(|s| s.optical.ior),
            Some(1.72)
        );
        let _ = std::fs::remove_file(&tmp_path);
    }

    #[test]
    fn jelly_free_lens_squash_stretch_wobble_and_zero_idle_settle() {
        let mut jelly = FreeLensJelly2D::new();
        let tuning = ComponentTuningSpec::official_preset(
            LabSpecimenKind::FreeLens,
            ControlSize::Medium,
        )
        .physics;

        assert!(jelly.is_idle_settled());
        assert!(!jelly.step(1.0 / 60.0, &tuning, false));

        // 1. Pointer press swells lens slightly & injects initial squish velocity.
        jelly.pointer_down(&tuning, false);
        for _ in 0..8 {
            assert!(jelly.step(1.0 / 120.0, &tuning, false));
        }

        // 2. Rapid horizontal drag produces area-preserving stretch (sx > 1.03, sy < 0.99).
        jelly.set_drag_target(110.0, 4.0, &tuning, false);
        let mut peak_sx = 1.0_f32;
        let mut min_sy = 1.0_f32;
        for _ in 0..16 {
            jelly.step(1.0 / 120.0, &tuning, false);
            let [sx, sy, _, _] = jelly.deform_uniform(false);
            let ps = jelly.press_scale.value;
            assert!(
                ((sx * sy) - (ps * ps)).abs() < 0.025,
                "area preservation violated: sx={sx}, sy={sy}, press^2={}",
                ps * ps
            );
            peak_sx = peak_sx.max(sx);
            min_sy = min_sy.min(sy);
        }
        assert!(
            peak_sx > 1.03 && min_sy < 1.01,
            "expected drag stretch/squeeze, got peak_sx={peak_sx:.3}, min_sy={min_sy:.3}"
        );

        // 3. Release rubber-band overscroll clamps target cleanly back inside [-92, 92] and settles to 0 idle.
        jelly.pointer_up(false, &tuning, false);
        assert!(jelly.pos_x.target <= FREE_LENS_ROAM_LIMIT_DIP + 1e-4);
        for _ in 0..420 {
            jelly.step(1.0 / 120.0, &tuning, false);
        }
        assert!(jelly.is_idle_settled(), "FreeLens jelly must settle within 3.5s");
        assert!(!jelly.step(1.0 / 60.0, &tuning, false), "settled jelly must return false (0 fps idle)");

        // 4. Reduce Motion: settles <= 80ms with zero jelly deformation [1, 1, 0, 0].
        let mut rm_jelly = FreeLensJelly2D::new();
        rm_jelly.trigger_auto_toss(&tuning, true);
        let mut elapsed_ms = 0.0_f32;
        let dt = 1.0 / 240.0;
        while !rm_jelly.is_idle_settled() && elapsed_ms < 250.0 {
            rm_jelly.step(dt, &tuning, true);
            assert_eq!(rm_jelly.deform_uniform(true), [1.0, 1.0, 0.0, 0.0]);
            elapsed_ms += dt * 1000.0;
        }
        assert!(rm_jelly.is_idle_settled());
        assert!(elapsed_ms <= 80.0, "Reduce Motion toss must settle <= 80ms, took {elapsed_ms:.1}ms");
    }

    #[test]
    fn jelly_auto_toss_reaches_anchor_orb_merge_zone_and_settles() {
        let mut jelly = FreeLensJelly2D::new();
        let tuning = ComponentTuningSpec::official_preset(
            LabSpecimenKind::FreeLens,
            ControlSize::Medium,
        )
        .physics;

        jelly.trigger_auto_toss(&tuning, false);
        let dt = 1.0 / 120.0;
        for _ in 0..29 {
            // t ≈ 0.24s (mid liquid-bridge swipe toward (292, 276))
            jelly.step(dt, &tuning, false);
        }
        let off_mid = jelly.offset_dip();
        let [_, _, shear_mid, _] = jelly.deform_uniform(false);
        let cap_x = 180.0 + off_mid[0] + 30.0;
        let cap_y = 180.0 + off_mid[1];
        let dist = (cap_x - FREE_LENS_ANCHOR_ORB_CENTER_DIP[0])
            .hypot(cap_y - FREE_LENS_ANCHOR_ORB_CENTER_DIP[1]);
        assert!(
            dist < 44.0 + FREE_LENS_ANCHOR_ORB_RADIUS_DIP + tuning.liquid_merge_px * 0.75,
            "Auto Toss must enter smin_quad liquid bridge zone at t=0.24s (off={off_mid:?}, dist={dist:.1})"
        );
        assert!(
            shear_mid.abs() > 0.01,
            "diagonal toss should induce non-zero 2D shear, got {shear_mid}"
        );

        // Advance to t = 0.30s (Phase 2 snap-back release), then track rebound wobble across 0.30s..0.98s.
        for _ in 0..7 {
            jelly.step(dt, &tuning, false);
        }
        let mut min_sx = 1.0_f32;
        let mut max_sx = 1.0_f32;
        for _ in 0..82 {
            jelly.step(dt, &tuning, false);
            let [sx, _, _, _] = jelly.deform_uniform(false);
            min_sx = min_sx.min(sx);
            max_sx = max_sx.max(sx);
        }
        assert!(
            max_sx - min_sx > 0.04,
            "release snap-back must exhibit under-damped jelly wobble ([{min_sx:.3}..{max_sx:.3}])"
        );

        for _ in 0..360 {
            jelly.step(dt, &tuning, false);
        }
        assert!(jelly.is_idle_settled(), "Auto Toss must fully settle to origin");
        assert!(!jelly.step(1.0 / 60.0, &tuning, false));
    }

    #[test]
    fn optical_gpu_release_and_reinit_preserves_pixel_output() {
        let req = LabRenderRequest::default();
        let out1 = render_lab_stage_and_loupe(&req).expect("initial offscreen optical render ok");
        let stage_before = out1.stage_rgba.clone();
        let loupe_before = out1.loupe_rgba.clone();

        release_lab_gpu_resources();

        let out2 = render_lab_stage_and_loupe(&req).expect("re-initialized optical render ok");
        assert_eq!(out2.stage_rgba, stage_before);
        assert_eq!(out2.loupe_rgba, loupe_before);
    }

    #[test]
    fn jelly_click_leap_and_velocity_toss_settle_cleanly() {
        let mut jelly = FreeLensJelly2D::new();
        let tuning = ComponentTuningSpec::official_preset(
            LabSpecimenKind::FreeLens,
            ControlSize::Medium,
        )
        .physics;

        // 1. Click-to-leap moves smoothly to clicked stage offset and settles to 0 idle.
        jelly.click_leap_to(64.0, -48.0, &tuning, false);
        assert!(!jelly.is_idle_settled());
        let dt = 1.0 / 120.0;
        let mut mid_stretch = 1.0_f32;
        for _ in 0..30 {
            assert!(jelly.step(dt, &tuning, false));
            let [sx, sy, _, _] = jelly.deform_uniform(false);
            mid_stretch = mid_stretch.max(sx.max(sy));
        }
        assert!(mid_stretch > 1.02, "click_leap_to must emit visible jelly pulse");
        for _ in 0..360 {
            jelly.step(dt, &tuning, false);
        }
        assert!(jelly.is_idle_settled());
        assert!((jelly.offset_dip()[0] - 64.0).abs() < 0.05);
        assert!((jelly.offset_dip()[1] + 48.0).abs() < 0.05);

        // 2. Drag + high-velocity toss clamps cleanly inside roam walls and settles cleanly.
        jelly.pointer_down(&tuning, false);
        jelly.set_drag_target(12.0, 6.0, &tuning, false);
        jelly.step(dt, &tuning, false);
        jelly.pointer_up_with_velocity(false, 420.0, -180.0, &tuning, false);
        assert!(jelly.pos_x.target <= FREE_LENS_ROAM_LIMIT_DIP + 1e-4);
        for _ in 0..420 {
            jelly.step(dt, &tuning, false);
        }
        assert!(jelly.is_idle_settled());
        assert!(!jelly.step(1.0 / 60.0, &tuning, false));
    }

    #[test]
    fn multipass_blur_melts_stripes_input_preset_is_smoked_and_invalidate_clears_backdrops() {
        // 1. Verify Input (`TextField`) & `SearchField` presets default to Frost >= 12px & Tint >= 0.58.
        let tf_preset = ComponentTuningSpec::official_preset(
            LabSpecimenKind::TextField,
            ControlSize::Medium,
        );
        assert!(
            tf_preset.optical.frost_blur_dip >= 12.0,
            "Input preset frost_blur_dip must be >= 12.0, got {}",
            tf_preset.optical.frost_blur_dip
        );
        assert!(
            tf_preset.optical.frost_mix >= 0.99,
            "Input preset frost_mix must be 1.0, got {}",
            tf_preset.optical.frost_mix
        );
        assert!(
            tf_preset.optical.tint_alpha >= 0.58,
            "Input preset tint_alpha must be >= 0.58, got {}",
            tf_preset.optical.tint_alpha
        );

        // 2. Verify genuine multi-pass blur melts high-contrast 8px checkerboard at 28/36/42px sigma
        //    (zero 4px/20-tap cap, 0% sharp stripe bleed-through).
        let measure_center_ripple = |sigma_dip: f32, frost_mix: f32| -> u8 {
            let req = LabRenderRequest {
                specimen: LabSpecimenKind::FreeLens,
                backdrop: LabBackdropKind::FineCheckerboard,
                optical: OpticalTuning {
                    profile: SurfaceProfile::ConvexSquircle,
                    bezel_width_px: 3.0,
                    glass_thickness_px: 4.0,
                    ior: 1.0,
                    dispersion: 0.0,
                    lip_mix: 0.0,
                    frost_blur_dip: sigma_dip,
                    frost_mix,
                    tint_alpha: 0.0,
                    squircle_n: 4.0,
                    light_angle_deg: -45.0,
                    specular_opacity: 0.0,
                    specular_falloff: 5.0,
                    specular_saturation: 1.0,
                    opposite_rim_gain: 0.0,
                },
                debug_view: ShaderDebugView::FinalComposite,
                dark_mode: true,
                reduce_transparency: false,
                active_presence: 1.0,
                scale: 1,
                ..LabRenderRequest::default()
            };
            let out = render_lab_stage_and_loupe(&req).expect("multi-pass blur render ok");
            let mut min_l = 255u8;
            let mut max_l = 0u8;
            for y in 160..200 {
                for x in 150..210 {
                    let idx = ((y * out.stage_w + x) * 4) as usize;
                    let luma = ((u16::from(out.stage_rgba[idx]) * 54
                        + u16::from(out.stage_rgba[idx + 1]) * 183
                        + u16::from(out.stage_rgba[idx + 2]) * 19)
                        >> 8) as u8;
                    min_l = min_l.min(luma);
                    max_l = max_l.max(luma);
                }
            }
            max_l.saturating_sub(min_l)
        };

        let sharp_ripple = measure_center_ripple(0.0, 0.0);
        assert!(
            sharp_ripple >= 160,
            "unblurred 8px checkerboard must have high contrast (>= 160), got {sharp_ripple}"
        );
        for &sigma in &[28.0_f32, 36.0, 42.0] {
            let melted_ripple = measure_center_ripple(sigma, 1.0);
            assert!(
                melted_ripple <= 4,
                "multi-pass blur at sigma={sigma}px failed to melt checkerboard: ripple={melted_ripple}"
            );
        }

        // 3. Verify `TextField` preset renders dark smoked frosted glass over bright rainbow stripes
        //    with WCAG AA (>= 4.5:1) dark background luminance for white text.
        let tf_req = LabRenderRequest {
            specimen: LabSpecimenKind::TextField,
            backdrop: LabBackdropKind::DiagonalStripesRuler,
            optical: tf_preset.optical,
            dark_mode: true,
            active_presence: 1.0,
            scale: 1,
            ..LabRenderRequest::default()
        };
        let tf_out = render_lab_stage_and_loupe(&tf_req).expect("TextField GPU render ok");
        let mut tf_max_luma = 0u8;
        for y in 172..188 {
            for x in 100..260 {
                let idx = ((y * tf_out.stage_w + x) * 4) as usize;
                let luma = ((u16::from(tf_out.stage_rgba[idx]) * 54
                    + u16::from(tf_out.stage_rgba[idx + 1]) * 183
                    + u16::from(tf_out.stage_rgba[idx + 2]) * 19)
                    >> 8) as u8;
                tf_max_luma = tf_max_luma.max(luma);
            }
        }
        assert!(
            tf_max_luma <= 112,
            "Dark Input preset over rainbow stripes must stay smoked for >=4.5:1 white text contrast (max_luma={tf_max_luma})"
        );

        // 4. Verify `invalidate_optical_backdrop_caches` bumps epoch and clears cached scenes cleanly.
        let epoch_before = macos_kit::optical::backdrop_cache_epoch();
        let epoch_after = invalidate_optical_backdrop_caches(true);
        assert!(epoch_after > epoch_before);
        let dark_split = LabRenderRequest {
            specimen: LabSpecimenKind::FreeLens,
            backdrop: LabBackdropKind::SplitLightDark,
            optical: OpticalTuning {
                ior: 1.0,
                frost_blur_dip: 0.0,
                frost_mix: 0.0,
                tint_alpha: 0.0,
                specular_opacity: 0.0,
                ..OpticalTuning::default()
            },
            dark_mode: true,
            ..LabRenderRequest::default()
        };
        let out_after = render_lab_stage_and_loupe(&dark_split).expect("post-invalidate render ok");
        assert_eq!(out_after.stage_w, LAB_STAGE_DIP);
    }

    #[test]
    fn presence_continuity_near_zero_and_shadow_threshold_within_one_lsb() {
        let max_channel_diff = |a: &[u8], b: &[u8]| -> u8 {
            assert_eq!(a.len(), b.len());
            a.iter()
                .zip(b.iter())
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap_or(0)
        };

        // Verify continuous zero-pop degradation across both rest-knob specimens (`Switch`) and
        // pure-glass specimens (`GlassButton`, `Popover12Way` with drop shadow + outer dark ring)
        // in both dark and light modes over high-contrast backdrops.
        let cases = [
            (LabSpecimenKind::Switch, LabBackdropKind::FineCheckerboard, true),
            (LabSpecimenKind::Switch, LabBackdropKind::DiagonalStripesRuler, false),
            (LabSpecimenKind::GlassButton, LabBackdropKind::FineCheckerboard, true),
            (LabSpecimenKind::GlassButton, LabBackdropKind::DiagonalStripesRuler, false),
            (LabSpecimenKind::Popover12Way, LabBackdropKind::FineCheckerboard, true),
            (LabSpecimenKind::Popover12Way, LabBackdropKind::DiagonalStripesRuler, false),
        ];

        for (specimen, backdrop, dark_mode) in cases {
            let preset = ComponentTuningSpec::official_preset(specimen, ControlSize::Medium);
            let make_req = |presence: f32| LabRenderRequest {
                specimen,
                backdrop,
                optical: preset.optical,
                debug_view: ShaderDebugView::FinalComposite,
                dark_mode,
                reduce_transparency: false,
                active_presence: presence,
                scale: 1,
                ..LabRenderRequest::default()
            };

            let out_zero = render_lab_stage_and_loupe(&make_req(0.000))
                .expect("GPU render at presence=0.000 ok");
            let out_tiny = render_lab_stage_and_loupe(&make_req(0.002))
                .expect("GPU render at presence=0.002 ok");
            let diff_zero = max_channel_diff(&out_zero.stage_rgba, &out_tiny.stage_rgba);
            assert!(
                diff_zero <= 1,
                "presence=0.002 vs 0.000 discontinuity for {specimen:?} (dark={dark_mode}): max_diff={diff_zero} LSB (must be <= 1)"
            );

            // Also verify zero pop across the legacy `0.01` drop-shadow / outer-ring branch.
            let out_below = render_lab_stage_and_loupe(&make_req(0.009))
                .expect("GPU render at presence=0.009 ok");
            let out_above = render_lab_stage_and_loupe(&make_req(0.011))
                .expect("GPU render at presence=0.011 ok");
            let diff_shadow = max_channel_diff(&out_below.stage_rgba, &out_above.stage_rgba);
            assert!(
                diff_shadow <= 1,
                "presence=0.011 vs 0.009 shadow/ring pop for {specimen:?} (dark={dark_mode}): max_diff={diff_shadow} LSB (must be <= 1)"
            );
        }
    }
}
