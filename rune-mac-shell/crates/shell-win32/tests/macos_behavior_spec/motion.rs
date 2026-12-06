
#[test]
fn spec_motion_config_tiers_json_hot_reload_and_timing_math() {
    let cfg = MotionConfig::default();

    // Tier 1: Official Apple HIG / AppKit documented constants.
    assert_eq!(cfg.official.dock_bounce_informational_ms, 1000);
    assert_eq!(
        cfg.official.dock_bounce_critical,
        BouncePolicy::ContinuousUntilActivated
    );
    assert!((cfg.official.window_resize_sec_per_150px - 0.20).abs() < 1e-6);
    assert_eq!(cfg.official.window_resize_min_ms, 120);
    assert_eq!(cfg.official.window_resize_max_ms, 450);
    assert_eq!(DEFAULT_WINDOW_RESIZE_MIN_MS, 120);
    assert_eq!(DEFAULT_WINDOW_RESIZE_MAX_MS, 450);
    assert!((OFFICIAL_WINDOW_RESIZE_SEC_PER_150PX - 0.20).abs() < 1e-6);

    // Informational bounce must be a no-op on the active foreground app.
    assert!(!should_trigger_informational_bounce(true));
    assert!(should_trigger_informational_bounce(false));

    let mut dock_state = DockState::new(
        vec![
            DockItemState::new("finder", "Finder"),
            DockItemState::new("notes", "Notes"),
        ],
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    dock_state.trigger_informational_bounce(0, true);
    assert!(
        !dock_state.has_active_bounce(),
        "foreground app must not trigger informational bounce"
    );
    dock_state.trigger_informational_bounce(1, false);
    assert!(dock_state.has_active_bounce());
    dock_state.stop_bounce(1);
    assert!(!dock_state.has_active_bounce());

    dock_state.trigger_critical_bounce(0);
    assert!(dock_state.has_active_bounce());
    dock_state.stop_bounce(0);
    assert!(!dock_state.has_active_bounce());

    // Tier 2: Screen-measured defaults.
    assert_eq!(cfg.measured.minimize_genie_ms, 495);
    assert_eq!(cfg.measured.unminimize_genie_ms, 497);
    assert_eq!(cfg.measured.dock_autohide_delay_ms, 200);
    assert_eq!(cfg.measured.dock_autohide_duration_ms, 500);
    assert_eq!(DEFAULT_DOCK_AUTOHIDE_DELAY_MS, 200);

    // Linear window resize scaling `(max_delta_dip / 150.0) * 200ms` & [120ms, 450ms] clamp.
    assert_eq!(ui_compute_window_resize_duration_ms(10.0, &cfg), 120);
    assert_eq!(ui_compute_window_resize_duration_ms(150.0, &cfg), 200);
    assert_eq!(ui_compute_window_resize_duration_ms(300.0, &cfg), 400);
    assert_eq!(ui_compute_window_resize_duration_ms(900.0, &cfg), 450);

    let r0 = RECT {
        left: 100,
        top: 100,
        right: 500,
        bottom: 400,
    };
    let r_150dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 650,
        bottom: 400,
    };
    let r_300dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 800,
        bottom: 400,
    };
    let r_10dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 510,
        bottom: 400,
    };
    let r_900dip_96dpi = RECT {
        left: 100,
        top: 100,
        right: 1400,
        bottom: 400,
    };
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_150dip_96dpi, 96, false),
        200
    );
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_300dip_96dpi, 96, false),
        400
    );
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_10dip_96dpi, 96, false),
        120
    );
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_900dip_96dpi, 96, false),
        450
    );

    // At 150% DPI (144 DPI), 225px == 150 DIP -> 200ms.
    let r_150dip_144dpi = RECT {
        left: 100,
        top: 100,
        right: 725,
        bottom: 400,
    };
    assert_eq!(
        compute_window_resize_duration_ms(r0, r_150dip_144dpi, 144, false),
        200
    );

    let animator = WindowResizeAnimator::from_rects(r0, r_150dip_96dpi, 96, 1000, false);
    assert_eq!(animator.duration_ms(), 200);
    assert_eq!(animator.target_rect(), r_150dip_96dpi);
    let (mid_rc, finished_mid) = animator.sample(1100);
    assert!(!finished_mid);
    assert!(mid_rc.right > r0.right && mid_rc.right < r_150dip_96dpi.right);
    let (end_rc, finished_end) = animator.sample(1200);
    assert!(finished_end);
    assert_eq!(end_rc, r_150dip_96dpi);

    // JSON hot-reload overriding `dock_autohide_delay_ms: 0` + `window_resize_sec_per_150px`.
    let hot_json = r#"{
        "official": {
            "window_resize_sec_per_150px": 0.30
        },
        "measured": {
            "dock_autohide_delay_ms": 0
        },
        "tunables": {
            "reduce_motion_fade_ms": 140
        }
    }"#;
    let reloaded = MotionConfig::load_from_json_str(hot_json).expect("valid hot-reload JSON");
    assert_eq!(reloaded.measured.dock_autohide_delay_ms, 0);
    assert!((reloaded.dock_autohide_delay_secs() - 0.0).abs() < 1e-9);
    assert_eq!(reloaded.measured.minimize_genie_ms, 495);
    assert_eq!(reloaded.measured.unminimize_genie_ms, 497);
    assert!((reloaded.official.window_resize_sec_per_150px - 0.30).abs() < 1e-6);
    assert_eq!(ui_compute_window_resize_duration_ms(150.0, &reloaded), 300);
    assert_eq!(
        compute_window_resize_duration_ms_from_rects(
            r0,
            r_150dip_96dpi,
            96,
            reloaded.official.window_resize_sec_per_150px,
            reloaded.official.window_resize_min_ms,
            reloaded.official.window_resize_max_ms,
            false
        ),
        300
    );
    // Reduce Motion fade is always safety-capped to <= 80ms.
    assert!(reloaded.effective_reduce_motion_fade_ms() <= REDUCE_MOTION_MAX_FADE_MS);
    assert_eq!(reloaded.effective_reduce_motion_fade_ms(), 80);

    let serialized = reloaded
        .to_json_string_pretty()
        .expect("MotionConfig serializes");
    let roundtrip = MotionConfig::load_from_json_str(&serialized).expect("roundtrip parses");
    assert_eq!(roundtrip, reloaded);
}

#[test]
fn spec_reduce_motion_collapses_resize_snaps_springs_caps_fade_and_flattens_dock() {
    let mut cfg = MotionConfig::default();
    assert_eq!(
        compute_window_resize_duration_ms_with_motion(300.0, &cfg, true),
        0
    );
    cfg.reduce_motion_override = Some(true);
    assert_eq!(ui_compute_window_resize_duration_ms(300.0, &cfg), 0);

    let r0 = RECT {
        left: 0,
        top: 0,
        right: 400,
        bottom: 300,
    };
    let r1 = RECT {
        left: 0,
        top: 0,
        right: 900,
        bottom: 700,
    };
    assert_eq!(compute_window_resize_duration_ms(r0, r1, 96, true), 0);
    let rm_anim = WindowResizeAnimator::from_rects(r0, r1, 96, 500, true);
    assert_eq!(rm_anim.duration_ms(), 0);
    assert_eq!(rm_anim.sample(500), (r1, true));

    // ShellMotionProfile snaps spatial springs to Spring::NONE and keeps opacity fade <= 80ms.
    let profile = ShellMotionProfile::from_config(&cfg, true);
    assert!(profile.reduce_motion);
    assert_eq!(profile.spring_or_instant(SPRING_PANEL_POP), rune::Spring::NONE);
    let fade_spring = profile.opacity_spring(SPRING_PANEL_POP);
    assert!(fade_spring.duration <= 0.08 + 1e-6);

    // AnalyticSpring1D snaps spatial properties immediately under Reduce Motion.
    let mut spring = AnalyticSpring1D::normalized(0.0);
    spring.set_target_with_motion(1.0, true);
    assert!(spring.settled);
    assert_eq!(spring.pos, 1.0);
    assert!(!spring.step_with_motion(SPRING_DOCK_ENVELOPE, 1.0 / 120.0, true));

    // Dock magnification math stays flat (1.0, zero displacement) at envelope_alpha == 0.0.
    let centers: Vec<f32> = (0..4).map(|i| dock_slot_center_x(i, 3)).collect();
    let flat = compute_dock_fisheye_with_envelope(&centers, Some(centers[1]), 0.0);
    for &(scale, ox, oy) in &flat {
        assert!((scale - 1.0).abs() < 1e-6);
        assert!(ox.abs() < 1e-6);
        assert!(oy.abs() < 1e-6);
    }

    // DockState + Rune Runtime under reduce_motion == true:
    // hovering does not magnify/expand pill, launch bounce is suppressed, and running-dot
    // baseline remains strictly flat.
    let mut items = vec![
        DockItemState::new("finder", "Finder"),
        DockItemState::new("code", "Code"),
        DockItemState::new("notes", "Notes"),
    ];
    items[0].is_running = true;
    items[1].is_running = true;
    let mut state = DockState::new(
        items,
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_reduce_motion(true);
    let resting = state.current_resting_bounds();

    let mut rt = Runtime::new(
        state,
        dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let dot0_y = rt.presented("dock-dot-finder").expect("dot0").0[1];
    let dot1_y = rt.presented("dock-dot-code").expect("dot1").0[1];
    assert!((dot0_y - dot1_y).abs() < 1e-3);

    let (cx, cy) = rt.find("dock-btn-code").expect("code icon");
    rt.pointer_move(cx, cy);
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        (rt.state.current_animated_bounds().width - resting.width).abs() < 1e-3,
        "Dock pill width must stay flat under Reduce Motion"
    );
    assert!(
        (rt.state.fisheye_envelope_alpha() - 0.0).abs() < 1e-6,
        "fisheye envelope must stay 0.0 under Reduce Motion"
    );

    rt.state.trigger_launch_bounce(2);
    assert!(!rt.state.has_active_bounce());
    rt.state.set_drag_drop_hover_index(Some(0));
    rt.frame(1.0 / 60.0);
    let dot0_after = rt.presented("dock-dot-finder").expect("dot0 after").0[1];
    let dot1_after = rt.presented("dock-dot-code").expect("dot1 after").0[1];
    assert!((dot0_after - dot0_y).abs() < 1e-3);
    assert!((dot1_after - dot1_y).abs() < 1e-3);
}

