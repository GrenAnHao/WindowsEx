use super::*;
use shell_ui::{
    DOCK_ICON_BASE_SIZE_DIP, DOCK_SHADOW_MARGIN_DIP,
    compute_dock_pill_bounds_for_layout_with_metrics,
};

#[test]
fn shell_layout_1080p_at_1x() {
    let layout = compute_shell_layout((0, 0), (1920, 1080), 1.0);
    let expected_dock_h = DOCK_WINDOW_HEIGHT_DIP.round() as u32;
    assert_eq!(layout.menubar_pos_px, (0, 0));
    assert_eq!(layout.menubar_size_px, (1920, 28));
    assert_eq!(layout.menubar_height_px(), 28);
    assert_eq!(layout.dock_pos_px, (0, 1080 - expected_dock_h as i32));
    assert_eq!(layout.dock_size_px, (1920, expected_dock_h));
    assert_eq!(
        layout.dock_resting_bar_height_px(),
        (DOCK_PILL_HEIGHT_DIP + DOCK_BOTTOM_MARGIN_DIP).round() as i32
    );
    assert!((layout.menubar_size_dip.0 - 1920.0).abs() < 1e-3);
    assert_eq!(
        layout.monitor_bounds_px(),
        MonitorBoundsPx::new(0, 0, 1920, 1080)
    );
    assert!(layout.dock_top_y_dip() > 990.0 && layout.dock_top_y_dip() < 1030.0);
}

#[test]
fn shell_layout_4k_at_2x_with_offset_origin() {
    let layout = compute_shell_layout((-3840, 0), (3840, 2160), 2.0);
    let expected_dock_h = (DOCK_WINDOW_HEIGHT_DIP * 2.0).round() as u32;
    assert_eq!(layout.menubar_pos_px, (-3840, 0));
    assert_eq!(layout.menubar_size_px, (3840, 56));
    assert_eq!(layout.dock_pos_px, (-3840, 2160 - expected_dock_h as i32));
    assert_eq!(layout.dock_size_px, (3840, expected_dock_h));
    assert!((layout.dock_size_dip.0 - 1920.0).abs() < 1e-3);
    assert!((layout.dock_size_dip.1 - DOCK_WINDOW_HEIGHT_DIP).abs() < 1e-3);
    assert_eq!(
        layout.monitor_bounds_px(),
        MonitorBoundsPx::new(-3840, 0, 0, 2160)
    );
}

#[test]
fn dynamic_dock_window_width_shrinks_4k_swapchain_over_65_percent_and_centers() {
    let base = compute_shell_layout((0, 0), (3840, 2160), 2.0);
    // Typical 5-app + Recycle Bin Dock on 4K (1920 DIP wide)
    let compact = base.with_dock_app_count(5);
    assert!(
        compact.dock_size_px.0 <= 1344,
        "5-app 4K Dock should be <= 1344px wide, got {}",
        compact.dock_size_px.0
    );
    let area_ratio = compact.dock_size_px.0 as f32 / base.monitor_size_px.0 as f32;
    assert!(
        area_ratio < 0.35,
        "expected >65% framebuffer area reduction on 4K, got ratio={area_ratio:.3}"
    );
    // Strictly centered horizontally on primary monitor.
    let left_margin = compact.dock_pos_px.0 - base.monitor_origin.0;
    let right_margin =
        (base.monitor_origin.0 + base.monitor_size_px.0 as i32) - (compact.dock_pos_px.0 + compact.dock_size_px.0 as i32);
    assert!((left_margin - right_margin).abs() <= 1);
    assert!(compact.dock_offset_x_dip() > 600.0);

    // Adding many apps smoothly grows; removing 1 app doesn't churn thanks to shrink hysteresis.
    assert!(compact.resize_dock_if_needed(14).is_some());
    assert!(compact.resize_dock_if_needed(4).is_none());
}

#[test]
fn shell_layout_fractional_scales_2k_and_1080p() {
    let cases = [
        ((2560, 1440), [1.0, 1.25, 1.5, 1.75].as_slice()),
        ((1920, 1080), [1.25, 1.5].as_slice()),
    ];
    for ((w_px, h_px), scales) in cases {
        for &s in scales {
            let base = compute_shell_layout((0, 0), (w_px, h_px), s);
            assert_eq!(
                base.menubar_size_px.1,
                ((MENUBAR_HEIGHT_DIP as f64) * s).round() as u32,
                "{w_px}x{h_px} @ {s}"
            );
            assert_eq!(
                base.dock_pos_px.1 + base.dock_size_px.1 as i32,
                h_px as i32,
                "{w_px}x{h_px} @ {s}"
            );

            let dock = base.with_dock_app_count(8);
            assert_eq!(dock.dock_pos_px.1 + dock.dock_size_px.1 as i32, h_px as i32);
            assert_eq!(
                ((dock.dock_size_dip.0 as f64) * s).round() as u32,
                dock.dock_size_px.0,
                "{w_px}x{h_px} @ {s}: dock_size_dip={}",
                dock.dock_size_dip.0
            );
            let left_margin = dock.dock_pos_px.0 - dock.monitor_origin.0;
            let right_margin =
                (dock.monitor_origin.0 + w_px as i32) - (dock.dock_pos_px.0 + dock.dock_size_px.0 as i32);
            assert!(
                (left_margin - right_margin).abs() <= 1,
                "{w_px}x{h_px} @ {s}: left={left_margin}, right={right_margin}"
            );
        }
    }
}

#[test]
fn monitor_changed_detects_scale_resolution_or_origin_change() {
    let base = compute_shell_layout((0, 0), (2560, 1440), 1.5).with_dock_app_count(8);
    assert!(!monitor_changed(&base, &base));

    // Same monitor & DPI with different Dock app count is not a monitor change.
    let more_apps = compute_shell_layout((0, 0), (2560, 1440), 1.5).with_dock_app_count(10);
    assert!(!monitor_changed(&base, &more_apps));

    let scale_changed = compute_shell_layout((0, 0), (2560, 1440), 1.25).with_dock_app_count(8);
    assert!(monitor_changed(&base, &scale_changed));

    let res_changed = compute_shell_layout((0, 0), (1920, 1080), 1.5).with_dock_app_count(8);
    assert!(monitor_changed(&base, &res_changed));

    let origin_changed = compute_shell_layout((2560, 0), (2560, 1440), 1.5).with_dock_app_count(8);
    assert!(monitor_changed(&base, &origin_changed));
}

#[test]
fn menubar_and_dock_rect_px_match_pos_plus_size() {
    let layout = compute_shell_layout((100, 20), (2560, 1440), 1.5).with_dock_app_count(7);
    assert_eq!(
        layout.menubar_rect_px(),
        (
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_pos_px.0 + layout.menubar_size_px.0 as i32,
            layout.menubar_pos_px.1 + layout.menubar_size_px.1 as i32,
        )
    );
    assert_eq!(
        layout.dock_rect_px(),
        (
            layout.dock_pos_px.0,
            layout.dock_pos_px.1,
            layout.dock_pos_px.0 + layout.dock_size_px.0 as i32,
            layout.dock_pos_px.1 + layout.dock_size_px.1 as i32,
        )
    );
}

#[test]
fn auto_shrink_layout_and_usable_desktop_rect_stay_within_monitor_and_restore() {
    // 1920x1080 @ 1.5x => 1280x720 DIP monitor.
    let base = compute_shell_layout((0, 0), (1920, 1080), 1.5);
    assert!((base.monitor_width_dip() - 1280.0).abs() < 1e-3);
    assert_eq!(base.current_dock_pill_height_dip(), DOCK_PILL_HEIGHT_DIP);
    assert_eq!(
        base.dock_scale_metrics().effective_icon_dip,
        DOCK_ICON_BASE_SIZE_DIP
    );

    // 32 apps (+ Recycle Bin = 33 slots) triggers auto-shrink without off-screen clipping.
    let shrunk = base.with_dock_app_count(32);
    let m = shrunk.dock_scale_metrics();
    assert!(m.is_shrunk, "32 apps on 1280 DIP monitor must auto-shrink");
    assert!(
        m.effective_icon_dip < DOCK_ICON_BASE_SIZE_DIP && m.effective_icon_dip >= 24.0,
        "unexpected effective_icon_dip={}",
        m.effective_icon_dip
    );
    assert!(
        shrunk.current_dock_pill_height_dip() < DOCK_PILL_HEIGHT_DIP,
        "shrunk pill height {} should drop below 64.0 DIP",
        shrunk.current_dock_pill_height_dip()
    );
    assert!(
        shrunk.dock_size_dip.0 <= shrunk.monitor_width_dip() + 1e-3,
        "Dock window must never exceed monitor width"
    );
    let pill = compute_dock_pill_bounds_for_layout_with_metrics(
        shrunk.dock_size_dip.0,
        shrunk.dock_size_dip.1,
        32,
        &shrunk.dock_layout_config,
        &m,
    );
    assert!(
        pill.x >= DOCK_SHADOW_MARGIN_DIP - 1.0
            && pill.x + pill.width <= shrunk.dock_size_dip.0 - DOCK_SHADOW_MARGIN_DIP + 1.0,
        "shrunk pill {:?} must keep >= 20 DIP shadow margin inside window width {}",
        pill,
        shrunk.dock_size_dip.0
    );

    // `dock_top_y_dip` tracks shrunk pill height cleanly for `PopoverAnchor::AboveDock`.
    let expected_top_y = (shrunk.monitor_height_dip()
        - shrunk.current_dock_pill_height_dip()
        - DOCK_BOTTOM_MARGIN_DIP)
        .max(0.0);
    assert!((shrunk.dock_top_y_dip() - expected_top_y).abs() < 1e-3);
    assert!(shrunk.dock_top_y_dip() > base.dock_top_y_dip());

    // `usable_desktop_rect` subtracts shrunk reserve when visible and 0 bottom reserve when auto-hide is on.
    let usable_visible = shrunk.usable_desktop_rect(false);
    let usable_unshrunk = base.usable_desktop_rect(false);
    assert_eq!(usable_visible.top, shrunk.menubar_height_px());
    assert_eq!(
        usable_visible.bottom,
        1080 - shrunk.dock_resting_bar_height_px()
    );
    assert!(
        usable_visible.bottom > usable_unshrunk.bottom,
        "shrunk Dock must reserve strictly less bottom height than unshrunk 64 DIP Dock"
    );
    let usable_autohide = shrunk.usable_desktop_rect(true);
    assert_eq!(usable_autohide.bottom, 1080);

    // Closing apps back to 6 restores exact 44.0 DIP icons and 64.0 DIP resting pill height.
    let restored = shrunk.with_dock_app_count(6);
    assert!(!restored.dock_scale_metrics().is_shrunk);
    assert_eq!(restored.dock_scale_metrics().effective_icon_dip, 44.0);
    assert_eq!(restored.current_dock_pill_height_dip(), 64.0);
    assert_eq!(
        restored.dock_resting_bar_height_px(),
        dock_resting_reserve_px_for_scale(1.5)
    );
}

#[test]
fn three_monitor_dock_hard_bottom_wall_and_secondary_menubar_local_client_rects() {
    // Real three-monitor topology:
    // - Right primary:    [0, 0, 2560, 1440] @ 150% DPI (144)
    // - Left secondary:   [-1920, 0, 0, 1080] @ 100% DPI (96)
    // - Bottom secondary: [0, 1440, 1920, 2520] @ 100% DPI (96)
    let right_primary =
        compute_shell_layout((0, 0), (2560, 1440), 1.5).with_dock_app_count(10);
    let left_secondary =
        compute_shell_layout((-1920, 0), (1920, 1080), 1.0).with_dock_app_count(10);
    let bottom_secondary =
        compute_shell_layout((0, 1440), (1920, 1080), 1.0).with_dock_app_count(10);

    // 1. Right primary Dock hard bottom wall: bottom == 1440 (0 px intrusion into bottom secondary [1440..2520]).
    let primary_rect = right_primary.dock_rect_px();
    assert_eq!(primary_rect.3, 1440, "primary Dock must never cross y=1440");
    assert!(primary_rect.0 >= 0 && primary_rect.2 <= 2560);
    let (px, py, pw, ph) = right_primary
        .dock_hwnd_target_rect_px()
        .expect("valid primary dock target rect");
    assert!(validate_surface_size_px(pw as u32, ph as u32));
    assert_eq!(py + ph, 1440, "atomic target rect bottom must equal 1440");
    assert!(px >= 0 && px + pw <= 2560);

    // Even if a caller passed a corrupted downward-shifted dock_pos_px (legacy HWND-move hide),
    // `dock_hwnd_target_rect_px` clamps it strictly flush to mon.bottom (1440).
    let mut drifted_primary = right_primary;
    drifted_primary.dock_pos_px.1 += 180;
    let (_, clamped_y, _, clamped_h) = drifted_primary
        .dock_hwnd_target_rect_px()
        .expect("clamped primary dock target rect");
    assert_eq!(
        clamped_y + clamped_h,
        1440,
        "hard bottom wall must forbid any 1px bleed into bottom monitor"
    );

    // 2. Left secondary Dock (negative X origin [-1920..0], 100% DPI): exact negative X and bottom == 1080.
    let left_rect = left_secondary.dock_rect_px();
    assert!(
        left_rect.0 >= -1920 && left_rect.2 <= 0,
        "left Dock rect {:?} must stay strictly within [-1920..0]",
        left_rect
    );
    assert_eq!(left_rect.3, 1080, "left Dock bottom must equal 1080");
    let (lx, ly, lw, lh) = left_secondary
        .dock_hwnd_target_rect_px()
        .expect("valid left dock target rect");
    assert!(lx >= -1920 && lx + lw <= 0);
    assert_eq!(ly + lh, 1080);
    assert!(validate_surface_size_px(lw as u32, lh as u32));

    // 3. Bottom secondary Dock ([0, 1440, 1920, 2520] @ 100%): bottom == 2520.
    let (bx, by, bw, bh) = bottom_secondary
        .dock_hwnd_target_rect_px()
        .expect("valid bottom dock target rect");
    assert!(bx >= 0 && bx + bw <= 1920);
    assert_eq!(by + bh, 2520);

    // 4. Secondary MenuBar interactive client rects MUST be pure local (0, 0, w, h) without
    //    negative X (-1920) or positive Y (+1440) monitor origin offsets!
    let primary_mb_client = right_primary.menubar_interactive_client_rect_px();
    assert_eq!(primary_mb_client, RectPx::new(0, 0, 2560, 42));

    let left_mb_client = left_secondary.menubar_interactive_client_rect_px();
    assert_eq!(
        left_mb_client,
        RectPx::new(0, 0, 1920, 28),
        "left secondary MenuBar client rect must NOT carry -1920 offset"
    );
    assert!(left_mb_client.contains(960, 12));

    let bottom_mb_client = bottom_secondary.menubar_interactive_client_rect_px();
    assert_eq!(
        bottom_mb_client,
        RectPx::new(0, 0, 1920, 28),
        "bottom secondary MenuBar client rect must NOT carry +1440 offset"
    );
    assert!(bottom_mb_client.contains(600, 12));
}
