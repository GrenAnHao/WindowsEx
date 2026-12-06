use std::collections::{HashMap, HashSet};

use crate::tray::TrayStableKey;
use crate::window_tracker::ScreenRectPx;

use super::constants::{
    EXTERNAL_POPUP_MIN_EXTENT_PX, EXTERNAL_POPUP_REENTER_ABOVE_MENUBAR_TOL_DIP,
    EXTERNAL_POPUP_REENTER_BELOW_MENUBAR_MAX_DIP, EXTERNAL_POPUP_RELOCATED_MAX_DIST_DIP,
    TRAY_POPUP_WS_EX_APPWINDOW, TRAY_POPUP_WS_EX_NOACTIVATE, TRAY_POPUP_WS_EX_TOOLWINDOW,
    TRAY_POPUP_WS_POPUP,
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
