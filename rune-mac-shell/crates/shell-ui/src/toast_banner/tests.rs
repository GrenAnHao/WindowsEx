use std::sync::{Arc, Mutex};

use macos_kit::overlay_host::OverlayLifecyclePhase;

use super::*;
use crate::tokens::POPOVER_SHADOW_MARGIN_DIP;

#[test]
fn presentation_policy_gates_dnd_user_disabled_and_quns_3_4() {
    // Normal desktop (QUNS = 5 QUNS_ACCEPTS_NOTIFICATIONS) -> show banner.
    let normal = ToastPresentationPolicy::from_quns(false, false, 5);
    assert!(should_show_banner(normal));
    assert_eq!(normal.evaluate(), ToastPresentationDecision::ShowBannerAndStore);
    assert_eq!(normal.evaluate().suppression_reason(), None);

    // QUNS 1, 2, 6, 7 are NOT 3 or 4.
    for quns in [1, 2, 5, 6, 7] {
        assert!(!is_quns_fullscreen_or_presentation(quns));
        assert!(should_show_banner(ToastPresentationPolicy::from_quns(
            false, false, quns
        )));
    }

    // QUNS = 3 (D3D exclusive fullscreen) & QUNS = 4 (Presentation Mode) -> NC only.
    for quns in [3, 4] {
        assert!(is_quns_fullscreen_or_presentation(quns));
        let p = ToastPresentationPolicy::from_quns(false, false, quns);
        assert!(!should_show_banner(p));
        assert_eq!(
            p.evaluate(),
            ToastPresentationDecision::NotificationCenterOnly(
                ToastSuppressionReason::FullscreenOrPresentation
            )
        );
    }

    // Shell Do Not Disturb -> NC only.
    let dnd = ToastPresentationPolicy::from_quns(true, false, 5);
    assert!(!should_show_banner(dnd));
    assert_eq!(
        dnd.evaluate(),
        ToastPresentationDecision::NotificationCenterOnly(ToastSuppressionReason::DoNotDisturb)
    );

    // User originally disabled native toasts (NOC_GLOBAL_SETTING_TOASTS_ENABLED == 0) -> NC only.
    let disabled = ToastPresentationPolicy::from_quns(false, true, 5);
    assert!(!should_show_banner(disabled));
    assert_eq!(
        disabled.evaluate(),
        ToastPresentationDecision::NotificationCenterOnly(
            ToastSuppressionReason::UserOriginallyDisabled
        )
    );
}

#[test]
fn same_aumid_and_nonempty_tag_refreshes_in_place_and_resets_countdown() {
    let mut state = ToastBannerState::default();
    let first = state.push_or_update(
        ToastBannerInput::new(101, "com.example.mail", "Mail", "Inbox", "1 unread message")
            .with_tag("sync-progress"),
    );
    let first_inst = match first {
        ToastPushOutcome::Inserted { instance_id, id } => {
            assert_eq!(id, 101);
            instance_id
        }
        other => panic!("expected Inserted, got {other:?}"),
    };
    state.snap_all_active();

    // Advance 3.5s of the 5.0s countdown.
    let _ = state.step(3.5);
    let rem_before = state.slots()[0].item.remaining_secs.expect("remaining");
    assert!((rem_before - 1.5).abs() < 0.05);

    // Push another toast with same (aumid, tag) -> must update in-place, NOT insert a 2nd card.
    let second = state.push_or_update(
        ToastBannerInput::new(
            102,
            "com.example.mail",
            "Mail",
            "Inbox",
            "3 unread messages from Design Team",
        )
        .with_tag("sync-progress"),
    );
    assert_eq!(
        second,
        ToastPushOutcome::UpdatedInPlace {
            instance_id: first_inst,
            id: 102
        }
    );
    assert_eq!(state.active_count(), 1);
    assert_eq!(state.slots().len(), 1);
    assert_eq!(state.slots()[0].item.id, 102);
    assert_eq!(state.slots()[0].item.body, "3 unread messages from Design Team");
    let rem_after = state.slots()[0].item.remaining_secs.expect("reset remaining");
    assert!((rem_after - TOAST_BANNER_DEFAULT_LIFETIME_SECS).abs() < 1e-4);

    // Empty tag with same aumid but different id MUST stack as a 2nd card.
    let third = state.push_or_update(ToastBannerInput::new(
        103,
        "com.example.mail",
        "Mail",
        "Calendar",
        "Design sync in 10 minutes",
    ));
    assert!(matches!(third, ToastPushOutcome::Inserted { id: 103, .. }));
    assert_eq!(state.active_count(), 2);
}

#[test]
fn empty_body_and_explicit_dismiss_by_id_or_tag_dismiss_cleanly() {
    let mut state = ToastBannerState::default();
    state.push_or_update(
        ToastBannerInput::new(1, "tray:clash.exe", "Proxy", "Connected", "Rule mode active")
            .with_tag("status"),
    );
    state.push_or_update(ToastBannerInput::new(
        2,
        "tray:sync.exe",
        "Cloud Drive",
        "Uploading",
        "Uploading 3 files…",
    ));
    state.snap_all_active();
    assert_eq!(state.active_count(), 2);

    // Empty body with same (aumid, tag) retracts matching card.
    let retract_tag = state.push_or_update(
        ToastBannerInput::new(1, "tray:clash.exe", "Proxy", "", "").with_tag("status"),
    );
    assert_eq!(
        retract_tag,
        ToastPushOutcome::DismissedEmptyBody { dismissed_count: 1 }
    );
    assert_eq!(state.active_count(), 1);

    // Empty body without tag retracts matching aumid tray balloon.
    let retract_aumid =
        state.push_or_update(ToastBannerInput::new(0, "tray:sync.exe", "Cloud Drive", "", ""));
    assert_eq!(
        retract_aumid,
        ToastPushOutcome::DismissedEmptyBody { dismissed_count: 1 }
    );
    assert_eq!(state.active_count(), 0);

    // Explicit dismiss_by_id and dismiss_by_tag.
    state.push_or_update(
        ToastBannerInput::new(10, "app.a", "App A", "Title A", "Body A").with_tag("t1"),
    );
    state.push_or_update(
        ToastBannerInput::new(11, "app.b", "App B", "Title B", "Body B").with_tag("t2"),
    );
    state.snap_all_active();
    assert!(state.dismiss_by_id(10));
    assert!(!state.dismiss_by_id(10));
    assert!(state.dismiss_by_tag("app.b", "t2"));
    assert!(!state.dismiss_by_tag("app.b", ""));
    assert_eq!(state.active_count(), 0);
}

#[test]
fn hover_pauses_countdown_and_unhover_resumes_cleanly() {
    let expired = Arc::new(Mutex::new(Vec::<u32>::new()));
    let expired_clone = Arc::clone(&expired);
    let mut state = ToastBannerState::new(ToastBannerCallbacks {
        on_expired: Some(Arc::new(move |id| {
            expired_clone.lock().unwrap().push(id);
        })),
        ..Default::default()
    });
    state.push_or_update(
        ToastBannerInput::new(20, "app.chat", "Messages", "Alex", "Are you free for lunch?")
            .with_lifetime_secs(2.0),
    );
    state.snap_all_active();

    // Advance 1.0s unhovered -> ~1.0s remaining.
    let _ = state.step(1.0);
    assert!((state.slots()[0].item.remaining_secs.unwrap() - 1.0).abs() < 0.05);

    // Hover card -> countdown freezes even across 5.0 seconds!
    assert!(state.set_card_hovered(20, true));
    assert!(state.slots()[0].item.countdown_paused);
    assert_eq!(state.min_active_unpaused_remaining_secs(), None);
    for _ in 0..50 {
        let tick = state.step(0.1);
        assert!(tick.expired_ids.is_empty());
    }
    assert_eq!(state.active_count(), 1);
    assert!((state.slots()[0].item.remaining_secs.unwrap() - 1.0).abs() < 0.05);

    // Unhover -> resumes and expires after ~1.0s.
    assert!(state.set_card_hovered(20, false));
    assert!(!state.slots()[0].item.countdown_paused);
    let tick = state.step(1.05);
    assert_eq!(tick.expired_ids, vec![20]);
    assert_eq!(*expired.lock().unwrap(), vec![20]);
    assert_eq!(state.active_count(), 0);
    assert_eq!(state.dismissing_count(), 1);

    // Step exit spring until completely gone and 0-fps idle.
    for _ in 0..120 {
        let _ = state.step(1.0 / 120.0);
        if state.is_empty() {
            break;
        }
    }
    assert!(state.is_empty());
    assert!(!state.needs_poll());
}

#[test]
fn dismissing_top_card_reflows_siblings_smoothly_with_10dip_stack_gap() {
    let mut state = ToastBannerState::default();
    state.push_or_update(ToastBannerInput::new(
        1,
        "app.1",
        "Calendar",
        "Standup",
        "Starts in 5 minutes",
    ));
    state.push_or_update(ToastBannerInput::new(
        2,
        "app.2",
        "Mail",
        "Release Notes",
        "Version 2.4 is ready for review",
    ));
    state.push_or_update(ToastBannerInput::new(
        3,
        "app.3",
        "Finder",
        "Transfer Complete",
        "Backup finished cleanly",
    ));
    state.snap_all_active();

    let h0 = state.slots()[0].effective_height_dip();
    let y1_before = state.slots()[1].y_spring.pos;
    assert!(
        (y1_before - (h0 + TOAST_BANNER_STACK_GAP_DIP)).abs() < 0.01,
        "second card must sit exactly h0 + 10 DIP below first card"
    );

    // Dismiss top card (id=1). Card 2 must target y=0.0 and smoothly spring upward (not jump!).
    assert!(state.dismiss_by_id(1));
    assert_eq!(state.slots()[1].target_rect.y, 0.0);
    assert!(!state.slots()[1].y_spring.settled);
    let mid_tick = state.step(0.05);
    assert!(mid_tick.visual_changed);
    let y1_mid = state
        .slots()
        .iter()
        .find(|s| s.item.id == 2)
        .unwrap()
        .y_spring
        .pos;
    assert!(
        y1_mid > 0.5 && y1_mid < y1_before - 0.5,
        "card 2 must smoothly glide upward during reflow, got y1_mid={y1_mid} (from {y1_before})"
    );

    // Settle reflow completely.
    for _ in 0..240 {
        let _ = state.step(1.0 / 120.0);
        if !state.any_spring_animating() {
            break;
        }
    }
    assert_eq!(state.slots().len(), 2);
    let s2 = &state.slots()[0];
    let s3 = &state.slots()[1];
    assert_eq!(s2.item.id, 2);
    assert_eq!(s3.item.id, 3);
    assert!((s2.y_spring.pos - 0.0).abs() < 0.05);
    assert!(
        (s3.y_spring.pos - (s2.effective_height_dip() + TOAST_BANNER_STACK_GAP_DIP)).abs()
            < 0.1
    );
}

#[test]
fn reduce_motion_disables_spatial_slide_and_completes_fade_within_80ms() {
    let mut state = ToastBannerState::default();
    state.set_reduce_motion(true);

    state.push_or_update(ToastBannerInput::new(
        7,
        "app.notes",
        "Notes",
        "Saved",
        "Meeting notes synced to iCloud",
    ));

    // Frame 0 under Reduce Motion: strictly zero X slide, opacity starts near 0 and fades in.
    assert_eq!(state.slots()[0].visual_slide_offset_x(true), 0.0);
    assert!(state.slots()[0].visual_opacity(true) < 0.05);

    // Advance <= 80ms -> must settle to Active (opacity == 1.0) with zero X displacement.
    let mut elapsed_ms = 0.0_f32;
    while elapsed_ms < 250.0 && state.slots()[0].phase != OverlayLifecyclePhase::Active {
        let _ = state.step(0.005);
        elapsed_ms += 5.0;
        assert_eq!(state.slots()[0].visual_slide_offset_x(true), 0.0);
    }
    assert_eq!(state.slots()[0].phase, OverlayLifecyclePhase::Active);
    assert!((state.slots()[0].visual_opacity(true) - 1.0).abs() < 1e-4);

    // Verify fade spring duration is capped <= 80ms.
    let rm_spring = reduce_motion_fade_spring(state.motion_profile());
    assert!(rm_spring.duration <= 0.080 + 1e-6);

    // Dismiss under Reduce Motion: zero X slide, pure opacity fade-out, settles cleanly.
    assert!(state.dismiss_by_id(7));
    for _ in 0..60 {
        if let Some(slot) = state.slots().first() {
            assert_eq!(slot.visual_slide_offset_x(true), 0.0);
        }
        let _ = state.step(0.005);
        if state.is_empty() {
            break;
        }
    }
    assert!(state.is_empty());
}

#[test]
fn interactive_rects_include_overhanging_close_pill_only_when_hovered_or_forced() {
    let mut state = ToastBannerState::default();
    state.push_or_update(ToastBannerInput::new(
        42,
        "app.calendar",
        "Calendar",
        "Design Review",
        "Starts at 3:00 PM in Room 302",
    ));
    state.snap_all_active();

    // Resting card -> 1 interactive rect (exact card body at shadow_margin offset).
    let rest_rects = state.interactive_card_rects_dip();
    assert_eq!(rest_rects.len(), 1);
    assert_eq!(rest_rects[0][0], POPOVER_SHADOW_MARGIN_DIP);
    assert_eq!(rest_rects[0][1], POPOVER_SHADOW_MARGIN_DIP);
    assert_eq!(rest_rects[0][2], TOAST_BANNER_WIDTH_DIP);

    // Hovered card -> 2 interactive rects (card body + top-left close pill).
    state.set_card_hovered(42, true);
    let hover_rects = state.interactive_card_rects_dip();
    assert_eq!(hover_rects.len(), 2);
    assert_eq!(
        hover_rects[1],
        [
            POPOVER_SHADOW_MARGIN_DIP + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP,
            POPOVER_SHADOW_MARGIN_DIP + TOAST_BANNER_CLOSE_BUTTON_OFFSET_DIP,
            TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
            TOAST_BANNER_CLOSE_BUTTON_SIZE_DIP,
        ]
    );
}
