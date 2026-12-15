use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::{
    ControlCenterState, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarState, MenuBarTriggerKind, PopoverCallbacks,
    PopoverContent, PopoverState, RecycleBinViewState, SPOTLIGHT_CORNER_RADIUS_DIP,
    SPOTLIGHT_WIDTH_DIP, SpotlightCallbacks, SpotlightResultItem, SpotlightState, UiLocale,
    build_apple_menu_items, build_window_menu_items, compute_popover_size_dip,
    compute_spotlight_height_dip, dock_poll, dock_view, menubar_view, popover_view, spotlight_view,
};

use crate::helpers::*;

#[test]
fn render_phase3_gpu_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping GPU snapshots (no headless GPU adapter)");
        return;
    };
    let out_dir = snapshot_output_dir("shell-ui-snapshots");
    let scale = 2.0_f32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // =========================================================================
    // 1. p3_control_center_zh_dark.png
    //    Direct 1-to-1 comparison against user's Image 2 (`media_1795660320342_b6f9a746.jpg`):
    //    Top-right slice of dark Windows 11 screen with clean Chinese MenuBar +
    //    Sequoia Bento Control Center (`we never beat` / `秋落雨`, `CPU 2%`, `MEM 31%`).
    // =========================================================================
    {
        let cc_content = PopoverContent::ControlCenter(ControlCenterState {
            volume_percent: 68,
            is_muted: false,
            media_title: Some("we never beat".to_string()),
            media_artist: Some("秋落雨".to_string()),
            media_artwork: None,
            media_is_playing: false,
            cpu_percent: 2,
            memory_percent: 31,
            dock_auto_hide: true,
            desktop_icons_visible: false,
            locale: UiLocale::ZhCn,
            ..Default::default()
        });
        let (_, ch) = compute_popover_size_dip(&cc_content);

        let scene_w = 392.0_f32;
        let pw = (scene_w * scale) as u32;

        // Render full 1440 DIP MenuBar and crop rightmost 392 DIP (matching Image 2's top-right screen crop!)
        let full_bar_w_dip = 1440.0_f32;
        let full_bar_w_px = (full_bar_w_dip * scale) as u32;
        let bar_h_px = (MENUBAR_HEIGHT_DIP * scale) as u32;
        let bar_state = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "rune-mac-shell".to_string(),
            active_trigger: Some(MenuBarTriggerKind::ControlCenter),
            tray_items: demo_tray_items(),
            tray_expanded: false,
            volume_percent: 68,
            is_muted: false,
            battery_percent: None,
            is_charging: false,
            memory_percent: 31,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            backdrop_mode: MenuBarBackdropMode::FrostedBar,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let bar_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut bar_rt = Runtime::new(
            bar_state,
            bar_view,
            (full_bar_w_dip, MENUBAR_HEIGHT_DIP),
            Env::new(true, scale),
        );
        let bar_target = Offscreen::new(&gpu.device, full_bar_w_px, bar_h_px);
        bar_rt.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &bar_target, &mut bar_rt);
        let full_bar_px = bar_target.read(&gpu.device);
        let mut bar_px = Vec::with_capacity((pw * bar_h_px * 4) as usize);
        let x_offset = (full_bar_w_px - pw) as usize;
        for y in 0..bar_h_px as usize {
            let row_start = (y * full_bar_w_px as usize + x_offset) * 4;
            bar_px.extend_from_slice(&full_bar_px[row_start..row_start + (pw as usize) * 4]);
        }

        // Below MenuBar: Control Center anchored at `right = 8 DIP`, `top = 6 DIP` over dark app screen
        let body_h_dip = 6.0 + ch + 20.0;
        let body_h_px = (body_h_dip * scale) as u32;
        let mut pop_state = PopoverState::new(cc_content, PopoverCallbacks::default());
        pop_state.snap_open_settled();

        fn dark_cc_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            let (cw, ch) = s.size_dip();
            let radius = s.corner_radius_dip();
            let cc_x = 392.0 - 8.0 - cw;
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(simulated_host_backdrop(cc_x, 6.0, cw, ch, radius, true))
                // Tight `(cw, ch)` PopoverWindow box — proves ZERO rectangular HWND shadow halo!
                .child(
                    el().absolute(cc_x, 6.0)
                        .size(cw, ch)
                        .child(popover_view(s, cx)),
                )
        }
        let mut pop_rt = Runtime::new(
            pop_state,
            dark_cc_view,
            (scene_w, body_h_dip),
            Env::new(true, scale),
        );
        let pop_target = Offscreen::new(&gpu.device, pw, body_h_px);
        pop_rt.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &pop_target, &mut pop_rt);
        let pop_px = pop_target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&bar_px, pw, bar_h_px, &pop_px, body_h_px, 0, [9, 10, 14, 255]);
        write_png(
            &out_dir.join("p3_control_center_zh_dark.png"),
            out_w,
            out_h,
            &combined,
        );
    }

    // =========================================================================
    // 2. p3_control_center_en_wallpaper.png
    //    English Control Center over colorful Sequoia wallpaper:
    //    Left: Unmuted 72% + Playing ("Midnight City"), Right: Muted (72% dimmed fill) + Not Playing!
    // =========================================================================
    {
        fn wall_pop_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            const PAD: f32 = 22.0;
            let (cw, ch) = s.size_dip();
            let radius = s.corner_radius_dip();
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(simulated_host_backdrop(PAD, PAD, cw, ch, radius, false))
                .child(
                    el().absolute(PAD, PAD)
                        .size(cw, ch)
                        .child(popover_view(s, cx)),
                )
        }

        let render_cc_panel = |renderer: &mut Renderer, state: ControlCenterState| -> (u32, u32, Vec<u8>) {
            let content = PopoverContent::ControlCenter(state);
            let (cw, ch) = compute_popover_size_dip(&content);
            const PAD: f32 = 22.0;
            let (w_dip, h_dip) = (cw + PAD * 2.0, ch + PAD * 2.0);
            let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
            let mut pop = PopoverState::new(content, PopoverCallbacks::default());
            pop.snap_open_settled();
            let mut rt = Runtime::new(pop, wall_pop_view, (w_dip, h_dip), Env::new(true, scale));
            let target = Offscreen::new(&gpu.device, pw, ph);
            rt.frame(0.0);
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        };

        let (lw, lh, left_px) = render_cc_panel(
            &mut renderer,
            ControlCenterState {
                volume_percent: 72,
                is_muted: false,
                media_title: Some("Midnight City".to_string()),
                media_artist: Some("M83 — Hurry Up, We're Dreaming".to_string()),
                media_artwork: None,
                media_is_playing: true,
                cpu_percent: 18,
                memory_percent: 42,
                dock_auto_hide: true,
                desktop_icons_visible: true,
                locale: UiLocale::EnUs,
                ..Default::default()
            },
        );
        let (rw, rh, right_px) = render_cc_panel(
            &mut renderer,
            ControlCenterState {
                volume_percent: 0,
                is_muted: true,
                media_title: None,
                media_artist: None,
                media_artwork: None,
                media_is_playing: false,
                cpu_percent: 6,
                memory_percent: 38,
                dock_auto_hide: false,
                desktop_icons_visible: false,
                locale: UiLocale::EnUs,
                ..Default::default()
            },
        );

        let (out_w, out_h, combined) =
            hstack_rgba((lw, lh, &left_px), (rw, rh, &right_px), 6, [18, 20, 28, 255]);
        write_png(
            &out_dir.join("p3_control_center_en_wallpaper.png"),
            out_w,
            out_h,
            &combined,
        );
    }

    // =========================================================================
    // 3. p3_menubar_zh.png
    //    Clean macOS MenuBar (`1440x28` @ 2x) stacked:
    //    Top = Chinese MenuBar over dark app backdrop (muted icon tint, zero grey boxes!)
    //    Bottom = Chinese MenuBar over Sequoia wallpaper (unmuted + battery, zero grey boxes!)
    // =========================================================================
    {
        let (w_dip, h_dip) = (1440.0_f32, MENUBAR_HEIGHT_DIP);
        let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
        let target = Offscreen::new(&gpu.device, pw, ph);

        let dark_bar = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "rune-mac-shell — popover.rs".to_string(),
            active_trigger: None,
            tray_items: demo_tray_items(),
            tray_expanded: false,
            volume_percent: 68,
            is_muted: true,
            battery_percent: None,
            is_charging: false,
            memory_percent: 31,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let dark_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut rt_dark = Runtime::new(dark_bar, dark_view, (w_dip, h_dip), Env::new(true, scale));
        rt_dark.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_dark);
        let top_px = target.read(&gpu.device);

        let wall_bar = MenuBarState {
            active_app_name: String::new(), // Renders localized "桌面"
            active_window_title: String::new(),
            active_trigger: Some(MenuBarTriggerKind::WindowMenu),
            tray_items: demo_tray_items(),
            tray_expanded: false,
            volume_percent: 72,
            is_muted: false,
            battery_percent: Some(88),
            is_charging: true,
            memory_percent: 31,
            clock_text: "11月26日 周四 10:31".to_string(),
            dark: true,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let wall_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut rt_wall = Runtime::new(wall_bar, wall_view, (w_dip, h_dip), Env::new(true, scale));
        rt_wall.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_wall);
        let bot_px = target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&top_px, pw, ph, &bot_px, ph, 8, [8, 9, 12, 255]);
        write_png(&out_dir.join("p3_menubar_zh.png"), out_w, out_h, &combined);

        // 3b. p3_menubar_dnd_en.png — Do Not Disturb active moon glyph left of English clock
        let dnd_bar = MenuBarState {
            active_app_name: "Finder".to_string(),
            active_window_title: "Desktop".to_string(),
            tray_items: demo_tray_items(),
            volume_percent: 68,
            is_muted: false,
            memory_percent: 31,
            clock_text: "Thu Nov 26  10:31".to_string(),
            do_not_disturb: true,
            dark: true,
            locale: UiLocale::EnUs,
            ..Default::default()
        };
        let mut rt_dnd = Runtime::new(dnd_bar, wall_view, (w_dip, h_dip), Env::new(true, scale));
        rt_dnd.frame(0.0);
        assert!(rt_dnd.find("menubar-dnd-moon").is_some());
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_dnd);
        let dnd_px = target.read(&gpu.device);
        write_png(&out_dir.join("p3_menubar_dnd_en.png"), pw, ph, &dnd_px);
    }

    // =========================================================================
    // 4. p3_popover_menu_zh.png
    //    Chinese Apple menu + Chinese Window menu side-by-side (`12 DIP` squircle,
    //    hover pill, checkmarks, shortcuts, `#FF5F57` destructive actions, zero truncation).
    // =========================================================================
    {
        fn menu_pop_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
            const PAD: f32 = 22.0;
            let (mw, mh) = s.size_dip();
            let r = s.corner_radius_dip();
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(simulated_host_backdrop(PAD, PAD, mw, mh, r, false))
                .child(
                    el().absolute(PAD, PAD)
                        .size(mw, mh)
                        .child(popover_view(s, cx)),
                )
        }

        let render_menu_panel = |renderer: &mut Renderer,
                                 content: PopoverContent,
                                 hover_key: Option<&'static str>,
                                 scene_h_dip: f32|
         -> (u32, u32, Vec<u8>) {
            let (mw, _) = compute_popover_size_dip(&content);
            const PAD: f32 = 22.0;
            let w_dip = mw + PAD * 2.0;
            let h_dip = scene_h_dip + PAD * 2.0;
            let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
            let mut pop = PopoverState::new(content, PopoverCallbacks::default());
            pop.snap_open_settled();
            let mut rt = Runtime::new(pop, menu_pop_view, (w_dip, h_dip), Env::new(true, scale));
            let target = Offscreen::new(&gpu.device, pw, ph);
            rt.frame(0.0);
            if let Some(key) = hover_key
                && let Some((hx, hy)) = rt.find(key)
            {
                rt.pointer_move(hx, hy);
                rt.frame(1.0 / 60.0);
            }
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        };

        let apple_menu = PopoverContent::Menu {
            title: None,
            items: build_apple_menu_items(UiLocale::ZhCn, true),
        };
        let window_menu = PopoverContent::Menu {
            title: Some("Cursor".to_string()),
            items: build_window_menu_items(UiLocale::ZhCn, true, true),
        };
        let (_, ah) = compute_popover_size_dip(&apple_menu);
        let (_, mh) = compute_popover_size_dip(&window_menu);
        let common_h = ah.max(mh);

        let (lw, lh, left_px) =
            render_menu_panel(&mut renderer, apple_menu, Some("popover-item-apple:settings"), common_h);
        let (rw, rh, right_px) =
            render_menu_panel(&mut renderer, window_menu, Some("popover-item-win:tile_right"), common_h);

        let (out_w, out_h, combined) =
            hstack_rgba((lw, lh, &left_px), (rw, rh, &right_px), 6, [18, 20, 28, 255]);
        write_png(
            &out_dir.join("p3_popover_menu_zh.png"),
            out_w,
            out_h,
            &combined,
        );
    }

    // =========================================================================
    // 5. p3_spotlight_zh.png
    //    Chinese Spotlight Search (`620 DIP`):
    //    Top: Empty focused search bar showing localized placeholder `聚焦搜索应用、窗口或计算...`
    //    Bottom: Active `24 * 24` -> `= 576` + `按 Enter 复制` + Chinese ranked categories!
    // =========================================================================
    {
        const PAD: f32 = 24.0;
        let w_dip = SPOTLIGHT_WIDTH_DIP + PAD * 2.0;
        let pw = (w_dip * scale) as u32;

        fn dark_spotlight_view(s: &SpotlightState, cx: &mut Cx<SpotlightState>) -> El {
            const PAD: f32 = 24.0;
            let h = s.height_dip();
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(simulated_host_backdrop(
                    PAD,
                    PAD,
                    SPOTLIGHT_WIDTH_DIP,
                    h,
                    SPOTLIGHT_CORNER_RADIUS_DIP,
                    true,
                ))
                .child(
                    el().absolute(PAD, PAD)
                        .size(SPOTLIGHT_WIDTH_DIP, h)
                        .child(spotlight_view(s, cx)),
                )
        }

        let empty_sp = SpotlightState::new(SpotlightCallbacks::default());
        let empty_h = compute_spotlight_height_dip(&empty_sp);
        let empty_total_h = empty_h + PAD * 2.0;
        let empty_ph = (empty_total_h * scale) as u32;
        let mut rt_empty = Runtime::new(
            empty_sp,
            dark_spotlight_view,
            (w_dip, empty_total_h),
            Env::new(true, scale),
        );
        let empty_target = Offscreen::new(&gpu.device, pw, empty_ph);
        rt_empty.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &empty_target, &mut rt_empty);
        let empty_px = empty_target.read(&gpu.device);

        let mut active_sp = SpotlightState::new(SpotlightCallbacks::default());
        active_sp.set_query("24 * 24");
        active_sp.set_results(
            vec![
                SpotlightResultItem::with_straight_rgba(
                    "cursor",
                    "Cursor",
                    "打开的窗口",
                    96,
                    96,
                    make_demo_icon_rgba([44, 48, 62], [18, 20, 28], [116, 210, 255], 2),
                ),
                SpotlightResultItem::with_straight_rgba(
                    "calc",
                    "计算器",
                    "应用程序",
                    96,
                    96,
                    make_demo_icon_rgba([255, 168, 54], [224, 118, 22], [255, 252, 244], 1),
                ),
                SpotlightResultItem::with_straight_rgba(
                    "terminal",
                    "Windows 终端",
                    "打开的窗口",
                    96,
                    96,
                    make_demo_icon_rgba([52, 56, 68], [24, 26, 32], [108, 236, 146], 1),
                ),
                SpotlightResultItem::with_straight_rgba(
                    "settings",
                    "系统设置",
                    "应用程序",
                    96,
                    96,
                    make_demo_icon_rgba([144, 152, 168], [86, 92, 106], [238, 242, 248], 3),
                ),
                SpotlightResultItem::new("lock", "锁定屏幕", "系统命令"),
            ],
            Some("576".to_string()),
        );
        let active_h = compute_spotlight_height_dip(&active_sp);
        let active_total_h = active_h + PAD * 2.0;
        let active_ph = (active_total_h * scale) as u32;
        let mut rt_active = Runtime::new(
            active_sp,
            dark_spotlight_view,
            (w_dip, active_total_h),
            Env::new(true, scale),
        );
        let active_target = Offscreen::new(&gpu.device, pw, active_ph);
        rt_active.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, 
            &gpu.device,
            &gpu.queue,
            &active_target,
            &mut rt_active,
        );
        let active_px = active_target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&empty_px, pw, empty_ph, &active_px, active_ph, 6, [8, 9, 12, 255]);
        write_png(&out_dir.join("p3_spotlight_zh.png"), out_w, out_h, &combined);
    }
}

#[test]
fn render_dock_bug3_gpu_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping Bug 3 Dock GPU snapshots (no headless GPU adapter)");
        return;
    };
    let out_dir = snapshot_output_dir("shell-ui-dock-bug3");
    let scale = 2.0_f32;
    let w_dip = 720.0_f32;
    let h_dip = DOCK_WINDOW_HEIGHT_DIP;
    let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    let build_state = || {
        let mut items = demo_dock_items();
        // Mix in a wide 256x144 Terminal icon so both wide and square icons render together.
        let mut wide_term = DockItemState::with_straight_rgba(
            "terminal",
            "Terminal",
            256,
            144,
            make_wide_terminal_rgba(256, 144),
        );
        wide_term.is_pinned = true;
        wide_term.is_running = true;
        items[3] = wide_term;

        let mut trash = RecycleBinViewState {
            is_empty: false,
            item_count: 5,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        // Non-square tall 128x256 Recycle Bin icon — must render at 1:1 aspect ratio, centered!
        trash.set_straight_rgba(128, 256, make_tall_recycle_bin_rgba(128, 256));

        let mut st = DockState::new(items, DockCallbacks::default(), (w_dip, h_dip));
        st.set_recycle_bin(trash);
        st
    };

    fn dark_dock_scene_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
        let b = s.current_resting_bounds();
        el().w_full()
            .h_full()
            .child(dark_app_backdrop())
            .child(
                simulated_host_backdrop(b.x, b.y, b.width, b.height, b.radius, true)
                    .live_rect(s.pill_rect_live()),
            )
            .child(dock_view(s, cx))
    }

    fn wallpaper_dock_scene_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
        let b = s.current_resting_bounds();
        el().w_full()
            .h_full()
            .child(wallpaper_backdrop())
            .child(
                simulated_host_backdrop(b.x, b.y, b.width, b.height, b.radius, false)
                    .live_rect(s.pill_rect_live()),
            )
            .child(dock_view(s, cx))
    }

    type DockSceneViewFn = fn(&DockState, &mut Cx<DockState>) -> El;
    let scenes: [(bool, DockSceneViewFn, &str); 2] = [
        (true, dark_dock_scene_view, "dock_bug3_resting_and_hovered_dark.png"),
        (
            false,
            wallpaper_dock_scene_view,
            "dock_bug3_resting_and_hovered_wallpaper.png",
        ),
    ];

    for (dark_scene, scene_view, filename) in scenes {
        let target = Offscreen::new(&gpu.device, pw, ph);

        // Top panel: Resting Dock
        let mut rt_rest = Runtime::new(build_state(), scene_view, (w_dip, h_dip), Env::new(true, scale));
        rt_rest.poll = Some(dock_poll);
        rt_rest.frame(0.0);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_rest);
        let rest_px = target.read(&gpu.device);

        // Verify GPU-rendered tall 128x256 Recycle Bin did NOT stretch horizontally across the 44 DIP slot!
        if dark_scene {
            let trash_rect = rt_rest.presented("dock-img-recycle-bin").expect("trash rect").0;
            let x0 = (trash_rect[0] * scale).round() as u32;
            let y0 = (trash_rect[1] * scale).round() as u32;
            let rw = (trash_rect[2] * scale).round() as u32;
            let rh = (trash_rect[3] * scale).round() as u32;
            // Sample mid-height row of the rendered Recycle Bin slot: outer left/right 15% of slot
            // must remain dark glass background (not bright wastebasket white/grey!), while center
            // columns contain bright wastebasket pixels (proving 1:1 tall aspect ratio, zero stretch).
            let mid_y = y0 + rh / 2;
            let sample_luma = |px: u32| -> u32 {
                let idx = ((mid_y * pw + px) * 4) as usize;
                (rest_px[idx] as u32 + rest_px[idx + 1] as u32 + rest_px[idx + 2] as u32) / 3
            };
            let left_margin_luma = sample_luma(x0 + rw / 10);
            let right_margin_luma = sample_luma(x0 + rw - 1 - rw / 10);
            let center_luma = sample_luma(x0 + rw / 2);
            assert!(
                center_luma > left_margin_luma + 50 && center_luma > right_margin_luma + 50,
                "128x256 Recycle Bin appeared stretched across slot: left={left_margin_luma}, center={center_luma}, right={right_margin_luma}"
            );
        }

        // Bottom panel: Hovered fisheye Dock (hovering Terminal & Recycle Bin neighborhood)
        let mut rt_hov = Runtime::new(build_state(), scene_view, (w_dip, h_dip), Env::new(true, scale));
        rt_hov.poll = Some(dock_poll);
        rt_hov.frame(0.0);
        let rest_dot_y = rt_hov.presented("dock-dot-terminal").expect("dot rest").0[1];
        let (hx, hy) = rt_hov.find("dock-btn-music").expect("find music icon");
        rt_hov.pointer_move(hx, hy);
        for _ in 0..45 {
            rt_hov.frame(1.0 / 60.0);
        }
        // Verify straight running-dot baseline under fisheye hover.
        for key in [
            "dock-dot-explorer",
            "dock-dot-cursor",
            "dock-dot-edge",
            "dock-dot-terminal",
            "dock-dot-music",
        ] {
            let dot_y = rt_hov.presented(key).expect(key).0[1];
            assert!(
                (dot_y - rest_dot_y).abs() < 0.05,
                "running dot {key} shifted off flat baseline during fisheye: rest={rest_dot_y}, hovered={dot_y}"
            );
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_hov);
        let hov_px = target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&rest_px, pw, ph, &hov_px, ph, 8, [10, 11, 16, 255]);
        write_png(&out_dir.join(filename), out_w, out_h, &combined);
    }
}

#[test]
fn menubar_fullscreen_slide_is_animated_not_instant() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    let bar_state = MenuBarState {
        active_app_name: "Finder".to_string(),
        active_window_title: "Documents".to_string(),
        volume_percent: 65,
        memory_percent: 42,
        clock_text: "11月26日 周四 10:31".to_string(),
        backdrop_mode: MenuBarBackdropMode::FrostedBar,
        dark: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let (w_dip, h_dip) = (1280.0_f32, MENUBAR_HEIGHT_DIP);
    let pw = w_dip as u32;
    let ph = h_dip as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);
    let mut rt = Runtime::new(bar_state, menubar_view, (w_dip, h_dip), Env::new(true, 1.0));
    rt.set_transparent(true);
    rt.frame(0.0);

    let measure_alpha_and_centroid = |px: &[u8]| -> (f64, f64) {
        let mut sum_a = 0.0_f64;
        let mut sum_ya = 0.0_f64;
        for y in 0..ph {
            for x in 0..pw {
                let a = px[((y * pw + x) * 4 + 3) as usize] as f64;
                sum_a += a;
                sum_ya += (y as f64 + 0.5) * a;
            }
        }
        let centroid_y = if sum_a > 1e-3 { sum_ya / sum_a } else { -1.0 };
        (sum_a, centroid_y)
    };

    // 1. Resting bar occupies full 28 DIP band centered near y ~ 14.
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (rest_alpha, rest_cy) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(rest_alpha > 1_000_000.0, "resting FrostedBar alpha unexpectedly low: {rest_alpha}");

    // 2. Enter fullscreen: at ~83ms (5 frames) MenuBar is mid-slide & mid-fade, not gone instantly.
    rt.update(|s, _| s.set_fullscreen_hidden(true));
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (mid_hide_alpha, mid_hide_cy) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        mid_hide_alpha > 10_000.0 && mid_hide_alpha < rest_alpha * 0.90,
        "fullscreen hide must animate rather than snap: rest={rest_alpha}, mid={mid_hide_alpha}"
    );
    assert!(
        mid_hide_cy < rest_cy - 1.5,
        "fullscreen hide must slide upward: rest_cy={rest_cy:.2}, mid_cy={mid_hide_cy:.2}"
    );

    // 3. Settled (~0.67s): MenuBar has slid out & faded away cleanly.
    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (settled_hide_alpha, _) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        settled_hide_alpha < mid_hide_alpha * 0.10,
        "fullscreen hide did not settle near zero: mid={mid_hide_alpha}, settled={settled_hide_alpha}"
    );

    // 4. Exit fullscreen: mid-show (~83ms) slides/fades back in before settling to resting alpha.
    rt.update(|s, _| s.set_fullscreen_hidden(false));
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (mid_show_alpha, _) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        mid_show_alpha > settled_hide_alpha + 10_000.0 && mid_show_alpha < rest_alpha * 0.95,
        "fullscreen show must animate back in: settled={settled_hide_alpha}, mid_show={mid_show_alpha}, rest={rest_alpha}"
    );

    for _ in 0..35 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let (settled_show_alpha, settled_show_cy) = measure_alpha_and_centroid(&target.read(&gpu.device));
    assert!(
        settled_show_alpha >= rest_alpha * 0.95 && (settled_show_cy - rest_cy).abs() < 0.5,
        "fullscreen show must settle cleanly at rest pose: rest=({rest_alpha}, {rest_cy:.2}), final=({settled_show_alpha}, {settled_show_cy:.2})"
    );
}
