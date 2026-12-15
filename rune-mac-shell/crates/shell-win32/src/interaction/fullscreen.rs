use super::edge_seam::PEEK_HIDE_DELAY_MS;

// ---------------------------------------------------------------------------
// Fullscreen Slide-Out / Slide-In Overlay Transition State Machine
// ---------------------------------------------------------------------------

/// Delay (in ms) allowing the critically damped `0.26s` MenuBar & Dock slide animation to
/// complete cleanly before `ShowWindow(SW_HIDE)` or finalizing reveal cleanup.
pub const FULLSCREEN_SLIDE_SETTLE_MS: u64 = 300;

/// Discrete lifecycle events emitted by [`FullscreenTransitionMachine::update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullscreenTransitionEvent {
    /// Foreground entered fullscreen: start sliding MenuBar upward and Dock downward while HWNDs
    /// remain visible, releasing backdrop glass immediately so DWM never flashes a static slab.
    BeginHide,
    /// Slide-out finished (`>= 300ms`): safe to call `ShowWindow(SW_HIDE)` on MenuBar and Dock.
    FinishHide,
    /// Foreground exited fullscreen: reveal HWNDs immediately (`SWP_SHOWWINDOW`) in slid-out state
    /// and animate MenuBar + Dock back into resting position.
    BeginShow,
    /// Slide-in finished (`>= 300ms`): re-apply frosted backdrop glass if active and settle state.
    FinishShow,
}

/// Deterministic two-phase state machine coordinating smooth fullscreen slide animations with
/// Win32 `ShowWindow(SW_HIDE)` / `SWP_SHOWWINDOW` overlay suppression.
#[derive(Debug, Clone, Copy)]
pub struct FullscreenTransitionMachine {
    is_fullscreen: bool,
    os_hidden: bool,
    pending: Option<(bool, u64)>,
    delayed_show: Option<(u64, u64)>,
}

impl Default for FullscreenTransitionMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl FullscreenTransitionMachine {
    #[inline]
    pub const fn new() -> Self {
        Self {
            is_fullscreen: false,
            os_hidden: false,
            pending: None,
            delayed_show: None,
        }
    }

    /// Returns `true` while a hide or show slide is actively settling.
    #[inline]
    pub const fn is_transitioning(&self) -> bool {
        self.pending.is_some()
    }

    /// Returns `true` after `FinishHide` has hidden the OS HWNDs and before `BeginShow`.
    #[inline]
    pub const fn is_os_hidden(&self) -> bool {
        self.os_hidden
    }

    /// Synchronizes tracked OS visibility state after an external peek or self-heal update.
    #[inline]
    pub fn set_os_hidden(&mut self, os_hidden: bool) {
        self.os_hidden = os_hidden;
    }

    /// Returns the latest requested fullscreen state.
    #[inline]
    pub const fn target_fullscreen(&self) -> bool {
        self.is_fullscreen
    }

    /// Returns `true` while a delayed fullscreen-exit show (e.g. `25 ms` MenuBar follow) is pending.
    #[inline]
    pub const fn has_delayed_show(&self) -> bool {
        self.delayed_show.is_some()
    }

    /// Advances the transition machine at timestamp `now_ms` for current `is_fullscreen` status.
    pub fn update(&mut self, now_ms: u64, is_fullscreen: bool) -> Vec<FullscreenTransitionEvent> {
        self.update_with_show_delay(now_ms, is_fullscreen, 0)
    }

    /// Advances the transition machine with an optional fullscreen-exit reveal delay (`show_delay_ms`,
    /// e.g. `25 ms` on MenuBar so closing a fullscreen window completes before MenuBar descends).
    pub fn update_with_show_delay(
        &mut self,
        now_ms: u64,
        is_fullscreen: bool,
        show_delay_ms: u64,
    ) -> Vec<FullscreenTransitionEvent> {
        let mut events = Vec::new();
        if is_fullscreen != self.is_fullscreen {
            self.is_fullscreen = is_fullscreen;
            if is_fullscreen {
                if self.delayed_show.take().is_some() && self.os_hidden {
                    return events;
                }
                self.pending = Some((true, now_ms));
                events.push(FullscreenTransitionEvent::BeginHide);
            } else if show_delay_ms > 0 {
                self.pending = None;
                self.delayed_show = Some((now_ms, show_delay_ms));
            } else {
                self.delayed_show = None;
                self.os_hidden = false;
                self.pending = Some((false, now_ms));
                events.push(FullscreenTransitionEvent::BeginShow);
            }
            return events;
        }

        if !self.is_fullscreen
            && let Some((exit_started_ms, delay_ms)) = self.delayed_show
            && now_ms.saturating_sub(exit_started_ms) >= delay_ms
        {
            self.delayed_show = None;
            self.os_hidden = false;
            self.pending = Some((false, now_ms));
            events.push(FullscreenTransitionEvent::BeginShow);
            return events;
        }

        if let Some((target_hide, started_ms)) = self.pending
            && now_ms.saturating_sub(started_ms) >= FULLSCREEN_SLIDE_SETTLE_MS
        {
            self.pending = None;
            if target_hide {
                self.os_hidden = true;
                events.push(FullscreenTransitionEvent::FinishHide);
            } else {
                events.push(FullscreenTransitionEvent::FinishShow);
            }
        }

        events
    }
}

// ---------------------------------------------------------------------------
// Fullscreen Overlay Peek Coordinator (2 DIP Top MenuBar / 4 DIP Bottom Dock)
// ---------------------------------------------------------------------------

/// Per-tick inputs for [`FullscreenOverlayPeek`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenOverlayPeekInput {
    pub now_ms: u64,
    pub is_fullscreen: bool,
    pub cursor_at_top_2dip: bool,
    pub cursor_in_menubar: bool,
    pub menubar_popover_open: bool,
    pub cursor_at_bottom_4dip: bool,
    pub cursor_in_dock: bool,
    pub dock_popover_open: bool,
    pub dock_autohide_delay_ms: u64,
}

/// Overlay visibility decision during exclusive/borderless fullscreen (strictly overlay;
/// never modifies the fullscreen window's rectangle).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullscreenOverlayPeekDecision {
    pub show_menubar_overlay: bool,
    pub show_dock_overlay: bool,
}

/// Deterministic coordinator for fullscreen edge-peek overlays:
/// - MenuBar peeks as a pure top overlay when cursor touches the top `2 DIP` edge
///   (`super::edge_seam::MENU_PEEK_STRIP_DIP`).
/// - Dock peeks as a pure bottom overlay when cursor dwells on the bottom `4 DIP` edge
///   (`super::edge_seam::DOCK_PEEK_STRIP_DIP`) for `dock_autohide_delay_ms`
///   (default `200ms`, configurable to `0ms`).
#[derive(Debug, Clone, Default)]
pub struct FullscreenOverlayPeek {
    menubar_active: bool,
    menubar_leave_since_ms: Option<u64>,
    dock_active: bool,
    dock_edge_since_ms: Option<u64>,
    dock_leave_since_ms: Option<u64>,
}

impl FullscreenOverlayPeek {
    pub const fn new() -> Self {
        Self {
            menubar_active: false,
            menubar_leave_since_ms: None,
            dock_active: false,
            dock_edge_since_ms: None,
            dock_leave_since_ms: None,
        }
    }

    pub fn reset(&mut self) {
        self.menubar_active = false;
        self.menubar_leave_since_ms = None;
        self.dock_active = false;
        self.dock_edge_since_ms = None;
        self.dock_leave_since_ms = None;
    }

    /// Immediately primes Dock peek-open state under normal fullscreen (Home Indicator wake).
    pub fn force_dock_peek_open(&mut self) {
        self.dock_active = true;
        self.dock_edge_since_ms = None;
        self.dock_leave_since_ms = None;
    }

    pub fn update(&mut self, input: FullscreenOverlayPeekInput) -> FullscreenOverlayPeekDecision {
        self.update_with_hide_delay(input, PEEK_HIDE_DELAY_MS + 1)
    }

    pub fn update_with_hide_delay(
        &mut self,
        input: FullscreenOverlayPeekInput,
        dock_hide_delay_ms: u64,
    ) -> FullscreenOverlayPeekDecision {
        if !input.is_fullscreen {
            self.reset();
            return FullscreenOverlayPeekDecision {
                show_menubar_overlay: false,
                show_dock_overlay: false,
            };
        }

        // Top MenuBar 2 DIP edge overlay peek.
        if input.menubar_popover_open || input.cursor_at_top_2dip {
            self.menubar_active = true;
            self.menubar_leave_since_ms = None;
        } else if self.menubar_active {
            if input.cursor_in_menubar {
                self.menubar_leave_since_ms = None;
            } else {
                let left_at = *self.menubar_leave_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(left_at) > PEEK_HIDE_DELAY_MS {
                    self.menubar_active = false;
                    self.menubar_leave_since_ms = None;
                }
            }
        }

        // Bottom Dock edge / Home Indicator overlay peek with configurable leave delay.
        if input.dock_popover_open {
            self.dock_active = true;
            self.dock_edge_since_ms = None;
            self.dock_leave_since_ms = None;
        } else if !self.dock_active {
            self.dock_leave_since_ms = None;
            if input.cursor_at_bottom_4dip {
                let start = *self.dock_edge_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(start) >= input.dock_autohide_delay_ms {
                    self.dock_active = true;
                    self.dock_edge_since_ms = None;
                }
            } else {
                self.dock_edge_since_ms = None;
            }
        } else {
            self.dock_edge_since_ms = None;
            if input.cursor_in_dock || input.cursor_at_bottom_4dip {
                self.dock_leave_since_ms = None;
            } else {
                let left_at = *self.dock_leave_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(left_at) >= dock_hide_delay_ms {
                    self.dock_active = false;
                    self.dock_leave_since_ms = None;
                }
            }
        }

        FullscreenOverlayPeekDecision {
            show_menubar_overlay: self.menubar_active,
            show_dock_overlay: self.dock_active,
        }
    }
}

/// Optional Game Mode suppression policy evaluated against the currently focused fullscreen display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GameModeLockState {
    pub enabled: bool,
    pub focused_fullscreen_monitor: Option<isize>,
}

impl GameModeLockState {
    #[inline]
    pub const fn new(enabled: bool, focused_fullscreen_monitor: Option<isize>) -> Self {
        Self {
            enabled,
            focused_fullscreen_monitor,
        }
    }

    #[inline]
    pub const fn is_active(self) -> bool {
        self.enabled && self.focused_fullscreen_monitor.is_some()
    }

    #[inline]
    pub const fn locks_monitor(self, monitor_id: isize) -> bool {
        match (self.enabled, self.focused_fullscreen_monitor) {
            (true, Some(focused)) => monitor_id == 0 || focused == monitor_id,
            _ => false,
        }
    }

    #[inline]
    pub const fn blocked_monitor(self) -> Option<isize> {
        if self.enabled {
            self.focused_fullscreen_monitor
        } else {
            None
        }
    }
}
