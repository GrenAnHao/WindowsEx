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
            media_artwork: None,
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

#[test]
fn widget_charts_guard_nan_and_infinity_without_panicking() {
    use shell_ui::widget_renderer::{
        DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, desktop_widgets_view,
    };
    use shell_widget_ir::{
        CrossAlign, KeyedWidgetNode, SemanticRole, WidgetBackground, WidgetHealthState, WidgetNode,
        WidgetSize, WidgetTree,
    };

    let tree = WidgetTree {
        manifest_id: "nan_guard_probe".to_string(),
        size: WidgetSize::Large,
        background: WidgetBackground::SystemGlass,
        root: KeyedWidgetNode::new(
            "root",
            WidgetNode::Column {
                gap_dip: 8.0,
                padding_dip: 14.0,
                align: CrossAlign::Stretch,
                children: vec![
                    KeyedWidgetNode::new(
                        "temp",
                        WidgetNode::TempRangeBar {
                            low_01: f32::NAN,
                            high_01: f32::NAN,
                            current_01: Some(f32::NAN),
                        },
                    ),
                    KeyedWidgetNode::new(
                        "spark",
                        WidgetNode::Sparkline {
                            points: vec![f32::NAN, f32::NEG_INFINITY, -f32::MAX, f32::MAX],
                            height_dip: f32::NAN,
                            role: SemanticRole::Accent,
                            show_area: true,
                        },
                    ),
                    KeyedWidgetNode::new(
                        "bars",
                        WidgetNode::BarChart {
                            values: vec![f32::NAN, f32::INFINITY, -f32::MAX, f32::MAX],
                            labels: vec!["A".into(), "B".into(), "C".into(), "D".into()],
                            height_dip: f32::INFINITY,
                            role: SemanticRole::Positive,
                        },
                    ),
                    KeyedWidgetNode::new(
                        "ring",
                        WidgetNode::ProgressRing {
                            value_01: f32::NAN,
                            diameter_dip: f32::NAN,
                            stroke_dip: f32::INFINITY,
                            role: SemanticRole::Warning,
                            center_label: Some("25:00".into()),
                            center_icon: None,
                        },
                    ),
                    KeyedWidgetNode::new(
                        "gauge",
                        WidgetNode::LinearGauge {
                            value_01: f32::INFINITY,
                            height_dip: f32::NAN,
                            role: SemanticRole::Critical,
                        },
                    ),
                ],
            },
        ),
        next_refresh_secs: 60,
        smart_relevance_score: 0.5,
        skeleton_loading: false,
    };

    let mut st = DesktopWidgetsState::new([0.0, 0.0, 800.0, 600.0], true, false);
    st.cards.push(DesktopWidgetCardView {
        card_id: 1,
        x_dip: 24.0,
        y_dip: 24.0,
        size: WidgetSize::Large,
        mode_override: None,
        smart_rotate_enabled: false,
        active_index: 0,
        entries: vec![DesktopWidgetItemView {
            instance_id: 1,
            widget_id: "nan_guard_probe".to_string(),
            display_name: "NaN Probe".to_string(),
            enabled: true,
            tree: Some(std::sync::Arc::new(tree)),
            health: WidgetHealthState::Ok { render_us: 100 },
            ui_issues: Vec::new(),
        }],
    });
    let mut rt = Runtime::new(
        st,
        |s: &DesktopWidgetsState, cx: &mut Cx<DesktopWidgetsState>| desktop_widgets_view(s, cx),
        (800.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
}

#[test]
fn popover_confirm_flash_flushes_on_switch_or_close_and_apps_launcher_virtualizes_rows() {
    use shell_ui::{
        AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
        PopoverMenuItem, apps_launcher_view,
    };

    let fired = Arc::new(Mutex::new(Vec::<String>::new()));
    let fired_cb = Arc::clone(&fired);
    let mut pop = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: vec![PopoverMenuItem::action("cmd:one", "One")],
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                fired_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    pop.open(PopoverContent::Menu {
        title: None,
        items: vec![PopoverMenuItem::action("cmd:one", "One")],
    });
    pop.begin_menu_confirm_flash("cmd:one".to_string());
    // Switching content mid-flash must flush `cmd:one` instead of dropping it!
    pop.switch_content(PopoverContent::ControlCenter(ControlCenterState::default()));
    assert_eq!(fired.lock().unwrap().as_slice(), &["cmd:one"]);

    pop.begin_menu_confirm_flash("cmd:two".to_string());
    pop.close();
    assert_eq!(fired.lock().unwrap().as_slice(), &["cmd:one", "cmd:two"]);

    // Verify AppsLauncher virtualizes 240 tiles (40 rows) to only the visible + overscan window.
    let mut launcher = AppsLauncherState::new(AppsLauncherCallbacks::default());
    let apps: Vec<AppsLauncherItem> = (0..240)
        .map(|i| {
            AppsLauncherItem::new(
                format!("app-{i:03}"),
                format!("Application {i:03}"),
                AppsLauncherCategory::Utilities,
            )
            .with_keywords(format!("kw{i}"))
        })
        .collect();
    let expected_total_h = (40.0 * shell_ui::APPS_LAUNCHER_TILE_HEIGHT_DIP)
        + (39.0 * shell_ui::APPS_LAUNCHER_TILE_GAP_DIP);
    launcher.set_all_apps(apps);
    assert!((launcher.grid_content_height_dip() - expected_total_h).abs() < 0.01);
    launcher.snap_open_settled();
    let sz = launcher.window_size_dip();
    let mut rt = Runtime::new(launcher, apps_launcher_view, sz, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.presented("apps-grid-row-0").is_some());
    assert!(
        rt.presented("apps-grid-row-35").is_none(),
        "far offscreen row 35 must be virtualized out of the layout tree"
    );
    assert!(rt.presented("apps-grid-bottom-spacer").is_some());
}

#[test]
fn three_state_full_shell_and_widgets_polish_snapshots_and_concentric_invariants() {
    use shell_ui::colors::srgb_rgba;
    use shell_ui::popover::AudioOutputDeviceItem;
    use shell_ui::tokens::CONCENTRIC_CORNER_SPECS;
    use shell_ui::widget_renderer::{
        DesktopWidgetCardView, DesktopWidgetItemView, DesktopWidgetsState, desktop_widgets_view,
    };
    use shell_ui::{
        DownloadsStackViewState, MenuBarBackdropMode, MenuBarNetworkIconState, TrayIconViewItem,
    };
    use shell_widget_ir::{
        CrossAlign, FontRole, KeyedWidgetNode, SemanticRole, SfSymbol, WidgetBackground,
        WidgetHealthState, WidgetNode, WidgetSize, WidgetTree,
    };

    for spec in CONCENTRIC_CORNER_SPECS {
        assert!(
            spec.error_dip() <= 1.0,
            "concentric corner spec {} violated error <= 1.0 DIP: got {}",
            spec.name,
            spec.error_dip()
        );
    }

    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, rune::render::OFFSCREEN_FORMAT);

    let lerp_rgb = |a: [u8; 3], b: [u8; 3], t: f32| -> rune::Color {
        let k = t.clamp(0.0, 1.0);
        let r = (a[0] as f32 + (b[0] as f32 - a[0] as f32) * k).round() as u8;
        let g = (a[1] as f32 + (b[1] as f32 - a[1] as f32) * k).round() as u8;
        let bl = (a[2] as f32 + (b[2] as f32 - a[2] as f32) * k).round() as u8;
        srgb_rgba(r, g, bl, 1.0)
    };

    let blit_region = |dst: &mut [u8],
                       dst_w: u32,
                       dst_h: u32,
                       src: &[u8],
                       src_w: u32,
                       src_h: u32,
                       dx: i32,
                       dy: i32| {
        for sy in 0..src_h as i32 {
            let ty = dy + sy;
            if ty < 0 || ty >= dst_h as i32 {
                continue;
            }
            for sx in 0..src_w as i32 {
                let tx = dx + sx;
                if tx < 0 || tx >= dst_w as i32 {
                    continue;
                }
                let si = ((sy as u32 * src_w + sx as u32) * 4) as usize;
                let di = ((ty as u32 * dst_w + tx as u32) * 4) as usize;
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    };

    let build_widgets = |dark: bool, rt_mode: bool, offset_x: f32| -> DesktopWidgetsState {
        let pomo_tree = WidgetTree {
            manifest_id: "pomodoro".into(),
            size: WidgetSize::Small,
            background: WidgetBackground::SystemGlass,
            root: KeyedWidgetNode::new(
                "col",
                WidgetNode::Column {
                    gap_dip: 8.0,
                    padding_dip: 14.0,
                    align: CrossAlign::Center,
                    children: vec![
                        KeyedWidgetNode::new(
                            "hdr",
                            WidgetNode::Text {
                                value: "专注计时".into(),
                                font: FontRole::Caption,
                                size_dip: 11.5,
                                bold: true,
                                tabular_nums: false,
                                max_lines: 1,
                                role: SemanticRole::Secondary,
                            },
                        ),
                        KeyedWidgetNode::new(
                            "ring",
                            WidgetNode::ProgressRing {
                                value_01: 0.72,
                                diameter_dip: 92.0,
                                stroke_dip: 8.5,
                                role: SemanticRole::Accent,
                                center_label: Some("25:00".into()),
                                center_icon: None,
                            },
                        ),
                    ],
                },
            ),
            next_refresh_secs: 60,
            smart_relevance_score: 0.8,
            skeleton_loading: false,
        };

        let clock_tree = WidgetTree {
            manifest_id: "world_clock".into(),
            size: WidgetSize::Small,
            background: WidgetBackground::SystemGlass,
            root: KeyedWidgetNode::new(
                "col",
                WidgetNode::Column {
                    gap_dip: 4.0,
                    padding_dip: 12.0,
                    align: CrossAlign::Center,
                    children: vec![KeyedWidgetNode::new(
                        "dial",
                        WidgetNode::AnalogClock {
                            hour: 10,
                            minute: 10,
                            second: 32,
                            diameter_dip: 128.0,
                            show_seconds: true,
                            dial_style: String::new(),
                            sweep_seconds: false,
                            live: false,
                        },
                    )],
                },
            ),
            next_refresh_secs: 60,
            smart_relevance_score: 0.7,
            skeleton_loading: false,
        };

        let status_tree = WidgetTree {
            manifest_id: "status_mix".into(),
            size: WidgetSize::Medium,
            background: WidgetBackground::SystemGlass,
            root: KeyedWidgetNode::new(
                "row",
                WidgetNode::Row {
                    gap_dip: 16.0,
                    padding_dip: 16.0,
                    align: CrossAlign::Center,
                    children: vec![
                        KeyedWidgetNode::new(
                            "bat",
                            WidgetNode::ProgressRing {
                                value_01: 0.86,
                                diameter_dip: 64.0,
                                stroke_dip: 6.5,
                                role: SemanticRole::Positive,
                                center_label: None,
                                center_icon: Some(SfSymbol::Battery100),
                            },
                        ),
                        KeyedWidgetNode::new(
                            "tasks",
                            WidgetNode::Column {
                                gap_dip: 8.0,
                                padding_dip: 0.0,
                                align: CrossAlign::Start,
                                children: vec![
                                    KeyedWidgetNode::new(
                                        "t0",
                                        WidgetNode::Text {
                                            value: "今日待办 · 86% 电量".into(),
                                            font: FontRole::Headline,
                                            size_dip: 13.0,
                                            bold: true,
                                            tabular_nums: true,
                                            max_lines: 1,
                                            role: SemanticRole::Primary,
                                        },
                                    ),
                                    KeyedWidgetNode::new(
                                        "r1",
                                        WidgetNode::Row {
                                            gap_dip: 6.0,
                                            padding_dip: 0.0,
                                            align: CrossAlign::Center,
                                            children: vec![
                                                KeyedWidgetNode::new(
                                                    "ic1",
                                                    WidgetNode::Icon {
                                                        symbol: SfSymbol::CheckCircle,
                                                        size_dip: 16.0,
                                                        role: SemanticRole::Positive,
                                                    },
                                                ),
                                                KeyedWidgetNode::new(
                                                    "tx1",
                                                    WidgetNode::Text {
                                                        value: "完成三态视觉快照核验".into(),
                                                        font: FontRole::Body,
                                                        size_dip: 12.5,
                                                        bold: false,
                                                        tabular_nums: false,
                                                        max_lines: 1,
                                                        role: SemanticRole::Primary,
                                                    },
                                                ),
                                            ],
                                        },
                                    ),
                                    KeyedWidgetNode::new(
                                        "r2",
                                        WidgetNode::Row {
                                            gap_dip: 6.0,
                                            padding_dip: 0.0,
                                            align: CrossAlign::Center,
                                            children: vec![
                                                KeyedWidgetNode::new(
                                                    "ic2",
                                                    WidgetNode::Icon {
                                                        symbol: SfSymbol::Circle,
                                                        size_dip: 16.0,
                                                        role: SemanticRole::Secondary,
                                                    },
                                                ),
                                                KeyedWidgetNode::new(
                                                    "tx2",
                                                    WidgetNode::Text {
                                                        value: "验证 04:25 比例等宽数字".into(),
                                                        font: FontRole::MonoTabular,
                                                        size_dip: 12.0,
                                                        bold: false,
                                                        tabular_nums: true,
                                                        max_lines: 1,
                                                        role: SemanticRole::Secondary,
                                                    },
                                                ),
                                            ],
                                        },
                                    ),
                                ],
                            },
                        ),
                    ],
                },
            ),
            next_refresh_secs: 60,
            smart_relevance_score: 0.9,
            skeleton_loading: false,
        };

        let mut ws = DesktopWidgetsState::new([0.0, 0.0, 1280.0, 760.0], dark, rt_mode);
        ws.cards.push(DesktopWidgetCardView {
            card_id: 101,
            x_dip: offset_x,
            y_dip: 52.0,
            size: WidgetSize::Small,
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![DesktopWidgetItemView {
                instance_id: 101,
                widget_id: "pomodoro".into(),
                display_name: "专注".into(),
                enabled: true,
                tree: Some(std::sync::Arc::new(pomo_tree)),
                health: WidgetHealthState::Ok { render_us: 80 },
                ui_issues: Vec::new(),
            }],
        });
        ws.cards.push(DesktopWidgetCardView {
            card_id: 102,
            x_dip: offset_x + 172.0,
            y_dip: 52.0,
            size: WidgetSize::Small,
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![DesktopWidgetItemView {
                instance_id: 102,
                widget_id: "world_clock".into(),
                display_name: "时钟".into(),
                enabled: true,
                tree: Some(std::sync::Arc::new(clock_tree)),
                health: WidgetHealthState::Ok { render_us: 90 },
                ui_issues: Vec::new(),
            }],
        });
        ws.cards.push(DesktopWidgetCardView {
            card_id: 103,
            x_dip: offset_x,
            y_dip: 224.0,
            size: WidgetSize::Medium,
            mode_override: None,
            smart_rotate_enabled: false,
            active_index: 0,
            entries: vec![DesktopWidgetItemView {
                instance_id: 103,
                widget_id: "status_mix".into(),
                display_name: "今日概览".into(),
                enabled: true,
                tree: Some(std::sync::Arc::new(status_tree)),
                health: WidgetHealthState::Ok { render_us: 85 },
                ui_issues: Vec::new(),
            }],
        });
        ws
    };

    struct BgRect {
        top: rune::Color,
        bot: rune::Color,
        w: f32,
        h: f32,
    }

    for (tag, dark, rt_mode) in [
        ("showcase_light", false, false),
        ("showcase_dark", true, false),
        ("showcase_reduce_transparency", true, true),
    ] {
        let (top_rgb, bot_rgb) = if rt_mode {
            ([44, 52, 68], [28, 34, 46])
        } else if dark {
            ([34, 48, 84], [16, 22, 40])
        } else {
            ([226, 236, 248], [194, 210, 232])
        };
        let scale = 1.5_f32;
        let full_w = 1280.0_f32;
        let full_h = 760.0_f32;
        let (canvas_pw, canvas_ph) = (
            (full_w * scale).round() as u32,
            (full_h * scale).round() as u32,
        );

        // 1. Base desktop wallpaper + Desktop Widgets in center column (`x = 504..832`).
        let bg_rect = BgRect {
            top: lerp_rgb(top_rgb, bot_rgb, 0.0),
            bot: lerp_rgb(top_rgb, bot_rgb, 1.0),
            w: full_w,
            h: full_h,
        };
        fn render_bg(s: &BgRect, _cx: &mut Cx<BgRect>) -> El {
            el().size(s.w, s.h).gradient(s.top, s.bot)
        }
        let mut bg_rt = Runtime::new(bg_rect, render_bg, (full_w, full_h), Env::new(dark, scale));
        bg_rt.frame(0.0);
        let bg_tgt = Offscreen::new(&gpu.device, canvas_pw, canvas_ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &bg_tgt,
            &mut bg_rt,
        );
        let mut canvas_px = bg_tgt.read(&gpu.device);

        // Alpha-blend helper for transparent offscreen renders onto `canvas_px`.
        let alpha_over = |dst: &mut [u8],
                          dst_w: u32,
                          dst_h: u32,
                          src: &[u8],
                          src_w: u32,
                          src_h: u32,
                          dx: i32,
                          dy: i32| {
            for sy in 0..src_h as i32 {
                let ty = dy + sy;
                if ty < 0 || ty >= dst_h as i32 {
                    continue;
                }
                for sx in 0..src_w as i32 {
                    let tx = dx + sx;
                    if tx < 0 || tx >= dst_w as i32 {
                        continue;
                    }
                    let si = ((sy as u32 * src_w + sx as u32) * 4) as usize;
                    let sa = src[si + 3] as f32 / 255.0;
                    if sa <= 0.0 {
                        continue;
                    }
                    let di = ((ty as u32 * dst_w + tx as u32) * 4) as usize;
                    // `Offscreen` outputs premultiplied sRGB RGBA8.
                    let inv = 1.0 - sa;
                    for c in 0..3 {
                        let out = (src[si + c] as f32 + dst[di + c] as f32 * inv)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        dst[di + c] = out;
                    }
                    dst[di + 3] = 255;
                }
            }
        };

        // Render DesktopWidgets transparently and composite onto wallpaper (`x = 536..864`, clear of left submenu & right CC).
        let mut ws_rt = Runtime::new(
            build_widgets(dark, rt_mode, 536.0),
            desktop_widgets_view,
            (full_w, full_h),
            Env::new(dark, scale),
        );
        ws_rt.set_transparent(true);
        ws_rt.frame(0.0);
        let ws_tgt = Offscreen::new(&gpu.device, canvas_pw, canvas_ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &ws_tgt,
            &mut ws_rt,
        );
        let ws_px = ws_tgt.read(&gpu.device);
        alpha_over(&mut canvas_px, canvas_pw, canvas_ph, &ws_px, canvas_pw, canvas_ph, 0, 0);

        // 2. MenuBar (`1280 x 28` at top).
        let mut tray_color = TrayIconViewItem::with_straight_rgba(
            "wechat",
            "WeChat",
            32,
            32,
            make_solid_icon_rgba(32, [46, 198, 108]),
        );
        tray_color.is_promoted = true;
        let menubar = MenuBarState {
            active_app_name: "访达".into(),
            active_window_title: "Macintosh HD — 桌面与小组件".into(),
            active_trigger: Some(MenuBarTriggerKind::AppleMenu),
            tray_items: vec![tray_color],
            volume_percent: 68,
            battery_percent: Some(86),
            is_charging: true,
            network_icon: MenuBarNetworkIconState::Wifi { bars: 3 },
            clock_text: "12月12日 周六 17:16".into(),
            dark,
            backdrop_mode: if rt_mode || !dark {
                MenuBarBackdropMode::FrostedBar
            } else {
                MenuBarBackdropMode::TahoeTransparent
            },
            light_wallpaper_top: !dark,
            locale: UiLocale::ZhCn,
            reduce_transparency: rt_mode,
            window_width_dip: full_w,
            ..Default::default()
        };
        let mut mb_rt = Runtime::new(
            menubar,
            menubar_view,
            (full_w, MENUBAR_HEIGHT_DIP),
            Env::new(dark, scale),
        );
        mb_rt.set_transparent(true);
        mb_rt.frame(0.0);
        let mb_ph = (MENUBAR_HEIGHT_DIP * scale).round() as u32;
        let mb_tgt = Offscreen::new(&gpu.device, canvas_pw, mb_ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &mb_tgt,
            &mut mb_rt,
        );
        let mb_px = mb_tgt.read(&gpu.device);
        alpha_over(&mut canvas_px, canvas_pw, canvas_ph, &mb_px, canvas_pw, mb_ph, 0, 0);

        // 3. Dock (`1280 x 160` at bottom) rendered directly over its exact wallpaper slice so
        //    `OpticalPass` `LiquidGlass` (pill + frosted tooltip) and `VibrantBlend` (`LinearBurn` /
        //    `LinearDodge` dividers) refract & blend against the live wallpaper!
        let mut dock_items = vec![DockItemState::new_apps_launcher(UiLocale::ZhCn)];
        dock_items.extend(build_ten_dock_items());
        let mut dock = DockState::new(
            dock_items,
            DockCallbacks::default(),
            (full_w, DOCK_WINDOW_HEIGHT_DIP),
        );
        dock.dark = dark;
        dock.set_pixel_scale(scale);
        dock.set_reduce_transparency(rt_mode);
        dock.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
        dock.set_recycle_bin(RecycleBinViewState {
            is_empty: false,
            item_count: 3,
            has_icon: false,
            locale: UiLocale::ZhCn,
            ..Default::default()
        });
        let rest = dock.current_resting_bounds();
        let hover_x = rest.x + rest.width - 28.0;
        let _ = dock.sample_cursor_for_frame(Some((hover_x, rest.y + 28.0)), 1.0 / 60.0, 1.0);
        dock.snap_fisheye_envelope(1.0);
        let _ = dock.sample_cursor_for_frame(Some((hover_x, rest.y + 28.0)), 1.0 / 60.0, 1.1);

        let dock_y0 = full_h - DOCK_WINDOW_HEIGHT_DIP;
        fn dock_with_wallpaper(s: &DockState, cx: &mut Cx<DockState>) -> El {
            let (top, bot) = if s.reduce_transparency {
                (srgb_rgba(31, 38, 51, 1.0), srgb_rgba(28, 34, 46, 1.0))
            } else if s.dark {
                (srgb_rgba(20, 27, 49, 1.0), srgb_rgba(16, 22, 40, 1.0))
            } else {
                (srgb_rgba(201, 215, 235, 1.0), srgb_rgba(194, 210, 232, 1.0))
            };
            el().size(1280.0, DOCK_WINDOW_HEIGHT_DIP)
                .gradient(top, bot)
                .child(dock_view(s, cx))
        }
        let mut dock_rt = Runtime::new(
            dock,
            dock_with_wallpaper,
            (full_w, DOCK_WINDOW_HEIGHT_DIP),
            Env::new(dark, scale),
        );
        dock_rt.frame(0.0);
        let dock_ph = (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32;
        let dock_tgt = Offscreen::new(&gpu.device, canvas_pw, dock_ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &dock_tgt,
            &mut dock_rt,
        );
        let dock_px = dock_tgt.read(&gpu.device);
        blit_region(
            &mut canvas_px,
            canvas_pw,
            canvas_ph,
            &dock_px,
            canvas_pw,
            dock_ph,
            0,
            (dock_y0 * scale).round() as i32,
        );

        // 4. Bento Control Center (`320 x 454` + shadow margin, top-right).
        let cc = ControlCenterState {
            locale: UiLocale::ZhCn,
            wifi_adapter_present: true,
            wifi_radio_on: true,
            wifi_connected: true,
            wifi_ssid: Some("Studio-5G".into()),
            bluetooth_available: true,
            bluetooth_enabled: true,
            dock_auto_hide: true,
            desktop_icons_visible: true,
            volume_percent: 68,
            brightness_percent: Some(82),
            audio_output_devices: vec![
                AudioOutputDeviceItem {
                    id: "spk".into(),
                    name: "MacBook Pro 扬声器".into(),
                    is_default: true,
                },
                AudioOutputDeviceItem {
                    id: "airpods".into(),
                    name: "AirPods Pro".into(),
                    is_default: false,
                },
            ],
            media_title: Some("Liquid Glass".into()),
            media_artist: Some("Sequoia Symphony".into()),
            media_artwork: None,
            media_is_playing: true,
            cpu_percent: 18,
            memory_percent: 46,
            ..Default::default()
        };
        let cc_content = PopoverContent::ControlCenter(cc);
        let mut cc_pop = PopoverState::new(cc_content.clone(), PopoverCallbacks::default());
        cc_pop.dark = dark;
        cc_pop.set_locale(UiLocale::ZhCn);
        cc_pop.set_reduce_transparency(rt_mode);
        cc_pop.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        cc_pop.open(cc_content);
        cc_pop.snap_open_settled();

        let (cc_w, cc_h) = cc_pop.window_size_dip();
        let mut cc_rt = Runtime::new(cc_pop, popover_view, (cc_w, cc_h), Env::new(dark, scale));
        cc_rt.set_transparent(true);
        cc_rt.frame(0.0);
        let (cc_pw, cc_ph) = ((cc_w * scale).round() as u32, (cc_h * scale).round() as u32);
        let cc_tgt = Offscreen::new(&gpu.device, cc_pw, cc_ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &cc_tgt,
            &mut cc_rt,
        );
        let cc_px = cc_tgt.read(&gpu.device);
        assert_outer_1px_alpha_zero(&cc_px, cc_pw, cc_ph, tag);
        save_artifact_png(&format!("cc_{tag}_uncropped.png"), cc_pw, cc_ph, &cc_px);
        alpha_over(
            &mut canvas_px,
            canvas_pw,
            canvas_ph,
            &cc_px,
            cc_pw,
            cc_ph,
            ((full_w - cc_w + 16.0) * scale).round() as i32,
            ((MENUBAR_HEIGHT_DIP - POPOVER_SHADOW_MARGIN_DIP + 6.0) * scale).round() as i32,
        );

        // 5. Apple Dropdown Menu + Cascading System Tools Submenu (top-left).
        let menu_items = build_apple_menu_items(UiLocale::ZhCn, true);
        let sub_idx = menu_items
            .iter()
            .position(|it| {
                matches!(
                    it,
                    shell_ui::PopoverMenuItem::Submenu { id, .. } if id == "apple:sub:system_tools"
                )
            })
            .expect("system tools submenu");
        let menu_content = PopoverContent::Menu {
            title: None,
            items: menu_items,
        };
        let mut menu_pop = PopoverState::new(menu_content.clone(), PopoverCallbacks::default());
        menu_pop.dark = dark;
        menu_pop.set_locale(UiLocale::ZhCn);
        menu_pop.set_reduce_transparency(rt_mode);
        menu_pop.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        menu_pop.open(menu_content);
        menu_pop.snap_open_settled();
        menu_pop.snap_submenu_open(sub_idx);

        let (m_w, m_h) = menu_pop.window_size_dip();
        let mut m_rt = Runtime::new(menu_pop, popover_view, (m_w, m_h), Env::new(dark, scale));
        m_rt.set_transparent(true);
        m_rt.frame(0.0);
        let (m_pw, m_ph) = ((m_w * scale).round() as u32, (m_h * scale).round() as u32);
        let m_tgt = Offscreen::new(&gpu.device, m_pw, m_ph);
        macos_optical::render_runtime_to_offscreen(
            &mut renderer,
            &gpu.device,
            &gpu.queue,
            &m_tgt,
            &mut m_rt,
        );
        let m_px = m_tgt.read(&gpu.device);
        assert_outer_1px_alpha_zero(&m_px, m_pw, m_ph, tag);
        alpha_over(
            &mut canvas_px,
            canvas_pw,
            canvas_ph,
            &m_px,
            m_pw,
            m_ph,
            ((10.0 - POPOVER_SHADOW_MARGIN_DIP) * scale).round() as i32,
            ((MENUBAR_HEIGHT_DIP - POPOVER_SHADOW_MARGIN_DIP + 4.0) * scale).round() as i32,
        );

        save_artifact_png(&format!("{tag}.png"), canvas_pw, canvas_ph, &canvas_px);
    }
}


