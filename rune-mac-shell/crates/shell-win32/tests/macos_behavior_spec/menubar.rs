// ===========================================================================
// 4. MenuBar Gestures, Disabled Items, Option Alternates, DND Clock, HUD, Alt+~
// ===========================================================================

#[test]
fn spec_menubar_dual_mode_gesture_fsm() {
    assert_eq!(MENU_CLICK_VS_DRAG_THRESHOLD_MS, 400);
    let mut fsm = MenuBarGestureFsm::new();
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 1: press & release in title < 400ms -> OpenSticky; moving across titles does NOT auto-switch.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 0,
            now_ms: 100
        }),
        MenuBarGestureAction::OpenMenu { title_idx: 0 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 280,
            inside_original_title: true,
            over_popover_item: None
        }),
        MenuBarGestureAction::EnterSticky { title_idx: 0 }
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 0
        }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: Some(1),
            over_popover_item: None
        }),
        MenuBarGestureAction::None
    );
    assert_eq!(
        fsm.state(),
        &MenuBarGestureState::OpenSticky {
            active_title_idx: 0
        }
    );
    // Explicit click on another title switches cleanly.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 1,
            now_ms: 350
        }),
        MenuBarGestureAction::SwitchMenu { title_idx: 1 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 380,
            inside_original_title: true,
            over_popover_item: None
        }),
        MenuBarGestureAction::EnterSticky { title_idx: 1 }
    );
    // Re-clicking active sticky title closes menu cleanly.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 1,
            now_ms: 400
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2a: hold press, drag into PopoverWindow over disabled item -> CancelClose on release.
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
            title_idx: 1,
            now_ms: 1000
        }),
        MenuBarGestureAction::OpenMenu { title_idx: 1 }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: None,
            over_popover_item: Some(("win:close".into(), false))
        }),
        MenuBarGestureAction::UpdateHover { item_id: None }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 1500,
            inside_original_title: false,
            over_popover_item: Some(("win:close".into(), false))
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2b: hold press, drag into PopoverWindow over enabled item -> ExecuteAndFlash on release.
    fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
        title_idx: 1,
        now_ms: 2000,
    });
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerMove {
            inside_original_title: false,
            over_title: None,
            over_popover_item: Some(("win:tile_left".into(), true))
        }),
        MenuBarGestureAction::UpdateHover {
            item_id: Some("win:tile_left".into())
        }
    );
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 2450,
            inside_original_title: false,
            over_popover_item: Some(("win:tile_left".into(), true))
        }),
        MenuBarGestureAction::ExecuteAndFlash {
            title_idx: 1,
            item_id: "win:tile_left".into()
        }
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);

    // Mode 2c: hold press, release outside popover/title -> CancelClose.
    fsm.handle(MenuBarGestureEvent::PointerDownOnTitle {
        title_idx: 2,
        now_ms: 3000,
    });
    fsm.handle(MenuBarGestureEvent::PointerMove {
        inside_original_title: false,
        over_title: None,
        over_popover_item: None,
    });
    assert_eq!(
        fsm.handle(MenuBarGestureEvent::PointerUp {
            now_ms: 3600,
            inside_original_title: false,
            over_popover_item: None
        }),
        MenuBarGestureAction::CancelClose
    );
    assert_eq!(fsm.state(), &MenuBarGestureState::Closed);
}

#[test]
fn spec_fixed_disabled_items_live_option_alternates_and_shell_actions() {
    let locale = UiLocale::EnUs;
    let s: &I18nStrings = locale.strings();

    // Fixed disabled items: unavailable window actions stay in place with `enabled: false`.
    let enabled_items = build_window_menu_items(locale, true, false);
    let disabled_items = build_window_menu_items(locale, false, false);
    assert_eq!(
        disabled_items.len(),
        enabled_items.len(),
        "unavailable Window menu items must remain fixed in place rather than dropped"
    );
    let action_count = disabled_items
        .iter()
        .filter(|it| matches!(it, PopoverMenuItem::Action { .. }))
        .count();
    let disabled_action_count = disabled_items
        .iter()
        .filter(|it| matches!(it, PopoverMenuItem::Action { enabled: false, .. }))
        .count();
    assert!(action_count > 0);
    assert_eq!(disabled_action_count, action_count);

    let fired = Arc::new(Mutex::new(Vec::<String>::new()));
    let fired_cb = Arc::clone(&fired);
    let mut pop = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: disabled_items,
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new(move |id| {
                fired_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
    );
    pop.snap_open_settled();

    // Hit-testing a disabled row yields `enabled: false`; drag hover & execute ignore it.
    let disabled_hit = pop
        .hit_test_menu_item_at(40.0, 20.0)
        .expect("first row hit");
    assert!(!disabled_hit.enabled);
    let hover_hit = pop.set_drag_hover_point(Some((40.0, 20.0)));
    assert!(hover_hit.is_some());
    assert_eq!(pop.hovered_menu_index, None);
    assert!(!pop.execute_menu_hit_with_flash(&disabled_hit));
    assert!(pop.active_confirm_flash().is_none());
    assert!(fired.lock().unwrap().is_empty());

    // Live Option (Alt) alternates on Apple, Window, and Dock items.
    let apple_items = build_apple_menu_items(locale, false);
    let about_item = &apple_items[0];
    assert_eq!(about_item.effective_id(false), Some("apple:about"));
    assert_eq!(about_item.effective_label(false), Some(s.menu_about_pc));
    assert_eq!(about_item.effective_id(true), Some("apple:system_info"));
    assert_eq!(about_item.effective_label(true), Some(s.menu_system_info));

    let mut apple_pop = PopoverState::new(
        PopoverContent::Menu {
            title: None,
            items: apple_items,
        },
        PopoverCallbacks {
            on_menu_action: Some(Arc::new({
                let f = Arc::clone(&fired);
                move |id| f.lock().unwrap().push(id.to_string())
            })),
            ..Default::default()
        },
    );
    apple_pop.snap_open_settled();
    let hit_no_alt = apple_pop.hit_test_menu_item_at(40.0, 20.0).expect("row 0");
    assert_eq!(hit_no_alt.id, "apple:about");
    apple_pop.set_option_alt_held(true);
    let hit_with_alt = apple_pop.hit_test_menu_item_at(40.0, 20.0).expect("row 0");
    assert_eq!(hit_with_alt.id, "apple:system_info");

    // Verify Rune view renders and updates live option_alt_held hit-test resolution.
    let pop_size = apple_pop.size_dip();
    let mut rt = Runtime::new(apple_pop, popover_view, pop_size, Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(rt.find("popover-item-apple:about").is_some());
    assert_eq!(
        rt.state
            .hit_test_menu_item_at(40.0, 20.0)
            .expect("alt hit")
            .id,
        "apple:system_info"
    );
    rt.state.set_option_alt_held(false);
    rt.frame(0.016);
    assert_eq!(
        rt.state
            .hit_test_menu_item_at(40.0, 20.0)
            .expect("normal hit")
            .id,
        "apple:about"
    );
    rt.state.set_option_alt_held(true);
    rt.frame(0.016);

    // Window & Dock Option alternates (including red destructive Force Quit).
    let win_items = build_window_menu_items(locale, true, false);
    let close_item = win_items
        .iter()
        .find(|it| it.effective_id(false) == Some("win:close"))
        .expect("win:close");
    assert_eq!(close_item.effective_id(true), Some("win:close_all"));
    assert_eq!(
        close_item.effective_label(true),
        Some(s.menu_close_all_windows)
    );
    let min_item = win_items
        .iter()
        .find(|it| it.effective_id(false) == Some("win:minimize"))
        .expect("win:minimize");
    assert_eq!(min_item.effective_id(true), Some("win:minimize_all"));
    assert_eq!(
        min_item.effective_label(true),
        Some(s.menu_minimize_all_windows)
    );

    let dock_hide_item = PopoverMenuItem::action("dock:hide", s.menu_hide)
        .alt("dock:hide_others", s.menu_hide_others);
    assert_eq!(dock_hide_item.effective_id(false), Some("dock:hide"));
    assert_eq!(dock_hide_item.effective_id(true), Some("dock:hide_others"));
    assert_eq!(
        dock_hide_item.effective_label(true),
        Some(s.menu_hide_others)
    );

    let dock_quit_item = PopoverMenuItem::action("dock:quit", s.menu_quit)
        .alt("dock:force_quit", s.menu_force_quit)
        .alt_destructive(true);
    assert!(!dock_quit_item.effective_destructive(false));
    assert!(dock_quit_item.effective_destructive(true));
    assert_eq!(dock_quit_item.effective_id(true), Some("dock:force_quit"));
    assert_eq!(
        dock_quit_item.effective_label(true),
        Some(s.menu_force_quit)
    );

    // ShellAction::from_menu_action_id resolution for normal & Option-alternate actions.
    assert_eq!(
        ShellAction::from_menu_action_id("apple:about", true),
        Some(ShellAction::OpenSystemInfo)
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:system_info", false),
        Some(ShellAction::OpenSystemInfo)
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:lock", false),
        Some(ShellAction::LockScreen {
            skip_confirm: false
        })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:lock", true),
        Some(ShellAction::LockScreen { skip_confirm: true })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("apple:sleep", true),
        Some(ShellAction::Sleep { skip_confirm: true })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("win:close", true),
        Some(ShellAction::CloseAllWindows { app_id: None })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("win:minimize", true),
        Some(ShellAction::MinimizeAllWindows { app_id: None })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("dock:hide_others", true),
        Some(ShellAction::HideOtherApps {
            target_app_id: None
        })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("win:force_quit", true),
        Some(ShellAction::ForceQuitApp { app_id: None })
    );
    assert_eq!(
        ShellAction::from_menu_action_id("dock:force_quit:notepad", true),
        Some(ShellAction::ForceQuitApp {
            app_id: Some("notepad".into())
        })
    );

    // Confirmation flash completes 1 pulse (45ms off -> 45ms on) + 100ms fadeout and invokes callback once.
    assert!(rt.state.execute_menu_hit_with_flash(&hit_with_alt));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::Off))
    );
    // First tick anchors `started_at` at t = 0.000 (immune to stale idle `clock_now`).
    assert!(rt.state.advance_confirm_flash(0.000));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::Off))
    );
    assert!(rt.state.advance_confirm_flash(0.050));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::On))
    );
    assert!(rt.state.advance_confirm_flash(0.130));
    assert_eq!(
        rt.state.active_confirm_flash(),
        Some(("apple:system_info", MenuConfirmFlashPhase::FadeOut))
    );
    assert!(!rt.state.advance_confirm_flash(0.200));
    assert_eq!(
        fired.lock().unwrap().as_slice(),
        &["apple:system_info".to_string()]
    );
}

#[test]
fn spec_clock_alt_click_dnd_tahoe_volume_hud_and_alt_tilde_cycling() {
    // 1. Clock Alt+Click toggles `do_not_disturb` without opening Clock popover and renders moon.
    let popover_triggers = Arc::new(AtomicUsize::new(0));
    let clock_alt_clicks = Arc::new(AtomicUsize::new(0));
    let dnd_toggles = Arc::new(AtomicUsize::new(0));
    let pt_cb = Arc::clone(&popover_triggers);
    let ca_cb = Arc::clone(&clock_alt_clicks);
    let dt_cb = Arc::clone(&dnd_toggles);

    let mb_state = MenuBarState {
        active_app_name: "Finder".into(),
        clock_text: "Thu Nov 26 10:31".into(),
        option_alt_held: true,
        callbacks: MenuBarCallbacks {
            on_popover_trigger: Some(Arc::new(move |_| {
                pt_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_clock_alt_click: Some(Arc::new(move || {
                ca_cb.fetch_add(1, Ordering::SeqCst);
            })),
            on_toggle_dnd: Some(Arc::new(move || {
                dt_cb.fetch_add(1, Ordering::SeqCst);
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut mb_rt = Runtime::new(
        mb_state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);
    assert!(mb_rt.find("menubar-dnd-moon").is_none());

    let (clk_x, clk_y) = mb_rt.find("menubar-clock").expect("clock button");
    assert!(mb_rt.state.is_clock_hit_dip(clk_x, clk_y));
    assert_eq!(
        hit_test_menubar_trigger_dip(clk_x, clk_y).map(|t| t.kind()),
        Some(MenuBarTriggerKind::Clock)
    );
    // Single-channel MenuSessionFsm invariant: Rune pointer events on Clock do not fire
    // duplicate popover/DND triggers; Win32 WM_LBUTTONDOWN routes Alt+Click directly to
    // `MenuBarState::handle_clock_alt_click()`.
    mb_rt.pointer_down(clk_x, clk_y);
    mb_rt.frame(0.016);
    mb_rt.pointer_up(clk_x, clk_y);
    mb_rt.frame(0.016);
    assert_eq!(popover_triggers.load(Ordering::SeqCst), 0);
    assert_eq!(clock_alt_clicks.load(Ordering::SeqCst), 0);

    mb_rt.update(|state, _tx| state.handle_clock_alt_click());
    mb_rt.frame(0.016);

    assert!(mb_rt.state.do_not_disturb);
    assert_eq!(popover_triggers.load(Ordering::SeqCst), 0);
    assert_eq!(clock_alt_clicks.load(Ordering::SeqCst), 1);
    assert_eq!(dnd_toggles.load(Ordering::SeqCst), 1);
    assert!(mb_rt.find("menubar-dnd-moon").is_some());

    // 2. Tahoe mini Volume HUD hold/fade schedule + <= 80ms reduce-motion fade.
    mb_rt.state.show_volume_hud(64, false, 1000);
    let hud_0 = mb_rt.state.volume_hud_state();
    assert!(hud_0.visible);
    assert_eq!(hud_0.level, 64);
    assert!(!hud_0.muted);
    assert_eq!(hud_0.deadline_ms, 2200);
    assert!((hud_0.opacity - 1.0).abs() < 1e-6);

    // Still holding before 1000 + 1200 = 2200ms.
    assert!(mb_rt.state.tick_volume_hud(2199));
    assert!((mb_rt.state.volume_hud_state().opacity - 1.0).abs() < 1e-6);

    // Normal fade over 250ms (2200..2450ms).
    assert!(mb_rt.state.tick_volume_hud(2325));
    let mid_opacity = mb_rt.state.volume_hud_state().opacity;
    assert!(mid_opacity > 0.45 && mid_opacity < 0.55);
    assert!(!mb_rt.state.tick_volume_hud(2450));
    assert!(!mb_rt.state.volume_hud_state().visible);

    // Reduce Motion caps Volume HUD fade to <= 80ms (default 75ms).
    mb_rt.state.reduce_motion = true;
    mb_rt.state.show_volume_hud(0, true, 5000);
    assert!(mb_rt.state.tick_volume_hud(6200));
    assert!(!mb_rt.state.tick_volume_hud(6280));
    assert!(!mb_rt.state.volume_hud_state().visible);

    // Verify Tahoe Volume HUD element tree builds cleanly without panics.
    let _hud_el = build_volume_hud_tree(64, false, UiLocale::EnUs, true);

    // 3. `Alt+~` / `Alt+Shift+~` window cycling: strictly non-minimized, non-hidden,
    // non-fullscreen windows of the foreground app on the same monitor.
    let candidates = vec![
        CycleWindowCandidate {
            hwnd: 100,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 200,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: true, // excluded: minimized
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 300,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: true, // excluded: app-hidden
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 400,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: true, // excluded: fullscreen
        },
        CycleWindowCandidate {
            hwnd: 500,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 2, // excluded: different monitor
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 600,
            pid: 9999,
            app_id: "chrome".into(), // excluded: different app
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 700,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
        CycleWindowCandidate {
            hwnd: 800,
            pid: 4242,
            app_id: "code".into(),
            monitor_id: 1,
            is_visible: true,
            is_minimized: false,
            is_hidden: false,
            is_fullscreen: false,
        },
    ];

    // Forward ring: 100 -> 700 -> 800 -> 100
    assert_eq!(select_next_cycle_window(&candidates, 100, false), Some(700));
    assert_eq!(select_next_cycle_window(&candidates, 700, false), Some(800));
    assert_eq!(select_next_cycle_window(&candidates, 800, false), Some(100));

    // Reverse ring: 100 -> 800 -> 700 -> 100
    assert_eq!(select_next_cycle_window(&candidates, 100, true), Some(800));
    assert_eq!(select_next_cycle_window(&candidates, 800, true), Some(700));
    assert_eq!(select_next_cycle_window(&candidates, 700, true), Some(100));
}
