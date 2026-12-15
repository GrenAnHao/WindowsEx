//! End-to-end integration tests verifying `shell-app` Dock, MenuBar, Control Center slider
//! capture, 300ms Core Audio optimistic poll suppression, Volume HUD mutual exclusion, 20 DIP
//! shadow margin geometry, and Desktop-focus MenuBar menu behavior.

#[allow(dead_code)]
#[path = "../src/genie_actor/mod.rs"]
mod genie_actor;
#[allow(dead_code)]
#[path = "../src/layout/mod.rs"]
mod layout;
#[allow(dead_code)]
#[path = "../src/multi_monitor.rs"]
mod multi_monitor;
#[allow(dead_code)]
#[path = "../src/os_services/mod.rs"]
mod os_services;
#[allow(dead_code)]
#[path = "../src/popovers/mod.rs"]
mod popovers;
#[allow(dead_code)]
#[path = "../src/spotlight.rs"]
mod spotlight;
#[allow(dead_code)]
#[path = "../src/widgets/mod.rs"]
mod widgets;
#[allow(dead_code)]
#[path = "../src/state/mod.rs"]
mod state;
#[allow(dead_code)]
#[path = "../src/watchdog.rs"]
mod watchdog;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::{App, AppSpec, Env, Runtime};
use shell_compositor::{
    MenuDragTarget, RectPx, expand_card_rect_with_shadow_margin_px,
    hit_test_menubar_and_popover_rects,
};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, CONTROL_CENTER_WIDTH_DIP, DOCK_WINDOW_HEIGHT_DIP, DockState,
    MENUBAR_HEIGHT_DIP, MenuBarPopoverTrigger, MenuBarState, MenuBarTriggerKind,
    POPOVER_SHADOW_MARGIN_DIP, PopoverContent, PopoverMenuItem, PopoverState,
    SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP, SPOTLIGHT_WIDTH_DIP, SpotlightState, UiLocale, dock_view,
    hit_test_menubar_trigger_dip, menubar_view, popover_view, spotlight_view,
};
use shell_win32::{
    DockAppEntry, DockSnapshot, DragTarget, ForegroundInfo, MenuSessionAction, MenuSessionEvent,
    MenuSessionFsm, MenuSessionState, MenuSessionTrigger, PinStore, PopoverReleaseHit,
    ShellSettingsStore,
};

use layout::compute_shell_layout;
use popovers::{
    PopoverController, VolumeHudController, build_control_center_state, build_dock_app_menu_content,
    build_popover_callbacks, handle_menubar_trigger, switch_menubar_menu_in_place,
    volume_scalar_from_slider_rect_x_dip,
};
use spotlight::SpotlightController;
use state::{ShellRuntime, UiIconStore, VOLUME_USER_OVERRIDE_MS, VolumeOverrideTracker};

struct TempFilesGuard(Vec<PathBuf>);

impl Drop for TempFilesGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

struct TestHarness {
    runtime: Arc<ShellRuntime>,
    popovers: Arc<Mutex<PopoverController>>,
    spotlight: Arc<Mutex<SpotlightController>>,
    volume_hud: Arc<Mutex<VolumeHudController>>,
    _cleanup: TempFilesGuard,
}

fn build_test_harness(tag: &str) -> TestHarness {
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.0);
    let temp_dir = std::env::temp_dir();
    let pid = std::process::id();
    let settings_path = temp_dir.join(format!("rune_shell_test_{tag}_{pid}_settings.json"));
    let pins_path = temp_dir.join(format!("rune_shell_test_{tag}_{pid}_pins.json"));
    let _ = std::fs::remove_file(&settings_path);
    let _ = std::fs::remove_file(&pins_path);

    let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
    let pin_store = PinStore::load_or_seed_at(pins_path.clone(), Vec::new);

    let menubar_app = App::new(AppSpec::new(
        "Test MenuBar",
        (1920.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    let dock_app = App::new(AppSpec::new(
        "Test Dock",
        (layout.dock_size_dip.0, DOCK_WINDOW_HEIGHT_DIP),
        DockState::default,
        dock_view,
    ));
    let popover_app = App::new(AppSpec::new(
        "Test Popover",
        (CONTROL_CENTER_WIDTH_DIP, CONTROL_CENTER_TOTAL_HEIGHT_DIP),
        PopoverState::default,
        popover_view,
    ));
    let spotlight_app = App::new(AppSpec::new(
        "Test Spotlight",
        (SPOTLIGHT_WIDTH_DIP, SPOTLIGHT_SEARCH_ROW_HEIGHT_DIP + 2.0),
        SpotlightState::default,
        spotlight_view,
    ));
    let hud_app = App::new(AppSpec::new(
        "Test Volume HUD",
        (200.0, 44.0),
        PopoverState::default,
        popover_view,
    ));

    let runtime = Arc::new(ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        menubar_app.handle(),
        dock_app.handle(),
        popover_app.handle(),
        spotlight_app.handle(),
        Vec::<DockAppEntry>::new(),
        pin_store,
        settings_store,
        UiLocale::EnUs,
        false,
        None,
    ));
    let popovers = Arc::new(Mutex::new(PopoverController::new("Alt+Space".into(), false)));
    let spotlight = Arc::new(Mutex::new(SpotlightController::new(false)));
    let volume_hud = Arc::new(Mutex::new(VolumeHudController::new(hud_app.handle(), false)));
    if let Ok(mut p) = popovers.lock() {
        p.set_volume_hud(Arc::downgrade(&volume_hud));
    }

    TestHarness {
        runtime,
        popovers,
        spotlight,
        volume_hud,
        _cleanup: TempFilesGuard(vec![settings_path, pins_path]),
    }
}

#[test]
fn control_center_diagonal_500_step_volume_sweep_blocks_stale_polls_autohide_and_hud() {
    let h = build_test_harness("cc_500_step");
    let rt = &h.runtime;

    // Seed clean baseline: Auto-Hide OFF, initial volume 84%.
    assert!(!rt.dock_auto_hide_enabled.load(Ordering::Acquire));
    rt.apply_user_volume_input(0.84, true);
    assert_eq!(
        rt.last_system_status
            .read()
            .unwrap()
            .volume_percent,
        Some(84)
    );

    // Open Control Center via MenuSessionFsm (`Idle -> OpeningPress -> StickyOpen`).
    let cc_trigger = MenuBarPopoverTrigger::ControlCenter {
        anchor_x_dip: 1760.0,
    };
    let a1 = rt.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::ControlCenter,
    });
    assert_eq!(
        a1,
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::ControlCenter
        }
    );
    assert!(!rt.is_outside_dismiss_allowed());
    handle_menubar_trigger(cc_trigger, rt, &h.popovers, &h.spotlight);
    assert!(rt.is_control_center_open());
    assert!(rt.is_control_center_open.load(Ordering::Acquire));

    let a2 = rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::ControlCenter),
        in_menubar: true,
        popover_hit: None,
    });
    assert_eq!(
        a2,
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::ControlCenter
        }
    );
    assert!(rt.is_outside_dismiss_allowed());

    // Volume HUD triggered while Control Center is open must remain strictly suppressed.
    {
        let mut hud = h.volume_hud.lock().unwrap();
        hud.show(50, false, rt, 1000);
        assert!(!hud.is_visible());
    }

    // Mount real `popover_view` via Rune headless Runtime to get laid-out slider & Auto-Hide tile rects.
    let mut cc_state = PopoverState::new(
        PopoverContent::ControlCenter(build_control_center_state(rt)),
        build_popover_callbacks(
            Arc::clone(rt),
            Arc::clone(&h.popovers),
            Arc::clone(&h.spotlight),
        ),
    );
    cc_state.set_shadow_margin_dip(POPOVER_SHADOW_MARGIN_DIP);
    cc_state.snap_open_settled();
    let win_size = cc_state.window_size_dip();
    let mut ui_rt = Runtime::new(cc_state, popover_view, win_size, Env::new(true, 2.0));
    ui_rt.frame(0.0);
    ui_rt.frame(1.0 / 60.0);

    let slider_rect = ui_rt
        .state
        .volume_slider_rect_in_window_dip()
        .expect("Control Center volume slider laid out");
    let autohide_pos = ui_rt
        .find("cc-toggle-autohide")
        .expect("Control Center Auto-Hide tile laid out");

    // Start volume slider capture drag (`BeginDrag { VolumeSlider }`) at 84%.
    let _ = rt.handle_menu_session(MenuSessionEvent::BeginDrag {
        target: DragTarget::VolumeSlider,
    });
    assert_eq!(rt.menu_session_active_drag(), Some(DragTarget::VolumeSlider));
    assert!(!rt.is_outside_dismiss_allowed());
    ui_rt.state.set_active_slider_drag(true);
    ui_rt.frame(1.0 / 60.0);

    let (sx, sy, sw, sh) = slider_rect;
    let thumb_inset = 2.0_f32;
    let thumb_size = 20.0_f32;
    let min_center = sx + thumb_inset + thumb_size * 0.5;
    let span = (sw - thumb_size - thumb_inset * 2.0).max(1.0);
    let x_for_pct = |pct: f32| -> f32 { min_center + span * (pct / 100.0) };

    let x_start = x_for_pct(84.0);
    let x_end = x_for_pct(68.0);
    let y_start = sy + sh * 0.5;
    let y_end = autohide_pos.1 - 30.0; // Sweeps diagonally across Auto-Hide tile & outside card

    let mut prev_vol = 84_u8;
    for step in 0..=500 {
        let t = (step as f32) / 500.0;
        let win_x = x_start + (x_end - x_start) * t;
        let _ignored_diagonal_y = y_start + (y_end - y_start) * t;

        // X-only mapping identical to live `MenuSurfaceEvent::MouseMove`.
        let scalar = volume_scalar_from_slider_rect_x_dip(slider_rect, win_x);
        assert!(
            (scalar - ui_rt.state.volume_scalar_from_window_x_dip(win_x).unwrap()).abs() < 1e-5
        );
        rt.apply_user_volume_input(scalar, true);

        let cur_vol = rt
            .last_system_status
            .read()
            .unwrap()
            .volume_percent
            .expect("volume present");
        assert!(
            cur_vol <= prev_vol && (68..=84).contains(&cur_vol),
            "step {step}: volume bounced! prev={prev_vol}, cur={cur_vol}"
        );
        prev_vol = cur_vol;

        // Inject stale polled COM values (`7%`, `84%`, `12% muted`) throughout the drag:
        // every single one MUST be rejected without bouncing the volume!
        let stale_pct = match step % 3 {
            0 => 7,
            1 => 84,
            _ => 12,
        };
        assert!(
            !rt.accept_polled_system_volume(stale_pct, step % 3 == 2),
            "step {step}: stale COM poll accepted during VolumeSlider drag"
        );
        assert_eq!(
            rt.last_system_status.read().unwrap().volume_percent,
            Some(cur_vol)
        );
        assert!(!rt.last_system_status.read().unwrap().is_muted);

        // Even while pointer moves diagonally over Auto-Hide (or clicks there), Auto-Hide stays locked!
        if step % 100 == 50 {
            ui_rt.pointer_move(autohide_pos.0, autohide_pos.1);
            ui_rt.pointer_down(autohide_pos.0, autohide_pos.1);
            ui_rt.pointer_up(autohide_pos.0, autohide_pos.1);
            ui_rt.frame(1.0 / 60.0);
            assert!(
                !rt.dock_auto_hide_enabled.load(Ordering::Acquire),
                "step {step}: Auto-Hide toggled during locked slider drag"
            );
            let mut hud = h.volume_hud.lock().unwrap();
            hud.show(cur_vol, false, rt, 1000 + step as u64);
            assert!(!hud.is_visible());
        }
    }
    assert_eq!(prev_vol, 68);

    // Release pointer outside card bounds while ending VolumeSlider drag: stays StickyOpen at 68%.
    ui_rt.state.set_active_slider_drag(false);
    let rel = rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: None,
        in_menubar: false,
        popover_hit: Some(PopoverReleaseHit::OutsideCard),
    });
    assert_eq!(
        rel,
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::ControlCenter
        }
    );
    assert_eq!(rt.menu_session_active_drag(), None);
    assert!(rt.is_outside_dismiss_allowed());

    // Within 300ms post-release, stale polled COM readbacks like 7% are STILL rejected.
    assert!(!rt.accept_polled_system_volume(7, true));
    assert_eq!(
        rt.last_system_status.read().unwrap().volume_percent,
        Some(68)
    );
    let snap_ov = rt.volume_override_snapshot();
    assert_eq!(snap_ov.optimistic_volume, Some((68, false)));
    assert!(snap_ov.volume_user_override_until.is_some());

    // After the 300ms cooldown expires, polled COM readbacks are accepted again cleanly.
    let mut tracker = VolumeOverrideTracker::default();
    let t0 = std::time::Instant::now();
    tracker.record_user_override(68, false, t0);
    assert!(!tracker.should_accept_polled(None, t0 + Duration::from_millis(VOLUME_USER_OVERRIDE_MS - 10)));
    assert!(tracker.should_accept_polled(None, t0 + Duration::from_millis(VOLUME_USER_OVERRIDE_MS + 1)));

    // Verify shadow margin expansion math aligns outer window & inner card rects.
    let card_px = RectPx::new(1612, 34, 1912, 434);
    let (outer_px, inner_client_px) =
        expand_card_rect_with_shadow_margin_px(card_px, POPOVER_SHADOW_MARGIN_DIP, 2.0);
    let m_px = (POPOVER_SHADOW_MARGIN_DIP * 2.0).ceil() as i32;
    assert_eq!(
        outer_px,
        RectPx::new(
            card_px.left - m_px,
            card_px.top - m_px,
            card_px.right + m_px,
            card_px.bottom + m_px
        )
    );
    assert_eq!(
        inner_client_px,
        RectPx::new(m_px, m_px, m_px + card_px.width(), m_px + card_px.height())
    );
}

#[test]
fn desktop_focus_opens_window_and_workspace_menus_disabled_and_plain_clock_never_opens_cc() {
    let h = build_test_harness("desktop_focus_clock");
    let rt = &h.runtime;

    // 1. Focus an external app window first (`0x1234`), then switch to Desktop (`hwnd == 0`).
    let app_snap = DockSnapshot {
        apps: Vec::new(),
        foreground: ForegroundInfo {
            hwnd: 0x1234,
            process_name: "notepad.exe".into(),
            app_name: "Notepad".into(),
            window_title: "Untitled".into(),
        },
        revision: 1,
    };
    rt.update_foreground_with(&app_snap, |_| true);
    assert_eq!(rt.active_foreground_target_hwnd(), Some(0x1234));

    let desktop_snap = DockSnapshot {
        apps: Vec::new(),
        foreground: ForegroundInfo {
            hwnd: 0,
            process_name: String::new(),
            app_name: String::new(),
            window_title: String::new(),
        },
        revision: 2,
    };
    rt.update_from_snapshot(&desktop_snap);
    assert_eq!(rt.active_foreground_target_hwnd(), None);
    assert_eq!(rt.last_target_hwnd.load(Ordering::Acquire), 0x1234);

    // 2. Click `Window` menu while Desktop is focused: MUST open cleanly with all window actions disabled!
    let win_trig = MenuBarPopoverTrigger::WindowMenu {
        anchor_x_dip: 140.0,
    };
    assert_eq!(
        rt.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::Window,
        }),
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::Window
        }
    );
    handle_menubar_trigger(win_trig, rt, &h.popovers, &h.spotlight);

    {
        let pop = h.popovers.lock().unwrap();
        assert!(pop.is_open());
        assert_eq!(pop.active_menubar_trigger(), Some(MenuBarTriggerKind::WindowMenu));
        let Some(PopoverContent::Menu { items, .. }) = pop.active_content() else {
            panic!("Window menu must open PopoverContent::Menu when Desktop is focused");
        };
        assert!(!items.is_empty());
        for item in items {
            if let PopoverMenuItem::Action { enabled, id, .. } = item {
                assert!(
                    !enabled,
                    "window action `{id}` must be disabled under Desktop focus"
                );
            }
        }
    }

    // Release on trigger settles cleanly into StickyOpen (zero millisecond hold threshold: works
    // identically at 50ms, 400ms, 1000ms without ever requiring a hold timeout).
    assert_eq!(
        rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: Some(MenuSessionTrigger::Window),
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Window
        }
    );

    // 3. Hovering/dragging onto `Workspace` does NOT auto-switch; explicit click switches cleanly!
    let ws_trig = MenuBarPopoverTrigger::WorkspaceMenu {
        anchor_x_dip: 210.0,
    };
    assert_eq!(
        rt.handle_menu_session(MenuSessionEvent::MoveOverMenuBarTrigger {
            trigger: Some(MenuSessionTrigger::Workspace),
        }),
        MenuSessionAction::NoOp
    );
    assert_eq!(
        rt.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::Workspace,
        }),
        MenuSessionAction::SwitchPopover {
            trigger: MenuSessionTrigger::Workspace
        }
    );
    switch_menubar_menu_in_place(ws_trig, rt, &h.popovers);
    {
        let pop = h.popovers.lock().unwrap();
        assert!(pop.is_open());
        assert_eq!(
            pop.active_menubar_trigger(),
            Some(MenuBarTriggerKind::WorkspaceMenu)
        );
        let Some(PopoverContent::Menu { items, .. }) = pop.active_content() else {
            panic!("Workspace menu must open PopoverContent::Menu under Desktop focus");
        };
        assert!(
            items
                .iter()
                .any(|it| matches!(it, PopoverMenuItem::Action { id, enabled: true, .. } if id == "ws:spotlight")),
            "Workspace menu must expose enabled workspace items"
        );
    }

    // 4. Plain left-click on Clock closes an open menu -> Idle and NEVER opens Control Center.
    assert_eq!(
        rt.handle_menu_session(MenuSessionEvent::PressMenuBarNonTrigger),
        MenuSessionAction::ClosePopover
    );
    if let Ok(mut pop) = h.popovers.lock() {
        pop.close(rt);
    }
    let _ = rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: None,
        in_menubar: true,
        popover_hit: None,
    });
    assert_eq!(rt.menu_session_state(), MenuSessionState::Idle);
    assert!(!rt.is_control_center_open());
    assert!(!h.popovers.lock().unwrap().is_open());

    // Clicking Clock while Idle opens Notification Center (NEVER Control Center), and clicking
    // Clock a second time toggles Notification Center closed cleanly.
    handle_menubar_trigger(
        MenuBarPopoverTrigger::Clock {
            anchor_x_dip: 1860.0,
        },
        rt,
        &h.popovers,
        &h.spotlight,
    );
    assert!(!rt.is_control_center_open());
    assert!(rt.is_notification_center_open());
    assert!(matches!(
        h.popovers.lock().unwrap().active_content(),
        Some(PopoverContent::NotificationCenter(_))
    ));
    handle_menubar_trigger(
        MenuBarPopoverTrigger::Clock {
            anchor_x_dip: 1860.0,
        },
        rt,
        &h.popovers,
        &h.spotlight,
    );
    assert!(!rt.is_notification_center_open());
    assert!(!h.popovers.lock().unwrap().is_open());

    // Render MenuBar layout once to verify `hit_test_menubar_trigger_dip` distinguishes `Clock`
    // from `ControlCenter` / `Volume` / `Memory`, and verify `Alt+Click` on Clock toggles DND
    // + Control Center state immediately.
    let mut mb_st = MenuBarState {
        window_width_dip: 1920.0,
        ..Default::default()
    };
    mb_st.clock_text = "Thu 21:30".into();
    let mut mb_rt = Runtime::new(mb_st, menubar_view, (1920.0, MENUBAR_HEIGHT_DIP), Env::new(true, 1.0));
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);
    let (cx, cy) = mb_rt.find("menubar-clock").expect("menubar clock");
    assert!(matches!(
        hit_test_menubar_trigger_dip(cx, cy),
        Some(MenuBarPopoverTrigger::Clock { .. })
    ));
    assert!(mb_rt.find("menubar-volume").is_none());
    assert!(mb_rt.find("menubar-mem").is_none());
    let (ccx, ccy) = mb_rt.find("menubar-control-center").expect("menubar cc");
    assert!(matches!(
        hit_test_menubar_trigger_dip(ccx, ccy),
        Some(MenuBarPopoverTrigger::ControlCenter { .. })
    ));
    let dnd_next = rt.toggle_do_not_disturb();
    assert!(dnd_next);
    assert!(build_control_center_state(rt).do_not_disturb);

    // Verify 0ms hold threshold in MenuSessionFsm across multiple quick/long interactions.
    let mut fsm = MenuSessionFsm::new();
    assert_eq!(
        fsm.handle(MenuSessionEvent::PressMenuBarTrigger {
            trigger: MenuSessionTrigger::Window
        }),
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::Window
        }
    );
    assert_eq!(
        fsm.handle(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: Some(MenuSessionTrigger::Window),
            in_menubar: true,
            popover_hit: None,
        }),
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Window
        }
    );
}

#[test]
fn menubar_click_open_shadow_overlap_release_fast_dblclk_close_and_reopen() {
    let h = build_test_harness("menubar_overlap_dblclk");
    let rt = &h.runtime;

    // Lay out MenuBar at 1.0x so `menubar-shell-btn` records live DIP coordinates (`0..28 DIP`).
    let mut mb_st = MenuBarState {
        window_width_dip: 1920.0,
        ..Default::default()
    };
    mb_st.clock_text = "Thu 22:05".into();
    let mut mb_rt = Runtime::new(
        mb_st,
        menubar_view,
        (1920.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    mb_rt.frame(0.0);
    mb_rt.frame(1.0 / 60.0);
    let (apple_x, _) = mb_rt.find("menubar-shell-btn").expect("apple button");
    let y_overlap_dip = 20.0_f32;
    let apple_trig = hit_test_menubar_trigger_dip(apple_x, y_overlap_dip)
        .expect("apple hit at y=20 DIP");
    assert_eq!(apple_trig.kind(), MenuBarTriggerKind::AppleMenu);

    let menubar_rect_px = RectPx::new(0, 0, 1920, 28);
    let card_rect_px = RectPx::new(6, 34, 246, 314);
    let (outer_popover_rect_px, _) =
        expand_card_rect_with_shadow_margin_px(card_rect_px, POPOVER_SHADOW_MARGIN_DIP, 1.0);
    // Verify top shadow margin overlaps MenuBar (`outer_popover_rect_px.top < 28`).
    assert_eq!(
        outer_popover_rect_px.top,
        card_rect_px.top - POPOVER_SHADOW_MARGIN_DIP.ceil() as i32
    );
    assert!(outer_popover_rect_px.top < menubar_rect_px.bottom);

    let dispatch_menubar_down = |msg: u32, x_dip: f32, y_dip: f32| {
        assert!(matches!(msg, 0x0201 | 0x0203));
        let trig = hit_test_menubar_trigger_dip(x_dip, y_dip).expect("trigger hit");
        let fsm_trig = match trig.kind() {
            MenuBarTriggerKind::AppleMenu => MenuSessionTrigger::Apple,
            MenuBarTriggerKind::WindowMenu => MenuSessionTrigger::Window,
            MenuBarTriggerKind::WorkspaceMenu => MenuSessionTrigger::Workspace,
            MenuBarTriggerKind::Widgets => MenuSessionTrigger::Widgets,
            MenuBarTriggerKind::Settings => MenuSessionTrigger::Settings,
            MenuBarTriggerKind::Network => MenuSessionTrigger::Network,
            MenuBarTriggerKind::Battery => MenuSessionTrigger::Battery,
            MenuBarTriggerKind::ControlCenter => MenuSessionTrigger::ControlCenter,
            MenuBarTriggerKind::Clock => MenuSessionTrigger::NotificationCenter,
        };
        match rt.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger { trigger: fsm_trig }) {
            MenuSessionAction::OpenPopover { .. } => {
                handle_menubar_trigger(trig, rt, &h.popovers, &h.spotlight);
            }
            MenuSessionAction::SwitchPopover { .. } => {
                switch_menubar_menu_in_place(trig, rt, &h.popovers);
            }
            MenuSessionAction::ClosePopover => {
                if let Ok(mut p) = h.popovers.lock() {
                    p.close(rt);
                }
            }
            _ => {}
        }
    };

    let dispatch_menubar_up = |screen_x: i32, screen_y: i32| {
        let target = hit_test_menubar_and_popover_rects(
            screen_x,
            screen_y,
            Some((menubar_rect_px, 1.0)),
            Some((outer_popover_rect_px, 1.0)),
        );
        let (on_trig, in_menubar) = match target {
            MenuDragTarget::MenuBar { client_dip, .. } => {
                let on = hit_test_menubar_trigger_dip(client_dip.0, client_dip.1).map(|t| {
                    match t.kind() {
                        MenuBarTriggerKind::AppleMenu => MenuSessionTrigger::Apple,
                        MenuBarTriggerKind::WindowMenu => MenuSessionTrigger::Window,
                        MenuBarTriggerKind::WorkspaceMenu => MenuSessionTrigger::Workspace,
                        MenuBarTriggerKind::Widgets => MenuSessionTrigger::Widgets,
                        MenuBarTriggerKind::Settings => MenuSessionTrigger::Settings,
                        MenuBarTriggerKind::Network => MenuSessionTrigger::Network,
                        MenuBarTriggerKind::Battery => MenuSessionTrigger::Battery,
                        MenuBarTriggerKind::ControlCenter => MenuSessionTrigger::ControlCenter,
                        MenuBarTriggerKind::Clock => MenuSessionTrigger::NotificationCenter,
                    }
                });
                (on, true)
            }
            other => panic!("expected MenuDragTarget::MenuBar at y=20 DIP, got {other:?}"),
        };
        let action = rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
            on_menubar_trigger: on_trig,
            in_menubar,
            popover_hit: None,
        });
        match action {
            MenuSessionAction::SettleSticky { .. } => {
                if let Ok(p) = h.popovers.lock() {
                    p.sync_dismiss_guard_paused(rt);
                }
            }
            MenuSessionAction::ClosePopover => {
                if let Ok(mut p) = h.popovers.lock() {
                    p.close(rt);
                }
            }
            _ => {}
        }
        action
    };

    // 1. First `0x0201` WM_LBUTTONDOWN opens Apple menu in `OpeningPress`, then releasing at
    //    `y = 20 DIP` (inside outer Popover shadow margin 14..28) MUST settle to `StickyOpen`.
    dispatch_menubar_down(0x0201, apple_x, y_overlap_dip);
    assert_eq!(
        rt.menu_session_state(),
        MenuSessionState::OpeningPress {
            initial_trigger: MenuSessionTrigger::Apple,
            entered_popover: false,
        }
    );
    assert!(h.popovers.lock().unwrap().is_open());
    assert!(!rt.is_outside_dismiss_allowed());

    let rel1 = dispatch_menubar_up(apple_x.round() as i32, y_overlap_dip as i32);
    assert_eq!(
        rel1,
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Apple
        }
    );
    assert_eq!(
        rt.menu_session_state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Apple
        }
    );
    assert!(rt.is_outside_dismiss_allowed());
    assert!(h.popovers.lock().unwrap().is_open());

    // 2. Fast second click arrives as `0x0203` (`WM_LBUTTONDBLCLK`): toggles closed (`ClosingPress`)
    //    and subsequent `0x0202` release resets cleanly to `Idle`.
    dispatch_menubar_down(0x0203, apple_x, y_overlap_dip);
    assert_eq!(rt.menu_session_state(), MenuSessionState::ClosingPress);
    assert!(!h.popovers.lock().unwrap().is_open());
    let rel2 = dispatch_menubar_up(apple_x.round() as i32, y_overlap_dip as i32);
    assert_eq!(rel2, MenuSessionAction::NoOp);
    assert_eq!(rt.menu_session_state(), MenuSessionState::Idle);
    assert!(!h.popovers.lock().unwrap().is_open());

    // 3. Subsequent `0x0201` click immediately reopens cleanly and stays `StickyOpen` on release.
    dispatch_menubar_down(0x0201, apple_x, y_overlap_dip);
    assert_eq!(
        rt.menu_session_state(),
        MenuSessionState::OpeningPress {
            initial_trigger: MenuSessionTrigger::Apple,
            entered_popover: false,
        }
    );
    assert!(h.popovers.lock().unwrap().is_open());
    let rel3 = dispatch_menubar_up(apple_x.round() as i32, y_overlap_dip as i32);
    assert_eq!(
        rel3,
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Apple
        }
    );
    assert_eq!(
        rt.menu_session_state(),
        MenuSessionState::StickyOpen {
            active_trigger: MenuSessionTrigger::Apple
        }
    );
    assert!(h.popovers.lock().unwrap().is_open());
}

#[test]
fn dock_app_menu_switches_hide_to_show_when_hidden_and_lookup_is_case_insensitive() {
    struct HiddenGuard(isize);
    impl Drop for HiddenGuard {
        fn drop(&mut self) {
            shell_win32::clear_app_hidden_hwnds(&[self.0]);
        }
    }

    let h = build_test_harness("dock_ctx_hide_show");
    let fake_hwnd: isize = 0x0077_7711;
    let _cleanup_hidden = HiddenGuard(fake_hwnd);
    let app_id = r"C:\Apps\WeChat\Weixin.exe";

    {
        let mut entries = h.runtime.dock_entries.write().unwrap();
        entries.push(DockAppEntry {
            app_id: app_id.to_string(),
            title: "WeChat".to_string(),
            exe_path: Some(PathBuf::from(app_id)),
            launch_path: Some(PathBuf::from(app_id)),
            hwnds: vec![fake_hwnd],
            windows: vec![shell_win32::DockWindowItem {
                hwnd: fake_hwnd,
                title: "微信".to_string(),
                is_active: true,
                is_minimized: false,
            }],
            is_pinned: true,
            is_running: true,
            is_active: true,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        });
    }

    // 1. Case-insensitive lookup builds enabled 隐藏 / 关闭全部窗口 / 退出 items.
    let content = build_dock_app_menu_content(&app_id.to_ascii_lowercase(), UiLocale::ZhCn, &h.runtime)
        .expect("case-insensitive dock menu");
    let PopoverContent::Menu { items, .. } = content else {
        panic!("expected menu popover");
    };
    let hide_idx = items
        .iter()
        .position(|it| matches!(it, PopoverMenuItem::Action { id, label, enabled: true, .. } if id == &format!("dock:hide:{app_id}") && label == "隐藏"))
        .expect("enabled 隐藏 row");
    assert!(items.iter().any(|it| matches!(
        it,
        PopoverMenuItem::Action { id, label, enabled: true, .. }
            if id == &format!("dock:close_all:{app_id}") && label == "关闭全部窗口"
    )));
    assert!(items.iter().any(|it| matches!(
        it,
        PopoverMenuItem::Action {
            id,
            label,
            enabled: true,
            alt_id: Some(alt),
            alt_destructive: Some(true),
            ..
        } if id == &format!("dock:quit:{app_id}")
            && label == "退出"
            && alt == &format!("dock:force_quit:{app_id}")
    )));

    // 2. Once windows are recorded as hidden, the exact same row switches to 显示 (`dock:unhide:`),
    //    while 关闭全部窗口 and 退出 remain enabled.
    shell_win32::record_app_hidden_hwnds(app_id, &[fake_hwnd]);
    let content_hidden =
        build_dock_app_menu_content(app_id, UiLocale::ZhCn, &h.runtime).expect("hidden dock menu");
    let PopoverContent::Menu {
        items: hidden_items,
        ..
    } = content_hidden
    else {
        panic!("expected menu popover");
    };
    assert!(matches!(
        &hidden_items[hide_idx],
        PopoverMenuItem::Action { id, label, enabled: true, .. }
            if id == &format!("dock:unhide:{app_id}") && label == "显示"
    ));
    assert!(hidden_items.iter().any(|it| matches!(
        it,
        PopoverMenuItem::Action { id, enabled: true, .. }
            if id == &format!("dock:close_all:{app_id}")
    )));
    assert!(hidden_items.iter().any(|it| matches!(
        it,
        PopoverMenuItem::Action { id, enabled: true, .. }
            if id == &format!("dock:quit:{app_id}")
    )));
}

#[test]
fn notification_center_grouping_icons_expand_group_dismiss_and_clear_all_end_to_end() {
    use crate::popovers::build_notification_center_state;
    use shell_ui::{compute_popover_size_dip, group_notification_items};

    let h = build_test_harness("nc_e2e");
    let rt = &h.runtime;
    let blue_icon = (2u32, 2u32, [10, 120, 255, 255].repeat(4));

    let make_item = |id: u32,
                     group_key: &str,
                     app_id: &str,
                     app_name: &str,
                     attribution: &str,
                     title: &str,
                     body: &str,
                     icon_key: &str,
                     icon_rgba: Option<(u32, u32, Vec<u8>)>,
                     ft: i64| crate::os_services::SystemNotificationItem {
        id,
        group_key: group_key.to_string(),
        app_id: app_id.to_string(),
        parent_id: None,
        app_name: app_name.to_string(),
        attribution: attribution.to_string(),
        title: title.to_string(),
        body: body.to_string(),
        launch_arg: String::new(),
        activation_type: String::new(),
        logo_override_path: None,
        icon_key: icon_key.to_string(),
        icon_rgba,
        creation_filetime: ft,
        timestamp_unix_secs: 1_700_000_000 + ft,
    };

    {
        let mut guard = rt.last_notifications.write().unwrap();
        guard.source = crate::os_services::NotificationDataSource::WinRtListener;
        guard.items = vec![
            make_item(
                10,
                "edge-127",
                "MSEdge._crx_127",
                "127.0.0.1",
                "通过 Microsoft Edge",
                "cef-rs-component",
                "删除 1：基于受控 JSON 桥的 CefSharp 对象仓库",
                "app:edge-127",
                Some(blue_icon.clone()),
                600,
            ),
            make_item(
                20,
                "antigravity",
                "electron.app.Antigravity",
                "Antigravity",
                "",
                "Antigravity",
                "Agent finished: DeepSeek Note-Taking Style",
                "app:antigravity",
                Some(blue_icon.clone()),
                500,
            ),
            make_item(
                21,
                "antigravity",
                "electron.app.Antigravity",
                "Antigravity",
                "",
                "Antigravity",
                "Build completed",
                "app:antigravity",
                Some(blue_icon.clone()),
                400,
            ),
            make_item(
                22,
                "antigravity",
                "electron.app.Antigravity",
                "Antigravity",
                "",
                "Antigravity",
                "Tests green",
                "app:antigravity",
                Some(blue_icon),
                300,
            ),
            make_item(
                30,
                "grok-bot",
                "GrokBot",
                "Grok Bot",
                "",
                "King",
                "仓库已经改成 GrenAnHao/cef-rs-component。",
                "app:grok-bot",
                None,
                200,
            ),
        ];
    }

    // 1. Open Notification Center via MenuBar Clock and verify 3 aggregated groups + icon payload.
    handle_menubar_trigger(
        MenuBarPopoverTrigger::Clock {
            anchor_x_dip: 1860.0,
        },
        rt,
        &h.popovers,
        &h.spotlight,
    );
    assert!(rt.is_notification_center_open());
    let nc_collapsed = build_notification_center_state(rt);
    let groups = group_notification_items(&nc_collapsed.items);
    assert_eq!(groups.len(), 3, "expected 3 app groups");
    assert_eq!(groups[0].app_name, "127.0.0.1");
    assert_eq!(groups[0].items[0].attribution, "通过 Microsoft Edge");
    assert!(groups[0].items[0].icon.is_some(), "Edge notification icon must be forwarded");
    assert_eq!(groups[1].app_name, "Antigravity");
    assert_eq!(groups[1].items.len(), 3);
    let collapsed_h = compute_popover_size_dip(&PopoverContent::NotificationCenter(nc_collapsed)).1;

    // 2. Expanding `antigravity` grows the popover height cleanly; collapsing restores exact height.
    rt.toggle_notification_group_expanded("antigravity");
    let nc_expanded = build_notification_center_state(rt);
    assert!(nc_expanded.expanded_groups.iter().any(|g| g == "antigravity"));
    let expanded_h = compute_popover_size_dip(&PopoverContent::NotificationCenter(nc_expanded)).1;
    assert!(
        expanded_h > collapsed_h + 60.0,
        "expanding 3-item group must grow popover height ({expanded_h} vs {collapsed_h})"
    );
    rt.toggle_notification_group_expanded("antigravity");
    let nc_recollapsed = build_notification_center_state(rt);
    assert!(nc_recollapsed.expanded_groups.is_empty());
    assert!(
        (compute_popover_size_dip(&PopoverContent::NotificationCenter(nc_recollapsed)).1
            - collapsed_h)
            .abs()
            < 0.5
    );

    // 3. Dismissing the entire `antigravity` group removes all 3 items at 0ms.
    rt.dismiss_notification_group("antigravity");
    let after_group = build_notification_center_state(rt);
    assert_eq!(after_group.items.len(), 2);
    assert!(after_group.items.iter().all(|i| i.group_key != "antigravity"));

    // 4. Activating one notification dismisses it cleanly without panicking.
    rt.activate_notification(10);
    let after_activate = build_notification_center_state(rt);
    assert_eq!(after_activate.items.len(), 1);
    assert_eq!(after_activate.items[0].id, 30);

    // 5. Clear All empties items and shrinks open Notification Center cleanly.
    rt.clear_all_notifications();
    if let Ok(mut ctrl) = h.popovers.lock() {
        ctrl.refresh_open_notification_center_in_place(rt, &h.popovers);
    }
    let after_clear = build_notification_center_state(rt);
    assert!(after_clear.items.is_empty());
    assert!(after_clear.expanded_groups.is_empty());
}

#[test]
fn menubar_battery_popover_opens_switches_and_closes_cleanly() {
    let h = build_test_harness("battery_popover");
    let rt = &h.runtime;

    let open_action = rt.handle_menu_session(MenuSessionEvent::PressMenuBarTrigger {
        trigger: MenuSessionTrigger::Battery,
    });
    assert_eq!(
        open_action,
        MenuSessionAction::OpenPopover {
            trigger: MenuSessionTrigger::Battery
        }
    );

    handle_menubar_trigger(
        MenuBarPopoverTrigger::Battery {
            anchor_x_dip: 1720.0,
        },
        rt,
        &h.popovers,
        &h.spotlight,
    );
    assert!(rt.is_battery_popover_open());
    assert!(!rt.is_control_center_open());
    assert!(matches!(
        h.popovers.lock().unwrap().active_content(),
        Some(PopoverContent::Battery(_))
    ));

    let settle_action = rt.handle_menu_session(MenuSessionEvent::ReleasePointer {
        on_menubar_trigger: Some(MenuSessionTrigger::Battery),
        in_menubar: true,
        popover_hit: None,
    });
    assert_eq!(
        settle_action,
        MenuSessionAction::SettleSticky {
            trigger: MenuSessionTrigger::Battery
        }
    );

    switch_menubar_menu_in_place(
        MenuBarPopoverTrigger::ControlCenter {
            anchor_x_dip: 1760.0,
        },
        rt,
        &h.popovers,
    );
    assert!(rt.is_control_center_open());
    assert!(!rt.is_battery_popover_open());

    switch_menubar_menu_in_place(
        MenuBarPopoverTrigger::Battery {
            anchor_x_dip: 1720.0,
        },
        rt,
        &h.popovers,
    );
    assert!(rt.is_battery_popover_open());
    assert!(!rt.is_control_center_open());

    h.popovers.lock().unwrap().close(rt);
    assert!(!rt.is_battery_popover_open());
    assert!(!h.popovers.lock().unwrap().is_open());
}

#[test]
fn minimized_window_fan_card_hydrates_and_prunes_cached_last_frame_on_frame0() {
    use shell_ui::RgbaImage;
    use shell_win32::DockWindowItem;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::PCWSTR;

    struct DummyHwnd(HWND);
    impl Drop for DummyHwnd {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }
    }

    let cls: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "fan-preview-test\0".encode_utf16().collect();
    let live_hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(cls.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            160,
            100,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .expect("create hidden dummy HWND");
    let mut guard = Some(DummyHwnd(live_hwnd));
    let min_hwnd = live_hwnd.0 as isize;

    let entry = DockAppEntry {
        app_id: "app.preview".to_string(),
        title: "PreviewApp".to_string(),
        exe_path: Some(PathBuf::from("C:\\Apps\\app.preview.exe")),
        launch_path: Some(PathBuf::from("C:\\Apps\\app.preview.exe")),
        hwnds: vec![min_hwnd, 9002],
        windows: vec![
            DockWindowItem {
                hwnd: 9002,
                title: "Live Window".to_string(),
                is_active: true,
                is_minimized: false,
            },
            DockWindowItem {
                hwnd: min_hwnd,
                title: "Minimized Doc".to_string(),
                is_active: false,
                is_minimized: true,
            },
        ],
        is_pinned: true,
        is_running: true,
        is_active: true,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: 1,
    };

    let h = build_test_harness("window_fan_min_frame0");
    *h.runtime.dock_entries.write().unwrap() = vec![entry];

    let rgba = [32u8, 128, 220, 255].repeat(320 * 180);
    let preview = RgbaImage::new(320, 180, rgba).expect("rgba");
    h.runtime.store_window_fan_preview(min_hwnd, 0, preview);

    let (content, _targets) =
        popovers::build_window_fan_content("app.preview", UiLocale::ZhCn, &h.runtime)
            .expect("WindowFan built");
    let PopoverContent::WindowFan { windows, .. } = content else {
        panic!("expected PopoverContent::WindowFan");
    };
    let min_card = windows
        .iter()
        .find(|c| c.hwnd == min_hwnd)
        .expect("minimized card present");
    assert!(min_card.is_minimized);
    assert!(
        min_card.thumbnail.is_some(),
        "minimized card must hydrate cached last-live frame on Frame 0"
    );
    assert_eq!(min_card.aspect_ratio_milli, Some(563));

    drop(guard.take());
    h.runtime.prune_dead_window_fan_previews();
    assert!(h.runtime.peek_window_fan_preview(min_hwnd).is_none());
}
