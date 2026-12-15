use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
    ControlCenterState, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState, DockState,
    DownloadsStackViewState, MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarState,
    MenuBarTriggerKind, MenuConfirmFlashPhase, POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks,
    PopoverContent, PopoverState, TrayIconViewItem, UiLocale, apps_launcher_view,
    build_apple_menu_items, dock_view, menubar_poll, menubar_view, popover_view,
};

use crate::helpers::*;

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
            media_artwork: None,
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
                media_artwork: None,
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
