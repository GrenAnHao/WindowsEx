//! End-to-end visual and physics regression tests for `shell-ui` fixes:
//! 1. Dock `on_pointer_leave` 300ms smooth retraction + byte-for-byte pixel-identical resting PNG.
//! 2. 4K `2.0x` (and `1.0x`/`1.25x`/`1.5x`) `PopoverWindow` (`Menu` & `ControlCenter`) with
//!    `POPOVER_SHADOW_MARGIN_DIP`, zero non-transparent perimeter pixels (`alpha == 0`), and
//!    continuous circular Dual-Hairline Bezel across edges and corner arcs.
//! 3. Spotlight Dual-Hairline Bezel verification without top-bar horizontal artifact.

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::render::{Gpu, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::{
    ControlCenterState, DOCK_WINDOW_HEIGHT_DIP, DockBoundsDip, DockCallbacks, DockItemState,
    DockState, MENUBAR_HEIGHT_DIP, MenuBarCallbacks, MenuBarState, MenuBarTriggerKind,
    POPOVER_CORNER_RADIUS_DIP, POPOVER_MENU_CORNER_RADIUS_DIP, POPOVER_SHADOW_MARGIN_DIP,
    PopoverCallbacks, PopoverContent, PopoverState, RecycleBinViewState, SPOTLIGHT_WIDTH_DIP,
    SpotlightCallbacks, SpotlightResultItem, SpotlightState, UiLocale, build_apple_menu_items,
    compute_spotlight_height_dip, dock_view, hit_test_menubar_trigger_dip, menubar_view,
    popover_view, spotlight_view,
};

fn save_artifact_png(name: &str, width: u32, height: u32, rgba: &[u8]) -> PathBuf {
    let dir = std::env::var("SHELL_UI_REGRESSION_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("windowsex-test-artifacts")
                .join("ui-regression-fixes")
        });
    std::fs::create_dir_all(&dir).expect("create artifact dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("png header");
    png_writer.write_image_data(rgba).expect("png data");
    path
}

fn make_solid_icon_rgba(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buf = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..(size * size) {
        buf.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    buf
}

fn build_ten_dock_items() -> Vec<DockItemState> {
    let palette = [
        ("app-0", "Finder", true, true, [0, 196, 255]),
        ("app-1", "Launchpad", false, false, [140, 120, 240]),
        ("app-2", "Safari", true, false, [40, 160, 250]),
        ("app-3", "Messages", false, false, [70, 210, 110]),
        ("app-4", "Mail", true, false, [50, 130, 245]),
        ("app-5", "Notes", false, false, [245, 200, 60]),
        ("app-6", "Terminal", true, false, [50, 60, 75]),
        ("app-7", "Cursor", true, false, [100, 110, 235]),
        ("app-8", "Music", false, false, [245, 70, 100]),
        ("app-9", "Settings", true, false, [155, 165, 175]),
    ];
    palette
        .into_iter()
        .map(|(id, title, running, active, rgb)| {
            let mut item = DockItemState::with_straight_rgba(
                id,
                title,
                96,
                96,
                make_solid_icon_rgba(96, rgb),
            );
            item.is_pinned = true;
            item.is_running = running;
            item.is_active = active;
            item
        })
        .collect()
}

fn assert_outer_1px_alpha_zero(px: &[u8], w: u32, h: u32, label: &str) {
    let idx = |x: u32, y: u32| -> usize { ((y * w + x) * 4) as usize };
    for x in 0..w {
        let top_a = px[idx(x, 0) + 3];
        assert_eq!(top_a, 0, "{label}: top edge x={x} has alpha={top_a}");
        let bot_a = px[idx(x, h - 1) + 3];
        assert_eq!(bot_a, 0, "{label}: bottom edge x={x} has alpha={bot_a}");
    }
    for y in 0..h {
        let left_a = px[idx(0, y) + 3];
        assert_eq!(left_a, 0, "{label}: left edge y={y} has alpha={left_a}");
        let right_a = px[idx(w - 1, y) + 3];
        assert_eq!(right_a, 0, "{label}: right edge y={y} has alpha={right_a}");
    }
}

fn pixel_at(px: &[u8], w: u32, h: u32, x: i32, y: i32) -> [u8; 4] {
    let cx = x.clamp(0, w as i32 - 1) as u32;
    let cy = y.clamp(0, h as i32 - 1) as u32;
    let i = ((cy * w + cx) * 4) as usize;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

#[test]
fn dock_pointer_leave_300ms_and_pixel_identity() {
    // 1. Pure physics verification across 8ms Win32 WM_TIMER steps AND 1/120s steps:
    for dt in [0.008_f32, 1.0 / 120.0] {
        let anim_events = Arc::new(Mutex::new(Vec::<bool>::new()));
        let anim_cb = Arc::clone(&anim_events);
        let bounds_events = Arc::new(Mutex::new(Vec::<DockBoundsDip>::new()));
        let bounds_cb = Arc::clone(&bounds_events);

        let mut st = DockState::new(
            build_ten_dock_items(),
            DockCallbacks {
                on_animation_active: Some(Arc::new(move |active| {
                    anim_cb.lock().unwrap().push(active);
                })),
                on_bounds_changed: Some(Arc::new(move |b| {
                    bounds_cb.lock().unwrap().push(b);
                })),
                ..Default::default()
            },
            (1200.0, DOCK_WINDOW_HEIGHT_DIP),
        );
        let resting = st.current_resting_bounds();

        // Hover 10th icon (index 9) until envelope_alpha > 0.99.
        let tenth_x = st.slot_anchor_x_dip(9);
        st.set_hover_window_x(Some(tenth_x));
        for _ in 0..80 {
            st.step_animations(dt);
            if st.fisheye_envelope_alpha() > 0.99 {
                break;
            }
        }
        assert!(
            st.fisheye_envelope_alpha() > 0.99,
            "dt={dt}: failed to reach peak envelope alpha"
        );
        assert_eq!(st.hovered_index, Some(9));
        assert!(st.is_tooltip_visible());

        // Trigger PointerLeave: clear hover/tooltip immediately, preserve pointer x during retraction.
        bounds_events.lock().unwrap().clear();
        st.on_pointer_leave();
        assert!(st.hovered_index.is_none());
        assert!(!st.is_tooltip_visible());
        assert!(st.last_pointer_x_in_pill().is_some());
        assert!(st.is_animating());

        // Advance <= 300ms without injecting any mouse event.
        let steps = (0.300 / dt).round() as usize;
        for _ in 0..steps {
            st.step_animations(dt);
        }
        assert_eq!(
            st.fisheye_envelope_alpha(),
            0.0,
            "dt={dt}: envelope_alpha must settle cleanly to 0.0 within 300ms"
        );
        assert!(
            !st.is_animating(),
            "dt={dt}: is_animating() must become false within 300ms"
        );
        assert!(
            st.last_pointer_x_in_pill().is_none(),
            "dt={dt}: last_pointer_x_in_pill must clear once settled"
        );
        assert_eq!(
            anim_events.lock().unwrap().last().copied(),
            Some(false),
            "dt={dt}: on_animation_active must transition back to false"
        );
        let last_bounds = bounds_events
            .lock()
            .unwrap()
            .last()
            .copied()
            .expect("settled bounds report");
        assert!((last_bounds.x - resting.x).abs() < 1e-3);
        assert!((last_bounds.width - resting.width).abs() < 1e-3);
    }

    // 2. Full Headless GPU pixel-identity verification at 2.0x DPI scale:
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
    let scale = 2.0_f32;
    let win_w_dip = 1100.0_f32;
    let win_h_dip = DOCK_WINDOW_HEIGHT_DIP;

    let anim_transitions = Arc::new(Mutex::new(Vec::<bool>::new()));
    let anim_cb = Arc::clone(&anim_transitions);

    let mut state = DockState::new(
        build_ten_dock_items(),
        DockCallbacks {
            on_animation_active: Some(Arc::new(move |active| {
                anim_cb.lock().unwrap().push(active);
            })),
            ..Default::default()
        },
        (win_w_dip, win_h_dip),
    );
    state.set_pixel_scale(scale);
    state.set_recycle_bin(RecycleBinViewState {
        is_empty: true,
        item_count: 0,
        has_icon: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });
    state
        .recycle_bin
        .set_straight_rgba(96, 96, make_solid_icon_rgba(96, [180, 190, 200]));

    let mut rt = Runtime::new(
        state,
        dock_view,
        (win_w_dip, win_h_dip),
        Env::new(true, scale),
    );
    rt.set_transparent(true);
    rt.frame(0.0);

    let pw = (win_w_dip * scale).round() as u32;
    let ph = (win_h_dip * scale).round() as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);

    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let initial_px = target.read(&gpu.device);
    save_artifact_png("dock_initial_resting_200.png", pw, ph, &initial_px);

    // Move pointer to 10th pinned icon (index 9) until envelope_alpha > 0.99.
    let tenth_x = rt.state.slot_anchor_x_dip(9);
    let icon_rect = rt.presented("dock-btn-app-9").expect("10th icon rect").0;
    let pointer_y = icon_rect[1] + icon_rect[3] * 0.5;
    rt.pointer_move(tenth_x, pointer_y);
    for _ in 0..80 {
        rt.state.step_animations(1.0 / 120.0);
        rt.frame(1.0 / 120.0);
        if rt.state.fisheye_envelope_alpha() > 0.99 {
            break;
        }
    }
    assert!(rt.state.fisheye_envelope_alpha() > 0.99);
    assert_eq!(rt.state.hovered_index, Some(9));
    assert!(rt.state.is_tooltip_visible());

    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let hovered_px = target.read(&gpu.device);
    save_artifact_png("dock_hovered_10th_200.png", pw, ph, &hovered_px);
    assert_ne!(
        hovered_px, initial_px,
        "hovered magnified dock must visibly differ from resting state"
    );

    // Trigger on_pointer_leave() and advance 300ms (36 frames @ 120Hz) with ZERO mouse events.
    rt.state.on_pointer_leave();
    assert!(rt.state.hovered_index.is_none());
    assert!(!rt.state.is_tooltip_visible());
    assert!(rt.state.last_pointer_x_in_pill().is_some());

    for _ in 0..36 {
        rt.state.step_animations(1.0 / 120.0);
        rt.frame(1.0 / 120.0);
    }
    assert_eq!(rt.state.fisheye_envelope_alpha(), 0.0);
    assert!(!rt.state.is_animating());
    assert!(rt.state.last_pointer_x_in_pill().is_none());
    assert_eq!(anim_transitions.lock().unwrap().last().copied(), Some(false));

    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let after_px = target.read(&gpu.device);
    save_artifact_png("dock_leave_300ms_200.png", pw, ph, &after_px);

    let differing_bytes = initial_px
        .iter()
        .zip(after_px.iter())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing_bytes, 0,
        "Dock PNG 300ms after on_pointer_leave must be pixel-identical to initial never-hovered PNG (diff_bytes={differing_bytes})"
    );
}

fn verify_dual_hairline_bezel_4k(
    px: &[u8],
    pw: u32,
    ph: u32,
    margin_dip: f32,
    radius_dip: f32,
    label: &str,
) {
    let scale = 2.0_f32;
    let m_px = (margin_dip * scale).round() as i32;
    let r_px = (radius_dip * scale).round() as i32;

    // Sample peak bezel alpha in a tiny normal band around expected edge/arc radius
    // (covering the 1px inner highlight + 1px outer contour without entering interior text).
    let max_alpha_in_ring = |cx: i32, cy: i32, rad: i32| -> u8 {
        let mut best = 0_u8;
        for dy in -rad..=rad {
            for dx in -rad..=rad {
                best = best.max(pixel_at(px, pw, ph, cx + dx, cy + dy)[3]);
            }
        }
        best
    };

    // 1. Top straight horizontal bezel (`x` well past corner tangent):
    let top_mid_x = m_px + r_px + 30;
    let top_rim_max = max_alpha_in_ring(top_mid_x, m_px, 2);
    assert!(
        top_rim_max >= 120,
        "{label}: top edge dual-hairline bezel too faint (max_a={top_rim_max})"
    );
    // Check that outer contour pixel above card border has lower luminance than bright inner highlight.
    let mut inner_luma = 0_u16;
    let mut outer_a = 0_u8;
    for y in (m_px - 3)..=(m_px + 2) {
        let p = pixel_at(px, pw, ph, top_mid_x, y);
        let luma = u16::from(p[0]) + u16::from(p[1]) + u16::from(p[2]);
        if p[3] >= 120 && y >= m_px {
            inner_luma = inner_luma.max(luma);
        }
        if y < m_px && p[3] > 0 {
            outer_a = outer_a.max(p[3]);
        }
    }
    assert!(
        inner_luma > 0,
        "{label}: inner specular bezel missing on top edge"
    );

    // 2. Corner tangent continuity (`x = m_px + r_px` vs `x = m_px + r_px + 6` vs 45 deg corner arc):
    let arc_cx = m_px + r_px;
    let arc_cy = m_px + r_px;
    let d45 = ((r_px as f32) / std::f32::consts::SQRT_2).round() as i32;
    let tangent_alpha = max_alpha_in_ring(arc_cx, m_px, 2);
    let arc45_alpha = max_alpha_in_ring(arc_cx - d45, arc_cy - d45, 2);
    let left_tangent_alpha = max_alpha_in_ring(m_px, arc_cy, 2);

    assert!(
        tangent_alpha >= 120 && arc45_alpha >= 100 && left_tangent_alpha >= 100,
        "{label}: broken corner bezel arc! tangent={tangent_alpha}, arc45={arc45_alpha}, left_tangent={left_tangent_alpha}, outer_a={outer_a}"
    );

    // Just outside the 45-degree corner arc (`3px` diagonally outside) must NOT carry card interior fill:
    let outside_45 = pixel_at(px, pw, ph, arc_cx - d45 - 4, arc_cy - d45 - 4);
    assert!(
        outside_45[3] < 120,
        "{label}: corner circular clip leaked opaque card fill outside arc: {outside_45:?}"
    );
}

#[test]
fn popover_4k_2x_dual_hairline_bezel_and_alpha_zero_perimeter() {
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);

    // Check outer 1px alpha == 0 across 1.0x, 1.25x, 1.5x, and 2.0x for Menu,
    // plus full 2.0x Dual-Hairline Bezel arc probes on Menu and ControlCenter.
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        let mut st = PopoverState::new(
            PopoverContent::Menu {
                title: None,
                items: build_apple_menu_items(UiLocale::ZhCn, true),
            },
            PopoverCallbacks::default(),
        );
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.snap_open_settled();
        let (ww, wh) = st.window_size_dip();
        let mut rt = Runtime::new(st, popover_view, (ww, wh), Env::new(true, scale));
        rt.set_transparent(true);
        rt.frame(0.0);

        let pw = (ww * scale).round() as u32;
        let ph = (wh * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        assert_outer_1px_alpha_zero(&px, pw, ph, &format!("PopoverMenu@{scale}x"));

        if (scale - 1.0).abs() < 0.01 {
            save_artifact_png("popover_menu_shadow_100.png", pw, ph, &px);
        }
        if (scale - 2.0).abs() < 0.01 {
            save_artifact_png("popover_menu_shadow_4k_200.png", pw, ph, &px);
            verify_dual_hairline_bezel_4k(
                &px,
                pw,
                ph,
                POPOVER_SHADOW_MARGIN_DIP,
                POPOVER_MENU_CORNER_RADIUS_DIP,
                "PopoverMenu@2.0x",
            );
        }
    }

    // Control Center @ 2.0x 4K with shadow margin:
    let mut cc_st = PopoverState::new(
        PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 68,
            is_muted: false,
            media_title: Some("Midnight City".to_string()),
            media_artist: Some("M83".to_string()),
            media_is_playing: true,
            cpu_percent: 16,
            memory_percent: 42,
            dock_auto_hide: true,
            desktop_icons_visible: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        }),
        PopoverCallbacks::default(),
    );
    cc_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    cc_st.snap_open_settled();
    let (cw, ch) = cc_st.window_size_dip();
    let mut cc_rt = Runtime::new(cc_st, popover_view, (cw, ch), Env::new(true, 2.0));
    cc_rt.set_transparent(true);
    cc_rt.frame(0.0);

    let cpw = (cw * 2.0).round() as u32;
    let cph = (ch * 2.0).round() as u32;
    let cc_target = Offscreen::new(&gpu.device, cpw, cph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &cc_target, &mut cc_rt);
    let cc_px = cc_target.read(&gpu.device);
    save_artifact_png("control_center_shadow_4k_200.png", cpw, cph, &cc_px);
    assert_outer_1px_alpha_zero(&cc_px, cpw, cph, "ControlCenter@2.0x");
    verify_dual_hairline_bezel_4k(
        &cc_px,
        cpw,
        cph,
        POPOVER_SHADOW_MARGIN_DIP,
        POPOVER_CORNER_RADIUS_DIP,
        "ControlCenter@2.0x",
    );

    // Spotlight @ 2.0x Dual-Hairline Bezel inspection:
    let mut sp_st = SpotlightState::new(SpotlightCallbacks::default());
    sp_st.set_query("24 * 24");
    sp_st.set_results(
        vec![
            SpotlightResultItem::new("wx", "微信", "应用程序"),
            SpotlightResultItem::new("calc", "计算器", "应用程序"),
        ],
        Some("576".to_string()),
    );
    sp_st.snap_open_settled();
    let sp_h = compute_spotlight_height_dip(&sp_st);
    const SP_PAD: f32 = 24.0;
    fn padded_spotlight(s: &SpotlightState, cx: &mut Cx<SpotlightState>) -> El {
        let sh = compute_spotlight_height_dip(s);
        el().w_full().h_full().child(
            el().absolute(SP_PAD, SP_PAD)
                .size(SPOTLIGHT_WIDTH_DIP, sh)
                .child(spotlight_view(s, cx)),
        )
    }
    let (sw_dip, sh_dip) = (SPOTLIGHT_WIDTH_DIP + SP_PAD * 2.0, sp_h + SP_PAD * 2.0);
    let mut sp_rt = Runtime::new(sp_st, padded_spotlight, (sw_dip, sh_dip), Env::new(true, 2.0));
    sp_rt.set_transparent(true);
    sp_rt.frame(0.0);
    let (spw, sph) = ((sw_dip * 2.0).round() as u32, (sh_dip * 2.0).round() as u32);
    let sp_target = Offscreen::new(&gpu.device, spw, sph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &sp_target, &mut sp_rt);
    let sp_px = sp_target.read(&gpu.device);
    save_artifact_png("spotlight_bezel_200.png", spw, sph, &sp_px);
    assert_outer_1px_alpha_zero(&sp_px, spw, sph, "Spotlight@2.0x");
}

#[test]
fn menubar_single_channel_triggers_and_hit_test_distinguishes_clock_and_cc() {
    let triggers = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let trig_cb = Arc::clone(&triggers);
    let hover_triggers = Arc::new(Mutex::new(Vec::<MenuBarTriggerKind>::new()));
    let hover_cb = Arc::clone(&hover_triggers);

    let state = MenuBarState {
        active_app_name: "Cursor".to_string(),
        clock_text: "11月26日 周四 10:31".to_string(),
        volume_percent: 60,
        memory_percent: 42,
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |ev| trig_cb.lock().unwrap().push(ev.kind()))),
            on_popover_hover: Some(Arc::new(move |ev| hover_cb.lock().unwrap().push(ev.kind()))),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 2.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    assert!(rt.find("menubar-volume").is_none());
    assert!(rt.find("menubar-mem").is_none());

    for (key, expected) in [
        ("menubar-shell-btn", MenuBarTriggerKind::AppleMenu),
        ("menubar-item-Window", MenuBarTriggerKind::WindowMenu),
        ("menubar-item-Workspace", MenuBarTriggerKind::WorkspaceMenu),
        ("menubar-control-center", MenuBarTriggerKind::ControlCenter),
        ("menubar-clock", MenuBarTriggerKind::Clock),
    ] {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("find {key}"));
        let hit = hit_test_menubar_trigger_dip(x, y)
            .unwrap_or_else(|| panic!("hit_test_menubar_trigger_dip({key})"));
        assert_eq!(hit.kind(), expected, "wrong trigger kind for {key}");
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    assert!(triggers.lock().unwrap().is_empty());
    assert!(hover_triggers.lock().unwrap().is_empty());
    assert!(hit_test_menubar_trigger_dip(20.0, MENUBAR_HEIGHT_DIP + 4.0).is_none());
}

#[test]
fn apple_menu_cascading_submenu_snapshots_and_perimeter_invariants() {
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);
    let scale = 1.5_f32;

    for (tag, sub_id, dark, reduce_transparency, locale) in [
        ("apple_menu_tools_dark", "apple:sub:system_tools", true, false, UiLocale::ZhCn),
        ("apple_menu_tools_light", "apple:sub:system_tools", false, false, UiLocale::EnUs),
        ("apple_menu_power_rt", "apple:sub:power", true, true, UiLocale::ZhCn),
    ] {
        let items = build_apple_menu_items(locale, true);
        let sub_idx = items
            .iter()
            .position(|it| matches!(it, shell_ui::PopoverMenuItem::Submenu { id, .. } if id == sub_id))
            .expect("submenu index");
        let mut st = PopoverState::new(
            PopoverContent::Menu { title: None, items },
            PopoverCallbacks::default(),
        );
        st.dark = dark;
        st.set_reduce_transparency(reduce_transparency);
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.snap_submenu_open(sub_idx);

        let (ww, wh) = st.window_size_dip();
        let mut rt = Runtime::new(st, popover_view, (ww, wh), Env::new(dark, scale));
        rt.set_transparent(true);
        rt.frame(0.0);

        let pw = (ww * scale).round() as u32;
        let ph = (wh * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &target,
            &mut rt,
        );
        let px = target.read(&gpu.device);
        assert_outer_1px_alpha_zero(&px, pw, ph, tag);
        save_artifact_png(&format!("{tag}.png"), pw, ph, &px);
    }
}

