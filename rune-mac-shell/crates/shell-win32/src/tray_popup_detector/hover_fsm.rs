use std::collections::HashSet;

use windows::Win32::UI::Shell::NOTIFYICON_VERSION_4;

use crate::tray::TrayStableKey;
use crate::window_tracker::ScreenRectPx;

use super::constants::{
    ADJACENT_ICON_SLIDE_WINDOW_MS, TRAY_HOVER_MOVE_THROTTLE_MS, TRAY_HOVER_NIN_POPUPOPEN_DELAY_MS,
    TRAY_TOOLTIP_COLD_DELAY_MS, TRAY_TOOLTIP_KNOWN_FLYOUT_DELAY_MS, TRAY_TOOLTIP_SWITCH_DELAY_MS,
    WINEVENT_OBJECT_LOCATIONCHANGE, WINEVENT_OBJECT_SHOW, WINEVENT_SYSTEM_MENUPOPUPSTART,
};
use super::detector::{ExternalTrayPopupDetector, HoverGeoContext, TopLevelWindowInfo};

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
