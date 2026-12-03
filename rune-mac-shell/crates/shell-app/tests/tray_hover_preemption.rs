//! End-to-end deterministic integration tests for system tray hover preemption, 0 ms hard-hide,
//! click lockout (L/R/M), and `NIN_POPUPCLOSE` cursor-in-flyout protection.
//!
//! Jointly drives all four real production state machines without external GUI windows or sleeps:
//! - `shell_win32::ExternalTrayPopupDetector`
//! - `shell_win32::TrayHoverProtocolFsm`
//! - `shell_ui::TrayTooltipFsm` (hosted inside `MenuBarState`)
//! - `shell_ui::PopoverState`

use std::collections::{HashMap, HashSet};

use shell_ui::{
    MENUBAR_TRAY_TOOLTIP_DWELL_S, MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S,
    MENUBAR_TRAY_TOOLTIP_SWITCH_S, MenuBarState, PopoverContent, PopoverState, TrayTooltipCommand,
};
use shell_win32::{
    ExternalPopupMatchKind, HoverGeoContext, ScreenRectPx, TRAY_POPUP_WS_EX_APPWINDOW,
    TRAY_POPUP_WS_EX_TOOLWINDOW, TRAY_POPUP_WS_POPUP, TopLevelWindowInfo, TrayHoverEnterInput,
    TrayHoverProtocolAction, TrayHoverProtocolFsm, TrayStableKey, WINEVENT_OBJECT_SHOW,
    WINEVENT_SYSTEM_MENUPOPUPSTART, should_dispatch_tray_hover_winevent,
};

const MENUBAR_1X: ScreenRectPx = ScreenRectPx::new(0, 0, 1920, 28);
const ICON_ARGUS_RECT: ScreenRectPx = ScreenRectPx::new(1720, 0, 1744, 28);
const ICON_NORMAL_RECT: ScreenRectPx = ScreenRectPx::new(1748, 0, 1772, 28);
const ICON_WECHAT_RECT: ScreenRectPx = ScreenRectPx::new(1776, 0, 1800, 28);

fn stable_key(raw: &str) -> TrayStableKey {
    TrayStableKey::normalize_raw(raw)
}

fn make_window(
    hwnd: isize,
    pid: u32,
    owner_hwnd: isize,
    rect: ScreenRectPx,
    style: u32,
    ex_style: u32,
    is_menu_class: bool,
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
        is_menu_class,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_enter_input(
    key: TrayStableKey,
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
        key,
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

/// Deterministic harness mirroring `shell-app`'s MenuBar + Popover + Win32 detector wiring.
struct IntegratedTrayHoverRig {
    protocol: TrayHoverProtocolFsm,
    menubar: MenuBarState,
    popover: PopoverState,
    key_to_id: HashMap<TrayStableKey, String>,
    tooltips: HashMap<String, String>,
    active_geo: Option<HoverGeoContext>,
    mouse_moves: Vec<(u64, String, bool)>,
    nin_opens: Vec<(u64, String)>,
    nin_closes: Vec<(u64, String, (i32, i32))>,
    tip_ever_shown: bool,
    hard_hide_count: usize,
}

impl IntegratedTrayHoverRig {
    fn new() -> Self {
        Self {
            protocol: TrayHoverProtocolFsm::new(),
            menubar: MenuBarState::default(),
            popover: PopoverState::default(),
            key_to_id: HashMap::new(),
            tooltips: HashMap::new(),
            active_geo: None,
            mouse_moves: Vec::new(),
            nin_opens: Vec::new(),
            nin_closes: Vec::new(),
            tip_ever_shown: false,
            hard_hide_count: 0,
        }
    }

    fn register_icon(&mut self, key: &TrayStableKey, id: &str, tooltip: &str) {
        self.key_to_id.insert(key.clone(), id.to_string());
        self.tooltips.insert(id.to_string(), tooltip.to_string());
    }

    fn sync_known_flyouts_to_menubar(&mut self) {
        for key in self.protocol.known_custom_flyout_icons() {
            if let Some(id) = self.key_to_id.get(key) {
                self.menubar.mark_known_custom_flyout_id(id.clone(), true);
            }
        }
    }

    fn hard_hide_popover(&mut self) {
        if self.popover.is_tooltip_visible() {
            self.popover.hard_hide();
            self.hard_hide_count += 1;
        } else {
            self.popover.hard_hide();
        }
    }

    fn consume_protocol_actions(&mut self, now_ms: u64, actions: Vec<TrayHoverProtocolAction>) {
        self.sync_known_flyouts_to_menubar();
        for action in actions {
            match action {
                TrayHoverProtocolAction::SendMouseMove { id, immediate, .. } => {
                    self.mouse_moves.push((now_ms, id, immediate));
                }
                TrayHoverProtocolAction::SendNinPopupOpen { id, .. } => {
                    self.nin_opens.push((now_ms, id));
                }
                TrayHoverProtocolAction::SendNinPopupClose { id, cursor_px } => {
                    self.nin_closes.push((now_ms, id, cursor_px));
                }
                TrayHoverProtocolAction::HardHideBuiltinTooltip => {
                    if self.protocol.is_suppressed_for_current_hover() {
                        let _ = self.menubar.suppress_current_tray_tooltip_hover();
                    }
                    self.hard_hide_popover();
                }
                TrayHoverProtocolAction::ShowBuiltinTooltip { .. } => {
                    // Built-in tooltip opening is gated by `shell-ui::TrayTooltipFsm` +
                    // live pre-show `detector.evaluate(...)` below, matching `shell-app`.
                }
            }
        }
    }

    fn consume_ui_cmd(
        &mut self,
        cmd: Option<TrayTooltipCommand>,
        current_windows: &[TopLevelWindowInfo],
        cursor_px: (i32, i32),
    ) {
        let Some(cmd) = cmd else {
            return;
        };
        match cmd {
            TrayTooltipCommand::HardHide => {
                self.hard_hide_popover();
            }
            TrayTooltipCommand::Hide => {
                self.popover.close();
            }
            TrayTooltipCommand::Show { id } => {
                // Pre-show live check exactly mirroring `main.rs::on_tray_hover(Some(...))`.
                if let Some(mut geo) = self.active_geo {
                    geo.cursor_px = cursor_px;
                    self.active_geo = Some(geo);
                    let _ = self.protocol.detector_mut().evaluate(current_windows, geo);
                }
                self.sync_known_flyouts_to_menubar();
                if self.protocol.detector().has_active_custom_popup()
                    || self.protocol.is_suppressed_for_current_hover()
                {
                    let _ = self.menubar.suppress_current_tray_tooltip_hover();
                    self.hard_hide_popover();
                    return;
                }
                let text = self
                    .tooltips
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| id.clone());
                self.popover.open(PopoverContent::Tooltip(text));
                self.popover.snap_open_settled();
                self.tip_ever_shown = true;
            }
        }
    }

    fn enter(&mut self, input: TrayHoverEnterInput, initial_windows: &[TopLevelWindowInfo]) {
        let id = input.id.clone();
        let now_ms = input.now_ms;
        let cursor_px = input.cursor_px;
        let geo = HoverGeoContext {
            icon_rect_px: input.icon_rect_px,
            cursor_px,
            menubar_rect_px: input.menubar_rect_px,
            dpi_scale: input.dpi_scale,
        };
        self.active_geo = Some(geo);

        self.sync_known_flyouts_to_menubar();
        let is_known_flyout = self.menubar.is_known_custom_flyout_id(&id);
        let ui_cmd = self.menubar.tray_tooltip.enter_with_profile(
            &id,
            now_ms as f64 / 1000.0,
            is_known_flyout,
        );
        self.consume_ui_cmd(ui_cmd, initial_windows, cursor_px);

        let actions = self.protocol.on_enter(input, initial_windows);
        self.consume_protocol_actions(now_ms, actions);
        if self.protocol.is_suppressed_for_current_hover() {
            let _ = self.menubar.suppress_current_tray_tooltip_hover();
            self.hard_hide_popover();
        }
    }

    fn tick(&mut self, now_ms: u64, current_windows: &[TopLevelWindowInfo], cursor_px: (i32, i32)) {
        if let Some(ref mut geo) = self.active_geo {
            geo.cursor_px = cursor_px;
        }
        let actions = self.protocol.on_tick(now_ms, current_windows, cursor_px);
        self.consume_protocol_actions(now_ms, actions);
        if self.protocol.is_suppressed_for_current_hover() {
            let _ = self.menubar.suppress_current_tray_tooltip_hover();
            self.hard_hide_popover();
        }
        let ui_cmd = self.menubar.tray_tooltip.tick(now_ms as f64 / 1000.0);
        self.consume_ui_cmd(ui_cmd, current_windows, cursor_px);
    }

    #[allow(clippy::too_many_arguments)]
    fn win_event(
        &mut self,
        now_ms: u64,
        event: u32,
        pid: u32,
        hwnd: isize,
        win_owner_hwnd: isize,
        is_menu_class: bool,
        current_windows: &[TopLevelWindowInfo],
        cursor_px: (i32, i32),
    ) -> bool {
        let watched_pid = self.protocol.detector().hovered_owner_pid();
        let watched_owner_hwnd = self.protocol.detector().hovered_owner_hwnd();
        if !should_dispatch_tray_hover_winevent(
            event,
            watched_pid,
            watched_owner_hwnd,
            pid,
            win_owner_hwnd,
            is_menu_class,
        ) {
            return false;
        }
        let actions =
            self.protocol
                .on_win_event(event, pid, hwnd, current_windows, cursor_px);
        self.consume_protocol_actions(now_ms, actions);
        true
    }

    fn mouse_button_down(&mut self, msg: u32) {
        assert!(
            matches!(msg, 0x0201 | 0x0203 | 0x0204 | 0x0207),
            "unexpected mouse down message 0x{msg:x}"
        );
        let actions = self.protocol.on_mouse_button_down();
        let _ = self.menubar.on_tray_mouse_button_down();
        self.hard_hide_popover();
        self.consume_protocol_actions(0, actions);
    }

    fn leave(
        &mut self,
        cursor_px: (i32, i32),
        in_icon: bool,
        now_ms: u64,
        current_windows: &[TopLevelWindowInfo],
    ) {
        if !in_icon {
            let ui_cmd = self.menubar.tray_tooltip.leave_zone();
            self.consume_ui_cmd(ui_cmd, current_windows, cursor_px);
        }
        let actions = self
            .protocol
            .on_leave(cursor_px, in_icon, now_ms, current_windows);
        self.consume_protocol_actions(now_ms, actions);
    }
}

/// Scenario 1 (Argus-class custom flyout — 0-frame built-in tooltip flash):
/// `t = 0 ms`: immediate `WM_MOUSEMOVE`;
/// `t = 200 ms`: `NIN_POPUPOPEN`;
/// `t = 360 ms`: `owner_pid` reveals top-level `WS_POPUP` flyout;
/// advancing through `t = 600 ms` keeps built-in tooltip `visible == false` for the entire
/// timeline and records the icon in `known_custom_flyout_icons` + `MenuBarState`.
#[test]
fn tray_scenario_1_argus_custom_flyout_zero_frame_flash() {
    assert!((MENUBAR_TRAY_TOOLTIP_DWELL_S - 0.550).abs() < 1e-6);

    let mut rig = IntegratedTrayHoverRig::new();
    let argus_key = stable_key(r"c:\program files\argus monitor\argusmonitor.exe#1");
    rig.register_icon(&argus_key, "tray:argus", "Argus Monitor");

    let cursor_in_icon = (1732, 14);
    rig.enter(
        make_enter_input(
            argus_key.clone(),
            "tray:argus",
            4100,
            0x4100,
            4,
            0,
            ICON_ARGUS_RECT,
            cursor_in_icon,
        ),
        &[],
    );

    assert_eq!(
        rig.mouse_moves,
        vec![(0, "tray:argus".to_string(), true)],
        "t = 0 ms entry must emit unthrottled immediate WM_MOUSEMOVE"
    );
    assert!(rig.nin_opens.is_empty());
    assert!(!rig.popover.is_tooltip_visible());

    // `t = 199 ms`: NIN_POPUPOPEN must not fire early.
    rig.tick(199, &[], cursor_in_icon);
    assert!(rig.nin_opens.is_empty());
    assert!(!rig.popover.is_tooltip_visible());

    // `t = 200 ms`: NIN_POPUPOPEN fires for `uVersion >= 4`.
    rig.tick(200, &[], cursor_in_icon);
    assert_eq!(rig.nin_opens, vec![(200, "tray:argus".to_string())]);
    assert!(!rig.popover.is_tooltip_visible());

    // `t = 360 ms`: Argus Monitor opens its top-level `WS_POPUP` telemetry card below MenuBar.
    let argus_popup = make_window(
        0x9101,
        4100,
        0x4100,
        ScreenRectPx::new(1580, 30, 1880, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
        false,
    );
    let dispatched = rig.win_event(
        360,
        WINEVENT_OBJECT_SHOW,
        4100,
        argus_popup.hwnd,
        argus_popup.owner_hwnd,
        false,
        &[argus_popup],
        cursor_in_icon,
    );
    assert!(dispatched, "owner_pid EVENT_OBJECT_SHOW must pass fast-path filter");
    assert!(rig.protocol.detector().has_active_custom_popup());
    assert_eq!(
        rig.protocol.detector().active_popups()[0].kind,
        ExternalPopupMatchKind::ConditionANewWindow
    );

    // Advance past 480 ms, 550 ms, and up to 600 ms: built-in tip MUST remain invisible on EVERY frame.
    for t in [400, 480, 549, 550, 560, 600] {
        rig.tick(t, &[argus_popup], cursor_in_icon);
        assert!(
            !rig.popover.is_tooltip_visible(),
            "built-in tooltip must stay hidden at t={t}ms when custom flyout is active"
        );
    }

    assert!(
        !rig.tip_ever_shown,
        "built-in tooltip must have 0-frame flash across the entire 0..=600ms hover"
    );
    assert!(
        rig.protocol.is_known_custom_flyout(&argus_key),
        "Argus icon must be recorded in known_custom_flyout_icons"
    );
    assert!(
        rig.menubar.is_known_custom_flyout_id("tray:argus"),
        "MenuBarState must receive synced known_custom_flyout_id"
    );
}

/// Scenario 2 (Slow custom flyout — 0 ms hard preemption with zero fade residue):
/// `t = 550 ms`: built-in tooltip opens (`is_tooltip_visible() == true`, `enter_opacity == 1.0`);
/// `t = 620 ms`: `owner_pid` fires `EVENT_OBJECT_SHOW` -> `PopoverState::hard_hide()` runs on the
/// exact same frame so `is_tooltip_visible() == false && enter_opacity_value() == 0.0`.
#[test]
fn tray_scenario_2_slow_custom_flyout_zero_ms_hard_preemption() {
    let mut rig = IntegratedTrayHoverRig::new();
    let slow_key = stable_key(r"c:\apps\slowflyout\slowtray.exe#2");
    rig.register_icon(&slow_key, "tray:slow", "Slow Custom Tray");

    let cursor_in_icon = (1732, 14);
    rig.enter(
        make_enter_input(
            slow_key.clone(),
            "tray:slow",
            4200,
            0x4200,
            4,
            0,
            ICON_ARGUS_RECT,
            cursor_in_icon,
        ),
        &[],
    );

    rig.tick(200, &[], cursor_in_icon);
    rig.tick(549, &[], cursor_in_icon);
    assert!(!rig.popover.is_tooltip_visible());

    // `t = 550 ms`: no custom flyout yet -> built-in tooltip appears.
    rig.tick(550, &[], cursor_in_icon);
    assert!(
        rig.popover.is_tooltip_visible(),
        "built-in tooltip should be visible at t=550ms before slow custom flyout arrives"
    );
    assert!((rig.popover.enter_opacity_value() - 1.0).abs() < 1e-6);

    // `t = 620 ms`: slow external flyout finally fires `EVENT_OBJECT_SHOW`.
    let slow_popup = make_window(
        0x9201,
        4200,
        0x4200,
        ScreenRectPx::new(1600, 32, 1870, 220),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
        false,
    );
    let dispatched = rig.win_event(
        620,
        WINEVENT_OBJECT_SHOW,
        4200,
        slow_popup.hwnd,
        slow_popup.owner_hwnd,
        false,
        &[slow_popup],
        cursor_in_icon,
    );
    assert!(dispatched);

    // Same-frame hard-hide assertion: zero fade-out residue!
    assert!(
        !rig.popover.is_tooltip_visible(),
        "built-in tooltip must be immediately invisible on t=620ms preemption frame"
    );
    assert_eq!(
        rig.popover.enter_opacity_value(),
        0.0,
        "PopoverState::hard_hide must snap enter_opacity to 0.0 on the exact same frame"
    );
    assert!(rig.menubar.tray_tooltip.is_suppressed_for_current_hover());
    assert!(rig.protocol.is_known_custom_flyout(&slow_key));
    assert!(rig.menubar.is_known_custom_flyout_id("tray:slow"));

    // Staying hovered after preemption must never reopen the built-in tooltip.
    rig.tick(1000, &[slow_popup], cursor_in_icon);
    assert!(!rig.popover.is_tooltip_visible());
    assert_eq!(rig.popover.enter_opacity_value(), 0.0);
}

/// Scenario 3 (Pre-existing centered main window must NOT cause false-positive suppression):
/// Before `t = 0 ms`, `owner_pid` already has a visible main window centered on screen (e.g. WeChat
/// or Clash main UI). Hovering to `t = 560 ms` with no new window displays the built-in tooltip.
#[test]
fn tray_scenario_3_existing_centered_main_window_not_false_positive() {
    let mut rig = IntegratedTrayHoverRig::new();
    let wechat_key = stable_key(r"c:\program files\tencent\wechat\wechat.exe#1");
    rig.register_icon(&wechat_key, "tray:wechat", "微信");

    let centered_main_window = make_window(
        0x7700,
        5200,
        0,
        ScreenRectPx::new(420, 220, 1500, 860),
        0x14CF_0000, // WS_OVERLAPPEDWINDOW | WS_VISIBLE
        TRAY_POPUP_WS_EX_APPWINDOW,
        false,
    );

    let cursor_in_icon = (1788, 14);
    rig.enter(
        make_enter_input(
            wechat_key.clone(),
            "tray:wechat",
            5200,
            0x5200,
            4,
            0,
            ICON_WECHAT_RECT,
            cursor_in_icon,
        ),
        &[centered_main_window],
    );
    assert_eq!(rig.protocol.detector().baseline_len(), 1);

    rig.tick(200, &[centered_main_window], cursor_in_icon);
    rig.tick(549, &[centered_main_window], cursor_in_icon);
    assert!(!rig.popover.is_tooltip_visible());

    rig.tick(550, &[centered_main_window], cursor_in_icon);
    rig.tick(560, &[centered_main_window], cursor_in_icon);
    assert!(
        !rig.protocol.detector().has_active_custom_popup(),
        "pre-existing centered main window must not trigger Conditions A/B/C"
    );
    assert!(
        rig.popover.is_tooltip_visible(),
        "built-in tooltip must open normally at t=550..560ms when only baseline main window exists"
    );
    assert!(!rig.protocol.is_known_custom_flyout(&wechat_key));
}

/// Scenario 4 (Cross-icon horizontal slide onto a `known_custom_flyout_icons` entry):
/// Sliding from a normal icon (whose built-in tip is visible) onto a known custom-flyout icon:
/// - Immediately hard-hides the previous tip on the same frame (`visible == false && opacity == 0.0`);
/// - Does NOT race ahead before an external flyout appears at `400 ms`;
/// - When no external flyout appears, gracefully falls back and shows the built-in tip at `750 ms`.
#[test]
fn tray_scenario_4_cross_icon_slide_to_known_flyout_no_flash_and_750ms_fallback() {
    assert!((MENUBAR_TRAY_TOOLTIP_SWITCH_S - 0.480).abs() < 1e-6);
    assert!((MENUBAR_TRAY_TOOLTIP_KNOWN_FLYOUT_S - 0.750).abs() < 1e-6);

    let mut rig = IntegratedTrayHoverRig::new();
    let normal_key = stable_key(r"c:\windows\system32\normaltray.exe#1");
    let argus_key = stable_key(r"c:\program files\argus monitor\argusmonitor.exe#1");
    rig.register_icon(&normal_key, "tray:normal", "Normal Utility");
    rig.register_icon(&argus_key, "tray:argus", "Argus Monitor");

    // Warm-up hover cycle to legitimately learn `argus_key` via click-free Condition A.
    let argus_cursor = (1732, 14);
    let argus_popup = make_window(
        0x9401,
        4100,
        0x4100,
        ScreenRectPx::new(1580, 30, 1880, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
        false,
    );
    rig.enter(
        make_enter_input(
            argus_key.clone(),
            "tray:argus",
            4100,
            0x4100,
            4,
            0,
            ICON_ARGUS_RECT,
            argus_cursor,
        ),
        &[],
    );
    rig.tick(200, &[], argus_cursor);
    rig.win_event(
        350,
        WINEVENT_OBJECT_SHOW,
        4100,
        argus_popup.hwnd,
        argus_popup.owner_hwnd,
        false,
        &[argus_popup],
        argus_cursor,
    );
    assert!(rig.protocol.is_known_custom_flyout(&argus_key));
    assert!(rig.menubar.is_known_custom_flyout_id("tray:argus"));
    rig.leave((1000, 600), false, 450, &[]);

    // --- Part A: slide from normal icon (tip lit) into known-flyout icon; flyout opens at +400ms ---
    let normal_cursor = (1760, 14);
    rig.enter(
        make_enter_input(
            normal_key.clone(),
            "tray:normal",
            6100,
            0x6100,
            4,
            1000,
            ICON_NORMAL_RECT,
            normal_cursor,
        ),
        &[],
    );
    rig.tick(1550, &[], normal_cursor);
    assert!(rig.popover.is_tooltip_visible());
    assert!((rig.popover.enter_opacity_value() - 1.0).abs() < 1e-6);

    // Slide horizontally into `tray:argus` at `t = 1600 ms`.
    rig.tip_ever_shown = false;
    rig.enter(
        make_enter_input(
            argus_key.clone(),
            "tray:argus",
            4100,
            0x4100,
            4,
            1600,
            ICON_ARGUS_RECT,
            argus_cursor,
        ),
        &[],
    );
    assert!(
        !rig.popover.is_tooltip_visible() && rig.popover.enter_opacity_value() == 0.0,
        "sliding off normal icon onto known-flyout icon must hard-hide old tip on the same frame"
    );

    // Advance up to `+399 ms` (`t = 1999 ms`): new tip must NOT scrub or jump ahead.
    for t in [1650, 1800, 1950, 1999] {
        rig.tick(t, &[], argus_cursor);
        assert!(
            !rig.popover.is_tooltip_visible(),
            "built-in tip must not flash before external flyout at t={t}ms"
        );
    }

    // At `+400 ms` (`t = 2000 ms`), external flyout pops up -> stays suppressed through `+800 ms`.
    rig.win_event(
        2000,
        WINEVENT_OBJECT_SHOW,
        4100,
        argus_popup.hwnd,
        argus_popup.owner_hwnd,
        false,
        &[argus_popup],
        argus_cursor,
    );
    for t in [2080, 2150, 2350, 2400] {
        rig.tick(t, &[argus_popup], argus_cursor);
        assert!(!rig.popover.is_tooltip_visible());
    }
    assert!(!rig.tip_ever_shown);
    rig.leave((1000, 600), false, 2500, &[]);

    // --- Part B: slide from normal icon (tip lit) into known-flyout icon with NO external flyout ---
    rig.enter(
        make_enter_input(
            normal_key,
            "tray:normal",
            6100,
            0x6100,
            4,
            3000,
            ICON_NORMAL_RECT,
            normal_cursor,
        ),
        &[],
    );
    rig.tick(3550, &[], normal_cursor);
    assert!(rig.popover.is_tooltip_visible());

    rig.enter(
        make_enter_input(
            argus_key,
            "tray:argus",
            4100,
            0x4100,
            4,
            3600,
            ICON_ARGUS_RECT,
            argus_cursor,
        ),
        &[],
    );
    assert!(!rig.popover.is_tooltip_visible() && rig.popover.enter_opacity_value() == 0.0);

    // Must wait full 750 ms fallback budget (not 480 ms or 550 ms) for known custom-flyout icons.
    for t in [4080, 4150, 4349] {
        rig.tick(t, &[], argus_cursor);
        assert!(
            !rig.popover.is_tooltip_visible(),
            "known custom-flyout icon must not open fallback tip before 750ms (t={t}ms)"
        );
    }
    rig.tick(4350, &[], argus_cursor);
    assert!(
        rig.popover.is_tooltip_visible(),
        "known custom-flyout icon must gracefully fall back to built-in tip at +750ms when no external popup appeared"
    );
}

/// Companion contract #1: Mouse button down (LMB `0x0201` / RMB `0x0204` / MMB `0x0207`)
/// immediately hard-hides any visible tooltip in 0 ms, locks out the current hover cycle, and
/// guarantees click-opened menus/windows never pollute `known_custom_flyout_icons`.
#[test]
fn tray_mouse_down_lrm_hard_hides_locks_hover_without_polluting_known_flyouts() {
    for (idx, msg) in [0x0201_u32, 0x0204_u32, 0x0207_u32].into_iter().enumerate() {
        let mut rig = IntegratedTrayHoverRig::new();
        let key = stable_key(&format!(r"c:\apps\btn_{idx}\app.exe#1"));
        let id = format!("tray:btn_{idx}");
        rig.register_icon(&key, &id, "Clickable Tray");

        let cursor_in_icon = (1760, 14);
        rig.enter(
            make_enter_input(
                key.clone(),
                &id,
                7100 + idx as u32,
                0x7100 + idx as isize,
                4,
                0,
                ICON_NORMAL_RECT,
                cursor_in_icon,
            ),
            &[],
        );
        rig.tick(550, &[], cursor_in_icon);
        assert!(rig.popover.is_tooltip_visible());
        assert!((rig.popover.enter_opacity_value() - 1.0).abs() < 1e-6);

        // MouseDown (L / R / M): instant 0 ms hard-hide + lockout.
        rig.mouse_button_down(msg);
        assert!(
            !rig.popover.is_tooltip_visible() && rig.popover.enter_opacity_value() == 0.0,
            "mouse down 0x{msg:x} must hard-hide tooltip on the same frame"
        );
        assert!(rig.menubar.tray_tooltip.is_suppressed_for_current_hover());
        assert!(rig.protocol.is_suppressed_for_current_hover());

        // Even if the click spawns a `#32768` context menu or popup window, `known_custom_flyout_icons`
        // must remain completely unpolluted.
        let click_menu = make_window(
            0x9600 + idx as isize,
            7100 + idx as u32,
            0x7100 + idx as isize,
            ScreenRectPx::new(1720, 30, 1880, 200),
            TRAY_POPUP_WS_POPUP,
            TRAY_POPUP_WS_EX_TOOLWINDOW,
            true,
        );
        rig.win_event(
            560,
            WINEVENT_SYSTEM_MENUPOPUPSTART,
            click_menu.pid,
            click_menu.hwnd,
            click_menu.owner_hwnd,
            true,
            &[click_menu],
            cursor_in_icon,
        );
        assert!(
            !rig.protocol.is_known_custom_flyout(&key),
            "click-opened menu for msg 0x{msg:x} must never pollute known_custom_flyout_icons"
        );
        assert!(!rig.menubar.is_known_custom_flyout_id(&id));

        // Staying hovered on the same icon must never reopen the tooltip for this hover cycle.
        rig.tick(1500, &[], cursor_in_icon);
        assert!(!rig.popover.is_tooltip_visible());
    }
}

/// Companion contract #2: `NIN_POPUPCLOSE` (`0x0407`) anti-premature-close protection.
/// Moving the cursor from a `uVersion >= 4` icon into its newly opened custom flyout MUST NOT emit
/// `NIN_POPUPCLOSE`; only leaving BOTH the tray icon AND the custom flyout emits `NIN_POPUPCLOSE`.
#[test]
fn tray_nin_popupclose_protected_while_cursor_inside_custom_flyout() {
    let mut rig = IntegratedTrayHoverRig::new();
    let argus_key = stable_key(r"c:\program files\argus monitor\argusmonitor.exe#1");
    rig.register_icon(&argus_key, "tray:argus", "Argus Monitor");

    let cursor_in_icon = (1732, 14);
    rig.enter(
        make_enter_input(
            argus_key,
            "tray:argus",
            4100,
            0x4100,
            4,
            0,
            ICON_ARGUS_RECT,
            cursor_in_icon,
        ),
        &[],
    );
    rig.tick(200, &[], cursor_in_icon);
    assert_eq!(rig.nin_opens, vec![(200, "tray:argus".to_string())]);

    let flyout_rect = ScreenRectPx::new(1580, 30, 1880, 260);
    let argus_popup = make_window(
        0x9701,
        4100,
        0x4100,
        flyout_rect,
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
        false,
    );
    rig.win_event(
        340,
        WINEVENT_OBJECT_SHOW,
        4100,
        argus_popup.hwnd,
        argus_popup.owner_hwnd,
        false,
        &[argus_popup],
        cursor_in_icon,
    );

    // Move cursor off the MenuBar icon into the custom flyout rectangle.
    let cursor_in_flyout = (1720, 120);
    assert!(
        rig.protocol
            .detector()
            .is_cursor_inside_active_popup_with_margin(cursor_in_flyout, 6)
    );
    rig.leave(cursor_in_flyout, false, 420, &[argus_popup]);
    assert!(
        rig.nin_closes.is_empty(),
        "moving cursor into the custom flyout panel must NOT emit NIN_POPUPCLOSE"
    );
    assert_eq!(rig.protocol.active_id(), Some("tray:argus"));

    // Now move cursor completely outside BOTH the tray icon and the custom flyout panel.
    let cursor_outside = (1100, 620);
    assert!(
        !rig.protocol
            .detector()
            .is_cursor_inside_active_popup_with_margin(cursor_outside, 6)
    );
    rig.leave(cursor_outside, false, 520, &[argus_popup]);
    assert_eq!(
        rig.nin_closes,
        vec![(520, "tray:argus".to_string(), cursor_outside)],
        "leaving both tray icon and custom flyout must emit NIN_POPUPCLOSE exactly once"
    );
    assert_eq!(rig.protocol.active_id(), None);
}

/// Companion contract #3:
/// 1. When a custom flyout sits flush against the MenuBar bottom (`top == 28`), gliding
///    horizontally inside the MenuBar's bottom 6 DIP (`y = 24`) toward Control Center / Clock
///    must NOT falsely trigger `inside_popup` and must emit `NIN_POPUPCLOSE`.
/// 2. When `on_tray_hover(Some(...))` fires without a prior `on_tray_pointer_move`, fallback
///    Condition C detection catches already-open flyouts / `#32768` menus below the MenuBar
///    while never false-positiving on a pre-existing centered main window.
#[test]
fn tray_menubar_bottom_6dip_glide_emits_nin_popupclose_and_fallback_catches_open_flyout() {
    let mut rig = IntegratedTrayHoverRig::new();
    let argus_key = stable_key(r"c:\program files\argus monitor\argusmonitor.exe#1");
    rig.register_icon(&argus_key, "tray:argus", "Argus Monitor");

    let cursor_in_icon = (1732, 14);
    rig.enter(
        make_enter_input(
            argus_key.clone(),
            "tray:argus",
            4100,
            0x4100,
            4,
            0,
            ICON_ARGUS_RECT,
            cursor_in_icon,
        ),
        &[],
    );
    rig.tick(200, &[], cursor_in_icon);

    // Custom flyout flush against `MENUBAR_1X.bottom` (`y == 28`).
    let flush_popup = make_window(
        0x9801,
        4100,
        0x4100,
        ScreenRectPx::new(1580, 28, 1880, 260),
        TRAY_POPUP_WS_POPUP,
        TRAY_POPUP_WS_EX_TOOLWINDOW,
        false,
    );
    rig.win_event(
        320,
        WINEVENT_OBJECT_SHOW,
        4100,
        flush_popup.hwnd,
        flush_popup.owner_hwnd,
        false,
        &[flush_popup],
        cursor_in_icon,
    );

    // Cursor slides horizontally inside the MenuBar's bottom 6 DIP toward Clock (`y = 24 < 28`).
    let glide_in_menubar_bottom_6dip = (1820, 24);
    assert!(
        rig.protocol
            .detector()
            .is_cursor_inside_active_popup_with_margin(glide_in_menubar_bottom_6dip, 6),
        "raw 6 DIP margin bleeds upward into MenuBar bottom strip"
    );
    assert!(
        !(glide_in_menubar_bottom_6dip.1 >= MENUBAR_1X.bottom
            && rig
                .protocol
                .detector()
                .is_cursor_inside_active_popup_with_margin(glide_in_menubar_bottom_6dip, 6)),
        "bottom-edge guard `cursor.1 >= menubar.bottom` must reject MenuBar-interior horizontal glides"
    );
    rig.leave(glide_in_menubar_bottom_6dip, false, 400, &[flush_popup]);
    assert_eq!(
        rig.nin_closes,
        vec![(400, "tray:argus".to_string(), glide_in_menubar_bottom_6dip)],
        "horizontal glide inside MenuBar bottom 6 DIP must still emit NIN_POPUPCLOSE"
    );

    // Fallback detector check (without prior `on_tray_pointer_move`): catches already-open
    // Condition C flyout below MenuBar, but ignores a centered main window.
    let mut tree_pids = HashSet::new();
    tree_pids.insert(4100);
    let geo = HoverGeoContext {
        icon_rect_px: ICON_ARGUS_RECT,
        cursor_px: cursor_in_icon,
        menubar_rect_px: MENUBAR_1X,
        dpi_scale: 1.0,
    };
    let mut fallback_flyout = shell_win32::ExternalTrayPopupDetector::new();
    fallback_flyout.begin_hover(argus_key.clone(), 4100, 0x4100, tree_pids.clone(), &[flush_popup]);
    let hit = fallback_flyout
        .evaluate(&[flush_popup], geo)
        .expect("fallback must detect already-open Condition C flyout below MenuBar");
    assert_eq!(hit.kind, ExternalPopupMatchKind::ConditionCReenteredFlyout);

    let centered_main = make_window(
        0x9802,
        4100,
        0,
        ScreenRectPx::new(420, 220, 1500, 860),
        0x14CF_0000,
        TRAY_POPUP_WS_EX_APPWINDOW,
        false,
    );
    let mut fallback_main = shell_win32::ExternalTrayPopupDetector::new();
    fallback_main.begin_hover(argus_key, 4100, 0x4100, tree_pids, &[centered_main]);
    assert!(
        fallback_main.evaluate(&[centered_main], geo).is_none(),
        "fallback detector must not suppress tooltip for pre-existing centered main window"
    );
}
