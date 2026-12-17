use std::sync::Arc;

use crate::dock::{
    DOCK_APPS_LAUNCHER_APP_ID, DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_BOTTOM_MARGIN_DIP,
    DOCK_DRAG_OUT_ALPHA, DOCK_DRAG_OUT_THRESHOLD_DIP, DOCK_ICON_BASE_SIZE_DIP,
    DOCK_WINDOW_HEIGHT_DIP, compute_dock_window_height_dip, dock_hide_opacity_for_progress,
};
use crate::i18n::UiLocale;
use crate::tokens::POPOVER_SHADOW_MARGIN_DIP;

use super::*;
use crate::dock::DOCK_MIN_ICON_SIZE_DIP;

#[test]
fn dock_bounds_preserve_unrounded_f32_subpixels_at_fractional_scales() {
    for s in [1.0_f32, 1.25, 1.5, 1.75] {
        let items = (0..5)
            .map(|i| DockItemState::new(format!("app-{i}"), format!("App {i}")))
            .collect();
        let mut state = DockState::new(
            items,
            DockCallbacks::default(),
            (819.2, DOCK_WINDOW_HEIGHT_DIP),
        );
        state.set_pixel_scale(s);

        let rest = state.current_resting_bounds();
        let rest_center = rest.x + rest.width * 0.5;
        assert!(
            (rest_center - 819.2 * 0.5).abs() < 1e-4,
            "resting pill center must remain exact pure f32 at scale={s}: {rest_center}"
        );

        // Moving cursor by a fractional 0.13 DIP step must produce smooth subpixel motion
        // without any integer/device-pixel staircasing.
        let x0 = rest.x + rest.width * 0.35;
        state.set_hover_window_x(Some(x0));
        state.snap_fisheye_envelope(1.0);
        let b0 = state.current_animated_bounds();

        state.set_hover_window_x(Some(x0 + 0.13));
        let b1 = state.current_animated_bounds();
        let dx = (b1.x - b0.x).abs();
        let dw = (b1.width - b0.width).abs();
        assert!(
            dx + dw > 1e-5 && dx + dw < 0.25,
            "subpixel 0.13 DIP pointer move must advance smoothly without pixel staircasing at scale={s}: dx={dx}, dw={dw}"
        );
    }
}

#[test]
fn dock_launch_bounce_survives_idle_clock_gap_and_stops_cleanly() {
    let items = vec![DockItemState::new("notepad", "Notepad")];
    let mut state = DockState::new(
        items,
        DockCallbacks::default(),
        (600.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    // Simulate prior animations at clock_now = 10.0, then a 30s idle 0-FPS gap.
    assert!(!state.step_animations_at(1.0 / 60.0, 10.0));
    state.trigger_launch_bounce(0);
    assert!(state.has_active_bounce());

    // First poll frame after idle gap lands at now = 40.0 -> must anchor lazily, NOT expire!
    assert!(state.step_animations_at(1.0 / 60.0, 40.0));
    assert!(state.has_active_bounce());
    assert!(state.step_animations_at(1.0 / 60.0, 40.18));
    assert!(state.has_active_bounce());
    let lift_y = state.slots[0].icon_lift.get()[1];
    assert!(
        lift_y < -5.0,
        "expected visible upward parabolic launch bounce after idle gap, got lift_y={lift_y}"
    );

    state.stop_bounce(0);
    assert!(!state.has_active_bounce());
    assert!((state.slots[0].icon_lift.get()[1]).abs() < 1e-4);
}

#[test]
fn menubar_collapsing_tray_overflow_clears_unpromoted_screen_rects() {
    use std::sync::Mutex;

    let cleared = Arc::new(Mutex::new(Vec::new()));
    let cleared_cb = Arc::clone(&cleared);
    let mut state = MenuBarState {
        tray_items: vec![
            TrayIconViewItem::new("promoted:wechat", "WeChat").with_promoted(true),
            TrayIconViewItem::new("overflow:todesk", "ToDesk").with_promoted(false),
        ],
        tray_expanded: true,
        ..MenuBarState::default()
    };
    state.callbacks.on_tray_rect = Some(Arc::new(move |id_opt, rect| {
        if let Some(id) = id_opt {
            cleared_cb.lock().unwrap().push((id.to_string(), rect));
        }
    }));
    state
        .tray_rects
        .insert("promoted:wechat".into(), [1200.0, 2.0, 24.0, 24.0]);
    state
        .tray_rects
        .insert("overflow:todesk".into(), [1160.0, 2.0, 24.0, 24.0]);
    state.tray_anchors.insert("promoted:wechat".into(), 1212.0);
    state.tray_anchors.insert("overflow:todesk".into(), 1172.0);

    // Collapse expanded tray -> unpromoted rect must be purged and reported as `[0.0; 4]`
    // while promoted icon rect remains intact!
    let _ = state.toggle_tray_expanded(1.0);
    assert!(!state.tray_expanded);
    assert!(state.tray_rects.contains_key("promoted:wechat"));
    assert!(!state.tray_rects.contains_key("overflow:todesk"));
    assert!(!state.tray_anchors.contains_key("overflow:todesk"));

    let events = cleared.lock().unwrap().clone();
    assert_eq!(events, vec![("overflow:todesk".to_string(), [0.0; 4])]);
}

#[test]
fn menubar_wallpaper_polarity_transitions_smoothly_and_snaps_under_reduce_motion() {
    let _guard = crate::menubar::TRIGGER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let static_light = MenuBarState {
        light_wallpaper_top: true,
        ..Default::default()
    };
    assert_eq!(static_light.effective_light_wallpaper_blend(), 1.0);
    assert!(!static_light.polarity_animating());

    let mut rt = rune::Runtime::new(
        MenuBarState {
            active_app_name: "Finder".into(),
            ..Default::default()
        },
        crate::menubar::menubar_view,
        (1280.0, 28.0),
        rune::Env::new(true, 1.0),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    assert!(
        !rt.frame(1.0 / 60.0),
        "settled MenuBar must emit 0 idle wakeups"
    );

    // Runtime flip from dark wallpaper to bright wallpaper arms ~280ms smooth interpolation.
    rt.update(|st, tx| {
        assert!(st.update_wallpaper_top_contrast_for_luma(0.85));
        assert!(st.polarity_animating());
        tx.wake_after(std::time::Duration::ZERO);
    });
    for _ in 0..7 {
        rt.frame(1.0 / 60.0);
    }
    let mid_blend = rt.state.effective_light_wallpaper_blend();
    assert!(
        (0.20..=0.80).contains(&mid_blend),
        "mid-transition blend should be smooth intermediate value, got {mid_blend}"
    );
    assert!(rt.state.polarity_animating());

    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.effective_light_wallpaper_blend(), 1.0);
    assert!(!rt.state.polarity_animating());
    assert!(
        !rt.frame(1.0 / 60.0),
        "after polarity settles MenuBar must return to 0 idle wakeups"
    );

    // Under Reduce Motion, flipping back snaps immediately with zero transition frames.
    rt.update(|st, _| {
        st.reduce_motion = true;
        assert!(!st.update_wallpaper_top_contrast_for_luma(0.10));
    });
    assert!(!rt.state.polarity_animating());
    assert_eq!(rt.state.effective_light_wallpaper_blend(), 0.0);
}

#[test]
fn dock_presence_entrance_exit_converges_to_zero_wakeups_and_excludes_leaving_hits() {
    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    p0.is_running = true;
    let mut p1 = DockItemState::new("p1", "Notes");
    p1.is_pinned = true;

    let state = DockState::new(
        vec![p0.clone(), p1.clone()],
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    assert!(!state.is_animating());

    let mut rt = rune::Runtime::new(
        state,
        crate::dock::dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);
    assert!(!rt.frame(1.0 / 60.0), "settled dock must emit 0 idle wakeups");

    // Launch a new unpinned app -> starts at presence == 0.0 without displacing pinned indices.
    let mut u0 = DockItemState::new("u0", "Calculator");
    u0.is_pinned = false;
    u0.is_running = true;
    rt.update(|s, _| s.set_items(vec![p0.clone(), p1.clone(), u0.clone()]));
    assert_eq!(rt.state.items[0].app_id, "p0");
    assert_eq!(rt.state.items[1].app_id, "p1");
    assert_eq!(rt.state.slot_presence(0), 1.0);
    assert_eq!(rt.state.slot_presence(1), 1.0);
    assert_eq!(rt.state.slot_presence(2), 0.0);
    assert!(!rt.state.is_slot_leaving(2));
    assert!(rt.state.is_animating());

    // Step smoothly until settled.
    let mut mid_seen = false;
    for _ in 0..180 {
        rt.frame(1.0 / 60.0);
        let p = rt.state.slot_presence(2);
        if p > 0.1 && p < 0.9 {
            mid_seen = true;
        }
        if !rt.state.is_animating() {
            break;
        }
    }
    assert!(mid_seen, "expected intermediate presence animation frames");
    assert_eq!(rt.state.slot_presence(2), 1.0);
    assert!(!rt.state.is_animating());
    assert_eq!(rt.wake_deadline(), None);
    // Allow Rune's 100ms `STATIC_SCALE_SETTLE` debounce for `live_scale` crisp rasterization
    // to finalize, then verify exact 0 idle wakeups!
    for _ in 0..10 {
        if !rt.frame(1.0 / 60.0) {
            break;
        }
    }
    assert!(
        !rt.frame(1.0 / 60.0),
        "settled entrance transition must return to 0 idle wakeups"
    );

    // Close unpinned app -> retained in-place as `leaving = true` tombstone and excluded from hit-testing.
    rt.update(|s, _| s.set_items(vec![p0.clone(), p1.clone()]));
    assert_eq!(rt.state.items.len(), 3);
    assert_eq!(rt.state.live_item_count(), 2);
    assert!(rt.state.is_slot_leaving(2));
    assert!(rt.state.is_animating());

    // Leaving slot must be ignored by drop highlight, hover, and click hit-tests.
    let leaving_x = rt.state.slot_anchor_x_dip(2);
    let rest_y = rt.state.current_resting_bounds().y + 24.0;
    assert_ne!(rt.state.hit_test_slot_dip(leaving_x, rest_y), Some(2));
    assert_ne!(rt.state.hit_test_app_id_dip(leaving_x, rest_y), Some("u0"));
    rt.state.set_drag_drop_hover_index(Some(2));
    assert_eq!(rt.state.drag_drop_hover_index, None);
    rt.state.set_hover_window_x(Some(leaving_x));
    assert_ne!(rt.state.hovered_index, Some(2));
    rt.state.on_pointer_leave();
    rt.state.snap_fisheye_envelope(0.0);

    // Advance until leaving tombstone falls below 0.02 and is pruned.
    for _ in 0..180 {
        rt.frame(1.0 / 60.0);
        if !rt.state.is_animating() {
            break;
        }
    }
    assert_eq!(rt.state.items.len(), 2, "leaving tombstone must be pruned once < 0.02");
    assert!(!rt.state.is_animating());
    for _ in 0..10 {
        if !rt.frame(1.0 / 60.0) {
            break;
        }
    }
    assert!(
        !rt.frame(1.0 / 60.0),
        "settled exit transition must return to 0 idle wakeups"
    );
}

#[test]
fn dock_presence_reduce_motion_snaps_instantly_without_intermediate_frames() {
    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    let mut u0 = DockItemState::new("u0", "Terminal");
    u0.is_pinned = false;
    u0.is_running = true;

    let mut state = DockState::new(
        vec![p0.clone()],
        DockCallbacks::default(),
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_reduce_motion(true);

    state.set_items(vec![p0.clone(), u0]);
    assert_eq!(state.items.len(), 2);
    assert_eq!(state.slot_presence(1), 1.0);
    assert!(!state.is_slot_leaving(1));
    assert!(!state.is_animating());

    state.set_items(vec![p0]);
    assert_eq!(state.items.len(), 1, "Reduce Motion must remove departing slot immediately");
    assert!(!state.is_animating());
}

#[test]
fn dock_drag_threshold_clamping_swap_cancel_and_click_arbitration() {
    use std::sync::Mutex;

    let captures = Arc::new(Mutex::new(Vec::<bool>::new()));
    let captures_cb = Arc::clone(&captures);
    let reorders = Arc::new(Mutex::new(Vec::<(usize, usize, String)>::new()));
    let reorders_cb = Arc::clone(&reorders);
    let unpins = Arc::new(Mutex::new(Vec::<String>::new()));
    let unpins_cb = Arc::clone(&unpins);

    let make_item = |id: &str, pinned: bool, running: bool| {
        let mut it = DockItemState::new(id, id);
        it.is_pinned = pinned;
        it.is_running = running;
        it
    };
    let items = vec![
        make_item("p0", true, true),
        make_item("p1", true, true),
        make_item("p2", true, false),
        make_item("u0", false, true),
        make_item("u1", false, true),
    ];

    let mut state = DockState::new(
        items,
        DockCallbacks {
            on_drag_capture_changed: Some(Arc::new(move |active| {
                captures_cb.lock().unwrap().push(active);
            })),
            on_reorder_pin: Some(Arc::new(move |from, to, id| {
                reorders_cb.lock().unwrap().push((from, to, id.to_string()));
            })),
            on_unpin_drag_out: Some(Arc::new(move |id| {
                unpins_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let rest = state.current_resting_bounds();
    let mid_y = rest.y + 30.0;
    let p0_x = state.slot_anchor_x_dip(0);

    // 1. Movement <= 8.0 DIP MUST NOT enter drag mode -> normal click preserved.
    assert!(state.on_pointer_down_drag(p0_x, mid_y));
    assert!(!state.on_pointer_move_drag(p0_x + 8.0, mid_y));
    assert!(!state.is_dragging());
    assert!(captures.lock().unwrap().is_empty());
    assert_eq!(state.on_pointer_up_drag(), DockDragOutcome::NotDragged);
    assert!(!state.take_suppressed_click());

    // 2. Movement > 8.0 DIP activates drag, suppresses tooltip, swaps across pinned midpoints,
    //    and clamps strictly within 0..pinned_count (never touching u0, u1, or Trash).
    state.set_hover_window_x(Some(p0_x));
    assert!(state.is_tooltip_visible());

    assert!(state.on_pointer_down_drag(p0_x, mid_y));
    assert!(state.on_pointer_move_drag(p0_x + 9.0, mid_y));
    assert!(state.is_dragging());
    assert!(!state.is_tooltip_visible(), "tooltip must stay suppressed during drag");
    assert_eq!(*captures.lock().unwrap(), vec![true]);

    // Drag far right past unpinned u1 & Recycle Bin -> clamps strictly at index 2 (pinned_count - 1).
    let trash_x = state.slot_anchor_x_dip(5);
    assert!(state.on_pointer_move_drag(trash_x + 30.0, mid_y));
    assert_eq!(state.active_drag_slot_index(), Some(2));
    let ids: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
    assert_eq!(ids, vec!["p1", "p2", "p0", "u0", "u1"]);
    // Zero mid-drag persistence calls.
    assert!(reorders.lock().unwrap().is_empty());

    // Release commits single atomic reorder callback & suppresses synthetic click activation.
    let outcome = state.on_pointer_up_drag();
    assert_eq!(
        outcome,
        DockDragOutcome::Reordered {
            app_id: "p0".to_string(),
            from_index: 0,
            to_index: 2,
        }
    );
    assert_eq!(*captures.lock().unwrap(), vec![true, false]);
    assert_eq!(*reorders.lock().unwrap(), vec![(0, 2, "p0".to_string())]);
    assert!(unpins.lock().unwrap().is_empty());
    assert!(
        state.take_suppressed_click(),
        "releasing an active drag must suppress click activation"
    );

    // Step smooth sibling drag-slide animations to settle cleanly back to 0.0 before next drag.
    for _ in 0..60 {
        if !state.step_animations(1.0 / 60.0) {
            break;
        }
    }
    assert!(!state.is_animating());

    // 3. Cancelling a mid-drag gesture restores pre-drag order with zero persistence writes.
    reorders.lock().unwrap().clear();
    let new_p1_x = state.slot_anchor_x_dip(0); // p1 is now at slot 0
    let new_p2_x = state.slot_anchor_x_dip(1);
    assert!(state.on_pointer_down_drag(new_p1_x, mid_y));
    assert!(state.on_pointer_move_drag(new_p2_x + 12.0, mid_y));
    assert_eq!(state.items[1].app_id, "p1");
    state.cancel_drag();
    assert!(!state.is_dragging());
    assert_eq!(state.items[0].app_id, "p1");
    assert_eq!(state.items[1].app_id, "p2");
    assert!(reorders.lock().unwrap().is_empty());

    // 4. Unpinned running apps record a drag-to-pin candidate (never a pinned reorder); a plain
    //    press-release stays a normal click.
    let u0_x = state.slot_anchor_x_dip(3);
    assert!(state.on_pointer_down_drag(u0_x, mid_y));
    assert!(matches!(
        state.drag.phase,
        DockDragPhase::Pending {
            from_unpinned: true,
            ..
        }
    ));
    assert_eq!(state.on_pointer_up_drag(), DockDragOutcome::NotDragged);
    assert!(!state.is_drag_pending_or_active());
}

fn drag_to_pin_fixture(
    pins: Arc<std::sync::Mutex<Vec<(String, usize)>>>,
    reorders: Arc<std::sync::Mutex<Vec<(usize, usize, String)>>>,
) -> DockState {
    let make_item = |id: &str, pinned: bool, running: bool| {
        let mut it = DockItemState::new(id, id);
        it.is_pinned = pinned;
        it.is_running = running;
        it
    };
    DockState::new(
        vec![
            make_item("p0", true, true),
            make_item("p1", true, false),
            make_item("p2", true, false),
            make_item("u0", false, true),
            make_item("u1", false, false),
        ],
        DockCallbacks {
            on_pin_drag_in: Some(Arc::new(move |id, to| {
                pins.lock().unwrap().push((id.to_string(), to));
            })),
            on_reorder_pin: Some(Arc::new(move |from, to, id| {
                reorders.lock().unwrap().push((from, to, id.to_string()));
            })),
            ..Default::default()
        },
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    )
}

fn dock_ids(state: &DockState) -> Vec<&str> {
    state.items.iter().map(|i| i.app_id.as_str()).collect()
}

#[test]
fn dock_drag_recent_app_into_pinned_zone_previews_and_pins_at_drop_slot() {
    use std::sync::Mutex;

    let pins = Arc::new(Mutex::new(Vec::<(String, usize)>::new()));
    let reorders = Arc::new(Mutex::new(Vec::<(usize, usize, String)>::new()));
    let mut state = drag_to_pin_fixture(Arc::clone(&pins), Arc::clone(&reorders));
    let mid_y = state.current_resting_bounds().y + 30.0;
    let p0_x = state.slot_anchor_x_dip(0);
    let p1_x = state.slot_anchor_x_dip(1);
    let u1_x = state.slot_anchor_x_dip(4);

    // Activating inside the running/recent zone does not touch the pinned zone yet.
    assert!(state.on_pointer_down_drag(u1_x, mid_y));
    assert!(state.on_pointer_move_drag(u1_x - 12.0, mid_y));
    assert!(state.is_dragging());
    assert_eq!(dock_ids(&state), vec!["p0", "p1", "p2", "u0", "u1"]);
    assert_eq!(state.pinned_count(), 3);

    // Crossing the pinned divider previews the icon between p0 and p1; siblings glide apart.
    let drop_x = 0.5 * (p0_x + p1_x);
    assert!(state.on_pointer_move_drag(drop_x, mid_y));
    assert_eq!(dock_ids(&state), vec!["p0", "u1", "p1", "p2", "u0"]);
    assert!(state.items[1].is_pinned, "dragged recent app previews as pinned");
    assert_eq!(state.active_drag_slot_index(), Some(1));
    assert!(state.has_active_drag_slide(), "shifted siblings must glide, not jump");

    // A tracker refresh mid-drag (still reporting the app unpinned) keeps the preview.
    let mut refreshed: Vec<DockItemState> = ["p0", "p1", "p2", "u0", "u1"]
        .iter()
        .map(|id| {
            let mut it = DockItemState::new(*id, *id);
            it.is_pinned = id.starts_with('p');
            it
        })
        .collect();
    refreshed[3].is_running = true;
    state.set_items(refreshed);
    assert!(state.is_dragging());
    assert_eq!(dock_ids(&state), vec!["p0", "u1", "p1", "p2", "u0"]);
    assert_eq!(state.active_drag_slot_index(), Some(1));

    // Release persists exactly once at live pinned slot 1 and never as a pinned reorder.
    assert!(pins.lock().unwrap().is_empty(), "zero mid-drag persistence");
    assert_eq!(
        state.on_pointer_up_drag(),
        DockDragOutcome::Pinned {
            app_id: "u1".to_string(),
            to_index: 1,
        }
    );
    assert_eq!(*pins.lock().unwrap(), vec![("u1".to_string(), 1)]);
    assert!(reorders.lock().unwrap().is_empty());
    assert!(state.take_suppressed_click());
}

#[test]
fn dock_drag_running_app_back_out_of_pinned_zone_or_cancel_restores_slot() {
    use std::sync::Mutex;

    let pins = Arc::new(Mutex::new(Vec::<(String, usize)>::new()));
    let reorders = Arc::new(Mutex::new(Vec::<(usize, usize, String)>::new()));
    let mut state = drag_to_pin_fixture(Arc::clone(&pins), Arc::clone(&reorders));
    let mid_y = state.current_resting_bounds().y + 30.0;
    let p0_x = state.slot_anchor_x_dip(0);
    let u0_x = state.slot_anchor_x_dip(3);
    let trash_x = state.slot_anchor_x_dip(5);

    // Into the pinned zone (leftmost slot), then back out past the pinned zone.
    assert!(state.on_pointer_down_drag(u0_x, mid_y));
    assert!(state.on_pointer_move_drag(p0_x - 4.0, mid_y));
    assert_eq!(dock_ids(&state), vec!["u0", "p0", "p1", "p2", "u1"]);
    assert!(state.on_pointer_move_drag(trash_x, mid_y));
    assert_eq!(dock_ids(&state), vec!["p0", "p1", "p2", "u0", "u1"]);
    assert!(!state.items[3].is_pinned);
    assert_eq!(state.on_pointer_up_drag(), DockDragOutcome::CancelledOrNoOp);
    assert!(pins.lock().unwrap().is_empty());

    for _ in 0..120 {
        if !state.step_animations(1.0 / 60.0) {
            break;
        }
    }

    // Cancelling (Escape / capture loss) while previewed restores the original order too.
    let u0_x = state.slot_anchor_x_dip(3);
    assert!(state.on_pointer_down_drag(u0_x, mid_y));
    assert!(state.on_pointer_move_drag(p0_x - 4.0, mid_y));
    assert!(state.items[0].is_pinned);
    state.cancel_drag();
    assert!(!state.is_drag_pending_or_active());
    assert_eq!(dock_ids(&state), vec!["p0", "p1", "p2", "u0", "u1"]);
    assert_eq!(state.pinned_count(), 3);
    assert!(pins.lock().unwrap().is_empty());
    assert!(reorders.lock().unwrap().is_empty());
}

#[test]
fn dock_drag_out_threshold_opacity_cancel_unpin_and_reduce_motion_snap() {
    use std::sync::Mutex;

    let unpins = Arc::new(Mutex::new(Vec::<String>::new()));
    let unpins_cb = Arc::clone(&unpins);

    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    p0.is_running = true;
    let mut p1 = DockItemState::new("p1", "Safari");
    p1.is_pinned = true;
    p1.is_running = true;

    let mut state = DockState::new(
        vec![p0, p1],
        DockCallbacks {
            on_unpin_drag_out: Some(Arc::new(move |id| {
                unpins_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let rest = state.current_resting_bounds();
    let mid_y = rest.y + 30.0;
    let p1_x = state.slot_anchor_x_dip(1);

    // Drag above `rest.y - 60.0 DIP` -> pending_unpin == true, alpha == 0.45.
    assert!(state.on_pointer_down_drag(p1_x, mid_y));
    assert!(state.on_pointer_move_drag(p1_x, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 5.0));
    assert!(state.is_drag_pending_unpin());
    let (_, _, _, alpha, pending) = state.drag_overlay_geometry().expect("overlay");
    assert!(pending);
    assert!((alpha - DOCK_DRAG_OUT_ALPHA).abs() < 1e-4);

    // Returning below threshold restores full opacity and cancels unpin on release.
    assert!(state.on_pointer_move_drag(p1_x, rest.y - 30.0));
    assert!(!state.is_drag_pending_unpin());
    let (_, _, _, alpha_back, pending_back) = state.drag_overlay_geometry().expect("overlay");
    assert!(!pending_back);
    assert!((alpha_back - 1.0).abs() < 1e-4);
    assert_eq!(state.on_pointer_up_drag(), DockDragOutcome::CancelledOrNoOp);
    assert!(unpins.lock().unwrap().is_empty());

    // Dragging above threshold and releasing triggers unpin.
    assert!(state.on_pointer_down_drag(p1_x, mid_y));
    assert!(state.on_pointer_move_drag(p1_x, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 10.0));
    assert_eq!(
        state.on_pointer_up_drag(),
        DockDragOutcome::Unpinned {
            app_id: "p1".to_string(),
            origin_index: 1,
        }
    );
    assert_eq!(*unpins.lock().unwrap(), vec!["p1".to_string()]);

    // Reduce Motion: sibling icons snap immediately without horizontal slide offset.
    state.set_reduce_motion(true);
    let p0_x = state.slot_anchor_x_dip(0);
    let p1_x_now = state.slot_anchor_x_dip(1);
    assert!(state.on_pointer_down_drag(p0_x, mid_y));
    assert!(state.on_pointer_move_drag(p1_x_now + 6.0, mid_y));
    assert_eq!(state.items[0].app_id, "p1");
    assert_eq!(state.items[1].app_id, "p0");
    assert_eq!(state.slots[0].drag_shift_x, 0.0);
    assert!(!state.is_animating());
}

#[test]
fn dock_drag_set_items_preserves_multi_unpinned_order_and_in_flight_pinned_preview() {
    let make_item = |id: &str, pinned: bool, running: bool| {
        let mut it = DockItemState::new(id, id);
        it.is_pinned = pinned;
        it.is_running = running;
        it
    };
    let items = vec![
        make_item("p0", true, true),
        make_item("p1", true, true),
        make_item("p2", true, false),
        make_item("u0", false, true),
        make_item("u1", false, true),
        make_item("u2", false, true),
        make_item("u3", false, true),
    ];
    let mut state = DockState::new(
        items,
        DockCallbacks::default(),
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let rest = state.current_resting_bounds();
    let mid_y = rest.y + 30.0;
    let p0_x = state.slot_anchor_x_dip(0);
    let p2_x = state.slot_anchor_x_dip(2);

    // Drag p0 right to slot 2 -> live preview order [p1, p2, p0, u0, u1, u2, u3].
    assert!(state.on_pointer_down_drag(p0_x, mid_y));
    assert!(state.on_pointer_move_drag(p2_x + 12.0, mid_y));
    let ids_before: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
    assert_eq!(ids_before, vec!["p1", "p2", "p0", "u0", "u1", "u2", "u3"]);

    // Background WindowTracker refresh arrives mid-drag with original PinStore order + a new u4.
    let mut refreshed = vec![
        make_item("p0", true, true),
        make_item("p1", true, true),
        make_item("p2", true, true),
        make_item("u0", false, true),
        make_item("u1", false, true),
        make_item("u2", false, true),
        make_item("u3", false, true),
        make_item("u4", false, true),
    ];
    refreshed[0].unread_count = 5;
    state.set_items(refreshed);

    let ids_after: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
    assert_eq!(
        ids_after,
        vec!["p1", "p2", "p0", "u0", "u1", "u2", "u3", "u4"],
        "mid-drag set_items must preserve pinned preview AND exact unpinned first_seen_seq order"
    );
    assert_eq!(state.items[2].unread_count, 5);
    assert_eq!(state.active_drag_slot_index(), Some(2));
}

#[test]
fn dock_drag_tombstone_prune_mid_drag_cancel_and_pending_unpin_rollback() {
    use std::sync::Mutex;

    let reorders = Arc::new(Mutex::new(Vec::<(usize, usize, String)>::new()));
    let reorders_cb = Arc::clone(&reorders);
    let unpins = Arc::new(Mutex::new(Vec::<String>::new()));
    let unpins_cb = Arc::clone(&unpins);

    let make_item = |id: &str, pinned: bool, running: bool| {
        let mut it = DockItemState::new(id, id);
        it.is_pinned = pinned;
        it.is_running = running;
        it
    };

    // 1. Leading leaving tombstone at index 0 is pruned mid-drag -> reorder reports exact live
    //    pinned indices (from_index = 0, to_index = 1) with zero index drift or panic.
    let mut state = DockState::new(
        vec![
            make_item("departing", true, false),
            make_item("p0", true, true),
            make_item("p1", true, true),
            make_item("p2", true, false),
            make_item("u0", false, true),
        ],
        DockCallbacks {
            on_reorder_pin: Some(Arc::new(move |from, to, id| {
                reorders_cb.lock().unwrap().push((from, to, id.to_string()));
            })),
            on_unpin_drag_out: Some(Arc::new(move |id| {
                unpins_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_items(vec![
        make_item("p0", true, true),
        make_item("p1", true, true),
        make_item("p2", true, false),
        make_item("u0", false, true),
    ]);
    assert!(state.is_slot_leaving(0), "departing item should stay as leading tombstone");
    assert_eq!(state.items[1].app_id, "p0");

    let rest = state.current_resting_bounds();
    let mid_y = rest.y + 30.0;
    let p0_x = state.slot_anchor_x_dip(1);
    let p1_x = state.slot_anchor_x_dip(2);
    assert!(state.on_pointer_down_drag(p0_x, mid_y));
    assert!(state.on_pointer_move_drag(p1_x + 10.0, mid_y));
    assert_eq!(state.active_drag_slot_index(), Some(2));

    // Step animations mid-drag until leading tombstone falls below 0.02 and is pruned!
    for _ in 0..120 {
        state.step_animations(1.0 / 60.0);
        if !state.is_slot_leaving(0) {
            break;
        }
    }
    assert_eq!(state.items.len(), 4);
    assert_eq!(state.active_drag_slot_index(), Some(1));
    assert_eq!(state.items[1].app_id, "p0");

    let outcome = state.on_pointer_up_drag();
    assert_eq!(
        outcome,
        DockDragOutcome::Reordered {
            app_id: "p0".to_string(),
            from_index: 0,
            to_index: 1,
        }
    );
    assert_eq!(*reorders.lock().unwrap(), vec![(0, 1, "p0".to_string())]);

    // 2. Leading tombstone present during cancel_drag -> restores live pinned order without
    //    touching the leaving tombstone or unpinned apps.
    reorders.lock().unwrap().clear();
    state.set_items(vec![
        make_item("p0", true, true),
        make_item("p2", true, false),
        make_item("u0", false, true),
    ]);
    assert!(state.is_slot_leaving(0), "p1 at index 0 should be leaving tombstone");
    let p0_x2 = state.slot_anchor_x_dip(1);
    let p2_x2 = state.slot_anchor_x_dip(2);
    assert!(state.on_pointer_down_drag(p0_x2, mid_y));
    assert!(state.on_pointer_move_drag(p2_x2 + 10.0, mid_y));
    assert_eq!(state.items[2].app_id, "p0");
    state.cancel_drag();
    assert!(state.is_slot_leaving(0), "tombstone must remain untouched on cancel_drag");
    assert_eq!(state.items[1].app_id, "p0");
    assert_eq!(state.items[2].app_id, "p2");
    assert_eq!(state.items[3].app_id, "u0");
    assert!(reorders.lock().unwrap().is_empty());

    // Settle tombstone cleanly.
    for _ in 0..120 {
        if !state.step_animations(1.0 / 60.0) {
            break;
        }
    }
    assert_eq!(state.items.len(), 3);

    // 3. pending_unpin release rolls back any temporary horizontal swap before firing unpin.
    let p0_x3 = state.slot_anchor_x_dip(0);
    let p2_x3 = state.slot_anchor_x_dip(1);
    assert!(state.on_pointer_down_drag(p0_x3, mid_y));
    assert!(state.on_pointer_move_drag(p2_x3 + 10.0, mid_y));
    assert_eq!(state.items[1].app_id, "p0");
    assert!(state.on_pointer_move_drag(p2_x3 + 10.0, rest.y - DOCK_DRAG_OUT_THRESHOLD_DIP - 10.0));
    assert!(state.is_drag_pending_unpin());
    let unpin_outcome = state.on_pointer_up_drag();
    assert_eq!(
        unpin_outcome,
        DockDragOutcome::Unpinned {
            app_id: "p0".to_string(),
            origin_index: 0,
        }
    );
    let rolled_back: Vec<&str> = state.items.iter().map(|i| i.app_id.as_str()).collect();
    assert_eq!(
        rolled_back,
        vec!["p0", "p2", "u0"],
        "pending_unpin release must roll back temporary horizontal preview swap"
    );
    assert_eq!(*unpins.lock().unwrap(), vec!["p0".to_string()]);
    assert!(reorders.lock().unwrap().is_empty());
}

#[test]
fn dock_scale_metrics_respects_explicit_monitor_width_over_bucketed_window_width() {
    let items: Vec<DockItemState> = (0..10)
        .map(|i| DockItemState::new(format!("app-{i}"), format!("App {i}")))
        .collect();
    // Bucketed window width momentarily smaller than 10-app resting pill (~575 DIP),
    // while explicit monitor width is 1920 DIP -> must NOT prematurely auto-shrink!
    let mut state = DockState::new(
        items,
        DockCallbacks::default(),
        (512.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_monitor_width_dip(1920.0);
    assert!(!state.scale_metrics().is_shrunk);
    assert_eq!(state.effective_icon_dip(), DOCK_ICON_BASE_SIZE_DIP);

    // When monitor width itself is narrow (e.g. 520 DIP), auto-shrink engages strictly against monitor_width_dip.
    state.set_monitor_width_dip(520.0);
    assert!(state.scale_metrics().is_shrunk);
    assert!(state.effective_icon_dip() < DOCK_ICON_BASE_SIZE_DIP);
    assert!(state.effective_icon_dip() >= DOCK_MIN_ICON_SIZE_DIP);
}

#[test]
fn dock_p1_three_zones_dual_dividers_downloads_stack_and_drop_rejection() {
    use std::sync::Mutex;

    let dl_clicks = Arc::new(Mutex::new(Vec::<bool>::new()));
    let dl_clicks_cb = Arc::clone(&dl_clicks);

    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    p0.is_running = true;
    let mut p1 = DockItemState::new("p1", "Notes");
    p1.is_pinned = true;
    let r0 = DockItemState::new_recent("r0", "Paint");
    assert!(r0.is_recent());
    let mut u0 = DockItemState::new("u0", "Calculator");
    u0.is_running = true;

    let mut state = DockState::new(
        vec![p0, p1, r0, u0],
        DockCallbacks {
            on_downloads_stack_click: Some(Arc::new(move |is_right, _x| {
                dl_clicks_cb.lock().unwrap().push(is_right);
            })),
            ..Default::default()
        },
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.set_downloads_stack(DownloadsStackViewState::enabled(r"C:\Users\Demo\Downloads"));

    assert_eq!(state.downloads_stack_slot_index(), Some(4));
    assert_eq!(state.recycle_bin_slot_index(), 5);
    assert_eq!(state.total_slot_count(), 6);
    assert_eq!(state.layout_config().divider_count(4), 2);
    assert!(state.is_slot_recent(2));
    assert!(!state.is_slot_recent(0));

    // File drops MUST be accepted on live app slots & Recycle Bin, and strictly rejected on Downloads Stack.
    assert!(state.accepts_file_drop_at_slot(0));
    assert!(state.accepts_file_drop_at_slot(5));
    assert!(!state.accepts_file_drop_at_slot(4));
    state.set_drag_drop_hover_index(Some(4));
    assert_eq!(state.drag_drop_hover_index, None);
    state.set_drag_drop_hover_index(Some(5));
    assert_eq!(state.drag_drop_hover_index, Some(5));

    // Downloads Stack cannot initiate pinned drag-reorder.
    let dl_x = state.slot_anchor_x_dip(4);
    let mid_y = state.current_resting_bounds().y + 30.0;
    assert!(!state.on_pointer_down_drag(dl_x, mid_y));
    assert!(!state.is_drag_pending_or_active());

    // Render in Rune runtime: verify BOTH dividers, Downloads Stack button, and left/right click callbacks.
    let mut rt = rune::Runtime::new(
        state,
        crate::dock::dock_view,
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.presented("dock-divider-pinned").is_some());
    assert!(rt.presented("dock-divider").is_some());
    assert!(rt.presented("dock-btn-downloads-stack").is_some());
    assert!(rt.presented("dock-btn-recycle-bin").is_some());

    let (bx, by) = rt.find("dock-btn-downloads-stack").expect("dl btn");
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(1.0 / 60.0);
    rt.secondary_down(bx, by);
    rt.secondary_up(bx, by);
    rt.frame(1.0 / 60.0);
    assert_eq!(*dl_clicks.lock().unwrap(), vec![false, true]);

    // Disabling Downloads Stack removes its slot cleanly without touching pinned apps or Trash.
    rt.update(|s, tx| {
        s.set_downloads_stack_enabled(false);
        tx.instant();
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.downloads_stack_slot_index(), None);
    assert_eq!(rt.state.recycle_bin_slot_index(), 4);
    assert!(rt.find("dock-btn-downloads-stack").is_none());
    assert!(rt.presented("dock-btn-downloads-stack").is_none());
    assert!(rt.presented("dock-btn-recycle-bin").is_some());
}

#[test]
fn dock_p1_recent_app_promotes_in_place_without_slot_jump_or_fade_pop() {
    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    p0.is_running = true;
    let r0 = DockItemState::new_recent("r0", "Notepad");
    let r1 = DockItemState::new_recent("r1", "Paint");

    let mut state = DockState::new(
        vec![p0.clone(), r0.clone(), r1.clone()],
        DockCallbacks::default(),
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    assert!(!state.items[1].is_running);
    assert_eq!(state.slot_presence(1), 1.0);

    // Promote r0 in place via `set_items` (same app_id, now is_running = true).
    let mut r0_running = r0;
    r0_running.is_running = true;
    state.set_items(vec![p0, r0_running, r1]);
    assert_eq!(state.items.len(), 3);
    assert_eq!(state.items[1].app_id, "r0");
    assert!(state.items[1].is_running);
    assert_eq!(
        state.slot_presence(1),
        1.0,
        "in-place Recent -> Running promotion must keep presence == 1.0 without fade-in pop"
    );
    assert!(!state.is_animating());
}

#[test]
fn dock_p1_sizing_magnify_1_0_and_running_dot_luma_hysteresis() {
    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    p0.is_running = true;
    let mut p1 = DockItemState::new("p1", "Notes");
    p1.is_pinned = true;
    p1.is_running = true;

    let mut state = DockState::new(
        vec![p0, p1],
        DockCallbacks::default(),
        (1000.0, 220.0),
    );

    // Configurable size 32..=72 DIP + dynamic window height formula.
    state.set_base_icon_size_dip(72.0);
    state.set_max_scale(1.48);
    assert_eq!(state.effective_icon_dip(), 72.0);
    assert!((state.current_pill_height_dip() - 92.0).abs() < 1e-4);
    assert!(
        (state.recommended_window_height_dip() - compute_dock_window_height_dip(72.0, 1.48))
            .abs()
            < 1e-3
    );

    state.set_base_icon_size_dip(32.0);
    state.set_max_scale(1.0);
    assert_eq!(state.effective_icon_dip(), 32.0);
    assert!((state.current_pill_height_dip() - 52.0).abs() < 1e-4);
    assert!((state.recommended_window_height_dip() - 128.0).abs() < 1e-3);

    // Hovering at max_scale = 1.0 keeps icons at 1.0x with zero capsule expansion while tooltip still appears.
    let rest_w = state.current_resting_bounds().width;
    let p0_x = state.slot_anchor_x_dip(0);
    state.set_hover_window_x(Some(p0_x));
    state.snap_fisheye_envelope(1.0);
    assert!((state.current_animated_bounds().width - rest_w).abs() < 1e-3);
    assert!((state.slots[0].scale.get() - 1.0).abs() < 1e-4);
    assert!(state.is_tooltip_visible());

    // Wallpaper luminance hysteresis (> 0.53 -> true, <= 0.45 -> false).
    assert!(!state.use_dark_running_dots);
    assert!(!state.update_running_dot_contrast_for_luma(0.53));
    assert!(state.update_running_dot_contrast_for_luma(0.54));
    assert!(state.update_running_dot_contrast_for_luma(0.49));
    assert!(state.update_running_dot_contrast_for_luma(0.46));
    assert!(!state.update_running_dot_contrast_for_luma(0.45));
    assert!(!state.update_running_dot_contrast_for_luma(0.50));
}

#[test]
fn dock_p1_attention_bounce_five_hops_finish_after_hop_and_suppression() {
    let mut active_app = DockItemState::new("active", "Active");
    active_app.is_pinned = true;
    active_app.is_running = true;
    active_app.is_active = true;

    let mut bg_app = DockItemState::new("bg", "Mail");
    bg_app.is_pinned = true;
    bg_app.is_running = true;
    bg_app.is_active = false;

    let mut state = DockState::new(
        vec![active_app, bg_app],
        DockCallbacks::default(),
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );

    // Suppressed for active foreground app.
    assert!(!state.start_attention_bounce(0));
    assert!(!state.has_active_bounce());

    // Starts cleanly for background app: 5 hops of (0.58s sine hop + 0.55s pause, 1.13s cycle).
    assert!(state.start_attention_bounce(1));
    assert!(state.has_active_bounce());
    // Anchor lazily at t = 10.0.
    assert!(state.step_animations_at(1.0 / 60.0, 10.0));
    // Hop 1 peak at t = 10.29 -> ~ -18.0 DIP.
    assert!(state.step_animations_at(1.0 / 60.0, 10.29));
    assert!((state.slots[1].icon_lift.get()[1] + 18.0).abs() < 0.2);
    // Pause between Hop 1 and Hop 2 at t = 10.80 -> exact 0.0 DIP.
    assert!(state.step_animations_at(1.0 / 60.0, 10.80));
    assert!(state.slots[1].icon_lift.get()[1].abs() < 1e-4);
    // Hop 5 peak at t = 14.81 (4 * 1.13 + 0.29 = 4.81) -> ~ -18.0 DIP.
    assert!(state.step_animations_at(1.0 / 60.0, 14.81));
    assert!((state.slots[1].icon_lift.get()[1] + 18.0).abs() < 0.2);
    // After 5th hop finishes at t = 15.15 (4 * 1.13 + 0.58 = 5.10) -> settles cleanly to 0 idle wakeups!
    assert!(!state.step_animations_at(1.0 / 60.0, 15.15));
    assert!(!state.has_active_bounce());
    assert!(!state.is_animating());
    assert!(state.slots[1].icon_lift.get()[1].abs() < 1e-4);

    // Focusing mid-hop finishes smoothly at end of current hop without mid-air snap.
    assert!(state.start_attention_bounce_for_app("bg"));
    assert!(state.step_animations_at(1.0 / 60.0, 20.0));
    assert!(state.step_animations_at(1.0 / 60.0, 20.20));
    state.finish_bounce_after_current_hop_for_app("bg");
    assert!(state.has_active_bounce(), "must finish current hop rather than snapping mid-air");
    assert!(state.step_animations_at(1.0 / 60.0, 20.45));
    assert!(state.slots[1].icon_lift.get()[1] < -1.0);
    assert!(!state.step_animations_at(1.0 / 60.0, 20.62));
    assert!(!state.has_active_bounce());

    // Reduce Motion suppresses attention bounce completely.
    state.set_reduce_motion(true);
    assert!(!state.start_attention_bounce(1));
    assert!(!state.has_active_bounce());
}

#[test]
fn dock_p2_virtual_apps_launcher_slot_reorders_rejects_drops_and_hides_dot() {
    use std::sync::Mutex;

    let clicks = Arc::new(Mutex::new(Vec::<String>::new()));
    let clicks_cb = Arc::clone(&clicks);
    let sec_clicks = Arc::new(Mutex::new(Vec::<String>::new()));
    let sec_cb = Arc::clone(&sec_clicks);

    let mut finder = DockItemState::new("finder", "Finder");
    finder.is_pinned = true;
    finder.is_running = true;
    let mut apps = DockItemState::new_apps_launcher(UiLocale::ZhCn);
    // Even if someone flips `is_running = true`, virtual `rune:apps` never renders a running dot.
    apps.is_running = true;
    assert!(apps.is_virtual_apps_launcher());
    assert!(apps.is_pinned);

    let mut state = DockState::new(
        vec![apps, finder],
        DockCallbacks {
            on_click_app: Some(Arc::new(move |id| {
                clicks_cb.lock().unwrap().push(id.to_string());
            })),
            on_secondary_click_app: Some(Arc::new(move |id, _x| {
                sec_cb.lock().unwrap().push(id.to_string());
            })),
            ..Default::default()
        },
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );

    // Strictly rejects external file drops while regular pinned Finder accepts them.
    assert!(!state.accepts_file_drop_at_slot(0));
    assert!(state.accepts_file_drop_at_slot(1));
    state.set_drag_drop_hover_index(Some(0));
    assert_eq!(state.drag_drop_hover_index, None);

    // Participates in normal pinned drag-reorder.
    let rest = state.current_resting_bounds();
    let mid_y = rest.y + 30.0;
    let a_x = state.slot_anchor_x_dip(0);
    let f_x = state.slot_anchor_x_dip(1);
    assert!(state.on_pointer_down_drag(a_x, mid_y));
    assert!(state.on_pointer_move_drag(f_x + 12.0, mid_y));
    assert_eq!(
        state.on_pointer_up_drag(),
        DockDragOutcome::Reordered {
            app_id: DOCK_APPS_LAUNCHER_APP_ID.to_string(),
            from_index: 0,
            to_index: 1,
        }
    );
    let _ = state.take_suppressed_click();

    // Click + right-click fire callbacks without starting a closed-app launch bounce.
    state.items[1].is_running = false;
    let mut rt = rune::Runtime::new(
        state,
        crate::dock::dock_view,
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let (ax, ay) = rt.find("dock-btn-rune:apps").expect("apps btn");
    rt.pointer_down(ax, ay);
    rt.pointer_up(ax, ay);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.has_active_bounce(), "virtual rune:apps click must not launch-bounce");
    rt.secondary_down(ax, ay);
    rt.secondary_up(ax, ay);
    rt.frame(1.0 / 60.0);
    assert_eq!(*clicks.lock().unwrap(), vec![DOCK_APPS_LAUNCHER_APP_ID.to_string()]);
    assert_eq!(*sec_clicks.lock().unwrap(), vec![DOCK_APPS_LAUNCHER_APP_ID.to_string()]);
}

#[test]
fn dock_poll_tracks_real_1x_elapsed_time_and_resets_when_settled() {
    let mut p0 = DockItemState::new("p0", "Finder");
    p0.is_pinned = true;
    p0.is_running = true;
    let mut p1 = DockItemState::new("p1", "Notes");
    p1.is_pinned = true;
    let state = DockState::new(
        vec![p0, p1],
        DockCallbacks::default(),
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let mut rt = rune::Runtime::new(
        state,
        crate::dock::dock_view,
        (800.0, DOCK_WINDOW_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);
    assert_eq!(rt.state.last_poll_now, None);

    // Hover triggers magnification spring; subsequent frames must integrate 1.0x elapsed dt.
    let (nx, ny) = rt.find("dock-btn-p1").expect("dock-btn-p1");
    rt.pointer_move(nx, ny);
    rt.frame(1.0 / 120.0);
    assert!(rt.state.last_poll_now.is_some());
    let pos_after_first = rt.state.envelope_spring.pos;
    rt.frame(1.0 / 120.0);
    assert!(
        rt.state.envelope_spring.pos > pos_after_first,
        "single 8.3ms step should advance spring smoothly (before={pos_after_first}, after={})",
        rt.state.envelope_spring.pos
    );

    // Leave Dock and step until both DockState springs and Live tooltip smoothers settle.
    rt.pointer_move(-10.0, -10.0);
    for step in 0..240 {
        let running = rt.frame(1.0 / 120.0);
        if step >= 2
            && !running
            && !rt.state.is_animating()
            && rt.state.last_poll_now.is_none()
        {
            break;
        }
    }
    assert_eq!(rt.state.last_poll_now, None);
    assert!(!rt.frame(1.0 / 120.0), "settled dock must emit 0 idle wakeups");
}

#[test]
fn menubar_poll_resets_clock_when_idle() {
    let _guard = crate::menubar::TRIGGER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let st = MenuBarState::default();
    let mut rt = rune::Runtime::new(
        st,
        crate::menubar::menubar_view,
        (1280.0, 28.0),
        rune::Env::new(true, 1.0),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    assert_eq!(rt.state.last_tray_poll_now, None);

    rt.update(|s, tx| {
        assert!(s.update_wallpaper_top_contrast_for_luma(0.85));
        tx.wake_after(std::time::Duration::ZERO);
    });
    rt.frame(1.0 / 120.0);
    assert!(rt.state.last_tray_poll_now.is_some());
    for _ in 0..240 {
        rt.frame(1.0 / 120.0);
        if !rt.state.polarity_animating() && rt.state.last_tray_poll_now.is_none() {
            break;
        }
    }
    let _ = rt.frame(1.0 / 120.0);
    assert_eq!(rt.state.last_tray_poll_now, None);
    assert!(!rt.frame(1.0 / 120.0), "settled menubar must emit 0 idle wakeups");
}

#[test]
fn menubar_inactive_monitor_dims_smoothly_to_055_and_snaps_under_reduce_motion() {
    let _guard = crate::menubar::TRIGGER_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut active = MenuBarState::default();
    assert!((active.effective_foreground_opacity() - 1.0).abs() < 1e-6);

    active.set_active_monitor(false);
    assert!(active.focus_alpha_animating());

    let mut rt = rune::Runtime::new(
        active,
        crate::menubar::menubar_view,
        (1440.0, crate::menubar::MENUBAR_HEIGHT_DIP),
        rune::Env::new(true, 1.0),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    for step in 1..=30 {
        rt.frame(step as f64 * (1.0 / 60.0));
    }
    assert!(!rt.state.focus_alpha_animating());
    assert!(
        (rt.state.effective_foreground_opacity() - 0.55).abs() < 1e-3,
        "inactive monitor MenuBar must settle to 0.55 foreground alpha"
    );

    let mut rm = MenuBarState {
        reduce_motion: true,
        ..Default::default()
    };
    rm.set_active_monitor(false);
    assert!(!rm.focus_alpha_animating());
    assert!((rm.effective_foreground_opacity() - 0.55).abs() < 1e-6);
}

#[test]
fn win11_dock_suite4_critical_exit_zero_rebound_anchored_fisheye_and_hidden_flash_peek() {
    use crate::tokens::DOCK_PILL_HEIGHT_DIP;

    // 1. Exit offset covers pill + gap + POPOVER_SHADOW_MARGIN_DIP (36 DIP).
    const {
        assert!(
            DOCK_AUTO_HIDE_OFFSET_Y_DIP
                >= DOCK_PILL_HEIGHT_DIP
                    + DOCK_BOTTOM_MARGIN_DIP
                    + POPOVER_SHADOW_MARGIN_DIP
                    - 1e-4
        );
    }
    assert!((dock_hide_opacity_for_progress(0.80) - 1.0).abs() < 1e-4);
    assert!(dock_hide_opacity_for_progress(0.90) < 0.99);
    assert!(dock_hide_opacity_for_progress(1.0).abs() < 1e-4);

    let mut s0 = DockItemState::new("app.0", "Finder");
    s0.is_pinned = true;
    s0.is_running = true;
    let mut s1 = DockItemState::new("app.1", "Notes");
    s1.is_pinned = true;
    s1.is_running = true;
    s1.is_active = false;
    let mut s2 = DockItemState::new("app.2", "Terminal");
    s2.is_pinned = true;

    let mut state = DockState::new(
        vec![s0, s1, s2],
        DockCallbacks::default(),
        (1000.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    let resting_y = state.current_resting_bounds().y;
    let hidden_y_expected = resting_y + DOCK_AUTO_HIDE_OFFSET_Y_DIP;

    // 2. Exit spring (zeta = 1.00) monotonically reaches off-screen with zero overshoot and 0 idle redraws.
    state.set_auto_hidden(true);
    let mut t = 1.0_f64;
    let dt = 1.0_f32 / 120.0;
    let mut prev_y = state.current_animated_bounds().y;
    for _ in 0..120 {
        let cont = state.step_animations_at(dt, t);
        let cur_y = state.current_animated_bounds().y;
        assert!(
            cur_y >= prev_y - 1e-4,
            "exit spring must be monotonic (no rebound): prev={prev_y}, cur={cur_y}"
        );
        assert!(
            cur_y <= hidden_y_expected + 1e-3,
            "exit spring must not overshoot hidden offset: cur={cur_y}, max={hidden_y_expected}"
        );
        prev_y = cur_y;
        t += f64::from(dt);
        if !cont {
            break;
        }
    }
    assert!((state.current_animated_bounds().y - hidden_y_expected).abs() < 0.05);
    assert!(state.pill_hide_opacity_value() < 1e-3);
    assert!(!state.is_animating(), "settled hidden Dock must stop GPU redraws (0 fps)");

    // 3. Enter spring (0.23s, zeta = 0.87) keeps overshoot < 1.2%, and mid-flight reversal preserves velocity.
    state.set_auto_hidden(false);
    let mut min_y = state.current_animated_bounds().y;
    for _ in 0..120 {
        let cont = state.step_animations_at(dt, t);
        min_y = min_y.min(state.current_animated_bounds().y);
        t += f64::from(dt);
        if !cont {
            break;
        }
    }
    let overshoot_ratio = (resting_y - min_y).max(0.0) / DOCK_AUTO_HIDE_OFFSET_Y_DIP;
    assert!(
        overshoot_ratio < 0.012,
        "enter overshoot ratio {overshoot_ratio:.4} exceeded 1.2%"
    );

    state.set_auto_hidden(true);
    for _ in 0..8 {
        let _ = state.step_animations_at(dt, t);
        t += f64::from(dt);
    }
    let vel_before = state.hide_spring_y.vel;
    let y_at_interrupt = state.current_animated_bounds().y;
    assert!(vel_before > 1.0);
    state.set_auto_hidden(false);
    assert!(
        (state.hide_spring_y.vel - vel_before).abs() < 1e-4,
        "mid-flight target flip must preserve instantaneous velocity"
    );
    let _ = state.step_animations_at(dt, t);
    // Immediate next frame continues smoothly from prior inertia without teleporting.
    assert!((state.current_animated_bounds().y - y_at_interrupt).abs() < 6.0);

    // 4. Zero-slip pointer-anchored fisheye keeps hovered icon center pinned under cursor.
    state.snap_auto_hidden(false);
    let center_x = state.slot_anchor_x_dip(1);
    state.set_hover_window_x(Some(center_x));
    state.snap_fisheye_envelope(1.0);
    assert!(
        state.slot_offset_x(1).abs() < 1e-3,
        "hovered icon shifted away from pointer by {} DIP",
        state.slot_offset_x(1)
    );
    assert!(state.slot_offset_x(0) < -2.0);
    assert!(state.slot_offset_x(2) > 2.0);
    state.set_hover_window_x(None);
    state.snap_fisheye_envelope(0.0);

    // 5. Hidden-Dock 580 ms HSHELL_FLASH peek lifts ONLY the flashing icon above bottom edge
    //    while keeping the Dock pill and running dots off-screen (`pill_hide_opacity == 0`).
    state.snap_auto_hidden(true);
    assert!(state.pill_hide_opacity_value().abs() < 1e-4);
    assert!(state.start_attention_bounce(1));
    assert!(state.has_active_hidden_attention_peek());
    assert!(state.step_animations_at(dt, 10.0));
    assert!(state.step_animations_at(dt, 10.29));
    assert!(
        state.pill_hide_opacity_value().abs() < 1e-4,
        "Dock pill must remain hidden during background flash bounce"
    );
    assert!(
        (state.current_animated_bounds().y - hidden_y_expected).abs() < 1e-3,
        "Dock pill bounds must stay off-screen during flash bounce"
    );
    assert!(
        state.slot_icon_lift_y(1) < -80.0 && (state.slot_icon_opacity(1) - 1.0).abs() < 1e-4,
        "flashing icon must hop above bottom edge with full opacity (lift={}, alpha={})",
        state.slot_icon_lift_y(1),
        state.slot_icon_opacity(1)
    );
    assert!(
        state.slot_icon_opacity(0) < 1e-3,
        "non-flashing icons must remain hidden off-screen"
    );
    // After hop finishes at 0.58s, settles cleanly.
    assert!(state.step_animations_at(dt, 10.60));
    assert!(!state.has_active_bounce() || state.slot_icon_lift_y(1).abs() < 1e-4);
}

#[test]
fn patch_4_background_tray_resident_dot_opacity_and_middle_click_callback() {
    use std::sync::Mutex;

    let mut running = DockItemState::new("app.running", "Running App");
    running.is_pinned = true;
    running.is_running = true;

    let mut resident = DockItemState::new("app.wechat", "微信");
    resident.is_pinned = true;
    resident.is_running = false;
    resident.is_background_tray_resident = true;

    let mut idle = DockItemState::new("app.idle", "Idle App");
    idle.is_pinned = true;
    idle.is_running = false;
    idle.is_background_tray_resident = false;

    let middle_hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let middle_cb = Arc::clone(&middle_hits);
    let callbacks = DockCallbacks {
        on_middle_click_app: Some(Arc::new(move |id| {
            middle_cb.lock().unwrap().push(id.to_string());
        })),
        ..Default::default()
    };

    let mut state = DockState::new(
        vec![running, resident, idle],
        callbacks,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
    );
    state.snap_auto_hidden(false);
    let _ = state.step_animations_at(1.0 / 120.0, 0.0);

    assert!(
        (state.slot_dot_opacity(0) - 1.0).abs() < 1e-4,
        "running app indicator dot must stay 1.0, got {}",
        state.slot_dot_opacity(0)
    );
    assert!(
        (state.slot_dot_opacity(1) - DOCK_BACKGROUND_RESIDENT_DOT_ALPHA).abs() < 1e-4,
        "background tray-resident pinned app dot must render at 0.55, got {}",
        state.slot_dot_opacity(1)
    );
    assert!(
        state.slot_dot_opacity(2).abs() < 1e-4,
        "non-running non-resident app dot must stay 0.0, got {}",
        state.slot_dot_opacity(2)
    );

    if let Some(ref cb) = state.callbacks.on_middle_click_app {
        cb("app.wechat");
    }
    assert_eq!(middle_hits.lock().unwrap().as_slice(), &["app.wechat"]);
    assert_eq!(crate::i18n::ZH_CN_STRINGS.menu_show_main_window, "显示主窗口");
    assert_eq!(
        crate::i18n::EN_US_STRINGS.menu_show_main_window,
        "Show Main Window"
    );
}
