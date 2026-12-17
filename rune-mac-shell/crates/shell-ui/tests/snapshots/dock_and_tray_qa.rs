use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Runtime, el};
use shell_ui::tokens::{CC_FULL_CARD_HEIGHT_DIP, CC_GAP_DIP};
use shell_ui::{
    CONTROL_CENTER_TOTAL_HEIGHT_DIP, ControlCenterState, DOCK_WINDOW_HEIGHT_DIP, DockCallbacks,
    DockItemState, DockState, MENUBAR_HEIGHT_DIP, MenuBarBackdropMode, MenuBarCallbacks,
    MenuBarState, PopoverCallbacks, PopoverContent, PopoverState, TrayIconViewItem, UiLocale,
    compute_popover_size_dip, dock_poll, dock_slot_center_x, dock_view, menubar_poll, menubar_view,
    popover_view,
};

use crate::helpers::*;

#[test]
fn dock_tooltip_hard_snaps_same_frame_and_preserves_hysteresis() {
    let items = ["finder", "cursor", "edge", "terminal"]
        .into_iter()
        .map(|id| {
            let mut it = DockItemState::new(id, id.to_uppercase());
            it.is_running = true;
            it
        })
        .collect();
    let state = DockState::new(items, DockCallbacks::default(), (900.0, DOCK_WINDOW_HEIGHT_DIP));
    let mut rt = Runtime::new(
        state,
        dock_view,
        (900.0, DOCK_WINDOW_HEIGHT_DIP),
        Env::new(true, 1.0),
    );
    rt.poll = Some(dock_poll);
    rt.frame(0.0);

    let tooltip_center_x = |rt: &Runtime<DockState>| -> f32 {
        let (rect, _) = rt
            .presented("dock-tooltip-capsule")
            .expect("dock-tooltip-capsule presented");
        rect[0] + rect[2] * 0.5
    };

    // 1. First show hard-snaps on Frame 0 directly to the hovered icon's solved center.
    let (x0, y0) = rt.find("dock-btn-finder").expect("find first dock icon");
    rt.pointer_move(x0, y0);
    rt.frame(1.0 / 60.0);
    let x_first = tooltip_center_x(&rt);
    let finder_cx = rt.state.slot_anchor_x_dip(0);
    assert!(
        (x_first - finder_cx).abs() < 0.01,
        "first tooltip show must 0ms hard-snap to hovered icon: x_first={x_first}, finder_cx={finder_cx}"
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let xa = tooltip_center_x(&rt);
    assert!(
        (xa - rt.state.slot_anchor_x_dip(0)).abs() < 0.01,
        "settled tooltip must stay locked to finder icon center: xa={xa}, finder_cx={}",
        rt.state.slot_anchor_x_dip(0)
    );

    // 2. Switching to Terminal's resting anchor hard-snaps in 0ms on the VERY SAME FRAME
    //    (zero horizontal glide lag).
    let rest0 = rt.state.current_resting_bounds();
    let x1 = rest0.x + dock_slot_center_x(3, 4);
    let y1 = rest0.y + rest0.height * 0.5;
    rt.pointer_move(x1, y1);
    rt.frame(1.0 / 60.0);
    let x_same_frame = tooltip_center_x(&rt);
    let term_cx_same_frame = rt.state.slot_anchor_x_dip(3);
    assert_eq!(rt.state.hovered_index, Some(3));
    assert!(
        (x_same_frame - term_cx_same_frame).abs() < 0.01,
        "tooltip must hard-snap in 0ms to new icon on the same frame: tooltip_cx={x_same_frame}, term_cx={term_cx_same_frame}"
    );
    assert!(
        x_same_frame > xa + 20.0,
        "same-frame tooltip must already be over terminal: xa={xa}, x_same_frame={x_same_frame}"
    );
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let xb = tooltip_center_x(&rt);
    assert!((xb - rt.state.slot_anchor_x_dip(3)).abs() < 0.01);

    // 3. Hysteresis keeps tooltip & hover slot on current icon 1 DIP past the slot midpoint
    //    (|cur_dist - best_dist| = 2.0 < 3.0), and switches cleanly once gap delta exceeds 3 DIP.
    let (cur_x_left, _) = rt.find("dock-btn-edge").expect("find edge icon");
    let (_, cur_y_right) = rt.find("dock-btn-terminal").expect("find terminal icon");
    let rest = rt.state.current_resting_bounds();
    let resting_mid = (dock_slot_center_x(2, 4) + dock_slot_center_x(3, 4)) * 0.5;
    let wx_stay = rest.x + (resting_mid - 1.0);
    rt.pointer_move(wx_stay, cur_y_right);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let x_hyst = tooltip_center_x(&rt);
    assert_eq!(
        rt.state.hovered_index,
        Some(3),
        "3 DIP hysteresis must keep hover on terminal 1 DIP past midpoint (x_hyst={x_hyst})"
    );
    assert!(
        x_hyst > cur_x_left + 40.0 && (x_hyst - rt.state.slot_anchor_x_dip(3)).abs() < 0.01,
        "tooltip must stay hard-snapped to terminal under hysteresis: cur_x_left={cur_x_left}, term_cx={}, x_hyst={x_hyst}",
        rt.state.slot_anchor_x_dip(3)
    );

    let wx_switch = rest.x + (resting_mid - 3.5);
    rt.pointer_move(wx_switch, cur_y_right);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        rt.state.hovered_index,
        Some(2),
        "crossing beyond 3 DIP hysteresis must switch hover to neighbor"
    );
    assert!(
        (tooltip_center_x(&rt) - rt.state.slot_anchor_x_dip(2)).abs() < 0.01,
        "switched tooltip must hard-snap to edge icon center"
    );
}

#[test]
fn menubar_tray_expand_animation_pins_fixed_and_overflow_clipped() {
    let mut items = Vec::with_capacity(22);
    for i in 0..16 {
        items.push(TrayIconViewItem::new(format!("ov-{i}"), format!("Overflow {i}")));
    }
    for p in 0..6 {
        items.push(TrayIconViewItem::new(format!("pin-{p}"), format!("Pinned {p}")));
    }

    let state = MenuBarState {
        active_app_name: "Cursor".to_string(),
        active_window_title: "tray-animation-test.rs".to_string(),
        tray_items: items,
        tray_expanded: false,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        dark: true,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1920.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);

    let baseline_pins: Vec<[f32; 4]> = (0..6)
        .map(|p| {
            rt.presented(&format!("menubar-tray-item-pin-{p}"))
                .expect("pinned rect")
                .0
        })
        .collect();
    let baseline_strip = rt.presented("menubar-tray-strip").expect("strip").0;
    let strip_right = baseline_strip[0] + baseline_strip[2];
    let pinned_left = baseline_pins[0][0];
    let baseline_cc = rt.presented("menubar-control-center").expect("cc").0;
    let baseline_clock = rt.presented("menubar-clock").expect("clock").0;

    let assert_frame_invariants = |rt: &Runtime<MenuBarState>, phase: &str, frame_idx: usize| {
        for (p, base) in baseline_pins.iter().enumerate() {
            let cur = rt
                .presented(&format!("menubar-tray-item-pin-{p}"))
                .expect("pinned rect during anim")
                .0;
            assert!(
                (cur[0] - base[0]).abs() <= 1e-3,
                "{phase} frame {frame_idx}: pin-{p} X drifted: base={}, cur={}",
                base[0],
                cur[0]
            );
        }
        for (key, base) in [
            ("menubar-control-center", baseline_cc),
            ("menubar-clock", baseline_clock),
        ] {
            let cur = rt.presented(key).expect("right control rect").0;
            assert!(
                (cur[0] - base[0]).abs() <= 1e-3 && (cur[2] - base[2]).abs() <= 1e-3,
                "{phase} frame {frame_idx}: {key} shifted: base={base:?}, cur={cur:?}"
            );
        }
        if let Some((vp, _)) = rt.presented("menubar-tray-overflow-viewport") {
            assert!(
                vp[0] + vp[2] <= pinned_left + 1e-3,
                "{phase} frame {frame_idx}: viewport right {} exceeded pinned_left {pinned_left}",
                vp[0] + vp[2]
            );
            assert!(
                vp[0] + vp[2] <= strip_right + 1e-3,
                "{phase} frame {frame_idx}: viewport right {} exceeded strip_right {strip_right}",
                vp[0] + vp[2]
            );
        }
    };

    // Expand via chevron click
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("find chevron");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    let mut saw_mid_expand = false;
    for f in 0..30 {
        rt.frame(1.0 / 60.0);
        let p = rt.state.tray_expand_progress();
        if p > 0.05 && p < 0.95 {
            saw_mid_expand = true;
        }
        assert_frame_invariants(&rt, "expand", f);
    }
    assert!(saw_mid_expand, "expand must animate through intermediate frames");
    assert_eq!(rt.state.tray_expand_progress(), 1.0);
    for i in 0..16 {
        assert!(
            rt.find(&format!("menubar-tray-item-ov-{i}")).is_some(),
            "ov-{i} should be mounted when expanded"
        );
    }

    // Collapse via chevron click
    let (cx2, cy2) = rt.find("menubar-tray-chevron").expect("find chevron after expand");
    rt.pointer_down(cx2, cy2);
    rt.pointer_up(cx2, cy2);
    let mut saw_mid_collapse = false;
    for f in 0..30 {
        rt.frame(1.0 / 60.0);
        let p = rt.state.tray_expand_progress();
        if p > 0.05 && p < 0.95 {
            saw_mid_collapse = true;
        }
        assert_frame_invariants(&rt, "collapse", f);
    }
    assert!(saw_mid_collapse, "collapse must animate through intermediate frames");
    assert_eq!(rt.state.tray_expand_progress(), 0.0);
    assert!(rt.find("menubar-tray-item-ov-0").is_none());
}

#[test]
fn menubar_tray_tooltip_sweep_never_opens_and_dwell_opens_centered() {
    let items: Vec<TrayIconViewItem> = (0..12)
        .map(|i| TrayIconViewItem::new(format!("t-{i}"), format!("App {i}")))
        .collect();
    let events = Arc::new(Mutex::new(Vec::<Option<(String, String, f32)>>::new()));
    let events_cb = Arc::clone(&events);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: true,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        callbacks: MenuBarCallbacks {
            on_tray_hover: Some(Arc::new(move |ev| {
                events_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, tip, ax)| (id.to_string(), tip.to_string(), ax)));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);

    // Sweep across 8 tray icons at 25ms/icon, then rest on Control Center for 500ms -> 0 tooltip opens!
    for i in 2..10 {
        let (x, y) = rt
            .find(&format!("menubar-tray-item-t-{i}"))
            .unwrap_or_else(|| panic!("find t-{i}"));
        rt.pointer_move(x, y);
        rt.frame(0.025);
    }
    let (ccx, ccy) = rt.find("menubar-control-center").expect("find control center");
    rt.pointer_move(ccx, ccy);
    for _ in 0..20 {
        rt.frame(0.025);
    }
    let show_count = events.lock().unwrap().iter().filter(|e| e.is_some()).count();
    assert_eq!(show_count, 0, "fast sweep to control center must produce 0 tooltip opens");

    // Dwell on an overflow icon (`t-1`) -> 0 opens at 400ms/525ms, then exactly 1 centered open at >= 550ms!
    let (tx, ty) = rt.find("menubar-tray-item-t-1").expect("find t-1");
    let expected_rect = rt.presented("menubar-tray-item-t-1").expect("t-1 rect").0;
    let expected_cx = expected_rect[0] + expected_rect[2] * 0.5;
    rt.pointer_move(tx, ty);
    rt.frame(0.0);
    for _ in 0..21 {
        rt.frame(0.025);
    }
    assert_eq!(
        events.lock().unwrap().iter().filter(|e| e.is_some()).count(),
        0,
        "built-in tooltip must stay hidden through 525ms (deliberately past Windows' 400ms hover time)"
    );
    rt.frame(0.025);
    rt.frame(0.025);
    let guard = events.lock().unwrap();
    let shows: Vec<_> = guard.iter().flatten().cloned().collect();
    assert_eq!(shows.len(), 1, "cold dwell 550ms should open tooltip once: {shows:?}");
    assert_eq!(shows[0].0, "t-1");
    assert!(
        (shows[0].2 - expected_cx).abs() < 0.5,
        "tooltip anchor {} must match icon center {expected_cx}",
        shows[0].2
    );
    drop(guard);

    // Slide to adjacent icon `t-2`: MUST immediately hide `t-1` (no 0ms/50ms scrub) and wait 480ms!
    let (t2x, t2y) = rt.find("menubar-tray-item-t-2").expect("find t-2");
    rt.pointer_move(t2x, t2y);
    rt.frame(0.0);
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&None),
        "sliding onto adjacent tray icon must immediately hard-hide previous tooltip"
    );
    for _ in 0..18 {
        rt.frame(0.025);
    }
    assert_eq!(
        events.lock().unwrap().iter().filter(|e| e.is_some()).count(),
        1,
        "adjacent cross-icon slide must NOT scrub-open before 480ms (450ms elapsed)"
    );
    rt.frame(0.025);
    rt.frame(0.025);
    let shows_after: Vec<_> = events.lock().unwrap().iter().flatten().cloned().collect();
    assert_eq!(shows_after.len(), 2, "adjacent icon opens after 480ms: {shows_after:?}");
    assert_eq!(shows_after[1].0, "t-2");

    rt.pointer_leave();
    rt.frame(1.0 / 60.0);
    assert_eq!(events.lock().unwrap().last(), Some(&None));
}

#[test]
fn menubar_tray_tooltip_suppressed_during_expand_and_hover_rehit() {
    let items: Vec<TrayIconViewItem> = (0..12)
        .map(|i| TrayIconViewItem::new(format!("t-{i}"), format!("App {i}")))
        .collect();
    let events = Arc::new(Mutex::new(Vec::<Option<(String, String, f32)>>::new()));
    let events_cb = Arc::clone(&events);

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: false,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        callbacks: MenuBarCallbacks {
            on_tray_hover: Some(Arc::new(move |ev| {
                events_cb
                    .lock()
                    .unwrap()
                    .push(ev.map(|(id, tip, ax)| (id.to_string(), tip.to_string(), ax)));
            })),
            ..Default::default()
        },
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (1440.0, MENUBAR_HEIGHT_DIP),
        Env::new(true, 1.5),
    );
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);

    // Stationary pointer on chevron clicks to expand -> chevron moves away leftward;
    // tooltip stays suppressed during animation and hover re-hits the icon under the cursor.
    let (cx, cy) = rt.find("menubar-tray-chevron").expect("find chevron");
    rt.pointer_move(cx, cy);
    rt.frame(1.0 / 60.0);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);

    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    let mid_shows = events.lock().unwrap().iter().filter(|e| e.is_some()).count();
    assert_eq!(mid_shows, 0, "tooltip must stay suppressed during expand animation");

    let rehit_id = rt
        .state
        .hovered_tray_id()
        .expect("hover must re-hit the tray icon now under the stationary cursor")
        .to_string();

    for _ in 0..38 {
        rt.frame(1.0 / 60.0);
    }
    let shows: Vec<_> = events
        .lock()
        .unwrap()
        .iter()
        .flatten()
        .cloned()
        .collect();
    assert_eq!(shows.len(), 1);
    assert_eq!(shows[0].0, rehit_id);
}

#[test]
fn menubar_tray_midframes_never_pollute_right_cluster_pixels() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping GPU tray midframe test (no headless GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));

    let mut items = Vec::with_capacity(22);
    for i in 0..16 {
        items.push(TrayIconViewItem::with_straight_rgba(
            format!("ov-{i}"),
            format!("Overflow {i}"),
            96,
            96,
            make_demo_icon_rgba([255, 72, 118], [190, 32, 74], [255, 240, 244], (i % 4) as u8),
        ));
    }
    for p in 0..6 {
        items.push(TrayIconViewItem::with_straight_rgba(
            format!("pin-{p}"),
            format!("Pinned {p}"),
            96,
            96,
            make_demo_icon_rgba([64, 156, 255], [22, 92, 214], [244, 248, 255], (p % 4) as u8),
        ));
    }

    for &scale in &[2.0_f32, 1.5_f32] {
        let bar_w_dip = 1920.0_f32;
        let pw = (bar_w_dip * scale).round() as u32;
        let ph = (MENUBAR_HEIGHT_DIP * scale).round() as u32;
        let target = Offscreen::new(&gpu.device, pw, ph);

        let bar_state = MenuBarState {
            active_app_name: "Cursor".to_string(),
            active_window_title: "WindowsEx".to_string(),
            tray_items: items.clone(),
            tray_expanded: false,
            volume_percent: 100,
            memory_percent: 25,
            clock_text: "11月26日 周四 18:45".to_string(),
            dark: true,
            backdrop_mode: MenuBarBackdropMode::FrostedBar,
            locale: UiLocale::ZhCn,
            ..Default::default()
        };
        let bar_view = |s: &MenuBarState, cx: &mut Cx<MenuBarState>| {
            el().w_full()
                .h_full()
                .child(dark_app_backdrop())
                .child(menubar_view(s, cx))
        };
        let mut rt = Runtime::new(
            bar_state,
            bar_view,
            (bar_w_dip, MENUBAR_HEIGHT_DIP),
            Env::new(true, scale),
        );
        rt.frame(0.0);

        let mut baseline_px: Option<Vec<u8>> = None;
        let pin0_rect = rt.presented("menubar-tray-item-pin-0").expect("pin-0").0;
        let strip_rect = rt.presented("menubar-tray-strip").expect("strip").0;
        let cc_rect = rt
            .presented("menubar-control-center")
            .expect("control center")
            .0;
        let pinned_left_px = (pin0_rect[0] * scale).floor() as u32;
        let strip_right_px = ((strip_rect[0] + strip_rect[2]) * scale).ceil() as u32;
        let cc_left_px = (cc_rect[0] * scale).floor() as u32;
        assert!(
            strip_right_px <= cc_left_px,
            "scale={scale}: tray strip right {strip_right_px}px must stay left of control center {cc_left_px}px"
        );

        for &p in &[0.0_f32, 0.25, 0.5, 1.0] {
            rt.update(|s, _| {
                s.tray_expanded = p > 0.0;
                s.set_tray_expand_progress(p);
            });
            rt.frame(0.0);
            macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            let px = target.read(&gpu.device);
            write_png(
                &out_dir.join(format!("tray_strip_s{scale}_p{p}.png")),
                pw,
                ph,
                &px,
            );

            if let Some(ref base) = baseline_px {
                for y in 0..ph {
                    let row_start = ((y * pw + pinned_left_px) * 4) as usize;
                    let row_end = ((y * pw + pw) * 4) as usize;
                    assert_eq!(
                        &px[row_start..row_end],
                        &base[row_start..row_end],
                        "scale={scale}, progress={p}: pixel mismatch at y={y} for x >= {pinned_left_px}"
                    );
                }
            } else {
                baseline_px = Some(px);
            }
        }
    }
}

#[test]
fn menubar_tray_and_chevron_hover_capsule_matches_volume() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping GPU tray hover capsule test (no headless GPU adapter)");
        return;
    };
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let scale = 2.0_f32;
    let bar_w_dip = 1440.0_f32;
    let pw = (bar_w_dip * scale).round() as u32;
    let ph = (MENUBAR_HEIGHT_DIP * scale).round() as u32;
    let target = Offscreen::new(&gpu.device, pw, ph);

    let mut items = demo_tray_items();
    for i in 0..4 {
        items.push(TrayIconViewItem::with_straight_rgba(
            format!("extra-{i}"),
            format!("Extra {i}"),
            96,
            96,
            make_demo_icon_rgba([90, 180, 255], [30, 100, 210], [255, 255, 255], i as u8),
        ));
    }

    let state = MenuBarState {
        active_app_name: "Finder".to_string(),
        tray_items: items,
        tray_expanded: false,
        volume_percent: 100,
        memory_percent: 25,
        clock_text: "11月26日 周四 18:45".to_string(),
        dark: true,
        backdrop_mode: MenuBarBackdropMode::TahoeTransparent,
        locale: UiLocale::ZhCn,
        ..Default::default()
    };

    let mut rt = Runtime::new(
        state,
        menubar_view,
        (bar_w_dip, MENUBAR_HEIGHT_DIP),
        Env::new(true, scale),
    );
    rt.set_transparent(true);
    rt.poll = Some(menubar_poll);
    rt.frame(0.0);

    let sample_alpha_2x2 = |px: &[u8], dip_x: f32, dip_y: f32| -> f32 {
        let px_x = (dip_x * scale).round() as u32;
        let px_y = (dip_y * scale).round() as u32;
        let mut sum = 0.0_f32;
        for dy in 0..2 {
            for dx in 0..2 {
                let idx = (((px_y + dy).min(ph - 1) * pw + (px_x + dx).min(pw - 1)) * 4 + 3)
                    as usize;
                sum += px[idx] as f32;
            }
        }
        sum / 4.0
    };

    let chev_rect = rt.presented("menubar-tray-chevron").expect("chevron").0;
    let tray_rect = rt.presented("menubar-tray-item-extra-1").expect("tray item").0;
    let cc_rect = rt
        .presented("menubar-control-center")
        .expect("control center")
        .0;

    // 1. Resting baseline -> zero extra capsule alpha inside hover margins beyond uniform bar scrim.
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let rest_px = target.read(&gpu.device);
    let bar_mid_y = chev_rect[1] + chev_rect[3] * 0.5;
    let bar_scrim_alpha = sample_alpha_2x2(&rest_px, bar_w_dip * 0.5, bar_mid_y);
    assert!(
        (sample_alpha_2x2(&rest_px, chev_rect[0] + 2.5, bar_mid_y) - bar_scrim_alpha).abs() <= 1.0
    );
    assert!(
        (sample_alpha_2x2(&rest_px, tray_rect[0] + 2.0, bar_mid_y) - bar_scrim_alpha).abs() <= 1.0
    );
    assert!(
        (sample_alpha_2x2(&rest_px, cc_rect[0] + 2.0, bar_mid_y) - bar_scrim_alpha).abs() <= 1.0
    );

    // 2. Default `tray_hover_bg == true` -> hover each button renders uniform capsule fill.
    assert!(rt.state.tray_hover_bg);
    let mut hover_alphas = Vec::new();
    for (key, probe_dx, tag) in [
        ("menubar-tray-chevron", 2.5_f32, "chevron"),
        ("menubar-tray-item-extra-1", 2.0_f32, "tray"),
        ("menubar-control-center", 2.0_f32, "cc"),
    ] {
        let r = rt.presented(key).expect(key).0;
        rt.pointer_move(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
        for _ in 0..18 {
            rt.frame(1.0 / 60.0);
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
        let px = target.read(&gpu.device);
        write_png(&out_dir.join(format!("tray_hover_{tag}.png")), pw, ph, &px);
        let alpha = sample_alpha_2x2(&px, r[0] + probe_dx, r[1] + r[3] * 0.5);
        assert!(alpha > 20.0, "{key} hover capsule alpha unexpectedly low: {alpha}");
        hover_alphas.push((key, alpha));
    }
    let chev_alpha = hover_alphas[0].1;
    let tray_hover_alpha = hover_alphas[1].1;
    let cc_alpha = hover_alphas[2].1;
    assert!(
        (chev_alpha - tray_hover_alpha).abs() <= 6.0,
        "menubar-tray-chevron hover alpha {chev_alpha} must match tray item hover alpha {tray_hover_alpha}"
    );
    assert!(
        chev_alpha > cc_alpha + 10.0 && tray_hover_alpha > cc_alpha + 10.0,
        "tray/chevron hover alphas ({chev_alpha}, {tray_hover_alpha}) must exceed control center hover alpha ({cc_alpha}) by > 10"
    );

    // 3. Pressed state on tray item increases capsule alpha over hover.
    rt.pointer_move(tray_rect[0] + tray_rect[2] * 0.5, tray_rect[1] + tray_rect[3] * 0.5);
    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_down(tray_rect[0] + tray_rect[2] * 0.5, tray_rect[1] + tray_rect[3] * 0.5);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let press_px = target.read(&gpu.device);
    write_png(&out_dir.join("tray_press_icon.png"), pw, ph, &press_px);
    let press_alpha = sample_alpha_2x2(&press_px, tray_rect[0] + 2.0, tray_rect[1] + tray_rect[3] * 0.5);
    assert!(
        press_alpha > tray_hover_alpha,
        "pressed alpha {press_alpha} must exceed hover alpha {tray_hover_alpha}"
    );
    rt.pointer_up(tray_rect[0] + tray_rect[2] * 0.5, tray_rect[1] + tray_rect[3] * 0.5);

    // 4. With `tray_hover_bg = false`, hovering tray icon adds zero rounded background pill.
    rt.pointer_move(10.0, bar_mid_y);
    rt.update(|st, _| st.set_tray_hover_bg(false));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_move(
        tray_rect[0] + tray_rect[2] * 0.5,
        tray_rect[1] + tray_rect[3] * 0.5,
    );
    for _ in 0..18 {
        rt.frame(1.0 / 60.0);
    }
    macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt);
    let no_hover_bg_px = target.read(&gpu.device);
    let no_hover_bg_alpha = sample_alpha_2x2(&no_hover_bg_px, tray_rect[0] + 2.0, bar_mid_y);
    assert!(
        (no_hover_bg_alpha - bar_scrim_alpha).abs() <= 1.0,
        "disabled tray hover focus must not paint background fill (got {no_hover_bg_alpha} vs scrim {bar_scrim_alpha})"
    );
}

#[test]
fn p0_p1_visual_qa_snapshots() {
    let Some(gpu) = Gpu::test_headless() else {
        eprintln!("shell-ui: skipping P0/P1 visual QA GPU snapshots (no headless GPU adapter)");
        return;
    };
    let qa_dir = std::env::var_os("RUNE_QA_SNAPSHOT_DIR").map(PathBuf::from);
    let scale = 2.0_f32;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

    // 1. Dock with P0.2 red unread badges (3, 12, 99+) & P1.2 OLE drop highlight (top: app highlight, bottom: trash highlight)
    {
        let w_dip = 680.0_f32;
        let h_dip = DOCK_WINDOW_HEIGHT_DIP;
        let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
        let build_dock = |drop_idx: Option<usize>| {
            let mut items = demo_dock_items();
            items[0].unread_count = 3;
            items[1].unread_count = 12;
            items[3].unread_count = 128; // -> "99+"
            let mut st = DockState::new(items, DockCallbacks::default(), (w_dip, h_dip));
            if drop_idx == Some(usize::MAX) {
                let idx = st.recycle_bin_slot_index();
                st.set_drag_drop_hover_index(Some(idx));
            } else {
                st.set_drag_drop_hover_index(drop_idx);
            }
            st
        };
        fn dock_qa_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
            let b = s.current_resting_bounds();
            el().w_full()
                .h_full()
                .child(wallpaper_backdrop())
                .child(
                    simulated_host_backdrop(b.x, b.y, b.width, b.height, b.radius, false)
                        .live_rect(s.pill_rect_live()),
                )
                .child(dock_view(s, cx))
        }
        let target = Offscreen::new(&gpu.device, pw, ph);

        let mut rt_top = Runtime::new(
            build_dock(Some(1)),
            dock_qa_view,
            (w_dip, h_dip),
            Env::new(true, scale),
        );
        rt_top.poll = Some(dock_poll);
        rt_top.frame(0.0);
        for _ in 0..8 {
            rt_top.frame(1.0 / 60.0);
        }
        assert!(rt_top.presented("dock-badge-explorer").is_some());
        assert!(rt_top.presented("dock-badge-cursor").is_some());
        assert!(rt_top.presented("dock-badge-terminal").is_some());
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_top);
        let top_px = target.read(&gpu.device);

        let mut rt_bot = Runtime::new(
            build_dock(Some(usize::MAX)),
            dock_qa_view,
            (w_dip, h_dip),
            Env::new(true, scale),
        );
        rt_bot.poll = Some(dock_poll);
        rt_bot.frame(0.0);
        for _ in 0..8 {
            rt_bot.frame(1.0 / 60.0);
        }
        macos_optical::render_runtime_to_offscreen(&mut renderer, &gpu.device, &gpu.queue, &target, &mut rt_bot);
        let bot_px = target.read(&gpu.device);

        let (out_w, out_h, combined) =
            vstack_rgba(&top_px, pw, ph, &bot_px, ph, 8, [12, 14, 20, 255]);
        if let Some(ref dir) = qa_dir {
            write_png(&dir.join("qa_dock_badges_and_drop.png"), out_w, out_h, &combined);
        }
    }

    // 2. P1.1 Control Center (zh-CN + en-US) with native Wlanapi Wi-Fi SSID & \\.\LCD Brightness slider
    {
        const PAD: f32 = 22.0;
        let render_cc = |renderer: &mut Renderer, cc: ControlCenterState| -> (u32, u32, Vec<u8>) {
            let content = PopoverContent::ControlCenter(cc);
            let (cw, ch) = compute_popover_size_dip(&content);
            assert!(
                (ch - (CONTROL_CENTER_TOTAL_HEIGHT_DIP + CC_FULL_CARD_HEIGHT_DIP + CC_GAP_DIP))
                    .abs()
                    < 0.1
            );
            let w_dip = cw + PAD * 2.0;
            let h_dip = ch + PAD * 2.0;
            let (pw, ph) = ((w_dip * scale) as u32, (h_dip * scale) as u32);
            fn cc_qa_view(s: &PopoverState, cx: &mut Cx<PopoverState>) -> El {
                let (cw, ch) = s.size_dip();
                let radius = s.corner_radius_dip();
                el().w_full()
                    .h_full()
                    .child(wallpaper_backdrop())
                    .child(simulated_host_backdrop(22.0, 22.0, cw, ch, radius, true))
                    .child(
                        el().absolute(22.0, 22.0)
                            .size(cw, ch)
                            .child(popover_view(s, cx)),
                    )
            }
            let mut pop = PopoverState::new(content, PopoverCallbacks::default());
            pop.snap_open_settled();
            let mut rt = Runtime::new(pop, cc_qa_view, (w_dip, h_dip), Env::new(true, scale));
            rt.frame(0.0);
            assert!(rt.presented("cc-display-card").is_some());
            assert!(rt.presented("cc-brightness-label").is_some());
            let target = Offscreen::new(&gpu.device, pw, ph);
            macos_optical::render_runtime_to_offscreen(renderer, &gpu.device, &gpu.queue, &target, &mut rt);
            (pw, ph, target.read(&gpu.device))
        };

        let (lw, lh, zh_px) = render_cc(
            &mut renderer,
            ControlCenterState {
                volume_percent: 68,
                is_muted: false,
                wifi_connected: true,
                wifi_ssid: Some("Studio-5G".to_string()),
                brightness_percent: Some(72),
                media_title: Some("we never beat".to_string()),
                media_artist: Some("秋落雨".to_string()),
                media_artwork: None,
                media_is_playing: true,
                cpu_percent: 12,
                memory_percent: 42,
                dock_auto_hide: true,
                desktop_icons_visible: true,
                locale: UiLocale::ZhCn,
                ..Default::default()
            },
        );
        let (rw, rh, en_px) = render_cc(
            &mut renderer,
            ControlCenterState {
                volume_percent: 44,
                is_muted: true,
                wifi_connected: false,
                wifi_ssid: Some(String::new()),
                brightness_percent: Some(85),
                media_title: Some("Midnight City".to_string()),
                media_artist: Some("M83".to_string()),
                media_artwork: None,
                media_is_playing: false,
                cpu_percent: 8,
                memory_percent: 38,
                dock_auto_hide: false,
                desktop_icons_visible: false,
                locale: UiLocale::EnUs,
                ..Default::default()
            },
        );
        let (out_w, out_h, combined) =
            hstack_rgba((lw, lh, &zh_px), (rw, rh, &en_px), 10, [14, 16, 22, 255]);
        if let Some(ref dir) = qa_dir {
            write_png(
                &dir.join("qa_cc_brightness_wifi_zh_en.png"),
                out_w,
                out_h,
                &combined,
            );
        }
    }
}
