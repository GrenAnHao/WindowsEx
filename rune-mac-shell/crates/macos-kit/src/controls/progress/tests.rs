use super::*;
use rune::{Cx, Env, Runtime};

fn rect_of(rt: &Runtime<()>, key: &str) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect("keyed element")
        .rect
}

#[test]
fn progress_bar_ring_and_8_blade_spinner_render_exact_dimensions() {
    assert_eq!(ProgressBarSize::Small.height_dip(), 6.0);
    assert_eq!(ProgressBarSize::Medium.height_dip(), 10.0);
    assert_eq!(ProgressRingSize::Small.diameter_dip(), 16.0);
    assert_eq!(ProgressRingSize::Large.diameter_dip(), 32.0);
    // Proportional ring stroke thickness (`2.75 DIP` at `Small 16×16`, `5.0 DIP` at `Large 32×32`).
    assert_eq!(ProgressRingSize::Small.stroke_width(), 2.75);
    assert_eq!(ProgressRingSize::Large.stroke_width(), 5.0);
    assert_eq!(MacSpinner::BLADE_COUNT, 8);

    fn view(_: &(), _: &mut Cx<()>) -> El {
        let th = MacTheme::dark().with_reduce_motion(true);
        col()
            .gap(8.0)
            .child(
                MacProgressBar::new(Some(0.62))
                    .key("bar-det")
                    .bar_size(ProgressBarSize::Small)
                    .build(&th),
            )
            .child(
                MacProgressBar::new(None)
                    .key("bar-ind")
                    .bar_size(ProgressBarSize::Medium)
                    .build(&th),
            )
            .child(
                MacProgressRing::new(Some(0.75))
                    .key("ring")
                    .ring_size(ProgressRingSize::Large)
                    .build(&th),
            )
            .child(MacSpinner::new().key("spin").build(&th))
    }

    let mut rt = Runtime::new((), view, (320.0, 200.0), Env::new(true, 1.5));
    rt.frame(0.0);

    let br_det = rect_of(&rt, "bar-det");
    assert!((br_det[3] - 6.0).abs() < 0.1);
    let br_ind = rect_of(&rt, "bar-ind");
    assert!((br_ind[3] - 10.0).abs() < 0.1);
    let ring = rect_of(&rt, "ring");
    assert!((ring[2] - 32.0).abs() < 0.1 && (ring[3] - 32.0).abs() < 0.1);
    let spin = rect_of(&rt, "spin");
    assert!((spin[2] - 16.0).abs() < 0.1 && (spin[3] - 16.0).abs() < 0.1);

    let blade_count = rt
        .elements()
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("blade-")))
        .count();
    assert_eq!(blade_count, 8);
}

#[test]
fn zero_percent_origin_dots_and_dual_ring_outline_render() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let th = MacTheme::light().with_reduce_motion(true);
        col()
            .gap(8.0)
            .child(
                MacProgressBar::new(Some(0.0))
                    .key("bar-zero")
                    .width(Some(100.0))
                    .bar_size(ProgressBarSize::Medium)
                    .build(&th),
            )
            .child(
                MacProgressBar::new(None)
                    .key("bar-comet")
                    .width(Some(100.0))
                    .bar_size(ProgressBarSize::Medium)
                    .window_active(false)
                    .build(&th),
            )
            .child(
                MacProgressRing::new(Some(0.0))
                    .key("ring-zero")
                    .ring_size(ProgressRingSize::Small)
                    .window_active(false)
                    .build(&th),
            )
    }

    let mut rt = Runtime::new((), view, (200.0, 120.0), Env::new(false, 1.0));
    rt.frame(0.0);

    let bar_zero_fill = rt
        .elements()
        .into_iter()
        .find(|e| e.path.contains("bar-zero/") && e.key.as_deref() == Some("fill"))
        .expect("0% linear fill origin dot");
    assert!(
        (bar_zero_fill.rect[2] - 10.0).abs() < 0.25 && (bar_zero_fill.rect[3] - 10.0).abs() < 0.25,
        "0% Medium linear bar must render 10x10 origin dot, got {:?}",
        bar_zero_fill.rect
    );

    let comet = rt
        .elements()
        .into_iter()
        .find(|e| e.path.contains("bar-comet/") && e.key.as_deref() == Some("fill"))
        .expect("indeterminate comet");
    assert!(
        (comet.rect[2] - 48.0).abs() < 0.5,
        "indeterminate comet must span 48% of 100pt track, got {:?}",
        comet.rect
    );

    let dot = rect_of(&rt, "ring-origin-dot");
    assert!(
        (dot[2] - 2.75).abs() < 0.1 && (dot[3] - 2.75).abs() < 0.1,
        "0% Small circular ring must render 2.75x2.75 origin dot at 12 o'clock, got {:?}",
        dot
    );
    let outline = rect_of(&rt, "ring-track-outline");
    assert!((outline[2] - 16.0).abs() < 0.1 && (outline[3] - 16.0).abs() < 0.1);
}

#[test]
fn spinner_geometry_sizes_and_arithmetic_decay_match_official_spec() {
    // 16x16 blades: width 2.0, visual extent r = 3.0..8.0 (len 5.0), centerline r = 4.0..7.0.
    assert!((MacSpinner::blade_width_for(16.0) - 2.0).abs() < 1e-4);
    let (p0_16, p1_16) = MacSpinner::blade_segment(0, 16.0);
    assert!((p0_16[0] - 8.0).abs() < 1e-4 && (p0_16[1] - 4.0).abs() < 1e-4);
    assert!((p1_16[0] - 8.0).abs() < 1e-4 && (p1_16[1] - 1.0).abs() < 1e-4);

    // 32x32 blades: width 4.0, visual extent r = 6.0..16.0 (len 10.0), centerline r = 8.0..14.0.
    assert!((MacSpinner::blade_width_for(32.0) - 4.0).abs() < 1e-4);
    let (p0_32, p1_32) = MacSpinner::blade_segment(0, 32.0);
    assert!((p0_32[0] - 16.0).abs() < 1e-4 && (p0_32[1] - 8.0).abs() < 1e-4);
    assert!((p1_32[0] - 16.0).abs() < 1e-4 && (p1_32[1] - 2.0).abs() < 1e-4);

    // Cycle::sample(0.0) matches exact arithmetic ladder SPINNER_BLADE_OPACITIES.
    for (i, &expected) in SPINNER_BLADE_OPACITIES.iter().enumerate() {
        let c = Cycle {
            period: 0.85,
            phase: i as f32 / 8.0,
            stops: SPINNER_STOPS,
            still: expected,
            fps: Cycle::DISPLAY_RATE,
        };
        assert!(
            (c.sample(0.0) - expected).abs() < 1e-4,
            "blade {i}: cycle t=0 {} != expected {expected}",
            c.sample(0.0)
        );
    }

    // ControlSize maps strictly onto official 16 / 32 DIP tiers.
    fn sizes_view(_: &(), _: &mut Cx<()>) -> El {
        let th = MacTheme::light().with_reduce_motion(true);
        row()
            .gap(8.0)
            .child(MacSpinner::new().key("sp-sm").size(ControlSize::Small).build(&th))
            .child(MacSpinner::new().key("sp-lg").size(ControlSize::Large).build(&th))
    }
    let mut rt = Runtime::new((), sizes_view, (120.0, 60.0), Env::new(false, 1.0));
    rt.frame(0.0);
    let sm = rect_of(&rt, "sp-sm");
    let lg = rect_of(&rt, "sp-lg");
    assert!((sm[2] - 16.0).abs() < 0.1 && (sm[3] - 16.0).abs() < 0.1);
    assert!((lg[2] - 32.0).abs() < 0.1 && (lg[3] - 32.0).abs() < 0.1);
}

#[test]
fn determinate_progress_smoothing_converges_without_overshoot() {
    let mut sm = MacProgressSmoothing::new(0.20);
    sm.set_target(0.45, false);
    assert!(sm.is_animating());
    let mut prev = sm.value();
    for _ in 0..45 {
        let v = sm.step(1.0 / 60.0);
        assert!(v >= prev - 1e-4 && v <= 0.4505, "must approach monotonically without overshoot: {v}");
        prev = v;
    }
    assert!((sm.value() - 0.45).abs() < 0.01);

    // Reduce Motion snaps instantaneously.
    sm.set_target(0.90, true);
    assert!(!sm.is_animating());
    assert!((sm.value() - 0.90).abs() < 1e-5);
}

fn maybe_save_qa_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
    if let Ok(dir) = std::env::var("MACOS_KIT_B3A_QA_DIR") {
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
fn offscreen_gpu_track2_glass_controls_visual_qa() {
    use crate::containers::scroll::{MacScrollArea, MacScrollAxes};
    use crate::controls::slider::{MacDial, MacSlider, SliderMode};
    use crate::controls::stepper::{MacStepper, StepperLayout, StepperPressPart};
    use crate::controls::toggle::{CheckState, MacCheckbox, MacRadio, MacSwitch};
    use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};

    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    fn build_sheet(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
        let bg = if theme.dark {
            srgb_rgba(30, 30, 30, 1.0)
        } else {
            srgb_rgba(248, 247, 244, 1.0)
        };
        let over = theme.over_glass();

        // Row 1: Switches (Off, On, Pressed Off/On MagnifyLens, Inactive On) + Checkbox + Radio (incl. Mixed)
        let row1 = row()
            .gap(16.0)
            .center_y()
            .child(MacSwitch::new(false).key("qa-sw-off").build(theme))
            .child(MacSwitch::new(true).key("qa-sw-on").build(theme))
            .child(
                MacSwitch::new(false)
                    .key("qa-sw-press-off")
                    .state(ControlState::Pressed)
                    .build(theme),
            )
            .child(
                MacSwitch::new(true)
                    .key("qa-sw-press-on")
                    .state(ControlState::Pressed)
                    .build(theme),
            )
            .child(
                MacSwitch::new(true)
                    .key("qa-sw-inact")
                    .window_active(false)
                    .build(theme),
            )
            .child(
                MacCheckbox::new(CheckState::Checked)
                    .key("qa-chk-on")
                    .label("Checked")
                    .build(theme),
            )
            .child(
                MacCheckbox::new(CheckState::Mixed)
                    .key("qa-chk-mix")
                    .label("Mixed")
                    .build(theme),
            )
            .child(
                MacRadio::with_state("Selected", CheckState::Checked)
                    .key("qa-rad-on")
                    .build(theme),
            )
            .child(
                MacRadio::with_state("Mixed", CheckState::Mixed)
                    .key("qa-rad-mix")
                    .build(theme),
            );

        // Row 2: Sliders (Continuous, Pressed MagnifyLens, CenterBiased+Ticked, Mini Ticked) + Dials
        let row2 = row()
            .gap(18.0)
            .center_y()
            .child(
                MacSlider::new("qa-sl-cont", 0.62)
                    .width(120.0)
                    .build(theme),
            )
            .child(
                MacSlider::new("qa-sl-lens", 0.55)
                    .width(120.0)
                    .state(ControlState::Pressed)
                    .build(theme),
            )
            .child(
                MacSlider::new("qa-sl-cb-tick", 0.75)
                    .mode(SliderMode::CenterBiasedTicked { count: 5 })
                    .width(130.0)
                    .build(theme),
            )
            .child(
                MacSlider::new("qa-sl-mini-cb", 0.25)
                    .size(ControlSize::Mini)
                    .mode(SliderMode::CenterBiasedTicked { count: 5 })
                    .width(96.0)
                    .build(theme),
            )
            .child(MacDial::new("qa-dial-m", 72.0).build(theme))
            .child(
                MacDial::new("qa-dial-l", 280.0)
                    .size(ControlSize::Large)
                    .build(theme),
            );

        // Row 3: Steppers (NoField ClickedUp, InsideField, OutsideField) + Progress Bar/Ring/Spinner
        let row3 = row()
            .gap(16.0)
            .center_y()
            .child(
                MacStepper::new(12.0)
                    .key("qa-st-no")
                    .layout(StepperLayout::NoField)
                    .clicked_up()
                    .build(theme),
            )
            .child(
                MacStepper::new(42.0)
                    .key("qa-st-in")
                    .layout(StepperLayout::InsideField)
                    .pressed_part(StepperPressPart::Down)
                    .build(theme),
            )
            .child(
                MacStepper::new(7.0)
                    .key("qa-st-out")
                    .layout(StepperLayout::OutsideField)
                    .build(theme),
            )
            .child(
                MacProgressBar::new(Some(0.0))
                    .key("qa-pb-0")
                    .width(Some(88.0))
                    .build(theme),
            )
            .child(
                MacProgressBar::new(Some(0.65))
                    .key("qa-pb-65")
                    .width(Some(88.0))
                    .build(theme),
            )
            .child(
                MacProgressBar::new(None)
                    .key("qa-pb-ind")
                    .width(Some(88.0))
                    .window_active(false)
                    .build(theme),
            )
            .child(
                MacProgressRing::new(Some(0.0))
                    .key("qa-pr-0")
                    .ring_size(ProgressRingSize::Small)
                    .build(theme),
            )
            .child(
                MacProgressRing::new(Some(0.72))
                    .key("qa-pr-72")
                    .ring_size(ProgressRingSize::Large)
                    .build(theme),
            )
            .child(
                MacProgressRing::new(Some(0.55))
                    .key("qa-pr-inact")
                    .ring_size(ProgressRingSize::Large)
                    .window_active(false)
                    .build(theme),
            )
            .child(MacSpinner::new().key("qa-sp-16").build(theme))
            .child(
                MacSpinner::new()
                    .key("qa-sp-32")
                    .spinner_size(ProgressRingSize::Large)
                    .build(theme),
            );

        // Row 4: Over-Glass split colorful backdrop with Switch MagnifyLens, Slider MagnifyLens, Dial, Stepper
        let over_strip = row()
            .w_full()
            .h(58.0)
            .radius(12.0)
            .px(16.0)
            .gap(20.0)
            .center_y()
            .child(
                row()
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .clip_rounded(12.0)
                    .child(el().w(180.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                    .child(el().w(180.0).h_full().fill(srgb_rgba(0, 136, 255, 1.0)))
                    .child(el().w(180.0).h_full().fill(srgb_rgba(52, 199, 89, 1.0)))
                    .child(el().grow(1.0).h_full().fill(srgb_rgba(24, 26, 32, 1.0))),
            )
            .child(
                MacSwitch::new(false)
                    .key("qa-og-sw-off")
                    .state(ControlState::Pressed)
                    .build(&over),
            )
            .child(
                MacSwitch::new(true)
                    .key("qa-og-sw-on")
                    .state(ControlState::Pressed)
                    .build(&over),
            )
            .child(
                MacSlider::new("qa-og-sl", 0.50)
                    .mode(SliderMode::CenterBiasedTicked { count: 5 })
                    .state(ControlState::Pressed)
                    .width(140.0)
                    .build(&over),
            )
            .child(
                MacDial::new("qa-og-dial", 234.0)
                    .size(ControlSize::Large)
                    .build(&over),
            )
            .child(
                MacStepper::new(5.0)
                    .key("qa-og-st")
                    .layout(StepperLayout::NoField)
                    .build(&over),
            );

        // Row 5: Vertical & Horizontal MacScrollArea
        let mut v_list = col().w_full().gap(4.0);
        for i in 0..14 {
            v_list = v_list.child(
                el().h(16.0)
                    .child(text(format!("Item {i}")).color(theme.palette().label_primary)),
            );
        }
        let mut h_strip = row().h_full().gap(8.0);
        for i in 0..14 {
            h_strip = h_strip.child(
                el().w(44.0)
                    .h(24.0)
                    .child(text(format!("C{i}")).color(theme.palette().label_primary)),
            );
        }
        let row5 = row()
            .gap(16.0)
            .center_y()
            .child(
                MacScrollArea::new("qa-v-scroll", v_list)
                    .size(160.0, 64.0)
                    .build(theme),
            )
            .child(
                MacScrollArea::new("qa-h-scroll", h_strip)
                    .axes(MacScrollAxes::Horizontal)
                    .size(180.0, 48.0)
                    .build(theme),
            );

        col()
            .w_full()
            .h_full()
            .fill(bg)
            .padding(18.0)
            .gap(16.0)
            .child(row1)
            .child(row2)
            .child(row3)
            .child(over_strip)
            .child(row5)
    }

    let (w_pt, h_pt, scale) = (760.0, 340.0, 2.0_f32);
    let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
    let off = Offscreen::new(&gpu.device, pw, ph);

    for (name, theme) in [
        (
            "b3a_track2_light.png",
            MacTheme::light().with_reduce_motion(true),
        ),
        (
            "b3a_track2_dark.png",
            MacTheme::dark().with_reduce_motion(true),
        ),
        (
            "b3a_track2_dark_rt.png",
            MacTheme::dark()
                .with_reduce_motion(true)
                .with_reduce_transparency(true),
        ),
    ] {
        let mut rt = Runtime::new(
            theme,
            build_sheet,
            (w_pt, h_pt),
            Env::new(theme.dark, scale),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &off,
            &mut rt,
        );
        let rgba = off.read(&gpu.device);
        assert_eq!(rgba.len(), (pw * ph * 4) as usize);
        maybe_save_qa_png(name, pw, ph, &rgba);
    }
    if let Some(misses) = precompiled_misses(&gpu.device) {
        assert_eq!(misses, 0);
    }
    if let Some(misses) = macos_optical::precompiled_misses(&gpu.device) {
        assert_eq!(misses, 0);
    }
}
