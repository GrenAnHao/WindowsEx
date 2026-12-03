use super::*;
use crate::chrome::sidebar::{MacSidebar, MacSidebarItem};
use rune::{Cx, Env, Runtime};

#[test]
fn window_configs_traffic_lights_and_utility_panel_match_macos27_metrics() {
    assert_eq!(TrafficLightSize::Standard.frame_dip(), (68.0, 14.0));
    assert_eq!(TrafficLightSize::Standard.gap_dip(), 9.0);
    assert_eq!(TrafficLightSize::Standard.trailing_pad_dip(), 8.0);
    assert_eq!(TrafficLightSize::Utility.frame_dip(), (44.0, 10.0));
    assert_eq!(TrafficLightSize::Utility.gap_dip(), 7.0);
    assert_eq!(TrafficLightSize::Utility.trailing_pad_dip(), 0.0);

    // Separate Light/Dark gem tones (`T1-P0-06`).
    assert_eq!(
        MacTrafficLights::official_gem_hexes(false, true),
        (0xFA9891, 0xFFDA66, 0xADE392)
    );
    assert_eq!(
        MacTrafficLights::official_gem_hexes(true, true),
        (0xF06E6A, 0xFFCD30, 0x58C73B)
    );
    assert_eq!(
        MacTrafficLights::official_gem_hexes(true, false),
        (0x3A3A3A, 0x3A3A3A, 0x3A3A3A)
    );

    // Bar heights including `Default + Title + Sidebar = 52pt` (`T1-P1-03`).
    assert_eq!(
        WindowChromeConfig::Default { show_title: true }.total_header_height_dip(false),
        31.0
    );
    assert_eq!(
        WindowChromeConfig::Default { show_title: true }.total_header_height_dip(true),
        52.0
    );
    assert_eq!(
        WindowChromeConfig::Default { show_title: false }.total_header_height_dip(false),
        30.0
    );
    assert_eq!(
        WindowChromeConfig::UnifiedCompactToolbar.total_header_height_dip(false),
        40.0
    );
    assert_eq!(
        WindowChromeConfig::UnifiedCompactToolbar.total_header_height_dip(true),
        46.0
    );
    assert_eq!(
        WindowChromeConfig::UnifiedToolbar.total_header_height_dip(false),
        52.0
    );
    assert_eq!(
        WindowChromeConfig::ExpandedToolbar.total_header_height_dip(false),
        75.0
    );

    struct State {
        closed: usize,
        active_tab: usize,
    }

    fn view(s: &State, _: &mut Cx<State>) -> El {
        let theme = MacTheme::dark();
        let sidebar = MacSidebar::new()
            .top_inset(46.0)
            .item(MacSidebarItem::new("home", "Home").icon(&MacIcon::STAR).selected(true))
            .build(&theme);

        let win = MacWindowChrome::new(WindowChromeConfig::UnifiedCompactToolbar)
            .key("demo-win")
            .title("Inspector")
            .document_icon(&MacIcon::DOC)
            .edited(true)
            .traffic_lights(
                MacTrafficLights::new()
                    .key("win-lights")
                    .on_close(|st: &mut State, _| st.closed += 1),
            )
            .sidebar(sidebar)
            .toolbar_trailing(
                MacToolbarGroup::new()
                    .key("tb-group-compact")
                    .compact(true)
                    .item(mac_toolbar_glass_button(
                        "tb-share",
                        &MacIcon::SHARE,
                        "Share",
                        false,
                        |_: &mut State, _| {},
                        &theme,
                    ))
                    .build(&theme),
            )
            .toolbar_trailing(
                MacToolbarGroup::new()
                    .key("tb-group-xl")
                    .compact(false)
                    .item(mac_toolbar_glass_button(
                        "tb-gear",
                        &MacIcon::GEAR,
                        "Settings",
                        false,
                        |_: &mut State, _| {},
                        &theme,
                    ))
                    .build(&theme),
            )
            .content(text("Body"))
            .size(560.0, 280.0)
            .build(&theme);

        let tab_bar = MacUtilityPanelTabBar::new()
            .key("util-tabs")
            .tab(
                MacUtilityPanelTab::new("tab-0", &MacIcon::SLIDERS_HORIZONTAL, "Controls")
                    .selected(s.active_tab == 0)
                    .on_press(|st: &mut State| st.active_tab = 0),
            )
            .tab(
                MacUtilityPanelTab::new("tab-1", &MacIcon::GEAR, "Settings")
                    .selected(s.active_tab == 1)
                    .on_press(|st: &mut State| st.active_tab = 1),
            );

        let util = MacUtilityPanel::new("Inspector")
            .key("util-panel")
            .tab_bar(tab_bar, &theme)
            .content(text("Details"))
            .size(300.0, 160.0)
            .build(&theme);

        col().w(600.0).gap(12.0).child(win).child(util)
    }

    let mut rt = Runtime::new(
        State {
            closed: 0,
            active_tab: 0,
        },
        view,
        (600.0, 500.0),
        Env::new(true, 1.5),
    );
    rt.frame(0.0);

    // Traffic lights strip is `68×14` with Close flush at left edge (`pad = [0, 8, 0, 0]`).
    let (lights_rect, _) = rt.presented("win-lights").expect("traffic lights");
    let (close_rect, _) = rt.presented("win-lights-close").expect("close dot");
    assert!((lights_rect[2] - 68.0).abs() < 1e-3);
    assert!((lights_rect[3] - 14.0).abs() < 1e-3);
    assert!(
        (close_rect[0] - lights_rect[0]).abs() < 0.2,
        "close dot must sit flush at x=0 inside 68pt strip: close={close_rect:?}, strip={lights_rect:?}"
    );

    // ToolbarGroup heights: Compact = 24.0pt, XL = 36.0pt (`T1-P1-04`).
    let (tb_c, _) = rt.presented("tb-group-compact").expect("compact group");
    let (tb_xl, _) = rt.presented("tb-group-xl").expect("xl group");
    assert!((tb_c[3] - 24.0).abs() < 0.2, "got {tb_c:?}");
    assert!((tb_xl[3] - 36.0).abs() < 0.2, "got {tb_xl:?}");

    // Utility panel titlebar exact 18.0pt height (`T1-P0-08`).
    let (util_tb, _) = rt.presented("util-panel-titlebar").expect("utility titlebar");
    assert!((util_tb[3] - 18.0).abs() < 0.2, "got {util_tb:?}");

    // Hover traffic lights strip -> close glyph fades in to visible opacity.
    rt.pointer_move(lights_rect[0] + 6.0, lights_rect[1] + 6.0);
    rt.frame(0.5);
    let (_, glyph_opacity) = rt
        .presented("win-lights-close-glyph")
        .expect("close glyph");
    assert!(glyph_opacity >= 0.95);

    // Clicking close button dispatches `on_close`.
    let (cx, cy) = rt.find("win-lights-close").expect("close dot");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.6);
    assert_eq!(rt.state.closed, 1);

    // Utility tab bar metrics (`220x30`, item `44x30`) & switching.
    let (bar_rect, _) = rt.presented("util-tabs").expect("utility tab bar");
    assert!((bar_rect[2] - 220.0).abs() < 1e-3);
    assert!((bar_rect[3] - 30.0).abs() < 1e-3);
    let (t1x, t1y) = rt.find("tab-1").expect("tab 1");
    rt.pointer_down(t1x, t1y);
    rt.pointer_up(t1x, t1y);
    rt.frame(0.7);
    assert_eq!(rt.state.active_tab, 1);
}

#[test]
fn traffic_lights_interaction_and_toolbar_native_helpers_build_cleanly() {
    // TrafficLightsInteractionState: group hover + ArmedOutside keeps glyphs visible.
    let mut st = TrafficLightsInteractionState::new();
    assert!(!st.glyphs_visible());
    st.on_button_down(TrafficLightButtonKind::Close, [7.0, 7.0]);
    assert!(st.glyphs_visible());
    assert!(st.is_button_pressed(TrafficLightButtonKind::Close));
    // Drag off close dot but stay inside 3-light group -> press un-arms, glyphs stay visible.
    assert_eq!(
        st.on_pointer_move([30.0, 7.0], false, true),
        PointerPhase::ArmedOutside
    );
    assert!(!st.is_button_pressed(TrafficLightButtonKind::Close));
    assert!(st.glyphs_visible());
    assert_eq!(st.on_pointer_up([30.0, 7.0], false, true), None);

    fn view(_: &(), _: &mut Cx<()>) -> El {
        let th = MacTheme::light();
        row()
            .gap(8.0)
            .child(MacToolbarSearch::new("tb-s-c", "").compact(true).focused(true).build(&th))
            .child(MacToolbarSearch::new("tb-s-xl", "Tahoe").compact(false).build(&th))
            .child(MacToolbarPopUp::new("tb-pop", "Sort").compact(true).build(&th))
            .child(
                MacToolbarPullDown::new("tb-pull", &MacIcon::SHARE, "Share")
                    .compact(false)
                    .build(&th),
            )
            .child(mac_toolbar_separator(false, false, &th))
            .child(MacUtilityPanelTabBar::five_default_tabs(2).key("five-tabs").build(&th))
    }
    let mut rt = Runtime::new((), view, (800.0, 100.0), Env::new(false, 1.5));
    rt.frame(0.0);
    assert!((rt.presented("tb-s-c").expect("compact search").0[3] - 24.0).abs() < 0.2);
    assert!((rt.presented("tb-s-xl").expect("xl search").0[3] - 36.0).abs() < 0.2);
    assert!((rt.presented("tb-pop").expect("popup").0[3] - 24.0).abs() < 0.2);
    assert!((rt.presented("tb-pull").expect("pulldown").0[3] - 36.0).abs() < 0.2);
    assert!((rt.presented("five-tabs").expect("5 tabs").0[2] - 220.0).abs() < 0.2);
}

#[test]
fn all_4_window_chrome_configs_and_inactive_utility_lights_render_cleanly() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let light = MacTheme::light();
        let dark_rt = MacTheme::dark()
            .with_reduce_transparency(true)
            .with_reduce_motion(true);
        let w0 = MacWindowChrome::new(WindowChromeConfig::Default { show_title: false })
            .key("win-default-notitle")
            .window_active(false)
            .size(280.0, 110.0)
            .build(&light);
        let w1 = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
            .key("win-default")
            .title("Document")
            .size(280.0, 110.0)
            .build(&light);
        let w2 = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
            .key("win-unified")
            .title("Unified")
            .subtitle("52pt bar")
            .size(280.0, 120.0)
            .build(&dark_rt);
        let w3 = MacWindowChrome::new(WindowChromeConfig::ExpandedToolbar)
            .key("win-expanded")
            .title("Expanded")
            .toolbar(
                MacToolbar::new().leading_group(
                    MacToolbarGroup::new()
                        .item(text("Filter"))
                        .separator()
                        .item(text("Sort")),
                    &dark_rt,
                ),
            )
            .size(280.0, 140.0)
            .build(&dark_rt);
        col().gap(8.0).child(w0).child(w1).child(w2).child(w3)
    }

    let mut rt = Runtime::new((), view, (320.0, 560.0), Env::new(false, 1.0));
    rt.frame(0.0);
    assert!((rt.presented("win-default-notitle-titlebar").expect("30pt").0[3] - 30.0).abs() < 1e-3);
    assert!((rt.presented("win-default-titlebar").expect("31pt").0[3] - 31.0).abs() < 1e-3);
    assert!((rt.presented("win-unified-unified-toolbar").expect("52pt").0[3] - 52.0).abs() < 1e-3);
    assert!((rt.presented("win-expanded-expanded-titlebar").expect("31pt").0[3] - 31.0).abs() < 1e-3);
    assert!((rt.presented("win-expanded-expanded-toolbar").expect("44pt").0[3] - 44.0).abs() < 1e-3);
}

#[test]
fn toolbar_title_never_overlaps_traffic_lights_or_trailing_controls() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let light = MacTheme::light();
        let dark = MacTheme::dark();
        let narrow = MacWindowChrome::new(WindowChromeConfig::Default { show_title: true })
            .key("win-narrow-default")
            .title("Default 31pt")
            .size(240.0, 110.0)
            .build(&light);
        let unified = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
            .key("win-unified-sb")
            .title("Unified 52pt")
            .sidebar(el().key("sb").w(152.0).h_full())
            .toolbar_trailing(el().key("seg-pill").w(116.0).h(26.0))
            .size(380.0, 120.0)
            .build(&dark);
        col().gap(8.0).child(narrow).child(unified)
    }

    let mut rt = Runtime::new((), view, (400.0, 280.0), Env::new(false, 1.0));
    rt.frame(0.0);

    let (lights, _) = rt
        .presented("win-narrow-default-lights-anchor")
        .expect("narrow lights");
    let (narrow_center, _) = rt
        .presented("win-narrow-default-titlebar-center")
        .expect("narrow title center");
    assert!(
        narrow_center[0] >= lights[0] + lights[2] - 0.5,
        "narrow title {:?} collided with traffic lights {:?}",
        narrow_center,
        lights
    );

    let (unified_center, _) = rt
        .presented("win-unified-sb-unified-toolbar-center")
        .expect("unified center");
    let (seg_pill, _) = rt.presented("seg-pill").expect("trailing pill");
    assert!(
        unified_center[0] >= 152.0,
        "unified title {:?} crossed into sidebar",
        unified_center
    );
    assert!(
        unified_center[0] + unified_center[2] <= seg_pill[0] + 0.5,
        "unified title {:?} collided with trailing control {:?}",
        unified_center,
        seg_pill
    );
}

#[test]
fn semantic_toolbar_islands_and_flat_utility_tabs_match_module1_metrics() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        let dark = MacTheme::dark();
        let win = MacWindowChrome::new(WindowChromeConfig::UnifiedToolbar)
            .key("island-win")
            .title("Tahoe Preview")
            .toolbar_leading(
                MacToolbarGroup::new()
                    .key("nav-pair")
                    .island_height()
                    .item(mac_toolbar_group_button(
                        "nav-back",
                        &MacIcon::CHEVRON_LEFT,
                        "Back",
                        false,
                        |_: &mut (), _| {},
                        &dark,
                    ))
                    .separator()
                    .item(mac_toolbar_group_button(
                        "nav-fwd",
                        &MacIcon::CHEVRON_RIGHT,
                        "Forward",
                        false,
                        |_: &mut (), _| {},
                        &dark,
                    ))
                    .build(&dark),
            )
            .toolbar_trailing(mac_toolbar_island_button(
                "isl-search",
                &MacIcon::SEARCH,
                "Search",
                false,
                true,
                |_: &mut (), _| {},
                &dark,
            ))
            .toolbar_trailing(mac_toolbar_island_button(
                "isl-share",
                &MacIcon::SHARE,
                "Share",
                false,
                true,
                |_: &mut (), _| {},
                &dark,
            ))
            .size(520.0, 140.0)
            .build(&dark);

        let panel = MacUtilityPanel::new("Inspector")
            .key("flat-util")
            .tab_bar(MacUtilityPanelTabBar::five_default_tabs(2).key("flat-tabs"), &dark)
            .size(260.0, 140.0)
            .build(&dark);

        col().gap(10.0).child(win).child(panel)
    }

    let mut rt = Runtime::new((), view, (560.0, 320.0), Env::new(true, 1.5));
    rt.frame(0.0);

    let (pair, _) = rt.presented("nav-pair").expect("coupled nav pair");
    assert!((pair[3] - 28.0).abs() < 0.2, "nav pair height={pair:?}");

    let (s_isl, _) = rt.presented("isl-search").expect("search island");
    let (sh_isl, _) = rt.presented("isl-share").expect("share island");
    assert!((s_isl[2] - 28.0).abs() < 0.2 && (s_isl[3] - 28.0).abs() < 0.2, "s_isl={s_isl:?}");
    assert!((sh_isl[2] - 28.0).abs() < 0.2 && (sh_isl[3] - 28.0).abs() < 0.2, "sh_isl={sh_isl:?}");
    let gap = sh_isl[0] - (s_isl[0] + s_isl[2]);
    assert!(
        (gap - 8.0).abs() < 0.5,
        "expected 8 DIP inter-island spacing, got {gap} (search={s_isl:?}, share={sh_isl:?})"
    );

    for i in 0..5 {
        let (t_rect, _) = rt
            .presented(&format!("util-tab-{i}"))
            .expect("utility tab item");
        assert!(
            (t_rect[2] - 28.0).abs() < 0.2 && (t_rect[3] - 24.0).abs() < 0.2,
            "utility tab {i} must be 28x24 DIP, got {t_rect:?}"
        );
    }
}

#[test]
fn toolbar_island_button_isolated_icon_click_through_monotonic_release_under_200ms() {
    #[derive(Default)]
    struct IslandApp {
        clicks: u32,
    }

    fn view(_: &IslandApp, _: &mut Cx<IslandApp>) -> El {
        let dark = MacTheme::dark();
        el().size(120.0, 80.0).center().child(mac_toolbar_island_button(
            "tb-isl-test",
            &MacIcon::SUN,
            "Toggle Appearance",
            false,
            true,
            |s: &mut IslandApp, _| s.clicks += 1,
            &dark,
        ))
    }

    let mut rt = Runtime::new(IslandApp::default(), view, (120.0, 80.0), Env::new(true, 1.5));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let info = |rt: &Runtime<IslandApp>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element '{key}'"))
    };

    let rest = info(&rt, "tb-isl-test");
    let rest_ic = info(&rt, "tb-isl-test-icon");
    assert!(
        (rest.rect[2] - 28.0).abs() < 0.1 && (rest.rect[3] - 28.0).abs() < 0.1,
        "island must stay locked at 28x28: {:?}",
        rest.rect
    );
    assert!(
        (rest_ic.rect[2] - 16.0).abs() < 0.1 && (rest_ic.rect[3] - 16.0).abs() < 0.1,
        "island icon must stay fixed 16x16 DIP: {:?}",
        rest_ic.rect
    );
    assert!(
        ((rest_ic.rect[0] - rest.rect[0]) - 6.0).abs() < 0.2
            && ((rest_ic.rect[1] - rest.rect[1]) - 6.0).abs() < 0.2,
        "16x16 icon must sit at exact (+6, +6) DIP inside 28x28 island: btn={:?} icon={:?}",
        rest.rect,
        rest_ic.rect
    );

    let (cx, cy) = (rest.rect[0] + rest.rect[2] * 0.5, rest.rect[1] + rest.rect[3] * 0.5);
    let dt = 0.0166_f64;
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    for _ in 0..6 {
        rt.frame(dt);
        let ic = info(&rt, "tb-isl-test-icon");
        assert!(
            (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
            "isolated icon sibling must remain resting during press hold: scale={} moving={}",
            ic.scale,
            ic.moving
        );
    }
    let held = info(&rt, "tb-isl-test");
    assert!(held.press > 0.3, "expected engaged press > 0.3, got {}", held.press);

    rt.pointer_up(cx, cy);
    rt.frame(0.0);
    assert_eq!(
        rt.state.clicks, 1,
        "Sibling 1 icon overlay must pass clicks cleanly through to Sibling 0 glass disc"
    );

    let mut prev_press = info(&rt, "tb-isl-test").press;
    let mut prev_scale = info(&rt, "tb-isl-test").scale;
    let mut settled_ms: Option<f64> = None;

    for step in 1..=31 {
        rt.frame(dt);
        let e = info(&rt, "tb-isl-test");
        let ic = info(&rt, "tb-isl-test-icon");
        assert!(
            (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
            "step={step}: icon must stay resting throughout release: scale={} moving={}",
            ic.scale,
            ic.moving
        );
        assert!(
            e.press >= 0.0 && e.press <= prev_press + 1e-6,
            "step={step}: island e.press bounced ({prev_press} -> {})",
            e.press
        );
        assert!(
            e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
            "step={step}: island e.scale overshot or regressed ({prev_scale} -> {})",
            e.scale
        );
        if e.press == 0.0
            && (e.scale - 1.0).abs() < 1e-6
            && !e.moving
            && rt.wake_deadline().is_none()
            && settled_ms.is_none()
        {
            settled_ms = Some(step as f64 * dt * 1000.0);
        }
        prev_press = e.press;
        prev_scale = e.scale;
    }

    let ms = settled_ms.expect("mac_toolbar_island_button must settle within 500ms");
    assert!(
        ms <= 200.0,
        "mac_toolbar_island_button must settle within <= 200ms, got {ms:.1}ms"
    );
}
