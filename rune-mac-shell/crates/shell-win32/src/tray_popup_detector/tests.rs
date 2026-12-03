use super::*;

const MENUBAR_1X: ScreenRectPx = ScreenRectPx::new(0, 0, 1920, 28);
const ICON_A_RECT: ScreenRectPx = ScreenRectPx::new(1720, 0, 1744, 28);
const ICON_B_RECT: ScreenRectPx = ScreenRectPx::new(1748, 0, 1772, 28);
const ICON_C_RECT: ScreenRectPx = ScreenRectPx::new(1776, 0, 1800, 28);

fn key(name: &str) -> TrayStableKey {
    TrayStableKey::normalize_raw(name)
}

fn geo(icon_rect: ScreenRectPx, cursor_px: (i32, i32), dpi_scale: f32) -> HoverGeoContext {
    HoverGeoContext {
        icon_rect_px: icon_rect,
        cursor_px,
        menubar_rect_px: MENUBAR_1X,
        dpi_scale,
    }
}

fn make_win(
    hwnd: isize,
    pid: u32,
    owner_hwnd: isize,
    rect: ScreenRectPx,
    style: u32,
    ex_style: u32,
) -> TopLevelWindowInfo {
    TopLevelWindowInfo {
        hwnd,
        pid,
        owner_hwnd,
        rect,
        style,
        ex_style,
        is_visible: true,
        cloaked: 0,
        is_menu_class: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_enter(
    stable_key: &str,
    id: &str,
    owner_pid: u32,
    owner_hwnd: isize,
    u_version: u32,
    now_ms: u64,
    icon_rect_px: ScreenRectPx,
    cursor_px: (i32, i32),
) -> TrayHoverEnterInput {
    let mut tree_pids = HashSet::new();
    tree_pids.insert(owner_pid);
    TrayHoverEnterInput {
        key: key(stable_key),
        id: id.to_string(),
        owner_pid,
        owner_hwnd,
        tree_pids,
        u_version,
        supports_nin_popup: false,
        now_ms,
        cursor_px,
        icon_rect_px,
        menubar_rect_px: MENUBAR_1X,
        dpi_scale: 1.0,
    }
}

#[test]
fn detector_condition_a_detects_new_window_by_pid_tree_or_owner_and_filters_noise() {
    let mut det = ExternalTrayPopupDetector::new();
    let k = key(r"c:\program files\argus\argusmonitor.exe#1");
    let mut tree = HashSet::new();
    tree.insert(2001);
    tree.insert(2002); // child helper PID

    // Pre-existing main window at t=0.
    let main_win = make_win(
        100,
        2001,
        0,
        ScreenRectPx::new(400, 260, 1200, 860),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
    );
    det.begin_hover(k.clone(), 2001, 50, tree, &[main_win]);
    assert_eq!(det.baseline_len(), 1);

    let ctx = geo(ICON_A_RECT, (1732, 14), 1.0);

    // Cloaked, hidden, tiny (<= 8px), and unrelated windows must all be ignored.
    let mut cloaked = make_win(
        101,
        2001,
        50,
        ScreenRectPx::new(1600, 32, 1880, 240),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    cloaked.cloaked = 1;
    let mut hidden = cloaked;
    hidden.hwnd = 102;
    hidden.cloaked = 0;
    hidden.is_visible = false;
    let tiny = make_win(
        103,
        2001,
        50,
        ScreenRectPx::new(1720, 32, 1728, 40), // 8x8 -> must be > 8
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let unrelated = make_win(
        104,
        9999,
        0,
        ScreenRectPx::new(1600, 32, 1880, 240),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );

    assert!(det.evaluate(&[main_win, cloaked, hidden, tiny, unrelated], ctx).is_none());
    assert!(!det.has_active_custom_popup());
    assert!(!det.is_known_custom_flyout(&k));

    // New child-tree flyout triggers Condition A and records into `known_custom_flyout_icons`.
    let child_flyout = make_win(
        201,
        2002,
        0,
        ScreenRectPx::new(1580, 32, 1880, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let hit = det
        .evaluate(&[main_win, child_flyout], ctx)
        .expect("child process flyout must match Condition A");
    assert_eq!(hit.hwnd, 201);
    assert_eq!(hit.kind, ExternalPopupMatchKind::ConditionANewWindow);
    assert!(det.has_active_custom_popup());
    assert!(det.is_known_custom_flyout(&k));
    assert!(det.is_cursor_inside_active_popup((1700, 100)));
    assert!(!det.is_cursor_inside_active_popup((1500, 100)));

    // Window owned via `GW_OWNER == owner_hwnd` from another PID also matches Condition A.
    let owned_flyout = make_win(
        202,
        8888,
        50,
        ScreenRectPx::new(1600, 32, 1860, 220),
        TRAY_POPUP_WS_POPUP,
        0,
    );
    let hit2 = det
        .evaluate(&[main_win, owned_flyout], ctx)
        .expect("GW_OWNER-linked flyout must match Condition A");
    assert_eq!(hit2.hwnd, 202);
    assert_eq!(hit2.kind, ExternalPopupMatchKind::ConditionANewWindow);
}

#[test]
fn detector_condition_b_relocated_baseline_respects_240dip_and_ignores_distant_main_resize() {
    let mut det = ExternalTrayPopupDetector::new();
    let k = key(r"c:\apps\weather\weather.exe#1");
    let mut tree = HashSet::new();
    tree.insert(3001);

    // Recycled offscreen flyout + main window in center of screen both visible at t=0.
    let offscreen_flyout = make_win(
        301,
        3001,
        0,
        ScreenRectPx::new(-32000, -32000, -31700, -31800),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let main_win = make_win(
        302,
        3001,
        0,
        ScreenRectPx::new(200, 350, 900, 850),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
    );
    det.begin_hover(k.clone(), 3001, 60, tree, &[offscreen_flyout, main_win]);

    // Main window resizes in the center of the screen (> 240 DIP away): must NOT trigger B.
    let main_resized = make_win(
        302,
        3001,
        0,
        ScreenRectPx::new(200, 350, 960, 880),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
    );
    let ctx_1x = geo(ICON_A_RECT, (1732, 14), 1.0);
    assert!(det.evaluate(&[offscreen_flyout, main_resized], ctx_1x).is_none());
    assert!(!det.is_known_custom_flyout(&k));

    // Recycled flyout moves to 360px below icon: > 240px at 1.0x DPI, but <= 480px at 2.0x DPI!
    let moved_360 = make_win(
        301,
        3001,
        0,
        ScreenRectPx::new(1600, 374, 1860, 560),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    assert!(det.evaluate(&[moved_360, main_resized], ctx_1x).is_none());

    let ctx_2x = geo(ICON_A_RECT, (1732, 14), 2.0);
    let hit_2x = det
        .evaluate(&[moved_360, main_resized], ctx_2x)
        .expect("360px <= 240*2.0 must match Condition B at 200% DPI");
    assert_eq!(hit_2x.hwnd, 301);
    assert_eq!(hit_2x.kind, ExternalPopupMatchKind::ConditionBBaselineRelocated);
    assert!(det.is_known_custom_flyout(&k));
}

#[test]
fn detector_condition_c_reentered_flyout_and_menu_without_polluting_known_set() {
    let mut det = ExternalTrayPopupDetector::new();
    let k = key(r"c:\apps\clash\clash.exe#1");
    let mut tree = HashSet::new();
    tree.insert(4001);

    // Already-expanded WS_POPUP flyout positioned 8px below MenuBar when re-entering icon.
    let open_flyout = make_win(
        401,
        4001,
        0,
        ScreenRectPx::new(1580, 36, 1880, 290),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_NOACTIVATE,
    );
    // Normal app window right under MenuBar has WS_EX_APPWINDOW -> must NOT match C.
    let app_window = make_win(
        402,
        4001,
        0,
        ScreenRectPx::new(100, 28, 1100, 720),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
    );
    det.begin_hover(k.clone(), 4001, 70, tree, &[open_flyout, app_window]);

    let ctx = geo(ICON_A_RECT, (1732, 14), 1.0);
    assert!(det.evaluate(&[app_window], ctx).is_none());

    let hit = det
        .evaluate(&[open_flyout, app_window], ctx)
        .expect("already-open flyout below MenuBar must match Condition C");
    assert_eq!(hit.hwnd, 401);
    assert_eq!(hit.kind, ExternalPopupMatchKind::ConditionCReenteredFlyout);
    assert!(det.has_active_custom_popup());
    // Condition C alone must NOT add to `known_custom_flyout_icons`.
    assert!(!det.is_known_custom_flyout(&k));

    // `#32768` menu from any PID positioned <= 180 DIP below MenuBar also matches Condition C.
    let mut menu_win = make_win(
        403,
        9999,
        0,
        ScreenRectPx::new(1680, 32, 1860, 260),
        TRAY_POPUP_WS_POPUP,
        0,
    );
    menu_win.is_menu_class = true;
    let hit_menu = det
        .evaluate(&[app_window, menu_win], ctx)
        .expect("#32768 menu below MenuBar must match Condition C");
    assert_eq!(hit_menu.hwnd, 403);
    assert_eq!(hit_menu.kind, ExternalPopupMatchKind::ConditionCReenteredFlyout);
}

#[test]
fn click_during_hover_prevents_polluting_known_custom_flyout_icons() {
    let mut det = ExternalTrayPopupDetector::new();
    let k = key(r"c:\apps\normal\normal.exe#1");
    let mut tree = HashSet::new();
    tree.insert(5001);

    det.begin_hover(k.clone(), 5001, 80, tree, &[]);
    det.mark_clicked();

    let click_menu = make_win(
        501,
        5001,
        80,
        ScreenRectPx::new(1650, 32, 1850, 250),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let hit = det.evaluate(&[click_menu], geo(ICON_A_RECT, (1732, 14), 1.0));
    assert!(hit.is_some());
    assert!(
        !det.is_known_custom_flyout(&k),
        "windows opened after click must NEVER pollute known_custom_flyout_icons"
    );
}

#[test]
fn scenario_1_argus_monitor_zero_frame_flash_and_nin_popup_close_protection() {
    let mut fsm = TrayHoverProtocolFsm::new();
    let argus_key = r"c:\program files\argus monitor\argusmonitor.exe#1";
    let icon_center = (1732, 14);

    // t = 0 ms: enter V4 Argus icon -> immediate WM_MOUSEMOVE, never throttled.
    let a0 = fsm.on_enter(
        make_enter(argus_key, "argus", 6001, 600, 4, 0, ICON_A_RECT, icon_center),
        &[],
    );
    assert_eq!(
        a0,
        vec![TrayHoverProtocolAction::SendMouseMove {
            id: "argus".into(),
            cursor_px: icon_center,
            immediate: true,
        }]
    );

    // t = 15 ms: micro-move throttled (< 35ms); t = 40 ms: micro-move forwarded.
    assert!(fsm.on_pointer_move((1733, 14), 15).is_empty());
    assert_eq!(
        fsm.on_pointer_move((1734, 15), 40),
        vec![TrayHoverProtocolAction::SendMouseMove {
            id: "argus".into(),
            cursor_px: (1734, 15),
            immediate: false,
        }]
    );

    // t = 200 ms: NIN_POPUPOPEN fired for V4 icon; built-in tip NOT shown.
    let a200 = fsm.on_tick(200, &[], (1734, 15));
    assert_eq!(
        a200,
        vec![TrayHoverProtocolAction::SendNinPopupOpen {
            id: "argus".into(),
            cursor_px: (1734, 15),
        }]
    );
    assert!(fsm.is_nin_popup_open_sent());
    assert!(!fsm.is_builtin_tooltip_visible());

    // t = 320 ms: Argus spawns its temperature flyout below the MenuBar.
    let argus_flyout = make_win(
        6010,
        6001,
        600,
        ScreenRectPx::new(1560, 30, 1890, 310),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW | TRAY_POPUP_WS_EX_NOACTIVATE,
    );
    let a320 = fsm.on_win_event(
        WINEVENT_OBJECT_SHOW,
        6001,
        6010,
        &[argus_flyout],
        (1734, 15),
    );
    assert_eq!(a320, vec![TrayHoverProtocolAction::HardHideBuiltinTooltip]);
    assert!(fsm.is_suppressed_for_current_hover());
    assert!(fsm.is_known_custom_flyout(&key(argus_key)));

    // t = 550 ms: built-in tooltip deadline passes with ZERO ShowBuiltinTooltip emitted!
    let a550 = fsm.on_tick(550, &[argus_flyout], (1734, 15));
    assert!(a550.is_empty());
    assert!(!fsm.is_builtin_tooltip_visible());

    // t = 650 ms: cursor leaves icon directly into Argus flyout rect -> MUST NOT send NIN_POPUPCLOSE!
    let a_into_flyout = fsm.on_leave((1730, 120), false, 650, &[argus_flyout]);
    assert!(
        !a_into_flyout
            .iter()
            .any(|a| matches!(a, TrayHoverProtocolAction::SendNinPopupClose { .. })),
        "leaving icon into custom flyout must NOT send NIN_POPUPCLOSE"
    );
    assert_eq!(fsm.active_id(), Some("argus"));

    // t = 900 ms: cursor finally leaves Argus flyout onto desktop -> NOW send NIN_POPUPCLOSE!
    let a_exit_all = fsm.on_leave((1200, 500), false, 900, &[argus_flyout]);
    assert_eq!(
        a_exit_all,
        vec![TrayHoverProtocolAction::SendNinPopupClose {
            id: "argus".into(),
            cursor_px: (1200, 500),
        }]
    );
    assert_eq!(fsm.active_id(), None);
}

#[test]
fn scenario_2_slow_custom_panel_0ms_hard_preemption_via_winevent() {
    let mut fsm = TrayHoverProtocolFsm::new();
    let slow_key = r"c:\apps\slowpanel\slowpanel.exe#1";
    let cursor = (1732, 14);

    let _ = fsm.on_enter(
        make_enter(slow_key, "slow", 7001, 700, 3, 0, ICON_A_RECT, cursor),
        &[],
    );
    // Legacy uVersion=3 icon must never emit NIN_POPUPOPEN at t=200ms.
    assert!(fsm.on_tick(200, &[], cursor).is_empty());
    assert!(!fsm.is_nin_popup_open_sent());

    // t = 550 ms: no panel yet -> built-in tooltip displays.
    let a550 = fsm.on_tick(550, &[], cursor);
    assert_eq!(
        a550,
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip { id: "slow".into() }]
    );
    assert!(fsm.is_builtin_tooltip_visible());

    // t = 700 ms: slow custom panel spawns -> EVENT_OBJECT_SHOW immediately emits 0ms HardHide!
    let slow_panel = make_win(
        7010,
        7001,
        700,
        ScreenRectPx::new(1580, 32, 1880, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let a700 = fsm.on_win_event(WINEVENT_OBJECT_SHOW, 7001, 7010, &[slow_panel], cursor);
    assert_eq!(a700, vec![TrayHoverProtocolAction::HardHideBuiltinTooltip]);
    assert!(!fsm.is_builtin_tooltip_visible());
    assert!(fsm.is_suppressed_for_current_hover());
    assert!(fsm.is_known_custom_flyout(&key(slow_key)));

    // Further ticks stay locked suppressed during this hover session.
    assert!(fsm.on_tick(1200, &[slow_panel], cursor).is_empty());
    assert!(!fsm.is_builtin_tooltip_visible());

    // Also verify EVENT_SYSTEM_MENUPOPUPSTART preempts immediately when visible.
    let _ = fsm.on_leave((500, 500), false, 1300, &[]);
    let _ = fsm.on_enter(
        make_enter(r"c:\apps\menuapp\menuapp.exe#1", "menuapp", 7002, 702, 3, 2000, ICON_B_RECT, (1760, 14)),
        &[],
    );
    assert_eq!(
        fsm.on_tick(2550, &[], (1760, 14)),
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip {
            id: "menuapp".into()
        }]
    );
    let a_menu = fsm.on_win_event(WINEVENT_SYSTEM_MENUPOPUPSTART, 7002, 7020, &[], (1760, 14));
    assert_eq!(a_menu, vec![TrayHoverProtocolAction::HardHideBuiltinTooltip]);
    assert!(!fsm.is_builtin_tooltip_visible());
    assert!(fsm.is_suppressed_for_current_hover());
}

#[test]
fn scenario_3_existing_center_main_window_does_not_false_suppress_tooltip() {
    let mut fsm = TrayHoverProtocolFsm::new();
    let app_key = r"c:\apps\editor\editor.exe#1";
    let cursor = (1732, 14);

    let main_win = make_win(
        8010,
        8001,
        0,
        ScreenRectPx::new(360, 260, 1360, 860),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
    );

    let _ = fsm.on_enter(
        make_enter(app_key, "editor", 8001, 800, 3, 0, ICON_A_RECT, cursor),
        &[main_win],
    );
    assert!(!fsm.is_suppressed_for_current_hover());
    assert!(!fsm.detector().has_active_custom_popup());

    // Even if the distant main window resizes slightly in the center, tooltip still appears at 550ms.
    let main_win_resized = make_win(
        8010,
        8001,
        0,
        ScreenRectPx::new(360, 260, 1400, 880),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
    );
    let a_loc = fsm.on_win_event(
        WINEVENT_OBJECT_LOCATIONCHANGE,
        8001,
        8010,
        &[main_win_resized],
        cursor,
    );
    assert!(a_loc.is_empty());
    assert!(!fsm.is_suppressed_for_current_hover());

    let a550 = fsm.on_tick(550, &[main_win_resized], cursor);
    assert_eq!(
        a550,
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip {
            id: "editor".into()
        }]
    );
    assert!(fsm.is_builtin_tooltip_visible());
    assert!(!fsm.is_known_custom_flyout(&key(app_key)));
}

#[test]
fn scenario_4_cross_icon_slide_into_known_flyout_and_unknown_icon_prevents_scrub_flash() {
    let mut fsm = TrayHoverProtocolFsm::new();
    let key_a = r"c:\apps\a\a.exe#1";
    let key_b = r"c:\apps\argus\argus.exe#1";
    let key_c = r"c:\apps\c\c.exe#1";

    // Learn B as a known custom flyout icon first.
    let _ = fsm.on_enter(
        make_enter(key_b, "b", 9002, 902, 4, 0, ICON_B_RECT, (1760, 14)),
        &[],
    );
    let b_flyout = make_win(
        9020,
        9002,
        902,
        ScreenRectPx::new(1600, 32, 1880, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let _ = fsm.on_tick(250, &[b_flyout], (1760, 14));
    assert!(fsm.is_known_custom_flyout(&key(key_b)));
    let _ = fsm.on_leave((500, 500), false, 300, &[]);
    fsm.on_leave_zone();

    // Hover normal icon A -> built-in tooltip appears at t = 1000 + 550 = 1550 ms.
    let _ = fsm.on_enter(
        make_enter(key_a, "a", 9001, 901, 3, 1000, ICON_A_RECT, (1732, 14)),
        &[],
    );
    assert_eq!(
        fsm.on_tick(1550, &[], (1732, 14)),
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip { id: "a".into() }]
    );

    // Slide horizontally from A to known custom flyout icon B at t = 1600 ms.
    let slide_to_b = fsm.on_enter(
        make_enter(key_b, "b", 9002, 902, 4, 1600, ICON_B_RECT, (1760, 14)),
        &[],
    );
    assert_eq!(
        slide_to_b,
        vec![
            TrayHoverProtocolAction::HardHideBuiltinTooltip,
            TrayHoverProtocolAction::SendMouseMove {
                id: "b".into(),
                cursor_px: (1760, 14),
                immediate: true,
            },
        ]
    );
    assert!(!fsm.is_builtin_tooltip_visible());

    // Old 50ms Scrub time (1650ms) and regular 480ms switch time (2080ms) must NOT show tip
    // because B is in `known_custom_flyout_icons` (750ms deadline = 2350ms)!
    assert!(fsm.on_tick(1650, &[], (1760, 14)).is_empty());
    assert_eq!(
        fsm.on_tick(1800, &[], (1760, 14)),
        vec![TrayHoverProtocolAction::SendNinPopupOpen {
            id: "b".into(),
            cursor_px: (1760, 14),
        }]
    );
    assert!(fsm.on_tick(2080, &[], (1760, 14)).is_empty());
    assert!(fsm.on_tick(2349, &[], (1760, 14)).is_empty());
    assert!(!fsm.is_builtin_tooltip_visible());

    // B's flyout arrives at t = 2200+ (here tested at 2349 -> let's test fallback at 2350 too,
    // then test cross-slide to unknown icon C at 480ms!).
    assert_eq!(
        fsm.on_tick(2350, &[], (1760, 14)),
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip { id: "b".into() }]
    );

    // Now slide horizontally from B (tip visible) to unknown icon C at t = 2400 ms -> 480ms!
    let slide_to_c = fsm.on_enter(
        make_enter(key_c, "c", 9003, 903, 3, 2400, ICON_C_RECT, (1788, 14)),
        &[],
    );
    assert_eq!(
        slide_to_c,
        vec![
            TrayHoverProtocolAction::HardHideBuiltinTooltip,
            TrayHoverProtocolAction::SendNinPopupClose {
                id: "b".into(),
                cursor_px: (1788, 14),
            },
            TrayHoverProtocolAction::SendMouseMove {
                id: "c".into(),
                cursor_px: (1788, 14),
                immediate: true,
            },
        ]
    );
    assert!(fsm.on_tick(2879, &[], (1788, 14)).is_empty());
    assert_eq!(
        fsm.on_tick(2880, &[], (1788, 14)),
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip { id: "c".into() }]
    );
}

#[test]
fn mouse_button_down_immediately_hard_hides_and_locks_hover_session() {
    let mut fsm = TrayHoverProtocolFsm::new();
    let k = r"c:\apps\clicktest\clicktest.exe#1";
    let cursor = (1732, 14);

    let _ = fsm.on_enter(
        make_enter(k, "click", 9501, 950, 4, 0, ICON_A_RECT, cursor),
        &[],
    );
    assert_eq!(
        fsm.on_tick(200, &[], cursor),
        vec![TrayHoverProtocolAction::SendNinPopupOpen {
            id: "click".into(),
            cursor_px: cursor,
        }]
    );
    assert_eq!(
        fsm.on_tick(550, &[], cursor),
        vec![TrayHoverProtocolAction::ShowBuiltinTooltip {
            id: "click".into()
        }]
    );

    // Mouse down immediately hard-hides, marks clicked, and locks hover suppressed.
    let down = fsm.on_mouse_button_down();
    assert_eq!(down, vec![TrayHoverProtocolAction::HardHideBuiltinTooltip]);
    assert!(!fsm.is_builtin_tooltip_visible());
    assert!(fsm.is_suppressed_for_current_hover());
    assert!(fsm.detector().is_clicked_in_current_hover());

    // App spawns a click menu -> must NOT pollute `known_custom_flyout_icons`.
    let click_popup = make_win(
        9510,
        9501,
        950,
        ScreenRectPx::new(1650, 32, 1850, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
    );
    let _ = fsm.on_win_event(WINEVENT_OBJECT_SHOW, 9501, 9510, &[click_popup], cursor);
    assert!(!fsm.is_known_custom_flyout(&key(k)));
    assert!(fsm.on_tick(1200, &[click_popup], cursor).is_empty());

    // Also verify clicking early (t=100ms, before 200ms/550ms) cancels both timers.
    let _ = fsm.on_leave((500, 500), false, 1300, &[]);
    let _ = fsm.on_enter(
        make_enter(k, "click", 9501, 950, 4, 2000, ICON_A_RECT, cursor),
        &[],
    );
    assert_eq!(
        fsm.on_mouse_button_down(),
        vec![TrayHoverProtocolAction::HardHideBuiltinTooltip]
    );
    assert!(fsm.on_tick(2200, &[], cursor).is_empty());
    assert!(fsm.on_tick(2600, &[], cursor).is_empty());
    assert!(!fsm.is_nin_popup_open_sent());
    assert!(!fsm.is_builtin_tooltip_visible());
}

#[test]
fn v4_leave_before_200ms_does_not_emit_spurious_nin_popup_close() {
    let mut fsm = TrayHoverProtocolFsm::new();
    let k = r"c:\apps\quick\quick.exe#1";
    let _ = fsm.on_enter(
        make_enter(k, "quick", 9601, 960, 4, 0, ICON_A_RECT, (1732, 14)),
        &[],
    );
    let leave = fsm.on_leave((1200, 400), false, 120, &[]);
    assert!(leave.is_empty());
    assert_eq!(fsm.active_id(), None);
}

#[test]
fn winevent_fast_path_filter_matches_expected_events_and_zero_overhead_when_idle() {
    use crate::window_tracker::should_dispatch_tray_hover_winevent;

    // watched_pid == 0 -> always false regardless of event.
    assert!(!should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_SHOW,
        0,
        0,
        1234,
        0,
        true
    ));
    assert!(!should_dispatch_tray_hover_winevent(
        WINEVENT_SYSTEM_MENUPOPUPSTART,
        0,
        0,
        1234,
        0,
        true
    ));
    assert!(!should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_LOCATIONCHANGE,
        0,
        0,
        1234,
        0,
        false
    ));

    // EVENT_OBJECT_LOCATIONCHANGE: strictly watched_pid only.
    assert!(should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_LOCATIONCHANGE,
        2000,
        500,
        2000,
        0,
        false
    ));
    assert!(!should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_LOCATIONCHANGE,
        2000,
        500,
        3000,
        500,
        true
    ));

    // EVENT_OBJECT_SHOW: pid match OR owner_hwnd match OR #32768 menu class.
    assert!(should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_SHOW,
        2000,
        500,
        2000,
        0,
        false
    ));
    assert!(should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_SHOW,
        2000,
        500,
        3000,
        500,
        false
    ));
    assert!(should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_SHOW,
        2000,
        500,
        3000,
        0,
        true
    ));
    assert!(!should_dispatch_tray_hover_winevent(
        WINEVENT_OBJECT_SHOW,
        2000,
        500,
        3000,
        999,
        false
    ));

    // EVENT_SYSTEM_MENUPOPUPSTART: fires whenever watched_pid != 0.
    assert!(should_dispatch_tray_hover_winevent(
        WINEVENT_SYSTEM_MENUPOPUPSTART,
        2000,
        500,
        9999,
        0,
        false
    ));
}

// ---------------------------------------------------------------------------
// Click-triggered MenuBar alignment FSM
// ---------------------------------------------------------------------------

fn align_ev(event: u32, pid: u32, hwnd: isize, rect: ScreenRectPx, now_ms: u64) -> TrayMenuAlignEvent {
    TrayMenuAlignEvent {
        event,
        pid,
        hwnd,
        rect,
        style: TRAY_POPUP_WS_POPUP,
        is_maximized: false,
        is_menu_class: false,
        max_width_px: 520,
        now_ms,
    }
}

/// Spec: the clicked pid shows a menu at `t = 120 ms` with `rect = [2200, 8, 2420, 320]`
/// (top edge invading the MenuBar strip) -> exactly ONE move to
/// `(rect.left, menubar_bottom + 2)`; every later event for that HWND (including the
/// `EVENT_OBJECT_LOCATIONCHANGE` our own `SetWindowPos` provokes) is a no-op.
#[test]
fn tray_menu_align_moves_menu_below_menubar_exactly_once_without_loop() {
    let clicked_pid = 4242u32;
    let menubar = ScreenRectPx::new(1920, 0, 3840, 42);
    let mut fsm = TrayMenuMenubarAlignFsm::arm(
        HashSet::from([clicked_pid]),
        menubar,
        1_000,
    );
    assert!(fsm.is_within_window(1_000));
    assert!(fsm.is_within_window(1_000 + TRAY_CLICK_MENU_ALIGN_WINDOW_MS));
    assert!(!fsm.is_within_window(1_000 + TRAY_CLICK_MENU_ALIGN_WINDOW_MS + 1));
    assert_eq!(TRAY_CLICK_MENU_ALIGN_WINDOW_MS, 350);
    assert_eq!(TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP, 520.0);
    assert_eq!(TRAY_CLICK_MENU_ALIGN_GAP_PX, 2);

    let menu_hwnd = 0x00AB_0102isize;
    let rect = ScreenRectPx::new(2200, 8, 2420, 320);
    assert!(rect.top < menubar.bottom, "menu top edge invades the MenuBar strip");

    // t = 120 ms: the menu becomes visible -> single-shot move.
    let mv = fsm
        .on_event(&align_ev(
            WINEVENT_OBJECT_SHOW,
            clicked_pid,
            menu_hwnd,
            rect,
            1_120,
        ))
        .expect("invading menu must be aligned");
    assert_eq!(
        mv,
        TrayMenuAlignMove {
            hwnd: menu_hwnd,
            x: 2200,
            y: menubar.bottom + 2,
        }
    );
    assert_eq!(mv.y, 44);
    assert_eq!(fsm.moved_count(), 1);
    assert!(fsm.has_moved(menu_hwnd));

    // Our own SetWindowPos fires EVENT_OBJECT_LOCATIONCHANGE; re-show / MENUPOPUPSTART for the
    // same window must never move it again (strict single-shot, zero loop).
    let after = fsm.on_event(&align_ev(
        WINEVENT_OBJECT_LOCATIONCHANGE,
        clicked_pid,
        menu_hwnd,
        ScreenRectPx::new(2200, 44, 2420, 356),
        1_136,
    ));
    assert!(after.is_none());
    let after = fsm.on_event(&align_ev(
        WINEVENT_SYSTEM_MENUPOPUPSTART,
        clicked_pid,
        menu_hwnd,
        ScreenRectPx::new(2200, 8, 2420, 320),
        1_150,
    ));
    assert!(after.is_none(), "a moved HWND is never moved twice");
    let after = fsm.on_event(&align_ev(
        WINEVENT_OBJECT_SHOW,
        clicked_pid,
        menu_hwnd,
        ScreenRectPx::new(2200, 8, 2420, 320),
        1_200,
    ));
    assert!(after.is_none());
    assert_eq!(fsm.moved_count(), 1, "move count must stay exactly 1 (zero loop)");

    // A different popup window of the same app (e.g. a submenu) is still aligned once.
    let submenu = fsm.on_event(&align_ev(
        WINEVENT_OBJECT_SHOW,
        clicked_pid,
        menu_hwnd + 1,
        ScreenRectPx::new(2400, 20, 2620, 300),
        1_250,
    ));
    assert_eq!(
        submenu,
        Some(TrayMenuAlignMove {
            hwnd: menu_hwnd + 1,
            x: 2400,
            y: 44
        })
    );
    assert_eq!(fsm.moved_count(), 2);
}

#[test]
fn tray_menu_align_ignores_foreign_pids_non_candidates_and_popups_already_below_bar() {
    let clicked_pid = 7u32;
    let menubar = ScreenRectPx::new(0, 0, 1920, 42);
    let mut fsm = TrayMenuMenubarAlignFsm::arm(HashSet::from([clicked_pid]), menubar, 0);
    let h = 0x1isize;

    // Foreign pid (e.g. explorer's own flyouts) is never touched.
    assert!(fsm
        .on_event(&align_ev(WINEVENT_OBJECT_SHOW, 99, h, ScreenRectPx::new(10, 8, 300, 300), 10))
        .is_none());
    // Non candidate: a maximized app window.
    let mut maximized = align_ev(WINEVENT_OBJECT_SHOW, clicked_pid, h, ScreenRectPx::new(0, 8, 1920, 1080), 20);
    maximized.is_maximized = true;
    assert!(fsm.on_event(&maximized).is_none());
    // Non candidate: a WS_POPUP wider than 520 DIP (a real application window).
    let mut wide = align_ev(WINEVENT_OBJECT_SHOW, clicked_pid, h, ScreenRectPx::new(0, 8, 1400, 900), 30);
    wide.max_width_px = 780; // 520 DIP @ 150 %
    assert!(fsm.on_event(&wide).is_none());
    // Non candidate: an overlapped (non WS_POPUP) window that invades the strip.
    let mut overlapped = align_ev(WINEVENT_OBJECT_SHOW, clicked_pid, h, ScreenRectPx::new(10, 8, 300, 300), 40);
    overlapped.style = 0;
    assert!(fsm.on_event(&overlapped).is_none());
    // Already below the MenuBar: nothing to do.
    assert!(fsm
        .on_event(&align_ev(WINEVENT_OBJECT_SHOW, clicked_pid, h, ScreenRectPx::new(10, 44, 300, 300), 50))
        .is_none());
    // Outside the 350 ms window: ignored (and the caller disarms).
    assert!(fsm
        .on_event(&align_ev(WINEVENT_OBJECT_SHOW, clicked_pid, h, ScreenRectPx::new(10, 8, 300, 300), 351))
        .is_none());
    // Events other than SHOW / MENUPOPUPSTART never trigger.
    assert!(fsm
        .on_event(&align_ev(WINEVENT_OBJECT_LOCATIONCHANGE, clicked_pid, h, ScreenRectPx::new(10, 8, 300, 300), 60))
        .is_none());
    // A `#32768` menu is a candidate even without WS_POPUP in the reported style.
    let mut native = TrayMenuAlignEvent {
        style: 0,
        is_menu_class: true,
        ..align_ev(WINEVENT_SYSTEM_MENUPOPUPSTART, clicked_pid, h + 2, ScreenRectPx::new(2200 - 1920, 8, 2420 - 1920, 320), 70)
    };
    native.rect = ScreenRectPx::new(100, 8, 320, 320);
    assert_eq!(
        fsm.on_event(&native),
        Some(TrayMenuAlignMove { hwnd: h + 2, x: 100, y: 44 })
    );
    // A popup horizontally outside the clicked monitor's MenuBar is ignored.
    assert!(fsm
        .on_event(&align_ev(WINEVENT_OBJECT_SHOW, clicked_pid, h + 3, ScreenRectPx::new(2000, 8, 2200, 300), 80))
        .is_none());
    assert!(is_tray_menu_align_candidate(&native));
    assert!(!is_tray_menu_align_candidate(&overlapped));
    assert_eq!(fsm.moved_count(), 1);
}
