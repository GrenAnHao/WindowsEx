//! Unit tests for the pure-Rust Stage Manager kernel (`spring`, `matrix3d`, `layout`, `fsm`).

use super::*;

fn win_rec(hwnd: isize, monitor: &str, app_key: &str, rect: Rect2D) -> StageWindowRecord {
    StageWindowRecord {
        hwnd,
        owner_pid: (hwnd.unsigned_abs() as u32).max(100),
        monitor_device: monitor.to_string(),
        app_key: app_key.to_string(),
        desktop_rect_dip: rect,
        dpi_scale: 1.0,
        is_minimized: false,
        owned_popups: Vec::new(),
        pre_drag_rect_dip: None,
        origin_stage_id: None,
    }
}

#[test]
fn spring_preserves_momentum_on_midflight_interruption_and_is_substep_stable() {
    let mut s = Spring1D::hover(0.0);
    assert!((s.damping - 36.0).abs() < 1e-4);
    s.set_target(1.0);
    for _ in 0..4 {
        assert!(s.tick(0.016, false));
    }
    let pos_at_interrupt = s.value;
    let vel_at_interrupt = s.velocity;
    assert!(pos_at_interrupt > 0.25 && pos_at_interrupt < 0.99);
    assert!(vel_at_interrupt > 1.0);

    // Mid-flight reversal: `set_target` must preserve instantaneous velocity and coast briefly
    // forward before reversing cleanly back toward `0.0`.
    s.set_target(0.0);
    assert!((s.velocity - vel_at_interrupt).abs() < 1e-6);
    assert!(s.tick(0.008, false));
    assert!(s.value > pos_at_interrupt, "momentum should carry forward before braking");

    for _ in 0..240 {
        if !s.tick(0.016, false) {
            break;
        }
    }
    assert!(s.is_settled());
    assert!((s.value - 0.0).abs() < 1e-3);

    // Extreme dt spike (`2.0 s`, internally clamped to `64 ms` & substepped at `8 ms`) stays bounded.
    let mut spike = Spring1D::flight(0.0, 2);
    spike.set_target(1.0);
    assert!(spike.tick(2.0, false));
    assert!(spike.value.is_finite() && spike.value >= 0.0 && spike.value < 1.5);

    // `reduce_motion` snaps instantaneously.
    let mut rm = Spring1D::hover(0.0);
    rm.set_target(1.0);
    assert!(!rm.tick(0.016, true));
    assert_eq!(rm.value, 1.0);
    assert_eq!(rm.velocity, 0.0);
}

#[test]
fn matrix3d_homog_matches_point_fn_trapezoidal_and_symmetric_left_right() {
    let vw = 1920.0;
    let vh = 1080.0;
    let left_slots = compute_sidebar_slot_rects(vw, 28.0, vh - 80.0, SidebarEdge::Left, 3);
    let right_slots = compute_sidebar_slot_rects(vw, 28.0, vh - 80.0, SidebarEdge::Right, 3);
    assert_eq!(left_slots.len(), 3);
    assert_eq!(right_slots.len(), 3);

    let left_pose = compute_group_pose(left_slots[0], SidebarEdge::Left, 0.0);
    let right_pose = compute_group_pose(right_slots[0], SidebarEdge::Right, 0.0);
    assert!((left_pose.theta_y_rad.to_degrees() - 15.0).abs() < 1e-4);
    assert!((right_pose.theta_y_rad.to_degrees() + 15.0).abs() < 1e-4);

    // Left slot: inner edge (+dx) tilts deeper into screen (-Z), giving larger w_clip (> 1.0)
    // than outer edge (-dx). Right slot mirrors symmetrically around the center axis.
    let inner_left = project_local_vertex_to_clip([75.0, -55.0, 0.0], left_pose, vw, vh);
    let outer_left = project_local_vertex_to_clip([-75.0, -55.0, 0.0], left_pose, vw, vh);
    assert!(inner_left[3] > outer_left[3]);

    let inner_right = project_local_vertex_to_clip([-75.0, -55.0, 0.0], right_pose, vw, vh);
    let outer_right = project_local_vertex_to_clip([75.0, -55.0, 0.0], right_pose, vw, vh);
    assert!((inner_right[3] - inner_left[3]).abs() < 1e-5);
    assert!((outer_right[3] - outer_left[3]).abs() < 1e-5);

    // Verify matrix multiplication matches `project_local_vertex_to_clip` identically.
    let mat = build_group_projection_matrix_col_major(left_pose, vw, vh);
    for p in [[42.0, -30.0, -14.0], [-60.0, 48.0, 22.0], [18.0, 12.0, -28.0]] {
        let direct = project_local_vertex_to_clip(p, left_pose, vw, vh);
        let mut mul = [0.0f32; 4];
        for r in 0..4 {
            mul[r] = mat[0][r] * p[0] + mat[1][r] * p[1] + mat[2][r] * p[2] + mat[3][r];
        }
        for r in 0..4 {
            assert!((direct[r] - mul[r]).abs() < 1e-4, "row {r} mismatch");
        }
    }
}

#[test]
fn flight_endpoints_asymmetric_z_arc_corner_radius_and_badge_fade() {
    let slot = Rect2D::from_xywh(24.0, 200.0, 160.0, 120.0);
    let cards = vec![StageCardInput {
        hwnd: 1,
        desktop_rect_dip: Rect2D::from_xywh(420.0, 120.0, 960.0, 680.0),
    }];
    let (_, laid_out) = compute_group_cards_layout(&cards, slot, SidebarEdge::Left, 0.0);
    let endpoints = WindowFlightEndpoints {
        hwnd: 1,
        card_index: 0,
        edge: SidebarEdge::Left,
        side_pose: compute_group_pose(slot, SidebarEdge::Left, 0.0),
        side_card: laid_out[0],
        desk_rect_dip: cards[0].desktop_rect_dip,
    };

    let s0 = evaluate_flight_frame(&endpoints, 0.0, true);
    let s_mid_in = evaluate_flight_frame(&endpoints, 0.50, true);
    let s_mid_out = evaluate_flight_frame(&endpoints, 0.50, false);
    let s1 = evaluate_flight_frame(&endpoints, 1.0, false);

    assert!((s0.corner_radius_dip - 11.0).abs() < 1e-4);
    assert!((s1.corner_radius_dip - 8.0).abs() < 1e-4);
    assert!((s0.badge_opacity - 1.0).abs() < 1e-4);
    assert_eq!(s_mid_in.badge_opacity, 0.0);
    assert!(s_mid_in.center_rel_pivot[2] > 20.0, "incoming lifts toward +Z");
    assert!(s_mid_out.center_rel_pivot[2] < -30.0, "outgoing tucks toward -Z");
    assert!(s1.pose.theta_y_rad.abs() < 1e-6);
    assert!((s1.width_dip - 960.0).abs() < 1e-3);
}

#[test]
fn layout_mode_a_vs_mode_b_badges_mirroring_and_hysteresis_hittest() {
    let slot_l = Rect2D::from_xywh(24.0, 220.0, 160.0, 120.0);
    // Mode A: overlapping windows (`distance < 120 DIP`).
    let mode_a_cards = vec![
        StageCardInput {
            hwnd: 1,
            desktop_rect_dip: Rect2D::from_xywh(400.0, 200.0, 800.0, 600.0),
        },
        StageCardInput {
            hwnd: 2,
            desktop_rect_dip: Rect2D::from_xywh(420.0, 210.0, 800.0, 600.0),
        },
    ];
    let (mode_a, cards_a) = compute_group_cards_layout(&mode_a_cards, slot_l, SidebarEdge::Left, 0.0);
    assert_eq!(mode_a, StageStackMode::ModeA);
    assert_eq!(cards_a.len(), 2);
    // Back-to-front painter's order: card_index 1 first, 0 last.
    assert_eq!(cards_a[0].card_index, 1);
    assert_eq!(cards_a[1].card_index, 0);
    assert_eq!(cards_a[1].dim_alpha, 0.0);
    assert!(cards_a[0].dim_alpha > 0.0);

    // Mode B: diagonally separated windows (`>= 120 DIP`) plus 5th card culled cleanly.
    let mut mode_b_cards = vec![
        StageCardInput {
            hwnd: 10,
            desktop_rect_dip: Rect2D::from_xywh(220.0, 100.0, 600.0, 500.0),
        },
        StageCardInput {
            hwnd: 11,
            desktop_rect_dip: Rect2D::from_xywh(1200.0, 480.0, 220.0, 180.0),
        },
        StageCardInput {
            hwnd: 12,
            desktop_rect_dip: Rect2D::from_xywh(700.0, 300.0, 500.0, 400.0),
        },
        StageCardInput {
            hwnd: 13,
            desktop_rect_dip: Rect2D::from_xywh(300.0, 600.0, 420.0, 320.0),
        },
        StageCardInput {
            hwnd: 14,
            desktop_rect_dip: Rect2D::from_xywh(900.0, 120.0, 400.0, 300.0),
        },
    ];
    let (mode_b, cards_b) = compute_group_cards_layout(&mode_b_cards, slot_l, SidebarEdge::Left, 0.0);
    assert_eq!(mode_b, StageStackMode::ModeB);
    assert_eq!(cards_b.len(), 5, "up to 5 stacked cards drawn");
    for c in &cards_b {
        assert!(c.width_dip >= STAGE_MODE_B_MIN_CARD_W_DIP - 0.01);
        assert!(c.height_dip >= STAGE_MODE_B_MIN_CARD_H_DIP - 0.01);
    }
    mode_b_cards.clear();

    // Multi-app badges: duplicate `notes` collapsed, 4 max kept, Right edge stays strictly inside `[0..view_w]`.
    let badges_in = vec![
        StageBadgeInput { app_key: "notes".into(), slice_idx: 0 },
        StageBadgeInput { app_key: "notes".into(), slice_idx: 0 },
        StageBadgeInput { app_key: "code".into(), slice_idx: 1 },
        StageBadgeInput { app_key: "term".into(), slice_idx: 2 },
        StageBadgeInput { app_key: "edge".into(), slice_idx: 3 },
        StageBadgeInput { app_key: "slack".into(), slice_idx: 4 },
    ];
    let vw = 1920.0;
    let slot_r = compute_sidebar_slot_rects(vw, 28.0, 1000.0, SidebarEdge::Right, 1)[0];
    let badges_r = compute_group_badges_layout(&badges_in, slot_r, SidebarEdge::Right, 0.0);
    assert_eq!(badges_r.len(), 4);
    let pivot_r = compute_group_pivot(slot_r, SidebarEdge::Right);
    for b in &badges_r {
        let half_padded = b.size_dip * 0.5 * (1.0 + STAGE_BADGE_QUAD_PAD_RATIO);
        let world_x = pivot_r[0] + b.center_rel_pivot[0];
        assert!(world_x + half_padded < vw, "right mirrored badge must stay inside monitor");
    }

    // Hysteresis hit testing (`+4.0 DIP`).
    let slots = vec![Rect2D::from_xywh(24.0, 100.0, 160.0, 120.0)];
    assert_eq!(hit_test_sidebar_slot(&slots, Some(0), 21.0, 150.0), Some(0));
    assert_eq!(hit_test_sidebar_slot(&slots, Some(0), 19.0, 150.0), None);
    assert_eq!(hit_test_sidebar_slot(&slots, None, 21.0, 150.0), None);
}

#[test]
fn fsm_transitions_cover_swap_shift_drag_minimize_crossmon_wallpaper_and_dock() {
    let cfg = StageManagerConfig { enabled: true, ..Default::default() };
    let mut eng = StageManagerEngine::new(cfg);

    let r1 = Rect2D::from_xywh(240.0, 80.0, 900.0, 620.0);
    let r2 = Rect2D::from_xywh(300.0, 100.0, 900.0, 620.0);
    let r3 = Rect2D::from_xywh(360.0, 120.0, 900.0, 620.0);
    eng.upsert_window(win_rec(1, "MON1", "appA", r1));
    eng.upsert_window(win_rec(2, "MON1", "appB", r2));
    eng.upsert_window(win_rec(3, "MON1", "appC", r3));

    // Active is appC (3); sidebar has [appB(2), appA(1)].
    let ws1 = &eng.workspaces["MON1"];
    let g_active = ws1.active_stage.unwrap();
    let g_b = ws1.sidebar_lru[0];
    let g_a = ws1.sidebar_lru[1];
    assert!(ws1.groups[&g_active].contains_hwnd(3));

    // 1. In-place slot swap on slot 1 (`appA`): `appC` must occupy exact slot 1 while slot 0 stays `appB`!
    let effects = eng.click_sidebar_slot("MON1", 1, false);
    assert!(effects.iter().any(|e| matches!(
        e,
        StageEffect::BeginFlightTransition { incoming_slot: Some(1), .. }
    )));
    let ws1 = &eng.workspaces["MON1"];
    assert_eq!(ws1.active_stage, Some(g_a));
    assert_eq!(ws1.sidebar_lru[0], g_b);
    assert_eq!(ws1.sidebar_lru[1], g_active);

    // 2. Shift+Click merges `appB` (slot 0) directly into `active_stage` (`appA + appB`).
    let _ = eng.click_sidebar_slot("MON1", 0, true);
    let active_id = eng.workspaces["MON1"].active_stage.unwrap();
    let active_wins = &eng.workspaces["MON1"].groups[&active_id].windows;
    assert!(active_wins.contains(&1) && active_wins.contains(&2));

    // 3. Minimizing ONE window (2) splits only 2 into its own sidebar group while 1 stays on stage.
    let min_eff = eng.on_minimize_started(2, 1_000);
    assert!(min_eff.iter().any(|e| matches!(
        e,
        StageEffect::CloakWindowGroup { hwnds, .. } if hwnds == &vec![2]
    )));
    assert!(eng.workspaces["MON1"].groups[&active_id].windows == vec![1]);

    // 4. Drag-out > 48 DIP merges slot 0 back into `active_stage`, then lands flight cleanly.
    assert!(eng.drag_sidebar_slot_out("MON1", 0, 20.0).is_empty());
    let drag_out_eff = eng.drag_sidebar_slot_out("MON1", 0, 52.0);
    assert!(drag_out_eff.iter().any(|e| matches!(
        e,
        StageEffect::BeginFlightTransition { incoming_hwnds, .. } if !incoming_hwnds.is_empty()
    )));
    eng.on_flight_landing("MON1", &[], 4_000);

    // 5. 150ms self-mutation echo guard ignores foreground bounce inside 150ms, processes after.
    eng.mark_self_mutation(&[3], 5_000);
    assert!(eng.on_external_foreground(3, 5_120).is_empty());
    assert!(!eng.on_external_foreground(3, 5_200).is_empty());

    // 6. Desktop wallpaper click (<4px) reveals desktop, second click recalls active stage.
    let rev = eng.on_desktop_wallpaper_click("MON1", 2.0);
    assert!(eng.workspaces["MON1"].active_stage.is_none());
    assert!(!rev.is_empty());
    let rec = eng.on_desktop_wallpaper_click("MON1", 1.5);
    assert!(eng.workspaces["MON1"].active_stage.is_some());
    assert!(!rec.is_empty());

    // 7. Dock Alt+Click pulls background `appA` into current active stage.
    let dock_pull = eng.on_dock_app_click("MON1", "appA", true);
    assert!(!dock_pull.is_empty());
    let now_active = eng.workspaces["MON1"].active_stage.unwrap();
    assert!(eng.workspaces["MON1"].groups[&now_active].app_keys.contains(&"appA".to_string()));

    // 8. Drag into 140 DIP snap band restores pre-drag bounds; cross-monitor drag hands off cleanly.
    let hint = MonitorStageLayoutHint {
        device: "MON1".into(),
        work_rect_dip: Rect2D::from_xywh(0.0, 0.0, 1920.0, 1080.0),
        edge: SidebarEdge::Left,
        slot_rects_dip: compute_sidebar_slot_rects(1920.0, 28.0, 1000.0, SidebarEdge::Left, 3),
    };
    eng.on_move_size_started(1, r1);
    let snap_eff = eng.on_move_size_ended(
        1,
        "MON1",
        1.0,
        (60.0, 400.0),
        Rect2D::from_xywh(0.0, 300.0, 900.0, 620.0),
        Some(&hint),
    );
    assert!(snap_eff.iter().any(|e| matches!(
        e,
        StageEffect::RestorePreDragBounds { hwnd: 1, rect_dip } if *rect_dip == r1
    )));

    eng.upsert_window(win_rec(99, "MON2", "other", r1));
    eng.on_move_size_started(1, r1);
    let cross_eff = eng.on_move_size_ended(1, "MON2", 1.25, (2500.0, 300.0), r1, None);
    assert!(cross_eff.iter().any(|e| matches!(
        e,
        StageEffect::RefreshMonitorDpi { hwnd: 1, dpi_scale, .. } if (*dpi_scale - 1.25).abs() < 1e-4
    )));
    let ws2_active = eng.workspaces["MON2"].active_stage.unwrap();
    assert!(eng.workspaces["MON2"].groups[&ws2_active].contains_hwnd(99));
    assert!(eng.workspaces["MON2"].groups[&ws2_active].contains_hwnd(1));
    assert!(eng.is_disjoint_invariant_valid("MON1"));
    assert!(eng.is_disjoint_invariant_valid("MON2"));
}

#[test]
fn sidebar_window_bounds_never_overlap_menubar_dock_or_center_and_hides_when_empty() {
    let mon = Rect2D::from_xywh(0.0, 0.0, 1920.0, 1080.0);
    let menubar_bottom = 28.0;
    let dock_top = 996.0;

    // 1. Empty sidebar -> Hidden.
    let hidden = compute_sidebar_window_bounds_dip(
        mon,
        menubar_bottom,
        dock_top,
        SidebarEdge::Left,
        0,
        false,
    );
    assert_eq!(hidden.mode, SidebarWindowMode::Hidden);
    assert_eq!(hidden.rect_dip.width(), 0.0);

    // 2. 3 groups expanded -> narrow <= 200 DIP strip strictly inside [menubar_bottom, dock_top].
    let expanded = compute_sidebar_window_bounds_dip(
        mon,
        menubar_bottom,
        dock_top,
        SidebarEdge::Left,
        3,
        false,
    );
    assert_eq!(expanded.mode, SidebarWindowMode::Expanded);
    assert!(expanded.rect_dip.width() <= 200.0);
    assert!(expanded.rect_dip.top >= menubar_bottom);
    assert!(expanded.rect_dip.bottom <= dock_top);
    let center_window = Rect2D::from_xywh(240.0, 60.0, 1440.0, 900.0);
    assert!(!expanded.rect_dip.intersects(center_window));

    // 3. Occluded auto-hide -> 14x160 DIP glass wake strip.
    let wake = compute_sidebar_window_bounds_dip(
        mon,
        menubar_bottom,
        dock_top,
        SidebarEdge::Right,
        3,
        true,
    );
    assert_eq!(wake.mode, SidebarWindowMode::WakeStrip);
    assert!((wake.rect_dip.width() - STAGE_SIDEBAR_WAKE_STRIP_WIDTH_DIP).abs() < 1e-4);
    assert!((wake.rect_dip.height() - STAGE_SIDEBAR_WAKE_STRIP_HEIGHT_DIP).abs() < 1e-4);
    assert!((wake.rect_dip.right - 1920.0).abs() < 1e-4);
}

#[test]
fn delayed_260ms_flight_landing_echo_is_blocked_and_stage_sets_stay_disjoint() {
    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    eng.upsert_window(win_rec(101, "MON1", "explorer", Rect2D::from_xywh(300.0, 100.0, 900.0, 600.0)));
    eng.upsert_window(win_rec(102, "MON1", "edge", Rect2D::from_xywh(320.0, 120.0, 900.0, 600.0)));
    eng.upsert_window(win_rec(103, "MON1", "notes", Rect2D::from_xywh(340.0, 140.0, 900.0, 600.0)));

    // Simulate clicking slot 1 (`explorer`, hwnd 101) at t = 0 ms -> flight begins (`450ms` start guard).
    let eff = eng.click_sidebar_slot("MON1", 1, false);
    assert!(eng.workspaces["MON1"].transition_in_progress);
    assert!(eng.is_disjoint_invariant_valid("MON1"));
    assert!(eff.iter().any(|e| matches!(e, StageEffect::BeginFlightTransition { .. })));
    eng.mark_self_mutation_for(&[101, 103], 0, STAGE_FLIGHT_START_GUARD_MS);

    // Mid-flight foreground echo at t = 180ms is ignored cleanly.
    assert!(eng.on_external_foreground(101, 180).is_empty());

    // Simulate ~280ms flight landing -> re-arm 300ms landing echo guard right before SetForegroundWindow.
    eng.on_flight_landing("MON1", &[101], 280);
    assert!(!eng.workspaces["MON1"].transition_in_progress);
    assert!(eng.is_disjoint_invariant_valid("MON1"));

    // Immediate Windows EVENT_SYSTEM_FOREGROUND echo at t = 290ms MUST be swallowed!
    assert!(eng.on_external_foreground(101, 290).is_empty());
    // And even late bounce at t = 540ms (< 280 + 300) is swallowed cleanly without re-cloning.
    assert!(eng.on_external_foreground(101, 540).is_empty());
    assert!(eng.is_disjoint_invariant_valid("MON1"));
}

#[test]
fn col_major_mvp_produces_true_3d_trapezoid_and_anchors_badge_at_card_bottom_left() {
    let slot = Rect2D { left: 16.0, top: 200.0, right: 166.0, bottom: 310.0 };
    let vw = 184.0_f32;
    let vh = 408.0_f32;
    let pose = compute_group_pose(slot, SidebarEdge::Left, 0.0);
    let mvp = build_group_projection_matrix_col_major(pose, vw, vh);

    let project_pt = |x: f32, y: f32, z: f32| -> (f32, f32) {
        let rel = [x - pose.pivot[0], y - pose.pivot[1], z, 1.0];
        let clip = mul_mat4_col_major(mvp, rel);
        let w = clip[3].max(0.15);
        let ndc_x = clip[0] / w;
        let ndc_y = clip[1] / w;
        ((ndc_x + 1.0) * 0.5 * vw, (1.0 - ndc_y) * 0.5 * vh)
    };

    let (tl_x, tl_y) = project_pt(slot.left, slot.top, 0.0);
    let (bl_x, bl_y) = project_pt(slot.left, slot.bottom, 0.0);
    let (tr_x, tr_y) = project_pt(slot.right, slot.top, 0.0);
    let (_br_x, br_y) = project_pt(slot.right, slot.bottom, 0.0);
    let left_h = bl_y - tl_y;
    let right_h = br_y - tr_y;

    assert!(tr_x > tl_x + 100.0);
    assert!(
        right_h < left_h * 0.96,
        "column-major MVP must render a true 3D trapezoid (`right_h={right_h:.2}` vs `left_h={left_h:.2}`)"
    );

    let badges = compute_group_badges_layout(
        &[StageBadgeInput { app_key: "explorer".into(), slice_idx: 0 }],
        slot,
        SidebarEdge::Left,
        0.0,
    );
    assert_eq!(badges.len(), 1);
    let b = badges[0];
    let (bx, by) = project_pt(
        pose.pivot[0] + b.center_rel_pivot[0],
        pose.pivot[1] + b.center_rel_pivot[1],
        b.center_rel_pivot[2],
    );
    assert!(
        (bx - bl_x).abs() <= 12.0 && (by - bl_y).abs() <= 12.0,
        "badge must anchor at card bottom-left ±12px: badge=({bx:.2}, {by:.2}) card_bl=({bl_x:.2}, {bl_y:.2})"
    );
}

#[test]
fn perspective_projection_460_dip_has_prominent_left_right_trapezoid_ratio() {
    let vw = 184.0_f32;
    let vh = 420.0_f32;
    for edge in [SidebarEdge::Left, SidebarEdge::Right] {
        let slot = Rect2D::from_xywh(16.0, 140.0, STAGE_SLOT_INNER_W_DIP, STAGE_SLOT_INNER_H_DIP);
        let pose = compute_group_pose(slot, edge, 0.0);
        let project = |vx: f32, vy: f32| -> f32 {
            let clip = project_explicit_3d_vertex(
                [vx, vy],
                [slot.center_x(), slot.center_y(), 0.0],
                [pose.pivot[0], pose.pivot[1]],
                [pose.group_tx, 0.0],
                pose.group_scale,
                pose.theta_y_rad,
                STAGE_PERSPECTIVE_D_DIP,
                vw,
                vh,
            );
            (1.0 - clip[1] / clip[3]) * 0.5 * vh
        };
        let hw = STAGE_SLOT_INNER_W_DIP * 0.5;
        let hh = STAGE_SLOT_INNER_H_DIP * 0.5;
        let left_h = project(-hw, hh) - project(-hw, -hh);
        let right_h = project(hw, hh) - project(hw, -hh);
        match edge {
            SidebarEdge::Left => assert!(
                left_h / right_h >= 1.065,
                "left edge trapezoid must show strong depth: {left_h:.2} vs {right_h:.2}"
            ),
            SidebarEdge::Right => assert!(
                right_h / left_h >= 1.065,
                "right edge trapezoid must mirror strongly: {right_h:.2} vs {left_h:.2}"
            ),
        }
    }
}

#[test]
fn mode_a_staircase_painters_order_hover_fanout_and_three_badges() {
    let slot = Rect2D::from_xywh(16.0, 120.0, STAGE_SLOT_INNER_W_DIP, STAGE_SLOT_INNER_H_DIP);
    let r = Rect2D::from_xywh(300.0, 100.0, 960.0, 680.0);
    let inputs = vec![
        StageCardInput { hwnd: 1, desktop_rect_dip: r },
        StageCardInput { hwnd: 2, desktop_rect_dip: r },
        StageCardInput { hwnd: 3, desktop_rect_dip: r },
    ];
    let (mode0, cards0) = compute_group_cards_layout(&inputs, slot, SidebarEdge::Left, 0.0);
    let (_, cards1) = compute_group_cards_layout(&inputs, slot, SidebarEdge::Left, 1.0);
    assert_eq!(mode0, StageStackMode::ModeA);
    assert_eq!(cards0.len(), 3);
    assert_eq!([cards0[0].hwnd, cards0[1].hwnd, cards0[2].hwnd], [3, 2, 1]);
    assert!(cards0[0].center_rel_pivot[2] < cards0[1].center_rel_pivot[2]);
    assert!(cards0[1].center_rel_pivot[2] < cards0[2].center_rel_pivot[2]);
    assert!(cards0[0].dim_alpha > cards0[1].dim_alpha && cards0[2].dim_alpha == 0.0);

    // Hover fan-out widens horizontal stagger for back cards.
    assert!(cards1[0].center_rel_pivot[0].abs() > cards0[0].center_rel_pivot[0].abs());

    let badges = compute_group_badges_layout_with_card(
        &[
            StageBadgeInput { app_key: "app1".into(), slice_idx: 0 },
            StageBadgeInput { app_key: "app2".into(), slice_idx: 1 },
            StageBadgeInput { app_key: "app3".into(), slice_idx: 2 },
            StageBadgeInput { app_key: "app2".into(), slice_idx: 1 },
        ],
        slot,
        SidebarEdge::Left,
        0.5,
        cards0.last(),
    );
    assert_eq!(badges.len(), 3);
    assert!(badges.iter().all(|b| b.center_rel_pivot[2] > 0.0));
    assert_eq!(badges[2].badge_rank, 0);
}

#[test]
fn control_center_four_subswitches_drive_engine_and_reveal_immediately() {
    let mut cfg = StageManagerConfig { enabled: true, ..Default::default() };
    let mut eng = StageManagerEngine::new(cfg.clone());
    let r = Rect2D::from_xywh(300.0, 100.0, 900.0, 620.0);
    eng.upsert_window(win_rec(1, "MON1", "pwsh", r));
    eng.upsert_window(win_rec(2, "MON1", "code", r));
    eng.upsert_window(win_rec(3, "MON1", "pwsh", r));

    // Toggle 1: show_recent_apps_sidebar false -> config immediately drives auto-hide state.
    cfg.show_recent_apps_sidebar = false;
    let _ = eng.apply_config_update(cfg.clone(), 100);
    assert!(!eng.config.show_recent_apps_sidebar);
    cfg.show_recent_apps_sidebar = true;
    let _ = eng.apply_config_update(cfg.clone(), 150);
    assert!(eng.config.show_recent_apps_sidebar);

    // Toggle 2: click_wallpaper_to_reveal_desktop false -> no reveal on click; true -> reveals!
    cfg.click_wallpaper_to_reveal_desktop = false;
    eng.apply_config_update(cfg.clone(), 200);
    assert!(eng.on_desktop_wallpaper_click("MON1", 1.0).is_empty());
    cfg.click_wallpaper_to_reveal_desktop = true;
    eng.apply_config_update(cfg.clone(), 250);
    assert!(!eng.on_desktop_wallpaper_click("MON1", 1.0).is_empty());
    assert!(eng.workspaces["MON1"].active_stage.is_none());
    assert!(!eng.on_desktop_wallpaper_click("MON1", 1.0).is_empty());
    assert!(eng.workspaces["MON1"].active_stage.is_some());

    // Toggle 3: group_same_app_windows_together=false keeps new same-app windows separate;
    // re-enabling regroups existing windows of the same app without duplicating hwnds.
    cfg.group_same_app_windows_together = false;
    eng.apply_config_update(cfg.clone(), 300);
    eng.upsert_window(win_rec(4, "MON1", "code", r));
    assert!(eng.workspaces["MON1"].groups.len() >= 3);
    cfg.group_same_app_windows_together = true;
    eng.apply_config_update(cfg, 350);
    let pwsh_groups = eng.workspaces["MON1"]
        .groups
        .values()
        .filter(|g| g.contains_hwnd(1) || g.contains_hwnd(3))
        .count();
    assert_eq!(pwsh_groups, 1);
    assert!(eng.is_disjoint_invariant_valid("MON1"));
}

#[test]
fn last_window_minimize_leaves_desktop_clean_and_sidebar_clicks_recover() {
    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    let r = Rect2D::from_xywh(300.0, 100.0, 900.0, 620.0);
    eng.upsert_window(win_rec(10, "MON1", "bg_app", r));
    eng.upsert_window(win_rec(20, "MON1", "fg_app", r));

    let min_eff = eng.on_minimize_started(20, 1_000);
    assert_eq!(eng.workspaces["MON1"].active_stage, None);
    assert!(min_eff.iter().any(|e| matches!(e, StageEffect::CloakWindowGroup { hwnds, .. } if hwnds == &vec![20])));
    assert!(!min_eff.iter().any(|e| matches!(e, StageEffect::BeginFlightTransition { .. })));

    // Clicking slot 0 cleanly restores even from empty active desktop (`active_stage == None`).
    let restore = eng.click_sidebar_slot("MON1", 0, false);
    assert!(eng.workspaces["MON1"].active_stage.is_some());
    assert!(restore.iter().any(|e| matches!(e, StageEffect::BeginFlightTransition { .. })));
}

#[test]
fn bidirectional_drag_merge_resize_exemption_and_same_stage_cohesion() {
    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    let r = Rect2D::from_xywh(320.0, 120.0, 900.0, 620.0);
    eng.upsert_window(win_rec(1, "MON1", "app1", r));
    eng.upsert_window(win_rec(2, "MON1", "app2", r));
    eng.upsert_window(win_rec(3, "MON1", "app3", r));

    let hint = MonitorStageLayoutHint {
        device: "MON1".into(),
        work_rect_dip: Rect2D::from_xywh(0.0, 0.0, 1920.0, 1080.0),
        edge: SidebarEdge::Left,
        slot_rects_dip: compute_sidebar_slot_rects(1920.0, 28.0, 1000.0, SidebarEdge::Left, 2),
    };
    let slot1_mid = (hint.slot_rects_dip[1].center_x(), hint.slot_rects_dip[1].center_y());

    // Resizing along left edge must NEVER absorb into sidebar!
    eng.on_move_size_started(3, r);
    assert!(
        eng.on_move_size_ended_with_resize_flag(
            3,
            "MON1",
            1.0,
            slot1_mid,
            Rect2D::from_xywh(0.0, 120.0, 1220.0, 620.0),
            Some(&hint),
            true,
        )
        .is_empty()
    );

    // Moving active window 3 into slot 1 merges 3 into slot 1's group and restores bounds.
    eng.on_move_size_started(3, r);
    let snap_in = eng.on_move_size_ended_with_resize_flag(
        3,
        "MON1",
        1.0,
        slot1_mid,
        Rect2D::from_xywh(10.0, 200.0, 900.0, 620.0),
        Some(&hint),
        false,
    );
    assert!(snap_in.iter().any(|e| matches!(e, StageEffect::RestorePreDragBounds { hwnd: 3, .. })));

    // Sidebar drag-out into identical-corner active group nudges overlap & keeps cohesion.
    eng.upsert_window(win_rec(4, "MON1", "app4", r));
    eng.on_flight_landing("MON1", &[4], 1_000);
    let merge_eff = eng.drag_sidebar_slot_out("MON1", 0, 50.0);
    assert!(merge_eff.iter().any(|e| matches!(e, StageEffect::RestorePreDragBounds { .. })));
    eng.on_flight_landing("MON1", &[], 2_000);

    let active_id = eng.workspaces["MON1"].active_stage.unwrap();
    let back_hwnd = eng.workspaces["MON1"].groups[&active_id].windows[0];
    assert!(eng.on_external_foreground(back_hwnd, 5_000).is_empty());
    assert_eq!(eng.workspaces["MON1"].groups[&active_id].frontmost_hwnd(), Some(back_hwnd));

    // Stale transition lock self-heals automatically once >= STAGE_FLIGHT_START_GUARD_MS elapse.
    eng.mark_transition_started("MON1", 6_000);
    assert!(eng.workspaces["MON1"].transition_in_progress);
    let _ = eng.on_external_foreground(back_hwnd, 6_000 + STAGE_FLIGHT_START_GUARD_MS + 50);
    assert!(!eng.workspaces["MON1"].transition_in_progress);
}

#[test]
fn unified_client_pixel_hittest_at_150_dpi_and_corner_badges() {
    let scale = 1.5_f32;
    let slots_px = [(24, 240, 237, 381), (24, 410, 237, 551)];
    // Corner badge overhang below-left of card on Left edge: (-12px left, +10px below).
    assert_eq!(hit_test_sidebar_slot_px(&slots_px, None, 12, 391, SidebarEdge::Left, scale), Some(0));
    // Exact interior & +6px hysteresis when hovered.
    assert_eq!(hit_test_sidebar_slot_px(&slots_px, Some(1), 241, 480, SidebarEdge::Left, scale), Some(1));
    assert_eq!(hit_test_sidebar_slot_px(&slots_px, None, 241, 480, SidebarEdge::Left, scale), None);
}

#[test]
fn six_sidebar_slots_and_five_card_staircase_unlock_plus_wheel_scroll() {
    let mut cfg = StageManagerConfig { enabled: true, ..Default::default() };
    cfg.group_same_app_windows_together = true;
    let mut eng = StageManagerEngine::new(cfg);
    let r = Rect2D::from_xywh(300.0, 80.0, 960.0, 680.0);

    // Group 1 stacked with 5 windows + 4 distinct apps (using explicit same-stage merge).
    eng.upsert_window(win_rec(101, "MON1", "code", r));
    for i in 0..4isize {
        eng.upsert_window(win_rec(102 + i, "MON1", "code", r));
    }
    // Push 6 more single-window apps so sidebar holds 6 visible groups (then 7th triggers wheel scroll).
    for (idx, key) in ["appB", "appC", "appD", "appE", "appF", "appG"].iter().enumerate() {
        eng.upsert_window(win_rec(200 + idx as isize, "MON1", key, r));
    }
    let ws = &eng.workspaces["MON1"];
    assert_eq!(ws.sidebar_lru.len(), 6);
    assert_eq!(ws.visible_sidebar_ids().len(), 6);

    let stack_sid = *ws.sidebar_lru.back().unwrap();
    assert_eq!(ws.groups[&stack_sid].windows.len(), 5);

    // Check 6 visible slot hit boxes inside adaptive sidebar window height (1440p @ 1.5x = 960 DIP).
    let mon = Rect2D::from_xywh(0.0, 0.0, 1706.6667, 960.0);
    let bounds = compute_sidebar_window_bounds_dip(mon, 34.0, 864.0, SidebarEdge::Left, 6, false);
    assert_eq!(bounds.mode, SidebarWindowMode::Expanded);
    assert!(bounds.rect_dip.top >= 42.0 && bounds.rect_dip.bottom <= 856.0);
    let local_slots = compute_sidebar_local_slot_rects(
        bounds.rect_dip.width(),
        bounds.rect_dip.height(),
        SidebarEdge::Left,
        6,
    );
    assert_eq!(local_slots.len(), 6);
    for (i, s) in local_slots.iter().enumerate() {
        assert!((86.0..=100.0).contains(&s.height()), "slot {i} height {}", s.height());
        assert!(s.top >= 0.0 && s.bottom <= bounds.rect_dip.height());
        if i > 0 {
            assert!(s.top > local_slots[i - 1].bottom);
        }
    }

    // Check 5-card staircase poses inside slot 0.
    let card_inputs: Vec<StageCardInput> = (0..5)
        .map(|i| StageCardInput { hwnd: 101 + i, desktop_rect_dip: r })
        .collect();
    let (_, poses) = compute_group_cards_layout(&card_inputs, local_slots[0], SidebarEdge::Left, 0.0);
    assert_eq!(poses.len(), 5);
    assert_eq!(poses[0].card_index, 4);
    assert_eq!(poses[4].card_index, 0);

    // Pushing 8th group yields overflow + wheel scroll without losing groups.
    eng.upsert_window(win_rec(300, "MON1", "appH", r));
    let ws_mut = eng.workspaces.get_mut("MON1").unwrap();
    assert_eq!(ws_mut.sidebar_lru.len(), 7);
    assert_eq!(ws_mut.sidebar_overflow_count(), 1);
    assert!(ws_mut.scroll_sidebar(1));
    assert_eq!(ws_mut.scroll_offset, 1);
    assert_eq!(ws_mut.visible_sidebar_ids().len(), 6);
}

#[test]
fn clicking_dead_ghost_group_removes_slot_without_hiding_active_stage() {
    let mut eng = StageManagerEngine::new(StageManagerConfig { enabled: true, ..Default::default() });
    let r = Rect2D::from_xywh(300.0, 100.0, 900.0, 620.0);
    eng.upsert_window(win_rec(10, "MON1", "dead_bg", r));
    eng.upsert_window(win_rec(20, "MON1", "live_active", r));

    let active_sid = eng.workspaces["MON1"].active_stage.unwrap();
    // Simulate HWND 10 having died silently (!IsWindow / ABA mismatch).
    let (dead, eff) = eng.activate_stage_on_monitor_checked("MON1", 0, false, |hwnd, _pid| hwnd != 10);
    assert_eq!(dead, vec![10]);
    assert!(eff.is_empty(), "must abort switch cleanly and never hide active stage 20");
    assert_eq!(eng.workspaces["MON1"].active_stage, Some(active_sid));
    assert!(eng.workspaces["MON1"].sidebar_lru.is_empty());
    assert!(!eng.is_tracked(10));
}

#[test]
fn physical_swapchain_size_and_flight_pixel_snap_at_150_dpi() {
    assert_eq!(compute_physical_swapchain_size(1706.6667, 960.0, 1.5), (2560, 1440));
    let slot = Rect2D::from_xywh(16.0, 140.0, 150.0, 120.0);
    let desk = Rect2D::from_xywh(200.3, 60.7, 1280.4, 820.2);
    let cards = vec![StageCardInput { hwnd: 1, desktop_rect_dip: desk }];
    let (_, laid) = compute_group_cards_layout(&cards, slot, SidebarEdge::Left, 0.0);
    let ep = WindowFlightEndpoints {
        hwnd: 1,
        card_index: 0,
        edge: SidebarEdge::Left,
        side_pose: compute_group_pose(slot, SidebarEdge::Left, 0.0),
        side_card: laid[0],
        desk_rect_dip: desk,
    };
    let mid = evaluate_flight_frame_physical(&ep, 0.5, true, 1.5);
    assert!(!mid.snapped_integer_pixels);
    let land = evaluate_flight_frame_physical(&ep, 0.99, true, 1.5);
    assert!(land.snapped_integer_pixels);
    assert_eq!(land.pose.theta_y_rad, 0.0);
    assert_eq!(land.card_center_px[0].fract(), 0.0);
    assert_eq!(land.card_center_px[1].fract(), 0.0);
    assert_eq!(land.width_px.fract(), 0.0);
    assert_eq!(land.height_px.fract(), 0.0);
}

#[test]
fn spring_target_deadzone_prevents_subpixel_idle_spin() {
    let mut sp = Spring1D::slot_y(124.0);
    assert!(sp.is_settled());
    for i in 0..100 {
        let jitter = 124.0 + ((i % 5) as f32 - 2.0) * 0.004;
        assert!(
            !sp.set_target_with_deadzone(jitter, STAGE_SPRING_TARGET_DEADZONE_PX),
            "sub-0.05px jitter must not wake settled spring"
        );
        assert_eq!(sp.target, 124.0);
        assert!(sp.is_settled());
        assert!(!sp.tick(1.0 / 60.0, false));
    }
    assert!(sp.set_target_with_deadzone(124.0 + 12.0, STAGE_SPRING_TARGET_DEADZONE_PX));
    assert!(!sp.is_settled());
    assert!(sp.tick(1.0 / 60.0, false));
}

#[test]
fn config_defaults_to_strip_apple_and_decodes_legacy_json() {
    let def = StageManagerConfig::default();
    assert_eq!(def.anim_mode, StageAnimMode::Strip);
    assert_eq!(def.spring_preset, StageSpringPreset::Apple);
    assert!(def.show_recent_apps_sidebar);
    assert_eq!(StageSpringPreset::Apple.stiffness_and_zeta(), (400.0, 0.90));
    assert_eq!(StageSpringPreset::Bouncy.stiffness_and_zeta(), (480.0, 0.54));
    assert_eq!(StageSpringPreset::Smooth.stiffness_and_zeta(), (190.0, 1.04));

    let legacy_json = r#"{"enabled":true,"show_recent_apps_sidebar":false}"#;
    let parsed: StageManagerConfig = serde_json::from_str(legacy_json).expect("legacy json");
    assert!(parsed.enabled);
    assert!(!parsed.show_recent_apps_sidebar);
    assert_eq!(parsed.anim_mode, StageAnimMode::Strip);
    assert_eq!(parsed.spring_preset, StageSpringPreset::Apple);
}

#[test]
fn solve_stage_fan_group_supports_three_modes_mirroring_and_1to1_icon_separation() {
    let inputs = vec![
        StageFanCardInput {
            hwnd: 1,
            app_key: "notes".into(),
            slice_idx: 0,
            desktop_rect_dip: Rect2D::from_xywh(100.0, 80.0, 900.0, 600.0),
            pick_t: 0.0,
            drop_dx: 0.0,
            drop_dy: 0.0,
            drop_scale: 0.0,
        },
        StageFanCardInput {
            hwnd: 2,
            app_key: "notes".into(),
            slice_idx: 0,
            desktop_rect_dip: Rect2D::from_xywh(140.0, 100.0, 900.0, 600.0),
            pick_t: 0.0,
            drop_dx: 0.0,
            drop_dy: 0.0,
            drop_scale: 0.0,
        },
        StageFanCardInput {
            hwnd: 3,
            app_key: "code".into(),
            slice_idx: 1,
            desktop_rect_dip: Rect2D::from_xywh(180.0, 120.0, 900.0, 600.0),
            pick_t: 1.0,
            drop_dx: 0.0,
            drop_dy: 0.0,
            drop_scale: 0.0,
        },
    ];
    let slot = Rect2D::from_xywh(16.0, 200.0, 150.0, 110.0);

    // Native collapses duplicate same-app icons and stays stacked.
    let native = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: 192.0,
            slot_rect: slot,
            edge: SidebarEdge::Left,
            anim_mode: StageAnimMode::Native,
            hover_t: 1.0,
            fan_t: 1.0,
            mag_t: 0.0,
            is_hovered: true,
            hovered_hwnd: None,
        },
    );
    assert!(!native.is_fan_active);
    assert_eq!(native.cards[0].icon.opacity, 0.0);
    assert_eq!(native.cards[1].icon.opacity, 1.0);
    assert_eq!(native.cards[2].icon.opacity, 1.0);

    // Strip Left vs Right mirror symmetry + 1:1 icon appearance on all cards + magnetic white rim lift.
    let strip_left = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: 720.0,
            slot_rect: slot,
            edge: SidebarEdge::Left,
            anim_mode: StageAnimMode::Strip,
            hover_t: 1.0,
            fan_t: 1.0,
            mag_t: 1.0,
            is_hovered: true,
            hovered_hwnd: Some(3),
        },
    );
    let strip_right = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: 720.0,
            slot_rect: slot,
            edge: SidebarEdge::Right,
            anim_mode: StageAnimMode::Strip,
            hover_t: 1.0,
            fan_t: 1.0,
            mag_t: 1.0,
            is_hovered: true,
            hovered_hwnd: Some(3),
        },
    );
    assert!(strip_left.is_fan_active && strip_right.is_fan_active);
    assert!(strip_left.cards.iter().all(|c| c.icon.opacity > 0.99));
    assert!(strip_left.cards[2].border_alpha > 0.65);
    assert!(strip_left.cards[0].side_hit_rect.center_x() < strip_left.cards[2].side_hit_rect.center_x());
    assert!(strip_right.cards[0].side_hit_rect.center_x() > strip_right.cards[2].side_hit_rect.center_x());
    assert!((strip_left.cards[1].pose.theta_y_rad + strip_right.cards[1].pose.theta_y_rad).abs() < 1e-4);

    // Arc staggered Y + expanded hit-test selection.
    let arc = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: 720.0,
            slot_rect: slot,
            edge: SidebarEdge::Left,
            anim_mode: StageAnimMode::Arc,
            hover_t: 1.0,
            fan_t: 1.0,
            mag_t: 0.0,
            is_hovered: true,
            hovered_hwnd: Some(2),
        },
    );
    assert!(arc.cards[0].side_hit_rect.center_y() < arc.cards[2].side_hit_rect.center_y());
    assert!(arc.expanded_hit_box.contains(
        arc.cards[2].side_hit_rect.center_x(),
        arc.cards[2].side_hit_rect.center_y(),
    ));
}

#[test]
fn single_window_extract_remembers_origin_and_rejoins_on_switch_and_minimize() {
    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: false,
        ..Default::default()
    });
    let r = Rect2D::from_xywh(180.0, 80.0, 960.0, 640.0);
    eng.upsert_window(win_rec(1, "MON1", "a", r));
    eng.upsert_window(win_rec(2, "MON1", "b", r));
    eng.upsert_window(win_rec(3, "MON1", "c", r));
    eng.upsert_window(win_rec(4, "MON1", "d", r));
    let _ = eng.click_sidebar_slot("MON1", 0, true); // merge -> multi-window active stage
    let _ = eng.click_sidebar_slot("MON1", 0, false); // swap into sidebar as multi-window group

    let multi_slot = eng.workspaces["MON1"]
        .visible_sidebar_ids()
        .iter()
        .position(|sid| eng.workspaces["MON1"].groups[sid].windows.len() > 1)
        .expect("multi-window group in sidebar");
    let src_sid = eng.workspaces["MON1"].visible_sidebar_ids()[multi_slot];
    let target_h = eng.workspaces["MON1"].groups[&src_sid].windows[0];

    let (_, eff_ext) = eng.activate_single_window_from_stage_checked("MON1", multi_slot, target_h, false, |_, _| true);
    assert!(eff_ext.iter().any(|e| matches!(e, StageEffect::BeginFlightTransition { incoming_hwnds, .. } if incoming_hwnds == &vec![target_h])));
    assert_eq!(eng.windows[&target_h].origin_stage_id, Some(src_sid));
    assert!(eng.workspaces["MON1"].groups.contains_key(&src_sid));

    // Clicking another sidebar group returns single-extracted window automatically back to `src_sid`.
    let other_slot = eng.workspaces["MON1"]
        .visible_sidebar_ids()
        .iter()
        .position(|&sid| sid != src_sid)
        .expect("other group exists");
    let _ = eng.activate_stage_on_monitor_checked("MON1", other_slot, false, |_, _| true);
    assert!(eng.workspaces["MON1"].groups[&src_sid].contains_hwnd(target_h));
    assert!(eng.is_disjoint_invariant_valid("MON1"));

    // Split single child window to gap & drag back merge.
    let split_slot = eng.workspaces["MON1"]
        .visible_sidebar_ids()
        .iter()
        .position(|&sid| sid == src_sid)
        .expect("src_sid in sidebar");
    eng.split_sidebar_window_to_gap("MON1", split_slot, target_h, 0);
    assert!(eng.is_disjoint_invariant_valid("MON1"));
    eng.reorder_sidebar_slot_to_gap("MON1", 0, 2);
    assert!(eng.is_disjoint_invariant_valid("MON1"));
}

#[test]
fn incoming_flight_spring_presets_overshoot_and_preserve_bounce_until_settled() {
    let run_peak_and_final = |preset: StageSpringPreset, is_single: bool| -> (f32, f32) {
        let mut s = Spring1D::flight_for_preset(0.0, 0, true, is_single, preset);
        s.set_target(1.0);
        let mut peak = s.value;
        for _ in 0..180 {
            let _ = s.tick(1.0 / 60.0, false);
            peak = peak.max(s.value);
        }
        (peak, s.value)
    };

    let (apple_group_peak, apple_group_end) = run_peak_and_final(StageSpringPreset::Apple, false);
    let (apple_single_peak, apple_single_end) = run_peak_and_final(StageSpringPreset::Apple, true);
    let (bouncy_peak, bouncy_end) = run_peak_and_final(StageSpringPreset::Bouncy, true);
    let (smooth_peak, smooth_end) = run_peak_and_final(StageSpringPreset::Smooth, true);

    assert!(apple_group_peak > 1.09 && (apple_group_end - 1.0).abs() < 0.01);
    assert!(apple_single_peak > 1.10 && (apple_single_end - 1.0).abs() < 0.01);
    assert!(bouncy_peak > 1.18 && (bouncy_end - 1.0).abs() < 0.01);
    assert!(smooth_peak <= 1.001 && (smooth_end - 1.0).abs() < 0.01);

    let desk = Rect2D::from_xywh(300.0, 100.0, 1000.0, 700.0);
    let slot = Rect2D::from_xywh(16.0, 200.0, STAGE_SLOT_INNER_W_DIP, STAGE_SLOT_INNER_H_DIP);
    let pose = compute_group_pose(slot, SidebarEdge::Left, 0.0);
    let (_, cards) = compute_group_cards_layout(
        &[StageCardInput { hwnd: 1, desktop_rect_dip: desk }],
        slot,
        SidebarEdge::Left,
        0.0,
    );
    let endpoints = WindowFlightEndpoints {
        hwnd: 1,
        card_index: 0,
        edge: SidebarEdge::Left,
        side_pose: pose,
        side_card: cards[0],
        desk_rect_dip: desk,
    };

    // High-velocity overshoot near peak must NOT prematurely snap to desktop pixels.
    let mid_bounce = evaluate_flight_frame_physical_with_motion(
        &endpoints,
        1.08,
        2.0,
        true,
        1.5,
        1.0,
        false,
    );
    assert!(!mid_bounce.snapped_integer_pixels);
    assert!(mid_bounce.width_px > 1500.0);
    assert!(mid_bounce.height_px > 1050.0);
    assert!(mid_bounce.card_center_px[0] > desk.center_x() * 1.5);
    assert!(
        mid_bounce.pose.theta_y_rad * pose.theta_y_rad < 0.0,
        "incoming overshoot should produce subtle opposing rotation follow-through"
    );

    // Settled near 1.0 with low velocity snaps crisply to exact physical desktop pixels.
    let settled = evaluate_flight_frame_physical_with_motion(
        &endpoints,
        0.999,
        0.01,
        true,
        1.5,
        1.0,
        false,
    );
    assert!(settled.snapped_integer_pixels);
    assert_eq!(settled.width_px, 1500.0);
    assert_eq!(settled.height_px, 1050.0);
}

#[test]
fn portrait_sidebar_card_anchors_collapsed_badge_to_actual_card_corner() {
    let inputs = vec![StageFanCardInput {
        hwnd: 0xAA,
        app_key: "antigravity".into(),
        slice_idx: 2,
        desktop_rect_dip: Rect2D::from_xywh(400.0, 80.0, 500.0, 1000.0),
        pick_t: 0.0,
        drop_dx: 0.0,
        drop_dy: 0.0,
        drop_scale: 0.0,
    }];
    let slot = Rect2D::from_xywh(16.0, 200.0, 150.0, 110.0);

    let solved_left = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: 192.0,
            slot_rect: slot,
            edge: SidebarEdge::Left,
            anim_mode: StageAnimMode::Arc,
            hover_t: 0.0,
            fan_t: 0.0,
            mag_t: 0.0,
            is_hovered: false,
            hovered_hwnd: None,
        },
    );
    let c_left = &solved_left.cards[0];
    let badge_x_left = c_left.icon.pose.pivot[0] + c_left.icon.center_rel_pivot[0];
    assert!(
        (badge_x_left - c_left.side_hit_rect.left).abs() <= 6.0,
        "portrait badge on left edge must hug card corner ({badge_x_left:.2} vs card left {:.2})",
        c_left.side_hit_rect.left
    );

    let solved_right = solve_stage_fan_group(
        &inputs,
        StageFanGroupParams {
            view_w_dip: 192.0,
            slot_rect: slot,
            edge: SidebarEdge::Right,
            anim_mode: StageAnimMode::Arc,
            hover_t: 0.0,
            fan_t: 0.0,
            mag_t: 0.0,
            is_hovered: false,
            hovered_hwnd: None,
        },
    );
    let c_right = &solved_right.cards[0];
    let badge_x_right = c_right.icon.pose.pivot[0] + c_right.icon.center_rel_pivot[0];
    assert!(
        (badge_x_right - c_right.side_hit_rect.right).abs() <= 6.0,
        "portrait badge on right edge must hug card corner ({badge_x_right:.2} vs card right {:.2})",
        c_right.side_hit_rect.right
    );
}

#[test]
fn minimizeend_upsert_preserves_origin_stage_popups_and_normal_desktop_rect() {
    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: false,
        ..Default::default()
    });
    let normal_rect = Rect2D::from_xywh(220.0, 90.0, 1080.0, 720.0);
    eng.upsert_window(win_rec(10, "MON1", "chrome", normal_rect));
    eng.upsert_window(win_rec(20, "MON1", "edge", normal_rect));
    let _ = eng.click_sidebar_slot("MON1", 0, true); // merge [10, 20]
    eng.upsert_window(win_rec(30, "MON1", "notes", normal_rect)); // stash [10, 20] into sidebar slot 0

    let src_sid = eng.workspaces["MON1"].visible_sidebar_ids()[0];
    let (_, _) =
        eng.activate_single_window_from_stage_checked("MON1", 0, 10, false, |_, _| true);
    assert_eq!(eng.windows[&10].origin_stage_id, Some(src_sid));

    eng.windows.get_mut(&10).unwrap().owned_popups.push(0xBEEF);
    let pre_drag = Rect2D::from_xywh(240.0, 100.0, 900.0, 600.0);
    eng.on_move_size_started(10, pre_drag);

    // Simulate Win32 `EVENT_SYSTEM_MINIMIZEEND` (`BusEvent::WinShow`) re-probing window 10 with fresh metadata.
    let _ = eng.upsert_window(win_rec(10, "MON1", "chrome", normal_rect));
    assert_eq!(
        eng.windows[&10].origin_stage_id,
        Some(src_sid),
        "MINIMIZEEND upsert must preserve single-extracted origin_stage_id"
    );
    assert_eq!(eng.windows[&10].owned_popups, vec![0xBEEF]);
    assert_eq!(eng.windows[&10].pre_drag_rect_dip, Some(pre_drag));

    // Minimized re-probe must not clobber normal `desktop_rect_dip` with iconic sentinel bounds.
    let mut min_rec = win_rec(10, "MON1", "chrome", Rect2D::from_xywh(-32000.0, -32000.0, 160.0, 28.0));
    min_rec.is_minimized = true;
    let _ = eng.upsert_window(min_rec);
    assert_eq!(eng.windows[&10].desktop_rect_dip, normal_rect);
    eng.windows.get_mut(&10).unwrap().is_minimized = false;

    // Switching active stage reunites `10` back into `src_sid` and clears `origin_stage_id` (no self-reference).
    let notes_slot = eng.workspaces["MON1"]
        .visible_sidebar_ids()
        .iter()
        .position(|&sid| sid != src_sid)
        .expect("notes group in sidebar");
    let _ = eng.activate_stage_on_monitor_checked("MON1", notes_slot, false, |_, _| true);
    assert!(eng.workspaces["MON1"].groups[&src_sid].contains_hwnd(10));
    assert_eq!(eng.windows[&10].origin_stage_id, None);
    assert!(eng.is_disjoint_invariant_valid("MON1"));
}

#[test]
fn empty_desktop_upsert_and_config_toggle_coalesce_same_app_background_groups() {
    let r = Rect2D::from_xywh(160.0, 80.0, 960.0, 640.0);
    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: true,
        ..Default::default()
    });
    eng.upsert_window(win_rec(1, "MON1", "chrome", r));
    eng.upsert_window(win_rec(2, "MON1", "chrome", r));
    // Reveal desktop (`active_stage == None`, `[1, 2]` stashed in background sidebar).
    let _ = eng.on_desktop_wallpaper_click("MON1", 0.0);
    assert_eq!(eng.workspaces["MON1"].active_stage, None);

    // Opening a 3rd window of the same app while desktop is empty must pull & coalesce `[1, 2, 3]`!
    let _ = eng.upsert_window(win_rec(3, "MON1", "chrome", r));
    let active_sid = eng.workspaces["MON1"].active_stage.expect("active stage");
    assert_eq!(eng.workspaces["MON1"].groups[&active_sid].windows, vec![1, 2, 3]);
    assert!(eng.workspaces["MON1"].visible_sidebar_ids().is_empty());
    assert!(eng.is_disjoint_invariant_valid("MON1"));

    // Now test toggling `group_same_app_windows_together: false -> true` coalescing background duplicates.
    let mut eng2 = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: false,
        ..Default::default()
    });
    eng2.upsert_window(win_rec(101, "MON1", "code", r));
    eng2.upsert_window(win_rec(102, "MON1", "code", r));
    eng2.upsert_window(win_rec(103, "MON1", "code", r));
    eng2.upsert_window(win_rec(200, "MON1", "terminal", r));
    assert_eq!(eng2.workspaces["MON1"].visible_sidebar_ids().len(), 3);

    let mut next_cfg = eng2.config.clone();
    next_cfg.group_same_app_windows_together = true;
    let _ = eng2.apply_config_update(next_cfg, 500);
    let vis = eng2.workspaces["MON1"].visible_sidebar_ids();
    assert_eq!(vis.len(), 1, "three separate background code groups must coalesce into one");
    assert_eq!(eng2.workspaces["MON1"].groups[&vis[0]].windows, vec![101, 102, 103]);
    assert!(eng2.is_disjoint_invariant_valid("MON1"));
}

#[test]
fn dock_click_alt_pulls_remaining_background_windows_and_promotes_mixed_stage_app() {
    let r = Rect2D::from_xywh(180.0, 90.0, 920.0, 620.0);
    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: false,
        ..Default::default()
    });
    eng.upsert_window(win_rec(1, "MON1", "code", r));
    eng.upsert_window(win_rec(3, "MON1", "code", r));
    eng.upsert_window(win_rec(2, "MON1", "notes", r));
    // Merge `code(1)` into active stage with `notes(2)`, then click `notes(2)` foreground so `notes(2)` is frontmost (`[1, 2]`).
    let slot_code1 = eng.workspaces["MON1"]
        .visible_sidebar_ids()
        .iter()
        .position(|sid| eng.workspaces["MON1"].groups[sid].contains_hwnd(1))
        .unwrap();
    let _ = eng.click_sidebar_slot("MON1", slot_code1, true);
    eng.on_flight_landing("MON1", &[1], 50);
    let _ = eng.on_external_foreground(2, 100);
    let aid = eng.workspaces["MON1"].active_stage.unwrap();
    assert_eq!(eng.workspaces["MON1"].groups[&aid].windows, vec![1, 2]);

    // Normal Dock click on `code` promotes `code(1)` to frontmost within the mixed active stage.
    let eff_promote = eng.on_dock_app_click("MON1", "code", false);
    assert_eq!(eng.workspaces["MON1"].groups[&aid].windows, vec![2, 1]);
    assert!(eff_promote.iter().any(|e| matches!(
        e,
        StageEffect::ShowWindowGroup { focus_hwnd: Some(1), .. }
    )));

    // `Alt+Click` on `code` pulls remaining background `code(3)` into active stage even though `code(1)` is already active!
    let eff_pull = eng.on_dock_app_click("MON1", "code", true);
    assert!(eng.workspaces["MON1"].groups[&aid].contains_hwnd(3));
    assert!(eff_pull.iter().any(|e| matches!(
        e,
        StageEffect::BeginFlightTransition { incoming_hwnds, .. } if incoming_hwnds == &vec![3]
    )));
    assert!(eng.is_disjoint_invariant_valid("MON1"));
}

#[test]
fn transition_guard_self_heals_zero_timestamp_and_cross_monitor_uncloaks_sidebar_window() {
    let r = Rect2D::from_xywh(200.0, 100.0, 900.0, 600.0);
    let mut eng = StageManagerEngine::new(StageManagerConfig {
        enabled: true,
        group_same_app_windows_together: false,
        ..Default::default()
    });
    eng.upsert_window(win_rec(1, "MON1", "a", r));
    eng.upsert_window(win_rec(2, "MON1", "b", r));

    // Simulate legacy stuck `transition_in_progress = true` with `transition_started_ms = 0`.
    {
        let ws = eng.workspaces.get_mut("MON1").unwrap();
        ws.transition_in_progress = true;
        ws.transition_started_ms = 0;
    }
    let blocked = eng.on_external_foreground(1, 1_000);
    assert!(blocked.is_empty(), "first call stamps start time while guarding active transition");
    assert_eq!(eng.workspaces["MON1"].transition_started_ms, 1_000);

    let healed = eng.on_external_foreground(1, 1_000 + STAGE_FLIGHT_START_GUARD_MS + 10);
    assert!(!healed.is_empty(), "expired transition guard must self-heal and activate window 1");

    // Finish landing so transition guard clears, leaving window 2 cloaked in MON1's background sidebar.
    eng.on_flight_landing("MON1", &[1], 2_500);

    // Invalid `single_hwnd` in manual sidebar split/merge must be rejected safely.
    eng.split_sidebar_window_to_gap("MON1", 0, 9999, 0);
    assert_eq!(eng.workspaces["MON1"].visible_sidebar_ids().len(), 1);

    // Migrating cloaked sidebar window `2` to empty `MON2` must emit `ShowWindowGroup` so it uncloaks!
    let mig_eff = eng.move_window_across_monitors(2, "MON1", "MON2", 1.25);
    assert!(mig_eff.iter().any(|e| matches!(
        e,
        StageEffect::ShowWindowGroup { monitor, hwnds, focus_hwnd: Some(2) }
            if monitor == "MON2" && hwnds == &vec![2]
    )));
    assert!(eng.is_disjoint_invariant_valid("MON1"));
    assert!(eng.is_disjoint_invariant_valid("MON2"));
}
