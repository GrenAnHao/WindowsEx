use crate::*;

#[test]
fn window_fan_hover_dwell_seam_grace_suppression_cancellation_and_cards() {
    let entries = vec![
        make_multi_window_entry("app.single", "SingleApp", true, 1),
        make_multi_window_entry("app.code", "VS Code", true, 10),
    ];
    let pins = vec![
        make_pin("app.single", "SingleApp"),
        make_pin("app.code", "VS Code"),
    ];
    let fx = build_p2_runtime("window_fan", pins, entries.clone());

    // 1. Frame-0 card builder: `< 2` windows and virtual `rune:apps` return `None`; 10 windows cap at 8.
    assert!(build_window_fan_content("app.single", UiLocale::EnUs, &fx.runtime).is_none());
    assert!(build_window_fan_content(APPS_LAUNCHER_APP_ID, UiLocale::EnUs, &fx.runtime).is_none());

    let (fan_content, targets) =
        build_window_fan_content("app.code", UiLocale::ZhCn, &fx.runtime).expect("WindowFan built");
    assert_eq!(targets.len(), WINDOW_FAN_MAX_CARDS);
    match fan_content {
        PopoverContent::WindowFan {
            app_id,
            windows,
            locale,
            ..
        } => {
            assert_eq!(app_id, "app.code");
            assert_eq!(locale, UiLocale::ZhCn);
            assert_eq!(windows.len(), WINDOW_FAN_MAX_CARDS);
            assert!(windows.iter().all(|w| w.thumbnail.is_none()));
        }
        other => panic!("expected PopoverContent::WindowFan, got {other:?}"),
    }

    let (fan_tw, _) =
        build_window_fan_content("app.code", UiLocale::ZhTw, &fx.runtime).expect("WindowFan zh-tw");
    assert!(matches!(
        fan_tw,
        PopoverContent::WindowFan {
            locale: UiLocale::ZhTw,
            ..
        }
    ));

    let (fan_hk, _) =
        build_window_fan_content("app.code", UiLocale::ZhHk, &fx.runtime).expect("WindowFan zh-hk");
    assert!(matches!(
        fan_hk,
        PopoverContent::WindowFan {
            locale: UiLocale::ZhHk,
            ..
        }
    ));

    // Parse fallback Window Fan selection action IDs cleanly.
    let parsed = parse_window_fan_action("window_fan:select:5001:1").expect("parsed");
    assert_eq!(parsed.hwnd, 5001);
    assert!(parsed.is_minimized);

    // 2. Single-window icon NEVER opens Window Fan even after 1000 ms dwell.
    let single_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.single".to_string(),
        window_count: 1,
        anchor_x_dip: 100.0,
    };
    for t in [0, 400, 1000] {
        assert_eq!(
            fx.runtime.tick_window_fan(WindowFanTickInput {
                now_ms: t,
                dwell_ms: 400,
                hovered_slot: Some(single_slot.clone()),
                cursor_in_fan_card: false,
                suppressed_by_ui: false,
            }),
            WindowFanAction::None
        );
    }

    // 3. Multi-window icon opens strictly after `400 ms` dwell, at most once per visit.
    let multi_slot = WindowFanHoveredSlot {
        monitor_hmonitor: 0,
        app_id: "app.code".to_string(),
        window_count: 10,
        anchor_x_dip: 240.0,
    };
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1000,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1399,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1400,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot.clone()),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Open {
            monitor_hmonitor: 0,
            app_id: "app.code".to_string(),
            anchor_x_dip: 240.0,
        }
    );
    fx.runtime.mark_window_fan_opened(0, "app.code".to_string());

    // 4. `150 ms` seam-crossing grace: moving into the gap stays open < 150 ms, stays alive on
    //    card entry, and closes at >= 150 ms outside both slot and card.
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1500,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1500 + WINDOW_FAN_SEAM_GRACE_MS - 10,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    // Entering card cancels seam-leave timer!
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1700,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: true,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    // Leaving card and staying outside >= 150 ms closes!
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1800,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None
    );
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 1800 + WINDOW_FAN_SEAM_GRACE_MS,
            dwell_ms: 400,
            hovered_slot: None,
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::Close
    );

    // 5. Monotonic `fan_request_id` cancellation + visit suppression after click/dismiss.
    let r1 = fx.runtime.next_fan_request_id();
    let r2 = fx.runtime.next_fan_request_id();
    assert!(r2 > r1);
    fx.runtime.dismiss_window_fan_visit();
    assert!(fx.runtime.current_fan_request_id() > r2);

    // Re-entering and dismissing while staying on the slot suppresses reopen until leaving.
    let _ = fx.runtime.tick_window_fan(WindowFanTickInput {
        now_ms: 2100,
        dwell_ms: 400,
        hovered_slot: Some(multi_slot.clone()),
        cursor_in_fan_card: false,
        suppressed_by_ui: false,
    });
    fx.runtime.dismiss_window_fan_visit();
    assert_eq!(
        fx.runtime.tick_window_fan(WindowFanTickInput {
            now_ms: 3000,
            dwell_ms: 400,
            hovered_slot: Some(multi_slot),
            cursor_in_fan_card: false,
            suppressed_by_ui: false,
        }),
        WindowFanAction::None,
        "dismissed Window Fan must not reopen while pointer remains on the same slot"
    );

    // 6. `build_dock_items_for_entries` forwards window counts so hovering a multi-window Dock
    //    icon suppresses the Dock hover tooltip immediately (no double popup before/during fan).
    let dock_items = fx.runtime.build_dock_items_for_entries(&entries);
    assert_eq!(dock_items[0].window_count, 1);
    assert_eq!(dock_items[1].window_count, 10);
    let mut dock_state = DockState::new(
        dock_items,
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let bounds = dock_state.current_resting_bounds();
    dock_state.set_hover_window_x(Some(bounds.x + 28.0));
    assert_eq!(dock_state.hovered_index, Some(0));
    assert!(dock_state.is_tooltip_visible());
    dock_state.set_hover_window_x(Some(bounds.x + 86.0));
    assert_eq!(dock_state.hovered_index, Some(1));
    assert!(!dock_state.is_tooltip_visible());
}

