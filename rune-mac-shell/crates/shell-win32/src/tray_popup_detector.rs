//! External system-tray custom flyout detector (`ExternalTrayPopupDetector`), pure hover timing
//! protocol orchestrator (`TrayHoverProtocolFsm`), and thin Win32 top-level window snapshot helper.
//!
//! All classification and timing logic in this module is 100% pure and deterministic so every
//! preemption, anti-flash, and `NIN_POPUPCLOSE` cursor-protection rule can be unit-tested without
//! external GUI apps or real sleeps.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW, EVENT_SYSTEM_MENUPOPUPSTART, EnumWindows,
    GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::BOOL;

use crate::tray::TrayStableKey;
use crate::utf16_slice_to_string;
use crate::window_tracker::ScreenRectPx;

/// Minimum width & height (exclusive, in physical pixels) for a visible top-level window to be
/// treated as a real external tray popup rather than a `0x0` / `1x1` plumbing helper window.
pub const EXTERNAL_POPUP_MIN_EXTENT_PX: i32 = 8;
/// Maximum distance (in DIP) from a relocated/resized baseline window's top edge or center to the
/// hovered tray icon or cursor for Condition B detection.
pub const EXTERNAL_POPUP_RELOCATED_MAX_DIST_DIP: f32 = 240.0;
/// Maximum vertical offset below `menubar_rect.bottom` (in DIP) for Condition C re-entry detection
/// of an already-expanded non-taskbar flyout or `#32768` menu.
pub const EXTERNAL_POPUP_REENTER_BELOW_MENUBAR_MAX_DIP: f32 = 180.0;
/// Upward tolerance above `menubar_rect.top` (in DIP) for Condition C re-entry detection.
pub const EXTERNAL_POPUP_REENTER_ABOVE_MENUBAR_TOL_DIP: f32 = 8.0;

/// Throttle interval (ms) for repeated in-icon `WM_MOUSEMOVE` micro-movements (never applied to
/// the `t = 0 ms` entry move).
pub const TRAY_HOVER_MOVE_THROTTLE_MS: u64 = 35;
/// Delay (ms) before emitting `NIN_POPUPOPEN` (`0x0406`) to a `NOTIFYICON_VERSION_4` tray icon.
pub const TRAY_HOVER_NIN_POPUPOPEN_DELAY_MS: u64 = 200;
/// Cold-entry delay (ms) before showing the shell's built-in tray tooltip (deliberately 150 ms
/// later than Windows' default 400 ms hover timer so native app flyouts win first).
pub const TRAY_TOOLTIP_COLD_DELAY_MS: u64 = 550;
/// Reset delay (ms) when sliding horizontally across adjacent tray icons (forbids 0 ms Scrub).
pub const TRAY_TOOLTIP_SWITCH_DELAY_MS: u64 = 480;
/// Extended fallback delay (ms) for tray icons previously observed to spawn custom hover flyouts.
pub const TRAY_TOOLTIP_KNOWN_FLYOUT_DELAY_MS: u64 = 750;
/// Grace window (ms) after leaving an icon within which entering a different tray icon still
/// counts as an adjacent horizontal slide across inter-icon padding.
const ADJACENT_ICON_SLIDE_WINDOW_MS: u64 = 150;

/// Win32 `EVENT_OBJECT_SHOW` (`0x8002`) constant for pure protocol tests and callers.
pub const WINEVENT_OBJECT_SHOW: u32 = 0x8002;
/// Win32 `EVENT_OBJECT_LOCATIONCHANGE` (`0x800B`) constant for pure protocol tests and callers.
pub const WINEVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
/// Win32 `EVENT_SYSTEM_MENUPOPUPSTART` (`0x0006`) constant for pure protocol tests and callers.
pub const WINEVENT_SYSTEM_MENUPOPUPSTART: u32 = 0x0006;

/// Win32 `WS_POPUP` bit (`0x8000_0000`).
pub const TRAY_POPUP_WS_POPUP: u32 = 0x8000_0000;
/// Win32 `WS_EX_TOOLWINDOW` bit (`0x0000_0080`).
pub const TRAY_POPUP_WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
/// Win32 `WS_EX_APPWINDOW` bit (`0x0004_0000`).
pub const TRAY_POPUP_WS_EX_APPWINDOW: u32 = 0x0004_0000;
/// Win32 `WS_EX_NOACTIVATE` bit (`0x0800_0000`).
pub const TRAY_POPUP_WS_EX_NOACTIVATE: u32 = 0x0800_0000;

const _: () = {
    assert!(WINEVENT_OBJECT_SHOW == EVENT_OBJECT_SHOW);
    assert!(WINEVENT_OBJECT_LOCATIONCHANGE == EVENT_OBJECT_LOCATIONCHANGE);
    assert!(WINEVENT_SYSTEM_MENUPOPUPSTART == EVENT_SYSTEM_MENUPOPUPSTART);
    assert!(TRAY_POPUP_WS_POPUP == WS_POPUP.0);
    assert!(TRAY_POPUP_WS_EX_TOOLWINDOW == WS_EX_TOOLWINDOW.0);
    assert!(TRAY_POPUP_WS_EX_APPWINDOW == WS_EX_APPWINDOW.0);
    assert!(TRAY_POPUP_WS_EX_NOACTIVATE == WS_EX_NOACTIVATE.0);
};

/// Pure snapshot of a single external top-level window used by [`ExternalTrayPopupDetector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopLevelWindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub owner_hwnd: isize,
    pub rect: ScreenRectPx,
    pub style: u32,
    pub ex_style: u32,
    pub is_visible: bool,
    pub cloaked: u32,
    /// `true` when the window's Win32 class name is `"#32768"` (native popup menu).
    pub is_menu_class: bool,
}

/// Screen-space geometry context for the currently hovered MenuBar tray icon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoverGeoContext {
    pub icon_rect_px: ScreenRectPx,
    pub cursor_px: (i32, i32),
    pub menubar_rect_px: ScreenRectPx,
    pub dpi_scale: f32,
}

/// Classification explaining why an external top-level window matched as a tray popup/flyout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternalPopupMatchKind {
    /// Condition A: newly visible non-cloaked top-level window belonging to `owner_pid` /
    /// `tree_pids` / `GW_OWNER == owner_hwnd` that was absent from `t = 0 ms` baseline.
    ConditionANewWindow,
    /// Condition B: baseline window whose `WindowRect` moved or resized relative to `t = 0 ms` and
    /// sits within `240 DIP` of the hovered tray icon or cursor.
    ConditionBBaselineRelocated,
    /// Condition C: already-visible non-taskbar flyout or `#32768` menu positioned directly below
    /// the top MenuBar (`<= 180 DIP`), catching re-entry onto an already-open custom panel.
    ConditionCReenteredFlyout,
}

impl ExternalPopupMatchKind {
    #[inline]
    const fn priority(self) -> u8 {
        match self {
            Self::ConditionANewWindow => 0,
            Self::ConditionBBaselineRelocated => 1,
            Self::ConditionCReenteredFlyout => 2,
        }
    }
}

/// A detected live external tray popup/flyout window and its screen rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedExternalPopup {
    pub hwnd: isize,
    pub rect: ScreenRectPx,
    pub kind: ExternalPopupMatchKind,
}

/// Pure, deterministic detector identifying third-party custom tray hover flyouts and context
/// menus while ignoring pre-existing application main windows.
#[derive(Debug, Clone, Default)]
pub struct ExternalTrayPopupDetector {
    hovered_key: Option<TrayStableKey>,
    hovered_owner_pid: u32,
    hovered_owner_hwnd: isize,
    tree_pids: HashSet<u32>,
    baseline_windows: HashMap<isize, ScreenRectPx>,
    active_popups: Vec<DetectedExternalPopup>,
    clicked_in_current_hover: bool,
    known_custom_flyout_icons: HashSet<TrayStableKey>,
}

impl ExternalTrayPopupDetector {
    /// Creates an empty detector with no active hover session and an empty adaptive flyout memory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a new hover session at `t = 0 ms`, snapshotting all currently visible, non-cloaked
    /// top-level windows belonging to `owner_pid` (`tree_pids` or `GW_OWNER == owner_hwnd`) along
    /// with their initial `RECT`s into `baseline_windows`.
    pub fn begin_hover(
        &mut self,
        key: TrayStableKey,
        owner_pid: u32,
        owner_hwnd: isize,
        tree_pids: HashSet<u32>,
        initial_windows: &[TopLevelWindowInfo],
    ) {
        self.hovered_key = Some(key);
        self.hovered_owner_pid = owner_pid;
        self.hovered_owner_hwnd = owner_hwnd;
        self.tree_pids = tree_pids;
        self.baseline_windows.clear();
        self.active_popups.clear();
        self.clicked_in_current_hover = false;

        for win in initial_windows {
            if win.hwnd != 0
                && win.is_visible
                && win.cloaked == 0
                && self.belongs_to_hovered_app(win)
            {
                self.baseline_windows.insert(win.hwnd, win.rect);
            }
        }
    }

    /// Evaluates `current_windows` against Conditions A, B, and C, refreshing `active_popups` and
    /// returning the highest-priority detected external popup (if any).
    ///
    /// Whenever Condition A or Condition B fires during a pure non-click hover
    /// (`!clicked_in_current_hover`), the hovered icon's [`TrayStableKey`] is recorded into
    /// `known_custom_flyout_icons`.
    pub fn evaluate(
        &mut self,
        current_windows: &[TopLevelWindowInfo],
        ctx: HoverGeoContext,
    ) -> Option<DetectedExternalPopup> {
        self.active_popups.clear();
        self.hovered_key.as_ref()?;

        let mut best: Option<DetectedExternalPopup> = None;
        let mut saw_hover_triggered_ab = false;

        for win in current_windows {
            let Some(kind) = self.classify_window(win, ctx) else {
                continue;
            };
            if matches!(
                kind,
                ExternalPopupMatchKind::ConditionANewWindow
                    | ExternalPopupMatchKind::ConditionBBaselineRelocated
            ) {
                saw_hover_triggered_ab = true;
            }
            let detected = DetectedExternalPopup {
                hwnd: win.hwnd,
                rect: win.rect,
                kind,
            };
            self.active_popups.push(detected);
            if best.is_none_or(|b| kind.priority() < b.kind.priority()) {
                best = Some(detected);
            }
        }

        if saw_hover_triggered_ab
            && !self.clicked_in_current_hover
            && let Some(ref key) = self.hovered_key
        {
            self.known_custom_flyout_icons.insert(key.clone());
        }

        best
    }

    /// Returns `true` if the most recent [`Self::evaluate`] call detected at least one live
    /// external tray popup/flyout.
    #[inline]
    pub fn has_active_custom_popup(&self) -> bool {
        !self.active_popups.is_empty()
    }

    /// Returns all live external tray popups detected by the most recent [`Self::evaluate`] call.
    #[inline]
    pub fn active_popups(&self) -> &[DetectedExternalPopup] {
        &self.active_popups
    }

    /// Returns `true` when `cursor_px` lies inside any currently active detected external popup.
    #[inline]
    pub fn is_cursor_inside_active_popup(&self, cursor_px: (i32, i32)) -> bool {
        self.active_popups
            .iter()
            .any(|popup| popup.rect.contains(cursor_px))
    }

    /// Returns `true` when `cursor_px` lies inside any currently active detected external popup
    /// expanded symmetrically by `margin_px` physical pixels.
    #[inline]
    pub fn is_cursor_inside_active_popup_with_margin(
        &self,
        cursor_px: (i32, i32),
        margin_px: i32,
    ) -> bool {
        let m = margin_px.max(0);
        self.active_popups.iter().any(|popup| {
            let expanded = ScreenRectPx::new(
                popup.rect.left.saturating_sub(m),
                popup.rect.top.saturating_sub(m),
                popup.rect.right.saturating_add(m),
                popup.rect.bottom.saturating_add(m),
            );
            expanded.contains(cursor_px)
        })
    }

    /// Returns `true` if `key` was previously observed spawning/relocating a custom hover flyout
    /// during a click-free hover.
    #[inline]
    pub fn is_known_custom_flyout(&self, key: &TrayStableKey) -> bool {
        self.known_custom_flyout_icons.contains(key)
    }

    /// Returns the in-memory adaptive set of icons known to present custom hover flyouts.
    #[inline]
    pub fn known_custom_flyout_icons(&self) -> &HashSet<TrayStableKey> {
        &self.known_custom_flyout_icons
    }

    /// Marks that a mouse button click occurred during the current hover session so windows/menus
    /// opened by the click never pollute `known_custom_flyout_icons`.
    #[inline]
    pub fn mark_clicked(&mut self) {
        self.clicked_in_current_hover = true;
    }

    /// Ends the current hover session while preserving `known_custom_flyout_icons`.
    pub fn end_hover(&mut self) {
        self.hovered_key = None;
        self.hovered_owner_pid = 0;
        self.hovered_owner_hwnd = 0;
        self.tree_pids.clear();
        self.baseline_windows.clear();
        self.active_popups.clear();
        self.clicked_in_current_hover = false;
    }

    /// Returns the currently hovered icon's [`TrayStableKey`], if a hover session is active.
    #[inline]
    pub fn hovered_key(&self) -> Option<&TrayStableKey> {
        self.hovered_key.as_ref()
    }

    /// Returns the currently hovered icon's owning process ID (`0` if inactive).
    #[inline]
    pub fn hovered_owner_pid(&self) -> u32 {
        self.hovered_owner_pid
    }

    /// Returns the currently hovered icon's owning `HWND` (`0` if inactive).
    #[inline]
    pub fn hovered_owner_hwnd(&self) -> isize {
        self.hovered_owner_hwnd
    }

    /// Returns `true` when [`Self::mark_clicked`] was called in the current hover session.
    #[inline]
    pub fn is_clicked_in_current_hover(&self) -> bool {
        self.clicked_in_current_hover
    }

    /// Returns the number of pre-existing visible baseline windows recorded at `t = 0 ms`.
    #[inline]
    pub fn baseline_len(&self) -> usize {
        self.baseline_windows.len()
    }

    #[inline]
    fn belongs_to_hovered_app(&self, win: &TopLevelWindowInfo) -> bool {
        let pid_match = win.pid != 0
            && ((self.hovered_owner_pid != 0 && win.pid == self.hovered_owner_pid)
                || self.tree_pids.contains(&win.pid));
        let owner_match =
            self.hovered_owner_hwnd != 0 && win.owner_hwnd == self.hovered_owner_hwnd;
        pid_match || owner_match
    }

    fn classify_window(
        &self,
        win: &TopLevelWindowInfo,
        ctx: HoverGeoContext,
    ) -> Option<ExternalPopupMatchKind> {
        if win.hwnd == 0
            || !win.is_visible
            || win.cloaked != 0
            || win.rect.width() <= EXTERNAL_POPUP_MIN_EXTENT_PX
            || win.rect.height() <= EXTERNAL_POPUP_MIN_EXTENT_PX
        {
            return None;
        }

        let belongs = self.belongs_to_hovered_app(win);

        // Condition A: new visible non-cloaked top-level window belonging to the hovered app
        // that was not present in the `t = 0 ms` baseline snapshot.
        if belongs && !self.baseline_windows.contains_key(&win.hwnd) {
            return Some(ExternalPopupMatchKind::ConditionANewWindow);
        }

        let dpi = ctx.dpi_scale.max(0.5);

        // Condition B: pre-existing baseline window whose `RECT` moved or resized AND whose top
        // edge / top midpoint / center sits within `240 * dpi_scale` of the hovered icon or cursor.
        if let Some(&base_rect) = self.baseline_windows.get(&win.hwnd)
            && win.rect != base_rect
            && is_rect_near_icon_or_cursor(win.rect, ctx, EXTERNAL_POPUP_RELOCATED_MAX_DIST_DIP * dpi)
        {
            return Some(ExternalPopupMatchKind::ConditionBBaselineRelocated);
        }

        // Condition C: already-expanded non-taskbar floating window or `#32768` menu positioned
        // immediately below the top MenuBar (`<= 180 * dpi_scale`).
        if (belongs || win.is_menu_class)
            && !ctx.menubar_rect_px.is_empty()
            && is_non_taskbar_flyout_or_menu(win)
        {
            let min_top = ctx
                .menubar_rect_px
                .top
                .saturating_sub((EXTERNAL_POPUP_REENTER_ABOVE_MENUBAR_TOL_DIP * dpi) as i32);
            let max_below = (EXTERNAL_POPUP_REENTER_BELOW_MENUBAR_MAX_DIP * dpi) as i32;
            let below_menubar = (win.rect.top.saturating_sub(ctx.menubar_rect_px.bottom)).max(0);
            if win.rect.top >= min_top && below_menubar <= max_below {
                return Some(ExternalPopupMatchKind::ConditionCReenteredFlyout);
            }
        }

        None
    }
}

#[inline]
fn is_non_taskbar_flyout_or_menu(win: &TopLevelWindowInfo) -> bool {
    if win.is_menu_class {
        return true;
    }
    let has_popup_or_tool = (win.style & TRAY_POPUP_WS_POPUP) != 0
        || (win.ex_style & (TRAY_POPUP_WS_EX_TOOLWINDOW | TRAY_POPUP_WS_EX_NOACTIVATE)) != 0;
    let is_app_window = (win.ex_style & TRAY_POPUP_WS_EX_APPWINDOW) != 0;
    has_popup_or_tool && !is_app_window
}

#[inline]
fn point_dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

#[inline]
fn point_to_top_edge_dist(pt: (f32, f32), rect: ScreenRectPx) -> f32 {
    let clamped_x = pt.0.clamp(rect.left as f32, rect.right as f32);
    (pt.0 - clamped_x).hypot(pt.1 - rect.top as f32)
}

#[inline]
fn is_rect_near_icon_or_cursor(rect: ScreenRectPx, ctx: HoverGeoContext, threshold_px: f32) -> bool {
    let win_center = (
        (rect.left + rect.right) as f32 * 0.5,
        (rect.top + rect.bottom) as f32 * 0.5,
    );
    let cursor = (ctx.cursor_px.0 as f32, ctx.cursor_px.1 as f32);
    let near_cursor = point_to_top_edge_dist(cursor, rect) <= threshold_px
        || point_dist(win_center, cursor) <= threshold_px;
    if near_cursor {
        return true;
    }
    if ctx.icon_rect_px.is_empty() {
        return false;
    }
    let icon_center = (
        (ctx.icon_rect_px.left + ctx.icon_rect_px.right) as f32 * 0.5,
        (ctx.icon_rect_px.top + ctx.icon_rect_px.bottom) as f32 * 0.5,
    );
    point_to_top_edge_dist(icon_center, rect) <= threshold_px
        || point_dist(win_center, icon_center) <= threshold_px
}

/// Configurable timing thresholds for [`TrayHoverProtocolFsm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayHoverTimingConfig {
    pub move_throttle_ms: u64,
    pub nin_popup_open_delay_ms: u64,
    pub builtin_tooltip_cold_delay_ms: u64,
    pub builtin_tooltip_switch_delay_ms: u64,
    pub builtin_tooltip_known_flyout_delay_ms: u64,
}

impl Default for TrayHoverTimingConfig {
    fn default() -> Self {
        Self {
            move_throttle_ms: TRAY_HOVER_MOVE_THROTTLE_MS,
            nin_popup_open_delay_ms: TRAY_HOVER_NIN_POPUPOPEN_DELAY_MS,
            builtin_tooltip_cold_delay_ms: TRAY_TOOLTIP_COLD_DELAY_MS,
            builtin_tooltip_switch_delay_ms: TRAY_TOOLTIP_SWITCH_DELAY_MS,
            builtin_tooltip_known_flyout_delay_ms: TRAY_TOOLTIP_KNOWN_FLYOUT_DELAY_MS,
        }
    }
}

/// Parameters describing a pointer entering a MenuBar tray icon slot at `t = 0 ms`.
#[derive(Debug, Clone)]
pub struct TrayHoverEnterInput {
    pub key: TrayStableKey,
    pub id: String,
    pub owner_pid: u32,
    pub owner_hwnd: isize,
    pub tree_pids: HashSet<u32>,
    /// Effective `NOTIFYICONDATA.uVersion` (exactly `4` triggers `NIN_POPUPOPEN` /
    /// `NIN_POPUPCLOSE`; a `uTimeout`-polluted value such as `10000` is legacy).
    pub u_version: u32,
    /// Optional override allowing `NIN_POPUPOPEN` / `NIN_POPUPCLOSE` when `u_version == 0` was not
    /// authoritatively observed from `WM_COPYDATA` / `ToolbarWindow32`.
    pub supports_nin_popup: bool,
    pub now_ms: u64,
    pub cursor_px: (i32, i32),
    pub icon_rect_px: ScreenRectPx,
    pub menubar_rect_px: ScreenRectPx,
    pub dpi_scale: f32,
}

impl TrayHoverEnterInput {
    #[inline]
    fn uses_nin_popup_protocol(&self) -> bool {
        self.u_version == NOTIFYICON_VERSION_4 || self.supports_nin_popup
    }
}

/// Deterministic side-effect actions emitted by [`TrayHoverProtocolFsm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayHoverProtocolAction {
    /// Forward `WM_MOUSEMOVE` to `id`. When `immediate == true` (`t = 0 ms` entry), callers must
    /// bypass the 35 ms micro-move throttle.
    SendMouseMove {
        id: String,
        cursor_px: (i32, i32),
        immediate: bool,
    },
    /// Forward `NIN_POPUPOPEN` (`0x0406`) at `t = 200 ms` for a `uVersion >= 4` icon.
    SendNinPopupOpen {
        id: String,
        cursor_px: (i32, i32),
    },
    /// Forward `NIN_POPUPCLOSE` (`0x0407`) when the cursor has left BOTH the tray icon AND any
    /// active external popup rectangle, strictly for icons that previously received `NIN_POPUPOPEN`.
    SendNinPopupClose {
        id: String,
        cursor_px: (i32, i32),
    },
    /// Display the shell's built-in macOS-style tray tooltip for `id`.
    ShowBuiltinTooltip { id: String },
    /// Immediately hard-hide the shell's built-in tooltip on the current frame (`0 ms`, no fade).
    HardHideBuiltinTooltip,
}

/// Pure, deterministic timing & preemption state machine orchestrating tray hover message
/// forwarding, [`ExternalTrayPopupDetector`], real-time WinEvent preemption, click suppression,
/// and `NIN_POPUPCLOSE` cursor protection.
#[derive(Debug, Clone, Default)]
pub struct TrayHoverProtocolFsm {
    config: TrayHoverTimingConfig,
    detector: ExternalTrayPopupDetector,
    active_id: Option<String>,
    active_key: Option<TrayStableKey>,
    active_u_version: u32,
    active_supports_nin_popup: bool,
    entered_at_ms: u64,
    last_move_sent_ms: Option<u64>,
    nin_popup_open_due_ms: Option<u64>,
    nin_popup_open_sent: bool,
    builtin_tooltip_due_ms: Option<u64>,
    builtin_tooltip_visible: bool,
    suppressed_for_current_hover: bool,
    last_geo: Option<HoverGeoContext>,
    last_left_id: Option<String>,
    last_leave_ms: Option<u64>,
}

impl TrayHoverProtocolFsm {
    /// Creates a new protocol FSM with default timing constants (`35/200/550/480/750 ms`).
    pub fn new() -> Self {
        Self::with_config(TrayHoverTimingConfig::default())
    }

    /// Creates a new protocol FSM with explicit timing thresholds.
    pub fn with_config(config: TrayHoverTimingConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    #[inline]
    pub fn config(&self) -> TrayHoverTimingConfig {
        self.config
    }

    #[inline]
    pub fn set_config(&mut self, config: TrayHoverTimingConfig) {
        self.config = config;
    }

    #[inline]
    pub fn detector(&self) -> &ExternalTrayPopupDetector {
        &self.detector
    }

    #[inline]
    pub fn detector_mut(&mut self) -> &mut ExternalTrayPopupDetector {
        &mut self.detector
    }

    #[inline]
    pub fn active_id(&self) -> Option<&str> {
        self.active_id.as_deref()
    }

    #[inline]
    pub fn active_key(&self) -> Option<&TrayStableKey> {
        self.active_key.as_ref()
    }

    #[inline]
    pub fn is_suppressed_for_current_hover(&self) -> bool {
        self.suppressed_for_current_hover
    }

    #[inline]
    pub fn is_builtin_tooltip_visible(&self) -> bool {
        self.builtin_tooltip_visible
    }

    #[inline]
    pub fn is_nin_popup_open_sent(&self) -> bool {
        self.nin_popup_open_sent
    }

    #[inline]
    pub fn is_known_custom_flyout(&self, key: &TrayStableKey) -> bool {
        self.detector.is_known_custom_flyout(key)
    }

    #[inline]
    pub fn known_custom_flyout_icons(&self) -> &HashSet<TrayStableKey> {
        self.detector.known_custom_flyout_icons()
    }

    /// Returns the earliest pending timer deadline (ms), or `None` when idle.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        match (self.nin_popup_open_due_ms, self.builtin_tooltip_due_ms) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Handles pointer entry into a tray icon slot at `t = 0 ms`.
    ///
    /// - Immediately emits `SendMouseMove { immediate: true }` (never throttled).
    /// - If switching directly from a previous tray icon, immediately emits
    ///   `HardHideBuiltinTooltip` (forbidding 0 ms/50 ms Scrub) and closes the previous V4 popup
    ///   if `NIN_POPUPOPEN` was sent and the cursor is not inside its flyout.
    /// - Records `initial_windows` as `t = 0 ms` baseline and checks Condition C for already-open
    ///   flyouts.
    /// - Schedules `NIN_POPUPOPEN` at `t + 200 ms` (when `u_version >= 4` / `supports_nin_popup`)
    ///   and built-in tooltip at `750 ms` (known flyout) / `480 ms` (cross-icon slide) / `550 ms`
    ///   (cold entry).
    pub fn on_enter(
        &mut self,
        input: TrayHoverEnterInput,
        initial_windows: &[TopLevelWindowInfo],
    ) -> Vec<TrayHoverProtocolAction> {
        if self.active_id.as_deref() == Some(input.id.as_str()) {
            return self.on_pointer_move(input.cursor_px, input.now_ms);
        }

        let mut actions = Vec::new();
        let switching_from_active = self.active_id.is_some();
        let switching_from_recent_adjacent = !switching_from_active
            && self
                .last_left_id
                .as_deref()
                .is_some_and(|prev| prev != input.id.as_str())
            && self
                .last_leave_ms
                .is_some_and(|t| input.now_ms.saturating_sub(t) <= ADJACENT_ICON_SLIDE_WINDOW_MS);
        let was_switching_across_icons = switching_from_active || switching_from_recent_adjacent;

        if self.builtin_tooltip_visible {
            self.builtin_tooltip_visible = false;
            actions.push(TrayHoverProtocolAction::HardHideBuiltinTooltip);
        }

        if let Some(prev_id) = self.active_id.take() {
            if self.nin_popup_open_sent
                && self.active_supports_nin_popup
                && !self.detector.is_cursor_inside_active_popup(input.cursor_px)
            {
                actions.push(TrayHoverProtocolAction::SendNinPopupClose {
                    id: prev_id,
                    cursor_px: input.cursor_px,
                });
            }
            self.detector.end_hover();
        }

        let geo = HoverGeoContext {
            icon_rect_px: input.icon_rect_px,
            cursor_px: input.cursor_px,
            menubar_rect_px: input.menubar_rect_px,
            dpi_scale: input.dpi_scale,
        };

        self.detector.begin_hover(
            input.key.clone(),
            input.owner_pid,
            input.owner_hwnd,
            input.tree_pids.clone(),
            initial_windows,
        );

        let supports_nin_popup = input.uses_nin_popup_protocol();
        self.active_id = Some(input.id.clone());
        self.active_key = Some(input.key.clone());
        self.active_u_version = input.u_version;
        self.active_supports_nin_popup = supports_nin_popup;
        self.entered_at_ms = input.now_ms;
        self.last_move_sent_ms = Some(input.now_ms);
        self.nin_popup_open_sent = false;
        self.last_geo = Some(geo);
        self.last_left_id = None;
        self.last_leave_ms = None;

        // `t = 0 ms`: unconditionally forward `WM_MOUSEMOVE` without micro-move throttling.
        actions.push(TrayHoverProtocolAction::SendMouseMove {
            id: input.id,
            cursor_px: input.cursor_px,
            immediate: true,
        });

        self.nin_popup_open_due_ms = if supports_nin_popup {
            Some(input.now_ms.saturating_add(self.config.nin_popup_open_delay_ms))
        } else {
            None
        };

        // Immediately check Condition C on entry so re-entering an already-expanded flyout
        // suppresses the built-in tooltip without polluting `known_custom_flyout_icons`.
        if self.detector.evaluate(initial_windows, geo).is_some() {
            self.suppressed_for_current_hover = true;
            self.builtin_tooltip_due_ms = None;
        } else {
            self.suppressed_for_current_hover = false;
            let delay_ms = if self.detector.is_known_custom_flyout(&input.key) {
                self.config.builtin_tooltip_known_flyout_delay_ms
            } else if was_switching_across_icons {
                self.config.builtin_tooltip_switch_delay_ms
            } else {
                self.config.builtin_tooltip_cold_delay_ms
            };
            self.builtin_tooltip_due_ms = Some(input.now_ms.saturating_add(delay_ms));
        }

        actions
    }

    /// Handles pointer micro-movement inside the currently hovered icon slot, throttled to
    /// `config.move_throttle_ms` (default 35 ms).
    pub fn on_pointer_move(
        &mut self,
        cursor_px: (i32, i32),
        now_ms: u64,
    ) -> Vec<TrayHoverProtocolAction> {
        let Some(ref id) = self.active_id else {
            return Vec::new();
        };
        if let Some(ref mut geo) = self.last_geo {
            geo.cursor_px = cursor_px;
        }
        let throttled = self
            .last_move_sent_ms
            .is_some_and(|last| now_ms.saturating_sub(last) < self.config.move_throttle_ms);
        if throttled {
            return Vec::new();
        }
        self.last_move_sent_ms = Some(now_ms);
        vec![TrayHoverProtocolAction::SendMouseMove {
            id: id.clone(),
            cursor_px,
            immediate: false,
        }]
    }

    /// Advances the timing state machine to `now_ms`, evaluating `current_windows` BEFORE
    /// triggering any built-in tooltip deadline.
    pub fn on_tick(
        &mut self,
        now_ms: u64,
        current_windows: &[TopLevelWindowInfo],
        cursor_px: (i32, i32),
    ) -> Vec<TrayHoverProtocolAction> {
        let Some(id) = self.active_id.clone() else {
            return Vec::new();
        };
        let mut actions = Vec::new();

        if let Some(mut geo) = self.last_geo {
            geo.cursor_px = cursor_px;
            self.last_geo = Some(geo);
            let _ = self.detector.evaluate(current_windows, geo);
            if self.detector.has_active_custom_popup() {
                self.suppressed_for_current_hover = true;
                self.builtin_tooltip_due_ms = None;
                if self.builtin_tooltip_visible {
                    self.builtin_tooltip_visible = false;
                    actions.push(TrayHoverProtocolAction::HardHideBuiltinTooltip);
                }
            }
        }

        if let Some(due) = self.nin_popup_open_due_ms
            && now_ms >= due
        {
            self.nin_popup_open_due_ms = None;
            if !self.nin_popup_open_sent
                && self.active_supports_nin_popup
                && !self.detector.is_clicked_in_current_hover()
            {
                self.nin_popup_open_sent = true;
                actions.push(TrayHoverProtocolAction::SendNinPopupOpen {
                    id: id.clone(),
                    cursor_px,
                });
            }
        }

        if let Some(due) = self.builtin_tooltip_due_ms
            && now_ms >= due
        {
            self.builtin_tooltip_due_ms = None;
            if self.detector.has_active_custom_popup() {
                self.suppressed_for_current_hover = true;
            } else if !self.suppressed_for_current_hover && !self.builtin_tooltip_visible {
                self.builtin_tooltip_visible = true;
                actions.push(TrayHoverProtocolAction::ShowBuiltinTooltip { id });
            }
        }

        actions
    }

    /// Handles a real-time WinEvent preemption signal (`EVENT_OBJECT_SHOW = 0x8002`,
    /// `EVENT_OBJECT_LOCATIONCHANGE = 0x800B`, or `EVENT_SYSTEM_MENUPOPUPSTART = 0x0006`).
    ///
    /// When a custom flyout or native popup menu is confirmed, immediately emits
    /// `HardHideBuiltinTooltip` (0 ms preemption) and locks `suppressed_for_current_hover = true`.
    pub fn on_win_event(
        &mut self,
        event: u32,
        _event_pid: u32,
        _event_hwnd: isize,
        current_windows: &[TopLevelWindowInfo],
        cursor_px: (i32, i32),
    ) -> Vec<TrayHoverProtocolAction> {
        if self.active_id.is_none() {
            return Vec::new();
        }
        if !matches!(
            event,
            WINEVENT_OBJECT_SHOW | WINEVENT_OBJECT_LOCATIONCHANGE | WINEVENT_SYSTEM_MENUPOPUPSTART
        ) {
            return Vec::new();
        }

        let mut detected_popup = false;
        if let Some(mut geo) = self.last_geo {
            geo.cursor_px = cursor_px;
            self.last_geo = Some(geo);
            detected_popup = self.detector.evaluate(current_windows, geo).is_some();
        }

        if detected_popup || event == WINEVENT_SYSTEM_MENUPOPUPSTART {
            let was_visible = self.builtin_tooltip_visible;
            let was_suppressed = self.suppressed_for_current_hover;
            self.suppressed_for_current_hover = true;
            self.builtin_tooltip_due_ms = None;
            self.builtin_tooltip_visible = false;
            if was_visible || !was_suppressed {
                return vec![TrayHoverProtocolAction::HardHideBuiltinTooltip];
            }
        }

        Vec::new()
    }

    /// Handles any mouse button down (`WM_LBUTTONDOWN` / `WM_RBUTTONDOWN` / `WM_MBUTTONDOWN`) on
    /// the hovered tray icon: immediately marks the session clicked (protecting
    /// `known_custom_flyout_icons`), locks `suppressed_for_current_hover = true`, cancels pending
    /// timers, and emits `HardHideBuiltinTooltip`.
    pub fn on_mouse_button_down(&mut self) -> Vec<TrayHoverProtocolAction> {
        self.detector.mark_clicked();
        let was_visible = self.builtin_tooltip_visible;
        let was_suppressed = self.suppressed_for_current_hover;
        let has_active = self.active_id.is_some();
        self.suppressed_for_current_hover = true;
        self.builtin_tooltip_due_ms = None;
        self.nin_popup_open_due_ms = None;
        self.builtin_tooltip_visible = false;
        if was_visible || (has_active && !was_suppressed) {
            vec![TrayHoverProtocolAction::HardHideBuiltinTooltip]
        } else {
            Vec::new()
        }
    }

    /// Handles pointer departure from the hovered tray icon (or later departure from an active
    /// external popup).
    ///
    /// Refreshes `active_popups` from `current_windows` before checking
    /// `is_cursor_inside_active_popup(cursor_px)`. Emits `SendNinPopupClose` **strictly** when
    /// `!in_icon && !inside_popup` for an icon that previously received `NIN_POPUPOPEN`.
    pub fn on_leave(
        &mut self,
        cursor_px: (i32, i32),
        in_icon: bool,
        now_ms: u64,
        current_windows: &[TopLevelWindowInfo],
    ) -> Vec<TrayHoverProtocolAction> {
        let Some(active_id) = self.active_id.clone() else {
            return Vec::new();
        };

        if let Some(mut geo) = self.last_geo {
            geo.cursor_px = cursor_px;
            self.last_geo = Some(geo);
            let _ = self.detector.evaluate(current_windows, geo);
        }

        if in_icon {
            return Vec::new();
        }

        let mut actions = Vec::new();
        if self.detector.is_cursor_inside_active_popup(cursor_px) {
            // Cursor moved from the tray icon into the app's own custom flyout panel: suppress the
            // built-in tooltip and keep the hover session alive WITHOUT sending `NIN_POPUPCLOSE`
            // until the cursor leaves the flyout panel as well.
            self.suppressed_for_current_hover = true;
            self.builtin_tooltip_due_ms = None;
            self.nin_popup_open_due_ms = None;
            if self.builtin_tooltip_visible {
                self.builtin_tooltip_visible = false;
                actions.push(TrayHoverProtocolAction::HardHideBuiltinTooltip);
            }
            return actions;
        }

        if self.builtin_tooltip_visible {
            self.builtin_tooltip_visible = false;
            actions.push(TrayHoverProtocolAction::HardHideBuiltinTooltip);
        }
        if self.nin_popup_open_sent && self.active_supports_nin_popup {
            actions.push(TrayHoverProtocolAction::SendNinPopupClose {
                id: active_id.clone(),
                cursor_px,
            });
        }

        self.last_left_id = Some(active_id);
        self.last_leave_ms = Some(now_ms);
        self.active_id = None;
        self.active_key = None;
        self.active_u_version = 0;
        self.active_supports_nin_popup = false;
        self.last_move_sent_ms = None;
        self.nin_popup_open_due_ms = None;
        self.nin_popup_open_sent = false;
        self.builtin_tooltip_due_ms = None;
        self.suppressed_for_current_hover = false;
        self.last_geo = None;
        self.detector.end_hover();

        actions
    }

    /// Clears adjacent-icon slide memory when the cursor leaves the tray strip completely.
    pub fn on_leave_zone(&mut self) {
        self.last_left_id = None;
        self.last_leave_ms = None;
    }
}

/// Thin Win32 top-level window snapshot collector feeding [`ExternalTrayPopupDetector`].
///
/// Enumerates live visible non-minimized external top-level windows belonging to `owner_pid`,
/// `tree_pids`, `GW_OWNER == owner_hwnd`, or the native `#32768` menu class, excluding windows
/// owned by our own process.
pub fn snapshot_tray_top_level_windows(
    owner_pid: u32,
    owner_hwnd: isize,
    tree_pids: &HashSet<u32>,
) -> Vec<TopLevelWindowInfo> {
    struct EnumCtx<'a> {
        owner_pid: u32,
        owner_hwnd: isize,
        tree_pids: &'a HashSet<u32>,
        self_pid: u32,
        out: Vec<TopLevelWindowInfo>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx<'_>) };
        if hwnd.0.is_null() {
            return BOOL(1);
        }
        let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if !is_visible || unsafe { IsIconic(hwnd) }.as_bool() {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }

        let pid_match = (ctx.owner_pid != 0 && pid == ctx.owner_pid) || ctx.tree_pids.contains(&pid);
        let win_owner_hwnd = unsafe { GetWindow(hwnd, GW_OWNER) }
            .map(|h| h.0 as isize)
            .unwrap_or(0);
        let owner_match = ctx.owner_hwnd != 0 && win_owner_hwnd == ctx.owner_hwnd;

        let mut class_buf = [0u16; 64];
        let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
        let is_menu_class = if class_len > 0 {
            utf16_slice_to_string(&class_buf[..class_len as usize]) == "#32768"
        } else {
            false
        };

        if !pid_match && !owner_match && !is_menu_class {
            return BOOL(1);
        }

        let mut rc = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rc) }.is_err() {
            return BOOL(1);
        }

        let mut cloaked: u32 = 0;
        let _ = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
        };

        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;

        ctx.out.push(TopLevelWindowInfo {
            hwnd: hwnd.0 as isize,
            pid,
            owner_hwnd: win_owner_hwnd,
            rect: ScreenRectPx::new(rc.left, rc.top, rc.right, rc.bottom),
            style,
            ex_style,
            is_visible,
            cloaked,
            is_menu_class,
        });
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        owner_pid,
        owner_hwnd,
        tree_pids,
        self_pid: unsafe { GetCurrentProcessId() },
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut EnumCtx<'_> as isize));
    }
    ctx.out
}

// ---------------------------------------------------------------------------
// Click-Triggered MenuBar Alignment (`TrayMenuMenubarAlignFsm`) — pure, zero-loop, single-shot
// ---------------------------------------------------------------------------

/// Time window (ms) after a tray click during which newly shown popups / `#32768` menus owned by
/// the clicked process tree are re-aligned below the MenuBar (slow CEF / Electron / Steam /
/// 汽水音乐 / Everything menus can take a few frames to appear).
pub const TRAY_CLICK_MENU_ALIGN_WINDOW_MS: u64 = 350;
/// Maximum popup width (DIP) eligible for MenuBar top-edge alignment (wider windows are real
/// application windows, never menus).
pub const TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP: f32 = 520.0;
/// Gap (physical px) between the MenuBar bottom edge and an aligned popup's new top edge.
pub const TRAY_CLICK_MENU_ALIGN_GAP_PX: i32 = 2;

/// One root-window WinEvent observed after a tray click (`EVENT_OBJECT_SHOW` or
/// `EVENT_SYSTEM_MENUPOPUPSTART`), already resolved to physical geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuAlignEvent {
    pub event: u32,
    pub pid: u32,
    pub hwnd: isize,
    pub rect: ScreenRectPx,
    pub style: u32,
    pub is_maximized: bool,
    /// `true` when the window class is `"#32768"` (native popup menu).
    pub is_menu_class: bool,
    /// `TRAY_CLICK_MENU_ALIGN_MAX_WIDTH_DIP` converted to physical px at the popup's own DPI.
    pub max_width_px: i32,
    pub now_ms: u64,
}

/// Strictly single-shot `SetWindowPos(popup, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)`
/// request emitted by [`TrayMenuMenubarAlignFsm`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuAlignMove {
    pub hwnd: isize,
    pub x: i32,
    pub y: i32,
}

/// Pure candidate predicate: a native `#32768` menu, or a `WS_POPUP` top-level popup that is not
/// maximized and narrower than `max_width_px`.
#[inline]
pub fn is_tray_menu_align_candidate(ev: &TrayMenuAlignEvent) -> bool {
    let width = ev.rect.right.saturating_sub(ev.rect.left);
    ev.is_menu_class
        || ((ev.style & TRAY_POPUP_WS_POPUP) != 0 && !ev.is_maximized && width < ev.max_width_px)
}

/// Deterministic, unit-testable alignment state machine armed for one tray click.
///
/// Invariants:
/// - Only `EVENT_OBJECT_SHOW` / `EVENT_SYSTEM_MENUPOPUPSTART` from a pid inside the clicked
///   process tree, within `TRAY_CLICK_MENU_ALIGN_WINDOW_MS` of the click, are considered.
/// - A candidate whose top edge invades the MenuBar strip (`rect.top < menubar.bottom`) and that
///   horizontally overlaps the MenuBar is moved to `(rect.left, menubar.bottom + 2)`.
/// - **Strictly single-shot per `HWND`**: once a window has been moved, every later event
///   (including the `EVENT_OBJECT_LOCATIONCHANGE` our own `SetWindowPos` provokes) is ignored —
///   the move counter can never grow past one per window, so there is no reposition loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMenuMenubarAlignFsm {
    armed_at_ms: u64,
    tree_pids: HashSet<u32>,
    menubar_rect_px: ScreenRectPx,
    moved: HashSet<isize>,
}

impl TrayMenuMenubarAlignFsm {
    /// Arms a fresh alignment window for `tree_pids` beneath `menubar_rect_px` at `now_ms`.
    pub fn arm(tree_pids: HashSet<u32>, menubar_rect_px: ScreenRectPx, now_ms: u64) -> Self {
        Self {
            armed_at_ms: now_ms,
            tree_pids,
            menubar_rect_px,
            moved: HashSet::new(),
        }
    }

    /// `true` while `now_ms` is still inside the `TRAY_CLICK_MENU_ALIGN_WINDOW_MS` window.
    #[inline]
    pub fn is_within_window(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.armed_at_ms) <= TRAY_CLICK_MENU_ALIGN_WINDOW_MS
    }

    /// Number of single-shot moves emitted so far (diagnostic + zero-loop assertion).
    #[inline]
    pub fn moved_count(&self) -> usize {
        self.moved.len()
    }

    /// `true` once `hwnd` has already been aligned by this FSM.
    #[inline]
    pub fn has_moved(&self, hwnd: isize) -> bool {
        self.moved.contains(&hwnd)
    }

    /// Feeds one WinEvent. Returns the `SetWindowPos` request exactly once per offending window.
    pub fn on_event(&mut self, ev: &TrayMenuAlignEvent) -> Option<TrayMenuAlignMove> {
        if !matches!(
            ev.event,
            WINEVENT_OBJECT_SHOW | WINEVENT_SYSTEM_MENUPOPUPSTART
        ) {
            return None;
        }
        if !self.is_within_window(ev.now_ms) {
            return None;
        }
        if ev.hwnd == 0 || !self.tree_pids.contains(&ev.pid) || self.moved.contains(&ev.hwnd) {
            return None;
        }
        if !is_tray_menu_align_candidate(ev) {
            return None;
        }
        let bar = self.menubar_rect_px;
        if bar.is_empty() || ev.rect.is_empty() {
            return None;
        }
        // Only a popup whose top edge invades the MenuBar strip needs moving.
        if ev.rect.top >= bar.bottom {
            return None;
        }
        // ...and it must horizontally overlap the MenuBar of the clicked monitor.
        if ev.rect.right <= bar.left || ev.rect.left >= bar.right {
            return None;
        }
        self.moved.insert(ev.hwnd);
        Some(TrayMenuAlignMove {
            hwnd: ev.hwnd,
            x: ev.rect.left,
            y: bar.bottom + TRAY_CLICK_MENU_ALIGN_GAP_PX,
        })
    }
}

#[cfg(test)]
mod tests {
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
}
