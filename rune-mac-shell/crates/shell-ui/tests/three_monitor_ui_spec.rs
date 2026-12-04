//! Three-monitor UI regression tests (Modules 2.2, 4.2, 1.3, 5):
//!
//! 1. Inactive secondary `MenuBar` dims ONLY foreground text/icons to `0.55` opacity while keeping
//!    the background frosted glass tint & hairline 100% identical to the active primary display
//!    (verified both on color tokens and via headless Rune GPU pixel probes).
//! 2. `Dock` auto-hide / maximized dodge / cross-monitor retraction slides strictly via internal
//!    canvas `translate_y > 0` with hardware bottom clipping (`0 px` leak past canvas bottom,
//!    exact `Alpha == 0` on outermost bottom row mid-slide and across 100% of canvas once settled).
//! 3. `DockState::drag_overlay_geometry()` defensive `.clamp()` safety on tiny canvas heights.

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Env, Runtime};
use shell_ui::menubar::{menubar_backdrop_surface_colors, menubar_effective_foreground_colors};
use shell_ui::{
    DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState, DockState, MENUBAR_HEIGHT_DIP,
    MenuBarBackdropMode, MenuBarState, RecycleBinViewState, UiLocale, dock_poll, dock_view,
    menubar_poll, menubar_view,
};

fn build_sample_menubar_state(
    is_active_monitor: bool,
    backdrop_mode: MenuBarBackdropMode,
    dark: bool,
    reduce_transparency: bool,
) -> MenuBarState {
    MenuBarState {
        monitor_id: if is_active_monitor { 1 } else { 2 },
        is_active_monitor,
        active_app_name: "Finder".to_string(),
        active_window_title: "Documents".to_string(),
        clock_text: "10:42".to_string(),
        dark,
        backdrop_mode,
        reduce_transparency,
        reduce_motion: true,
        window_width_dip: 1440.0,
        ..MenuBarState::default()
    }
}

fn build_sample_dock_items() -> Vec<DockItemState> {
    let mut items = Vec::new();
    for (idx, (id, title, rgb)) in [
        ("finder", "Finder", [64u8, 160, 255]),
        ("safari", "Safari", [40, 200, 120]),
        ("notes", "Notes", [255, 200, 48]),
        ("terminal", "Terminal", [180, 120, 255]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut item = DockItemState::new(id, title);
        item.is_pinned = true;
        item.is_running = idx % 2 == 0;
        let mut rgba = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..(64 * 64) {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        item.set_straight_rgba(64, 64, rgba);
        items.push(item);
    }
    items
}

#[test]
fn inactive_secondary_menubar_dims_only_foreground_and_preserves_backdrop_100pct() {
    for mode in [
        MenuBarBackdropMode::FrostedBar,
        MenuBarBackdropMode::TahoeTransparent,
    ] {
        for dark in [true, false] {
            for reduce_transparency in [false, true] {
                let active = build_sample_menubar_state(true, mode, dark, reduce_transparency);
                let inactive = build_sample_menubar_state(false, mode, dark, reduce_transparency);

                assert!(
                    (active.effective_foreground_opacity() - 1.0).abs() < 1e-6,
                    "active MenuBar foreground opacity must be 1.0"
                );
                assert!(
                    (inactive.effective_foreground_opacity() - 0.55).abs() < 1e-6,
                    "inactive secondary MenuBar foreground opacity must be 0.55"
                );

                let active_bg = menubar_backdrop_surface_colors(&active);
                let inactive_bg = menubar_backdrop_surface_colors(&inactive);
                assert_eq!(
                    active_bg, inactive_bg,
                    "inactive secondary MenuBar backdrop tint & hairline must be 100% identical to primary (mode={mode:?}, dark={dark}, rt={reduce_transparency})"
                );
                assert_eq!(
                    active_bg.0.a.to_bits(),
                    inactive_bg.0.a.to_bits(),
                    "backdrop top alpha must be bitwise identical"
                );
                assert_eq!(
                    active_bg.1.a.to_bits(),
                    inactive_bg.1.a.to_bits(),
                    "backdrop bottom alpha must be bitwise identical"
                );

                // Verify ONLY foreground text/icon color alphas are multiplied by exact `0.55`.
                let (a_pri, a_sec, a_mut) = menubar_effective_foreground_colors(&active);
                let (i_pri, i_sec, i_mut) = menubar_effective_foreground_colors(&inactive);
                assert!(
                    (i_pri.a - a_pri.a * 0.55).abs() < 1e-5,
                    "inactive primary fg alpha {} must equal active {} * 0.55",
                    i_pri.a,
                    a_pri.a
                );
                assert!(
                    (i_sec.a - a_sec.a * 0.55).abs() < 1e-5,
                    "inactive secondary fg alpha {} must equal active {} * 0.55",
                    i_sec.a,
                    a_sec.a
                );
                assert!(
                    (i_mut.a - a_mut.a * 0.55).abs() < 1e-5,
                    "inactive muted fg alpha {} must equal active {} * 0.55",
                    i_mut.a,
                    a_mut.a
                );

                if mode == MenuBarBackdropMode::FrostedBar && !reduce_transparency {
                    assert!(
                        active_bg.0.a > 0.20 && active_bg.1.a > 0.20,
                        "FrostedBar glass tint must remain opaque enough to shield underlying titlebars"
                    );
                    assert!(
                        active_bg.2.a > 0.0,
                        "FrostedBar bottom hairline must remain intact on inactive displays"
                    );
                }
                if reduce_transparency {
                    assert!(
                        active_bg.0.a >= 0.95 && active_bg.1.a >= 0.95,
                        "Reduce Transparency MenuBar backdrop must stay >= 0.95 matte on inactive displays"
                    );
                }
            }
        }
    }

    // Also verify smooth spring transition (`reduce_motion = false`) converges to 0.55 foreground
    // while keeping backdrop colors 100% invariant at every intermediate animation step.
    let mut state = build_sample_menubar_state(true, MenuBarBackdropMode::FrostedBar, true, false);
    state.reduce_motion = false;
    let baseline_bg = menubar_backdrop_surface_colors(&state);

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.state.set_active_monitor(false);
    for step in 1..=60 {
        rt.frame(step as f64 * (1.0 / 60.0));
        assert_eq!(
            menubar_backdrop_surface_colors(&rt.state),
            baseline_bg,
            "backdrop tint must never dip during active->inactive focus fade (step={step})"
        );
    }
    assert!(
        (rt.state.effective_foreground_opacity() - 0.55).abs() < 1e-3,
        "inactive secondary MenuBar must settle to 0.55 foreground opacity, got {}",
        rt.state.effective_foreground_opacity()
    );
}

#[test]
fn headless_gpu_inactive_secondary_menubar_matches_primary_glass_pixels_and_dims_foreground() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let (w, h) = (1440u32, MENUBAR_HEIGHT_DIP as u32);

    let render_bar = |renderer: &mut Renderer, active: bool, dark: bool| -> Vec<u8> {
        let state =
            build_sample_menubar_state(active, MenuBarBackdropMode::FrostedBar, dark, false);
        let mut rt = Runtime::new(
            state,
            menubar_view,
            (w as f32, h as f32),
            Env::new(dark, 1.0),
        );
        rt.set_transparent(true);
        rt.frame(0.0);
        let target = Offscreen::new(&gpu.device, w, h);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        target.read(&gpu.device)
    };

    for dark in [true, false] {
        let active_px = render_bar(&mut renderer, true, dark);
        let inactive_px = render_bar(&mut renderer, false, dark);

        // 1. Sample empty center frosted-glass background strip (x in 520..920, y in 1..27):
        //    inactive secondary MenuBar MUST match active primary pixel-for-pixel (0 delta)!
        let mut max_bg_delta: u8 = 0;
        let mut min_bg_alpha: u8 = u8::MAX;
        for y in 1..(h - 1) {
            for x in 520..920 {
                let idx = ((y * w + x) * 4) as usize;
                min_bg_alpha = min_bg_alpha.min(inactive_px[idx + 3]);
                for c in 0..4 {
                    let d = active_px[idx + c].abs_diff(inactive_px[idx + c]);
                    max_bg_delta = max_bg_delta.max(d);
                }
            }
        }
        assert!(
            min_bg_alpha >= 40,
            "FrostedBar glass background strip must render visible tint (dark={dark}, min_alpha={min_bg_alpha})"
        );
        assert_eq!(
            max_bg_delta, 0,
            "inactive secondary MenuBar frosted glass backdrop must be 100% identical to primary (dark={dark}, max RGBA delta={max_bg_delta})"
        );

        // 2. Sample bottom 1px hairline at y = h - 1 across empty center strip: also 100% identical.
        let mut max_hairline_delta: u8 = 0;
        for x in 520..920 {
            let idx = (((h - 1) * w + x) * 4) as usize;
            for c in 0..4 {
                max_hairline_delta =
                    max_hairline_delta.max(active_px[idx + c].abs_diff(inactive_px[idx + c]));
            }
        }
        assert_eq!(
            max_hairline_delta, 0,
            "inactive secondary MenuBar bottom hairline must match primary 100% (dark={dark})"
        );

        // 3. Foreground content region (left Apple icon + Finder title, x in 8..180, y in 4..24):
        //    foreground pixels must be clearly dimmed (reduced contrast against backdrop) on the
        //    inactive secondary MenuBar in BOTH dark and light modes!
        let bg_ref_idx = ((14 * w + 700) * 4) as usize;
        let bg_ref = [
            active_px[bg_ref_idx],
            active_px[bg_ref_idx + 1],
            active_px[bg_ref_idx + 2],
            active_px[bg_ref_idx + 3],
        ];
        let mut active_fg_energy: u64 = 0;
        let mut inactive_fg_energy: u64 = 0;
        for y in 4..24 {
            for x in 8..180 {
                let idx = ((y * w + x) * 4) as usize;
                for c in 0..4 {
                    active_fg_energy += u64::from(active_px[idx + c].abs_diff(bg_ref[c]));
                    inactive_fg_energy += u64::from(inactive_px[idx + c].abs_diff(bg_ref[c]));
                }
            }
        }
        assert!(
            active_fg_energy > 10_000,
            "expected visible foreground glyph contrast on active MenuBar (dark={dark}, energy={active_fg_energy})"
        );
        assert!(
            inactive_fg_energy < active_fg_energy,
            "inactive secondary MenuBar foreground must be dimmed (dark={dark}, inactive_energy={inactive_fg_energy} vs active_energy={active_fg_energy})"
        );
    }
}

#[test]
fn dock_internal_hide_translates_downward_and_clips_0px_past_canvas_bottom() {
    let canvas_w = 900.0_f32;
    let canvas_h = DOCK_WINDOW_HEIGHT_DIP;
    let mut state = DockState::new(
        build_sample_dock_items(),
        DockCallbacks::default(),
        (canvas_w, canvas_h),
    );
    state.set_recycle_bin(RecycleBinViewState {
        is_empty: true,
        item_count: 0,
        icon: rune::Pixels::new(),
        has_icon: false,
        locale: UiLocale::ZhCn,
    });

    let mut rt = Runtime::new(
        state,
        dock_view,
        (canvas_w, canvas_h),
        Env::new(true, 1.0),
    );
    rt.set_transparent(true);
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let rest_bounds = rt.state.current_animated_bounds();
    assert_eq!(rt.state.auto_hide_offset_y(), 0.0);
    assert!((rt.state.pill_hide_opacity_value() - 1.0).abs() < 1e-6);

    // Begin internal auto-hide retraction (`translate_y > 0` inside fixed canvas).
    rt.state.set_auto_hidden(true);
    let mut t = 0.0_f64;
    let mut observed_mid_slide = false;
    let gpu = Gpu::test_headless();
    let mut renderer = gpu
        .as_ref()
        .map(|g| Renderer::new(&g.device, OFFSCREEN_FORMAT));
    let pw = canvas_w as u32;
    let ph = canvas_h as u32;

    for _ in 0..90 {
        t += 1.0 / 60.0;
        rt.frame(t);
        let hide_y = rt.state.auto_hide_offset_y();
        let hit = rt.state.current_pill_hit_rect();
        assert!(
            hit.y + hit.height <= canvas_h + 1e-4,
            "Dock hit rect must never protrude below canvas bottom (y={}, h={}, canvas_h={canvas_h})",
            hit.y,
            hit.height
        );

        let cur_bounds = rt.state.current_animated_bounds();
        if !observed_mid_slide && hide_y > 10.0 && cur_bounds.y + cur_bounds.height > canvas_h {
            observed_mid_slide = true;
            assert!(
                cur_bounds.y > rest_bounds.y,
                "Dock retract must translate downward inside fixed canvas (cur_y={} > rest_y={})",
                cur_bounds.y,
                rest_bounds.y
            );
            if let (Some(g), Some(r)) = (gpu.as_ref(), renderer.as_mut()) {
                let target = Offscreen::new(&g.device, pw, ph);
                macos_optical::render_runtime_to_offscreen(r, &g.device, &g.queue, &target, &mut rt);
                let px = target.read(&g.device);
                // Bottom-most 1px row of fixed canvas must stay Alpha == 0 (0px hard bleed).
                let max_bottom_alpha = (0..pw as usize)
                    .map(|x| px[((ph as usize - 1) * pw as usize + x) * 4 + 3])
                    .max()
                    .unwrap_or(0);
                assert_eq!(
                    max_bottom_alpha, 0,
                    "Dock mid-retract must clip cleanly to Alpha==0 on canvas bottom edge (0px leak)"
                );
            }
        }
    }
    assert!(
        observed_mid_slide,
        "expected Dock auto-hide to pass through mid-retract state with translate_y > 0"
    );
    assert!(
        rt.state.auto_hide_offset_y() > 60.0,
        "settled hidden Dock must translate completely below resting pill"
    );
    assert_eq!(
        rt.state.pill_hide_opacity_value(),
        0.0,
        "settled hidden Dock opacity must fade to exact 0.0"
    );
    assert_eq!(rt.state.current_pill_hit_rect().width, 0.0);

    if let (Some(g), Some(r)) = (gpu.as_ref(), renderer.as_mut()) {
        let target = Offscreen::new(&g.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(r, &g.device, &g.queue, &target, &mut rt);
        let px = target.read(&g.device);
        let max_alpha_anywhere = px
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| c[3])
            .max()
            .unwrap_or(0);
        assert_eq!(
            max_alpha_anywhere, 0,
            "fully retracted Dock canvas must render 100% Alpha==0 (0px residue)"
        );
    }

    // Re-show then verify cross-monitor migration retract (`start_migration_retract(95)`) also uses
    // internal downward translate_y > 0 and settles cleanly to Alpha == 0.
    rt.state.set_auto_hidden(false);
    for _ in 0..60 {
        t += 1.0 / 60.0;
        rt.frame(t);
    }
    assert!((rt.state.auto_hide_offset_y()).abs() < 0.5);

    rt.state.start_migration_retract(95);
    for _ in 0..45 {
        t += 1.0 / 60.0;
        rt.frame(t);
    }
    assert!(rt.state.auto_hide_offset_y() > 60.0);
    assert_eq!(rt.state.pill_hide_opacity_value(), 0.0);
}

#[test]
fn dock_drag_overlay_geometry_handles_tiny_canvas_without_clamp_panic() {
    let mut state = DockState::new(
        build_sample_dock_items(),
        DockCallbacks::default(),
        (900.0, 24.0),
    );
    // Force a tiny canvas height so `resting_icon_top < 16.0` and trigger drag state.
    assert!(state.begin_pinned_press(0, 400.0, 12.0));
    let moved = state.on_pointer_move_drag(440.0, 8.0);
    assert!(moved);
    let geom = state.drag_overlay_geometry();
    assert!(
        geom.is_some(),
        "drag_overlay_geometry must not panic when resting_icon_top < 16.0"
    );
    let (_, _, overlay_y, _, _) = geom.expect("drag geometry");
    assert!(overlay_y.is_finite() && overlay_y >= 16.0);
}
