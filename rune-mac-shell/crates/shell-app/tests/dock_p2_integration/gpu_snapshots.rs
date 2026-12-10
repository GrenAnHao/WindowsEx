use crate::*;

fn make_synthetic_rgba(w: u32, h: u32, top_rgb: [u8; 3], bot_rgb: [u8; 3]) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let t = y as f32 / (h.max(2) - 1) as f32;
        let r = (top_rgb[0] as f32 * (1.0 - t) + bot_rgb[0] as f32 * t).round() as u8;
        let g = (top_rgb[1] as f32 * (1.0 - t) + bot_rgb[1] as f32 * t).round() as u8;
        let b = (top_rgb[2] as f32 * (1.0 - t) + bot_rgb[2] as f32 * t).round() as u8;
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out[i] = r;
            out[i + 1] = g;
            out[i + 2] = b;
            out[i + 3] = 255;
        }
    }
    out
}

fn assert_outer_1px_transparent(px: &[u8], pw: u32, ph: u32, label: &str) {
    for x in 0..pw {
        assert_eq!(px[(x * 4 + 3) as usize], 0, "{label}: top alpha!=0 at x={x}");
        assert_eq!(
            px[(((ph - 1) * pw + x) * 4 + 3) as usize],
            0,
            "{label}: bottom alpha!=0 at x={x}"
        );
    }
    for y in 0..ph {
        assert_eq!(px[(y * pw * 4 + 3) as usize], 0, "{label}: left alpha!=0 at y={y}");
        assert_eq!(
            px[((y * pw + (pw - 1)) * 4 + 3) as usize],
            0,
            "{label}: right alpha!=0 at y={y}"
        );
    }
}

#[test]
fn headless_gpu_p2_secondary_mixed_dpi_window_fan_and_apps_launcher_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-app: skipping headless GPU P2 probes (no GPU adapter)");
        return;
    };

    let visual_dir = std::env::var("DOCK_P0_VISUAL_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    if let Some(ref dir) = visual_dir {
        fs::create_dir_all(dir).expect("create DOCK_P0_VISUAL_DIR");
    }

    // 1. Mixed-DPI Singleton Migrating Dock (`100%` vs `150%`) with virtual `rune:apps` 3x3 icon at index 0.
    let apps_icon = build_apps_launcher_icon(128);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    for (tag, scale, monitor_w) in [("100", 1.0_f32, 1920.0_f32), ("150", 1.5_f32, 1920.0_f32)] {
        let mut apps_slot = DockItemState::with_straight_rgba(
            APPS_LAUNCHER_APP_ID,
            "应用",
            apps_icon.width,
            apps_icon.height,
            apps_icon.to_straight_rgba(),
        );
        apps_slot.is_pinned = true;
        apps_slot.is_running = false;
        apps_slot.is_active = false;

        let mut code_slot = DockItemState::with_straight_rgba(
            "app.code",
            "VS Code",
            64,
            64,
            make_synthetic_rgba(64, 64, [38, 128, 244], [24, 82, 186]),
        );
        code_slot.is_pinned = true;
        code_slot.is_running = true;
        code_slot.is_active = true;

        let mut term_slot = DockItemState::with_straight_rgba(
            "app.term",
            "Terminal",
            64,
            64,
            make_synthetic_rgba(64, 64, [52, 58, 70], [28, 32, 40]),
        );
        term_slot.is_pinned = false;
        term_slot.is_running = true;

        let canvas_w = 520.0_f32;
        let canvas_h = DOCK_WINDOW_HEIGHT_DIP;
        let mut state = DockState::new(
            vec![apps_slot, code_slot, term_slot],
            DockCallbacks::default(),
            (canvas_w, canvas_h),
        );
        state.set_monitor_width_dip(monitor_w);
        state.set_pixel_scale(scale);
        state.set_locale(UiLocale::ZhCn);
        state.set_downloads_stack(DownloadsStackViewState {
            enabled: true,
            ..Default::default()
        });
        state.set_recycle_bin(RecycleBinViewState::default());

        let mut rt = Runtime::new(state, dock_view, (canvas_w, canvas_h), Env::new(true, scale));
        rt.set_transparent(true);
        rt.frame(0.0);

        let pw = (canvas_w * scale).round() as u32;
        let ph = (canvas_h * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        assert_outer_1px_transparent(&px, pw, ph, &format!("singleton_dock_{tag}"));

        if let Some(ref dir) = visual_dir {
            let png = encode_rgba_png_wic(pw, ph, &px).expect("encode singleton dock PNG");
            fs::write(dir.join(format!("vb_dock_p2_singleton_{tag}.png")), png)
                .expect("write singleton dock PNG");
        }
    }

    // 1b. Active (`1.0`) vs Inactive (`0.55` dimmed) per-monitor MenuBar offscreen GPU snapshots.
    let mut make_menubar_probe = |active: bool| -> Vec<u8> {
        let mut mb = MenuBarState {
            window_width_dip: 1280.0,
            dark: true,
            backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
            light_wallpaper_top: false,
            locale: UiLocale::ZhCn,
            active_app_name: "Xcode".into(),
            active_window_title: "WindowsEx".into(),
            clock_text: "11月30日 周一 18:55".into(),
            battery_percent: Some(92),
            memory_percent: 48,
            volume_percent: 65,
            reduce_motion: true,
            ..MenuBarState::default()
        };
        mb.set_active_monitor(active);

        let mut rt = Runtime::new(
            mb,
            menubar_view,
            (1280.0, MENUBAR_HEIGHT_DIP),
            Env::new(true, 1.0),
        );
        rt.set_transparent(true);
        rt.frame(0.0);

        let target = Offscreen::new(&gpu.device, 1280, MENUBAR_HEIGHT_DIP as u32);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        target.read(&gpu.device)
    };

    let mb_active_px = make_menubar_probe(true);
    let mb_inactive_px = make_menubar_probe(false);
    let fg_luma_sum = |px: &[u8]| -> u64 {
        px.as_chunks::<4>()
            .0
            .iter()
            .map(|c| {
                // Highlighted text/icons have substantially brighter RGB than dark tint backdrop.
                let max_c = c[0].max(c[1]).max(c[2]) as u64;
                if max_c >= 40 {
                    c[0] as u64 + c[1] as u64 + c[2] as u64
                } else {
                    0
                }
            })
            .sum()
    };
    let active_fg_luma = fg_luma_sum(&mb_active_px);
    let inactive_fg_luma = fg_luma_sum(&mb_inactive_px);
    assert!(
        active_fg_luma > 0 && inactive_fg_luma > 0 && inactive_fg_luma < active_fg_luma * 8 / 10,
        "inactive MenuBar foreground opacity (0.55) must visibly dim below active bar: active={active_fg_luma}, inactive={inactive_fg_luma}"
    );
    if let Some(ref dir) = visual_dir {
        let active_png = encode_rgba_png_wic(1280, MENUBAR_HEIGHT_DIP as u32, &mb_active_px)
            .expect("encode active menubar PNG");
        fs::write(dir.join("vb_menubar_active_100.png"), active_png)
            .expect("write vb_menubar_active_100.png");
        let inactive_png = encode_rgba_png_wic(1280, MENUBAR_HEIGHT_DIP as u32, &mb_inactive_px)
            .expect("encode inactive menubar PNG");
        fs::write(
            dir.join("vb_menubar_inactive_dimmed_100.png"),
            inactive_png,
        )
        .expect("write vb_menubar_inactive_dimmed_100.png");
    }

    // 2. Window Fan Hover Flyout (`scale = 2.0`, 3 cards: active thumbnail, minimized preview, fallback).
    let thumb_a = RgbaImage::new(220, 140, make_synthetic_rgba(220, 140, [48, 92, 168], [22, 34, 62]));
    let thumb_b = RgbaImage::new(220, 140, make_synthetic_rgba(220, 140, [68, 128, 98], [26, 48, 42]));
    let app_icon_img = RgbaImage::new(
        apps_icon.width,
        apps_icon.height,
        apps_icon.to_straight_rgba(),
    );
    let fan_content = PopoverContent::WindowFan {
        app_id: "app.code".into(),
        app_name: "Visual Studio Code".into(),
        windows: vec![
            WindowFanCard::new(101, "main.rs — WindowsEx", true, false)
                .with_thumbnail(thumb_a)
                .with_app_icon(app_icon_img.clone()),
            WindowFanCard::new(102, "popovers.rs (已最小化)", false, true)
                .with_thumbnail(thumb_b)
                .with_app_icon(app_icon_img.clone()),
            WindowFanCard::new(103, "Terminal — cargo test", false, false)
                .with_app_icon(app_icon_img),
        ],
        locale: UiLocale::ZhCn,
    };
    let (fw, fh) = compute_popover_size_dip(&fan_content);
    let f_canvas_w = fw + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let f_canvas_h = fh + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let mut fan_state = PopoverState::new(fan_content.clone(), PopoverCallbacks::default());
    fan_state.set_locale(UiLocale::ZhCn);
    fan_state.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    fan_state.set_reduce_motion(true);
    fan_state.open(fan_content);

    let f_scale = 2.0_f32;
    let mut fan_rt = Runtime::new(
        fan_state,
        popover_view,
        (f_canvas_w, f_canvas_h),
        Env::new(true, f_scale),
    );
    fan_rt.set_transparent(true);
    fan_rt.frame(0.1);
    let fpw = (f_canvas_w * f_scale).round() as u32;
    let fph = (f_canvas_h * f_scale).round() as u32;
    let fan_target = Offscreen::new(&gpu.device, fpw, fph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &fan_target, &mut fan_rt);
    let fan_px = fan_target.read(&gpu.device);
    assert_outer_1px_transparent(&fan_px, fpw, fph, "window_fan_200");
    if let Some(ref dir) = visual_dir {
        let png = encode_rgba_png_wic(fpw, fph, &fan_px).expect("encode window fan PNG");
        fs::write(dir.join("vb_dock_p2_window_fan_200.png"), png)
            .expect("write vb_dock_p2_window_fan_200.png");
    }

    // 3. Apps Launcher Floating Frosted-Glass Grid (`scale = 1.5`, zh-CN, recent row + 24 mixed-shape
    //    normalized squircle tiles overflowing viewport so uniform icon sizing & scrollbar render).
    let a_canvas_w = APPS_LAUNCHER_WIDTH_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let a_canvas_h = APPS_LAUNCHER_HEIGHT_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0;
    let mut apps_state = AppsLauncherState::new(AppsLauncherCallbacks::default());
    apps_state.set_locale(UiLocale::ZhCn);
    apps_state.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    apps_state.set_reduce_motion(true);

    // Synthesize 3 radically different source icon shapes (tiny centered 32px legacy glyph inside
    // 256px canvas, full-bleed sharp 90° square, and irregular circle glyph) and pass every one
    // through `apply_squircle_tile(&raw, 128)` to verify 100% uniform visual size on screen.
    let make_normalized_tile = |kind: usize, rgb: [u8; 3]| -> (u32, u32, Vec<u8>) {
        let sz = 256usize;
        let mut premul = vec![0u8; sz * sz * 4];
        for y in 0..sz {
            for x in 0..sz {
                let inside = match kind % 3 {
                    // Full-bleed sharp 90° square (like AMD Software / Bug Report)
                    0 => true,
                    // Tiny centered 44px legacy glyph with huge transparent padding (like 7-Zip Help)
                    1 => (106..150).contains(&x) && (106..150).contains(&y),
                    // Irregular circular transparent silhouette (like Chrome / WeChat)
                    _ => {
                        let dx = x as f32 - 128.0;
                        let dy = y as f32 - 128.0;
                        dx * dx + dy * dy <= 92.0 * 92.0
                    }
                };
                if inside {
                    let i = (y * sz + x) * 4;
                    premul[i] = rgb[0];
                    premul[i + 1] = rgb[1];
                    premul[i + 2] = rgb[2];
                    premul[i + 3] = 255;
                }
            }
        }
        let tile = apply_squircle_tile(
            &IconRgba {
                width: sz as u32,
                height: sz as u32,
                pixels: premul,
            },
            128,
        );
        (tile.width, tile.height, tile.to_straight_rgba())
    };

    let defs = [
        ("app.argus", "Argus", AppsLauncherCategory::Developer, true, [44, 134, 248], true),
        ("app.7zip", "7-Zip", AppsLauncherCategory::Utilities, false, [246, 196, 62], true),
        ("app.wx", "微信", AppsLauncherCategory::Social, true, [42, 196, 98], true),
        ("app.amd", "AMD Software", AppsLauncherCategory::System, false, [230, 56, 56], true),
        ("app.clash", "Clash Verge", AppsLauncherCategory::Utilities, true, [118, 92, 244], true),
        ("app.fallback", "备忘录", AppsLauncherCategory::Productivity, false, [132, 140, 156], false),
        ("app.vs", "Visual Studio", AppsLauncherCategory::Developer, false, [154, 86, 232], true),
        ("app.chrome", "Google Chrome", AppsLauncherCategory::Productivity, false, [66, 133, 244], true),
        ("app.edge", "Microsoft Edge", AppsLauncherCategory::Productivity, false, [24, 168, 212], true),
        ("app.steam", "Steam", AppsLauncherCategory::Games, false, [36, 64, 118], true),
        ("app.todesk", "ToDesk", AppsLauncherCategory::Utilities, false, [52, 142, 235], true),
        ("app.huorong", "火绒安全软件", AppsLauncherCategory::System, false, [240, 148, 42], true),
        ("app.git", "Git Bash", AppsLauncherCategory::Developer, false, [238, 86, 52], true),
        ("app.py", "Python 3.14", AppsLauncherCategory::Developer, false, [56, 118, 178], true),
        ("app.node", "Node.js", AppsLauncherCategory::Developer, false, [84, 172, 68], true),
        ("app.excel", "Excel", AppsLauncherCategory::Productivity, false, [34, 138, 72], true),
        ("app.word", "Word", AppsLauncherCategory::Productivity, false, [40, 96, 192], true),
        ("app.ppt", "PowerPoint", AppsLauncherCategory::Productivity, false, [218, 78, 44], true),
        ("app.logi", "Logi Options+", AppsLauncherCategory::Utilities, false, [92, 102, 116], true),
        ("app.ghub", "Logitech G HUB", AppsLauncherCategory::Games, false, [32, 184, 242], true),
        ("app.vmware", "VMware Pro", AppsLauncherCategory::Developer, false, [236, 134, 34], true),
        ("app.uu", "UU加速器", AppsLauncherCategory::Games, false, [44, 176, 224], true),
        ("app.everything", "Everything", AppsLauncherCategory::Utilities, false, [242, 162, 36], true),
        ("app.np3", "Notepad3", AppsLauncherCategory::Utilities, false, [76, 132, 196], true),
    ];
    let sample_tiles: Vec<AppsLauncherItem> = defs
        .into_iter()
        .enumerate()
        .map(|(idx, (id, title, cat, pinned, rgb, with_icon))| {
            let mut it = AppsLauncherItem::new(id, title, cat).with_pinned(pinned);
            if with_icon {
                let (w, h, rgba) = make_normalized_tile(idx, rgb);
                it.set_straight_rgba(w, h, rgba);
            }
            it
        })
        .collect();
    apps_state.set_recent_apps(sample_tiles[..4].to_vec());
    apps_state.set_all_apps(sample_tiles);
    apps_state.reset_for_open();
    apps_state.snap_open_settled();

    let a_scale = 1.5_f32;
    let mut apps_rt = Runtime::new(
        apps_state,
        apps_launcher_view,
        (a_canvas_w, a_canvas_h),
        Env::new(true, a_scale),
    );
    apps_rt.set_transparent(true);
    apps_rt.frame(0.1);
    apps_rt.frame(0.2);
    let apw = (a_canvas_w * a_scale).round() as u32;
    let aph = (a_canvas_h * a_scale).round() as u32;
    let apps_target = Offscreen::new(&gpu.device, apw, aph);
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &apps_target, &mut apps_rt);
    let apps_px = apps_target.read(&gpu.device);
    assert_outer_1px_transparent(&apps_px, apw, aph, "apps_launcher_150");
    if let Some(ref dir) = visual_dir {
        let png = encode_rgba_png_wic(apw, aph, &apps_px).expect("encode apps launcher PNG");
        fs::write(dir.join("vb_dock_p2_apps_launcher_150.png"), png)
            .expect("write vb_dock_p2_apps_launcher_150.png");
    }
}
