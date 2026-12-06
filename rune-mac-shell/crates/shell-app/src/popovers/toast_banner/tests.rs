use shell_ui::{ToastPresentationDecision, ToastSuppressionReason};

use super::*;

#[test]
fn policy_gating_blocks_quns_3_4_dnd_and_user_disabled_and_allows_normal() {
    // QUNS 3 (D3D exclusive fullscreen) & QUNS 4 (Presentation Mode) suppress banner.
    assert_eq!(
        evaluate_toast_presentation_policy(false, false, 3),
        ToastPresentationDecision::NotificationCenterOnly(
            ToastSuppressionReason::FullscreenOrPresentation
        )
    );
    assert_eq!(
        evaluate_toast_presentation_policy(false, false, 4),
        ToastPresentationDecision::NotificationCenterOnly(
            ToastSuppressionReason::FullscreenOrPresentation
        )
    );

    // Do Not Disturb suppresses banner even when QUNS == 5 (normal).
    assert_eq!(
        evaluate_toast_presentation_policy(true, false, 5),
        ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
    );

    // Pre-takeover user disabled native toasts suppresses banner.
    assert_eq!(
        evaluate_toast_presentation_policy(false, true, 5),
        ToastPresentationDecision::NotificationCenterOnly(
            ToastSuppressionReason::UserOriginallyDisabled
        )
    );

    // Normal desktop with DND off and native toasts enabled shows banner.
    assert_eq!(
        evaluate_toast_presentation_policy(false, false, 5),
        ToastPresentationDecision::ShowBannerAndStore
    );
}

#[test]
fn reduce_motion_and_policy_integrate_with_toast_banner_state() {
    let mut state = ToastBannerState::default();
    state.set_reduce_motion(true);
    assert!(state.effective_reduce_motion());

    let notif = WpnNotification {
        id: 404,
        aumid: "com.tinyspeck.slackdesktop".into(),
        app_name: "Slack".into(),
        title: "Build Finished".into(),
        body: "Release artifact ready".into(),
        tag: "build".into(),
        arrival_unix_secs: 1_705_552_000,
        ..WpnNotification::default()
    };

    // Under QUNS == 3 (D3D fullscreen), banner is suppressed (not inserted).
    let (dec_fs, out_fs) = state.push_with_policy(
        build_toast_banner_input(&notif, None),
        ToastPresentationPolicy::from_quns(false, false, 3),
    );
    assert!(!dec_fs.should_show_banner());
    assert!(out_fs.is_none());
    assert!(state.is_empty());

    // Under QUNS == 5 (normal), banner is inserted and has zero horizontal slide under Reduce Motion.
    let (dec_ok, out_ok) = state.push_with_policy(
        build_toast_banner_input(&notif, None),
        ToastPresentationPolicy::from_quns(false, false, 5),
    );
    assert!(dec_ok.should_show_banner());
    assert!(matches!(out_ok, Some(ToastPushOutcome::Inserted { id: 404, .. })));
    assert_eq!(state.active_count(), 1);
    assert_eq!(state.slots()[0].visual_slide_offset_x(true), 0.0);
}

#[test]
fn tray_balloon_show_and_empty_body_withdraw_converge_with_toast_banner_state() {
    let mut state = ToastBannerState::default();
    let show_ev = ShellTrayBalloonEvent {
        owner_hwnd: 0x0012_3456,
        uid: 7,
        callback_message: 0x0401,
        protocol_version: 4,
        exe_name: r"C:\Apps\WeChat\WeChat.exe".into(),
        title: "微信".into(),
        body: "收到一条新消息".into(),
        info_flags: 1,
        icon_rgba: Some((2, 2, vec![255; 16])),
    };

    let action = convert_shell_tray_balloon_event(&show_ev, 0x4000_0001);
    let notif = match action {
        TrayBalloonAction::Show(n) => n,
        other => panic!("expected Show, got {other:?}"),
    };
    assert_eq!(notif.aumid, "tray:wechat.exe");
    assert_eq!(notif.tag, "tray-balloon:0x123456:7");
    let target = notif
        .tray_balloon
        .as_ref()
        .expect("balloon callback target must be attached");
    assert_eq!(target.owner_hwnd, 0x0012_3456);
    assert_eq!(target.uid, 7);
    assert_eq!(target.callback_message, 0x0401);
    assert_eq!(target.protocol_version, 4);

    let icon = show_ev
        .icon_rgba
        .as_ref()
        .and_then(|(w, h, px)| RgbaImage::new(*w, *h, px.clone()));
    let (dec, out) = state.push_with_policy(
        build_toast_banner_input(&notif, icon),
        ToastPresentationPolicy::from_quns(false, false, 5),
    );
    assert!(dec.should_show_banner());
    assert!(matches!(
        out,
        Some(ToastPushOutcome::Inserted {
            id: 0x4000_0001,
            ..
        })
    ));
    assert_eq!(state.active_count(), 1);

    // Empty-body NIF_INFO withdraws the matching card immediately by `(aumid, tag)`.
    let withdraw_ev = ShellTrayBalloonEvent {
        body: String::new(),
        title: String::new(),
        ..show_ev
    };
    match convert_shell_tray_balloon_event(&withdraw_ev, 0x4000_0002) {
        TrayBalloonAction::Withdraw { aumid, tag, .. } => {
            assert!(state.dismiss_by_tag(&aumid, &tag));
            assert_eq!(state.active_count(), 0);
            for _ in 0..15 {
                let _ = state.step(0.05);
            }
            assert!(state.is_empty());
        }
        other => panic!("expected Withdraw, got {other:?}"),
    }
}

#[test]
fn windowless_submit_banner_wakes_only_when_allowed_and_non_empty() {
    use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState, UiLocale};
    use shell_win32::{MonitorMetrics, PinStore, ShellSettingsStore};

    use crate::state::UiIconStore;

    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("rune_shell_toast_banner_wake_test_{pid}"));
    let pin_path = base.with_extension("pins.json");
    let settings_path = base.with_extension("settings.json");
    let _ = std::fs::remove_file(&pin_path);
    let _ = std::fs::remove_file(&settings_path);

    let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
        0, 0, 2560, 1440, 144,
    ));
    let mb_app = rune::App::new(rune::AppSpec::new(
        "Test MenuBar",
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
    let tb_app = rune::App::new(rune::AppSpec::new(
        "Test Toast Banner",
        (TOAST_BANNER_WIDTH_DIP, TOAST_BANNER_DEFAULT_HEIGHT_DIP),
        ToastBannerState::default,
        shell_ui::toast_banner_view,
    ));

    let runtime = ShellRuntime::new(
        layout,
        true,
        Arc::new(UiIconStore::default()),
        mb_app.handle(),
        dock_app.handle(),
        pop_app.handle(),
        sp_app.handle(),
        Vec::new(),
        PinStore::load_or_seed_at(pin_path.clone(), Vec::new),
        ShellSettingsStore::load_or_default_at(settings_path.clone()),
        UiLocale::EnUs,
        false,
        None,
    );

    let controller = Arc::new(Mutex::new(ToastBannerController::new(
        tb_app.handle(),
        true,
    )));
    let visible_flag = controller.lock().unwrap().visible_flag();
    assert!(!visible_flag.load(Ordering::Acquire));

    let normal_policy = ToastPresentationPolicy::from_quns(false, false, 5);

    // 1. Empty / whitespace body MUST NOT wake the windowless banner surface.
    let empty_input = ToastBannerInput::new(1, "com.test.app", "Notes", "Note", "   ");
    ToastBannerController::submit_banner(&controller, &runtime, empty_input, normal_policy, None);
    {
        let ctrl = controller.lock().unwrap();
        assert!(ctrl.surface.is_none());
        assert!(!ctrl.pending_show, "empty body must not set pending_show");
        assert!(ctrl.last_placement.is_none());
        assert!(!visible_flag.load(Ordering::Acquire));
    }

    // 2. Policy-suppressed notifications (DND, QUNS 3/4, pre-takeover disabled) MUST NOT wake.
    for suppressed in [
        ToastPresentationPolicy::from_quns(true, false, 5),
        ToastPresentationPolicy::from_quns(false, true, 5),
        ToastPresentationPolicy::from_quns(false, false, 3),
        ToastPresentationPolicy::from_quns(false, false, 4),
    ] {
        let input = ToastBannerInput::new(2, "com.test.app", "Calendar", "Standup", "Starts in 5m");
        ToastBannerController::submit_banner(&controller, &runtime, input, suppressed, None);
        let ctrl = controller.lock().unwrap();
        assert!(!ctrl.pending_show, "suppressed policy {suppressed:?} must not wake");
        assert!(ctrl.last_placement.is_none());
        assert!(!visible_flag.load(Ordering::Acquire));
    }

    // 3. Allowed policy + non-empty body while windowless MUST immediately arm `pending_show`,
    //    compute initial top-right placement, and mark `visible_atomic = true` to wake Rune.
    let live_input = ToastBannerInput::new(3, "com.test.notes", "Notes", "Reminder", "Ship fix");
    ToastBannerController::submit_banner(&controller, &runtime, live_input, normal_policy, None);
    {
        let ctrl = controller.lock().unwrap();
        assert!(ctrl.surface.is_none());
        assert!(ctrl.pending_show, "windowless submit_banner must arm pending_show");
        let placement = ctrl
            .last_placement
            .expect("windowless submit_banner must compute initial placement");
        assert!(
            placement.outer_window_size_dip.0
                >= TOAST_BANNER_WIDTH_DIP + POPOVER_SHADOW_MARGIN_DIP * 2.0 - 1.0
        );
        assert!(visible_flag.load(Ordering::Acquire));
    }

    // 4. Zero-card hide resets `pending_show`, `last_placement`, and `visible_atomic`.
    {
        let mut ctrl = controller.lock().unwrap();
        ctrl.on_visibility_changed(false);
        assert!(!ctrl.pending_show);
        assert!(ctrl.last_placement.is_none());
        assert!(!visible_flag.load(Ordering::Acquire));
    }

    let _ = std::fs::remove_file(&pin_path);
    let _ = std::fs::remove_file(&settings_path);
}
