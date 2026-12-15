use super::*;

#[test]
fn motion_config_load_persist_and_seq_tracker_behave_cleanly() {
    let tmp = std::env::temp_dir().join("rune_mac_shell_motion_cfg_test.json");
    let _ = fs::remove_file(&tmp);

    let (def, _) = load_or_init_motion_config_at(Some(&tmp), true);
    assert_eq!(def, MotionConfig::default());
    assert!(tmp.exists());

    let mut custom = def;
    custom.measured.dock_autohide_delay_ms = 0;
    custom.reduce_motion_override = Some(true);
    let mtime = persist_motion_config_at(Some(&tmp), &custom);
    assert!(mtime.is_some());

    let (reloaded, _) = load_or_init_motion_config_at(Some(&tmp), false);
    assert_eq!(reloaded.measured.dock_autohide_delay_ms, 0);
    assert!(reloaded.resolve_effective_reduce_motion(false));
    let _ = fs::remove_file(&tmp);

    let mut tracker = DockWindowSeqTracker::default();
    let make_snap = |fg_hwnd: isize, min2: bool| DockSnapshot {
        apps: vec![DockAppEntry {
            app_id: "code".into(),
            title: "Code".into(),
            exe_path: None,
            launch_path: None,
            is_pinned: true,
            is_running: true,
            is_active: fg_hwnd != 0,
            hwnds: vec![101, 102],
            windows: vec![
                shell_win32::DockWindowItem {
                    hwnd: 101,
                    title: "W1".into(),
                    is_active: fg_hwnd == 101,
                    is_minimized: false,
                },
                shell_win32::DockWindowItem {
                    hwnd: 102,
                    title: "W2".into(),
                    is_active: fg_hwnd == 102,
                    is_minimized: min2,
                },
            ],
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        }],
        foreground: shell_win32::ForegroundInfo {
            hwnd: fg_hwnd,
            process_name: "Code.exe".into(),
            app_name: "Code".into(),
            window_title: "W1".into(),
        },
        revision: 1,
    };
    tracker.observe_snapshot(&make_snap(101, false));
    tracker.observe_snapshot(&make_snap(102, false));
    assert!(tracker.active_seq_for(102) > tracker.active_seq_for(101));
    tracker.observe_snapshot(&make_snap(101, true));
    assert!(tracker.minimized_seq_for(102) > 0);
}

#[test]
fn workarea_policy_respects_reserves_and_never_reserves_bottom_when_dock_hidden() {
    let (rt, _w1, _w2, _w3, cleanup) = make_test_headless_runtime("workarea_policy");
    rt.set_dock_auto_hide(false);
    // Default: reserve_menubar_workarea = true, reserve_dock_workarea = false -> bottom reserve 0.
    let p_default = rt.current_workarea_policy();
    assert!(p_default.reserve_top_menubar);
    assert!(!p_default.reserve_bottom_dock);
    assert_eq!(p_default.dock_reserve_px, 0);

    // Enable bottom dock reserve while Dock is visible -> reserves non-zero bottom px.
    rt.set_reserve_dock_workarea(true);
    let p_dock_visible = rt.current_workarea_policy();
    assert!(p_dock_visible.reserve_bottom_dock);
    assert!(p_dock_visible.dock_reserve_px > 0);

    // Hide the Dock (`dock_auto_hide = true`) -> MUST strictly clear bottom reserve to 0 even
    // while `reserve_dock_workarea` preference remains enabled!
    rt.set_dock_auto_hide(true);
    let p_dock_hidden = rt.current_workarea_policy();
    assert!(!p_dock_hidden.reserve_bottom_dock);
    assert_eq!(p_dock_hidden.dock_reserve_px, 0);
    assert!(rt.reserve_dock_workarea());

    // Disable top MenuBar reserve -> policy and `usable_desktop_rect()` both release top strip.
    rt.set_reserve_menubar_workarea(false);
    let p_no_top = rt.current_workarea_policy();
    assert!(!p_no_top.reserve_top_menubar);
    assert_eq!(rt.usable_desktop_rect().top, rt.current_layout().monitor_origin.1);

    for p in cleanup {
        let _ = fs::remove_file(p);
    }
}

#[test]
fn live_settings_setters_persist_without_reentrant_settings_store_deadlock() {
    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("rune_shell_live_settings_test_{pid}"));
    let pin_path = base.with_extension("pins.json");
    let settings_path = base.with_extension("settings.json");
    let _ = fs::remove_file(&pin_path);
    let _ = fs::remove_file(&settings_path);

    let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
        0, 0, 2560, 1440, 144,
    ));
    let icon_store = Arc::new(UiIconStore::default());
    let mb_app = rune::App::new(rune::AppSpec::new(
        "Test Primary MenuBar",
        layout.menubar_size_dip,
        MenuBarState::default,
        shell_ui::menubar_view,
    ));
    let dock_app = rune::App::new(rune::AppSpec::new(
        "Test Dock",
        layout.dock_size_dip,
        DockState::default,
        shell_ui::dock_view,
    ));
    let pop_app = rune::App::new(rune::AppSpec::new(
        "Test Popover",
        (320.0, 240.0),
        PopoverState::default,
        shell_ui::popover_view,
    ));
    let sp_app = rune::App::new(rune::AppSpec::new(
        "Test Spotlight",
        (640.0, 64.0),
        SpotlightState::default,
        shell_ui::spotlight_view,
    ));

    let pin_store = PinStore::load_or_seed_at(pin_path.clone(), Vec::new);
    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let rt = ShellRuntime::new(
        layout,
        false,
        icon_store,
        mb_app.handle(),
        dock_app.handle(),
        pop_app.handle(),
        sp_app.handle(),
        Vec::new(),
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    );

    for style in [
        shell_win32::GlassEffectStyle::LiquidGlass,
        shell_win32::GlassEffectStyle::LightBlur,
        shell_win32::GlassEffectStyle::Translucent,
        shell_win32::GlassEffectStyle::Solid,
    ] {
        rt.set_glass_effect_style(style);
    }
    rt.set_glass_blur_strength(72);
    rt.set_glass_refraction_strength(58);
    rt.set_window_animation_style(shell_win32::WindowAnimationStyle::Scale);
    rt.set_menubar_tray_spacing_dip(10);
    rt.set_menubar_tray_hover_bg(true);
    rt.set_menubar_frosted_bar(true);
    rt.set_launchpad_fullscreen(true);
    rt.set_launchpad_grid(6, 4);
    rt.set_reserve_menubar_workarea(false);
    rt.set_reserve_dock_workarea(false);
    rt.set_game_mode(true);
    assert!(rt.game_mode_enabled());
    rt.set_focused_fullscreen_monitor(Some(0x100));
    let lock = rt.game_mode_lock_state();
    assert!(lock.is_active());
    assert!(lock.locks_monitor(0x100));
    assert!(!lock.locks_monitor(0x200));
    assert!(rt.is_game_mode_locked_on_monitor(0x100));

    assert!(
        rt.motion_state
            .settings_file_mtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some(),
        "live settings writes must update settings_file_mtime without self-deadlock"
    );

    let reloaded = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let saved = reloaded.settings();
    assert_eq!(saved.glass_effect_style, shell_win32::GlassEffectStyle::Solid);
    assert_eq!(saved.glass_blur_strength, 72);
    assert_eq!(saved.glass_refraction_strength, 58);
    assert_eq!(
        saved.window_animation_style,
        shell_win32::WindowAnimationStyle::Scale
    );
    assert_eq!(saved.menubar_tray_spacing_dip, 10);
    assert!(saved.menubar_tray_hover_bg);
    assert!(saved.menubar_frosted_bar);
    assert!(saved.launchpad_fullscreen);
    assert_eq!((saved.launchpad_columns, saved.launchpad_rows), (6, 4));
    assert!(!saved.reserve_menubar_workarea);
    assert!(!saved.reserve_dock_workarea);
    assert!(saved.game_mode);

    let mut reloaded_cfg = saved.clone();
    reloaded_cfg.game_mode = false;
    rt.apply_live_dock_settings_from_struct(&reloaded_cfg);
    assert!(!rt.game_mode_enabled());
    assert!(!rt.game_mode_lock_state().is_active());

    rt.set_game_mode(true);
    assert!(rt.game_mode_enabled());
    rt.reset_shell_preferences_to_defaults();
    assert!(!rt.game_mode_enabled());
    let after_reset = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let reset = after_reset.settings();
    assert_eq!(
        reset.glass_effect_style,
        shell_win32::GlassEffectStyle::default()
    );
    assert!(!reset.menubar_frosted_bar);
    assert!(reset.reserve_menubar_workarea);
    assert!(!reset.game_mode);

    let _ = fs::remove_file(pin_path);
    let _ = fs::remove_file(settings_path);
}

