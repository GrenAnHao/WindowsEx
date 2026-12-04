use super::*;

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
fn motion_lab_optical_1280x820_zero_overflow_hittest_and_switch_toggles_once() {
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

    // Dimension D1: Exact 1280x820 DIP box-model zero overflow & 100% hit-test accuracy
    let win = (1280.0_f32, 820.0_f32);
    let mut st = StudioState::new();
    st.select_page(StudioPageId::MotionLab);
    st.theme.language = MacLanguage::Zh;
    st.window_width = win.0;
    let mut rt = Runtime::new(st, studio_view, win, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Verify key panel geometry fits strictly inside 1280x820 with zero overflow
    for panel_key in [
        "lab-center-topbar",
        "lab-stage-1x-card",
        "lab-loupe-4x-card",
        "lab-cross-section-card",
        "lab-oscilloscope-card",
        "lab-tuning-rack",
        "lab-rack-sticky-footer",
    ] {
        let r = find_el(&rt, panel_key)
            .unwrap_or_else(|| panic!("D1 missing lab panel '{panel_key}'"));
        assert!(
            r[0] >= -0.5
                && r[1] >= -0.5
                && r[0] + r[2] <= win.0 + 0.5
                && r[1] + r[3] <= win.1 + 0.5
                && r[2] > 20.0
                && r[3] > 20.0,
            "D1 panel '{panel_key}' overflowed 1280x820 bounds: {r:?}"
        );
    }

    // Verify all 10 specimen capsules hit-test cleanly at 1280x820 with zero overlap
    assert_eq!(LabSpecimenKind::ALL.len(), 10);
    let mut t = 0.05;
    for kind in LabSpecimenKind::ALL {
        let key = format!("lab-spec-{}", kind.slug());
        click_key(&mut rt, &key);
        rt.frame(t);
        t += 1.0 / 60.0;
        assert_eq!(
            rt.state.lab_specimen, kind,
            "D1 specimen capsule '{key}' failed hit-test"
        );
    }

    // Verify Popover 12-Way inline 4x3 arrow buttons (all 12 combinations) hit-test 100%
    click_key(&mut rt, "lab-spec-popover-12way");
    rt.frame(t);
    t += 1.0 / 60.0;
    for (si, side) in PopoverArrowSide::SIDES_4.iter().copied().enumerate() {
        click_key(&mut rt, &format!("lab-pop-side-{si}"));
        rt.frame(t);
        t += 1.0 / 60.0;
        assert_eq!(rt.state.lab_popover_side, side);
        for (ai, align) in PopoverArrowAlign::ALL.iter().copied().enumerate() {
            click_key(&mut rt, &format!("lab-pop-align-{ai}"));
            rt.frame(t);
            t += 1.0 / 60.0;
            assert_eq!(rt.state.lab_popover_align, align);
        }
    }

    // Dimension D2: Double-click single parameter row resets ONLY that parameter to preset
    click_key(&mut rt, "lab-spec-switch");
    rt.frame(t);
    t += 1.0 / 60.0;
    let preset_ior = rt.state.lab_spec.optical.ior;
    rt.update(|s, _| {
        s.lab_spec.optical.ior = 1.92;
        s.lab_spec.optical.dispersion = 0.18;
        s.wall_clock_secs = 10.0;
    });
    rt.frame(t);
    t += 1.0 / 60.0;
    click_key(&mut rt, "lab-param-row-ior");
    rt.update(|s, _| s.wall_clock_secs = 10.18);
    rt.frame(t);
    t += 1.0 / 60.0;
    click_key(&mut rt, "lab-param-row-ior");
    rt.frame(t);
    assert!(
        (rt.state.lab_spec.optical.ior - preset_ior).abs() < 1e-5,
        "D2 double-clicking IOR row must reset IOR to {preset_ior}, got {}",
        rt.state.lab_spec.optical.ior
    );
    assert!(
        (rt.state.lab_spec.optical.dispersion - 0.18).abs() < 1e-5,
        "D2 double-clicking IOR must not alter unrelated dispersion"
    );

    // Dimension A3: Settled Optical Lab emits ZERO idle redraws across 2 seconds (120 polls)
    let mut idle_redraws = 0usize;
    for frame_idx in 0..120 {
        let now = 20.0 + frame_idx as f64 / 60.0;
        rt.update(|s, tx| {
            if s.poll(now, tx) {
                idle_redraws += 1;
            }
        });
    }
    assert_eq!(
        idle_redraws, 0,
        "A3 settled Optical Lab must emit 0 idle GPU redraws over 2s, got {idle_redraws}"
    );

    // Verify clicking MacSwitch knob and track each toggle exactly once (no double-fire)
    // in standard 1440x900 workspace viewport where `live-sw-wifi` sits above the fold.
    let mut sw_st = StudioState::new();
    sw_st.select_page(StudioPageId::Toggles);
    sw_st.theme.control_size = ControlSize::Medium;
    sw_st.switch_wifi = false;
    let mut sw_rt = Runtime::new(sw_st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    sw_rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    sw_rt.frame(0.0);
    let sw = sw_rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("live-sw-wifi"))
        .expect("live-sw-wifi present");
    let (kx, ky) = (sw.rect[0] + 14.0, sw.rect[1] + sw.rect[3] * 0.5);
    sw_rt.pointer_move(kx, ky);
    sw_rt.pointer_down(kx, ky);
    sw_rt.pointer_up(kx, ky);
    sw_rt.frame(1.0 / 60.0);
    assert!(
        sw_rt.state.switch_wifi,
        "clicking MacSwitch knob must toggle Off -> On exactly once"
    );
    let (tx_x, tx_y) = (sw.rect[0] + 8.0, sw.rect[1] + sw.rect[3] * 0.5);
    sw_rt.pointer_move(tx_x, tx_y);
    sw_rt.pointer_down(tx_x, tx_y);
    sw_rt.pointer_up(tx_x, tx_y);
    sw_rt.frame(2.0 / 60.0);
    assert!(
        !sw_rt.state.switch_wifi,
        "clicking MacSwitch track must toggle On -> Off exactly once"
    );
}

#[test]
fn headless_gpu_renders_overview_and_motion_lab_pngs() {
    if Gpu::test_headless().is_none() {
        eprintln!("macos-kit-studio: skipping headless PNG test (no GPU adapter)");
        return;
    }
    let dir = std::env::temp_dir().join("macos_kit_studio_unit_snaps");
    for (page, backdrop, dark, file) in [
        (
            StudioPageId::Overview,
            StudioBackdrop::VividTahoeWallpaper,
            true,
            "studio_test_overview.png",
        ),
        (
            StudioPageId::MotionLab,
            StudioBackdrop::SplitLightDark,
            false,
            "studio_test_motion_lab.png",
        ),
    ] {
        let cfg = StudioCliConfig {
            page,
            backdrop,
            dark,
            dpi_scale: 1.0,
            ..Default::default()
        };
        let out = dir.join(file);
        let (pw, ph) = render_snapshot_to_png(&cfg, &out).expect("render png");
        assert_eq!(pw, 1440);
        assert_eq!(ph, 900);
        let meta = std::fs::metadata(&out).expect("png file exists");
        assert!(meta.len() > 4_000, "png file unexpectedly tiny");
    }
}

#[test]
fn phase_a_figma_reference_and_pixel_diff_compute_for_switches_sliders_segmented() {
    if Gpu::test_headless().is_none() {
        return;
    }
    for kind in [
        bench::BenchKind::Switches,
        bench::BenchKind::Sliders,
        bench::BenchKind::Segmented,
    ] {
        for dark in [false, true] {
            let theme = macos_kit::MacTheme::light().with_dark(dark);
            let diff = bench::compute_pixel_diff(kind, &theme, SegmentedStyle::Accent)
                .unwrap_or_else(|e| panic!("pixel diff failed for {kind:?} dark={dark}: {e}"));
            eprintln!(
                "[Phase A Diff] {kind:?} dark={dark}: MAE={:.2} LSB, <=8 LSB={:.1}%, >24 LSB={:.2}%, max={}",
                diff.stats.mae_lsb,
                diff.stats.within_8_pct,
                diff.stats.hot_over_24_pct,
                diff.stats.max_diff
            );
            assert!(
                diff.stats.within_8_pct > 50.0,
                "unexpectedly low alignment for {kind:?} dark={dark}: {:.1}%",
                diff.stats.within_8_pct
            );
        }
    }
}

#[test]
fn module5_eight_point_overlays_focus_dual_plane_and_layout_verification() {
    use macos_kit::overlay_host::SaveDialogPopupKind;
    use macos_kit::overlays::{POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP, PopoverArrowAlignment, PopoverEdge};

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
    st.select_page(StudioPageId::Overlays);
    st.theme.language = MacLanguage::Zh;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Check 8: Clean topbar (zero duplicate EN button), scroll-under topbar blur penetration,
    // and native overlay scrollbar starting cleanly below the 46pt topbar.
    assert!(
        find_el(&rt, "tb-lang-toggle").is_none(),
        "duplicate EN/中文 button must be removed from topbar"
    );
    let topbar_r = find_el(&rt, "studio-topbar-glass").expect("floating topbar");
    let stage_r = find_el(&rt, "studio-stage").expect("stage viewport");
    let sb_r = find_el(&rt, "studio-stage-scroll-scrollbar").expect("overlay scrollbar");
    assert!((topbar_r[1]).abs() < 0.5 && (topbar_r[3] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5);
    assert!(
        stage_r[1].abs() < 0.5 && stage_r[3] > 850.0,
        "stage must extend under topbar for blur penetration: {stage_r:?}"
    );
    let expected_sb_top =
        STUDIO_TOPBAR_HEIGHT_DIP + macos_kit::containers::scroll::OVERLAY_SCROLLBAR_END_MARGIN_DIP;
    assert!(
        (sb_r[1] - expected_sb_top).abs() < 1.0,
        "overlay scrollbar must start below 44pt topbar + 4pt end safety margin ({expected_sb_top}): {sb_r:?}"
    );

    // Check 1: 12-way Popover controls, side min-height guard (>= 88pt), and live anchored Popover.
    rt.update(|s, _| {
        s.overlay_popover_edge = PopoverEdge::Leading;
        s.overlay_popover_align = PopoverArrowAlignment::Start;
    });
    rt.frame(2.0 / 60.0);
    let inline_pop_r = find_el(&rt, "ov-inline-popover").expect("inline popover");
    assert!(
        inline_pop_r[3] >= POPOVER_SIDE_ARROW_MIN_HEIGHT_DIP - 0.5,
        "Left/Right popover must enforce >= 88pt min-height, got {inline_pop_r:?}"
    );
    click_key(&mut rt, "ov-trig-popover");
    rt.frame(3.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Popover);
    let trig_pop_r = find_el(&rt, "ov-trig-popover").expect("popover trigger");
    let live_pop_r = find_el(&rt, "ov-live-popover").expect("live popover");
    assert!(
        live_pop_r[1] >= trig_pop_r[1] + trig_pop_r[3],
        "live Popover must anchor cleanly below trigger: trig={trig_pop_r:?}, pop={live_pop_r:?}"
    );
    assert!(
        find_el(&rt, "ov-pop-dismiss").is_none(),
        "live Popover must not have old full-width blue close button"
    );
    // Press Escape -> dismisses live Popover via root `on_key_preview`.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(4.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);

    // Check 2: MacMenu cascading submenu, disabled item non-close, and popup/inline isolation.
    click_key(&mut rt, "ov-trig-menu");
    rt.frame(5.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
    assert!(find_el(&rt, "ov-popup-menu").is_some());
    // Clicking disabled Paste and Match Style MUST NOT close popup menu.
    click_key(&mut rt, "ov-popup-menu-item-paste-match-style");
    rt.frame(6.0 / 60.0);
    assert_eq!(
        rt.state.active_overlay,
        OverlayKind::Menu,
        "clicking disabled menu item must never close menu"
    );
    // Clicking Export Snapshot… parent opens cascading submenu WITHOUT closing parent menu.
    click_key(&mut rt, "ov-popup-menu-item-export-snapshot");
    rt.frame(7.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
    assert_eq!(
        rt.state.popup_menu.open_submenu_id.as_deref(),
        Some("export-snapshot")
    );
    assert!(
        find_el(&rt, "ov-popup-menu-submenu").is_some(),
        "cascading level-2 submenu must mount when parent is opened"
    );
    assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-png-4x").is_some());
    assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-svg").is_some());
    assert!(find_el(&rt, "ov-popup-menu-submenu-item-export-json").is_some());
    // Verify Escape closes layer-by-layer (submenu first, then popup menu).
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(8.0 / 60.0);
    assert!(rt.state.popup_menu.open_submenu_id.is_none());
    assert_eq!(rt.state.active_overlay, OverlayKind::Menu);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(9.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);
    // Inline menu stays permanently visible and toggles its own checked item independently.
    let popup_before = rt.state.popup_menu.is_checked("liquid-refraction");
    click_key(&mut rt, "ov-inline-menu-item-liquid-refraction");
    rt.frame(10.0 / 60.0);
    assert_ne!(
        rt.state.inline_menu.is_checked("liquid-refraction"),
        popup_before,
        "inline menu item must toggle its own isolated check state"
    );
    assert_eq!(
        rt.state.popup_menu.is_checked("liquid-refraction"),
        popup_before,
        "popup menu check state must stay isolated from inline menu"
    );
    assert!(
        find_el(&rt, "ov-inline-menu").is_some(),
        "inline menu must never disappear after clicking an item"
    );

    // Check 3 & 4: Modal SaveDialog real PopUpButtons floating in Plane B TopmostFloatingLayer
    // + real editable Save As / Tags MacTextFields + FocusManager Tab transfer + zero truncation.
    click_key(&mut rt, "ov-trig-save");
    rt.frame(11.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::SaveDialog);
    assert!(rt.state.focus.is_focused("modal-save-dialog::filename"));
    let fn_rect = find_el(&rt, "modal-save-dialog::filename").expect("modal Save As field");
    assert!(
        fn_rect[2] >= 220.0,
        "Save As field must have ample width for Tahoe-27.tokens.json, got {fn_rect:?}"
    );
    // Cycle focus via real Tab -> moves exclusively to Tags field.
    rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    rt.frame(12.0 / 60.0);
    assert!(!rt.state.modal_save_dialog.filename.focused);
    assert!(rt.state.modal_save_dialog.tags.focused);
    assert!(!rt.state.inline_save_dialog.tags.focused);
    // Open File Format PopUpButton inside modal SaveDialog -> mounts in TopmostFloatingLayer!
    click_key(&mut rt, "modal-save-dialog::format-popup");
    rt.frame(13.0 / 60.0);
    assert_eq!(
        rt.state.modal_save_dialog.open_popup,
        Some(SaveDialogPopupKind::FileFormat)
    );
    assert!(
        find_el(&rt, "macos-overlay-topmost-floating").is_some(),
        "modal SaveDialog PopUpButton menu must mount in Plane B TopmostFloatingLayer"
    );
    assert!(find_el(&rt, "modal-save-dialog::format-popup-menu").is_some());
    click_key(&mut rt, "popup-opt-1");
    rt.frame(14.0 / 60.0);
    assert_eq!(rt.state.modal_save_dialog.format_idx, 1);
    assert_eq!(rt.state.inline_save_dialog.format_idx, 0);
    assert!(rt.state.modal_save_dialog.open_popup.is_none());
    // Open Where PopUpButton inside modal SaveDialog -> selects Downloads independently.
    click_key(&mut rt, "modal-save-dialog::location-popup");
    rt.frame(15.0 / 60.0);
    assert!(find_el(&rt, "modal-save-dialog::location-popup-menu").is_some());
    click_key(&mut rt, "popup-opt-2");
    rt.frame(16.0 / 60.0);
    assert_eq!(rt.state.modal_save_dialog.location_idx, 2);
    assert_eq!(rt.state.inline_save_dialog.location_idx, 0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(17.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);

    // Check 5: Tooltip (hover 650ms + click demo), physically isolated NotificationLane (top-right)
    // + SystemHudSlot (bottom-center) concurrency, and live MiniHud 2-line unclipped height.
    rt.update(|s, _| {
        s.tooltip_hovered = true;
        let _ = s.tooltip_pool.enter_target("ov-trig-tooltip", 1000);
        assert!(s.tooltip_pool.tick(1700).is_some());
    });
    rt.frame(16.0 / 60.0);
    assert!(rt.state.is_tooltip_visible());
    assert!(rt.state.active_overlay_count() >= 1);
    assert!(find_el(&rt, "ov-live-tooltip").is_some());
    rt.update(|s, _| {
        s.tooltip_hovered = false;
        s.tooltip_pool.leave_target(2000);
    });
    click_key(&mut rt, "ov-trig-notif");
    rt.frame(1.0 / 60.0);
    let notif_id = rt
        .state
        .notification_lane
        .instances()
        .last()
        .expect("live notification instance")
        .id;
    click_key(&mut rt, "ov-trig-hud");
    rt.frame(1.0 / 60.0);
    let hud_id = rt
        .state
        .system_hud_slot
        .active()
        .expect("live hud instance")
        .id;
    assert!(hud_id.raw() > notif_id.raw());
    // Advance both enter springs cleanly.
    for _ in 0..30 {
        rt.update(|s, tx| {
            s.poll(s.wall_clock_secs + 1.0 / 60.0, tx);
        });
        rt.frame(1.0 / 60.0);
    }
    let notif_key = notif_id.scoped_key("ov-live-notification");
    let hud_key = hud_id.scoped_key("ov-live-minihud");
    let hud_sub_key = format!("{hud_key}-subtitle");
    let notif_r = find_el(&rt, &notif_key).expect("live notification remains active alongside HUD");
    assert!(
        (notif_r[0] - (STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0)).abs() < 1.5
            && (notif_r[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5
            && (notif_r[2] - 344.0).abs() < 1.0,
        "Notification must stay pinned to top-right when HUD triggers: {notif_r:?}"
    );
    let hud_r = find_el(&rt, &hud_key).expect("live minihud");
    let hud_sub = find_el(&rt, &hud_sub_key).expect("minihud line 2 subtitle");
    assert!(
        ((hud_r[0] + hud_r[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
            && (STUDIO_WINDOW_SIZE.1 - (hud_r[1] + hud_r[3]) - 56.0).abs() < 2.0,
        "MiniHud must anchor bottom-center with 56pt bottom margin: {hud_r:?}"
    );
    assert!(
        hud_r[3] >= 64.0 && hud_sub[1] + hud_sub[3] <= hud_r[1] + hud_r[3] + 0.5,
        "MiniHud line 2 must sit unclipped inside HUD bounds: hud={hud_r:?}, sub={hud_sub:?}"
    );
    rt.update(|s, _| {
        s.notification_lane.clear_immediate();
        s.system_hud_slot.clear_immediate();
    });

    // Check 6: MacSheet strictly confined to Plane A (`y >= 46.0`) — traffic lights untouched!
    rt.update(|s, _| {
        s.overlay_sheet_motion.set_open(true, true);
        s.active_overlay = OverlayKind::Sheet;
    });
    rt.frame(19.0 / 60.0);
    let plane_a = find_el(&rt, "macos-overlay-content-modal").expect("Plane A ContentModalLayer");
    let tl_r = find_el(&rt, "studio-window-traffic-lights").expect("traffic lights");
    assert!(
        (plane_a[1] - STUDIO_TOPBAR_HEIGHT_DIP).abs() < 0.5
            && tl_r[1] + tl_r[3] < plane_a[1],
        "Plane A sheet scrim must stay strictly below traffic lights: plane_a={plane_a:?}, lights={tl_r:?}"
    );

    // Check 7: MacAlert HIG button order (`[ Cancel ]` LEFT, `[ Save ]` RIGHT), 64x64 icon, no black scrim.
    rt.update(|s, _| {
        s.overlay_alert_layout = AlertLayout::SideBySide;
        s.active_overlay = OverlayKind::Alert;
    });
    rt.frame(20.0 / 60.0);
    assert!(find_el(&rt, "studio-modal-alert-icon-badge").is_some());
    assert!(
        find_el(&rt, "mac-alert-overlay").is_none(),
        "Modal MacAlert must not cover screen in dark dim scrim"
    );
    let b_cancel = find_el(&rt, "studio-modal-alert-btn-0").expect("left cancel btn");
    let b_save = find_el(&rt, "studio-modal-alert-btn-1").expect("right save btn");
    assert!(
        b_cancel[0] < b_save[0],
        "Alert dual buttons must place Cancel left ({b_cancel:?}) and Save right ({b_save:?})"
    );
}

#[test]
fn module5_render_visual_qa_suite_when_env_set() {
    let Ok(out_raw) = std::env::var("MACOS_KIT_STUDIO_QA_DIR") else {
        return;
    };
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    use macos_kit::overlay_host::SaveDialogPopupKind;

    let out_dir = PathBuf::from(out_raw);
    let _ = std::fs::create_dir_all(&out_dir);
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let scale = 1.5_f32;
    let (w_dip, h_dip) = STUDIO_WINDOW_SIZE;
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;

    type QaSetup = Box<dyn FnOnce(&mut Runtime<StudioState>)>;
    let mut capture = |name: &str, dark: bool, setup: QaSetup| {
        let mut st = StudioState::new();
        st.select_page(StudioPageId::Overlays);
        st.set_dark(dark);
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, (w_dip, h_dip), Env::new(dark, scale));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.frame(0.0);
        setup(&mut rt);
        rt.frame(0.5);
        rt.frame(1.0);
        let target = Offscreen::new(&gpu.device, pw, ph);
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let rgba = target.read(&gpu.device);
        let file = File::create(out_dir.join(name)).expect("create qa png");
        let mut enc = png::Encoder::new(BufWriter::new(file), pw, ph);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(&rgba).expect("png pixels");
    };

    capture("01_overlays_dark_clean.png", true, Box::new(|_| {}));
    capture("02_overlays_light_clean.png", false, Box::new(|_| {}));
    capture(
        "03_overlays_sheet_plane_a.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.overlay_sheet_motion.set_open(true, true);
                s.active_overlay = OverlayKind::Sheet;
            });
        }),
    );
    capture(
        "04_overlays_menu_submenu.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.active_overlay = OverlayKind::Menu;
                s.popup_menu.on_click_submenu_parent("export-snapshot");
            });
        }),
    );
    capture(
        "05_overlays_savedialog_popup.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.active_overlay = OverlayKind::SaveDialog;
                let fn_id = s.modal_save_dialog.filename_id().as_str().to_owned();
                s.set_widget_focus(Some(&fn_id));
                s.modal_save_dialog.open_popup = Some(SaveDialogPopupKind::FileFormat);
            });
        }),
    );
    capture(
        "06_overlays_popover_anchored.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.active_overlay = OverlayKind::Popover;
            });
        }),
    );
    capture(
        "07_overlays_alert_icon_noscrim.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.overlay_alert_layout = AlertLayout::SideBySide;
                s.active_overlay = OverlayKind::Alert;
            });
        }),
    );
    capture(
        "08_overlays_tooltip_notif_hud.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.tooltip_demo_open = true;
                s.trigger_notification();
                s.notification_lane.snap_all_active();
                s.trigger_system_hud();
                s.system_hud_slot.snap_active();
            });
        }),
    );
    capture(
        "09_overlays_minihud_and_scrolled.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.trigger_system_hud();
                s.system_hud_slot.snap_active();
                let fn_id = s.inline_save_dialog.filename_id().as_str().to_owned();
                s.set_widget_focus(Some(&fn_id));
            });
            rt.frame(0.1);
            rt.pointer_move(720.0, 450.0);
            rt.wheel(720.0, 450.0, -760.0);
        }),
    );
    capture(
        "10_motion_lab_inspector_open.png",
        true,
        Box::new(|rt| {
            rt.update(|s, _| {
                s.select_page(StudioPageId::MotionLab);
                s.inspector_open = true;
                s.inspector_user_override = Some(true);
            });
        }),
    );
}

#[test]
fn optical_lab_live_edits_sync_into_theme_and_free_lens_jelly_settles_to_zero_idle() {
    use macos_kit::OpticalComponentKind;
    use shell_ui::optical_lab::ComponentTuningSpec;

    let mut st = StudioState::new();
    let default_sl = ComponentTuningSpec::official_preset(
        OpticalComponentKind::Slider,
        st.theme.control_size,
    );
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - default_sl.optical.ior)
            .abs()
            < 1e-6
    );

    st.select_lab_specimen(LabSpecimenKind::Slider);
    st.lab_spec.optical.ior = 1.94;
    st.sync_lab_spec_to_kit();
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - 1.94)
            .abs()
            < 1e-6
    );

    // Switching specimen preserves Slider edit in both per-specimen map & live theme registry.
    st.select_lab_specimen(LabSpecimenKind::FreeLens);
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - 1.94)
            .abs()
            < 1e-6
    );
    st.select_lab_specimen(LabSpecimenKind::Slider);
    assert!((st.lab_spec.optical.ior - 1.94).abs() < 1e-6);

    // Reset restores official default back into live theme.
    st.reset_lab_to_preset();
    assert!(
        (st.theme
            .resolve_component_tuning(OpticalComponentKind::Slider)
            .optical
            .ior
            - default_sl.optical.ior)
            .abs()
            < 1e-6
    );

    // FreeLens Auto Toss enters merge bridge, streams jelly waves, and settles to 0 idle redraws.
    st.select_lab_specimen(LabSpecimenKind::FreeLens);
    st.trigger_lab_auto_flick();
    let mut rt = Runtime::new(st, studio_view, (1280.0, 820.0), Env::new(true, 1.5));
    let mut peak_stretch = 1.0_f32;
    for step_idx in 1..=320 {
        let now = step_idx as f64 / 120.0;
        rt.update(|s, tx| {
            s.poll(now, tx);
            let [sx, sy, _, _] = s.lab_jelly.deform_uniform(false);
            peak_stretch = peak_stretch.max(sx.max(sy));
        });
    }
    assert!(
        peak_stretch > 1.05,
        "FreeLens toss should produce visible elastic jelly stretch (> 1.05), got {peak_stretch:.3}"
    );
    assert!(rt.state.lab_jelly.is_idle_settled());

    // Dimension A3: 120 subsequent idle polls produce ZERO active redraws.
    let mut idle_redraws = 0usize;
    for i in 1..=120 {
        let now = 3.0 + i as f64 / 60.0;
        rt.update(|s, tx| {
            if s.poll(now, tx) {
                idle_redraws += 1;
            }
        });
    }
    assert_eq!(idle_redraws, 0);
}

#[test]
fn optical_lab_autonomous_animation_without_mouse_movement_and_real_controls() {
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
    st.select_page(StudioPageId::MotionLab);
    st.window_width = 1280.0;
    let mut rt = Runtime::new(st, studio_view, (1280.0, 820.0), Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_none(),
        "idle MotionLab must not keep a wakeup armed"
    );

    // 1. Real MacSwitch click triggers immediate toggle + autonomous spring & lens animation
    //    with ZERO subsequent mouse movement, then returns cleanly to 0 idle wakeups.
    assert!(rt.state.lab_switch_on);
    click_key(&mut rt, "lab-live-switch");
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.lab_switch_on,
        "clicking real lab-live-switch must toggle On -> Off immediately"
    );
    assert!(
        rt.wake_deadline().is_some(),
        "Switch click animation must arm Rune wake_deadline automatically without mouse movement"
    );
    let pos_after_click = rt.state.lab_osc.pos_spring.value;
    // Advance frames with NO pointer events at all!
    let mut mid_pos = pos_after_click;
    for step in 0..90 {
        rt.frame(1.0 / 60.0);
        if step == 4 {
            mid_pos = rt.state.lab_osc.pos_spring.value;
        }
    }
    assert!(
        mid_pos < pos_after_click && mid_pos > 0.05,
        "Switch spring must advance autonomously mid-flight without mouse movement (start={pos_after_click:.3}, mid={mid_pos:.3})"
    );
    assert!(
        rt.state.lab_osc.is_idle_settled() && rt.wake_deadline().is_none(),
        "Switch click animation must settle cleanly back to 0 idle wakeups"
    );

    // 2. FreeLens Auto Toss + click-to-leap BOTH run autonomously without moving the mouse.
    click_key(&mut rt, "lab-spec-free-lens");
    rt.frame(1.0 / 60.0);
    assert!(
        (rt.state.lab_render_request().active_presence - 1.0).abs() < 1e-6,
        "FreeLens must keep active_presence == 1.0 even in Auto mode so glass lens stays visible"
    );
    click_key(&mut rt, "lab-auto-flick-btn");
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_some(),
        "FreeLens Auto Toss must keep wake_deadline armed without mouse movement"
    );
    let mut peak_stretch = 1.0_f32;
    for _ in 0..220 {
        rt.frame(1.0 / 60.0);
        let [sx, sy, _, _] = rt.state.lab_jelly.deform_uniform(false);
        peak_stretch = peak_stretch.max(sx.max(sy));
    }
    assert!(
        peak_stretch > 1.04,
        "FreeLens Auto Toss must deform autonomously with zero mouse movement (peak={peak_stretch:.3})"
    );
    assert!(
        rt.state.lab_jelly.is_idle_settled() && rt.wake_deadline().is_none(),
        "FreeLens must settle back to 0 idle wakeups"
    );

    // Click-to-leap on non-center point of lab-1x-stage-canvas without dragging:
    let stage_r = find_el(&rt, "lab-1x-stage-canvas").expect("stage canvas");
    let click_x = stage_r[0] + stage_r[2] * 0.78;
    let click_y = stage_r[1] + stage_r[3] * 0.25;
    rt.pointer_move(click_x, click_y);
    rt.pointer_down(click_x, click_y);
    rt.pointer_up(click_x, click_y);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_some(),
        "FreeLens click-to-leap must arm autonomous animation wakeup without keeping mouse moving"
    );
    for _ in 0..200 {
        rt.frame(1.0 / 60.0);
    }
    let off = rt.state.lab_jelly.offset_dip();
    assert!(
        off[0] > 40.0 && off[1] < -40.0,
        "FreeLens must leap toward clicked quadrant autonomously, got offset={off:?}"
    );
    assert!(rt.state.lab_jelly.is_idle_settled() && rt.wake_deadline().is_none());

    // 3. New interactive SearchField, TextField, and FloatingBar Player specimens mount, hit-test,
    //    and animate playback autonomously without pointer input.
    click_key(&mut rt, "lab-spec-search-field");
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "lab-live-search").is_some());

    click_key(&mut rt, "lab-spec-text-field");
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "lab-live-textfield").is_some());

    click_key(&mut rt, "lab-spec-floating-bar");
    rt.frame(1.0 / 60.0);
    assert!(find_el(&rt, "lab-live-floating-bar").is_some());
    let p0 = rt.state.lab_player_progress;
    click_key(&mut rt, "lab-player-play");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.lab_player_playing);
    assert!(rt.wake_deadline().is_some());
    for _ in 0..15 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.lab_player_progress > p0 + 0.01,
        "Player scrubber must advance autonomously while playing (p0={p0:.3}, now={:.3})",
        rt.state.lab_player_progress
    );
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
fn module3_4_alert_trigger_frame0_visible_and_global_focus_manager_exclusivity() {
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

    // 1. Top trigger bar MacAlert click -> immediately mounted & centered on Frame 0 (`dt = 0.0`),
    //    56x56 app icon, 260 DIP width, body click does NOT dismiss, Cancel button DOES dismiss.
    let mut st = StudioState::new();
    st.active_page = StudioPageId::Overlays;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    click_key(&mut rt, "ov-trig-alert");
    rt.frame(0.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::Alert);
    // On exact Frame 0 (`dt = 0.0`), MacAlert mounts immediately at pre-composited `0.96x`
    // micro-scale (`260 * 0.96 = 249.6 DIP`) centered in the window (zero invisible fade!).
    let alert_f0 = find_el(&rt, "studio-modal-alert").expect("MacAlert mounted on Frame 0");
    assert!(
        (alert_f0[2] - 260.0 * 0.96).abs() < 2.0,
        "MacAlert Frame-0 width must reflect 0.96x reveal scale (~249.6 DIP), got {alert_f0:?}"
    );
    // Settle `110 ms` reveal spring -> exact `260 DIP` card width and `56×56 DIP` app icon!
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let alert_r = find_el(&rt, "studio-modal-alert").expect("MacAlert settled");
    let icon_r = find_el(&rt, "studio-modal-alert-icon-badge").expect("MacAlert 56x56 icon");
    assert!(
        (alert_r[2] - 260.0).abs() < 0.6,
        "MacAlert settled width must be 260 DIP, got {alert_r:?}"
    );
    assert!(
        ((alert_r[0] + alert_r[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
            && ((alert_r[1] + alert_r[3] * 0.5) - STUDIO_WINDOW_SIZE.1 * 0.5).abs() < 2.0,
        "MacAlert must be centered in window: {alert_r:?}"
    );
    assert!(
        (icon_r[2] - 56.0).abs() < 0.6 && (icon_r[3] - 56.0).abs() < 0.6,
        "MacAlert app icon must be 56x56 DIP, got {icon_r:?}"
    );
    // Clicking the alert card body (near icon/title) must NOT dismiss the modal alert.
    rt.pointer_move(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
    rt.pointer_down(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
    rt.pointer_up(alert_r[0] + alert_r[2] * 0.5, alert_r[1] + 40.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.active_overlay,
        OverlayKind::Alert,
        "clicking inside MacAlert body must not bubble to background dismiss"
    );
    click_key(&mut rt, "studio-modal-alert-btn-0");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.active_overlay, OverlayKind::None);

    // 2. Global FocusManager exclusivity across Chrome & Containers lists + arrow navigation.
    click_key(&mut rt, "sb-page-containers");
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    scroll_stage_runtime(&mut rt, 620.0);

    click_key(&mut rt, "macos-kit");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("cont-outline"));
    assert!(!rt.state.focus.is_focused("cont-table"));
    assert!(!rt.state.focus.is_focused("cont-list"));
    assert!(!rt.state.is_any_text_field_focused());
    assert!(
        rt.wake_deadline().is_none(),
        "focused MacOutlineView must not trigger idle caret GPU redraws"
    );

    // Left collapses `macos-kit`, Right expands it again (main.rs never intercepts arrow keys).
    assert!(rt.state.container_outline_src_open);
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.container_outline_src_open);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.container_outline_src_open);

    // Clicking sidebar SearchField transfers focus exclusively out of `cont-outline`.
    click_key(&mut rt, "studio-sidebar-search");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("studio-sidebar-search"));
    assert!(!rt.state.focus.is_focused("cont-outline"));
    assert!(rt.state.search_edit.focused);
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
fn module1_notification_and_minihud_lanes_never_teleport_or_evict() {
    use macos_kit::overlay_host::{NOTIFICATION_LANE_HOST_KEY, SYSTEM_HUD_SLOT_HOST_KEY};

    let mut st = StudioState::new();
    st.active_page = StudioPageId::Overlays;
    st.theme.language = MacLanguage::Zh;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    // Reproduce exact historical bug sequence: click Notification, then immediately click MiniHud.
    click_runtime_key(&mut rt, "ov-trig-notif").expect("click Notification");
    rt.frame(1.0 / 60.0);
    let n1_id = rt
        .state
        .notification_lane
        .instances()
        .first()
        .expect("notification spawned")
        .id;

    click_runtime_key(&mut rt, "ov-trig-hud").expect("click MiniHud");
    rt.frame(1.0 / 60.0);
    let h1_id = rt
        .state
        .system_hud_slot
        .active()
        .expect("hud spawned")
        .id;
    assert!(h1_id.raw() > n1_id.raw());

    let n1_key = n1_id.scoped_key("ov-live-notification");
    let h1_key = h1_id.scoped_key("ov-live-minihud");

    // Verify across t = 0..0.45s (including t = 0.05s) that both stay in separate physical lanes
    // with zero eviction and zero coordinate cross-talk.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        assert!(rt.presented(NOTIFICATION_LANE_HOST_KEY).is_some());
        assert!(rt.presented(SYSTEM_HUD_SLOT_HOST_KEY).is_some());
        let (nr, nop) = rt.presented(&n1_key).expect("notification stays mounted");
        let (hr, hop) = rt.presented(&h1_key).expect("hud stays mounted");
        assert!(nop >= 0.99 && hop >= 0.99);
        assert!(
            nr[0] >= STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0 - 1.5
                && (nr[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5,
            "Notification must stay locked at top-right: {nr:?}"
        );
        assert!(
            ((hr[0] + hr[2] * 0.5) - STUDIO_WINDOW_SIZE.0 * 0.5).abs() < 2.0
                && hr[1] > STUDIO_WINDOW_SIZE.1 * 0.75,
            "MiniHud must stay locked at bottom-center: {hr:?}"
        );
    }

    // Now dismiss Notification while triggering a replacement HUD: dismissing Notification
    // MUST stay strictly at its frozen top-right rect until destroyed!
    rt.update(|s, _| {
        assert!(s.dismiss_notification(n1_id));
        let h2_id = s.trigger_system_hud();
        assert!(h2_id.raw() > h1_id.raw());
    });
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
        if let Some((nr, _)) = rt.presented(&n1_key) {
            assert!(
                nr[0] >= STUDIO_WINDOW_SIZE.0 - 344.0 - 16.0 - 1.5
                    && (nr[1] - (STUDIO_TOPBAR_HEIGHT_DIP + 12.0)).abs() < 1.5,
                "Dismissing Notification teleported away from top-right! rect={nr:?}"
            );
        }
    }
    assert!(rt.presented(&n1_key).is_none());
    assert!(rt.state.notification_lane.is_empty());
    assert!(rt.state.system_hud_slot.has_active());
}

#[test]
fn module3_global_exclusive_focus_no_fake_showcase_and_handoff_to_popup_segmented_blank() {
    let mut st = StudioState::new();
    st.active_page = StudioPageId::Inputs;
    st.theme.language = MacLanguage::Zh;
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 1.5));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let find_el = |rt: &Runtime<StudioState>, key: &str| -> Option<[f32; 4]> {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
    };

    // 1. At rest on Inputs page: ZERO fake hardcoded focus on showcase cards
    //    (`Tahoe 2026 液态` / `Liquid Glass`) and ZERO active TextEdit carets.
    assert_eq!(rt.state.focus.focused(), None);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
    assert!(!rt.state.demo_solid_edit.focused);
    assert!(!rt.state.demo_breath_edit.focused);
    assert!(!rt.state.combo_edit.focused);
    assert!(!rt.state.search_edit.focused);

    // 2. Click ComboBox text area (`inp-combo` left side) -> STRICTLY ONE focused control.
    let combo_r = find_el(&rt, "inp-combo").expect("inp-combo present");
    let (cx, cy) = (combo_r[0] + 40.0, combo_r[1] + combo_r[3] * 0.5);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-combo"));
    assert!(rt.state.combo_edit.focused);
    assert_eq!(
        rt.state.focused_text_edit_count(),
        1,
        "strictly 1 TextEdit may be focused window-wide"
    );
    assert!(!rt.state.demo_solid_edit.focused);
    assert!(!rt.state.demo_breath_edit.focused);

    // 3. Click Sidebar SearchField -> focus transfers exclusively out of `inp-combo`.
    click_runtime_key(&mut rt, "studio-sidebar-search").expect("click sidebar search");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("studio-sidebar-search"));
    assert!(rt.state.search_edit.focused);
    assert!(!rt.state.combo_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    // 4. Click `Tahoe 2026 液态` showcase card -> focus transfers exclusively to it.
    click_runtime_key(&mut rt, "inp-demo-focus-solid").expect("click demo solid");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-demo-focus-solid"));
    assert!(rt.state.demo_solid_edit.focused);
    assert!(!rt.state.search_edit.focused);
    assert!(!rt.state.demo_breath_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    // 5. Focus `inp-combo`, then click PopUpButton (`Matte Opaque`, `inp-popup`):
    //    `inp-combo` MUST lose focus immediately (zero simultaneous Input + Select highlight).
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-combo"));

    click_runtime_key(&mut rt, "inp-popup").expect("click Matte Opaque PopUpButton");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.popup_open, "PopUpButton menu must open on click");
    assert_eq!(
        rt.state.focus.focused(),
        None,
        "clicking PopUpButton must immediately clear prior Input focus"
    );
    assert!(!rt.state.combo_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
    // Dismiss popup menu cleanly via Escape before next step.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.popup_open);

    // 6. Focus `inp-text`, then click PullDownButton (`操作菜单`, `inp-pulldown`) -> blurs input.
    click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-text"));
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    click_runtime_key(&mut rt, "inp-pulldown").expect("click PullDownButton");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.pulldown_open);
    assert_eq!(rt.state.focus.focused(), None);
    assert!(!rt.state.text_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);

    // 7. Focus `inp-text`, then click SegmentedControl (`inp-seg-select-segment-2`) -> blurs input.
    click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-text"));

    click_runtime_key(&mut rt, "inp-seg-select-segment-2").expect("click SegmentedControl item");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.seg_selected, 2);
    assert_eq!(rt.state.focus.focused(), None);
    assert!(!rt.state.text_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);

    // 8. Focus `inp-text`, then click blank canvas space -> blurs input immediately.
    click_runtime_key(&mut rt, "inp-text").expect("focus inp-text");
    rt.frame(1.0 / 60.0);
    assert!(rt.state.focus.is_focused("inp-text"));
    assert_eq!(rt.state.focused_text_edit_count(), 1);

    let header_r = find_el(&rt, "page-header-inputs").expect("inputs page header");
    let (bx, by) = (header_r[0] + header_r[2] * 0.65, header_r[1] + header_r[3] * 0.5);
    rt.pointer_move(bx, by);
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.focus.focused(),
        None,
        "clicking blank stage canvas must blur focused input immediately"
    );
    assert!(!rt.state.text_edit.focused);
    assert_eq!(rt.state.focused_text_edit_count(), 0);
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

#[test]
fn theme_toggle_button_monotonic_release_two_phase_swap_and_zero_idle_wake() {
    let mut st = StudioState::new();
    st.set_dark(true);
    let mut rt = Runtime::new(st, studio_view, STUDIO_WINDOW_SIZE, Env::new(true, 2.0));
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.poll = Some(on_poll_state);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let info = |rt: &Runtime<StudioState>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing element '{key}'"))
    };

    let dt = 0.0166_f64;
    for expected_dark_after in [false, true] {
        let rest = info(&rt, "tb-theme-toggle");
        assert!(
            (rest.rect[2] - 28.0).abs() < 0.1 && (rest.rect[3] - 28.0).abs() < 0.1,
            "tb-theme-toggle must stay locked at 28x28: {:?}",
            rest.rect
        );
        let (cx, cy) = (
            rest.rect[0] + rest.rect[2] * 0.5,
            rest.rect[1] + rest.rect[3] * 0.5,
        );

        // Press & hold 6 frames (~100ms) so press spring engages.
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        for _ in 0..6 {
            rt.frame(dt);
        }
        let armed = info(&rt, "tb-theme-toggle");
        assert!(armed.press > 0.3, "expected engaged press > 0.3, got {}", armed.press);

        // Release -> toggles theme immediately and starts 80ms+80ms two-phase swap.
        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert_eq!(rt.state.theme.dark, expected_dark_after);
        assert!(rt.state.theme_toggle_transition.is_active());
        // Phase 1 at t=0ms still renders OLD glyph in ORIGINAL polarity color!
        let s0 = rt
            .state
            .theme_toggle_transition
            .sample(rt.state.theme.dark);
        assert_eq!(s0.glyph_dark, !expected_dark_after);
        assert_eq!(s0.color_dark, !expected_dark_after);

        let mut prev_press = info(&rt, "tb-theme-toggle").press;
        let mut prev_scale = info(&rt, "tb-theme-toggle").scale;
        let mut saw_phase2 = false;
        let mut settled_ms: Option<f64> = None;

        for step in 1..=31 {
            rt.frame(dt);
            let elapsed_ms = step as f64 * dt * 1000.0;
            let frame = info(&rt, "tb-theme-toggle-frame");
            assert!(
                (frame.rect[2] - 28.0).abs() < 0.05
                    && (frame.rect[3] - 28.0).abs() < 0.05
                    && (frame.rect[0] - rest.rect[0]).abs() < 0.05
                    && (frame.rect[1] - rest.rect[1]).abs() < 0.05,
                "step={step}: locked 28x28 layout frame jittered: {:?} vs rest {:?}",
                frame.rect,
                rest.rect
            );
            let e = info(&rt, "tb-theme-toggle");
            let expected_side = 28.0 * e.scale;
            assert!(
                (e.rect[2] - expected_side).abs() < 0.15
                    && (e.rect[3] - expected_side).abs() < 0.15,
                "step={step}: scaled glass disc size {:?} diverged from 28*scale ({expected_side})",
                e.rect
            );
            assert!(
                e.press >= 0.0 && e.press <= prev_press + 1e-6,
                "step={step} ({elapsed_ms:.1}ms): tb-theme-toggle press bounced ({prev_press} -> {})",
                e.press
            );
            assert!(
                e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
                "step={step} ({elapsed_ms:.1}ms): tb-theme-toggle scale overshot/regressed ({prev_scale} -> {})",
                e.scale
            );
            if (95.0..=150.0).contains(&elapsed_ms) {
                let s_mid = rt
                    .state
                    .theme_toggle_transition
                    .sample(rt.state.theme.dark);
                assert_eq!(
                    s_mid.glyph_dark, expected_dark_after,
                    "Phase 2 ({elapsed_ms:.1}ms) must already have swapped to target glyph"
                );
                assert_eq!(
                    s_mid.color_dark, expected_dark_after,
                    "Phase 2 ({elapsed_ms:.1}ms) must use target polarity color"
                );
                saw_phase2 = true;
            }
            if elapsed_ms >= 165.0 {
                assert!(
                    !rt.state.theme_toggle_transition.is_active(),
                    "2-phase swap must complete by 160ms (still active at {elapsed_ms:.1}ms)"
                );
            }
            if elapsed_ms >= 182.0 {
                assert!(
                    rt.wake_deadline().is_none(),
                    "after 180ms ({elapsed_ms:.1}ms), wake_deadline() must be None (0 idle GPU redraws)"
                );
            }
            if e.press == 0.0
                && (e.scale - 1.0).abs() < 1e-6
                && !e.moving
                && !rt.state.has_active_animations()
                && rt.wake_deadline().is_none()
                && settled_ms.is_none()
            {
                settled_ms = Some(elapsed_ms);
            }
            prev_press = e.press;
            prev_scale = e.scale;
        }
        assert!(saw_phase2, "expected to observe Phase 2 between 95ms and 150ms");
        let ms = settled_ms.expect("tb-theme-toggle must settle within 500ms");
        assert!(
            ms <= 200.0,
            "tb-theme-toggle (dark->{expected_dark_after}) must reach exact rest within <= 200ms, got {ms:.1}ms"
        );
    }
}

#[test]
fn theme_toggle_offscreen_timeline_capture_and_pixel_stability_qa() {
    let Some(gpu) = Gpu::test_headless() else {
        return;
    };
    let out_dir = std::env::var("MACOS_KIT_STUDIO_THEME_FRAME_QA_DIR")
        .ok()
        .map(PathBuf::from);
    if let Some(ref dir) = out_dir {
        let _ = std::fs::create_dir_all(dir);
    }

    let write_png = |path: &Path, w: u32, h: u32, rgba: &[u8]| {
        let file = File::create(path).expect("create timeline qa png");
        let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        writer.write_image_data(rgba).expect("png pixels");
    };

    let scale = 2.0_f32;
    let (w_dip, h_dip) = STUDIO_WINDOW_SIZE;
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let target = Offscreen::new(&gpu.device, pw, ph);

    let sample_ms: [u32; 6] = [0, 60, 120, 180, 240, 320];

    for (tag, start_dark) in [("dark_to_light", true), ("light_to_dark", false)] {
        let mut st = StudioState::new();
        st.set_dark(start_dark);
        st.theme.language = MacLanguage::Zh;
        let mut rt = Runtime::new(st, studio_view, (w_dip, h_dip), Env::new(start_dark, scale));
        rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        rt.poll = Some(on_poll_state);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let btn_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("tb-theme-toggle"))
            .map(|e| e.rect)
            .expect("tb-theme-toggle rect");
        let (cx, cy) = (
            btn_rect[0] + btn_rect[2] * 0.5,
            btn_rect[1] + btn_rect[3] * 0.5,
        );
        // Crop 44×44 DIP around the 28×28 button (8 DIP padding on all sides) -> 88×88 px @ 2x.
        let crop_x0 = ((btn_rect[0] - 8.0).max(0.0) * scale).round() as u32;
        let crop_y0 = ((btn_rect[1] - 8.0).max(0.0) * scale).round() as u32;
        let crop_w = (44.0 * scale).round() as u32;
        let crop_h = (44.0 * scale).round() as u32;

        // Press & hold 100ms, then release at t = 0ms.
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        for _ in 0..5 {
            rt.frame(0.020);
        }
        rt.pointer_up(cx, cy);
        rt.frame(0.0);

        let mut crops: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut current_ms = 0u32;

        for &t_ms in &sample_ms {
            while current_ms < t_ms {
                let step_ms = (t_ms - current_ms).min(10);
                rt.frame(step_ms as f64 / 1000.0);
                current_ms += step_ms;
            }
            macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            let full_rgba = target.read(&gpu.device);

            let mut crop_rgba = vec![0u8; (crop_w * crop_h * 4) as usize];
            for y in 0..crop_h {
                let src_y = (crop_y0 + y).min(ph - 1);
                for x in 0..crop_w {
                    let src_x = (crop_x0 + x).min(pw - 1);
                    let si = ((src_y * pw + src_x) * 4) as usize;
                    let di = ((y * crop_w + x) * 4) as usize;
                    crop_rgba[di..di + 4].copy_from_slice(&full_rgba[si..si + 4]);
                }
            }

            if let Some(ref dir) = out_dir {
                write_png(
                    &dir.join(format!("{tag}_t{t_ms:03}ms_full.png")),
                    pw,
                    ph,
                    &full_rgba,
                );
                // 6× nearest-neighbor zoom crop for pixel-level inspection.
                const ZOOM: u32 = 6;
                let zw = crop_w * ZOOM;
                let zh = crop_h * ZOOM;
                let mut zoomed = vec![0u8; (zw * zh * 4) as usize];
                for y in 0..zh {
                    let sy = y / ZOOM;
                    for x in 0..zw {
                        let sx = x / ZOOM;
                        let si = ((sy * crop_w + sx) * 4) as usize;
                        let di = ((y * zw + x) * 4) as usize;
                        zoomed[di..di + 4].copy_from_slice(&crop_rgba[si..si + 4]);
                    }
                }
                write_png(
                    &dir.join(format!("{tag}_t{t_ms:03}ms_zoom6x.png")),
                    zw,
                    zh,
                    &zoomed,
                );
            }

            crops.push((t_ms, crop_rgba));
        }

        let crop_at = |ms: u32| -> &[u8] {
            crops
                .iter()
                .find(|(t, _)| *t == ms)
                .map(|(_, buf)| buf.as_slice())
                .expect("captured timestamp")
        };
        let max_diff = |a: &[u8], b: &[u8]| -> u8 {
            a.iter()
                .zip(b.iter())
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap_or(0)
        };

        let c180 = crop_at(180);
        let c240 = crop_at(240);
        let c320 = crop_at(320);
        assert_eq!(
            max_diff(c180, c240),
            0,
            "{tag}: t=180ms vs t=240ms button crop must be pixel-identical (zero flicker/blur)"
        );
        assert_eq!(
            max_diff(c240, c320),
            0,
            "{tag}: t=240ms vs t=320ms button crop must be pixel-identical (zero idle drift)"
        );
    }
}
