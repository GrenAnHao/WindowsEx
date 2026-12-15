use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::colors::srgb_rgba;
use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
    ControlCenterState, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks, DockItemState, DockState,
    DownloadsStackViewState, MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarState,
    POPOVER_SHADOW_MARGIN_DIP, PopoverCallbacks, PopoverContent, PopoverMenuItem, PopoverState,
    SpotlightCallbacks, SpotlightResultItem, SpotlightState, UiLocale, apps_launcher_view,
    dock_view, menubar_poll, menubar_view, popover_view, spotlight_view,
};

use crate::helpers::*;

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
        media_artwork: None,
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
        media_artwork: None,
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
