//! Headless GPU visual snapshot tests for Stage Manager M1 (Left/Right 3D mirroring, hover
//! lift, Mode A/B cards, positive-depth icon badges, dark/light/reduce-transparency themes).

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Color, Cx, El, Env, Runtime, el};
use shell_ui::{
    ControlCenterSheetKind, ControlCenterState, PopoverCallbacks, PopoverContent, PopoverState,
    SidebarEdge, StageAnimMode, StageManagerCcState, StagePreviewConfig, StageSpringPreset,
    UiLocale, compute_popover_size_dip, popover_view, render_stage_manager_5groups_preview_rgba,
    render_stage_manager_fan_preview_rgba, render_stage_manager_flight_sharpness_rgba,
    render_stage_manager_preview_rgba,
};

fn srgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    let lin = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    Color { r: lin(r), g: lin(g), b: lin(b), a }
}

fn snapshot_dir() -> PathBuf {
    std::env::var("SHELL_UI_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("windowsex-test-artifacts").join("stage_manager"))
}

fn write_png(name: &str, width: u32, height: u32, rgba: &[u8]) -> PathBuf {
    let dir = snapshot_dir();
    std::fs::create_dir_all(&dir).expect("create stage_manager snapshot dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create snapshot file");
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("write png header");
    writer.write_image_data(rgba).expect("write png bytes");
    path
}

fn non_bg_pixel_count(rgba: &[u8]) -> usize {
    if rgba.len() < 4 {
        return 0;
    }
    let bg = [rgba[0], rgba[1], rgba[2]];
    let (chunks, _) = rgba.as_chunks::<4>();
    chunks
        .iter()
        .filter(|px| {
            px[0].abs_diff(bg[0]) > 4 || px[1].abs_diff(bg[1]) > 4 || px[2].abs_diff(bg[2]) > 4
        })
        .count()
}

#[test]
fn render_stage_manager_left_right_light_dark_and_reduce_transparency_snapshots() {
    let cases = [
        ("stage_left_dark.png", SidebarEdge::Left, true, false, Some(1)),
        ("stage_right_dark.png", SidebarEdge::Right, true, false, Some(1)),
        ("stage_left_light.png", SidebarEdge::Left, false, false, Some(0)),
        ("stage_right_light.png", SidebarEdge::Right, false, false, Some(0)),
        ("stage_left_dark_rt.png", SidebarEdge::Left, true, true, Some(1)),
        ("stage_left_light_rt.png", SidebarEdge::Left, false, true, Some(2)),
    ];

    for (name, edge, dark_mode, reduce_transparency, hovered_slot) in cases {
        let cfg = StagePreviewConfig {
            width_dip: 420,
            height_dip: 540,
            scale: 2.0,
            edge,
            hovered_slot,
            drag_highlight_slot: None,
            dark_mode,
            reduce_transparency,
        };
        let (w, h, rgba) = render_stage_manager_preview_rgba(cfg)
            .expect("headless wgpu preview render must succeed");
        assert_eq!(w, 840);
        assert_eq!(h, 1080);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let active_px = non_bg_pixel_count(&rgba);
        assert!(active_px > 25_000, "{name} had unexpectedly few drawn pixels: {active_px}");
        let path = write_png(name, w, h, &rgba);
        println!("STAGE_SNAPSHOT {} => {}", name, path.display());
    }
}

fn cc_demo_state(sm_enabled: bool) -> ControlCenterState {
    ControlCenterState {
        volume_percent: 68,
        is_muted: false,
        night_light_enabled: Some(false),
        energy_saver_enabled: Some(false),
        dock_auto_hide: true,
        desktop_icons_visible: true,
        locale: UiLocale::ZhCn,
        stage_manager: Some(StageManagerCcState {
            enabled: sm_enabled,
            show_recent_apps_sidebar: true,
            click_wallpaper_to_reveal_desktop: true,
            group_same_app_windows_together: true,
            force_left_on_all_monitors: false,
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn snap_cc_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
    const PAD: f32 = 22.0;
    let (cw, ch) = s.size_dip();
    let radius = s.corner_radius_dip();
    let (dark, reduce_transparency) = (s.dark, s.reduce_transparency);
    let bg = if dark {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(
                1.15,
                [
                    (0.0, srgba(24, 34, 68, 1.0)),
                    (0.45, srgba(68, 44, 118, 1.0)),
                    (1.0, srgba(182, 74, 112, 1.0)),
                ],
            )
    } else {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .linear_gradient(
                1.15,
                [
                    (0.0, srgba(206, 224, 248, 1.0)),
                    (0.5, srgba(232, 222, 246, 1.0)),
                    (1.0, srgba(246, 224, 214, 1.0)),
                ],
            )
    };
    let host_fill = match (dark, reduce_transparency) {
        (true, true) => srgba(32, 34, 42, 0.96),
        (true, false) => srgba(32, 35, 44, 0.72),
        (false, true) => srgba(242, 244, 248, 0.96),
        (false, false) => srgba(244, 246, 252, 0.68),
    };
    el().w_full()
        .h_full()
        .child(bg)
        .child(
            el().absolute(PAD, PAD)
                .size(cw, ch)
                .radius(radius)
                .continuous_corners()
                .fill(host_fill),
        )
        .child(el().absolute(PAD, PAD).size(cw, ch).child(popover_view(s, cx)))
}

#[test]
fn control_center_stage_manager_tile_and_sheet_state_transitions() {
    let toggle_hits = Arc::new(AtomicUsize::new(0));
    let sidebar_hits = Arc::new(AtomicUsize::new(0));
    let anim_hits = Arc::new(AtomicUsize::new(0));
    let spring_hits = Arc::new(AtomicUsize::new(0));
    let callbacks = PopoverCallbacks {
        on_toggle_stage_manager: Some({
            let toggle_hits = Arc::clone(&toggle_hits);
            Arc::new(move || {
                toggle_hits.fetch_add(1, Ordering::Relaxed);
            })
        }),
        on_toggle_stage_sidebar: Some({
            let sidebar_hits = Arc::clone(&sidebar_hits);
            Arc::new(move || {
                sidebar_hits.fetch_add(1, Ordering::Relaxed);
            })
        }),
        on_set_stage_anim_mode: Some({
            let anim_hits = Arc::clone(&anim_hits);
            Arc::new(move |_| {
                anim_hits.fetch_add(1, Ordering::Relaxed);
            })
        }),
        on_set_stage_spring_preset: Some({
            let spring_hits = Arc::clone(&spring_hits);
            Arc::new(move |_| {
                spring_hits.fetch_add(1, Ordering::Relaxed);
            })
        }),
        ..Default::default()
    };

    let content = PopoverContent::ControlCenter(cc_demo_state(false));
    let size = compute_popover_size_dip(&content);
    let mut pop = PopoverState::new(content, callbacks);
    pop.dark = true;
    pop.reduce_transparency = false;
    pop.snap_open_settled();
    let mut rt = Runtime::new(pop, popover_view, size, Env::new(true, 2.0));
    rt.frame(0.0);

    // 0. Hover transitions reach both interactive zones cleanly without breaking clicks.
    let (tx, ty) = rt.find("cc-stage-circle-toggle").expect("cc-stage-circle-toggle exists");
    let (ox, oy) = rt.find("cc-stage-expand-zone").expect("cc-stage-expand-zone exists");
    rt.pointer_move(ox, oy);
    rt.frame(1.0 / 60.0);

    rt.pointer_move(tx, ty);
    rt.frame(1.0 / 60.0);

    // 1. Clicking the Stage Manager tile circle toggles enabled state + fires callback.
    rt.pointer_down(tx, ty);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert_eq!(toggle_hits.load(Ordering::Relaxed), 1);

    // 2. Clicking the tile expand zone opens the StageManager floating sheet;
    //    clicking the sidebar switch toggles show_recent_apps_sidebar.
    rt.pointer_move(ox, oy);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(ox, oy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.active_floating_sheet, Some(ControlCenterSheetKind::StageManager));

    rt.update(|s, _| s.snap_cc_floating_sheet_settled(ControlCenterSheetKind::StageManager));
    rt.frame(0.0);
    let (sx, sy) = rt.find("cc-sm-opt-sidebar").expect("cc-sm-opt-sidebar exists");
    rt.pointer_down(sx, sy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert_eq!(sidebar_hits.load(Ordering::Relaxed), 1);

    let (ax, ay) = rt.find("cc-sm-anim-arc").expect("cc-sm-anim-arc exists");
    rt.pointer_down(ax, ay);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(ax, ay);
    rt.frame(1.0 / 60.0);
    assert_eq!(anim_hits.load(Ordering::Relaxed), 1);

    let (px, py) = rt.find("cc-sm-spring-bouncy").expect("cc-sm-spring-bouncy exists");
    rt.pointer_down(px, py);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(px, py);
    rt.frame(1.0 / 60.0);
    assert_eq!(spring_hits.load(Ordering::Relaxed), 1);

    let PopoverContent::ControlCenter(cc) = &rt.state.content else {
        panic!("expected ControlCenter content");
    };
    assert!(cc.stage_manager.as_ref().is_some_and(|cfg| {
        cfg.enabled
            && !cfg.show_recent_apps_sidebar
            && cfg.anim_mode == StageAnimMode::Arc
            && cfg.spring_preset == StageSpringPreset::Bouncy
    }));
}

#[test]
fn render_control_center_stage_manager_tile_and_sheet_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping Control Center Stage Manager snapshots (no headless GPU)");
        return;
    };
    let scale = 2.0_f32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let cases = [
        ("cc_stage_tile_dark.png", true, false, true, false),
        ("cc_stage_tile_light.png", false, false, true, false),
        ("cc_stage_tile_dark_rt.png", true, true, false, false),
        ("cc_stage_tile_light_rt.png", false, true, true, false),
        ("cc_stage_sheet_dark.png", true, false, true, true),
        ("cc_stage_sheet_light.png", false, false, true, true),
        ("cc_stage_sheet_dark_rt.png", true, true, true, true),
        ("cc_stage_sheet_light_rt.png", false, true, true, true),
    ];

    for (name, dark, reduce_transparency, enabled, open_sheet) in cases {
        let content = PopoverContent::ControlCenter(cc_demo_state(enabled));
        let (cw, ch) = compute_popover_size_dip(&content);
        const PAD: f32 = 22.0;
        let (w_dip, h_dip) = (cw + PAD * 2.0, ch + PAD * 2.0);
        let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
        let mut pop = PopoverState::new(content, PopoverCallbacks::default());
        pop.dark = dark;
        pop.reduce_transparency = reduce_transparency;
        pop.snap_open_settled();
        if open_sheet {
            pop.snap_cc_floating_sheet_settled(ControlCenterSheetKind::StageManager);
        }
        let mut rt = Runtime::new(pop, snap_cc_view, (w_dip, h_dip), Env::new(dark, scale));
        let target = Offscreen::new(&gpu.device, pw, ph);
        rt.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let rgba = target.read(&gpu.device);
        let path = write_png(name, pw, ph, &rgba);
        println!("CC_STAGE_SNAPSHOT {} => {}", name, path.display());
    }

    // Full-width Stage Manager row (matching Desktop/no-NightLight layout from screenshot)
    // across Dark, Light, and Reduce Transparency with outer-card vs circle hover states.
    enum HoverTarget {
        Outer,
        Circle,
    }
    let full_cases = [
        ("cc_stage_full_hover_dark.png", true, false, false, HoverTarget::Outer),
        ("cc_stage_full_hover_light.png", false, false, false, HoverTarget::Outer),
        ("cc_stage_full_hover_dark_rt.png", true, true, false, HoverTarget::Outer),
        ("cc_stage_full_hover_light_rt.png", false, true, true, HoverTarget::Outer),
        ("cc_stage_full_circle_hover_dark.png", true, false, false, HoverTarget::Circle),
    ];
    for (name, dark, reduce_transparency, enabled, hover_target) in full_cases {
        let mut cc = cc_demo_state(enabled);
        cc.night_light_enabled = None;
        let content = PopoverContent::ControlCenter(cc);
        let (cw, ch) = compute_popover_size_dip(&content);
        const PAD: f32 = 22.0;
        let (w_dip, h_dip) = (cw + PAD * 2.0, ch + PAD * 2.0);
        let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
        let mut pop = PopoverState::new(content, PopoverCallbacks::default());
        pop.dark = dark;
        pop.reduce_transparency = reduce_transparency;
        pop.snap_open_settled();
        let mut rt = Runtime::new(pop, snap_cc_view, (w_dip, h_dip), Env::new(dark, scale));
        rt.frame(0.0);
        let key = match hover_target {
            HoverTarget::Outer => "cc-stage-expand-zone",
            HoverTarget::Circle => "cc-stage-circle-toggle",
        };
        let (hx, hy) = rt.find(key).expect("stage manager hover target exists");
        rt.pointer_move(hx, hy);
        for _ in 0..8 {
            rt.frame(1.0 / 30.0);
        }
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let rgba = target.read(&gpu.device);
        let path = write_png(name, pw, ph, &rgba);
        println!("CC_STAGE_SNAPSHOT {} => {}", name, path.display());
    }
}

#[test]
fn render_stage_manager_stack_hover_and_drag_merge_highlight_snapshots() {
    let cases = [
        ("stage_stack_static.png", None, None),
        ("stage_stack_hover.png", Some(0), None),
        ("stage_drag_mag_lift_no_blue.png", Some(1), Some(1)),
    ];
    for (name, hovered_slot, drag_highlight_slot) in cases {
        let cfg = StagePreviewConfig {
            width_dip: 420,
            height_dip: 540,
            scale: 2.0,
            edge: SidebarEdge::Left,
            hovered_slot,
            drag_highlight_slot,
            dark_mode: true,
            reduce_transparency: false,
        };
        let (w, h, rgba) = render_stage_manager_preview_rgba(cfg)
            .expect("headless wgpu preview render must succeed");
        let path = write_png(name, w, h, &rgba);
        println!("STAGE_STACK_SNAPSHOT {} => {}", name, path.display());
    }

    let fan_cases = [
        ("stage_fan_strip_left_dark.png", StageAnimMode::Strip, SidebarEdge::Left, true, false),
        ("stage_fan_arc_right_dark.png", StageAnimMode::Arc, SidebarEdge::Right, true, false),
        ("stage_fan_strip_left_light.png", StageAnimMode::Strip, SidebarEdge::Left, false, false),
        ("stage_fan_strip_left_rt.png", StageAnimMode::Strip, SidebarEdge::Left, true, true),
    ];
    for (name, mode, edge, dark, rt) in fan_cases {
        let (w, h, rgba) = render_stage_manager_fan_preview_rgba(mode, edge, Some(2), None, dark, rt)
            .expect("fan preview render must succeed");
        assert!(non_bg_pixel_count(&rgba) > 40_000, "{name} expected visible fan cards");
        let path = write_png(name, w, h, &rgba);
        println!("STAGE_FAN_SNAPSHOT {} => {}", name, path.display());
    }
}

#[test]
fn render_stage_manager_five_groups_and_tc85_flight_sharpness_snapshots() {
    let cases = [
        ("stage_5groups_dark.png", true, false),
        ("stage_5groups_light.png", false, false),
        ("stage_5groups_rt.png", true, true),
    ];
    for (name, dark, rt) in cases {
        let (w, h, rgba) = render_stage_manager_5groups_preview_rgba(dark, rt)
            .expect("5-group sidebar preview render must succeed");
        assert_eq!((w, h), (720, 1520));
        assert!(non_bg_pixel_count(&rgba) > 120_000, "{name} expected rich 5-group content");
        let path = write_png(name, w, h, &rgba);
        println!("STAGE_5GROUPS_SNAPSHOT {} => {}", name, path.display());
    }

    let (fw, fh, frgba) = render_stage_manager_flight_sharpness_rgba(0.85)
        .expect("tc=0.85 full-res flight render must succeed");
    assert_eq!((fw, fh), (1920, 1080));
    assert!(non_bg_pixel_count(&frgba) > 200_000, "tc=0.85 flight frame unexpectedly sparse");
    let fpath = write_png("stage_flight_tc85_sharp.png", fw, fh, &frgba);
    println!("STAGE_FLIGHT_SNAPSHOT stage_flight_tc85_sharp.png => {}", fpath.display());
}
