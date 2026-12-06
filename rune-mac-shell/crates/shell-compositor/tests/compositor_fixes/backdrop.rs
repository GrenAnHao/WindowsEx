//! Multi-monitor concurrent backdrops/subclasses and parameterized host-backdrop smoothing.

use super::common::*;

#[test]
fn multi_monitor_concurrent_backdrops_and_subclasses_remain_isolated_across_hotplug_teardown() {
    // Spawn 3 concurrent real Win32 HWNDs sharing the same UI thread's DirectComposition
    // Compositor & D2D1Factory:
    //  1. Primary Dock (150% DPI squircle)
    //  2. Secondary Dock (negative multi-monitor coordinates, 100% DPI squircle)
    //  3. Apps Launcher floating glass window (125% DPI circular rounded popover style)
    let primary_hwnd = create_test_hwnd(w!("sc-test-primary-dock"), 100, 900, 900, 128);
    let secondary_hwnd = create_test_hwnd(w!("sc-test-secondary-dock"), -1500, 900, 800, 128);
    let apps_hwnd = create_test_hwnd(w!("sc-test-apps-launcher"), 300, 160, 760, 560);

    let mut primary_bd = HostBackdropController::attach_with_style(
        primary_hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("attach primary Dock backdrop");
    let mut secondary_bd = HostBackdropController::attach_with_style(
        secondary_hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("attach secondary Dock backdrop");
    let mut apps_bd = HostBackdropController::attach_with_style(
        apps_hwnd.0 as isize,
        BackdropStyle::popover(),
    )
    .expect("attach apps launcher backdrop");

    // All three controllers must initialize D2D1 effect brushes independently with zero fallback.
    assert!(primary_bd.uses_effect_brush());
    assert!(secondary_bd.uses_effect_brush());
    assert!(apps_bd.uses_effect_brush());
    assert!(primary_bd.last_fallback_reason().is_none());
    assert!(secondary_bd.last_fallback_reason().is_none());
    assert!(apps_bd.last_fallback_reason().is_none());

    // Update each surface at mixed DPI scales with distinct clip modes (squircle vs circular).
    let primary_region = BackdropRegion::new(170.0, 56.0, 560.0, 64.0, 18.0);
    let secondary_region = BackdropRegion::new(120.0, 56.0, 560.0, 64.0, 18.0);
    let apps_region = BackdropRegion::new(20.0, 20.0, 720.0, 520.0, 20.0);

    primary_bd
        .update_region(primary_region, 1.5)
        .expect("primary update_region @ 1.5x");
    secondary_bd
        .update_region(secondary_region, 1.0)
        .expect("secondary update_region @ 1.0x");
    apps_bd
        .update_circular_rounded_region(apps_region, 1.25)
        .expect("apps update_circular_rounded_region @ 1.25x");

    assert!(primary_bd.is_visible() && primary_bd.uses_squircle_clip());
    assert!(secondary_bd.is_visible() && secondary_bd.uses_squircle_clip());
    assert!(apps_bd.is_visible() && !apps_bd.uses_squircle_clip());
    assert_eq!(
        primary_bd.last_physical_region(),
        Some(primary_region.to_physical_px(1.5))
    );
    assert_eq!(
        secondary_bd.last_physical_region(),
        Some(secondary_region.to_physical_px(1.0))
    );
    assert_eq!(
        apps_bd.last_physical_region(),
        Some(apps_region.to_physical_px(1.25))
    );

    // Install independent ClickThroughSubclasses on primary and secondary Docks.
    let primary_regions = InteractiveHitRegions::with_regions(&[RectPx::new(255, 48, 645, 124)]);
    let secondary_regions = InteractiveHitRegions::with_regions(&[RectPx::new(120, 48, 680, 124)]);
    let primary_events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let secondary_events = Arc::new(Mutex::new(Vec::<DockSurfaceEvent>::new()));
    let primary_display_changes = Arc::new(Mutex::new(Vec::<DisplayChangeKind>::new()));
    let secondary_display_changes = Arc::new(Mutex::new(Vec::<DisplayChangeKind>::new()));

    let p_ev = Arc::clone(&primary_events);
    let primary_sub = ClickThroughSubclass::install_with_events(
        primary_hwnd.0 as isize,
        primary_regions.clone(),
        false,
        Some(Arc::new(move |ev| {
            p_ev.lock().expect("lock").push(ev);
        })),
    )
    .expect("install primary ClickThroughSubclass");

    let s_ev = Arc::clone(&secondary_events);
    let secondary_sub = ClickThroughSubclass::install_with_events(
        secondary_hwnd.0 as isize,
        secondary_regions.clone(),
        false,
        Some(Arc::new(move |ev| {
            s_ev.lock().expect("lock").push(ev);
        })),
    )
    .expect("install secondary ClickThroughSubclass");

    assert_ne!(
        primary_sub.subclass_id(),
        secondary_sub.subclass_id(),
        "concurrent ClickThroughSubclasses must carry distinct subclass IDs"
    );

    let p_dc = Arc::clone(&primary_display_changes);
    primary_sub.set_display_change_hook(Some(Arc::new(move |kind| {
        p_dc.lock().expect("lock").push(kind);
    })));
    let s_dc = Arc::clone(&secondary_display_changes);
    secondary_sub.set_display_change_hook(Some(Arc::new(move |kind| {
        s_dc.lock().expect("lock").push(kind);
    })));

    // 1. Verify WM_NCHITTEST isolation (including negative screen coords on secondary monitor).
    let ht_primary_hit = unsafe {
        SendMessageW(
            primary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(primary_hwnd, 400, 80)),
        )
    };
    let ht_secondary_hit = unsafe {
        SendMessageW(
            secondary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(secondary_hwnd, 400, 80)),
        )
    };
    let ht_secondary_air = unsafe {
        SendMessageW(
            secondary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(secondary_hwnd, 30, 10)),
        )
    };
    assert_eq!(ht_primary_hit.0, HTCLIENT as isize);
    assert_eq!(ht_secondary_hit.0, HTCLIENT as isize);
    assert_eq!(ht_secondary_air.0, HTTRANSPARENT as isize);

    // 2. Per-monitor fullscreen hide on secondary Dock must NOT affect primary Dock or Apps Launcher.
    secondary_regions.set_click_through_all(true);
    set_shell_overlay_fullscreen_hidden(secondary_hwnd.0 as isize, true, Some(&mut secondary_bd), None)
        .expect("fullscreen-hide secondary Dock");
    assert!(!secondary_bd.is_visible());
    assert!(primary_bd.is_visible() && primary_bd.uses_squircle_clip());
    assert!(apps_bd.is_visible());
    let ht_secondary_hidden = unsafe {
        SendMessageW(
            secondary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(secondary_hwnd, 400, 80)),
        )
    };
    let ht_primary_still_hit = unsafe {
        SendMessageW(
            primary_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(primary_hwnd, 400, 80)),
        )
    };
    assert_eq!(ht_secondary_hidden.0, HTTRANSPARENT as isize);
    assert_eq!(ht_primary_still_hit.0, HTCLIENT as isize);

    // Restore secondary Dock at a new DPI scale (1.25x) cleanly.
    secondary_regions.set_click_through_all(false);
    set_shell_overlay_fullscreen_hidden(
        secondary_hwnd.0 as isize,
        false,
        Some(&mut secondary_bd),
        Some((secondary_region, 1.25)),
    )
    .expect("restore secondary Dock @ 1.25x");
    assert!(secondary_bd.is_visible() && secondary_bd.uses_squircle_clip());
    assert_eq!(
        secondary_bd.last_physical_region(),
        Some(secondary_region.to_physical_px(1.25))
    );

    // 3. Verify independent WM_DISPLAYCHANGE / WM_DPICHANGED hook dispatch per HWND.
    unsafe {
        let _ = SendMessageW(primary_hwnd, WM_DISPLAYCHANGE, Some(WPARAM(32)), Some(LPARAM(0)));
        let _ = SendMessageW(primary_hwnd, WM_DPICHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
        let _ = SendMessageW(secondary_hwnd, WM_DPICHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert_eq!(
        *primary_display_changes.lock().expect("lock"),
        vec![DisplayChangeKind::DisplayChange, DisplayChangeKind::DpiChanged]
    );
    assert_eq!(
        *secondary_display_changes.lock().expect("lock"),
        vec![DisplayChangeKind::DpiChanged]
    );

    // 4. Independent WM_MOUSEMOVE coalescing, state-updated posts, and anim timers per Dock HWND.
    unsafe {
        for x in 260..280 {
            PostMessageW(Some(primary_hwnd), WM_MOUSEMOVE, WPARAM(0), pack_client_xy(x, 80))
                .expect("post primary move");
        }
        for x in 140..155 {
            PostMessageW(Some(secondary_hwnd), WM_MOUSEMOVE, WPARAM(0), pack_client_xy(x, 80))
                .expect("post secondary move");
        }
    }
    assert!(primary_sub.post_state_updated());
    assert!(secondary_sub.post_state_updated());
    pump_window_messages(primary_hwnd);
    pump_window_messages(secondary_hwnd);
    assert!(
        primary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::PointerMove { client_x_px: 279, .. }))
    );
    assert!(
        secondary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::PointerMove { client_x_px: 154, .. }))
    );
    assert!(
        primary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::StateUpdated))
    );
    assert!(
        secondary_events
            .lock()
            .expect("lock")
            .iter()
            .any(|e| matches!(e, DockSurfaceEvent::StateUpdated))
    );

    // 5. Dropping & destroying secondary Dock while primary Dock holds drag capture must NOT
    //    disrupt primary Dock's capture, backdrop, or display-change notifications.
    let secondary_drag_handle = secondary_sub.drag_capture_handle();
    primary_sub
        .begin_pointer_drag_capture()
        .expect("primary begin_pointer_drag_capture");
    assert_eq!(unsafe { GetCapture() }, primary_hwnd);

    drop(secondary_sub);
    drop(secondary_bd);
    unsafe {
        let _ = DestroyWindow(secondary_hwnd);
    }
    assert!(secondary_drag_handle.is_detached());
    assert!(
        primary_sub.is_pointer_drag_capturing() && unsafe { GetCapture() } == primary_hwnd,
        "tearing down secondary Dock must never release primary Dock's mouse capture"
    );
    assert!(primary_sub.end_pointer_drag_capture());
    assert_ne!(unsafe { GetCapture() }, primary_hwnd);

    // Primary Dock and Apps Launcher must keep updating cleanly on the shared Compositor after
    // secondary Dock teardown (including hot-replugging a replacement secondary Dock HWND).
    primary_bd
        .update_region(BackdropRegion::new(150.0, 56.0, 600.0, 64.0, 18.0), 1.75)
        .expect("primary post-teardown update_region @ 1.75x");
    apps_bd
        .update_circular_rounded_region(BackdropRegion::new(20.0, 20.0, 700.0, 500.0, 20.0), 1.5)
        .expect("apps post-teardown update @ 1.5x");
    assert!(primary_bd.uses_squircle_clip() && primary_bd.last_fallback_reason().is_none());
    assert!(!apps_bd.uses_squircle_clip() && apps_bd.last_fallback_reason().is_none());

    // Simulate secondary monitor hot-replug with a brand-new HWND on the same thread.
    let replug_hwnd = create_test_hwnd(w!("sc-test-secondary-dock-replug"), -1600, 900, 800, 128);
    let mut replug_bd = HostBackdropController::attach_with_style(
        replug_hwnd.0 as isize,
        BackdropStyle::dock_and_menubar(),
    )
    .expect("replug secondary Dock backdrop");
    replug_bd
        .update_region(secondary_region, 1.0)
        .expect("replug secondary update_region");
    assert!(replug_bd.uses_effect_brush() && replug_bd.uses_squircle_clip());
    assert!(replug_bd.last_fallback_reason().is_none());

    let replug_sub = ClickThroughSubclass::install(
        replug_hwnd.0 as isize,
        InteractiveHitRegions::with_regions(&[RectPx::new(120, 48, 680, 124)]),
    )
    .expect("replug secondary ClickThroughSubclass");
    assert_ne!(replug_sub.subclass_id(), primary_sub.subclass_id());
    let ht_replug = unsafe {
        SendMessageW(
            replug_hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(replug_hwnd, 300, 80)),
        )
    };
    assert_eq!(ht_replug.0, HTCLIENT as isize);

    // Clearing display-change hook stops further notifications.
    primary_display_changes.lock().expect("lock").clear();
    primary_sub.set_display_change_hook(None);
    unsafe {
        let _ = SendMessageW(primary_hwnd, WM_DISPLAYCHANGE, Some(WPARAM(32)), Some(LPARAM(0)));
    }
    assert!(primary_display_changes.lock().expect("lock").is_empty());

    // Final cleanup in mixed order (subclass/backdrop drop + DestroyWindow).
    drop(replug_sub);
    drop(replug_bd);
    drop(apps_bd);
    drop(primary_sub);
    drop(primary_bd);
    unsafe {
        let _ = DestroyWindow(replug_hwnd);
        let _ = DestroyWindow(apps_hwnd);
        let _ = DestroyWindow(primary_hwnd);
    }
}


#[test]
fn host_backdrop_parameterized_smoothing_and_36dip_shadow_margin_click_through() {
    use shell_compositor::backdrop::{FIGMA_CORNER_SMOOTHING_DEFAULT, FIGMA_CORNER_SMOOTHING_FULL};

    let scale = 1.5_f32;
    let margin_dip = 36.0_f32;
    let card_px = RectPx::new(300, 80, 620, 400);
    let (outer_px, inner_client_px) =
        expand_card_rect_with_shadow_margin_px(card_px, margin_dip, scale);
    let m_px = (margin_dip * scale).ceil() as i32;
    assert_eq!(m_px, 54);
    assert_eq!(inner_client_px.left, m_px);
    assert_eq!(inner_client_px.top, m_px);
    assert_eq!(inner_client_px.width(), card_px.width());
    assert_eq!(inner_client_px.height(), card_px.height());

    let hwnd = create_test_hwnd(
        w!("sc-test-figma-smoothing-margin"),
        outer_px.left,
        outer_px.top,
        outer_px.width(),
        outer_px.height(),
    );

    let mut bd = HostBackdropController::attach_with_style(
        hwnd.0 as isize,
        BackdropStyle::regular_glass(),
    )
    .expect("HostBackdropController::attach_with_style");

    let region = BackdropRegion::new(margin_dip, margin_dip, 213.33, 213.33, 12.0);
    bd.update_region_with_smoothing(region, scale, FIGMA_CORNER_SMOOTHING_DEFAULT)
        .expect("sm=0.6 update");
    assert!(bd.uses_squircle_clip());
    assert!(bd.last_fallback_reason().is_none());

    // Switching to `sm = 1.0` on the exact same region must re-bake the D2D1 squircle clip cleanly.
    bd.update_region_with_smoothing(region, scale, FIGMA_CORNER_SMOOTHING_FULL)
        .expect("sm=1.0 update");
    assert!(bd.uses_squircle_clip());
    assert!(bd.last_fallback_reason().is_none());

    // Switching to `sm = 0.0` falls back cleanly to circular `RoundedRectangleGeometry`.
    bd.update_region_with_smoothing(region, scale, 0.0)
        .expect("sm=0.0 circular update");
    assert!(!bd.uses_squircle_clip());
    assert!(bd.last_fallback_reason().is_none());

    // `MenuSurfaceSubclass::set_interactive_client_rect` synchronized with `36.0 DIP` shadow margin:
    // outer 1px perimeter and shadow halo MUST return HTTRANSPARENT; inner card MUST return HTCLIENT.
    let sub = MenuSurfaceSubclass::install_with_events(hwnd.0 as isize, false, None, None, None)
        .expect("MenuSurfaceSubclass::install_with_events");
    sub.set_interactive_client_rect(Some(inner_client_px));

    for &(cx, cy) in &[
        (0, 0),
        (outer_px.width() - 1, outer_px.height() - 1),
        (m_px - 2, m_px + 20),
        (inner_client_px.right + 2, m_px + 20),
        (m_px + 20, m_px - 2),
        (m_px + 20, inner_client_px.bottom + 2),
    ] {
        let ht = unsafe {
            SendMessageW(
                hwnd,
                WM_NCHITTEST,
                Some(WPARAM(0)),
                Some(pack_screen_from_client(hwnd, cx, cy)),
            )
        };
        assert_eq!(
            ht.0, HTTRANSPARENT as isize,
            "transparent shadow margin point ({cx}, {cy}) must click through (HTTRANSPARENT)"
        );
    }

    let ht_in = unsafe {
        SendMessageW(
            hwnd,
            WM_NCHITTEST,
            Some(WPARAM(0)),
            Some(pack_screen_from_client(hwnd, m_px + 10, m_px + 10)),
        )
    };
    assert_eq!(ht_in.0, HTCLIENT as isize);

    drop(sub);
    drop(bd);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

