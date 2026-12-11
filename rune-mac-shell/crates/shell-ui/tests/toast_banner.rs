//! Integration tests & targeted headless GPU visual snapshot QA for `shell_ui::toast_banner`
//! (desktop notification banner state machine, presentation policy 3.3, spring reflow, hover
//! countdown freeze, Reduce Motion, Reduce Transparency, and Tier 3 Liquid Glass visuals).

use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use macos_kit::overlay_host::OverlayLifecyclePhase;
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::{
    POPOVER_SHADOW_MARGIN_DIP, RgbaImage, TOAST_BANNER_CORNER_RADIUS_DIP,
    TOAST_BANNER_STACK_GAP_DIP, TOAST_BANNER_WIDTH_DIP, ToastBannerCallbacks, ToastBannerInput,
    ToastBannerState, ToastPresentationDecision, ToastPresentationPolicy, ToastPushOutcome,
    ToastSuppressionReason, UiLocale, is_quns_fullscreen_or_presentation, should_show_banner,
    toast_banner_poll, toast_banner_view,
};

fn save_png(name: &str, width: u32, height: u32, rgba: &[u8]) -> PathBuf {
    let dir = std::env::var("TOAST_BANNER_VISUAL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::temp_dir()
                .join("windowsex-test-artifacts")
                .join("toast-banner")
        });
    std::fs::create_dir_all(&dir).expect("create toast_banner_visuals dir");
    let path = dir.join(name);
    let file = File::create(&path).expect("create snapshot png");
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder.write_header().expect("write png header");
    png_writer.write_image_data(rgba).expect("write png pixels");
    path
}

/// Generates a crisp 96x96 straight-alpha RGBA8 macOS-style app icon tile for realistic snapshots.
fn make_demo_app_icon(top: [u8; 3], bottom: [u8; 3], emblem: [u8; 3], style: u8) -> RgbaImage {
    let size = 96usize;
    let mut buf = vec![0u8; size * size * 4];
    let half = size as f32 * 0.5;
    let r = 22.0_f32;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5 - half;
            let fy = y as f32 + 0.5 - half;
            let qx = (fx.abs() - (half - 2.0 - r)).max(0.0);
            let qy = (fy.abs() - (half - 2.0 - r)).max(0.0);
            let d = (qx.powi(4) + qy.powi(4)).powf(0.25) - r;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let ty = y as f32 / (size - 1) as f32;
            let mut cr = top[0] as f32 * (1.0 - ty) + bottom[0] as f32 * ty;
            let mut cg = top[1] as f32 * (1.0 - ty) + bottom[1] as f32 * ty;
            let mut cb = top[2] as f32 * (1.0 - ty) + bottom[2] as f32 * ty;

            if d > -2.2 {
                let sheen = ((1.0 - ty).powf(2.0) * 0.30).clamp(0.0, 0.30);
                cr += (255.0 - cr) * sheen;
                cg += (255.0 - cg) * sheen;
                cb += (255.0 - cb) * sheen;
            }

            let nx = fx / half;
            let ny = fy / half;
            let dist = (nx * nx + ny * ny).sqrt();
            let in_emblem = match style % 3 {
                0 => dist < 0.44 && dist > 0.22,
                1 => nx.abs() < 0.38 && ny.abs() < 0.28,
                _ => dist < 0.36 || (nx.abs() < 0.14 && ny > -0.42 && ny < 0.44),
            };
            if in_emblem {
                cr = cr * 0.12 + emblem[0] as f32 * 0.88;
                cg = cg * 0.12 + emblem[1] as f32 * 0.88;
                cb = cb * 0.12 + emblem[2] as f32 * 0.88;
            }

            let idx = (y * size + x) * 4;
            buf[idx] = cr.round().clamp(0.0, 255.0) as u8;
            buf[idx + 1] = cg.round().clamp(0.0, 255.0) as u8;
            buf[idx + 2] = cb.round().clamp(0.0, 255.0) as u8;
            buf[idx + 3] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    RgbaImage::new(size as u32, size as u32, buf).expect("valid demo icon")
}

fn dark_wallpaper_backdrop() -> El {
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .linear_gradient(
            1.2,
            [
                (0.0, srgb_rgba(18, 26, 54, 1.0)),
                (0.38, srgb_rgba(58, 38, 102, 1.0)),
                (0.74, srgb_rgba(156, 62, 102, 1.0)),
                (1.0, srgb_rgba(216, 128, 72, 1.0)),
            ],
        )
        .child(
            el().absolute(40.0, 20.0)
                .size(260.0, 180.0)
                .radius(90.0)
                .fill(srgb_rgba(72, 184, 255, 0.24)),
        )
        .child(
            el().absolute(180.0, 190.0)
                .size(240.0, 160.0)
                .radius(80.0)
                .fill(srgb_rgba(255, 196, 98, 0.22)),
        )
}

fn light_warm_backdrop() -> El {
    el().absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(srgb_rgba(248, 247, 244, 1.0))
        .child(
            el().absolute(24.0, 32.0)
                .size(240.0, 160.0)
                .radius(80.0)
                .fill(srgb_rgba(130, 188, 255, 0.14)),
        )
        .child(
            el().absolute(190.0, 220.0)
                .size(220.0, 150.0)
                .radius(75.0)
                .fill(srgb_rgba(255, 190, 148, 0.16)),
        )
}

fn simulated_host_backdrop_for_cards(rects: &[[f32; 4]], dark: bool) -> El {
    let mut layer = el().absolute(0.0, 0.0).w_full().h_full();
    let tint = if dark {
        srgb_rgba(28, 30, 40, 0.45)
    } else {
        srgb_rgba(244, 245, 250, 0.50)
    };
    for &[x, y, w, h] in rects {
        layer = layer.child(
            el().absolute(x, y)
                .size(w, h)
                .radius(TOAST_BANNER_CORNER_RADIUS_DIP)
                .continuous_corners()
                .fill(tint),
        );
    }
    layer
}

fn assert_outer_perimeter_fully_transparent(px: &[u8], pw: u32, ph: u32, label: &str) {
    let w = pw as usize;
    let h = ph as usize;
    let mut max_edge_alpha = 0u8;
    for x in 0..w {
        max_edge_alpha = max_edge_alpha.max(px[(x) * 4 + 3]);
        max_edge_alpha = max_edge_alpha.max(px[((h - 1) * w + x) * 4 + 3]);
    }
    for y in 0..h {
        max_edge_alpha = max_edge_alpha.max(px[(y * w) * 4 + 3]);
        max_edge_alpha = max_edge_alpha.max(px[(y * w + (w - 1)) * 4 + 3]);
    }
    assert_eq!(
        max_edge_alpha, 0,
        "{label}: outermost 1px perimeter must have exact Alpha == 0 (no clipped shadow ring), got {max_edge_alpha}"
    );
}

fn build_demo_stack_state(
    dark: bool,
    reduce_transparency: bool,
    locale: UiLocale,
    hover_first: bool,
) -> ToastBannerState {
    let mut state = ToastBannerState::default();
    state.set_dark(dark);
    state.set_reduce_transparency(reduce_transparency);
    state.set_locale(locale);
    state.set_now_unix_secs(1_765_000_000);

    let calendar_icon = make_demo_app_icon([255, 92, 92], [218, 42, 54], [255, 248, 248], 1);
    let msg_icon = make_demo_app_icon([78, 224, 118], [30, 174, 72], [248, 255, 250], 0);

    if locale == UiLocale::ZhCn {
        state.push_or_update(
            ToastBannerInput::new(
                1001,
                "com.apple.calendar",
                "日历",
                "设计评审会议",
                "下午 3:00 在 302 会议室开始，请提前准备演示文稿与原型。",
            )
            .with_arrival_time(1_764_999_990)
            .with_icon_rgba(Some(calendar_icon)),
        );
        state.push_or_update(
            ToastBannerInput::new(
                1002,
                "com.apple.messages",
                "信息",
                "陈思远",
                "刚刚更新了首页视觉稿，有空帮忙看一下排版细节和间距。",
            )
            .with_arrival_time(1_764_999_880)
            .with_icon_rgba(Some(msg_icon)),
        );
        // Third card intentionally uses monogram fallback icon + Latin descenders (g, j, p, q, y).
        state.push_or_update(
            ToastBannerInput::new(
                1003,
                "com.apple.safari",
                "Safari 浏览器",
                "下载已完成",
                "Typography-Guide-2026.pdf 已保存至下载文件夹，点击立即查看。",
            )
            .with_arrival_time(1_764_999_640),
        );
    } else {
        state.push_or_update(
            ToastBannerInput::new(
                2001,
                "com.apple.calendar",
                "Calendar",
                "Design Review",
                "Starts at 3:00 PM in Room 302. Prototype typography check is ready.",
            )
            .with_arrival_time(1_764_999_990)
            .with_icon_rgba(Some(calendar_icon)),
        );
        state.push_or_update(
            ToastBannerInput::new(
                2002,
                "com.apple.messages",
                "Messages",
                "Sarah Chen",
                "Just pushed the updated icons — let me know if any glyph looks clipped!",
            )
            .with_arrival_time(1_764_999_880)
            .with_icon_rgba(Some(msg_icon)),
        );
        state.push_or_update(
            ToastBannerInput::new(
                2003,
                "com.apple.safari",
                "Safari",
                "Download Complete",
                "Desktop-Style-Guide.dmg has finished downloading to your Downloads folder.",
            )
            .with_arrival_time(1_764_999_640),
        );
    }

    state.snap_all_active();
    if hover_first {
        let first_id = state.slots()[0].item.id;
        state.set_card_hovered(first_id, true);
        state.set_force_close_visible(first_id, true);
    }
    state
}

#[test]
fn toast_banner_policy_and_lifecycle_end_to_end() {
    // 1. Presentation gating policy (task 3.3).
    assert!(is_quns_fullscreen_or_presentation(3));
    assert!(is_quns_fullscreen_or_presentation(4));
    assert!(!is_quns_fullscreen_or_presentation(5));

    let vis_events = Arc::new(Mutex::new(Vec::<bool>::new()));
    let vis_clone = Arc::clone(&vis_events);
    let mut state = ToastBannerState::new(ToastBannerCallbacks {
        on_visibility_changed: Some(Arc::new(move |v| {
            vis_clone.lock().unwrap().push(v);
        })),
        ..Default::default()
    });

    // Suppressed by DND -> NotificationCenterOnly, banner queue stays empty!
    let (dec, out) = state.push_with_policy(
        ToastBannerInput::new(1, "app.mail", "Mail", "New Email", "Quarterly report attached"),
        ToastPresentationPolicy::from_quns(true, false, 5),
    );
    assert_eq!(
        dec,
        ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
    );
    assert!(out.is_none());
    assert!(state.is_empty());

    // Suppressed by QUNS=3 (D3D fullscreen) -> NotificationCenterOnly.
    assert!(!should_show_banner(ToastPresentationPolicy::from_quns(
        false, false, 3
    )));

    // Allowed under normal desktop -> Inserted and visibility transitions false -> true.
    let (dec2, out2) = state.push_with_policy(
        ToastBannerInput::new(2, "app.mail", "Mail", "New Email", "Quarterly report attached")
            .with_tag("mail-1"),
        ToastPresentationPolicy::from_quns(false, false, 5),
    );
    assert_eq!(dec2, ToastPresentationDecision::ShowBannerAndStore);
    assert!(matches!(out2, Some(ToastPushOutcome::Inserted { id: 2, .. })));
    assert_eq!(state.active_count(), 1);
    assert_eq!(*vis_events.lock().unwrap(), vec![true]);

    // Empty-body withdrawal still retracts an active card even when DND turns on afterwards.
    let (_, retract) = state.push_with_policy(
        ToastBannerInput::new(2, "app.mail", "Mail", "", "").with_tag("mail-1"),
        ToastPresentationPolicy::from_quns(true, false, 5),
    );
    assert_eq!(
        retract,
        Some(ToastPushOutcome::DismissedEmptyBody { dismissed_count: 1 })
    );
    for _ in 0..120 {
        let _ = state.step(1.0 / 120.0);
        if state.is_empty() {
            break;
        }
    }
    assert!(state.is_empty());
    assert_eq!(*vis_events.lock().unwrap(), vec![true, false]);
}

#[test]
fn toast_banner_poll_sleeps_at_zero_fps_when_empty_and_wakes_for_expiry() {
    let state = ToastBannerState::default();
    let mut rt = Runtime::new(
        state,
        toast_banner_view,
        (416.0, 200.0),
        Env::new(true, 1.5),
    );
    rt.set_transparent(true);
    rt.frame(0.0);
    assert!(rt.state.is_empty());
    assert!(!rt.state.needs_poll());

    // Push a card, settle entrance, verify poll schedules wake cleanly and never spins when hovered.
    rt.state.push_or_update(
        ToastBannerInput::new(50, "app.chat", "Messages", "Taylor", "Lunch at noon?")
            .with_lifetime_secs(2.0),
    );
    assert!(rt.state.any_spring_animating());

    // Drive through entrance with toast_banner_poll.
    let mut now = 1.0_f64;
    for _ in 0..120 {
        let mut tx = rune::Tx::default();
        let _ = toast_banner_poll(&mut rt.state, now, &mut tx);
        now += 1.0 / 120.0;
        if !rt.state.any_spring_animating() {
            break;
        }
    }
    assert!(!rt.state.any_spring_animating());
    assert_eq!(rt.state.slots()[0].phase, OverlayLifecyclePhase::Active);

    // While hovered, countdown freezes and `needs_poll()` drops to false (0 Hz idle!).
    rt.state.set_card_hovered(50, true);
    assert!(!rt.state.needs_poll());
    rt.state.clear_all_hover();
    assert!(rt.state.needs_poll());
}

#[test]
fn toast_banner_targeted_gpu_visual_snapshots_and_pixel_probes() {
    let gpu = Gpu::headless();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;

    // -----------------------------------------------------------------------
    // 1. Dark Single Card on Transparent Canvas -> Exact Alpha == 0 perimeter
    // -----------------------------------------------------------------------
    let mut single_dark = ToastBannerState::default();
    single_dark.set_dark(true);
    single_dark.set_locale(UiLocale::ZhCn);
    single_dark.set_now_unix_secs(1_765_000_000);
    single_dark.push_or_update(
        ToastBannerInput::new(
            1,
            "com.apple.calendar",
            "日历",
            "设计评审会议",
            "下午 3:00 在 302 会议室开始，请提前准备演示文稿。",
        )
        .with_arrival_time(1_764_999_995)
        .with_icon_rgba(Some(make_demo_app_icon(
            [255, 92, 92],
            [218, 42, 54],
            [255, 248, 248],
            1,
        ))),
    );
    single_dark.snap_all_active();

    let (sw_dip, sh_dip) = single_dark.window_size_dip();
    assert_eq!(sw_dip, TOAST_BANNER_WIDTH_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0);
    let mut single_rt = Runtime::new(
        single_dark,
        toast_banner_view,
        (sw_dip, sh_dip),
        Env::new(true, scale),
    );
    single_rt.set_transparent(true);
    single_rt.frame(0.0);
    // Second frame after `on_layout` height measurement settles.
    single_rt.frame(1.0 / 60.0);
    let (sw_dip, sh_dip) = single_rt.state.window_size_dip();
    single_rt.set_viewport((sw_dip, sh_dip), scale);
    single_rt.frame(2.0 / 60.0);

    let (spw, sph) = ((sw_dip * scale).round() as u32, (sh_dip * scale).round() as u32);
    let single_target = Offscreen::new(&gpu.device, spw, sph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &single_target,
        &mut single_rt,
    );
    let single_px = single_target.read(&gpu.device);
    save_png("toast_banner_dark_single_transparent.png", spw, sph, &single_px);
    assert_outer_perimeter_fully_transparent(&single_px, spw, sph, "dark_single_transparent");

    // -----------------------------------------------------------------------
    // 2. Dark 3-Card Stack + Hover Close Pill over Desktop Wallpaper
    // -----------------------------------------------------------------------
    let dark_stack = build_demo_stack_state(true, false, UiLocale::ZhCn, true);
    let (dw_dip, dh_dip) = dark_stack.window_size_dip();
    let mut dark_rt = Runtime::new(
        dark_stack,
        |s: &ToastBannerState, cx: &mut Cx<ToastBannerState>| {
            let rects = s.backdrop_card_rects_dip();
            el().w_full()
                .h_full()
                .child(dark_wallpaper_backdrop())
                .child(simulated_host_backdrop_for_cards(&rects, true))
                .child(toast_banner_view(s, cx))
        },
        (dw_dip, dh_dip),
        Env::new(true, scale),
    );
    dark_rt.frame(0.0);
    dark_rt.frame(1.0 / 60.0);
    dark_rt.state.snap_all_active();
    let (dw_dip, dh_dip) = dark_rt.state.window_size_dip();
    dark_rt.set_viewport((dw_dip, dh_dip), scale);
    dark_rt.frame(2.0 / 60.0);

    // Assert exact 344 DIP card width and 10 DIP stack gap from live GPU layout.
    let k0 = dark_rt.state.slots()[0].instance_id.scoped_key("toast-card");
    let k1 = dark_rt.state.slots()[1].instance_id.scoped_key("toast-card");
    let k2 = dark_rt.state.slots()[2].instance_id.scoped_key("toast-card");
    let r0 = dark_rt.presented(&format!("{k0}-shell")).expect("card 0 layout").0;
    let r1 = dark_rt.presented(&format!("{k1}-shell")).expect("card 1 layout").0;
    let r2 = dark_rt.presented(&format!("{k2}-shell")).expect("card 2 layout").0;
    assert!((r0[2] - TOAST_BANNER_WIDTH_DIP).abs() < 0.5, "card 0 width={}", r0[2]);
    assert!((r1[2] - TOAST_BANNER_WIDTH_DIP).abs() < 0.5, "card 1 width={}", r1[2]);
    assert!(
        ((r1[1] - (r0[1] + r0[3])) - TOAST_BANNER_STACK_GAP_DIP).abs() < 1.0,
        "gap 0->1 must be 10 DIP, got {}",
        r1[1] - (r0[1] + r0[3])
    );
    assert!(
        ((r2[1] - (r1[1] + r1[3])) - TOAST_BANNER_STACK_GAP_DIP).abs() < 1.0,
        "gap 1->2 must be 10 DIP, got {}",
        r2[1] - (r1[1] + r1[3])
    );
    // Assert every body text element stays strictly inside its card shell (0 descender clip).
    for (idx, (k, card_r)) in [(k0, r0), (k1, r1), (k2, r2)].into_iter().enumerate() {
        let body_r = dark_rt
            .presented(&format!("{k}-body"))
            .expect("body layout")
            .0;
        assert!(
            body_r[1] + body_r[3] <= card_r[1] + card_r[3] - 4.0,
            "card {idx} body bottom ({}) clipped near card bottom ({})",
            body_r[1] + body_r[3],
            card_r[1] + card_r[3]
        );
    }

    let (dpw, dph) = ((dw_dip * scale).round() as u32, (dh_dip * scale).round() as u32);
    let dark_target = Offscreen::new(&gpu.device, dpw, dph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &dark_target,
        &mut dark_rt,
    );
    let dark_px = dark_target.read(&gpu.device);
    save_png("toast_banner_dark_stack_hover.png", dpw, dph, &dark_px);

    // -----------------------------------------------------------------------
    // 3. Light 3-Card Stack + Hover Close Pill over Warm Bright Backdrop
    // -----------------------------------------------------------------------
    let light_stack = build_demo_stack_state(false, false, UiLocale::EnUs, true);
    let (lw_dip, lh_dip) = light_stack.window_size_dip();
    let mut light_rt = Runtime::new(
        light_stack,
        |s: &ToastBannerState, cx: &mut Cx<ToastBannerState>| {
            let rects = s.backdrop_card_rects_dip();
            el().w_full()
                .h_full()
                .child(light_warm_backdrop())
                .child(simulated_host_backdrop_for_cards(&rects, false))
                .child(toast_banner_view(s, cx))
        },
        (lw_dip, lh_dip),
        Env::new(false, scale),
    );
    light_rt.frame(0.0);
    light_rt.frame(1.0 / 60.0);
    light_rt.state.snap_all_active();
    let (lw_dip, lh_dip) = light_rt.state.window_size_dip();
    light_rt.set_viewport((lw_dip, lh_dip), scale);
    light_rt.frame(2.0 / 60.0);

    let (lpw, lph) = ((lw_dip * scale).round() as u32, (lh_dip * scale).round() as u32);
    let light_target = Offscreen::new(&gpu.device, lpw, lph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &light_target,
        &mut light_rt,
    );
    let light_px = light_target.read(&gpu.device);
    save_png("toast_banner_light_stack_hover.png", lpw, lph, &light_px);

    // -----------------------------------------------------------------------
    // 4. Reduce Transparency (Dark + Light) High-Contrast Opaque Matte QA
    //    (Zero HostBackdrop — cards rely purely on >= 0.98 matte fill + crisp bezel)
    // -----------------------------------------------------------------------
    let rt_dark_state = build_demo_stack_state(true, true, UiLocale::ZhCn, true);
    let (rtd_w, rtd_h) = rt_dark_state.window_size_dip();
    let mut rt_dark_rt = Runtime::new(
        rt_dark_state,
        |s: &ToastBannerState, cx: &mut Cx<ToastBannerState>| {
            el().w_full()
                .h_full()
                .child(dark_wallpaper_backdrop())
                .child(toast_banner_view(s, cx))
        },
        (rtd_w, rtd_h),
        Env::new(true, scale),
    );
    rt_dark_rt.frame(0.0);
    rt_dark_rt.frame(1.0 / 60.0);
    rt_dark_rt.state.snap_all_active();
    let (rtd_w, rtd_h) = rt_dark_rt.state.window_size_dip();
    rt_dark_rt.set_viewport((rtd_w, rtd_h), scale);
    rt_dark_rt.frame(2.0 / 60.0);
    let (rtd_pw, rtd_ph) = ((rtd_w * scale).round() as u32, (rtd_h * scale).round() as u32);
    let rtd_target = Offscreen::new(&gpu.device, rtd_pw, rtd_ph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &rtd_target,
        &mut rt_dark_rt,
    );
    let rtd_px = rtd_target.read(&gpu.device);

    let rt_light_state = build_demo_stack_state(false, true, UiLocale::EnUs, true);
    let (rtl_w, rtl_h) = rt_light_state.window_size_dip();
    let mut rt_light_rt = Runtime::new(
        rt_light_state,
        |s: &ToastBannerState, cx: &mut Cx<ToastBannerState>| {
            el().w_full()
                .h_full()
                .child(light_warm_backdrop())
                .child(toast_banner_view(s, cx))
        },
        (rtl_w, rtl_h),
        Env::new(false, scale),
    );
    rt_light_rt.frame(0.0);
    rt_light_rt.frame(1.0 / 60.0);
    rt_light_rt.state.snap_all_active();
    let (rtl_w, rtl_h) = rt_light_rt.state.window_size_dip();
    rt_light_rt.set_viewport((rtl_w, rtl_h), scale);
    rt_light_rt.frame(2.0 / 60.0);
    let (rtl_pw, rtl_ph) = ((rtl_w * scale).round() as u32, (rtl_h * scale).round() as u32);
    let rtl_target = Offscreen::new(&gpu.device, rtl_pw, rtl_ph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &rtl_target,
        &mut rt_light_rt,
    );
    let rtl_px = rtl_target.read(&gpu.device);

    // Stitch Dark + Light Reduce Transparency side-by-side into one crisp comparison sheet.
    let cmp_w = rtd_pw + rtl_pw;
    let cmp_h = rtd_ph.max(rtl_ph);
    let mut cmp_buf = vec![0u8; (cmp_w as usize) * (cmp_h as usize) * 4];
    for y in 0..rtd_ph as usize {
        let src = y * (rtd_pw as usize) * 4;
        let dst = y * (cmp_w as usize) * 4;
        cmp_buf[dst..dst + (rtd_pw as usize) * 4]
            .copy_from_slice(&rtd_px[src..src + (rtd_pw as usize) * 4]);
    }
    for y in 0..rtl_ph as usize {
        let src = y * (rtl_pw as usize) * 4;
        let dst = (y * (cmp_w as usize) + (rtd_pw as usize)) * 4;
        cmp_buf[dst..dst + (rtl_pw as usize) * 4]
            .copy_from_slice(&rtl_px[src..src + (rtl_pw as usize) * 4]);
    }
    save_png(
        "toast_banner_reduce_transparency_dark_light.png",
        cmp_w,
        cmp_h,
        &cmp_buf,
    );
}
