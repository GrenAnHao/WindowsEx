//! Layer 2 Automated Gate: Headless GPU Quantitative Pixel-Probe Visual Verification.
//!
//! Renders MenuBar, Floating Dock (resting + cosine-bell fisheye), non-square aspect-ratio icons,
//! Popover Menu, Control Center, and Spotlight via Rune Headless GPU at `scale = 1.0` and
//! `scale = 2.0`, writes inspectable PNG artifacts, and asserts quantitative RGBA pixel probes:
//! 1. Dock capsule left/right end-cap symmetry (`|left_pad_px - right_pad_px| <= 1`).
//! 2. 1:1 non-square icon anti-distortion (`64x128` vertical & `128x64` horizontal circles: `|w - h| <= 1`).
//! 3. Flat running-dot bottom baseline under 1.48x fisheye magnification (`max_cy - min_cy <= 1.0 px`).
//! 4. Zero hard-clipped perimeter shadows on offscreen Popover/ControlCenter/Spotlight (`alpha == 0`).

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
    CONTROL_CENTER_WIDTH_DIP, ControlCenterState, DOCK_DRAG_OUT_ALPHA,
    DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_MIN_ICON_SIZE_DIP, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks,
    DockItemState, DockState, DownloadsStackItem, DownloadsStackViewState, MENUBAR_HEIGHT_DIP,
    MenuBarBackdropMode, MenuBarState, MenuBarTriggerKind, MenuConfirmFlashPhase,
    POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent, PopoverMenuItem, PopoverState,
    RecycleBinViewState, RgbaImage, SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks,
    SpotlightResultItem, SpotlightState, TrayIconViewItem, UiLocale, WindowFanCard,
    apps_launcher_view, build_apple_menu_items, compute_popover_size_dip, dock_view,
    menubar_poll, menubar_view, popover_view, spotlight_view,
};

fn save_png(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let dir = std::env::var("DOCK_P0_VISUAL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("windowsex-test-artifacts")
                .join("visual-baseline")
        });
    std::fs::create_dir_all(&dir).expect("create baseline_visuals dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("png header");
    png_writer.write_image_data(rgba).expect("png data");
}

fn make_solid_square_rgba(size: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buf = Vec::with_capacity((size * size * 4) as usize);
    for _ in 0..(size * size) {
        buf.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    buf
}

fn make_inset_square_rgba(size: u32, rgb: [u8; 3], inset_frac: f32) -> Vec<u8> {
    let mut buf = vec![0u8; (size * size * 4) as usize];
    let c = size as f32 * 0.5;
    let half = c * inset_frac;
    for y in 0..size {
        for x in 0..size {
            let dx = (x as f32 + 0.5 - c).abs();
            let dy = (y as f32 + 0.5 - c).abs();
            if dx <= half && dy <= half {
                let idx = ((y * size + x) * 4) as usize;
                buf[idx] = rgb[0];
                buf[idx + 1] = rgb[1];
                buf[idx + 2] = rgb[2];
                buf[idx + 3] = 255;
            }
        }
    }
    buf
}

/// Generates a non-square `width x height` transparent canvas containing an exact geometric circle
/// of radius `radius` at its center, painted in straight-alpha `rgb`.
fn make_nonsquare_circle_rgba(width: u32, height: u32, radius: f32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buf = vec![0u8; (width * height * 4) as usize];
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    for y in 0..height {
        for x in 0..width {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if (dx * dx + dy * dy).sqrt() <= radius {
                let idx = ((y * width + x) * 4) as usize;
                buf[idx] = rgb[0];
                buf[idx + 1] = rgb[1];
                buf[idx + 2] = rgb[2];
                buf[idx + 3] = 255;
            }
        }
    }
    buf
}

fn build_dock_items_for_probe() -> Vec<DockItemState> {
    let specs = [
        ("finder", "Finder", true, true, [0, 210, 255]),
        ("cursor", "Cursor", true, false, [90, 120, 220]),
        ("edge", "Edge", true, false, [80, 180, 200]),
        ("terminal", "Terminal", true, false, [60, 200, 120]),
        ("notes", "Notes", true, false, [230, 190, 80]),
    ];
    specs
        .into_iter()
        .map(|(id, title, running, active, rgb)| {
            let mut item = DockItemState::with_straight_rgba(
                id,
                title,
                96,
                96,
                make_solid_square_rgba(96, rgb),
            );
            item.is_pinned = true;
            item.is_running = running;
            item.is_active = active;
            item
        })
        .collect()
}

fn scale_pct_tag(scale: f32) -> u32 {
    (scale * 100.0).round() as u32
}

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

fn assert_perimeter_transparent(px: &[u8], w: u32, h: u32, label: &str) {
    let w = w as usize;
    let h = h as usize;
    for x in 0..w {
        let top_a = px[(x) * 4 + 3];
        let bot_a = px[((h - 1) * w + x) * 4 + 3];
        assert_eq!(top_a, 0, "{label}: top border x={x} has alpha={top_a}");
        assert_eq!(bot_a, 0, "{label}: bottom border x={x} has alpha={bot_a}");
    }
    for y in 0..h {
        let left_a = px[(y * w) * 4 + 3];
        let right_a = px[(y * w + (w - 1)) * 4 + 3];
        assert_eq!(left_a, 0, "{label}: left border y={y} has alpha={left_a}");
        assert_eq!(
            right_a, 0,
            "{label}: right border y={y} has alpha={right_a}"
        );
    }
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
        is_zh: true,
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
        is_zh: true,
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

#[test]
fn headless_gpu_liquid_glass_and_accessibility_visual_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping Liquid Glass visual QA (no GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let pct = scale_pct_tag(scale);

    // 1. Dock: Liquid Glass Clear vs Reduce Transparency matte fallback.
    let render_dock = |renderer: &mut Renderer, reduce_transparency: bool| -> (u32, u32, Vec<u8>) {
        let mut items = vec![DockItemState::new_apps_launcher(UiLocale::ZhCn)];
        items.extend(build_dock_items_for_probe());
        let dock_w = 960.0_f32;
        let mut st = DockState::new(
            items,
            DockCallbacks::default(),
            (dock_w, DOCK_WINDOW_HEIGHT_DIP),
        );
        st.set_pixel_scale(scale);
        st.set_reduce_transparency(reduce_transparency);
        st.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
        let mut rt = Runtime::new(
            st,
            dock_view,
            (dock_w, DOCK_WINDOW_HEIGHT_DIP),
            Env::new(true, scale),
        );
        rt.set_transparent(true);
        rt.frame(0.0);
        let (pw, ph) = (
            (dock_w * scale).round() as u32,
            (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
        );
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        assert_perimeter_transparent(
            &px,
            pw,
            ph,
            if reduce_transparency {
                "LiquidGlassDockReduced"
            } else {
                "LiquidGlassDockNormal"
            },
        );
        // Probe glass background alpha between top rim and first icon row (resting pill top band).
        let rest = rt.state.current_resting_bounds();
        let sx = ((rest.x + 12.0) * scale).round() as usize;
        let sy = ((rest.y + 5.0) * scale).round() as usize;
        let alpha = px[(sy * pw as usize + sx) * 4 + 3];
        if reduce_transparency {
            assert!(
                alpha >= 235,
                "Reduce Transparency Dock must be near-opaque (got alpha={alpha})"
            );
        } else {
            assert!(
                (45..=140).contains(&alpha),
                "Normal Clear Liquid Glass Dock must stay translucent (got alpha={alpha})"
            );
        }
        (pw, ph, px)
    };
    let (dw, dh, dock_norm) = render_dock(&mut renderer, false);
    save_png(&format!("lg_dock_normal_{pct}.png"), dw, dh, &dock_norm);
    let (dw, dh, dock_red) = render_dock(&mut renderer, true);
    save_png(&format!("lg_dock_reduced_{pct}.png"), dw, dh, &dock_red);

    // 2. Control Center: Regular Liquid Glass + top-lit Bento borders vs Reduce Transparency.
    let render_cc = |renderer: &mut Renderer, reduce_transparency: bool| -> (u32, u32, Vec<u8>) {
        let cc = ControlCenterState {
            locale: UiLocale::ZhCn,
            wifi_connected: true,
            wifi_ssid: Some("Studio-5G".into()),
            dock_auto_hide: true,
            desktop_icons_visible: true,
            volume_percent: 68,
            brightness_percent: Some(82),
            media_title: Some("Liquid Glass".into()),
            media_artist: Some("Tahoe Ambient".into()),
            media_is_playing: true,
            cpu_percent: 24,
            memory_percent: 48,
            ..Default::default()
        };
        let content = PopoverContent::ControlCenter(cc);
        let mut st = PopoverState::new(content.clone(), PopoverCallbacks::default());
        st.set_locale(UiLocale::ZhCn);
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.set_reduce_transparency(reduce_transparency);
        st.open(content);
        st.snap_open_settled();
        let (cw, ch) = st.window_size_dip();
        let mut rt = Runtime::new(st, popover_view, (cw, ch), Env::new(true, scale));
        rt.set_transparent(true);
        rt.frame(0.0);
        let (pw, ph) = ((cw * scale).round() as u32, (ch * scale).round() as u32);
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        assert_perimeter_transparent(
            &px,
            pw,
            ph,
            if reduce_transparency {
                "LiquidGlassCCReduced"
            } else {
                "LiquidGlassCCNormal"
            },
        );
        // Sample card interior top padding band past the 18 DIP rounded corner arc.
        let sx = ((POPOVER_SHADOW_MARGIN_DIP + 24.0) * scale).round() as usize;
        let sy = ((POPOVER_SHADOW_MARGIN_DIP + 5.0) * scale).round() as usize;
        let alpha = px[(sy * pw as usize + sx) * 4 + 3];
        if reduce_transparency {
            assert!(
                alpha >= 240,
                "Reduce Transparency Control Center must be near-opaque (got alpha={alpha})"
            );
        } else {
            assert!(
                (110..=210).contains(&alpha),
                "Normal Regular Liquid Glass Control Center must stay translucent (got alpha={alpha})"
            );
        }
        (pw, ph, px)
    };
    let (cw, ch, cc_norm) = render_cc(&mut renderer, false);
    save_png(&format!("lg_cc_normal_{pct}.png"), cw, ch, &cc_norm);
    let (cw, ch, cc_red) = render_cc(&mut renderer, true);
    save_png(&format!("lg_cc_reduced_{pct}.png"), cw, ch, &cc_red);

    // 3. Apps Launcher: Regular Liquid Glass + ScrollFade::feather(18.0) vs Reduce Transparency.
    let render_apps = |renderer: &mut Renderer, reduce_transparency: bool| -> (u32, u32, Vec<u8>) {
        let catalog: Vec<AppsLauncherItem> = (0..24)
            .map(|i| {
                AppsLauncherItem::new(
                    format!("app-{i}"),
                    format!("应用 {i}"),
                    AppsLauncherCategory::Productivity,
                )
                .with_pinned(i < 4)
            })
            .collect();
        let recents: Vec<AppsLauncherItem> = catalog.iter().take(5).cloned().collect();
        let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
        st.set_locale(UiLocale::ZhCn);
        st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
        st.set_reduce_transparency(reduce_transparency);
        st.set_all_apps(catalog);
        st.set_recent_apps(recents);
        st.snap_open_settled();
        let (aw, ah) = st.window_size_dip();
        let mut rt = Runtime::new(st, apps_launcher_view, (aw, ah), Env::new(true, scale));
        rt.set_transparent(true);
        rt.frame(0.0);
        // Scroll 48 DIP down (settled over smooth-scroll frames) so BOTH row 0 enters the top
        // 18 DIP ScrollFade::feather zone and row 3 enters the bottom 18 DIP feather zone.
        rt.wheel(aw * 0.5, ah * 0.65, -48.0);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let (pw, ph) = ((aw * scale).round() as u32, (ah * scale).round() as u32);
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        assert_perimeter_transparent(
            &px,
            pw,
            ph,
            if reduce_transparency {
                "LiquidGlassAppsReduced"
            } else {
                "LiquidGlassAppsNormal"
            },
        );
        (pw, ph, px)
    };
    let (aw, ah, apps_norm) = render_apps(&mut renderer, false);
    save_png(&format!("lg_apps_normal_{pct}.png"), aw, ah, &apps_norm);
    let (aw, ah, apps_red) = render_apps(&mut renderer, true);
    save_png(&format!("lg_apps_reduced_{pct}.png"), aw, ah, &apps_red);

    // 4. MenuBar: TahoeTransparent over Dark Wallpaper, Light Wallpaper (adaptive dark ink),
    //    and Reduce Transparency solid bar.
    fn menubar_dark_wp_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
        el().w_full()
            .h_full()
            .linear_gradient(
                1.2,
                [
                    (0.0, srgb_rgba(20, 30, 62, 1.0)),
                    (1.0, srgb_rgba(140, 58, 96, 1.0)),
                ],
            )
            .child(menubar_view(s, cx))
    }
    fn menubar_light_wp_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
        el().w_full()
            .h_full()
            .linear_gradient(
                1.2,
                [
                    (0.0, srgb_rgba(236, 242, 250, 1.0)),
                    (1.0, srgb_rgba(195, 220, 245, 1.0)),
                ],
            )
            .child(menubar_view(s, cx))
    }

    let render_menubar_case = |renderer: &mut Renderer,
                               view: fn(&MenuBarState, &mut Cx<MenuBarState>) -> El,
                               light_wp: bool,
                               reduce_transparency: bool,
                               active_trigger: Option<MenuBarTriggerKind>|
     -> (u32, u32, Vec<u8>) {
        let bar_st = MenuBarState {
            active_app_name: "Finder".into(),
            active_window_title: "Liquid Glass Spec".into(),
            active_trigger,
            tray_items: vec![TrayIconViewItem::with_straight_rgba(
                "wx",
                "WeChat",
                64,
                64,
                make_solid_square_rgba(64, [60, 210, 90]),
            )],
            volume_percent: 72,
            memory_percent: 44,
            clock_text: "11月29日 周日 03:20".into(),
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            light_wallpaper_top: light_wp,
            reduce_transparency,
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let mut rt = Runtime::new(
            bar_st,
            view,
            (1280.0, MENUBAR_HEIGHT_DIP),
            Env::new(true, scale),
        );
        rt.frame(0.0);
        let (pw, ph) = (
            (1280.0 * scale).round() as u32,
            (MENUBAR_HEIGHT_DIP * scale).round() as u32,
        );
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        (pw, ph, target.read(&gpu.device))
    };

    let (mw, mh, mb_dark) = render_menubar_case(
        &mut renderer,
        menubar_dark_wp_view,
        false,
        false,
        Some(MenuBarTriggerKind::AppleMenu),
    );
    save_png(&format!("lg_menubar_dark_wp_{pct}.png"), mw, mh, &mb_dark);

    let (mw, mh, mb_light) = render_menubar_case(
        &mut renderer,
        menubar_light_wp_view,
        true,
        false,
        Some(MenuBarTriggerKind::WindowMenu),
    );
    save_png(&format!("lg_menubar_light_wp_{pct}.png"), mw, mh, &mb_light);

    let (mw, mh, mb_red) = render_menubar_case(
        &mut renderer,
        menubar_light_wp_view,
        true,
        true,
        Some(MenuBarTriggerKind::ControlCenter),
    );
    save_png(&format!("lg_menubar_reduced_{pct}.png"), mw, mh, &mb_red);
}

#[test]
fn headless_gpu_wwdc25_fine_polish_visual_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping WWDC25 fine-polish visual QA (no GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let pct = scale_pct_tag(scale);

    // 1. Control Center: interactive glass press swell + internal energize (Normal & Reduce Transparency).
    let run_cc_press_case =
        |renderer: &mut Renderer, reduce_transparency: bool, reduce_motion: bool| {
            let cc = ControlCenterState {
                locale: UiLocale::ZhCn,
                wifi_connected: true,
                wifi_ssid: Some("Studio-5G".into()),
                dock_auto_hide: true,
                desktop_icons_visible: true,
                volume_percent: 68,
                brightness_percent: Some(82),
                media_title: Some("Liquid Glass".into()),
                media_artist: Some("Tahoe Ambient".into()),
                media_is_playing: true,
                cpu_percent: 24,
                memory_percent: 48,
                reduce_motion,
                ..Default::default()
            };
            let content = PopoverContent::ControlCenter(cc);
            let mut st = PopoverState::new(content.clone(), PopoverCallbacks::default());
            st.set_locale(UiLocale::ZhCn);
            st.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
            st.set_reduce_transparency(reduce_transparency);
            st.set_reduce_motion(reduce_motion);
            st.open(content);
            st.snap_open_settled();
            let (cw, ch) = st.window_size_dip();
            let mut rt = Runtime::new(st, popover_view, (cw, ch), Env::new(true, scale));
            rt.set_transparent(true);
            rt.frame(0.0);

            let (pw, ph) = ((cw * scale).round() as u32, (ch * scale).round() as u32);
            let target = Offscreen::new(&gpu.device, pw, ph);

            let mean_card_rgb = |px: &[u8], rect_dip: [f32; 4]| -> f32 {
                let x0 = ((rect_dip[0] + rect_dip[2] * 0.45) * scale).round() as u32;
                let x1 = ((rect_dip[0] + rect_dip[2] * 0.90) * scale).round() as u32;
                let y0 = ((rect_dip[1] + 5.0) * scale).round() as u32;
                let y1 = ((rect_dip[1] + rect_dip[3] - 5.0) * scale).round() as u32;
                let mut sum = 0.0_f64;
                let mut count = 0usize;
                for y in y0.min(ph - 1)..=y1.min(ph - 1) {
                    for x in x0.min(pw - 1)..=x1.min(pw - 1) {
                        let i = ((y * pw + x) * 4) as usize;
                        sum += f64::from(px[i]) + f64::from(px[i + 1]) + f64::from(px[i + 2]);
                        count += 3;
                    }
                }
                (sum / count.max(1) as f64) as f32
            };

            let toggle_rect = rt.presented("cc-toggle-autohide").expect("autohide rect").0;
            let (tx, ty) = rt.find("cc-toggle-autohide").expect("autohide hit");

            if !reduce_transparency {
                macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
                let rest_px = target.read(&gpu.device);
                assert_perimeter_transparent(&rest_px, pw, ph, "PolishCCRestNormal");
                save_png(&format!("polish_cc_rest_normal_{pct}.png"), pw, ph, &rest_px);
                let rest_rgb = mean_card_rgb(&rest_px, toggle_rect);

                rt.pointer_move(tx, ty);
                rt.pointer_down(tx, ty);
                for _ in 0..10 {
                    rt.frame(1.0 / 60.0);
                }
                macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
                let press_px = target.read(&gpu.device);
                assert_perimeter_transparent(&press_px, pw, ph, "PolishCCPressNormal");
                save_png(
                    &format!("polish_cc_press_energize_normal_{pct}.png"),
                    pw,
                    ph,
                    &press_px,
                );
                let press_rgb = mean_card_rgb(&press_px, toggle_rect);
                assert!(
                    press_rgb > rest_rgb + 2.0,
                    "CC Bento press-energize interior brightness ({press_rgb}) must exceed rest ({rest_rgb})"
                );
            } else {
                rt.pointer_move(tx, ty);
                rt.pointer_down(tx, ty);
                for _ in 0..10 {
                    rt.frame(1.0 / 60.0);
                }
                macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
                let red_px = target.read(&gpu.device);
                assert_perimeter_transparent(&red_px, pw, ph, "PolishCCPressReduced");
                save_png(
                    &format!("polish_cc_press_energize_reduced_{pct}.png"),
                    pw,
                    ph,
                    &red_px,
                );
                let sx = ((POPOVER_SHADOW_MARGIN_DIP + 24.0) * scale).round() as usize;
                let sy = ((POPOVER_SHADOW_MARGIN_DIP + 5.0) * scale).round() as usize;
                let alpha = red_px[(sy * pw as usize + sx) * 4 + 3];
                assert!(
                    alpha >= 240,
                    "Reduce Transparency CC must remain near-opaque on press (alpha={alpha})"
                );
            }
        };
    run_cc_press_case(&mut renderer, false, false);
    run_cc_press_case(&mut renderer, true, true);

    // 2. Popover confirm-flash mid-fadeout (`t = 5.150`, 60ms into 100ms fadeout):
    //    inner text cleared (`content_opacity == 0.0`) while glass shell lingers at ~40%.
    {
        const WP_PAD: f32 = 24.0;
        let menu_content = PopoverContent::Menu {
            title: None,
            items: build_apple_menu_items(UiLocale::ZhCn, true),
        };
        let mut st = PopoverState::new(menu_content, PopoverCallbacks::default());
        st.snap_open_settled();
        let (mw, mh) = st.card_size_dip();
        let (ww, wh) = (mw + WP_PAD * 2.0, mh + WP_PAD * 2.0);
        fn menu_dark_wp_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            let (cw, ch) = s.size_dip();
            el().w_full()
                .h_full()
                .linear_gradient(
                    1.2,
                    [
                        (0.0, srgb_rgba(20, 30, 62, 1.0)),
                        (1.0, srgb_rgba(140, 58, 96, 1.0)),
                    ],
                )
                .child(
                    el().absolute(WP_PAD, WP_PAD)
                        .size(cw, ch)
                        .child(popover_view(s, cx)),
                )
        }
        let mut rt = Runtime::new(st, menu_dark_wp_view, (ww, wh), Env::new(true, scale));
        rt.frame(0.0);
        let (pw, ph) = ((ww * scale).round() as u32, (wh * scale).round() as u32);
        let target = Offscreen::new(&gpu.device, pw, ph);

        let max_menu_row_channel = |px: &[u8]| -> u8 {
            let x0 = ((WP_PAD + 28.0) * scale).round() as u32;
            let x1 = ((WP_PAD + mw - 24.0) * scale).round() as u32;
            let y0 = ((WP_PAD + 10.0) * scale).round() as u32;
            let y1 = ((WP_PAD + mh - 10.0) * scale).round() as u32;
            let mut max_c = 0u8;
            for y in y0.min(ph - 1)..=y1.min(ph - 1) {
                for x in x0.min(pw - 1)..=x1.min(pw - 1) {
                    let i = ((y * pw + x) * 4) as usize;
                    max_c = max_c.max(px[i]).max(px[i + 1]).max(px[i + 2]);
                }
            }
            max_c
        };

        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let full_px = target.read(&gpu.device);
        let full_peak = max_menu_row_channel(&full_px);
        assert!(full_peak >= 200, "full-open menu should show crisp bright text (peak={full_peak})");

        rt.update(|s, _| {
            s.begin_menu_confirm_flash("shell:about");
            assert!(s.advance_confirm_flash(5.000));
            assert!(s.advance_confirm_flash(5.150));
            assert_eq!(
                s.active_confirm_flash(),
                Some(("shell:about", MenuConfirmFlashPhase::FadeOut))
            );
        });
        rt.frame(1.0 / 60.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let mid_px = target.read(&gpu.device);
        save_png(
            &format!("polish_popover_confirm_mid_fadeout_{pct}.png"),
            pw,
            ph,
            &mid_px,
        );
        let fade_peak = max_menu_row_channel(&mid_px);
        assert!(
            fade_peak + 45 < full_peak,
            "mid-fadeout menu must clear bright text ahead of glass shell (fade_peak={fade_peak}, full_peak={full_peak})"
        );
    }

    // 3. MenuBar adaptive wallpaper polarity smooth transition (`t0 -> t50 -> t100`).
    {
        fn menubar_bright_wp_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
            el().w_full()
                .h_full()
                .linear_gradient(
                    1.2,
                    [
                        (0.0, srgb_rgba(236, 242, 250, 1.0)),
                        (1.0, srgb_rgba(195, 220, 245, 1.0)),
                    ],
                )
                .child(menubar_view(s, cx))
        }
        let bar_st = MenuBarState {
            active_app_name: "Finder".into(),
            active_window_title: "Liquid Glass Spec".into(),
            tray_items: vec![TrayIconViewItem::with_straight_rgba(
                "wx",
                "WeChat",
                64,
                64,
                make_solid_square_rgba(64, [60, 210, 90]),
            )],
            volume_percent: 72,
            memory_percent: 44,
            clock_text: "11月29日 周日 04:20".into(),
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            light_wallpaper_top: false,
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let mut rt = Runtime::new(
            bar_st,
            menubar_bright_wp_view,
            (1280.0, MENUBAR_HEIGHT_DIP),
            Env::new(true, scale),
        );
        rt.poll = Some(menubar_poll);
        rt.frame(0.0);
        let (pw, ph) = (
            (1280.0 * scale).round() as u32,
            (MENUBAR_HEIGHT_DIP * scale).round() as u32,
        );
        let target = Offscreen::new(&gpu.device, pw, ph);

        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        save_png(
            &format!("polish_menubar_polarity_t0_{pct}.png"),
            pw,
            ph,
            &target.read(&gpu.device),
        );

        rt.update(|s, tx| {
            assert!(s.update_wallpaper_top_contrast_for_luma(0.85));
            assert!(s.polarity_animating());
            tx.wake_after(std::time::Duration::ZERO);
        });
        for _ in 0..7 {
            rt.frame(1.0 / 60.0);
        }
        let mid_blend = rt.state.effective_light_wallpaper_blend();
        assert!(
            (0.20..=0.80).contains(&mid_blend),
            "mid-transition polarity blend expected in 0.20..=0.80, got {mid_blend}"
        );
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let t50_px = target.read(&gpu.device);
        save_png(
            &format!("polish_menubar_polarity_t50_{pct}.png"),
            pw,
            ph,
            &t50_px,
        );
        // Verify all `primary` foreground elements (`menubar-app-name` vs `menubar-clock-text`)
        // interpolate in single-spring lockstep without Rune implicit double-spring lag.
        let min_luma_in_key = |key: &str| -> u8 {
            let r = rt.presented(key).expect(key).0;
            let x0 = (r[0] * scale).floor() as u32;
            let x1 = ((r[0] + r[2]) * scale).ceil() as u32;
            let y0 = (r[1] * scale).floor() as u32;
            let y1 = ((r[1] + r[3]) * scale).ceil() as u32;
            let mut min_c = 255u8;
            for y in y0.min(ph - 1)..=y1.min(ph - 1) {
                for x in x0.min(pw - 1)..=x1.min(pw - 1) {
                    let i = ((y * pw + x) * 4) as usize;
                    let c = ((u16::from(t50_px[i])
                        + u16::from(t50_px[i + 1])
                        + u16::from(t50_px[i + 2]))
                        / 3) as u8;
                    min_c = min_c.min(c);
                }
            }
            min_c
        };
        let app_min = i32::from(min_luma_in_key("menubar-app-name"));
        let clock_min = i32::from(min_luma_in_key("menubar-clock-text"));
        assert!(
            (app_min - clock_min).abs() <= 16,
            "MenuBar primary text elements diverged at t50 (app_min={app_min}, clock_min={clock_min})"
        );

        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.effective_light_wallpaper_blend(), 1.0);
        assert!(!rt.state.polarity_animating());
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        save_png(
            &format!("polish_menubar_polarity_t100_{pct}.png"),
            pw,
            ph,
            &target.read(&gpu.device),
        );
    }

    // 4. Dock icon press swell (`1.04x`) keeps every running dot locked to flat horizontal baseline.
    {
        let mut items = vec![DockItemState::new_apps_launcher(UiLocale::ZhCn)];
        items.extend(build_dock_items_for_probe());
        let dock_w = 960.0_f32;
        let mut st = DockState::new(
            items,
            DockCallbacks::default(),
            (dock_w, DOCK_WINDOW_HEIGHT_DIP),
        );
        st.set_pixel_scale(scale);
        st.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
        let mut rt = Runtime::new(
            st,
            dock_view,
            (dock_w, DOCK_WINDOW_HEIGHT_DIP),
            Env::new(true, scale),
        );
        rt.set_transparent(true);
        rt.frame(0.0);

        let (pw, ph) = (
            (dock_w * scale).round() as u32,
            (DOCK_WINDOW_HEIGHT_DIP * scale).round() as u32,
        );
        let target = Offscreen::new(&gpu.device, pw, ph);

        let measure_dot_centroids = |rt: &Runtime<DockState>, px: &[u8]| -> Vec<(String, f64)> {
            ["finder", "cursor", "edge", "terminal", "notes"]
                .into_iter()
                .map(|id| {
                    let dot_key = format!("dock-dot-{id}");
                    let r = rt.presented(&dot_key).expect("dot rect").0;
                    let x0 = ((r[0] - 1.5).max(0.0) * scale).floor() as u32;
                    let x1 = ((r[0] + r[2] + 1.5) * scale).ceil() as u32;
                    let y0 = ((r[1] - 1.0).max(0.0) * scale).floor() as u32;
                    let y1 = ((r[1] + r[3] + 1.5) * scale).ceil() as u32;
                    let mut sum_a = 0.0_f64;
                    let mut sum_ya = 0.0_f64;
                    for y in y0.min(ph - 1)..=y1.min(ph - 1) {
                        for x in x0.min(pw - 1)..=x1.min(pw - 1) {
                            let a = f64::from(px[((y * pw + x) * 4 + 3) as usize]);
                            sum_a += a;
                            sum_ya += f64::from(y) * a;
                        }
                    }
                    assert!(sum_a > 10.0, "{dot_key} missing from framebuffer");
                    (id.to_string(), sum_ya / sum_a)
                })
                .collect()
        };

        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let rest_px = target.read(&gpu.device);
        let rest_dots = measure_dot_centroids(&rt, &rest_px);

        let (ex, ey) = rt.find("dock-btn-edge").expect("edge btn");
        rt.pointer_move(ex, ey);
        rt.pointer_down(ex, ey);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let press_px = target.read(&gpu.device);
        assert_perimeter_transparent(&press_px, pw, ph, "PolishDockPressSwell");
        save_png(
            &format!("polish_dock_press_swell_baseline_{pct}.png"),
            pw,
            ph,
            &press_px,
        );

        let press_dots = measure_dot_centroids(&rt, &press_px);
        let min_cy = press_dots.iter().map(|(_, y)| *y).fold(f64::INFINITY, f64::min);
        let max_cy = press_dots
            .iter()
            .map(|(_, y)| *y)
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max_cy - min_cy <= 1.0,
            "running dots drifted off flat baseline under press swell: {press_dots:?}"
        );
        for ((_, ry), (id, py)) in rest_dots.iter().zip(press_dots.iter()) {
            assert!(
                (*py - *ry).abs() <= 1.0,
                "dot {id} shifted vertically on press: rest={ry:.3}, pressed={py:.3}"
            );
        }
    }
}

#[test]
fn headless_gpu_popup_soft_shadow_visual_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping popup soft-shadow visual QA (no GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let margin = POPOVER_SHADOW_MARGIN_DIP;

    let sample_a = |px: &[u8], pw: u32, ph: u32, x_dip: f32, y_dip: f32| -> u8 {
        let x = (x_dip * scale).round().clamp(0.0, (pw - 1) as f32) as usize;
        let y = (y_dip * scale).round().clamp(0.0, (ph - 1) as f32) as usize;
        px[(y * pw as usize + x) * 4 + 3]
    };

    let assert_soft_decay = |px: &[u8], pw: u32, ph: u32, card_w: f32, card_h: f32, label: &str| {
        assert_perimeter_transparent(px, pw, ph, label);

        let mid_x = margin + card_w * 0.5;
        let mid_y = margin + card_h * 0.5;

        // Left & right symmetric smooth decay well before `clip_fade` begins (`~23 DIP`).
        let l2 = sample_a(px, pw, ph, margin - 2.0, mid_y);
        let l10 = sample_a(px, pw, ph, margin - 10.0, mid_y);
        let l22 = sample_a(px, pw, ph, margin - 22.0, mid_y);
        assert!(
            l2 > l10 && l10 > l22 && l22 <= 10,
            "{label}: left shadow must decay smoothly without a ring: d2={l2}, d10={l10}, d22={l22}"
        );

        let rx = margin + card_w;
        let r2 = sample_a(px, pw, ph, rx + 2.0, mid_y);
        let r10 = sample_a(px, pw, ph, rx + 10.0, mid_y);
        let r22 = sample_a(px, pw, ph, rx + 22.0, mid_y);
        assert!(
            r2 > r10 && r10 > r22 && r22 <= 10,
            "{label}: right shadow must decay smoothly without a ring: d2={r2}, d10={r10}, d22={r22}"
        );

        // Top edge stays whisper-light (no dark smear above top edge on white windows).
        let t6 = sample_a(px, pw, ph, mid_x, margin - 6.0);
        let t8 = sample_a(px, pw, ph, mid_x, margin - 8.0);
        let t18 = sample_a(px, pw, ph, mid_x, margin - 18.0);
        assert!(
            t8 <= 14 && t18 <= 4,
            "{label}: top shadow smear too heavy: d8={t8}, d18={t18}"
        );

        // Bottom edge is smoothly downward-weighted and heavier than the top edge.
        let by = margin + card_h;
        let b2 = sample_a(px, pw, ph, mid_x, by + 2.0);
        let b6 = sample_a(px, pw, ph, mid_x, by + 6.0);
        let b12 = sample_a(px, pw, ph, mid_x, by + 12.0);
        let b24 = sample_a(px, pw, ph, mid_x, by + 24.0);
        assert!(
            b2 > b12 && b12 > b24 && b6 > t6,
            "{label}: bottom shadow must weight down and fade smoothly: b2={b2}, b6={b6}, b12={b12}, b24={b24}, t6={t6}"
        );
    };

    // Helper: render transparent offscreen (for alpha probes) + white/split-backdrop preview PNGs.
    let render_popover_case = |renderer: &mut Renderer,
                               content: PopoverContent,
                               label: &str,
                               white_png: &str,
                               split_png: Option<&str>| {
        let mut st_t = PopoverState::new(content.clone(), PopoverCallbacks::default());
        st_t.set_locale(UiLocale::ZhCn);
        st_t.set_shadow_margin_dip(margin);
        st_t.open(content.clone());
        st_t.snap_open_settled();
        let (cw, ch) = st_t.card_size_dip();
        let (ww, wh) = st_t.window_size_dip();
        let (pw, ph) = ((ww * scale).round() as u32, (wh * scale).round() as u32);

        let mut rt_t = Runtime::new(st_t, popover_view, (ww, wh), Env::new(true, scale));
        rt_t.set_transparent(true);
        rt_t.frame(0.0);
        let target_t = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target_t, &mut rt_t);
        let px_t = target_t.read(&gpu.device);
        assert_soft_decay(&px_t, pw, ph, cw, ch, label);

        let mut st_w = PopoverState::new(content.clone(), PopoverCallbacks::default());
        st_w.set_locale(UiLocale::ZhCn);
        st_w.set_shadow_margin_dip(margin);
        st_w.open(content.clone());
        st_w.snap_open_settled();
        let white_view = |s: &PopoverState, cx: &mut Cx<PopoverState>| {
            el().w_full()
                .h_full()
                .fill(srgb_rgba(248, 247, 244, 1.0))
                .child(popover_view(s, cx))
        };
        let mut rt_w = Runtime::new(st_w, white_view, (ww, wh), Env::new(true, scale));
        rt_w.set_transparent(false);
        rt_w.frame(0.0);
        let target_w = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target_w, &mut rt_w);
        let px_w = target_w.read(&gpu.device);
        save_png(white_png, pw, ph, &px_w);

        if let Some(split_name) = split_png {
            let mut st_s = PopoverState::new(content.clone(), PopoverCallbacks::default());
            st_s.set_locale(UiLocale::ZhCn);
            st_s.set_shadow_margin_dip(margin);
            st_s.open(content);
            st_s.snap_open_settled();
            let split_view = |s: &PopoverState, cx: &mut Cx<PopoverState>| {
                el().w_full()
                    .h_full()
                    .child(
                        rune::col()
                            .absolute(0.0, 0.0)
                            .w_full()
                            .h_full()
                            .child(el().w_full().h(120.0).fill(srgb_rgba(247, 244, 236, 1.0)))
                            .child(el().w_full().grow(1.0).fill(srgb_rgba(22, 32, 42, 1.0))),
                    )
                    .child(popover_view(s, cx))
            };
            let mut rt_s = Runtime::new(st_s, split_view, (ww, wh), Env::new(true, scale));
            rt_s.set_transparent(false);
            rt_s.frame(0.0);
            let target_s = Offscreen::new(&gpu.device, pw, ph);
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target_s, &mut rt_s);
            let px_s = target_s.read(&gpu.device);
            save_png(split_name, pw, ph, &px_s);
        }
    };

    // 1. File Explorer-style Dock Context Menu on pure white & split white/dark desktop.
    let explorer_menu = PopoverContent::Menu {
        title: Some("File Explorer".into()),
        items: vec![
            PopoverMenuItem::action("hdr", "打开窗口").enabled(false),
            PopoverMenuItem::action("w1", "docs - 文件资源管理器"),
            PopoverMenuItem::action("w2", "scratch - 文件资源管理器"),
            PopoverMenuItem::action("w3", "安装MACOSVM - 文件资源管理器"),
            PopoverMenuItem::Separator,
            PopoverMenuItem::action("new", "新建窗口"),
            PopoverMenuItem::action("unpin", "从程序坞中移除"),
            PopoverMenuItem::action("show", "在文件资源管理器中显示"),
            PopoverMenuItem::Separator,
            PopoverMenuItem::action("icon", "更改图标..."),
            PopoverMenuItem::Separator,
            PopoverMenuItem::action("hide", "隐藏其他"),
            PopoverMenuItem::action("close", "关闭全部窗口"),
            PopoverMenuItem::action("quit", "强制退出").destructive(true),
        ],
    };
    render_popover_case(
        &mut renderer,
        explorer_menu,
        "SoftShadowMenu",
        "shadow_menu_on_white_150.png",
        Some("shadow_menu_on_split_150.png"),
    );

    // 2. Control Center Panel on pure white.
    let cc_content = PopoverContent::ControlCenter(ControlCenterState {
        locale: UiLocale::ZhCn,
        wifi_connected: true,
        wifi_ssid: Some("Studio-5G".into()),
        dock_auto_hide: true,
        desktop_icons_visible: true,
        volume_percent: 68,
        brightness_percent: Some(82),
        media_title: Some("Liquid Glass".into()),
        media_artist: Some("Tahoe Ambient".into()),
        media_is_playing: true,
        cpu_percent: 24,
        memory_percent: 48,
        ..Default::default()
    });
    render_popover_case(
        &mut renderer,
        cc_content,
        "SoftShadowCC",
        "shadow_cc_on_white_150.png",
        None,
    );

    // 3. Volume HUD on pure white.
    let hud_content = PopoverContent::VolumeHud {
        level: 68,
        muted: false,
        locale: UiLocale::ZhCn,
    };
    render_popover_case(
        &mut renderer,
        hud_content,
        "SoftShadowVolumeHUD",
        "shadow_volume_hud_on_white_150.png",
        None,
    );

    // 4. Spotlight with live shadow margin on pure white.
    let build_spotlight = || {
        let mut st = SpotlightState::new(SpotlightCallbacks::default());
        st.set_locale(UiLocale::ZhCn);
        st.set_shadow_margin_dip(margin);
        st.set_query("24 * 24");
        st.set_results(
            vec![
                SpotlightResultItem::new("wx", "微信", "应用程序"),
                SpotlightResultItem::new("calc", "计算器", "应用程序"),
            ],
            Some("576".to_string()),
        );
        st.snap_open_settled();
        st
    };
    let sp_t = build_spotlight();
    let (sp_cw, sp_ch) = sp_t.card_size_dip();
    let (sp_ww, sp_wh) = sp_t.window_size_dip();
    let (sp_pw, sp_ph) = ((sp_ww * scale).round() as u32, (sp_wh * scale).round() as u32);
    let mut sp_rt_t = Runtime::new(sp_t, spotlight_view, (sp_ww, sp_wh), Env::new(true, scale));
    sp_rt_t.set_transparent(true);
    sp_rt_t.frame(0.0);
    let sp_target_t = Offscreen::new(&gpu.device, sp_pw, sp_ph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &sp_target_t, &mut sp_rt_t);
    let sp_px_t = sp_target_t.read(&gpu.device);
    assert_soft_decay(&sp_px_t, sp_pw, sp_ph, sp_cw, sp_ch, "SoftShadowSpotlight");

    let sp_white_view = |s: &SpotlightState, cx: &mut Cx<SpotlightState>| {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(248, 247, 244, 1.0))
            .child(spotlight_view(s, cx))
    };
    let mut sp_rt_w = Runtime::new(
        build_spotlight(),
        sp_white_view,
        (sp_ww, sp_wh),
        Env::new(true, scale),
    );
    sp_rt_w.set_transparent(false);
    sp_rt_w.frame(0.0);
    let sp_target_w = Offscreen::new(&gpu.device, sp_pw, sp_ph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &sp_target_w, &mut sp_rt_w);
    let sp_px_w = sp_target_w.read(&gpu.device);
    save_png("shadow_spotlight_on_white_150.png", sp_pw, sp_ph, &sp_px_w);

    // 5. Apps Launcher on pure white.
    let build_apps = || {
        let catalog: Vec<AppsLauncherItem> = (0..12)
            .map(|i| {
                AppsLauncherItem::new(
                    format!("app-{i}"),
                    format!("应用 {i}"),
                    AppsLauncherCategory::Productivity,
                )
                .with_pinned(i < 4)
            })
            .collect();
        let recents: Vec<AppsLauncherItem> = catalog.iter().take(4).cloned().collect();
        let mut st = AppsLauncherState::new(AppsLauncherCallbacks::default());
        st.set_locale(UiLocale::ZhCn);
        st.set_shadow_margin_dip(margin);
        st.set_all_apps(catalog);
        st.set_recent_apps(recents);
        st.snap_open_settled();
        st
    };
    let al_t = build_apps();
    let (al_cw, al_ch) = al_t.card_size_dip();
    let (al_ww, al_wh) = al_t.window_size_dip();
    let (al_pw, al_ph) = ((al_ww * scale).round() as u32, (al_wh * scale).round() as u32);
    let mut al_rt_t = Runtime::new(al_t, apps_launcher_view, (al_ww, al_wh), Env::new(true, scale));
    al_rt_t.set_transparent(true);
    al_rt_t.frame(0.0);
    let al_target_t = Offscreen::new(&gpu.device, al_pw, al_ph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &al_target_t, &mut al_rt_t);
    let al_px_t = al_target_t.read(&gpu.device);
    assert_soft_decay(&al_px_t, al_pw, al_ph, al_cw, al_ch, "SoftShadowAppsLauncher");

    let al_white_view = |s: &AppsLauncherState, cx: &mut Cx<AppsLauncherState>| {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(248, 247, 244, 1.0))
            .child(apps_launcher_view(s, cx))
    };
    let mut al_rt_w = Runtime::new(
        build_apps(),
        al_white_view,
        (al_ww, al_wh),
        Env::new(true, scale),
    );
    al_rt_w.set_transparent(false);
    al_rt_w.frame(0.0);
    let al_target_w = Offscreen::new(&gpu.device, al_pw, al_ph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &al_target_w, &mut al_rt_w);
    let al_px_w = al_target_w.read(&gpu.device);
    save_png("shadow_apps_launcher_on_white_150.png", al_pw, al_ph, &al_px_w);
}

/// Dedicated Batch 6 macOS 27 visual QA test covering:
/// 1. System Menu `#0069F9` `Hover + Key` + white ink + bold section header + fixed keycap grid
/// 2. Control Center active Volume drag `MagnifyLens` refractive capsule over bright/dark backdrop
/// 3. Dock symmetric `(0, ±2.5)` clear-coat + translucent `#404040 LINEAR_DODGE` divider on dark & white
/// 4. Light-mode Spotlight (`#0088FF` caret, `MacIcon::SEARCH`, trailing `MacIcon::XMARK_CIRCLE_FILL`)
#[test]
fn headless_gpu_batch6_macos27_sync_visual_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping Batch 6 visual QA (no GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let margin = POPOVER_SHADOW_MARGIN_DIP;

    // 1. System Menu with `#0069F9` Hover + Key + white ink + bold header + keycap grid (`⇧⌘V`, `Alt+F4`).
    let menu = PopoverContent::Menu {
        title: Some("Edit".into()),
        items: vec![
            PopoverMenuItem::Header("Clipboard".into()),
            PopoverMenuItem::action("copy", "Copy").shortcut("⌘C").checked(true),
            PopoverMenuItem::action("paste", "Paste and Match Style").shortcut("⇧⌘V"),
            PopoverMenuItem::Separator,
            PopoverMenuItem::action("close", "Close Window").shortcut("Alt+F4"),
            PopoverMenuItem::action("quit", "Force Quit").destructive(true),
        ],
    };
    let mut m_st = PopoverState::new(menu.clone(), PopoverCallbacks::default());
    m_st.set_shadow_margin_dip(margin);
    m_st.open(menu);
    m_st.snap_open_settled();
    m_st.hovered_menu_index = Some(2); // "Paste and Match Style" in #0069F9 Hover + Key!
    let (mw, mh) = m_st.window_size_dip();
    let (mpw, mph) = ((mw * scale).round() as u32, (mh * scale).round() as u32);
    let menu_white_view = |s: &PopoverState, cx: &mut Cx<PopoverState>| {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(248, 247, 244, 1.0))
            .child(popover_view(s, cx))
    };
    let mut m_rt = Runtime::new(m_st, menu_white_view, (mw, mh), Env::new(true, scale));
    m_rt.set_transparent(false);
    m_rt.frame(0.0);
    let m_target = Offscreen::new(&gpu.device, mpw, mph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &m_target, &mut m_rt);
    let m_px = m_target.read(&gpu.device);
    save_png("b6_menu_hover_key_blue_150.png", mpw, mph, &m_px);
    // Verify `#0069F9` saturated blue pixel inside the highlighted "paste" row!
    let paste_rect = m_rt.presented("popover-item-paste").expect("paste row").0;
    let probe_x = ((paste_rect[0] + 12.0) * scale).round() as usize;
    let probe_y = ((paste_rect[1] + paste_rect[3] * 0.5) * scale).round() as usize;
    let idx = (probe_y * mpw as usize + probe_x) * 4;
    assert!(
        m_px[idx + 2] > 200 && m_px[idx] < 40,
        "hovered menu row must render saturated #0069F9 blue, got rgba=({}, {}, {}, {})",
        m_px[idx],
        m_px[idx + 1],
        m_px[idx + 2],
        m_px[idx + 3]
    );

    // 2. Control Center actively dragging Volume slider -> `MagnifyLens` refractive capsule!
    let cc = PopoverContent::ControlCenter(ControlCenterState {
        locale: UiLocale::ZhCn,
        wifi_connected: true,
        wifi_ssid: Some("Studio-5G".into()),
        dock_auto_hide: true,
        desktop_icons_visible: true,
        volume_percent: 62,
        brightness_percent: Some(80),
        media_title: Some("Liquid Glass".into()),
        media_artist: Some("Tahoe Ambient".into()),
        media_is_playing: true,
        cpu_percent: 24,
        memory_percent: 48,
        ..Default::default()
    });
    let mut cc_st = PopoverState::new(cc.clone(), PopoverCallbacks::default());
    cc_st.set_shadow_margin_dip(margin);
    cc_st.open(cc);
    cc_st.snap_open_settled();
    cc_st.set_active_slider_drag(true);
    let (cw, ch) = cc_st.window_size_dip();
    let (cpw, cph) = ((cw * scale).round() as u32, (ch * scale).round() as u32);
    let cc_dark_view = |s: &PopoverState, cx: &mut Cx<PopoverState>| {
        el().w_full()
            .h_full()
            .gradient(srgb_rgba(24, 30, 52, 1.0), srgb_rgba(62, 34, 68, 1.0))
            .child(popover_view(s, cx))
    };
    let mut cc_rt = Runtime::new(cc_st, cc_dark_view, (cw, ch), Env::new(true, scale));
    cc_rt.set_transparent(false);
    cc_rt.frame(0.0);
    for step in 1..=30 {
        cc_rt.frame(step as f64 / 60.0);
    }
    let cc_target = Offscreen::new(&gpu.device, cpw, cph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &cc_target, &mut cc_rt);
    let cc_px = cc_target.read(&gpu.device);
    save_png("b6_cc_slider_magnify_lens_150.png", cpw, cph, &cc_px);

    // 3. Dock composited over a dark wallpaper so symmetric clear-coat & `#404040 LINEAR_DODGE`
    //    divider appear against a real desktop background.
    let dock_w = 720.0_f32;
    let dock_h = DOCK_WINDOW_HEIGHT_DIP;
    let (dpw, dph) = ((dock_w * scale).round() as u32, (dock_h * scale).round() as u32);
    let mut d_items = vec![DockItemState::new_apps_launcher(UiLocale::ZhCn)];
    let mut probe_items = build_dock_items_for_probe();
    if let Some(last) = probe_items.last_mut() {
        last.is_pinned = false;
    }
    d_items.extend(probe_items);
    let mut d_st = DockState::new(d_items, DockCallbacks::default(), (dock_w, dock_h));
    d_st.set_pixel_scale(scale);
    d_st.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));
    let dock_wp_view = |s: &DockState, cx: &mut Cx<DockState>| {
        el().w_full()
            .h_full()
            .gradient(srgb_rgba(20, 28, 48, 1.0), srgb_rgba(44, 28, 60, 1.0))
            .child(dock_view(s, cx))
    };
    let mut d_rt = Runtime::new(d_st, dock_wp_view, (dock_w, dock_h), Env::new(true, scale));
    d_rt.set_transparent(false);
    d_rt.frame(0.0);
    let d_target = Offscreen::new(&gpu.device, dpw, dph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &d_target, &mut d_rt);
    let d_px = d_target.read(&gpu.device);
    save_png("b6_dock_on_dark_wallpaper_150.png", dpw, dph, &d_px);

    // 4. Light-mode Spotlight showing `#0088FF` caret, `MacIcon::SEARCH`, & trailing clear button.
    let mut sp_st = SpotlightState::new(SpotlightCallbacks::default());
    sp_st.dark = false;
    sp_st.set_locale(UiLocale::EnUs);
    sp_st.set_shadow_margin_dip(margin);
    sp_st.set_query("24 * 24");
    sp_st.set_results(
        vec![
            SpotlightResultItem::new("calc", "Calculator", "Application"),
            SpotlightResultItem::new("notes", "Notes", "Application"),
        ],
        Some("576".into()),
    );
    sp_st.snap_open_settled();
    let (spw, sph) = sp_st.window_size_dip();
    let (sp_pw, sp_ph) = ((spw * scale).round() as u32, (sph * scale).round() as u32);
    let sp_white_view = |s: &SpotlightState, cx: &mut Cx<SpotlightState>| {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(248, 247, 244, 1.0))
            .child(spotlight_view(s, cx))
    };
    let mut sp_rt = Runtime::new(sp_st, sp_white_view, (spw, sph), Env::new(false, scale));
    sp_rt.set_transparent(false);
    sp_rt.frame(0.0);
    let sp_target = Offscreen::new(&gpu.device, sp_pw, sp_ph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &sp_target, &mut sp_rt);
    let sp_px = sp_target.read(&gpu.device);
    save_png("b6_spotlight_light_caret_clear_150.png", sp_pw, sp_ph, &sp_px);
}

/// Laptop fix regression visual QA:
/// 1. Control Center volume drag thumb with `reduce_transparency = true` -> bright white matte pill (not charcoal black)
/// 2. Control Center volume drag thumb with `reduce_transparency = false` -> clear MagnifyLens splitting white fill left vs dark trough right
/// 3. Dropdown Menu hover -> move -> leave -> zero residual hover ghosting on next frame
/// 4. MenuBar top-left 4-pane Microsoft emblem over dark & light wallpapers
#[test]
fn headless_gpu_laptop_fixes_visual_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping laptop fixes visual QA (no GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let margin = POPOVER_SHADOW_MARGIN_DIP;

    let sample_rgba = |px: &[u8], w: u32, h: u32, x_dip: f32, y_dip: f32| -> [u8; 4] {
        let px_x = ((x_dip * scale).round() as i32).clamp(0, w as i32 - 1) as usize;
        let px_y = ((y_dip * scale).round() as i32).clamp(0, h as i32 - 1) as usize;
        let i = (px_y * w as usize + px_x) * 4;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    };

    let mut build_cc = |rt_flag: bool| {
        let cc = PopoverContent::ControlCenter(ControlCenterState {
            locale: UiLocale::ZhCn,
            wifi_connected: true,
            wifi_ssid: Some("mingyangtec_5g".into()),
            volume_percent: 54,
            brightness_percent: Some(100),
            cpu_percent: 46,
            memory_percent: 75,
            ..Default::default()
        });
        let mut st = PopoverState::new(cc.clone(), PopoverCallbacks::default());
        st.set_shadow_margin_dip(margin);
        st.set_reduce_transparency(rt_flag);
        st.open(cc);
        st.snap_open_settled();
        st.set_active_slider_drag(true);
        let (cw, ch) = st.window_size_dip();
        let (cpw, cph) = ((cw * scale).round() as u32, (ch * scale).round() as u32);
        let bg_view = |s: &PopoverState, cx: &mut Cx<PopoverState>| {
            el().w_full()
                .h_full()
                .fill(srgb_rgba(34, 38, 46, 1.0))
                .child(popover_view(s, cx))
        };
        let mut rt = Runtime::new(st, bg_view, (cw, ch), Env::new(true, scale));
        rt.set_transparent(false);
        rt.frame(0.0);
        for step in 1..=30 {
            rt.frame(step as f64 / 60.0);
        }
        let target = Offscreen::new(&gpu.device, cpw, cph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        (rt, cpw, cph, px)
    };

    // 1. Reduce Transparency == true -> Volume drag capsule must be crisp bright white, NEVER charcoal.
    let (rt_rt, w_rt, h_rt, px_rt) = build_cc(true);
    save_png("cc_slider_drag_rt_true.png", w_rt, h_rt, &px_rt);
    let thumb_rt = rt_rt.presented("cc-volume-thumb").expect("cc-volume-thumb rt=true").0;
    let center_rt = sample_rgba(
        &px_rt,
        w_rt,
        h_rt,
        thumb_rt[0] + thumb_rt[2] * 0.5,
        thumb_rt[1] + thumb_rt[3] * 0.5,
    );
    assert!(
        center_rt[0] > 225 && center_rt[1] > 225 && center_rt[2] > 225,
        "reduce_transparency Volume drag pill must be bright white, got {center_rt:?}"
    );
    let top_rim_rt = sample_rgba(
        &px_rt,
        w_rt,
        h_rt,
        thumb_rt[0] + thumb_rt[2] * 0.5,
        thumb_rt[1] + 0.5,
    );
    assert!(
        top_rim_rt[0] < center_rt[0],
        "reduce_transparency pill should show contrasting outer border: rim={top_rim_rt:?}, center={center_rt:?}"
    );

    // 2. Reduce Transparency == false -> Clear MagnifyLens refracts white left vs dark trough right.
    let (rt_glass, w_gl, h_gl, px_gl) = build_cc(false);
    save_png("cc_slider_drag_rt_false.png", w_gl, h_gl, &px_gl);
    let thumb_gl = rt_glass.presented("cc-volume-thumb").expect("cc-volume-thumb rt=false").0;
    let left_gl = sample_rgba(
        &px_gl,
        w_gl,
        h_gl,
        thumb_gl[0] + thumb_gl[2] * 0.25,
        thumb_gl[1] + thumb_gl[3] * 0.5,
    );
    let right_gl = sample_rgba(
        &px_gl,
        w_gl,
        h_gl,
        thumb_gl[0] + thumb_gl[2] * 0.75,
        thumb_gl[1] + thumb_gl[3] * 0.5,
    );
    let luma = |rgba: [u8; 4]| -> f32 {
        0.2126 * rgba[0] as f32 + 0.7152 * rgba[1] as f32 + 0.0722 * rgba[2] as f32
    };
    assert!(
        luma(left_gl) > 135.0 && luma(left_gl) > luma(right_gl) + 45.0,
        "glass MagnifyLens must split white left fill ({left_gl:?}) vs darker right trough ({right_gl:?})"
    );

    // 3. Menu hover -> switch -> leave -> immediate 0-ghosting verification (after just 1 frame!).
    let menu = PopoverContent::Menu {
        title: None,
        items: vec![
            PopoverMenuItem::action("copy", "Copy").shortcut("Ctrl+C"),
            PopoverMenuItem::action("paste", "Paste").shortcut("Ctrl+V"),
            PopoverMenuItem::action("close", "Close Window").shortcut("Alt+F4"),
            PopoverMenuItem::action("quit", "Quit"),
        ],
    };
    let mut m_st = PopoverState::new(menu.clone(), PopoverCallbacks::default());
    m_st.set_shadow_margin_dip(margin);
    m_st.open(menu);
    m_st.snap_open_settled();
    let (mw, mh) = m_st.window_size_dip();
    let (mpw, mph) = ((mw * scale).round() as u32, (mh * scale).round() as u32);
    let menu_view = |s: &PopoverState, cx: &mut Cx<PopoverState>| {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(36, 40, 48, 1.0))
            .child(popover_view(s, cx))
    };
    let mut m_rt = Runtime::new(m_st, menu_view, (mw, mh), Env::new(true, scale));
    m_rt.set_transparent(false);
    m_rt.frame(0.0);
    let base_target = Offscreen::new(&gpu.device, mpw, mph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &base_target, &mut m_rt);
    let base_px = base_target.read(&gpu.device);

    let copy_rect = m_rt.presented("popover-item-copy").expect("copy row").0;
    let close_rect = m_rt.presented("popover-item-close").expect("close row").0;

    // Hover copy -> advance 1 frame -> confirm active blue.
    m_rt.pointer_move(copy_rect[0] + copy_rect[2] * 0.5, copy_rect[1] + copy_rect[3] * 0.5);
    m_rt.frame(1.0 / 60.0);
    assert_eq!(m_rt.state.hovered_menu_index, Some(0));

    // Move to close -> advance 1 frame -> confirm switched cleanly.
    m_rt.pointer_move(close_rect[0] + close_rect[2] * 0.5, close_rect[1] + close_rect[3] * 0.5);
    m_rt.frame(2.0 / 60.0);
    assert_eq!(m_rt.state.hovered_menu_index, Some(2));

    // Leave window completely -> advance ONLY ONE frame and read back pixels!
    m_rt.pointer_move(-10.0, -10.0);
    m_rt.frame(3.0 / 60.0);
    assert_eq!(m_rt.state.hovered_menu_index, None);

    let leave_target = Offscreen::new(&gpu.device, mpw, mph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &leave_target, &mut m_rt);
    let after_px = leave_target.read(&gpu.device);
    save_png("menu_hover_after_leave.png", mpw, mph, &after_px);

    for (name, rect) in [("copy", copy_rect), ("close", close_rect)] {
        let mut max_diff = 0u8;
        for dy in 4..(rect[3] as i32 - 4) {
            for dx in 20..(rect[2] as i32 - 20) {
                let b = sample_rgba(&base_px, mpw, mph, rect[0] + dx as f32, rect[1] + dy as f32);
                let a = sample_rgba(&after_px, mpw, mph, rect[0] + dx as f32, rect[1] + dy as f32);
                max_diff = max_diff
                    .max(a[0].abs_diff(b[0]))
                    .max(a[1].abs_diff(b[1]))
                    .max(a[2].abs_diff(b[2]));
            }
        }
        assert!(
            max_diff <= 2,
            "menu row '{name}' left hover ghost after pointer exit: max_rgb_diff={max_diff}"
        );
    }

    // 4. MenuBar Microsoft 4-pane logo over dark & light wallpapers.
    let (mb_pw, mb_ph) = ((420.0 * scale).round() as u32, (MENUBAR_HEIGHT_DIP * scale).round() as u32);
    fn mb_dark_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(20, 26, 38, 1.0))
            .child(menubar_view(s, cx))
    }
    fn mb_light_view(s: &MenuBarState, cx: &mut Cx<MenuBarState>) -> El {
        el().w_full()
            .h_full()
            .fill(srgb_rgba(235, 236, 240, 1.0))
            .child(menubar_view(s, cx))
    }
    type MenuBarTestView = fn(&MenuBarState, &mut Cx<MenuBarState>) -> El;
    let variants: [(&str, bool, MenuBarTestView); 2] = [
        ("menubar_microsoft_dark.png", false, mb_dark_view),
        ("menubar_microsoft_light.png", true, mb_light_view),
    ];
    for (filename, light_top, view_fn) in variants {
        let mb_st = MenuBarState {
            active_app_name: "WindowsEx".into(),
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            light_wallpaper_top: light_top,
            dark: !light_top,
            ..Default::default()
        };
        let mut mb_rt = Runtime::new(
            mb_st,
            view_fn,
            (420.0, MENUBAR_HEIGHT_DIP),
            Env::new(!light_top, scale),
        );
        mb_rt.poll = Some(menubar_poll);
        mb_rt.set_transparent(false);
        mb_rt.frame(0.0);
        let mb_target = Offscreen::new(&gpu.device, mb_pw, mb_ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &mb_target, &mut mb_rt);
        let mb_px = mb_target.read(&gpu.device);
        save_png(filename, mb_pw, mb_ph, &mb_px);

        let shell_rect = mb_rt.presented("menubar-shell-btn").expect("menubar-shell-btn").0;
        let cx = shell_rect[0] + shell_rect[2] * 0.5;
        let cy = shell_rect[1] + shell_rect[3] * 0.5;
        let center_px = sample_rgba(&mb_px, mb_pw, mb_ph, cx, cy);
        let tl_pane = sample_rgba(&mb_px, mb_pw, mb_ph, cx - 3.0, cy - 3.0);
        let br_pane = sample_rgba(&mb_px, mb_pw, mb_ph, cx + 3.0, cy + 3.0);
        if light_top {
            assert!(
                luma(tl_pane) < luma(center_px) - 35.0 && luma(br_pane) < luma(center_px) - 35.0,
                "light MenuBar Microsoft panes must be dark ink ({tl_pane:?}/{br_pane:?}) around bright gap ({center_px:?})"
            );
        } else {
            assert!(
                luma(tl_pane) > luma(center_px) + 35.0 && luma(br_pane) > luma(center_px) + 35.0,
                "dark MenuBar Microsoft panes must be bright ink ({tl_pane:?}/{br_pane:?}) around dark gap ({center_px:?})"
            );
        }
    }
}
