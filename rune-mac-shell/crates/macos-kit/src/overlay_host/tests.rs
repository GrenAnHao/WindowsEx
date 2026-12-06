use super::*;
use rune::{Anim, Effect, El, Vec2, el};

#[test]
fn focus_manager_transfers_cycles_and_blurs_uniquely() {
    let mut fm = FocusManager::new();
    let order = ["dlg-a::filename", "dlg-a::tags", "dlg-b::filename"];
    assert!(fm.focus("dlg-a::filename"));
    assert!(fm.is_focused("dlg-a::filename"));
    assert!(!fm.is_focused("dlg-a::tags"));

    fm.focus_cycle(&order, false);
    assert!(fm.is_focused("dlg-a::tags"));
    fm.focus_cycle(&order, true);
    assert!(fm.is_focused("dlg-a::filename"));
    assert!(fm.blur());
    assert_eq!(fm.focused(), None);
}

#[test]
fn anchor_registry_dedups_subquarter_point_jitter() {
    let mut reg = AnchorRegistry::new();
    assert!(reg.record("btn", [100.0, 50.0, 80.0, 24.0]));
    assert!(!reg.record("btn", [100.1, 50.1, 80.0, 24.0]));
    assert!(reg.record("btn", [104.0, 50.0, 80.0, 24.0]));
    let r = reg.get("btn").expect("anchor stored");
    assert_eq!((r.center_x(), r.bottom()), (144.0, 74.0));
}

#[test]
fn menu_instance_submenu_dwell_140ms_and_safe_triangle() {
    let mut menu = MenuInstanceState::new("top-menu", false).with_checked("show-glass");
    assert!(menu.is_checked("show-glass"));
    menu.on_hover_submenu_parent("export-spec", 1.000);
    let (poll1, _) = menu.poll(1.100);
    assert!(poll1);
    assert_eq!(menu.open_submenu_id, None);

    // At 140 ms dwell -> cascading submenu auto-opens.
    let (_, _) = menu.poll(1.145);
    assert_eq!(menu.open_submenu_id.as_deref(), Some("export-spec"));

    // Safe triangle holds submenu open when moving diagonally toward submenu within 180 ms.
    menu.arm_safe_triangle([200.0, 100.0], [215.0, 90.0, 160.0, 100.0], 1.150);
    menu.on_hover_sibling(Some([208.0, 110.0]), 1.250);
    assert_eq!(menu.open_submenu_id.as_deref(), Some("export-spec"));

    // Past 180 ms window -> sibling hover closes submenu cleanly.
    menu.on_hover_sibling(Some([180.0, 150.0]), 1.400);
    assert_eq!(menu.open_submenu_id, None);
}

#[test]
fn save_dialog_instances_are_strictly_isolated() {
    let mut fm = FocusManager::new();
    let mut modal = SaveDialogInstanceState::new("modal-save", "Tahoe-27.tokens.json", "Tahoe");
    let mut inline = SaveDialogInstanceState::new("inline-save", "Palette.json", "Glass");

    fm.focus(modal.filename_id());
    modal.sync_focus(&fm);
    inline.sync_focus(&fm);
    assert!(modal.filename.focused);
    assert!(!modal.tags.focused);
    assert!(!inline.filename.focused);

    modal.toggle_popup(SaveDialogPopupKind::FileFormat);
    assert_eq!(modal.open_popup, Some(SaveDialogPopupKind::FileFormat));
    assert_eq!(inline.open_popup, None);
}

#[test]
fn frame0_overlay_choreography_and_dual_plane_host_have_zero_transparent_ghosts() {
    use rune::{Cx, Env, Runtime};

    let (menu_tr, menu_enter, _menu_exit) = menu_overlay_transition(false);
    assert_eq!(menu_tr.insertion, Effect::IDENTITY);
    assert_eq!(menu_tr.removal.opacity, 0.0);
    assert_eq!(menu_enter, Anim::INSTANT);

    let (panel_tr, _panel_enter, _panel_exit) =
        panel_overlay_transition(Vec2::new(0.5, 0.0), false);
    assert!((panel_tr.insertion.opacity - OVERLAY_PANEL_ENTER_ALPHA).abs() < 1e-6);
    assert!((panel_tr.insertion.scale - OVERLAY_PANEL_ENTER_SCALE).abs() < 1e-6);
    assert_eq!(panel_tr.insertion.anchor, Vec2::new(0.5, 0.0));

    let (panel_rm, _, _) = panel_overlay_transition(Vec2::new(0.5, 0.5), true);
    assert!((panel_rm.insertion.opacity - OVERLAY_PANEL_ENTER_ALPHA).abs() < 1e-6);
    assert!((panel_rm.insertion.scale - 1.0).abs() < 1e-6);

    let (sheet_tr, _, _) = sheet_overlay_transition(false);
    assert!((sheet_tr.insertion.opacity - OVERLAY_PANEL_ENTER_ALPHA).abs() < 1e-6);
    assert!((sheet_tr.insertion.offset.y - SHEET_SLIDE_OFFSET_Y_DIP).abs() < 1e-6);

    // Verify that mounting DualPlaneOverlayHost AFTER Frame 0 via an animated click commit
    // mounts all plane containers at full `1.0` opacity on the exact Frame 0 of opening.
    fn view(open_mode: &u8, _: &mut Cx<u8>) -> El {
        let mut host = DualPlaneOverlayHost::new(46.0);
        if *open_mode == 1 {
            let (tr, enter, exit) = menu_overlay_transition(false);
            host.push_topmost(
                el().key("probe-menu")
                    .size(180.0, 120.0)
                    .instant_changes()
                    .transition(tr)
                    .transition_motion(enter, exit),
            );
        } else if *open_mode == 2 {
            let (tr, enter, exit) = panel_overlay_transition(Vec2::new(0.5, 0.5), false);
            host.push_dialog_modal(
                el().key("probe-panel")
                    .size(260.0, 180.0)
                    .instant_changes()
                    .transition(tr)
                    .transition_motion(enter, exit),
            );
        }
        el().w_full()
            .h_full()
            .child(
                el().key("trig-btn")
                    .size(80.0, 28.0)
                    .on_press(|s: &mut u8| {
                        *s = if *s == 0 { 1 } else { 2 };
                    }),
            )
            .children(host.build_layers())
    }

    let mut rt = Runtime::new(0u8, view, (640.0, 480.0), Env::new(true, 1.0));
    rt.frame(0.0);
    // Trigger menu on an animated user click commit -> Frame 0 MUST be 1.0 opacity!
    rt.pointer_down(20.0, 14.0);
    rt.pointer_up(20.0, 14.0);
    rt.frame(1.0 / 60.0);
    let (_, host_op) = rt
        .presented("macos-overlay-topmost-floating")
        .expect("topmost host");
    let (_, menu_op) = rt.presented("probe-menu").expect("probe menu");
    assert!(
        host_op >= 0.999,
        "DualPlaneOverlayHost must mount at 1.0 opacity on Frame 0, got {host_op}"
    );
    assert!(
        menu_op >= 0.999,
        "MacMenu must materialize at 1.0 opacity on Frame 0, got {menu_op}"
    );

    // Trigger dialog panel -> Frame 0 MUST be locked at 1.0 opacity (zero unblurred bleed / ghost!).
    rt.pointer_down(20.0, 14.0);
    rt.pointer_up(20.0, 14.0);
    rt.frame(2.0 / 60.0);
    let (_, dlg_host_op) = rt
        .presented("macos-overlay-dialog-modal")
        .expect("dialog host");
    let (_, panel_op) = rt.presented("probe-panel").expect("probe panel");
    assert!(
        dlg_host_op >= 0.999,
        "DialogModalLayer must mount at 1.0 opacity on Frame 0, got {dlg_host_op}"
    );
    assert!(
        panel_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
        "Panel overlay must materialize at 1.0 opacity on Frame 0, got {panel_op}"
    );
}

#[test]
fn notification_lane_and_system_hud_slot_isolate_ids_anchors_and_concurrent_lifecycle() {
    let (win_w, win_h, tb_h) = (1440.0, 900.0, 44.0);
    let mut notif_lane = NotificationLane::<&'static str>::new();
    let mut hud_slot = SystemHudSlot::<&'static str>::new();

    // 1. Trigger Notification first -> locked strictly to top-right.
    let n1 = notif_lane.push("n1", win_w, win_h, tb_h, 344.0, 72.0, Some(5.0), false);
    let n1_inst = notif_lane.get(n1).expect("n1 present");
    assert_eq!(n1_inst.anchor_mode, OverlayAnchorMode::TopRightNotification);
    assert_eq!(n1_inst.phase, OverlayLifecyclePhase::Entering);
    assert!(
        (n1_inst.frozen_rect.x - (win_w - 344.0 - 16.0)).abs() < 1e-4,
        "Notification x must equal window_w - banner_w - 16.0: {:?}",
        n1_inst.frozen_rect
    );
    assert!(
        (n1_inst.frozen_rect.y - (tb_h + 12.0)).abs() < 1e-4,
        "Notification y must equal titlebar_h + 12.0: {:?}",
        n1_inst.frozen_rect
    );
    // Frame-0 opacity locked at 1.0 while sliding horizontally from top-right.
    assert!((n1_inst.visual_opacity() - 1.0).abs() < 1e-6);
    assert!(n1_inst.visual_slide_offset_x(false) > 0.0);

    // 2. Immediately trigger MiniHud -> gets strictly greater unique OverlayInstanceId,
    //    locks to bottom-center, and NEVER touches or evicts NotificationLane!
    let h1 = hud_slot.show("vol-72", win_w, win_h, tb_h, 228.0, 67.0, Some(2.4), false);
    assert!(h1.raw() > n1.raw(), "OverlayInstanceId must strictly increase");
    assert_eq!(notif_lane.active_count(), 1, "HUD must never evict active notification");

    let h1_inst = hud_slot.active().expect("h1 active");
    assert_eq!(h1_inst.anchor_mode, OverlayAnchorMode::BottomCenterHud);
    assert!(
        (h1_inst.frozen_rect.x - (win_w - 228.0) * 0.5).abs() < 1e-4,
        "HUD x must equal (window_w - hud_w) * 0.5: {:?}",
        h1_inst.frozen_rect
    );
    assert!(
        (h1_inst.frozen_rect.y - (win_h - 67.0 - 56.0)).abs() < 1e-4,
        "HUD y must equal window_h - hud_h - 56.0: {:?}",
        h1_inst.frozen_rect
    );

    // 3. Settle both enter springs -> both concurrently Active at independent anchors.
    for _ in 0..60 {
        notif_lane.step(1.0 / 120.0, false);
        hud_slot.step(1.0 / 120.0, false);
    }
    let n1_settled = notif_lane.get(n1).expect("n1 active");
    let h1_settled = hud_slot.active().expect("h1 active");
    assert_eq!(n1_settled.phase, OverlayLifecyclePhase::Active);
    assert_eq!(h1_settled.phase, OverlayLifecyclePhase::Active);
    assert!((n1_settled.visual_slide_offset_x(false)).abs() < 0.1);

    // 4. Replace HUD with a second same-kind HUD -> h1 moves to dismissing at its own
    //    frozen_rect, h2 gets strictly newer id, and Notification n1 stays 100% untouched!
    let h2 = hud_slot.show("bright-80", win_w, win_h, tb_h, 228.0, 67.0, Some(2.4), false);
    assert!(h2.raw() > h1.raw());
    assert_eq!(hud_slot.active().map(|i| i.id), Some(h2));
    assert_eq!(hud_slot.dismissing().len(), 1);
    assert_eq!(hud_slot.dismissing()[0].id, h1);
    assert_eq!(notif_lane.active_count(), 1);
    assert_eq!(notif_lane.get(n1).expect("n1 untouched").frozen_rect, n1_settled.frozen_rect);

    // 5. Dismiss Notification n1 while resizing viewport and showing another HUD -> n1's
    //    frozen_rect MUST remain strictly immutable at top-right until destroyed!
    let frozen_before_dismiss = notif_lane.get(n1).expect("n1").frozen_rect;
    assert!(notif_lane.dismiss(n1, false));
    notif_lane.sync_viewport(1280.0, 720.0, tb_h);
    let _h3 = hud_slot.show("vol-50", 1280.0, 720.0, tb_h, 228.0, 67.0, Some(2.4), false);
    for _ in 0..8 {
        notif_lane.step(1.0 / 120.0, false);
        if let Some(inst) = notif_lane.get(n1) {
            assert_eq!(inst.phase, OverlayLifecyclePhase::Dismissing);
            assert_eq!(
                inst.frozen_rect, frozen_before_dismiss,
                "Dismissing notification frozen_rect must NEVER mutate"
            );
            let vis = inst.visual_rect(false);
            assert!(
                (vis.y - frozen_before_dismiss.y).abs() < 1e-4,
                "Dismissing notification must never shift Y toward bottom: {vis:?}"
            );
            assert!(
                vis.x >= frozen_before_dismiss.x - 1e-4,
                "Dismissing notification must only slide right or stay in place: {vis:?}"
            );
        }
    }

    // Advance until n1 finishes fading out -> destroyed cleanly while h3 stays active!
    for _ in 0..120 {
        notif_lane.step(1.0 / 120.0, false);
    }
    assert!(notif_lane.is_empty(), "dismissed notification must be destroyed after fade");
    assert!(!notif_lane.needs_poll(), "empty notification lane must not poll idle");
    assert!(hud_slot.has_active(), "HUD slot must remain alive independently");
}

#[test]
fn notification_midflight_interrupt_and_reduce_motion_respect_frozen_anchor() {
    let mut lane = NotificationLane::<&'static str>::new();
    let id = lane.push("interrupt", 1440.0, 900.0, 44.0, 344.0, 72.0, None, false);
    // Step halfway into enter spring so velocity is strictly positive.
    for _ in 0..4 {
        lane.step(1.0 / 120.0, false);
    }
    let mid_vel = lane.get(id).expect("mid").enter_exit_spring.vel;
    let mid_pos = lane.get(id).expect("mid").enter_exit_spring.pos;
    assert!(mid_pos > 0.0 && mid_pos < 1.0 && mid_vel > 0.0);

    // Interrupt mid-flight -> velocity is preserved (zero reset/snap).
    assert!(lane.dismiss(id, false));
    let after = lane.get(id).expect("dismissing");
    assert_eq!(after.phase, OverlayLifecyclePhase::Dismissing);
    assert!((after.enter_exit_spring.pos - mid_pos).abs() < 1e-6);
    assert!((after.enter_exit_spring.vel - mid_vel).abs() < 1e-6);

    // Reduce motion: snaps on enter, zero horizontal slide, <= 80ms pure opacity fade on dismiss.
    let mut rm_lane = NotificationLane::<&'static str>::new();
    let rm_id = rm_lane.push("rm", 1440.0, 900.0, 44.0, 344.0, 72.0, None, true);
    let rm_inst = rm_lane.get(rm_id).expect("rm active");
    assert_eq!(rm_inst.phase, OverlayLifecyclePhase::Active);
    assert_eq!(rm_inst.visual_slide_offset_x(true), 0.0);
    assert!(!rm_lane.needs_poll(), "persistent settled notification emits 0 idle polls");

    assert!(rm_lane.dismiss(rm_id, true));
    for _ in 0..4 {
        rm_lane.step(0.016, true);
        if let Some(inst) = rm_lane.get(rm_id) {
            assert_eq!(inst.visual_slide_offset_x(true), 0.0);
            assert!(inst.visual_opacity() < 1.0);
        }
    }
    for _ in 0..60 {
        rm_lane.step(0.016, true);
    }
    assert!(rm_lane.is_empty());
}

#[test]
fn runtime_dual_lane_notification_never_teleports_to_bottom_left_when_hud_triggers() {
    use rune::{Cx, Env, Runtime};

    struct ProbeState {
        notifs: NotificationLane<&'static str>,
        huds: SystemHudSlot<&'static str>,
    }

    fn view(st: &ProbeState, _: &mut Cx<ProbeState>) -> El {
        let mut host = DualPlaneOverlayHost::new(44.0);
        for inst in st.notifs.instances() {
            let card = el()
                .key(inst.id.scoped_key("probe-notif"))
                .size(344.0, 72.0);
            host.push_notification(inst.mount_positioned(card, false));
        }
        for inst in st.huds.iter_render_order() {
            let card = el()
                .key(inst.id.scoped_key("probe-hud"))
                .size(228.0, 67.0);
            host.push_system_hud(inst.mount_positioned(card, false));
        }
        el().w_full().h_full().children(host.build_layers())
    }

    let (win_w, win_h) = (1440.0_f32, 900.0_f32);
    let mut rt = Runtime::new(
        ProbeState {
            notifs: NotificationLane::new(),
            huds: SystemHudSlot::new(),
        },
        view,
        (win_w, win_h),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Step 1: Trigger Notification at top-right.
    let mut n_id = OverlayInstanceId(0);
    rt.update(|s, _| {
        n_id = s.notifs.push("hello", win_w, win_h, 44.0, 344.0, 72.0, Some(5.0), false);
    });
    for _ in 0..40 {
        rt.update(|s, _| {
            s.notifs.step(1.0 / 120.0, false);
            s.huds.step(1.0 / 120.0, false);
        });
        rt.frame(1.0 / 120.0);
    }
    let n_key = n_id.scoped_key("probe-notif");
    let (n_rect_before, n_op_before) = rt.presented(&n_key).expect("notif presented");
    assert!((n_rect_before[0] - (win_w - 344.0 - 16.0)).abs() < 1.0);
    assert!((n_rect_before[1] - 56.0).abs() < 1.0);
    assert!(n_op_before >= 0.99);

    // Step 2: Immediately trigger HUD AND simultaneously begin dismissing Notification to
    // stress-test the exact historical bottom-left teleportation bug!
    let mut h_id = OverlayInstanceId(0);
    rt.update(|s, _| {
        h_id = s.huds.show("volume", win_w, win_h, 44.0, 228.0, 67.0, Some(2.4), false);
        s.notifs.dismiss(n_id, false);
    });
    let h_key = h_id.scoped_key("probe-hud");

    for _ in 0..80 {
        rt.update(|s, _| {
            s.notifs.step(1.0 / 120.0, false);
            s.huds.step(1.0 / 120.0, false);
        });
        rt.frame(1.0 / 120.0);

        // HUD must remain strictly centered near the bottom edge on every frame.
        let (h_rect, _) = rt.presented(&h_key).expect("hud presented");
        let hud_center_x = h_rect[0] + h_rect[2] * 0.5;
        assert!(
            (hud_center_x - win_w * 0.5).abs() < 2.0,
            "HUD must stay horizontally centered, got {h_rect:?}"
        );
        assert!(
            h_rect[1] > win_h * 0.75,
            "HUD must stay near bottom edge, got {h_rect:?}"
        );

        // While Notification is still dismissing, it MUST NEVER jump toward bottom or left!
        if let Some((nr, _)) = rt.presented(&n_key) {
            assert!(
                nr[0] >= win_w - 344.0 - 16.0 - 1.0,
                "Dismissing notification teleported left! rect={nr:?}"
            );
            assert!(
                (nr[1] - 56.0).abs() < 1.0,
                "Dismissing notification teleported vertically! rect={nr:?}"
            );
        }
    }

    // Notification has cleanly vanished; HUD remains alive in its own isolated slot.
    assert!(rt.presented(&n_key).is_none());
    assert!(rt.presented(&h_key).is_some());
    assert!(rt.presented(NOTIFICATION_LANE_HOST_KEY).is_none());
    assert!(rt.presented(SYSTEM_HUD_SLOT_HOST_KEY).is_some());
}
