use std::path::PathBuf;

use macos_kit::tokens::glass::ScrollEdgeStyle;
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use macos_kit::{ControlSize, MacLanguage};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use shell_ui::optical_lab::LabBackdropKind;

use crate::STUDIO_WINDOW_SIZE;
use crate::app_host::{on_poll_state, studio_view};
use crate::cli::{build_initial_state, parse_cli_args};
use crate::snapshot_runner::{scroll_stage_runtime, scroll_target_runtime};
use crate::state::{
    OverlayKind, STUDIO_SIDEBAR_WIDTH_DIP, STUDIO_TOPBAR_HEIGHT_DIP, StudioBackdrop, StudioPageId,
    StudioState,
};

#[test]
fn cli_parser_handles_all_studio_flags_and_forwards_rune_args() {
    let argv: Vec<String> = [
        "--page",
        "motion-lab",
        "--theme",
        "light",
        "--hc",
        "--backdrop",
        "white",
        "--size",
        "xl",
        "--scale",
        "2.0",
        "--lang",
        "zh",
        "--overlay",
        "menu",
        "--time-scale",
        "0.25",
        "--at",
        "0.5",
        "--snap",
        "out.png",
        "--tree",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    let cfg = parse_cli_args(&argv).expect("valid cli args");
    assert_eq!(cfg.page, StudioPageId::MotionLab);
    assert!(!cfg.dark);
    assert!(cfg.high_contrast);
    assert_eq!(cfg.backdrop, StudioBackdrop::PureWhite);
    assert_eq!(cfg.size, ControlSize::ExtraLarge);
    assert_eq!(cfg.dpi_scale, 2.0);
    assert_eq!(cfg.lang, MacLanguage::Zh);
    assert_eq!(cfg.overlay, OverlayKind::Menu);
    assert_eq!(cfg.time_scale, Some(0.25));
    assert_eq!(cfg.at_secs, 0.5);
    assert_eq!(cfg.snap_path, Some(PathBuf::from("out.png")));
    assert_eq!(cfg.rune_args, vec!["--tree".to_owned()]);

    let err = parse_cli_args(&["--page".to_owned(), "nonexistent".to_owned()]);
    assert!(err.is_err());
}

#[test]
fn all_ten_pages_and_search_filtering_layout_cleanly_in_runtime() {
    for page in StudioPageId::ALL {
        let mut st = StudioState::new();
        st.select_page(page);
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let expected_stage_key = format!("stage-body-{}", page.slug());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some(expected_stage_key.as_str())),
            "missing stage body element for page {:?}",
            page
        );
    }

    // Verify sidebar search filtering affects visible sidebar item keys cleanly.
    let mut st = StudioState::new();
    st.search_edit.replace_text("Dock");
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.frame(0.0);
    let elems = rt.elements();
    assert!(
        elems
            .iter()
            .any(|e| e.key.as_deref() == Some("sb-page-motion-lab")),
        "Dock query must keep Motion Lab item in sidebar"
    );
    assert!(
        !elems
            .iter()
            .any(|e| e.key.as_deref() == Some("sb-page-buttons")),
        "Dock query should filter out unrelated Buttons item"
    );

    // Verify dual-plane modal isolation:
    // - Sheet mounts strictly inside Plane A (`macos-overlay-content-modal`, `y >= 46pt`) so
    //   topbar & traffic lights are NEVER covered or dimmed!
    // - Alert & SaveDialog mount in DialogModalLayer (`macos-overlay-dialog-modal`).
    for (ov, expected_host, min_y) in [
        (OverlayKind::Sheet, "macos-overlay-content-modal", STUDIO_TOPBAR_HEIGHT_DIP),
        (OverlayKind::Alert, "macos-overlay-dialog-modal", 0.0),
        (OverlayKind::SaveDialog, "macos-overlay-dialog-modal", 0.0),
    ] {
        let mut st = StudioState::new();
        st.select_page(StudioPageId::Overlays);
        st.active_overlay = ov;
        let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
        rt.frame(0.0);
        let host = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(expected_host))
            .unwrap_or_else(|| panic!("{expected_host} present for {ov:?}"));
        assert!(
            (host.rect[1] - min_y).abs() < 0.5,
            "{expected_host} must start at y={min_y}, got {:?}",
            host.rect
        );
        assert!(host.rect[2] >= 1300.0 && host.rect[3] >= 800.0);
    }
}

#[test]
fn module4_route_switch_atomic_zero_ms_resets_scroll_and_invalidates_backdrop() {
    let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    };
    let click_key = |rt: &mut Runtime<StudioState>, key: &str| {
        let r = find_el(rt, key).unwrap_or_else(|| panic!("expected keyed element '{key}'"));
        let (cx, cy) = (r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
    };

    let mut st = StudioState::new();
    st.active_page = StudioPageId::Foundations;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "stage-body-foundations").is_some());

    // Scroll Foundations down and open a transient overlay to prove both clear on switch.
    scroll_stage_runtime(&mut rt, 300.0);
    assert!(
        rt.state.stage_scroll.current_offset_y() > 100.0,
        "expected Foundations scroll offset > 100 DIP before switch, got {}",
        rt.state.stage_scroll.current_offset_y()
    );
    rt.update(|s, _| {
        s.trigger_notification();
        s.trigger_system_hud();
        s.set_widget_focus(Some("studio-sidebar-search"));
    });
    rt.frame(1.0 / 60.0);
    let prev_epoch = rt.state.backdrop_invalidation_epoch;

    // Click real left-sidebar navigation item `sb-page-overview` and advance 1 frame (Frame 1).
    click_key(&mut rt, "sb-page-overview");
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.active_page, StudioPageId::Overview);
    assert!(
        find_el(&rt, "stage-body-overview").is_some(),
        "new page Overview must mount immediately on Frame 1"
    );
    assert!(
        find_el(&rt, "stage-body-foundations").is_none(),
        "old page Foundations must unmount atomically at 0 ms with ZERO cross-fade/exiting nodes"
    );
    assert_eq!(rt.state.active_overlay, OverlayKind::None);
    assert!(rt.state.notification_lane.is_empty());
    assert!(rt.state.system_hud_slot.is_empty());
    assert!(rt.state.focus.focused().is_none());
    assert!(
        rt.state.backdrop_invalidation_epoch > prev_epoch,
        "route switch must bump optical backdrop invalidation epoch ({} > {})",
        rt.state.backdrop_invalidation_epoch,
        prev_epoch
    );

    // Settle one frame -> scroll_y must be reset to 0.0 immediately.
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.stage_scroll.current_offset_y() <= 1.0,
        "route switch must immediately reset scroll_y to 0.0, got {}",
        rt.state.stage_scroll.current_offset_y()
    );
    // Let the left-sidebar active selection pill spring finish (~0.6s), then verify 0 idle wakeups.
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.wake_deadline().is_none(),
        "settled page after route switch must emit 0 idle GPU wakeups"
    );
}

#[test]
fn module1_1_sidebar_search_geometry_topbar_boundary_and_dual_escape() {
    let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    };

    let mut st = StudioState::new();
    st.active_page = StudioPageId::Overview;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let sb = find_el(&rt, "studio-main-sidebar-panel").expect("full-height sidebar");
    let tl = find_el(&rt, "studio-window-traffic-lights").expect("sidebar traffic lights");
    let search = find_el(&rt, "studio-sidebar-search").expect("sidebar search field");
    let first_item = find_el(&rt, "sb-page-overview").expect("first sidebar nav item");
    let topbar = find_el(&rt, "studio-topbar-glass").expect("content topbar");
    let theme_btn = find_el(&rt, "tb-theme-toggle").expect("theme island button");
    let insp_btn = find_el(&rt, "tb-inspector-toggle").expect("inspector island button");

    assert!((sb[2] - STUDIO_SIDEBAR_WIDTH_DIP).abs() < 0.5, "sidebar width: {sb:?}");
    assert!(
        (tl[0] - 16.0).abs() < 0.6 && tl[1] > 0.0 && tl[1] + tl[3] < 44.0,
        "traffic lights must sit centered in 0..44 DIP at x=16: {tl:?}"
    );
    assert!(
        (search[0] - 12.0).abs() < 0.6
            && (search[1] - 48.0).abs() < 0.6
            && (search[2] - (STUDIO_SIDEBAR_WIDTH_DIP - 24.0)).abs() < 1.5
            && (search[3] - 28.0).abs() < 0.6,
        "sidebar SearchField must sit at [12, 48, sidebar_w-24, 28], got {search:?}"
    );
    assert!(
        (first_item[1] - (48.0 + 28.0 + 12.0)).abs() < 1.0,
        "pure 12 DIP gap between SearchField bottom (76) and first item (88), got {first_item:?}"
    );
    assert!(
        (topbar[0] - STUDIO_SIDEBAR_WIDTH_DIP).abs() < 0.6
            && (topbar[3] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5,
        "topbar must start at x=sidebar_w so its bottom border never crosses sidebar: {topbar:?}"
    );
    assert!(
        (theme_btn[2] - 28.0).abs() < 0.6 && (insp_btn[2] - 28.0).abs() < 0.6,
        "topbar actions must be standalone 28x28 circular islands: theme={theme_btn:?}, insp={insp_btn:?}"
    );
    assert!(find_el(&rt, "studio-tb-theme-grp").is_none());
    assert!(find_el(&rt, "studio-tb-trailing-grp").is_none());

    // Dual-stage Escape in sidebar SearchField: 1st Escape clears text keeping focus; 2nd blurs!
    let (sx, sy) = (search[0] + search[2] * 0.5, search[1] + search[3] * 0.5);
    rt.pointer_move(sx, sy);
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    rt.update(|s, _| s.search_edit.replace_text("Dock"));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("studio-sidebar-search"));

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.search_edit.text.is_empty(),
        "first Escape on non-empty SearchField must clear text"
    );
    assert!(
        rt.state.focus.is_focused("studio-sidebar-search"),
        "first Escape on non-empty SearchField must preserve focus"
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.focus.focused().is_none(),
        "second Escape on empty SearchField must blur focus"
    );
    // Allow the 120 ms focus-ring exit spring to settle, then verify strictly 0 idle wakeups.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.wake_deadline().is_none(),
        "blurring SearchField must leave 0 idle caret wakeups once focus-ring spring settles"
    );
}

#[test]
fn module7_cli_parser_supports_deterministic_snap_automation_flags() {
    let argv: Vec<String> = [
        "--switch-from",
        "foundations",
        "--page",
        "overview",
        "--scroll-before",
        "260",
        "--scroll-y",
        "620",
        "--trigger-overlay",
        "alert",
        "--focus",
        "inp-text",
        "--caret-dt",
        "0.75",
        "--search-query",
        "Glass",
        "--chrome-tab",
        "2",
        "--lab-backdrop",
        "rainbow",
        "--click",
        "macos-kit",
        "--click",
        "outline-disc-macos-kit",
        "--press-key",
        "down",
        "--press-key",
        "left",
        "--at",
        "0.4",
        "--snap",
        "snap_test.png",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    let cfg = parse_cli_args(&argv).expect("parse automation flags");
    assert_eq!(cfg.switch_from, Some(StudioPageId::Foundations));
    assert_eq!(cfg.page, StudioPageId::Overview);
    assert_eq!(cfg.scroll_before_dip, Some(260.0));
    assert_eq!(cfg.scroll_y_dip, Some(620.0));
    assert_eq!(cfg.trigger_overlay.as_deref(), Some("alert"));
    assert_eq!(cfg.focus_widget.as_deref(), Some("inp-text"));
    assert_eq!(cfg.caret_dt_secs, Some(0.75));
    assert_eq!(cfg.search_query.as_deref(), Some("Glass"));
    assert_eq!(cfg.chrome_tab, Some(2));
    assert_eq!(cfg.lab_backdrop, Some(LabBackdropKind::DiagonalStripesRuler));
    assert_eq!(
        cfg.click_keys,
        vec!["macos-kit".to_owned(), "outline-disc-macos-kit".to_owned()]
    );
    assert_eq!(cfg.press_keys, vec!["down".to_owned(), "left".to_owned()]);

    let both_cfg = parse_cli_args(&[
        "--overlay".to_owned(),
        "notif+hud".to_owned(),
        "--trigger-overlay".to_owned(),
        "notif-then-hud".to_owned(),
    ])
    .expect("parse dual transient overlay flags");
    assert!(both_cfg.initial_notification && both_cfg.initial_hud);
    assert_eq!(both_cfg.trigger_overlay.as_deref(), Some("notif-then-hud"));
}

#[test]
fn module3_cli_container_scroll_edge_and_scroll_target_automation() {
    let argv: Vec<String> = [
        "--page",
        "containers",
        "--lang",
        "zh",
        "--scroll-y",
        "2000",
        "--container-scroll-edge",
        "sharp",
        "--container-scroll-y",
        "440",
        "--scroll-target",
        "cont-scroll-viewport:440",
        "--click-xy",
        "640,80",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let cfg = parse_cli_args(&argv).expect("parse Scene 2 CLI flags");
    assert_eq!(cfg.container_scroll_edge, Some(ScrollEdgeStyle::Hard));
    assert_eq!(cfg.container_scroll_y_dip, Some(440.0));
    assert_eq!(
        cfg.scroll_targets,
        vec![("cont-scroll-viewport".to_owned(), 440.0)]
    );
    assert_eq!(cfg.click_points, vec![(640.0, 80.0)]);

    let st = build_initial_state(&cfg);
    assert_eq!(st.container_scroll_edge, ScrollEdgeStyle::Hard);
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    scroll_stage_runtime(&mut rt, 2000.0);
    scroll_target_runtime(&mut rt, "cont-scroll-viewport", 440.0);
    assert_eq!(rt.state.container_scroll_edge, ScrollEdgeStyle::Hard);
    assert!(
        rt.state.container_scroll_state.current_offset_y() >= 435.0,
        "container scroll offset must reach 440 pt bottom, got {}",
        rt.state.container_scroll_state.current_offset_y()
    );
}
