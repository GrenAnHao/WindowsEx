use crate::*;

fn make_monitor_desc(
    hmonitor: isize,
    is_primary: bool,
    origin_phys: (i32, i32),
    size_phys: (u32, u32),
    dpi: u32,
) -> DisplayDescriptor {
    DisplayDescriptor {
        hmonitor,
        is_primary,
        metrics: MonitorMetrics::from_raw(
            origin_phys.0,
            origin_phys.1,
            origin_phys.0 + size_phys.0 as i32,
            origin_phys.1 + size_phys.1 as i32,
            dpi,
        ),
    }
}

fn default_test_migration_config(edge: DockEdge, separate_spaces: bool) -> DockMigrationConfig {
    DockMigrationConfig {
        edge,
        separate_spaces,
        summon_dwell_ms: 180,
        fullscreen_summon_dwell_ms: 330,
        push_threshold_px: 28,
        push_dwell_ms: 90,
        overpush_threshold_dip: 20.0,
        overpush_window_ms: 100,
        fullscreen_overpush_threshold_dip: 26.0,
        max_horizontal_sweep_dip_per_sec: 500.0,
        retract_ms: 110,
        present_ms: 180,
        reduce_motion: false,
        reduce_motion_fade_ms: 75,
        blocked_fullscreen_monitor: None,
    }
}

#[test]
fn multi_monitor_menubar_cardinality_debounce_and_focus_dimming() {
    let mon_a = make_monitor_desc(0x1001, true, (0, 0), (2560, 1440), 144);
    let mon_b = make_monitor_desc(0x2002, false, (2560, 0), (1920, 1080), 96);
    let mon_b_dpi125 = make_monitor_desc(0x2002, false, (2560, 0), (1920, 1080), 120);
    let mon_c = make_monitor_desc(0x3003, false, (4480, 0), (2560, 1440), 120);

    // 1. Independent per-monitor MenuBar reconciliation diff (`add` / `update` / `remove`).
    let mut existing: HashMap<isize, MonitorMetrics> = HashMap::new();
    let p1 = plan_secondary_menubar_reconciliation(&[mon_a, mon_b], &existing);
    assert_eq!(p1.add.len(), 1);
    assert_eq!(p1.add[0].hmonitor, mon_b.hmonitor);
    assert!(p1.update.is_empty() && p1.remove.is_empty());

    existing.insert(mon_b.hmonitor, mon_b.metrics);
    let p_noop = plan_secondary_menubar_reconciliation(&[mon_a, mon_b], &existing);
    assert!(p_noop.add.is_empty() && p_noop.update.is_empty() && p_noop.remove.is_empty());

    // DPI change on B -> `update: [B]`
    let p_dpi = plan_secondary_menubar_reconciliation(&[mon_a, mon_b_dpi125], &existing);
    assert!(p_dpi.add.is_empty() && p_dpi.remove.is_empty());
    assert_eq!(p_dpi.update.len(), 1);
    assert_eq!(p_dpi.update[0].metrics.dpi, 120);

    // Disconnect B & attach C -> `add: [C]`, `remove: [B]`
    let p_swap = plan_secondary_menubar_reconciliation(&[mon_a, mon_c], &existing);
    assert_eq!(p_swap.add.len(), 1);
    assert_eq!(p_swap.add[0].hmonitor, mon_c.hmonitor);
    assert_eq!(p_swap.remove, vec![mon_b.hmonitor]);

    // Unique monotonic window keys prevent disconnect/reconnect collisions.
    let k1 = format_secondary_menubar_window_key(mon_b.hmonitor, 1);
    let k2 = format_secondary_menubar_window_key(mon_b.hmonitor, 2);
    assert_ne!(k1, k2);
    assert!(k1.starts_with("menubar_secondary_"));

    // 2. `400 ms` debounce scheduler coalesces bursts cleanly.
    let mut sched = MultiMonitorReconcileScheduler::new();
    sched.schedule_at(1000);
    assert!(!sched.take_due_at(1000 + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS - 1));
    sched.schedule_at(1200);
    assert!(!sched.take_due_at(1400));
    assert!(sched.take_due_at(1200 + MULTI_MONITOR_RECONCILE_DEBOUNCE_MS));
    assert!(!sched.take_due_at(2000));

    // 3. Per-monitor fullscreen isolation: fullscreen on Monitor B leaves Monitor A untouched.
    let fs_set = filter_fullscreen_monitors(&[mon_a, mon_b], &[mon_b.hmonitor]);
    assert!(!fs_set.contains(&mon_a.hmonitor));
    assert!(fs_set.contains(&mon_b.hmonitor));

    // 4. Strictly 1 global Dock + N per-monitor MenuBars cardinality & focus dimming (`0.55`).
    assert!((MENUBAR_INACTIVE_FOREGROUND_ALPHA - 0.55).abs() < 1e-4);
    let fx = build_p2_runtime("mb_card", vec![make_pin("app.a", "App A")], vec![]);
    fx.runtime.refresh_monitor_topology(vec![mon_a, mon_b]);
    fx.runtime.surface_counts().assert_macos_cardinality(1);

    let sec_mb_app = App::new(AppSpec::new(
        "Test Sec MenuBar P2",
        (1920.0, MENUBAR_HEIGHT_DIP),
        MenuBarState::default,
        menubar_view,
    ));
    fx.runtime
        .register_secondary_menubar_handle(mon_b.hmonitor, sec_mb_app.handle(), Arc::new(|| {}), 0);
    let counts = fx.runtime.surface_counts();
    assert_eq!(
        counts,
        MultiMonitorSurfaceCounts {
            dock_surfaces: 1,
            menubar_surfaces: 2,
        }
    );
    counts.assert_macos_cardinality(2);

    fx.runtime.set_active_focus_monitor(mon_b.hmonitor);
    assert_eq!(fx.runtime.active_focus_monitor(), mon_b.hmonitor);

    fx.runtime.unregister_secondary_menubar_handle(mon_b.hmonitor);
    fx.runtime.surface_counts().assert_macos_cardinality(1);

    // 5. Non-consuming 400 ms runtime reconcile scheduler probe.
    assert!(!fx.runtime.has_pending_multi_monitor_reconcile());
    assert!(!fx.runtime.has_due_multi_monitor_reconcile(5000));
    fx.runtime.schedule_multi_monitor_reconcile_at(1000);
    assert!(fx.runtime.has_pending_multi_monitor_reconcile());
    assert!(!fx.runtime.has_due_multi_monitor_reconcile(1399));
    assert!(fx.runtime.has_due_multi_monitor_reconcile(1400));
    assert!(fx.runtime.has_due_multi_monitor_reconcile(1420));
    assert!(fx.runtime.take_due_multi_monitor_reconcile(1420));
    assert!(!fx.runtime.has_pending_multi_monitor_reconcile());
}

#[test]
fn multi_monitor_singleton_dock_horizontal_mixed_dpi_migration() {
    let mon_a = make_monitor_desc(0x1001, true, (0, 0), (2560, 1440), 144);
    let mon_b = make_monitor_desc(0x2002, false, (2560, 0), (1920, 1080), 96);
    let topology = MonitorTopology::from_descriptors(vec![mon_a, mon_b]);
    let cfg_mig = default_test_migration_config(DockEdge::Bottom, true);

    // 1. Cross-monitor 180 ms dwell summon onto horizontal mixed-DPI monitor B.
    let mut ctrl = DockMigrationController::new(mon_a.hmonitor);
    let mut now = 1000_u64;
    let early = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: now,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(early.is_empty());

    now = 1100;
    assert!(
        ctrl.tick(
            &topology,
            &cfg_mig,
            DockMigrationInput {
                now_ms: now,
                cursor_px: Some((3520, 1078)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        )
        .is_empty()
    );

    now = 1185;
    let start_actions = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: now,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(
        start_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::CloseTransientOverlays))
    );
    assert!(
        start_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::BeginRetractOld { .. }))
    );

    let repo_actions = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1300,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(repo_actions.iter().any(|a| matches!(
        a,
        DockMigrationAction::RepositionToMonitor { target, animate_present: true, .. }
            if target.hmonitor == mon_b.hmonitor
    )));

    let finish_actions = ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1500,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(
        finish_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::FinishPresent { .. }))
    );
    assert_eq!(ctrl.active_dock_monitor(), mon_b.hmonitor);

    // 2. Downward raw mouse push fast-trigger (28 px over 90 ms < 180 ms).
    let mut push_ctrl = DockMigrationController::new(mon_a.hmonitor);
    let _ = push_ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 2000,
            cursor_px: Some((3520, 1078)),
            raw_mouse_dy_px: 16,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    let push_actions = push_ctrl.tick(
        &topology,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 2095,
            cursor_px: Some((3520, 1079)),
            raw_mouse_dy_px: 16,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(
        push_actions
            .iter()
            .any(|a| matches!(a, DockMigrationAction::BeginRetractOld { .. })),
        "28px downward push over 90ms should trigger fast migration before 180ms dwell"
    );

    // 3. Per-monitor usable_desktop_rect_for_monitor, Genie slot rect, & AboveDock popover clamping.
    let entry_a = make_multi_window_entry("app.a", "App A", true, 1);
    let fx = build_p2_runtime("mig_layout", vec![make_pin("app.a", "App A")], vec![entry_a]);
    fx.runtime.refresh_monitor_topology(vec![mon_a, mon_b]);
    let cfg = DockLayoutConfig {
        base_icon_dip: 44.0,
        max_scale: 1.48,
        pinned_count: 1,
        trailing_utility_count: 2,
    };

    // Initially active Dock on mon_a: mon_a deducts Dock reserve, mon_b keeps full bottom.
    assert_eq!(fx.runtime.active_dock_monitor(), mon_a.hmonitor);
    let usa_a_before = fx.runtime.usable_desktop_rect_for_monitor(&mon_a);
    let usa_b_before = fx.runtime.usable_desktop_rect_for_monitor(&mon_b);
    assert!(usa_a_before.bottom < 1440);
    assert_eq!(usa_b_before.bottom, 1080);

    // Migrate active Dock to mon_b: Dock reserve moves strictly to mon_b.
    let layout_b = compute_monitor_shell_layout(mon_b.metrics, 1, cfg);
    assert!(layout_b.dock_pos_px.0 >= 2560 && layout_b.dock_pos_px.0 < 4480);
    assert_eq!(layout_b.dock_pos_px.1 + layout_b.dock_size_px.1 as i32, 1080);
    fx.runtime.update_active_dock_layout(mon_b.hmonitor, layout_b);

    assert_eq!(fx.runtime.active_dock_monitor(), mon_b.hmonitor);
    let usa_a_after = fx.runtime.usable_desktop_rect_for_monitor(&mon_a);
    let usa_b_after = fx.runtime.usable_desktop_rect_for_monitor(&mon_b);
    assert_eq!(
        usa_a_after.bottom, 1440,
        "previous primary monitor must release Dock bottom reserve after migration"
    );
    assert!(
        usa_b_after.bottom < 1080,
        "migrated target monitor must reserve bottom space for singleton Dock"
    );

    let (slot_l, slot_t, slot_r, slot_b) = fx.runtime.dock_slot_screen_rect_px(Some("app.a"), 0);
    assert!(
        slot_l >= 2560.0 && slot_r <= 4480.0 && slot_t > 800.0 && slot_b <= 1080.0,
        "Genie dock slot rect must move to migrated monitor B, got ({slot_l}, {slot_t}, {slot_r}, {slot_b})"
    );

    let fan_size = compute_popover_size_dip(&PopoverContent::WindowFan {
        app_id: "app.a".into(),
        app_name: "App A".into(),
        windows: vec![
            WindowFanCard::new(1, "Win 1", true, false),
            WindowFanCard::new(2, "Win 2", false, true),
        ],
        locale: UiLocale::EnUs,
    });
    let (card_b, outer_b, _) = compute_dock_popover_rects_px(
        PopoverAnchor::AboveDock {
            anchor_x_dip: layout_b.dock_offset_x_dip() + layout_b.dock_size_dip.0 * 0.5,
            dock_top_y_dip: layout_b.dock_top_y_dip(),
        },
        fan_size,
        mon_b.metrics,
        POPOVER_SHADOW_MARGIN_DIP,
    );
    assert!(
        card_b.left >= 2560 && card_b.right <= 4480,
        "migrated monitor popover must remain inside [2560, 4480], got {card_b:?}"
    );
    assert!(
        outer_b.width() > card_b.width() && outer_b.height() > card_b.height(),
        "outer popover window must include shadow margin"
    );
}

#[test]
fn multi_monitor_vertical_stack_guards_hot_unplug_and_settings() {
    let mon_a = make_monitor_desc(0x1001, true, (0, 0), (1920, 1080), 96);
    let mon_b = make_monitor_desc(0x2002, false, (1920, 0), (1920, 1080), 96);

    // 1. Vertical stacked aligned: upper bottom edge covered by lower monitor.
    let upper_aligned = make_monitor_desc(0x4001, true, (0, 0), (1920, 1080), 96);
    let lower_aligned = make_monitor_desc(0x4002, false, (0, 1080), (1920, 1080), 96);
    let stacked_topo = MonitorTopology::from_descriptors(vec![upper_aligned, lower_aligned]);
    assert!(!stacked_topo.is_exposed_bottom_edge(upper_aligned.hmonitor, 960));
    assert!(stacked_topo.is_exposed_bottom_edge(lower_aligned.hmonitor, 960));

    // 1a. Fast downward pass-through across the interior seam (`vy > 100 DIP/s`) must stay silent
    //     and never misfire a Dock summon or drag Dock down.
    let mut stack_ctrl = DockMigrationController::new(lower_aligned.hmonitor);
    let cfg_mig = default_test_migration_config(DockEdge::Bottom, true);
    for (t, y) in [(1000_u64, 1068_i32), (1020, 1076), (1040, 1079), (1060, 1088)] {
        let actions = stack_ctrl.tick(
            &stacked_topo,
            &cfg_mig,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((960, y)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(
            actions.is_empty(),
            "fast downward traversal across seam at t={t} y={y} must stay silent"
        );
    }
    assert_eq!(stack_ctrl.active_dock_monitor(), lower_aligned.hmonitor);

    // 1b. Deliberate slow hover/dwell inside the covered seam band `[mon.bottom - 5 DIP, mon.bottom)`
    //     (`|vy| <= 75 DIP/s`, `|vx| <= 320 DIP/s`, >= 220 ms, no buttons down) allows recalling
    //     Dock back onto the upper primary display (not trapped forever on another monitor).
    let mut recall_actions = Vec::new();
    for t in [2000_u64, 2100, 2200, 2250] {
        recall_actions.extend(stack_ctrl.tick(
            &stacked_topo,
            &cfg_mig,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((960, 1078)),
                raw_mouse_dy_px: 0,
                raw_mouse_is_absolute: false,
                mouse_button_down: false,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        ));
    }
    assert!(
        recall_actions.iter().any(|a| matches!(
            a,
            DockMigrationAction::BeginRetractOld { to_hmonitor, .. }
                if *to_hmonitor == upper_aligned.hmonitor
        ) || matches!(
            a,
            DockMigrationAction::RepositionToMonitor { target: DisplayDescriptor { hmonitor, .. }, .. }
                if *hmonitor == upper_aligned.hmonitor
        )),
        "deliberate 220ms slow dwell in covered seam band must recall Dock to upper primary, got {recall_actions:?}"
    );

    // 2. Vertical stacked overhang (3440-wide upper above 1920-wide lower).
    let upper_wide = make_monitor_desc(0x5001, true, (0, 0), (3440, 1440), 96);
    let lower_narrow = make_monitor_desc(0x5002, false, (0, 1440), (1920, 1080), 96);
    let overhang_topo = MonitorTopology::from_descriptors(vec![upper_wide, lower_narrow]);
    assert!(!overhang_topo.is_exposed_bottom_edge(upper_wide.hmonitor, 1000));
    assert!(overhang_topo.is_exposed_bottom_edge(upper_wide.hmonitor, 2500));

    // 3. Mouse-button-down drag guard suppresses summon past 500 ms.
    let horiz_topo = MonitorTopology::from_descriptors(vec![mon_a, mon_b]);
    let mut drag_ctrl = DockMigrationController::new(mon_a.hmonitor);
    for t in [1000_u64, 1200, 1400, 1600] {
        let actions = drag_ctrl.tick(
            &horiz_topo,
            &cfg_mig,
            DockMigrationInput {
                now_ms: t,
                cursor_px: Some((2800, 1078)),
                raw_mouse_dy_px: 35,
                raw_mouse_is_absolute: false,
                mouse_button_down: true,
                window_movesize_active: false,
                dock_currently_visible: true,
                fullscreen_monitors: &[],
            },
        );
        assert!(actions.is_empty());
    }
    assert_eq!(drag_ctrl.active_dock_monitor(), mon_a.hmonitor);

    // 4. Horizontal fast sweep (> 500 DIP/s) suppresses summon.
    let mut sweep_ctrl = DockMigrationController::new(mon_a.hmonitor);
    let _ = sweep_ctrl.tick(
        &horiz_topo,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1000,
            cursor_px: Some((2000, 1078)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    let sweep_actions = sweep_ctrl.tick(
        &horiz_topo,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 1200,
            cursor_px: Some((2800, 1078)), // 800 DIP in 0.2s = 4000 DIP/s > 500 DIP/s
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(sweep_actions.is_empty());
    assert_eq!(sweep_ctrl.active_dock_monitor(), mon_a.hmonitor);

    // 5. Edge locks (Left/Right) and separate_spaces = false lock.
    let mon_left = make_monitor_desc(0x6001, false, (-1920, 0), (1920, 1080), 96);
    let three_topo = MonitorTopology::from_descriptors(vec![mon_left, mon_a, mon_b]);
    assert_eq!(
        three_topo
            .resolve_active_dock_monitor(mon_b.hmonitor, DockEdge::Left, true)
            .map(|d| d.hmonitor),
        Some(mon_left.hmonitor)
    );
    assert_eq!(
        three_topo
            .resolve_active_dock_monitor(mon_a.hmonitor, DockEdge::Right, true)
            .map(|d| d.hmonitor),
        Some(mon_b.hmonitor)
    );
    assert_eq!(
        three_topo
            .resolve_active_dock_monitor(mon_b.hmonitor, DockEdge::Bottom, false)
            .map(|d| d.hmonitor),
        Some(mon_a.hmonitor)
    );

    // 6. Hot-unplugging active secondary display falls back immediately (0 ms) to primary.
    let mut unplug_ctrl = DockMigrationController::new(mon_b.hmonitor);
    let primary_only = MonitorTopology::from_descriptors(vec![mon_a]);
    let unplug_actions = unplug_ctrl.tick(
        &primary_only,
        &cfg_mig,
        DockMigrationInput {
            now_ms: 3000,
            cursor_px: Some((960, 540)),
            raw_mouse_dy_px: 0,
            raw_mouse_is_absolute: false,
            mouse_button_down: false,
            window_movesize_active: false,
            dock_currently_visible: true,
            fullscreen_monitors: &[],
        },
    );
    assert!(unplug_actions.iter().any(|a| matches!(
        a,
        DockMigrationAction::RepositionToMonitor { target, animate_present: false, .. }
            if target.hmonitor == mon_a.hmonitor
    )));
    assert_eq!(unplug_ctrl.active_dock_monitor(), mon_a.hmonitor);

    // 7. Dock Settings menu exposes `dock_cfg:separate_spaces` and hot-reload updates it cleanly.
    let menu_items = build_dock_settings_menu_full(
        UiLocale::ZhCn,
        true,
        true,
        true,
        true,
        true,
        true,
        44,
        148,
        shell_ui::WindowAnimationStyle::Genie,
        shell_ui::GlassEffectStyle::LiquidGlass,
    );
    let has_action = |target: &str| {
        menu_items.iter().any(|item| match item {
            PopoverMenuItem::Action { id, .. } => id == target,
            _ => false,
        })
    };
    assert!(has_action("dock_cfg:show_apps_launcher"));
    assert!(has_action("dock_cfg:separate_spaces"));

    let fx = build_p2_runtime("sep_toggle", vec![make_pin("app.a", "App A")], vec![]);
    assert!(fx.runtime.separate_spaces_enabled());
    fx.runtime.apply_live_dock_settings_from_struct(&ShellSettings {
        show_apps_launcher: false,
        separate_spaces: false,
        ..Default::default()
    });
    assert!(!fx.runtime.show_apps_launcher_enabled());
    assert!(!fx.runtime.separate_spaces_enabled());
    assert!(fx.runtime.take_due_multi_monitor_reconcile(100));
}

#[test]
fn hotplug_unplug_replug_cycle_drives_secondary_menubar_reconciliation_and_topology_drift() {
    use crate::multi_monitor::{
        plan_secondary_menubar_reconciliation, topology_needs_reconcile,
    };

    let p1 = make_monitor_desc(0x1005c, true, (0, 0), (2560, 1440), 96);
    let p1_rotated = make_monitor_desc(0x1cc10b13, true, (0, 0), (2560, 1440), 96);
    let sec_a = make_monitor_desc(0x20001, false, (2560, 0), (2442, 1290), 144);
    let sec_replugged = make_monitor_desc(0x30009, false, (2560, 0), (2442, 1290), 144);

    let t_single = MonitorTopology::from_descriptors(vec![p1]);
    let t_dual = MonitorTopology::from_descriptors(vec![p1_rotated, sec_a]);
    let t_unplugged = MonitorTopology::from_descriptors(vec![p1_rotated]);
    let t_replugged = MonitorTopology::from_descriptors(vec![p1_rotated, sec_replugged]);

    // Attach secondary at runtime: drift fires & plan adds `sec_a`.
    assert!(topology_needs_reconcile(&t_single, &t_dual, 0));
    let plan_add = plan_secondary_menubar_reconciliation(&[p1_rotated, sec_a], &HashMap::new());
    assert_eq!(plan_add.add, vec![sec_a]);
    assert!(plan_add.remove.is_empty());

    // Steady state with 1 mounted secondary MenuBar.
    assert!(!topology_needs_reconcile(&t_dual, &t_dual, 1));

    // Unplug secondary: drift fires & plan removes `sec_a`.
    let mounted = HashMap::from([(sec_a.hmonitor, sec_a.metrics)]);
    assert!(topology_needs_reconcile(&t_dual, &t_unplugged, 1));
    let plan_remove = plan_secondary_menubar_reconciliation(&[p1_rotated], &mounted);
    assert!(plan_remove.add.is_empty());
    assert_eq!(plan_remove.remove, vec![sec_a.hmonitor]);

    // Immediate replug with new HMONITOR: drift fires & plan spawns new secondary MenuBar.
    assert!(topology_needs_reconcile(&t_unplugged, &t_replugged, 0));
    let plan_replug =
        plan_secondary_menubar_reconciliation(&[p1_rotated, sec_replugged], &HashMap::new());
    assert_eq!(plan_replug.add, vec![sec_replugged]);
    assert!(plan_replug.update.is_empty());
    assert!(plan_replug.remove.is_empty());
}

