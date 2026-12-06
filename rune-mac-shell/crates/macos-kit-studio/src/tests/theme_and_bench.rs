use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use macos_kit::MacLanguage;
use macos_kit::controls::SegmentedStyle;
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Env, Runtime};

use crate::STUDIO_WINDOW_SIZE;
use crate::app_host::{on_poll_state, studio_view};
use crate::bench;
use crate::cli::StudioCliConfig;
use crate::snapshot_runner::render_snapshot_to_png;
use crate::state::{StudioBackdrop, StudioPageId, StudioState};

#[test]
fn headless_gpu_renders_overview_and_motion_lab_pngs() {
    if Gpu::test_headless().is_none() {
        eprintln!("macos-kit-studio: skipping headless PNG test (no GPU adapter)");
        return;
    }
    let dir = std::env::temp_dir().join("macos_kit_studio_unit_snaps");
    for (page, backdrop, dark, file) in [
        (
            StudioPageId::Overview,
            StudioBackdrop::VividTahoeWallpaper,
            true,
            "studio_test_overview.png",
        ),
        (
            StudioPageId::MotionLab,
            StudioBackdrop::SplitLightDark,
            false,
            "studio_test_motion_lab.png",
        ),
    ] {
        let cfg = StudioCliConfig {
            page,
            backdrop,
            dark,
            dpi_scale: 1.0,
            ..Default::default()
        };
        let out = dir.join(file);
        let (pw, ph) = render_snapshot_to_png(&cfg, &out).expect("render png");
        assert_eq!(pw, 1440);
        assert_eq!(ph, 900);
        let meta = std::fs::metadata(&out).expect("png file exists");
        assert!(meta.len() > 4_000, "png file unexpectedly tiny");
    }
}

#[test]
fn phase_a_figma_reference_and_pixel_diff_compute_for_switches_sliders_segmented() {
    if Gpu::test_headless().is_none() {
        return;
    }
    for kind in [
        bench::BenchKind::Switches,
        bench::BenchKind::Sliders,
        bench::BenchKind::Segmented,
    ] {
        for dark in [false, true] {
            let theme = macos_kit::MacTheme::light().with_dark(dark);
            let diff = bench::compute_pixel_diff(kind, &theme, SegmentedStyle::Accent)
                .unwrap_or_else(|e| panic!("pixel diff failed for {kind:?} dark={dark}: {e}"));
            eprintln!(
                "[Phase A Diff] {kind:?} dark={dark}: MAE={:.2} LSB, <=8 LSB={:.1}%, >24 LSB={:.2}%, max={}",
                diff.stats.mae_lsb,
                diff.stats.within_8_pct,
                diff.stats.hot_over_24_pct,
                diff.stats.max_diff
            );
            assert!(
                diff.stats.within_8_pct > 50.0,
                "unexpectedly low alignment for {kind:?} dark={dark}: {:.1}%",
                diff.stats.within_8_pct
            );
        }
    }
}

#[test]
fn theme_toggle_button_monotonic_release_two_phase_swap_and_zero_idle_wake() {
    let mut st = StudioState::new();
    st.set_dark(true);
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 2.0));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let info = |rt: &Runtime<StudioState>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element '{key}'"))
    };

    let dt = 0.0166_f64;
    for expected_dark_after in [false, true] {
        let rest = info(&rt, "tb-theme-toggle");
        assert!(
            (rest.rect[2] - 28.0).abs() < 0.1 && (rest.rect[3] - 28.0).abs() < 0.1,
            "tb-theme-toggle must stay locked at 28x28: {:?}",
            rest.rect
        );
        let (cx, cy) = (
            rest.rect[0] + rest.rect[2] * 0.5,
            rest.rect[1] + rest.rect[3] * 0.5,
        );

        // Press & hold 6 frames (~100ms) so press spring engages.
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        for _ in 0..6 {
            rt.frame(dt);
        }
        let armed = info(&rt, "tb-theme-toggle");
        assert!(armed.press > 0.3, "expected engaged press > 0.3, got {}", armed.press);

        // Release -> toggles theme immediately and starts 80ms+80ms two-phase swap.
        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert_eq!(rt.state.theme.dark, expected_dark_after);
        assert!(rt.state.theme_toggle_transition.is_active());
        // Phase 1 at t=0ms still renders OLD glyph in ORIGINAL polarity color!
        let s0 = rt
            .state
            .theme_toggle_transition
            .sample(rt.state.theme.dark);
        assert_eq!(s0.glyph_dark, !expected_dark_after);
        assert_eq!(s0.color_dark, !expected_dark_after);

        let mut prev_press = info(&rt, "tb-theme-toggle").press;
        let mut prev_scale = info(&rt, "tb-theme-toggle").scale;
        let mut saw_phase2 = false;
        let mut settled_ms: Option<f64> = None;

        for step in 1..=31 {
            rt.frame(dt);
            let elapsed_ms = step as f64 * dt * 1000.0;
            let frame = info(&rt, "tb-theme-toggle-frame");
            assert!(
                (frame.rect[2] - 28.0).abs() < 0.05
                    && (frame.rect[3] - 28.0).abs() < 0.05
                    && (frame.rect[0] - rest.rect[0]).abs() < 0.05
                    && (frame.rect[1] - rest.rect[1]).abs() < 0.05,
                "step={step}: locked 28x28 layout frame jittered: {:?} vs rest {:?}",
                frame.rect,
                rest.rect
            );
            let e = info(&rt, "tb-theme-toggle");
            let expected_side = 28.0 * e.scale;
            assert!(
                (e.rect[2] - expected_side).abs() < 0.15
                    && (e.rect[3] - expected_side).abs() < 0.15,
                "step={step}: scaled glass disc size {:?} diverged from 28*scale ({expected_side})",
                e.rect
            );
            assert!(
                e.press >= 0.0 && e.press <= prev_press + 1e-6,
                "step={step} ({elapsed_ms:.1}ms): tb-theme-toggle press bounced ({prev_press} -> {})",
                e.press
            );
            assert!(
                e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
                "step={step} ({elapsed_ms:.1}ms): tb-theme-toggle scale overshot/regressed ({prev_scale} -> {})",
                e.scale
            );
            if (95.0..=150.0).contains(&elapsed_ms) {
                let s_mid = rt
                    .state
                    .theme_toggle_transition
                    .sample(rt.state.theme.dark);
                assert_eq!(
                    s_mid.glyph_dark, expected_dark_after,
                    "Phase 2 ({elapsed_ms:.1}ms) must already have swapped to target glyph"
                );
                assert_eq!(
                    s_mid.color_dark, expected_dark_after,
                    "Phase 2 ({elapsed_ms:.1}ms) must use target polarity color"
                );
                saw_phase2 = true;
            }
            if elapsed_ms >= 165.0 {
                assert!(
                    !rt.state.theme_toggle_transition.is_active(),
                    "2-phase swap must complete by 160ms (still active at {elapsed_ms:.1}ms)"
                );
            }
            if elapsed_ms >= 182.0 {
                assert!(
                    rt.wake_deadline().is_none(),
                    "after 180ms ({elapsed_ms:.1}ms), wake_deadline() must be None (0 idle GPU redraws)"
                );
            }
            if e.press == 0.0
                && (e.scale - 1.0).abs() < 1e-6
                && !e.moving
                && !rt.state.has_active_animations()
                && rt.wake_deadline().is_none()
                && settled_ms.is_none()
            {
                settled_ms = Some(elapsed_ms);
            }
            prev_press = e.press;
            prev_scale = e.scale;
        }
        assert!(saw_phase2, "expected to observe Phase 2 between 95ms and 150ms");
        let ms = settled_ms.expect("tb-theme-toggle must settle within 500ms");
        assert!(
            ms <= 200.0,
            "tb-theme-toggle (dark->{expected_dark_after}) must reach exact rest within <= 200ms, got {ms:.1}ms"
        );
    }
}

#[test]
fn theme_toggle_offscreen_timeline_capture_and_pixel_stability_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let out_dir = std::env::var("MACOS_KIT_STUDIO_THEME_FRAME_QA_DIR")
        .ok()
        .map(PathBuf::from);
    if let Some(ref dir) = out_dir {
        let _ = std::fs::create_dir_all(dir);
    }

    let write_png = |path: &Path, w: u32, h: u32, rgba: &[u8]| {
        let file = File::create(path).expect("create timeline qa png");
        let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(rgba).expect("png pixels");
    };

    let scale = 2.0_f32;
    let (w_dip, h_dip) = STUDIO_WINDOW_SIZE;
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, pw, ph);

    let sample_ms: [u32; 6] = [0, 60, 120, 180, 240, 320];

    for (tag, start_dark) in [("dark_to_light", true), ("light_to_dark", false)] {
        let mut st = StudioState::new();
        st.set_dark(start_dark);
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, (w_dip, h_dip), Env::new(start_dark, scale));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let btn_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("tb-theme-toggle"))
            .map(|e| e.rect)
            .expect("tb-theme-toggle rect");
        let (cx, cy) = (
            btn_rect[0] + btn_rect[2] * 0.5,
            btn_rect[1] + btn_rect[3] * 0.5,
        );
        // Crop 44×44 DIP around the 28×28 button (8 DIP padding on all sides) -> 88×88 px @ 2x.
        let crop_x0 = ((btn_rect[0] - 8.0).max(0.0) * scale).round() as u32;
        let crop_y0 = ((btn_rect[1] - 8.0).max(0.0) * scale).round() as u32;
        let crop_w = (44.0 * scale).round() as u32;
        let crop_h = (44.0 * scale).round() as u32;

        // Press & hold 100ms, then release at t = 0ms.
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        for _ in 0..5 {
            rt.frame(0.020);
        }
        rt.pointer_up(cx, cy);
        rt.frame(0.0);

        let mut crops: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut current_ms = 0u32;

        for &t_ms in &sample_ms {
            while current_ms < t_ms {
                let step_ms = (t_ms - current_ms).min(10);
                rt.frame(step_ms as f64 / 1000.0);
                current_ms += step_ms;
            }
            macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            let full_rgba = target.read(&gpu.device);

            let mut crop_rgba = vec![0u8; (crop_w * crop_h * 4) as usize];
            for y in 0..crop_h {
                let src_y = (crop_y0 + y).min(ph - 1);
                for x in 0..crop_w {
                    let src_x = (crop_x0 + x).min(pw - 1);
                    let si = ((src_y * pw + src_x) * 4) as usize;
                    let di = ((y * crop_w + x) * 4) as usize;
                    crop_rgba[di..di + 4].copy_from_slice(&full_rgba[si..si + 4]);
                }
            }

            if let Some(ref dir) = out_dir {
                write_png(
                    &dir.join(format!("{tag}_t{t_ms:03}ms_full.png")),
                    pw,
                    ph,
                    &full_rgba,
                );
                // 6× nearest-neighbor zoom crop for pixel-level inspection.
                const ZOOM: u32 = 6;
                let zw = crop_w * ZOOM;
                let zh = crop_h * ZOOM;
                let mut zoomed = vec![0u8; (zw * zh * 4) as usize];
                for y in 0..zh {
                    let sy = y / ZOOM;
                    for x in 0..zw {
                        let sx = x / ZOOM;
                        let si = ((sy * crop_w + sx) * 4) as usize;
                        let di = ((y * zw + x) * 4) as usize;
                        zoomed[di..di + 4].copy_from_slice(&crop_rgba[si..si + 4]);
                    }
                }
                write_png(
                    &dir.join(format!("{tag}_t{t_ms:03}ms_zoom6x.png")),
                    zw,
                    zh,
                    &zoomed,
                );
            }

            crops.push((t_ms, crop_rgba));
        }

        let crop_at = |ms: u32| -> &[u8] {
            crops
                .iter()
                .find(|(t, _)| *t == ms)
                .map(|(_, buf)| buf.as_slice())
                .expect("captured timestamp")
        };
        let max_diff = |a: &[u8], b: &[u8]| -> u8 {
            a.iter()
                .zip(b.iter())
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap_or(0)
        };

        let c180 = crop_at(180);
        let c240 = crop_at(240);
        let c320 = crop_at(320);
        assert_eq!(
            max_diff(c180, c240),
            0,
            "{tag}: t=180ms vs t=240ms button crop must be pixel-identical (zero flicker/blur)"
        );
        assert_eq!(
            max_diff(c240, c320),
            0,
            "{tag}: t=240ms vs t=320ms button crop must be pixel-identical (zero idle drift)"
        );
    }
}
