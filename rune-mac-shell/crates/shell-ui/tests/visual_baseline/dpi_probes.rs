use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
    CONTROL_CENTER_WIDTH_DIP, ControlCenterState, DOCK_DRAG_OUT_ALPHA,
    DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_MIN_ICON_SIZE_DIP, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks,
    DockItemState, DockState, DownloadsStackItem, DownloadsStackViewState, MENUBAR_HEIGHT_DIP,
    MenuBarBackdropMode, MenuBarState, POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent,
    PopoverState, RecycleBinViewState, RgbaImage, SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks,
    SpotlightResultItem, SpotlightState, TrayIconViewItem, UiLocale, WindowFanCard,
    apps_launcher_view, build_apple_menu_items, compute_popover_size_dip, dock_view,
    menubar_view, popover_view, spotlight_view,
};

use crate::helpers::*;

fn run_dock_symmetry_probe(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);
    let items = build_dock_items_for_probe();
    let mut state = DockState::new(items, DockCallbacks::default(), (900.0, DOCK_WINDOW_HEIGHT_DIP));
    state.set_pixel_scale(scale);
    state.set_recycle_bin(RecycleBinViewState {
        is_empty: true,
        item_count: 0,
        has_icon: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });
    state.recycle_bin.set_straight_rgba(
        96,
        96,
        make_inset_square_rgba(96, [0, 210, 255], 224.0 / 256.0),
    );

    let mut rt = Runtime::new(
        state,
        dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.set_transparent(true);
    rt.frame(0.0);

    let (pw, ph) = (
        (900.0 * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let px = target.read(&gpu.device);
    save_png(&format!("vb_dock_rest_{pct}.png"), pw, ph, &px);

    let rest = rt.state.current_resting_bounds();
    // Sample horizontally across the pill interior midline above the bottom shadow tail.
    let probe_y = ((rest.y + 4.0) * scale).round() as usize;
    let is_pill_px = |x: usize, y: usize| -> bool {
        let i = (y * pw as usize + x) * 4;
        // Capsule fill srgb_rgba(18, 18, 22, 0.28) + white rim -> nonzero blue channel & alpha >= 24,
        // distinguishing the glass capsule strictly from pure black RGB(0,0,0) outer shadow!
        px[i + 3] >= 24 && (px[i + 2] > px[i] || (px[i] >= 10 && px[i + 3] >= 36))
    };
    let pill_left = (0..pw as usize)
        .find(|&x| is_pill_px(x, probe_y))
        .expect("dock capsule left edge") as i32;
    let pill_right = (0..pw as usize)
        .rev()
        .find(|&x| is_pill_px(x, probe_y))
        .expect("dock capsule right edge") as i32;

    // Locate first icon (index 0) and last icon (Trash) bright cyan pixels `(r < 40, g > 170, b > 200)`.
    let icon_y = ((rest.y + 24.0) * scale).round() as usize;
    let is_cyan_icon = |x: usize, y: usize| -> bool {
        let i = (y * pw as usize + x) * 4;
        px[i + 3] >= 200 && px[i] < 60 && px[i + 1] > 160 && px[i + 2] > 190
    };
    let first_icon_left = (pill_left as usize..pw as usize)
        .find(|&x| is_cyan_icon(x, icon_y))
        .expect("first dock icon left edge") as i32;
    let last_icon_right = (0..=pill_right as usize)
        .rev()
        .find(|&x| is_cyan_icon(x, icon_y))
        .expect("trash dock icon right edge") as i32;

    let left_gap = first_icon_left - pill_left;
    let right_gap = pill_right - last_icon_right;
    assert!(
        (left_gap - right_gap).abs() <= 1,
        "scale={scale}: Dock capsule asymmetric end-cap padding: left_gap={left_gap}px, right_gap={right_gap}px"
    );
}

fn run_dock_fisheye_baseline_and_aspect_probe(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);
    // 1. Running-dot flat baseline under 1.48x cosine-bell fisheye magnification.
    let items = build_dock_items_for_probe();
    let mut state = DockState::new(items, DockCallbacks::default(), (900.0, DOCK_WINDOW_HEIGHT_DIP));
    state.set_pixel_scale(scale);
    let rest = state.current_resting_bounds();
    let hover_x = rest.x + rest.width * 0.5;
    state.set_hover_window_x(Some(hover_x));
    state.snap_fisheye_envelope(1.0);

    let mut rt = Runtime::new(
        state,
        dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.set_transparent(true);
    rt.frame(0.0);

    let (pw, ph) = (
        (900.0 * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let px = target.read(&gpu.device);
    save_png(&format!("vb_dock_fisheye_{pct}.png"), pw, ph, &px);

    // Measure vertical pixel centroid of every running dot below the 5 running icons.
    let dot_band_y0 = (((rest.y + 64.0 - 9.0) * scale).floor() as usize).min(ph as usize - 1);
    let dot_band_y1 = (((rest.y + 64.0 - 2.0) * scale).ceil() as usize).min(ph as usize - 1);
    let mut centroids = Vec::new();
    for id in ["finder", "cursor", "edge", "terminal", "notes"] {
        let rect = rt.presented(&format!("dock-dot-{id}")).expect("dot rect").0;
        let x0 = (((rect[0] - 2.0) * scale).floor().max(0.0) as usize).min(pw as usize - 1);
        let x1 = (((rect[0] + rect[2] + 2.0) * scale).ceil().max(0.0) as usize).min(pw as usize - 1);
        let mut w_sum = 0.0_f64;
        let mut wy_sum = 0.0_f64;
        for y in dot_band_y0..=dot_band_y1 {
            for x in x0..=x1 {
                let i = (y * pw as usize + x) * 4;
                if px[i + 3] >= 120 && px[i] > 170 && px[i + 1] > 170 && px[i + 2] > 170 {
                    let luma = f64::from(px[i]) * f64::from(px[i + 3]) / 255.0;
                    w_sum += luma;
                    wy_sum += (y as f64 + 0.5) * luma;
                }
            }
        }
        assert!(w_sum > 0.0, "scale={scale}: running dot not found for {id}");
        centroids.push(wy_sum / w_sum);
    }
    let min_cy = centroids.iter().copied().fold(f64::INFINITY, f64::min);
    let max_cy = centroids.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        max_cy - min_cy <= 1.0,
        "scale={scale}: running dot centroid drift under fisheye exceeded 1px: min={min_cy:.2}, max={max_cy:.2}"
    );

    // 2. Icon 1:1 anti-distortion probe with 64x128 vertical & 128x64 horizontal circle bitmaps.
    let tall_circle = make_nonsquare_circle_rgba(64, 128, 22.0, [255, 30, 210]);
    let wide_circle = make_nonsquare_circle_rgba(128, 64, 22.0, [30, 255, 70]);
    let mut tall_item =
        DockItemState::with_straight_rgba("tall-circle", "Tall", 64, 128, tall_circle);
    tall_item.is_pinned = true;
    let mut wide_item =
        DockItemState::with_straight_rgba("wide-circle", "Wide", 128, 64, wide_circle);
    wide_item.is_pinned = true;

    let mut ns_state = DockState::new(
        vec![tall_item, wide_item],
        DockCallbacks::default(),
        (500.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    ns_state.set_pixel_scale(scale);
    let mut ns_rt = Runtime::new(
        ns_state,
        dock_view,
        (500.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    ns_rt.set_transparent(true);
    ns_rt.frame(0.0);

    let (nw, nh) = (
        (500.0 * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let ns_target = Offscreen::new(&gpu.device, nw, nh);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &ns_target, &mut ns_rt);
    let npx = ns_target.read(&gpu.device);
    save_png(
        &format!("vb_dock_nonsquare_icons_{pct}.png"),
        nw,
        nh,
        &npx,
    );

    let probe_circle_bbox = |pred: &dyn Fn(&[u8]) -> bool, label: &str| {
        let mut min_x = usize::MAX;
        let mut max_x = 0usize;
        let mut min_y = usize::MAX;
        let mut max_y = 0usize;
        for y in 0..nh as usize {
            for x in 0..nw as usize {
                let i = (y * nw as usize + x) * 4;
                if pred(&npx[i..i + 4]) {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        assert!(min_x <= max_x && min_y <= max_y, "{label}: circle not found");
        let w = (max_x - min_x + 1) as i32;
        let h = (max_y - min_y + 1) as i32;
        assert!(
            (w - h).abs() <= 1,
            "scale={scale} {label}: circle distorted! span_w={w}px, span_h={h}px"
        );
    };

    // Magenta vertical circle (64x128)
    probe_circle_bbox(
        &|p| p[3] >= 128 && p[0] > 180 && p[1] < 90 && p[2] > 150,
        "tall 64x128 circle",
    );
    // Lime horizontal circle (128x64)
    probe_circle_bbox(
        &|p| p[3] >= 128 && p[1] > 180 && p[0] < 90 && p[2] < 110,
        "wide 128x64 circle",
    );
}

fn run_padded_panel_probes(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);
    const PAD: f32 = 24.0;

    // 1. Popover Menu
    let menu_content = PopoverContent::Menu {
        title: None,
        items: build_apple_menu_items(UiLocale::ZhCn, true),
    };
    let (mw, mh) = compute_popover_size_dip(&menu_content);
    let mut menu_st = PopoverState::new(menu_content, PopoverCallbacks::default());
    menu_st.snap_open_settled();
    fn padded_pop_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
        let (cw, ch) = s.size_dip();
        el().w_full().h_full().child(
            el().absolute(PAD, PAD)
                .size(cw, ch)
                .child(popover_view(s, cx)),
        )
    }
    let (cw_dip, ch_dip) = (mw + PAD * 2.0, mh + PAD * 2.0);
    let mut menu_rt = Runtime::new(menu_st, padded_pop_view, (cw_dip, ch_dip), Env::new(true, scale));
    menu_rt.set_transparent(true);
    menu_rt.frame(0.0);
    let (pw, ph) = (
        (cw_dip * scale).round() as u32,
        (ch_dip * scale).round() as u32,
    );
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut menu_rt);
    let menu_px = target.read(&gpu.device);
    assert_perimeter_transparent(&menu_px, pw, ph, &format!("PopoverMenu@{scale}x"));
    save_png(&format!("vb_popover_menu_{pct}.png"), pw, ph, &menu_px);

    // 2. Control Center
    let cc_content = PopoverContent::ControlCenter(ControlCenterState {
        volume_percent: 68,
        is_muted: false,
        media_title: Some("Midnight City".to_string()),
        media_artist: Some("M83".to_string()),
        media_artwork: None,
        media_is_playing: true,
        cpu_percent: 14,
        memory_percent: 38,
        dock_auto_hide: true,
        desktop_icons_visible: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });
    let (cc_w, cc_h) = compute_popover_size_dip(&cc_content);
    assert_eq!(cc_w, CONTROL_CENTER_WIDTH_DIP);
    let mut cc_st = PopoverState::new(cc_content, PopoverCallbacks::default());
    cc_st.snap_open_settled();
    let (cc_cw, cc_ch) = (cc_w + PAD * 2.0, cc_h + PAD * 2.0);
    let mut cc_rt = Runtime::new(cc_st, padded_pop_view, (cc_cw, cc_ch), Env::new(true, scale));
    cc_rt.set_transparent(true);
    cc_rt.frame(0.0);
    let (cpw, cph) = (
        (cc_cw * scale).round() as u32,
        (cc_ch * scale).round() as u32,
    );
    let cc_target = Offscreen::new(&gpu.device, cpw, cph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &cc_target, &mut cc_rt);
    let cc_px = cc_target.read(&gpu.device);
    assert_perimeter_transparent(&cc_px, cpw, cph, &format!("ControlCenter@{scale}x"));
    save_png(&format!("vb_control_center_{pct}.png"), cpw, cph, &cc_px);

    // 3. Spotlight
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
    let sp_h = sp_st.height_dip();
    fn padded_sp_view(s: &SpotlightState, cx: &mut Cx<SpotlightState>) -> El {
        let sh = s.height_dip();
        el().w_full().h_full().child(
            el().absolute(PAD, PAD)
                .size(SPOTLIGHT_WIDTH_DIP, sh)
                .child(spotlight_view(s, cx)),
        )
    }
    let (scw, sch) = (SPOTLIGHT_WIDTH_DIP + PAD * 2.0, sp_h + PAD * 2.0);
    let mut sp_rt = Runtime::new(sp_st, padded_sp_view, (scw, sch), Env::new(true, scale));
    sp_rt.set_transparent(true);
    sp_rt.frame(0.0);
    let (spw, sph) = (
        (scw * scale).round() as u32,
        (sch * scale).round() as u32,
    );
    let sp_target = Offscreen::new(&gpu.device, spw, sph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &sp_target, &mut sp_rt);
    let sp_px = sp_target.read(&gpu.device);
    assert_perimeter_transparent(&sp_px, spw, sph, &format!("Spotlight@{scale}x"));
    save_png(&format!("vb_spotlight_{pct}.png"), spw, sph, &sp_px);
}

fn run_menubar_mode_and_tabular_stability_probe(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);
    let mut bar_st = MenuBarState {
        active_app_name: "Finder".to_string(),
        active_window_title: "Documents".to_string(),
        tray_items: vec![TrayIconViewItem::with_straight_rgba(
            "wx",
            "WeChat",
            64,
            64,
            make_solid_square_rgba(64, [60, 210, 90]),
        )],
        volume_percent: 65,
        memory_percent: 42,
        clock_text: "11月26日 周四 10:31".to_string(),
        backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
        dark: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    // 1. TahoeTransparent over colorful gradient
    let view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
        el().w_full()
            .h_full()
            .linear_gradient(
                1.2,
                [
                    (0.0, srgb_rgba(24, 34, 68, 1.0)),
                    (1.0, srgb_rgba(182, 74, 112, 1.0)),
                ],
            )
            .child(menubar_view(s, cx))
    };
    let mut rt = Runtime::new(
        bar_st.clone(),
        view,
        (1280.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.frame(0.0);
    let tray_x_before = rt
        .presented("menubar-tray-item-wx")
        .expect("tray item rect before")
        .0[0];

    let (pw, ph) = (
        (1280.0 * scale).round() as u32,
        (MENUBAR_HEIGHT_DIP * scale).round() as u32,
    );
    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    save_png(
        &format!("vb_menubar_transparent_{pct}.png"),
        pw,
        ph,
        &target.read(&gpu.device),
    );

    // 2. FrostedBar + digit change (`10:31` -> `23:58`, `42%` -> `89%`, `65%` -> `12%`)
    bar_st.backdrop_mode = MenuBarBackdropMode::FrostedBar;
    bar_st.clock_text = "11月26日 周四 23:58".to_string();
    bar_st.memory_percent = 89;
    bar_st.volume_percent = 12;
    rt.update(|s, _| *s = bar_st);
    rt.frame(1.0 / 60.0);
    let tray_x_after = rt
        .presented("menubar-tray-item-wx")
        .expect("tray item rect after")
        .0[0];
    assert!(
        (tray_x_before - tray_x_after).abs() <= 0.5,
        "scale={scale}: tabular numeral change shifted left tray strip: before={tray_x_before}, after={tray_x_after}"
    );
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    save_png(
        &format!("vb_menubar_frosted_{pct}.png"),
        pw,
        ph,
        &target.read(&gpu.device),
    );

    // 3. Fullscreen slide-out mid-animation (~83ms into 0.26s critically damped slide)
    rt.update(|s, _| s.set_fullscreen_hidden(true));
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    save_png(
        &format!("vb_menubar_fullscreen_slide_mid_{pct}.png"),
        pw,
        ph,
        &target.read(&gpu.device),
    );
}

fn measure_running_dot_centroids(
    rt: &Runtime<DockState>,
    px: &[u8],
    pw: u32,
    ph: u32,
    scale: f32,
    ids: &[&str],
    label: &str,
) {
    let rest = rt.state.current_resting_bounds();
    let dot_band_y0 = (((rest.y + rest.height - 9.0) * scale).floor().max(0.0) as usize)
        .min(ph as usize - 1);
    let dot_band_y1 = (((rest.y + rest.height - 1.0) * scale).ceil().max(0.0) as usize)
        .min(ph as usize - 1);
    let mut centroids = Vec::with_capacity(ids.len());
    for id in ids {
        let rect = rt
            .presented(&format!("dock-dot-{id}"))
            .unwrap_or_else(|| panic!("{label}: missing dot rect for {id}"))
            .0;
        let x0 = (((rect[0] - 2.0) * scale).floor().max(0.0) as usize).min(pw as usize - 1);
        let x1 = (((rect[0] + rect[2] + 2.0) * scale).ceil().max(0.0) as usize)
            .min(pw as usize - 1);
        let mut w_sum = 0.0_f64;
        let mut wy_sum = 0.0_f64;
        for y in dot_band_y0..=dot_band_y1 {
            for x in x0..=x1 {
                let i = (y * pw as usize + x) * 4;
                if px[i + 3] >= 120 && px[i] > 170 && px[i + 1] > 170 && px[i + 2] > 170 {
                    let luma = f64::from(px[i]) * f64::from(px[i + 3]) / 255.0;
                    w_sum += luma;
                    wy_sum += (y as f64 + 0.5) * luma;
                }
            }
        }
        assert!(w_sum > 0.0, "{label}: running dot not found for {id}");
        centroids.push(wy_sum / w_sum);
    }
    let min_cy = centroids.iter().copied().fold(f64::INFINITY, f64::min);
    let max_cy = centroids.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        max_cy - min_cy <= 1.0,
        "{label}: running dot centroid drift exceeded 1px: min={min_cy:.2}, max={max_cy:.2}"
    );
}

fn run_dock_autoshrink_and_drag_probes(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);

    // 1. Auto-shrunk 32-app Dock on a 1280 DIP display (e.g. 1080p @ 150% DPI).
    let win_w = 1280.0_f32;
    let items: Vec<DockItemState> = (0..32)
        .map(|i| {
            let rgb = match i % 5 {
                0 => [0, 210, 255],
                1 => [90, 120, 220],
                2 => [80, 180, 200],
                3 => [60, 200, 120],
                _ => [230, 190, 80],
            };
            let mut it = DockItemState::with_straight_rgba(
                format!("app-{i}"),
                format!("App {i}"),
                64,
                64,
                make_solid_square_rgba(64, rgb),
            );
            it.is_pinned = i < 16;
            it.is_running = true;
            it.is_active = i == 0;
            it
        })
        .collect();
    let mut shrunk_state =
        DockState::new(items, DockCallbacks::default(), (win_w, DOCK_WINDOW_HEIGHT_DIP));
    shrunk_state.set_pixel_scale(scale);
    shrunk_state.set_recycle_bin(RecycleBinViewState {
        is_empty: true,
        item_count: 0,
        has_icon: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    });
    shrunk_state
        .recycle_bin
        .set_straight_rgba(64, 64, make_solid_square_rgba(64, [0, 210, 255]));

    let metrics = shrunk_state.scale_metrics();
    assert!(metrics.is_shrunk);
    assert!(metrics.effective_icon_dip >= DOCK_MIN_ICON_SIZE_DIP && metrics.effective_icon_dip < 44.0);
    assert!(metrics.concentricity_error_top_dip() <= 1.0);
    assert!(metrics.concentricity_error_side_dip() <= 1.0);

    let mut shrunk_rt = Runtime::new(
        shrunk_state,
        dock_view,
        (win_w, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    shrunk_rt.set_transparent(true);
    shrunk_rt.frame(0.0);

    let (spw, sph) = (
        (win_w * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let shrunk_target = Offscreen::new(&gpu.device, spw, sph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &shrunk_target, &mut shrunk_rt);
    let shrunk_px = shrunk_target.read(&gpu.device);
    save_png(&format!("vb_dock_shrunk_32apps_{pct}.png"), spw, sph, &shrunk_px);
    assert_perimeter_transparent(
        &shrunk_px,
        spw,
        sph,
        &format!("DockShrunk32@{scale}x"),
    );
    let sample_ids = ["app-0", "app-7", "app-15", "app-23", "app-31"];
    measure_running_dot_centroids(
        &shrunk_rt,
        &shrunk_px,
        spw,
        sph,
        scale,
        &sample_ids,
        &format!("DockShrunk32@{scale}x"),
    );

    // 2. Mid-drag horizontal pinned reorder & upward drag-out unpin cues.
    let drag_w = 900.0_f32;
    let mut drag_items = build_dock_items_for_probe();
    let mut unpinned_app = DockItemState::with_straight_rgba(
        "calc",
        "Calculator",
        96,
        96,
        make_solid_square_rgba(96, [240, 120, 90]),
    );
    unpinned_app.is_pinned = false;
    unpinned_app.is_running = true;
    drag_items.push(unpinned_app);

    let mut drag_state =
        DockState::new(drag_items, DockCallbacks::default(), (drag_w, DOCK_WINDOW_HEIGHT_DIP));
    drag_state.set_pixel_scale(scale);
    let rest = drag_state.current_resting_bounds();
    let start_x = drag_state.slot_anchor_x_dip(0);
    let target_x = drag_state.slot_anchor_x_dip(2) + 8.0;
    let mid_y = rest.y + 30.0;
    assert!(drag_state.on_pointer_down_drag(start_x, mid_y));
    assert!(drag_state.on_pointer_move_drag(target_x, mid_y));
    assert!(drag_state.is_dragging());
    assert!(!drag_state.is_tooltip_visible());

    let mut drag_rt = Runtime::new(
        drag_state,
        dock_view,
        (drag_w, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    drag_rt.set_transparent(true);
    drag_rt.frame(0.0);
    // Advance ~300ms so smooth sibling slot slide finishes settling into the vacated slots.
    for _ in 0..18 {
        drag_rt.state.step_animations(1.0 / 60.0);
        drag_rt.frame(1.0 / 60.0);
    }
    assert!(
        drag_rt.presented("dock-drag-overlay-finder").is_some(),
        "elevated top-layer drag overlay must be presented during drag"
    );

    let (dpw, dph) = (
        (drag_w * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let drag_target = Offscreen::new(&gpu.device, dpw, dph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &drag_target, &mut drag_rt);
    let reorder_px = drag_target.read(&gpu.device);
    save_png(&format!("vb_dock_drag_reorder_{pct}.png"), dpw, dph, &reorder_px);
    assert_perimeter_transparent(
        &reorder_px,
        dpw,
        dph,
        &format!("DockDragReorder@{scale}x"),
    );
    let drag_dot_ids = ["finder", "cursor", "edge", "terminal", "notes", "calc"];
    measure_running_dot_centroids(
        &drag_rt,
        &reorder_px,
        dpw,
        dph,
        scale,
        &drag_dot_ids,
        &format!("DockDragReorder@{scale}x"),
    );

    // 3. Upward drag-out beyond `60.0 DIP` threshold (`0.45` alpha cue + flat running-dot baseline).
    let mut overlay_center_dip = (0.0_f32, 0.0_f32);
    drag_rt.update(|s, _| {
        assert!(s.on_pointer_move_drag(target_x, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 10.0));
        assert!(s.is_drag_pending_unpin());
        let (_, ox, oy, alpha, pending) = s.drag_overlay_geometry().expect("drag-out overlay");
        assert!(pending);
        assert!((alpha - DOCK_DRAG_OUT_ALPHA).abs() < 1e-4);
        assert!(oy < rest.y - 20.0, "drag-out overlay must rise above resting pill top");
        overlay_center_dip = (ox + 22.0, oy + 22.0);
    });
    drag_rt.frame(1.0 / 60.0);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &drag_target, &mut drag_rt);
    let unpin_px = drag_target.read(&gpu.device);
    save_png(&format!("vb_dock_drag_out_unpin_{pct}.png"), dpw, dph, &unpin_px);
    // Probe rendered center pixel of the elevated drag-out cyan icon: must be translucent (~0.45 alpha).
    let cx_px = (overlay_center_dip.0 * scale).round() as usize;
    let cy_px = (overlay_center_dip.1 * scale).round() as usize;
    let ci = (cy_px * dpw as usize + cx_px) * 4;
    let sampled_a = unpin_px[ci + 3];
    assert!(
        (95..=135).contains(&sampled_a),
        "DockDragOutUnpin@{scale}x: dragged icon center alpha expected ~115 (0.45), got {sampled_a}"
    );
    assert_perimeter_transparent(
        &unpin_px,
        dpw,
        dph,
        &format!("DockDragOutUnpin@{scale}x"),
    );
    measure_running_dot_centroids(
        &drag_rt,
        &unpin_px,
        dpw,
        dph,
        scale,
        &drag_dot_ids,
        &format!("DockDragOutUnpin@{scale}x"),
    );
}

fn run_dock_p1_visual_probes(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);

    // 1. Three-zone Dock with dual vertical dividers (Pinned | Recent + Running | Downloads Stack + Trash).
    let mut zone_items = vec![
        {
            let mut it = DockItemState::with_straight_rgba(
                "finder",
                "Finder",
                96,
                96,
                make_solid_square_rgba(96, [44, 152, 255]),
            );
            it.is_pinned = true;
            it.is_running = true;
            it.is_active = true;
            it
        },
        {
            let mut it = DockItemState::with_straight_rgba(
                "cursor",
                "Cursor",
                96,
                96,
                make_solid_square_rgba(96, [68, 92, 210]),
            );
            it.is_pinned = true;
            it.is_running = true;
            it
        },
        {
            let mut it = DockItemState::with_straight_rgba(
                "notes",
                "Notes",
                96,
                96,
                make_solid_square_rgba(96, [242, 194, 58]),
            );
            it.is_pinned = true;
            it.is_running = false;
            it
        },
        // Non-running Recent Apps (Zone 2, NO running dot).
        DockItemState::with_straight_rgba(
            "recent-paint",
            "Paint",
            96,
            96,
            make_solid_square_rgba(96, [232, 108, 148]),
        ),
        DockItemState::with_straight_rgba(
            "recent-calc",
            "Calculator",
            96,
            96,
            make_solid_square_rgba(96, [242, 142, 62]),
        ),
        // Running unpinned apps (Zone 2, WITH running dots).
        {
            let mut it = DockItemState::with_straight_rgba(
                "unpinned-term",
                "Terminal",
                96,
                96,
                make_solid_square_rgba(96, [52, 204, 128]),
            );
            it.is_pinned = false;
            it.is_running = true;
            it
        },
        {
            let mut it = DockItemState::with_straight_rgba(
                "unpinned-music",
                "Music",
                96,
                96,
                make_solid_square_rgba(96, [246, 68, 102]),
            );
            it.is_pinned = false;
            it.is_running = true;
            it
        },
    ];
    let _ = &mut zone_items;
    let zone_w = 1000.0_f32;
    let mut zone_state = DockState::new(
        zone_items,
        DockCallbacks::default(),
        (zone_w, DOCK_WINDOW_HEIGHT_DIP),
    );
    zone_state.set_pixel_scale(scale);
    zone_state.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));

    let mut zone_rt = Runtime::new(
        zone_state,
        dock_view,
        (zone_w, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    zone_rt.set_transparent(true);
    zone_rt.frame(0.0);
    assert!(
        zone_rt.presented("dock-divider-pinned").is_some(),
        "scale={scale}: missing Divider 1 between Pinned and Recent/Running"
    );
    assert!(
        zone_rt.presented("dock-divider").is_some(),
        "scale={scale}: missing Divider 2 before Downloads Stack + Trash"
    );
    assert!(
        zone_rt.presented("dock-btn-downloads-stack").is_some(),
        "scale={scale}: missing Downloads Stack slot"
    );
    let (zpw, zph) = (
        (zone_w * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let zone_target = Offscreen::new(&gpu.device, zpw, zph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &zone_target, &mut zone_rt);
    let zone_px = zone_target.read(&gpu.device);
    save_png(&format!("vb_dock_p1_three_zones_{pct}.png"), zpw, zph, &zone_px);
    assert_perimeter_transparent(
        &zone_px,
        zpw,
        zph,
        &format!("DockP1ThreeZones@{scale}x"),
    );
    measure_running_dot_centroids(
        &zone_rt,
        &zone_px,
        zpw,
        zph,
        scale,
        &["finder", "cursor", "unpinned-term", "unpinned-music"],
        &format!("DockP1ThreeZones@{scale}x"),
    );

    // 2. Configurable resting icon sizes: 32 DIP, 44 DIP, and 72 DIP with dynamic window height.
    for size_dip in [32.0_f32, 44.0, 72.0] {
        let items = build_dock_items_for_probe();
        let canvas_w = 1100.0_f32;
        let mut st = DockState::new(items, DockCallbacks::default(), (canvas_w, 220.0));
        st.set_pixel_scale(scale);
        st.set_base_icon_size_dip(size_dip);
        st.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
        let win_h = st.recommended_window_height_dip();
        st.set_window_size(canvas_w, win_h);
        let m = st.scale_metrics();
        assert!((m.effective_icon_dip - size_dip).abs() < 1e-3);
        assert!((m.pill_height_dip - (size_dip + 20.0)).abs() < 1e-3);
        assert!(m.concentricity_error_top_dip() <= 1.0 + 1e-4);

        let mut rt = Runtime::new(st, dock_view, (canvas_w, win_h), Env::new(true, scale));
        rt.set_transparent(true);
        rt.frame(0.0);
        let (pw, ph) = (
            (canvas_w * scale).round() as u32,
            (win_h * scale).round() as u32,
        );
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        let tag = size_dip.round() as u32;
        save_png(&format!("vb_dock_p1_size_{tag}_{pct}.png"), pw, ph, &px);
        assert_perimeter_transparent(&px, pw, ph, &format!("DockP1Size{tag}@{scale}x"));
        measure_running_dot_centroids(
            &rt,
            &px,
            pw,
            ph,
            scale,
            &["finder", "cursor", "edge", "terminal", "notes"],
            &format!("DockP1Size{tag}@{scale}x"),
        );
    }

    // 3. Contrast-adaptive dark running dots on bright wallpaper / light glass (`use_dark_running_dots = true`).
    let dark_dot_w = 900.0_f32;
    let mut light_st = DockState::new(
        build_dock_items_for_probe(),
        DockCallbacks::default(),
        (dark_dot_w, DOCK_WINDOW_HEIGHT_DIP),
    );
    light_st.dark = false;
    light_st.set_use_dark_running_dots(true);
    light_st.set_pixel_scale(scale);
    let mut light_rt = Runtime::new(
        light_st,
        dock_view,
        (dark_dot_w, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(false, scale),
    );
    light_rt.set_transparent(true);
    light_rt.frame(0.0);
    let (lpw, lph) = (
        (dark_dot_w * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let light_target = Offscreen::new(&gpu.device, lpw, lph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &light_target, &mut light_rt);
    let light_px = light_target.read(&gpu.device);
    save_png(&format!("vb_dock_p1_dark_dots_{pct}.png"), lpw, lph, &light_px);
    assert_perimeter_transparent(
        &light_px,
        lpw,
        lph,
        &format!("DockP1DarkDots@{scale}x"),
    );
    // Measure dark dot centroids & verify rendered dots are actually dark high-contrast pixels.
    let lrest = light_rt.state.current_resting_bounds();
    let ldot_y0 = (((lrest.y + lrest.height - 9.0) * scale).floor().max(0.0) as usize)
        .min(lph as usize - 1);
    let ldot_y1 = (((lrest.y + lrest.height - 1.0) * scale).ceil().max(0.0) as usize)
        .min(lph as usize - 1);
    let mut dark_centroids = Vec::new();
    for id in ["finder", "cursor", "edge", "terminal", "notes"] {
        let rect = light_rt
            .presented(&format!("dock-dot-{id}"))
            .expect("dark dot rect")
            .0;
        let x0 = (((rect[0] - 2.0) * scale).floor().max(0.0) as usize).min(lpw as usize - 1);
        let x1 = (((rect[0] + rect[2] + 2.0) * scale).ceil().max(0.0) as usize)
            .min(lpw as usize - 1);
        let mut w_sum = 0.0_f64;
        let mut wy_sum = 0.0_f64;
        for y in ldot_y0..=ldot_y1 {
            for x in x0..=x1 {
                let i = (y * lpw as usize + x) * 4;
                // Dark dot over light frosted glass: high opacity + low RGB intensity (< 95).
                if light_px[i + 3] >= 120
                    && light_px[i] < 95
                    && light_px[i + 1] < 95
                    && light_px[i + 2] < 95
                {
                    let darkness =
                        (255.0 - f64::from(light_px[i])) * f64::from(light_px[i + 3]) / 255.0;
                    w_sum += darkness;
                    wy_sum += (y as f64 + 0.5) * darkness;
                }
            }
        }
        assert!(
            w_sum > 0.0,
            "DockP1DarkDots@{scale}x: high-contrast dark dot not found for {id}"
        );
        dark_centroids.push(wy_sum / w_sum);
    }
    let dmin = dark_centroids.iter().copied().fold(f64::INFINITY, f64::min);
    let dmax = dark_centroids
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(
        dmax - dmin <= 1.0,
        "DockP1DarkDots@{scale}x: dark dot centroid drift exceeded 1px: min={dmin:.2}, max={dmax:.2}"
    );

    // 4. Downloads Stack frosted-glass popover (`PopoverContent::DownloadsStack`) with >= 20 DIP shadow margin.
    const PAD: f32 = 24.0;
    let stack_content = PopoverContent::DownloadsStack {
        folder_title: "下载".to_string(),
        folder_path: r"C:\Users\Demo\Downloads".to_string(),
        items: vec![
            DownloadsStackItem::new(
                "Q4_Architecture_Review_Final_v3_ReleaseNotes.pdf",
                r"C:\Users\Demo\Downloads\Q4_Architecture_Review_Final_v3_ReleaseNotes.pdf",
                false,
                "刚刚",
            ),
            DownloadsStackItem::new(
                "DesignAssets",
                r"C:\Users\Demo\Downloads\DesignAssets",
                true,
                "12 分钟前",
            ),
            DownloadsStackItem::new(
                "rune-mac-shell-setup.exe",
                r"C:\Users\Demo\Downloads\rune-mac-shell-setup.exe",
                false,
                "1 小时前",
            ),
            DownloadsStackItem::new(
                "wallpaper_sequoia_light.png",
                r"C:\Users\Demo\Downloads\wallpaper_sequoia_light.png",
                false,
                "昨天",
            ),
            DownloadsStackItem::new(
                "release-notes.md",
                r"C:\Users\Demo\Downloads\release-notes.md",
                false,
                "3 天前",
            ),
            DownloadsStackItem::new(
                "LogsBackup",
                r"C:\Users\Demo\Downloads\LogsBackup",
                true,
                "1 周前",
            ),
        ],
        error_or_empty_hint: None,
        locale: UiLocale::ZhCn,
    };
    let (sw, sh) = compute_popover_size_dip(&stack_content);
    let mut stack_st = PopoverState::new(stack_content, PopoverCallbacks::default());
    stack_st.snap_open_settled();
    fn padded_stack_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
        let (cw, ch) = s.size_dip();
        el().w_full().h_full().child(
            el().absolute(PAD, PAD)
                .size(cw, ch)
                .child(popover_view(s, cx)),
        )
    }
    let (scw, sch) = (sw + PAD * 2.0, sh + PAD * 2.0);
    let mut stack_rt = Runtime::new(
        stack_st,
        padded_stack_view,
        (scw, sch),
        Env::new(true, scale),
    );
    stack_rt.set_transparent(true);
    stack_rt.frame(0.0);
    let (spw, sph) = (
        (scw * scale).round() as u32,
        (sch * scale).round() as u32,
    );
    let stack_target = Offscreen::new(&gpu.device, spw, sph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &stack_target, &mut stack_rt);
    let stack_px = stack_target.read(&gpu.device);
    assert_perimeter_transparent(
        &stack_px,
        spw,
        sph,
        &format!("PopoverDownloadsStack@{scale}x"),
    );
    save_png(
        &format!("vb_popover_downloads_stack_{pct}.png"),
        spw,
        sph,
        &stack_px,
    );
}

/// Generates a crisp downscaled window screenshot mockup (`w x h` straight RGBA8) with a dark
/// titlebar, traffic lights, and mock code/document lines for Window Fan visual verification.
fn make_mock_window_thumbnail_rgba(w: u32, h: u32, bg: [u8; 3], accent: [u8; 3]) -> RgbaImage {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let title_h = (h / 6).max(12);
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let (r, g, b) = if y < title_h {
                (
                    bg[0].saturating_add(16),
                    bg[1].saturating_add(18),
                    bg[2].saturating_add(24),
                )
            } else if x < w / 5 {
                (
                    bg[0].saturating_sub(6),
                    bg[1].saturating_sub(6),
                    bg[2].saturating_sub(4),
                )
            } else if y % 14 >= 6 && y % 14 <= 9 && x > w / 4 && x < (w * 4) / 5 {
                (
                    ((u16::from(bg[0]) * 2 + u16::from(accent[0])) / 3) as u8,
                    ((u16::from(bg[1]) * 2 + u16::from(accent[1])) / 3) as u8,
                    ((u16::from(bg[2]) * 2 + u16::from(accent[2])) / 3) as u8,
                )
            } else {
                (bg[0], bg[1], bg[2])
            };
            buf[idx] = r;
            buf[idx + 1] = g;
            buf[idx + 2] = b;
            buf[idx + 3] = 255;
        }
    }
    RgbaImage::new(w, h, buf).expect("valid mock thumbnail")
}

fn run_dock_p2_visual_probes(gpu: &Gpu, renderer: &mut Renderer, scale: f32) {
    let pct = scale_pct_tag(scale);

    // 1. Multi-Window Hover Fan (`PopoverContent::WindowFan`): active card with thumbnail,
    //    minimized card with cached dimmed thumbnail + minimized badge, and capture-blocked fallback card.
    let active_thumb = make_mock_window_thumbnail_rgba(220, 140, [24, 28, 40], [92, 184, 255]);
    let min_thumb = make_mock_window_thumbnail_rgba(220, 140, [34, 26, 44], [244, 166, 90]);
    let fallback_icon = RgbaImage::new(96, 96, make_solid_square_rgba(96, [44, 152, 255])).unwrap();
    let fan_content = PopoverContent::WindowFan {
        app_id: "cursor".to_string(),
        app_name: "Cursor".to_string(),
        windows: vec![
            WindowFanCard::new(201, "WindowsEx — main.rs", true, false)
                .with_thumbnail(Some(active_thumb)),
            WindowFanCard::new(202, "MACOS_DESIGN_BASELINE.md", false, true)
                .with_thumbnail(Some(min_thumb)),
            WindowFanCard::new(203, "Protected Administrator Window", false, false)
                .with_app_icon(Some(fallback_icon)),
        ],
        locale: UiLocale::ZhCn,
    };
    let mut fan_st = PopoverState::new(fan_content, PopoverCallbacks::default());
    fan_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    fan_st.snap_open_settled();
    let (fcw, fch) = fan_st.window_size_dip();
    let mut fan_rt = Runtime::new(fan_st, popover_view, (fcw, fch), Env::new(true, scale));
    fan_rt.set_transparent(true);
    fan_rt.frame(0.0);
    assert!(fan_rt.presented("window-fan-card-0").is_some());
    assert!(fan_rt.presented("window-fan-card-1").is_some());
    assert!(fan_rt.presented("window-fan-card-2").is_some());
    let (fpw, fph) = (
        (fcw * scale).round() as u32,
        (fch * scale).round() as u32,
    );
    let fan_target = Offscreen::new(&gpu.device, fpw, fph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &fan_target, &mut fan_rt);
    let fan_px = fan_target.read(&gpu.device);
    assert_perimeter_transparent(&fan_px, fpw, fph, &format!("PopoverWindowFan@{scale}x"));
    save_png(&format!("vb_popover_window_fan_{pct}.png"), fpw, fph, &fan_px);

    // 2. macOS 26-style frosted-glass Apps Launcher (search + 8 category chips + recent row + grid).
    let app_specs = [
        ("finder", "访达", AppsLauncherCategory::System, true),
        ("cursor", "Cursor", AppsLauncherCategory::Developer, true),
        ("edge", "Microsoft Edge", AppsLauncherCategory::Productivity, true),
        ("terminal", "终端", AppsLauncherCategory::Developer, false),
        ("wechat", "微信", AppsLauncherCategory::Social, true),
        ("music", "音乐", AppsLauncherCategory::Media, false),
        ("notes", "备忘录", AppsLauncherCategory::Productivity, false),
        ("calc", "计算器", AppsLauncherCategory::Utilities, false),
        ("steam", "Steam", AppsLauncherCategory::Games, false),
        ("photos", "照片", AppsLauncherCategory::Media, false),
        ("mail", "邮件", AppsLauncherCategory::Social, false),
        ("settings", "系统设置", AppsLauncherCategory::System, false),
        ("vscode", "VS Code", AppsLauncherCategory::Developer, false),
        ("obs", "OBS Studio", AppsLauncherCategory::Media, false),
        ("notion", "Notion", AppsLauncherCategory::Productivity, false),
        ("discord", "Discord", AppsLauncherCategory::Social, false),
        ("blender", "Blender", AppsLauncherCategory::Media, false),
        ("docker", "Docker Desktop", AppsLauncherCategory::Developer, false),
    ];
    let catalog: Vec<AppsLauncherItem> = app_specs
        .iter()
        .map(|(id, title, cat, pinned)| {
            AppsLauncherItem::new(*id, *title, *cat).with_pinned(*pinned)
        })
        .collect();
    let recents: Vec<AppsLauncherItem> = catalog.iter().take(5).cloned().collect();
    let mut apps_st = AppsLauncherState::new(AppsLauncherCallbacks::default());
    apps_st.set_locale(UiLocale::ZhCn);
    apps_st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    apps_st.set_all_apps(catalog);
    apps_st.set_recent_apps(recents);
    apps_st.selected_index = 1;
    apps_st.snap_open_settled();
    let (acw, ach) = apps_st.window_size_dip();
    let mut apps_rt = Runtime::new(
        apps_st,
        apps_launcher_view,
        (acw, ach),
        Env::new(true, scale),
    );
    apps_rt.set_transparent(true);
    apps_rt.frame(0.0);
    assert!(apps_rt.presented("apps-launcher-search-bar").is_some());
    assert!(apps_rt.presented("apps-launcher-recent-row").is_some());
    assert!(apps_rt.presented("apps-tile-cursor").is_some());
    let (apw, aph) = (
        (acw * scale).round() as u32,
        (ach * scale).round() as u32,
    );
    let apps_target = Offscreen::new(&gpu.device, apw, aph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &apps_target, &mut apps_rt);
    let apps_px = apps_target.read(&gpu.device);
    assert_perimeter_transparent(&apps_px, apw, aph, &format!("AppsLauncher@{scale}x"));
    save_png(&format!("vb_apps_launcher_{pct}.png"), apw, aph, &apps_px);

    // 3. Dock hosting virtual `rune:apps` 3x3 squircle slot (no running dot, pinned zone).
    let mut dock_items = vec![DockItemState::new_apps_launcher(UiLocale::ZhCn)];
    dock_items.extend(build_dock_items_for_probe());
    let dock_w = 960.0_f32;
    let mut dock_st = DockState::new(
        dock_items,
        DockCallbacks::default(),
        (dock_w, DOCK_WINDOW_HEIGHT_DIP),
    );
    dock_st.set_pixel_scale(scale);
    dock_st.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
    let mut dock_rt = Runtime::new(
        dock_st,
        dock_view,
        (dock_w, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, scale),
    );
    dock_rt.set_transparent(true);
    dock_rt.frame(0.0);
    assert!(dock_rt.presented("dock-btn-rune:apps").is_some());
    let (dpw, dph) = (
        (dock_w * scale).round() as u32,
        (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
    );
    let dock_target = Offscreen::new(&gpu.device, dpw, dph);
    macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &dock_target, &mut dock_rt);
    let dock_px = dock_target.read(&gpu.device);
    assert_perimeter_transparent(&dock_px, dpw, dph, &format!("DockP2AppsSlot@{scale}x"));
    save_png(&format!("vb_dock_p2_apps_slot_{pct}.png"), dpw, dph, &dock_px);
    measure_running_dot_centroids(
        &dock_rt,
        &dock_px,
        dpw,
        dph,
        scale,
        &["finder", "cursor", "edge", "terminal", "notes"],
        &format!("DockP2AppsSlot@{scale}x"),
    );
}

#[test]
fn headless_gpu_visual_baseline_pixel_probes_all_dpi_scales() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping headless pixel probes (no GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
        run_menubar_mode_and_tabular_stability_probe(&gpu, &mut renderer, scale);
        run_dock_symmetry_probe(&gpu, &mut renderer, scale);
        run_dock_fisheye_baseline_and_aspect_probe(&gpu, &mut renderer, scale);
        run_dock_autoshrink_and_drag_probes(&gpu, &mut renderer, scale);
        run_dock_p1_visual_probes(&gpu, &mut renderer, scale);
        run_dock_p2_visual_probes(&gpu, &mut renderer, scale);
        run_padded_panel_probes(&gpu, &mut renderer, scale);
    }
}
