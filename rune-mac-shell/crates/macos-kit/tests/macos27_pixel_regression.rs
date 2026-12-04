//! Layer 2 Quantitative macOS 27 (Liquid Glass) GPU Pixel Regression Suite.
//!
//! Implements `docs/macos27-audit/RUNE_REFACTOR_ROADMAP.md` §2.1–2.2 quantitative automated GPU
//! gates using `rune::render::Offscreen` at `scale = 2.0` / `4.0` across BOTH bright `#F8F7F4`
//! and dark/split backdrops, emitting diagnostic PNGs to `$env:MACOS_KIT_QA_DIR` when set:
//! 1. `magnify_lens_clear_center_and_snell_refraction`
//! 2. `specular_rim_linear_dodge_and_conic_wheel`
//! 3. `floating_overlays_perimeter_alpha_zero`
//! 4. `accessibility_reduce_transparency_and_reduce_motion`
//! 5. `all_21_pointers_and_precompiled_misses_zero`

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use macos_kit::chrome::{MacUtilityPanel, MacUtilityPanelTabBar};
use macos_kit::controls::{MacColorWheel, MacSwitch, MacSwitchInteraction};
use macos_kit::icons::{MacIcon, PointerKind};
use macos_kit::interaction::{Spring1D, TransientGlassDriver};
use macos_kit::materials::{
    apply_liquid_glass, apply_liquid_glass_dock, apply_liquid_glass_with_spec, apply_magnify_lens,
    apply_scroll_edge_soft, apply_sidebar_material, apply_vibrant_blend,
    liquid_glass_spec_for_tier,
};
use macos_kit::motion::{
    AnalyticSpring1D, MacMotion, MacMotionProfile, REDUCE_MOTION_MAX_FADE_MS, SPRING_CONTROL,
    SPRING_DISCLOSURE, SPRING_DOCK_AUTOHIDE, SPRING_DOCK_ENVELOPE, SPRING_MATERIALIZE_ENTER,
    SPRING_MATERIALIZE_EXIT, SPRING_MENU_OPEN, SPRING_PANEL_POP, SPRING_PRESS_RELEASE,
    SPRING_SEGMENT_GLIDE, SPRING_SHEET, SPRING_SLIDER_MAGNIFY, SPRING_SWITCH_STRETCH,
    container_leads_content_anim,
};
use macos_kit::overlays::{
    AlertAction, AlertLayout, MacAlert, MacMenu, MacMenuItem, MacNotificationBanner, MacPopover,
    MacSaveDialog, MacSheet, NotificationPresentation, PopoverArrowAlignment, PopoverEdge,
    PopoverMotionMetrics, SaveDialogSize, SheetMotionState, alert_layout_metrics,
};
use macos_kit::theme::{ControlState, MacTheme};
use macos_kit::tokens::colors::{FigmaBlendMode, MacAccent, srgb_rgba};
use macos_kit::tokens::glass::{
    GlassTier, POPOVER_SHADOW_MARGIN_DIP, WINDOW_SHADOW_MARGIN_DIP,
};
use macos_kit::{OpticalComponentKind, OpticalTuningHandle};
use macos_kit::tokens::sizes::{
    ALERT_CORNER_RADIUS_DIP, CAPSULE_RADIUS_DIP, ControlSize, DOCK_CORNER_RADIUS_DIP,
    MENU_CORNER_RADIUS_DIP, SwitchSizeMetrics,
};
use macos_kit::tokens::typography::{
    MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS, MacTextRole, MacTypography,
};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};
use rune::{Anim, Color, Cx, El, Env, Runtime, Spring, col, el, icon, row, text};

const PAPER_WHITE_RGB: (u8, u8, u8) = (248, 247, 244);

fn paper_white() -> Color {
    srgb_rgba(PAPER_WHITE_RGB.0, PAPER_WHITE_RGB.1, PAPER_WHITE_RGB.2, 1.0)
}

fn sharp_blue() -> Color {
    srgb_rgba(0, 68, 255, 1.0)
}

fn mid_slate() -> Color {
    srgb_rgba(58, 61, 69, 1.0)
}

fn qa_output_dir() -> Option<PathBuf> {
    std::env::var("MACOS_KIT_QA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
}

fn maybe_save_png(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let Some(dir) = qa_output_dir() else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("create MACOS_KIT_QA_DIR");
    let path = dir.join(name);
    let file = File::create(&path).expect("create regression png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write regression png header");
    png_writer
        .write_image_data(rgba)
        .expect("write regression png data");
}

struct RenderedFrame {
    pw: u32,
    ph: u32,
    px: Vec<u8>,
}

impl RenderedFrame {
    fn px_at(&self, x: u32, y: u32) -> [u8; 4] {
        let cx = x.min(self.pw.saturating_sub(1)) as usize;
        let cy = y.min(self.ph.saturating_sub(1)) as usize;
        let idx = (cy * self.pw as usize + cx) * 4;
        [
            self.px[idx],
            self.px[idx + 1],
            self.px[idx + 2],
            self.px[idx + 3],
        ]
    }
}

fn luma(px: [u8; 4]) -> f32 {
    0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2])
}

#[derive(Clone, Copy)]
struct RenderOpts {
    scale: f32,
    dark: bool,
    transparent: bool,
}

fn render_offscreen<S: 'static>(
    gpu: &Gpu,
    renderer: &mut Renderer,
    state: S,
    view: fn(&S, &mut Cx<S>) -> El,
    size_dip: (f32, f32),
    opts: RenderOpts,
) -> RenderedFrame {
    let (w_dip, h_dip) = size_dip;
    let mut rt = Runtime::new(state, view, (w_dip, h_dip), Env::new(opts.dark, opts.scale));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.set_transparent(opts.transparent);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let pw = (w_dip * opts.scale).round() as u32;
    let ph = (h_dip * opts.scale).round() as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(
        renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let px = target.read(&gpu.device);
    RenderedFrame { pw, ph, px }
}

fn assert_perimeter_alpha_zero(frame: &RenderedFrame, label: &str) {
    let w = frame.pw as usize;
    let h = frame.ph as usize;
    for x in 0..w {
        let top_a = frame.px[x * 4 + 3];
        let bot_a = frame.px[((h - 1) * w + x) * 4 + 3];
        assert_eq!(top_a, 0, "{label}: top perimeter x={x} has alpha={top_a}");
        assert_eq!(
            bot_a, 0,
            "{label}: bottom perimeter x={x} has alpha={bot_a}"
        );
    }
    for y in 0..h {
        let left_a = frame.px[(y * w) * 4 + 3];
        let right_a = frame.px[(y * w + (w - 1)) * 4 + 3];
        assert_eq!(
            left_a, 0,
            "{label}: left perimeter y={y} has alpha={left_a}"
        );
        assert_eq!(
            right_a, 0,
            "{label}: right perimeter y={y} has alpha={right_a}"
        );
    }
}

fn count_outer_shadow_pixels(frame: &RenderedFrame, inset_x: u32, inset_y: u32) -> usize {
    let mut count = 0usize;
    let x0 = inset_x.min(frame.pw);
    let x1 = frame.pw.saturating_sub(inset_x);
    let y0 = inset_y.min(frame.ph);
    let y1 = frame.ph.saturating_sub(inset_y);
    for y in 0..frame.ph {
        for x in 0..frame.pw {
            let outside_card = x < x0 || x >= x1 || y < y0 || y >= y1;
            if outside_card && frame.px_at(x, y)[3] > 2 {
                count += 1;
            }
        }
    }
    count
}

// ============================================================================
// Test 1: MagnifyLens Clear Center (< 2 LSB over #F8F7F4) & Snell Refraction
// ============================================================================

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

// ============================================================================
// Test 2: Specular Rim LINEAR_DODGE Lift (Menu/Dock/Small) & Conic Wheel Hues
// ============================================================================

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

// ============================================================================
// Test 3: Floating Overlays Outermost 1px Perimeter Alpha == 0 Redline
// ============================================================================

#[test]
fn floating_overlays_perimeter_alpha_zero() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("macos27_pixel_regression: skipping GPU test 3 (no adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 2.0_f32;

    // Confirm Alert corner radius constant matches r = 34.0 DIP spec.
    assert_eq!(ALERT_CORNER_RADIUS_DIP, 34.0);
    assert_eq!(
        alert_layout_metrics(AlertLayout::SideBySide).corner_radius,
        34.0
    );

    let win_m = WINDOW_SHADOW_MARGIN_DIP;
    let pop_m = POPOVER_SHADOW_MARGIN_DIP;

    // 1. MacPopover with Cartouche UNION (Centered Bottom + Corner-Anchored Top/Start)
    for (label, edge, align) in [
        ("MacPopover_Cartouche_BottomCenter", PopoverEdge::Bottom, PopoverArrowAlignment::Center),
        ("MacPopover_Cartouche_TopStart", PopoverEdge::Top, PopoverArrowAlignment::Start),
    ] {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (edge, align),
            |&(edge, align), _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacPopover::new()
                        .key("qa-pop-perimeter")
                        .title("Popover UNION")
                        .edge(edge)
                        .arrow_alignment(align)
                        .show_arrow(true)
                        .size(220.0, 120.0)
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .child(
                            text("Cartouche SDF + soft shadow")
                                .font(MacTypography::style(MacTextRole::Body, false))
                                .color(theme.palette().label_secondary),
                        )
                        .build(&theme),
                )
            },
            (220.0 + win_m * 2.0, 120.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, label);
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "{label}: expected rendered outer elevation shadow inside wrapper margin"
        );
    }

    // 2. MacMenu
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacMenu::new()
                        .key("qa-menu-perimeter")
                        .width(220.0)
                        .header("Actions")
                        .item(
                            MacMenuItem::new("open", "Open File")
                                .icon(&MacIcon::DOC)
                                .checked(true)
                                .shortcut("⌘O")
                                .key_selected(true),
                        )
                        .separator()
                        .item(MacMenuItem::new("del", "Delete").destructive(true))
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (220.0 + win_m * 2.0, 140.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacMenu");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacMenu: expected rendered outer elevation shadow"
        );
    }

    // 3. MacAlert (`r = 34.0`, SideBySide)
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacAlert::new("Save Changes?", "Your document has unsaved edits.")
                        .key("qa-alert-perimeter")
                        .layout(AlertLayout::SideBySide)
                        .action(AlertAction::cancel("Cancel"))
                        .action(AlertAction::primary("Save"))
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (260.0 + win_m * 2.0, 180.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacAlert_r34");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacAlert_r34: expected rendered outer elevation shadow"
        );
    }

    // 4. MacSheet
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacSheet::new()
                        .key("qa-sheet-perimeter")
                        .title("Export Settings")
                        .subtitle("macOS 27 Full-Bleed Sheet")
                        .width(420.0)
                        .height(220.0)
                        .content_padding(16.0)
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .child(
                            text("WindowActive r=54 elevation shadow probe")
                                .font(MacTypography::style(MacTextRole::Body, false))
                                .color(theme.palette().label_secondary),
                        )
                        .build(&theme),
                )
            },
            (420.0 + win_m * 2.0, 220.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacSheet");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacSheet: expected rendered outer elevation shadow"
        );
    }

    // 5. MacSaveDialog (Small 390x318 + Large 1000x448)
    for (label, dlg_sz, (cw, ch)) in [
        ("MacSaveDialog_Small", SaveDialogSize::Small, SaveDialogSize::Small.dimensions()),
        ("MacSaveDialog_Large", SaveDialogSize::Large, SaveDialogSize::Large.dimensions()),
    ] {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            dlg_sz,
            |&dlg_sz, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacSaveDialog::new(dlg_sz)
                        .key("qa-save-perimeter")
                        .filename("LiquidGlassSpec.md")
                        .tags("Design")
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (cw + win_m * 2.0, ch + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, label);
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "{label}: expected rendered outer elevation shadow"
        );
    }

    // 6. MacNotificationBanner stacked (`344×8` rear stack strip)
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacNotificationBanner::new("Messages", "Liquid Glass regression stack check.")
                        .key("qa-notif-stack-perimeter")
                        .timestamp("now")
                        .attachment_thumbnail(&MacIcon::STAR, MacAccent::Blue)
                        .presentation(NotificationPresentation::Stack { count: 3 })
                        .shadow_margin(WINDOW_SHADOW_MARGIN_DIP)
                        .build(&theme),
                )
            },
            (344.0 + win_m * 2.0, 96.0 + win_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacNotificationBanner_Stacked_344x8");
        assert!(
            count_outer_shadow_pixels(&frame, (win_m * scale) as u32, (win_m * scale) as u32) > 200,
            "MacNotificationBanner_Stacked_344x8: expected rendered outer elevation shadow"
        );
    }

    // 7. MacUtilityPanel (`18pt` header + 5 tabs + opaque Window Background + `UtilityPanel` shadow)
    {
        let frame = render_offscreen(
            &gpu,
            &mut renderer,
            (),
            |_, _| {
                let theme = MacTheme::dark().with_dpi_scale(2.0);
                el().w_full().h_full().center().child(
                    MacUtilityPanel::new("Inspector")
                        .key("qa-utility-perimeter")
                        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                        .size(280.0, 180.0)
                        .tab_bar(MacUtilityPanelTabBar::five_default_tabs(2), &theme)
                        .shadow_headroom(Some(POPOVER_SHADOW_MARGIN_DIP))
                        .content(
                            text("Opaque Window Background + 5 tabs")
                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                .color(theme.palette().label_secondary),
                        )
                        .build(&theme),
                )
            },
            (280.0 + pop_m * 2.0, 180.0 + pop_m * 2.0),
            RenderOpts {
                scale,
                dark: true,
                transparent: true,
            },
        );
        assert_perimeter_alpha_zero(&frame, "MacUtilityPanel");
        assert!(
            count_outer_shadow_pixels(&frame, (pop_m * scale) as u32, (pop_m * scale) as u32) > 100,
            "MacUtilityPanel: expected rendered outer elevation shadow"
        );
    }

    // Diagnostic composite over split `#F8F7F4` / dark `#16181F` backdrop for multimodal visual QA.
    let sheet = render_offscreen(
        &gpu,
        &mut renderer,
        (),
        |_, _| {
            let light = MacTheme::light().with_dpi_scale(2.0);
            let dark = MacTheme::dark().with_dpi_scale(2.0);
            el().w_full()
                .h_full()
                .child(el().absolute(0.0, 0.0).size(640.0, 560.0).fill(paper_white()))
                .child(
                    el().absolute(640.0, 0.0)
                        .size(640.0, 560.0)
                        .fill(srgb_rgba(22, 24, 31, 1.0)),
                )
                .child(
                    row()
                        .w_full()
                        .h_full()
                        .padding(24.0)
                        .gap(24.0)
                        .items_start()
                        .child(
                            col()
                                .w(592.0)
                                .gap(16.0)
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacPopover::new()
                                                .key("sheet-pop-light")
                                                .title("Popover UNION")
                                                .edge(PopoverEdge::Bottom)
                                                .show_arrow(true)
                                                .size(210.0, 108.0)
                                                .no_shadow_margin()
                                                .child(
                                                    text("Seamless Cartouche SDF")
                                                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                        .color(light.palette().label_secondary),
                                                )
                                                .build(&light),
                                        )
                                        .child(
                                            MacAlert::new("Delete Item?", "Move selection to Trash.")
                                                .key("sheet-alert-light")
                                                .action(AlertAction::cancel("Cancel"))
                                                .action(AlertAction::destructive("Delete"))
                                                .shadow_margin(0.0)
                                                .build(&light),
                                        ),
                                )
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacNotificationBanner::new(
                                                "Calendar",
                                                "Design review starts in 5 minutes.",
                                            )
                                            .key("sheet-notif-light")
                                            .timestamp("now")
                                            .attachment_thumbnail(&MacIcon::BELL, MacAccent::Orange)
                                            .presentation(NotificationPresentation::Stack { count: 3 })
                                            .build(&light),
                                        )
                                        .child(
                                            MacMenu::new()
                                                .key("sheet-menu-light")
                                                .width(200.0)
                                                .header("Edit")
                                                .item(
                                                    MacMenuItem::new("copy", "Copy")
                                                        .icon(&MacIcon::DOC)
                                                        .checked(true)
                                                        .shortcut("⌘C")
                                                        .key_selected(true),
                                                )
                                                .separator()
                                                .item(MacMenuItem::new("paste", "Paste").shortcut("⌘V"))
                                                .shadow_margin(0.0)
                                                .build(&light),
                                        ),
                                )
                                .child(
                                    MacUtilityPanel::new("Inspector")
                                        .key("sheet-util-light")
                                        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                                        .size(280.0, 130.0)
                                        .tab_bar(MacUtilityPanelTabBar::five_default_tabs(1), &light)
                                        .content(
                                            text("Opaque 18pt header · 5 tabs")
                                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                .color(light.palette().label_secondary),
                                        )
                                        .build(&light),
                                ),
                        )
                        .child(
                            col()
                                .w(592.0)
                                .gap(16.0)
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacPopover::new()
                                                .key("sheet-pop-dark")
                                                .title("Popover Corner")
                                                .edge(PopoverEdge::Top)
                                                .arrow_alignment(PopoverArrowAlignment::Start)
                                                .show_arrow(true)
                                                .size(210.0, 108.0)
                                                .no_shadow_margin()
                                                .child(
                                                    text("Top-Start 39.01×30.5")
                                                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                        .color(dark.palette().label_secondary),
                                                )
                                                .build(&dark),
                                        )
                                        .child(
                                            MacAlert::new("Restart Now?", "Software update ready.")
                                                .key("sheet-alert-dark")
                                                .action(AlertAction::cancel("Later"))
                                                .action(AlertAction::primary("Restart"))
                                                .shadow_margin(0.0)
                                                .build(&dark),
                                        ),
                                )
                                .child(
                                    row()
                                        .gap(16.0)
                                        .items_start()
                                        .child(
                                            MacNotificationBanner::new(
                                                "Mail",
                                                "macOS 27 Liquid Glass audit passed.",
                                            )
                                            .key("sheet-notif-dark")
                                            .timestamp("2m ago")
                                            .attachment_thumbnail(&MacIcon::STAR, MacAccent::Blue)
                                            .presentation(NotificationPresentation::Stack { count: 4 })
                                            .build(&dark),
                                        )
                                        .child(
                                            MacMenu::new()
                                                .key("sheet-menu-dark")
                                                .width(200.0)
                                                .header("View")
                                                .item(
                                                    MacMenuItem::new("grid", "Show Grid")
                                                        .icon(&MacIcon::SIDEBAR_LEFT)
                                                        .checked(true)
                                                        .shortcut("⌘G")
                                                        .key_selected(true),
                                                )
                                                .separator()
                                                .item(MacMenuItem::new("reset", "Reset").shortcut("⌘0"))
                                                .shadow_margin(0.0)
                                                .build(&dark),
                                        ),
                                )
                                .child(
                                    MacUtilityPanel::new("Inspector")
                                        .key("sheet-util-dark")
                                        .title_icon(&MacIcon::SLIDERS_HORIZONTAL)
                                        .size(280.0, 130.0)
                                        .tab_bar(MacUtilityPanelTabBar::five_default_tabs(2), &dark)
                                        .content(
                                            text("Opaque 18pt header · 5 tabs")
                                                .font(MacTypography::style(MacTextRole::Subheadline, false))
                                                .color(dark.palette().label_secondary),
                                        )
                                        .build(&dark),
                                ),
                        ),
                )
        },
        (1280.0, 560.0),
        RenderOpts {
            scale: 1.5,
            dark: false,
            transparent: false,
        },
    );
    maybe_save_png(
        "regression_03_floating_overlays_split_150.png",
        sheet.pw,
        sheet.ph,
        &sheet.px,
    );
}

// ============================================================================
// Test 4: Accessibility Reduce Transparency & Reduce Motion Contracts
// ============================================================================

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

// ============================================================================
// Test 5: All 21 Pointers (Native ViewBox + Hotspots) & precompiled_misses == 0
// ============================================================================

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

// ============================================================================
// Test 6: 12-Direction Unified SDF Popover (Zero Throat Seam, 43pt Safe Inset,
//         2.5pt Rounded Apex, & Dark/Light Frosted Translucency)
// ============================================================================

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

    // Check Top/Start (`body_x = 36..216`, `body_y = 36..148`, `arrow_cx = 36 + 43 = 79.0`):
    // (a) Zero horizontal bright seam across arrow throat (`y = 36.0..37.5` at `x = 79.0`) vs deep interior (`y = 56.0`):
    let interior_ts = luma(px_dip(79.0, 56.0));
    let throat_max = (0..12)
        .map(|i| luma(px_dip(79.0, 35.0 + i as f32 * 0.25)))
        .fold(0.0_f32, f32::max);
    let throat_min = (0..12)
        .map(|i| luma(px_dip(79.0, 35.0 + i as f32 * 0.25)))
        .fold(255.0_f32, f32::min);
    assert!(
        (throat_max - interior_ts).abs() < 12.0 && (interior_ts - throat_min).abs() < 12.0,
        "Top/Start arrow throat must have zero horizontal rim/shadow seam! interior={interior_ts:.1}, throat=[{throat_min:.1}..{throat_max:.1}]"
    );

    // (b) Arrow tip is intact and unclipped at `y = 36.0 - 9.5 = 26.5` (with top specular rim brighter than dark backdrop):
    let bg_luma = luma(px_dip(10.0, 10.0));
    let tip_peak = (0..16)
        .map(|i| luma(px_dip(79.0, 24.5 + i as f32 * 0.25)))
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
