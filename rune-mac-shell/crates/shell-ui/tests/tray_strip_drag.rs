//! End-to-end Rune runtime & geometry tests for the Dock-like dual-zone MenuBar System Tray
//! strip (`[ › ] [ Collapsible ] │ [ Pinned ]`), `4.0 DIP` click-vs-drag disambiguation,
//! `22.0 DIP` empty-zone drop targets, spring displacement (`0.14s ζ=0.95`), and cross-divider
//! `Pinned <-> Collapsible` transfer.

use std::sync::{Arc, Mutex};

use rune::{Env, Runtime};
use shell_ui::{
    MENUBAR_HEIGHT_DIP, MENUBAR_TRAY_DIVIDER_H_DIP, MENUBAR_TRAY_DIVIDER_W_DIP,
    MENUBAR_TRAY_DRAG_THRESHOLD_DIP, MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP, MenuBarCallbacks,
    MenuBarState, SPRING_TRAY_EXPAND, SPRING_TRAY_REORDER, TrayClickEvent, TrayDragPhase,
    TrayIconViewItem, TrayReorderCommit, TrayZone, menubar_poll, menubar_view,
};

fn build_explicit_tray_runtime(
    collapsible: &[&str],
    pinned: &[&str],
    expanded: bool,
    reduce_motion: bool,
    callbacks: MenuBarCallbacks,
) -> Runtime<MenuBarState> {
    let mut state = MenuBarState {
        active_app_name: "Finder".to_string(),
        clock_text: "Thu Nov 26  10:31".to_string(),
        tray_expanded: expanded,
        reduce_motion,
        callbacks,
        ..Default::default()
    };
    let c_items = collapsible
        .iter()
        .map(|id| TrayIconViewItem::new(*id, format!("App {id}")).with_promoted(false))
        .collect();
    let p_items = pinned
        .iter()
        .map(|id| TrayIconViewItem::new(*id, format!("App {id}")).with_promoted(true))
        .collect();
    state.set_tray_partitioned_items(c_items, p_items);

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

#[test]
fn tray_dual_zone_expand_keeps_pinned_zero_displacement_and_renders_1x14_divider() {
    assert!((SPRING_TRAY_EXPAND.duration - 0.18).abs() < 1e-6);
    assert!((SPRING_TRAY_EXPAND.zeta() - 0.94).abs() < 1e-5);
    assert!((SPRING_TRAY_REORDER.duration - 0.14).abs() < 1e-6);
    assert!((SPRING_TRAY_REORDER.zeta() - 0.95).abs() < 1e-5);

    let expand_events = Arc::new(Mutex::new(Vec::<bool>::new()));
    let exp_cb = Arc::clone(&expand_events);
    let mut rt = build_explicit_tray_runtime(
        &["c0", "c1", "c2"],
        &["p0", "p1", "p2"],
        false,
        false,
        MenuBarCallbacks {
            on_tray_expand_changed: Some(Arc::new(move |ex| {
                exp_cb.lock().unwrap().push(ex);
            })),
            ..Default::default()
        },
    );

    // Collapsed: divider & collapsible items absent, pinned icons anchored right.
    assert!(rt.presented("menubar-tray-divider").is_none());
    assert!(rt.presented("menubar-tray-item-c0").is_none());
    let base_pins: Vec<[f32; 4]> = ["p0", "p1", "p2"]
        .iter()
        .map(|id| rt.presented(&format!("menubar-tray-item-{id}")).expect(id).0)
        .collect();

    // Click `[ ‹ ]` to expand -> pinned icons MUST stay strictly stationary across every frame.
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("chevron");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    for frame in 0..36 {
        rt.frame(1.0 / 60.0);
        for (idx, id) in ["p0", "p1", "p2"].iter().enumerate() {
            let cur = rt.presented(&format!("menubar-tray-item-{id}")).expect(id).0;
            assert!(
                (cur[0] - base_pins[idx][0]).abs() < 1e-3,
                "frame {frame}: pinned {id} drifted from {} to {}",
                base_pins[idx][0],
                cur[0]
            );
        }
    }

    assert!(rt.state.tray_expanded);
    assert_eq!(rt.state.tray_expand_progress(), 1.0);
    assert_eq!(*expand_events.lock().unwrap(), vec![true]);

    let div = rt
        .presented("menubar-tray-divider")
        .expect("1px x 14 DIP vertical divider must render when expanded")
        .0;
    assert!((div[2] - MENUBAR_TRAY_DIVIDER_W_DIP).abs() < 0.05);
    assert!((div[3] - MENUBAR_TRAY_DIVIDER_H_DIP).abs() < 0.05);
    let c2 = rt.presented("menubar-tray-item-c2").expect("c2").0;
    let p0 = rt.presented("menubar-tray-item-p0").expect("p0").0;
    assert!(c2[0] + c2[2] < div[0], "collapsible must lie left of divider");
    assert!(div[0] + div[2] < p0[0], "pinned must lie right of divider");
}

#[test]
fn tray_empty_zones_preserve_22dip_drop_target_when_expanded_and_dragging() {
    // 1. Empty collapsible zone (all pinned)
    let mut rt_empty_c = build_explicit_tray_runtime(
        &[],
        &["p0", "p1"],
        false,
        false,
        MenuBarCallbacks::default(),
    );
    assert!(
        rt_empty_c.presented("menubar-tray-empty-collapsible").is_none(),
        "collapsed strip must not occupy empty drop zone width"
    );
    let (cx, cy) = rt_empty_c.find("menubar-tray-chevron").expect("chevron");
    rt_empty_c.pointer_down(cx, cy);
    rt_empty_c.pointer_up(cx, cy);
    for _ in 0..36 {
        rt_empty_c.frame(1.0 / 60.0);
    }
    let ec = rt_empty_c
        .presented("menubar-tray-empty-collapsible")
        .expect("empty collapsible 22 DIP drop zone must appear when expanded")
        .0;
    assert!((ec[2] - MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP).abs() < 0.1);
    let div_c = rt_empty_c.presented("menubar-tray-divider").expect("divider").0;
    assert!(ec[0] + ec[2] < div_c[0]);

    // 2. Empty pinned zone (all collapsible)
    let mut rt_empty_p = build_explicit_tray_runtime(
        &["c0", "c1"],
        &[],
        false,
        false,
        MenuBarCallbacks::default(),
    );
    assert!(
        rt_empty_p.presented("menubar-tray-empty-pinned").is_none(),
        "collapsed strip with 0 pinned must not show empty drop box"
    );
    let (cx2, cy2) = rt_empty_p.find("menubar-tray-chevron").expect("chevron");
    rt_empty_p.pointer_down(cx2, cy2);
    rt_empty_p.pointer_up(cx2, cy2);
    for _ in 0..36 {
        rt_empty_p.frame(1.0 / 60.0);
    }
    let ep = rt_empty_p
        .presented("menubar-tray-empty-pinned")
        .expect("empty pinned 22 DIP drop zone must appear when expanded")
        .0;
    assert!((ep[2] - MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP).abs() < 0.1);
    let div_p = rt_empty_p.presented("menubar-tray-divider").expect("divider").0;
    assert!(div_p[0] + div_p[2] < ep[0]);
}

#[test]
fn tray_click_vs_drag_4dip_disambiguation_never_fires_click_on_pointer_down() {
    let clicks = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));
    let clicks_cb = Arc::clone(&clicks);
    let reorders = Arc::new(Mutex::new(Vec::<TrayReorderCommit>::new()));
    let reorders_cb = Arc::clone(&reorders);
    let captures = Arc::new(Mutex::new(Vec::<bool>::new()));
    let cap_cb = Arc::clone(&captures);

    let mut rt = build_explicit_tray_runtime(
        &["c0", "c1"],
        &["p0", "p1"],
        false,
        false,
        MenuBarCallbacks {
            on_tray_click: Some(Arc::new(move |id, ev| {
                clicks_cb.lock().unwrap().push((id.to_string(), ev));
            })),
            on_tray_reorder: Some(Arc::new(move |commit| {
                reorders_cb.lock().unwrap().push(commit.clone());
            })),
            on_tray_drag_capture_changed: Some(Arc::new(move |cap| {
                cap_cb.lock().unwrap().push(cap);
            })),
            ..Default::default()
        },
    );

    // Case 1: Pointer down -> MUST NOT fire click prematurely; move 3.5 DIP (< 4.0) -> release -> LeftClick!
    let (px, py) = rt.find("menubar-tray-item-p0").expect("p0");
    rt.pointer_down(px, py);
    rt.frame(1.0 / 60.0);
    assert!(
        clicks.lock().unwrap().is_empty(),
        "WM_LBUTTONDOWN must NEVER fire tray click prematurely"
    );
    assert!(matches!(rt.state.tray_drag, TrayDragPhase::Pending(_)));
    assert!(!rt.state.tray_expanded);

    rt.pointer_move(px - (MENUBAR_TRAY_DRAG_THRESHOLD_DIP - 0.5), py);
    rt.frame(1.0 / 60.0);
    assert!(
        matches!(rt.state.tray_drag, TrayDragPhase::Pending(_)),
        "movement < 4.0 DIP must stay Pending and not start drag"
    );
    assert!(!rt.state.tray_expanded);
    assert!(captures.lock().unwrap().is_empty());

    rt.pointer_up(px - (MENUBAR_TRAY_DRAG_THRESHOLD_DIP - 0.5), py);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        *clicks.lock().unwrap(),
        vec![("p0".to_string(), TrayClickEvent::LeftClick)]
    );
    assert!(reorders.lock().unwrap().is_empty());

    // Case 2: Pointer down while COLLAPSED, move >= 4.0 DIP -> enters TrayDragSession + auto-expands!
    clicks.lock().unwrap().clear();
    let (px2, py2) = rt.find("menubar-tray-item-p0").expect("p0");
    rt.pointer_down(px2, py2);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(px2 - MENUBAR_TRAY_DRAG_THRESHOLD_DIP, py2);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.is_tray_dragging(),
        "movement >= 4.0 DIP must enter TrayDragSession immediately"
    );
    assert!(
        rt.state.tray_expanded,
        "dragging a pinned icon while collapsed must auto-expand collapsible zone + divider"
    );
    assert_eq!(*captures.lock().unwrap(), vec![true]);
    assert!(rt.presented("menubar-tray-drag-ghost").is_some());

    // Release back at original spot -> No-op drag: ZERO clicks fired, capture released, collapses back!
    rt.pointer_up(px2, py2);
    for _ in 0..36 {
        rt.frame(1.0 / 60.0);
    }
    assert!(clicks.lock().unwrap().is_empty(), "drag release must never fire LeftClick");
    assert!(reorders.lock().unwrap().is_empty());
    assert_eq!(*captures.lock().unwrap(), vec![true, false]);
    assert!(
        !rt.state.tray_expanded,
        "temporarily auto-expanded strip must collapse back after drag release"
    );
}

#[test]
fn tray_cross_divider_and_same_zone_drag_commit_and_empty_zone_drop() {
    let reorders = Arc::new(Mutex::new(Vec::<TrayReorderCommit>::new()));
    let reorders_cb = Arc::clone(&reorders);
    let clicks = Arc::new(Mutex::new(Vec::<(String, TrayClickEvent)>::new()));
    let clicks_cb = Arc::clone(&clicks);

    let mut rt = build_explicit_tray_runtime(
        &["c0", "c1"],
        &["p0", "p1"],
        true,
        false,
        MenuBarCallbacks {
            on_tray_click: Some(Arc::new(move |id, ev| {
                clicks_cb.lock().unwrap().push((id.to_string(), ev));
            })),
            on_tray_reorder: Some(Arc::new(move |commit| {
                reorders_cb.lock().unwrap().push(commit.clone());
            })),
            ..Default::default()
        },
    );

    // 1. Drag pinned `p0` leftward across `│` into Collapsible (between c0 and c1 or right of c1).
    let p0_rect = rt.presented("menubar-tray-item-p0").expect("p0").0;
    let c0_rect = rt.presented("menubar-tray-item-c0").expect("c0").0;
    let start_x = p0_rect[0] + p0_rect[2] * 0.5;
    let start_y = p0_rect[1] + p0_rect[3] * 0.5;
    let drop_x = c0_rect[0] + 4.0; // far left of c0 -> Collapsible[0]

    rt.pointer_down(start_x, start_y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(start_x - 6.0, start_y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(drop_x, start_y);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.is_tray_dragging());
    rt.pointer_up(drop_x, start_y);
    rt.frame(1.0 / 60.0);

    assert!(clicks.lock().unwrap().is_empty());
    let commit1 = reorders.lock().unwrap().pop().expect("commit 1");
    assert_eq!(commit1.moved_id, "p0");
    assert_eq!(commit1.from_zone, TrayZone::Pinned);
    assert_eq!(commit1.to_zone, TrayZone::Collapsible);
    assert!(commit1.crossed_divider);
    assert_eq!(commit1.collapsible_ids, vec!["p0", "c0", "c1"]);
    assert_eq!(commit1.pinned_ids, vec!["p1"]);
    assert!(commit1.keep_expanded);

    // 2. Drag the LAST remaining pinned icon `p1` across `│` -> Pinned becomes empty (22 DIP drop zone)!
    let p1_rect = rt.presented("menubar-tray-item-p1").expect("p1").0;
    let p1_cx = p1_rect[0] + p1_rect[2] * 0.5;
    let c1_rect = rt.presented("menubar-tray-item-c1").expect("c1").0;
    let c1_cx = c1_rect[0] + c1_rect[2] * 0.5;
    rt.pointer_down(p1_cx, start_y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(c1_cx, start_y);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(c1_cx, start_y);
    rt.frame(1.0 / 60.0);
    let commit2 = reorders.lock().unwrap().pop().expect("commit 2");
    assert_eq!(commit2.moved_id, "p1");
    assert!(commit2.crossed_divider);
    assert!(commit2.pinned_ids.is_empty());
    let empty_p = rt
        .presented("menubar-tray-empty-pinned")
        .expect("empty pinned 22 DIP zone must render after dragging last pinned icon out")
        .0;
    assert!((empty_p[2] - MENUBAR_TRAY_EMPTY_DROP_ZONE_W_DIP).abs() < 0.1);

    // 3. Drag `c0` rightward across `│` into the empty 22 DIP Pinned drop zone!
    let c0_now = rt.presented("menubar-tray-item-c0").expect("c0").0;
    let c0_cx = c0_now[0] + c0_now[2] * 0.5;
    let empty_p_cx = empty_p[0] + empty_p[2] * 0.5;
    rt.pointer_down(c0_cx, start_y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(empty_p_cx, start_y);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(empty_p_cx, start_y);
    rt.frame(1.0 / 60.0);
    let commit3 = reorders.lock().unwrap().pop().expect("commit 3");
    assert_eq!(commit3.moved_id, "c0");
    assert_eq!(commit3.from_zone, TrayZone::Collapsible);
    assert_eq!(commit3.to_zone, TrayZone::Pinned);
    assert!(commit3.crossed_divider);
    assert_eq!(commit3.pinned_ids, vec!["c0"]);

    // 4. Same-zone reorder inside Collapsible (move rightmost icon to leftmost slot)
    let left_c_id = commit3.collapsible_ids.first().unwrap().clone();
    let right_c_id = commit3.collapsible_ids.last().unwrap().clone();
    let r_rect = rt
        .presented(&format!("menubar-tray-item-{right_c_id}"))
        .expect("right collapsible")
        .0;
    let l_rect = rt
        .presented(&format!("menubar-tray-item-{left_c_id}"))
        .expect("left collapsible")
        .0;
    rt.pointer_down(r_rect[0] + r_rect[2] * 0.5, start_y);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(l_rect[0] + 2.0, start_y);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(l_rect[0] + 2.0, start_y);
    rt.frame(1.0 / 60.0);
    let commit4 = reorders.lock().unwrap().pop().expect("commit 4");
    assert_eq!(commit4.moved_id, right_c_id);
    assert!(!commit4.crossed_divider);
    assert_eq!(commit4.from_zone, TrayZone::Collapsible);
    assert_eq!(commit4.to_zone, TrayZone::Collapsible);
    assert_eq!(commit4.collapsible_ids.first().map(String::as_str), Some(right_c_id.as_str()));
}

#[test]
fn tray_reduce_motion_snaps_expand_and_drag_cancel_restores_cleanly() {
    let captures = Arc::new(Mutex::new(Vec::<bool>::new()));
    let cap_cb = Arc::clone(&captures);
    let mut rt = build_explicit_tray_runtime(
        &["c0"],
        &["p0", "p1"],
        false,
        true,
        MenuBarCallbacks {
            on_tray_drag_capture_changed: Some(Arc::new(move |cap| {
                cap_cb.lock().unwrap().push(cap);
            })),
            ..Default::default()
        },
    );

    // Under Reduce Motion, clicking chevron snaps immediately to progress == 1.0 (0 in-flight frames).
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("chevron");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.tray_expanded);
    assert_eq!(rt.state.tray_expand_progress(), 1.0);
    assert!(!rt.state.tray_animating());

    // Collapse back (instant), start drag (auto-expands instantly), then cancel -> restores collapsed!
    let (cx2, cy2) = rt.find("menubar-tray-chevron").expect("chevron 2");
    rt.pointer_down(cx2, cy2);
    rt.pointer_up(cx2, cy2);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.tray_expanded);

    let (px, py) = rt.find("menubar-tray-item-p0").expect("p0");
    rt.pointer_down(px, py);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(px - 10.0, py);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.is_tray_dragging());
    assert!(rt.state.tray_expanded);
    assert_eq!(rt.state.tray_expand_progress(), 1.0);

    rt.update(|st, tx| {
        assert!(st.cancel_tray_drag(tx.clock()));
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.is_tray_dragging());
    assert!(!rt.state.tray_expanded);
    assert_eq!(*captures.lock().unwrap(), vec![true, false]);
}
