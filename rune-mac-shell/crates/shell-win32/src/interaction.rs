//! Deterministic interaction state machines shared between `shell-app` runtime orchestration
//! and automated Layer-3 verification tests (`interaction_fsm.rs`).

use crate::dpi::DisplayDescriptor;
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::ScreenRectPx;

// ---------------------------------------------------------------------------
// macOS Smart Auto-Hide & Bottom-Edge Peek Hysteresis State Machine
// ---------------------------------------------------------------------------

/// Bottom screen edge trigger thickness in DIPs (`(4.0 * scale).round()` physical pixels).
pub const PEEK_WAKE_STRIP_DIP: f32 = 4.0;
/// Top screen edge trigger thickness in DIPs for fullscreen MenuBar overlay peek (`2.0 DIP`).
pub const MENU_PEEK_STRIP_DIP: f32 = 2.0;
/// Bottom screen edge trigger thickness in DIPs for fullscreen/auto-hide Dock peek (`4.0 DIP`).
pub const DOCK_PEEK_STRIP_DIP: f32 = 4.0;
/// Default configurable Dock auto-hide wake dwell delay (`200ms`, configurable down to `0ms`).
pub const DEFAULT_DOCK_AUTOHIDE_DELAY_MS: u64 = 200;
/// Continuous cursor dwell duration at the bottom screen edge required to wake a hidden Dock.
pub const PEEK_WAKE_DWELL_MS: u64 = 60;
/// Delay after leaving the expanded Dock capsule bounding box before hiding the peeked Dock.
pub const PEEK_HIDE_DELAY_MS: u64 = 180;
/// Extra buffer margin (in DIPs) added around the interactive Dock capsule + fisheye icon zone
/// while Peek Shown is active to prevent jitter when hovering outer icons.
pub const PEEK_KEEP_OPEN_BUFFER_DIP: f32 = 12.0;
/// Upward vertical headroom above the resting Dock pill covering 1.48x fisheye-magnified icons.
pub const DOCK_FISHEYE_HEADROOM_DIP: f32 = 26.0;
/// Safety buffer margin (DIPs) around the expanded Dock bounds when woken via Home Indicator (`14.0 DIP`).
pub const HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP: f32 = 14.0;
/// Continuous cursor-leave delay (`320 ms`) before hiding a Home-Indicator-woken Dock.
pub const HOME_INDICATOR_DOCK_HIDE_DELAY_MS: u64 = 320;
/// Fast downward fling velocity threshold (`1100.0 DIP/s`) triggering `28 ms` covered-seam pass-through recheck.
pub const HOME_INDICATOR_FAST_FLING_VY_DIP_PER_SEC: f32 = 1100.0;
/// Micro delayed pass-through verification window (`28 ms`) for covered bottom seams.
pub const HOME_INDICATOR_SEAM_RECHECK_MS: u64 = 28;
/// Thickness of the covered vertical seam band (`[mon.bottom - 5 DIP, mon.bottom)`) above a
/// lower stacked display where deliberate slow hover dwell may wake or recall the Dock.
pub const COVERED_SEAM_STRIP_DIP: f32 = 5.0;
/// Downward vertical speed threshold (`vy > 100 DIP/s`) treated as intentional pass-through into
/// a lower stacked display: strictly silent (never wakes hidden Dock or triggers migration).
pub const SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC: f32 = 100.0;
/// Maximum vertical speed (`|vy| <= 75 DIP/s`) allowed for deliberate slow hover recall inside a
/// covered vertical seam band.
pub const SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC: f32 = 75.0;
/// Maximum horizontal speed (`|vx| <= 320 DIP/s`) allowed for deliberate slow hover recall inside
/// a covered vertical seam band.
pub const SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC: f32 = 320.0;
/// Continuous slow hover dwell duration (`220 ms`) inside `[mon.bottom - 5 DIP, mon.bottom)`
/// required to wake a hidden Dock or recall a cross-monitor Dock back onto the upper display.
pub const SEAM_RECALL_DWELL_MS: u64 = 220;
/// Maximum inter-sample interval (ms) used to compute instantaneous cursor velocity in DIP/s.
pub const CURSOR_VELOCITY_MAX_DT_MS: u64 = 250;

/// Returns `true` if global physical cursor `cursor_px` rests on the top `2 DIP` screen edge
/// of the monitor (`cursor.y < monitor_top + (2.0 * scale).round()`) horizontally within
/// `[monitor_left, monitor_right)`.
#[inline]
pub fn is_cursor_at_top_wake_edge(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_top: i32,
    scale: f32,
) -> bool {
    if monitor_right <= monitor_left {
        return false;
    }
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let strip_px = (MENU_PEEK_STRIP_DIP * effective_scale).round().max(1.0) as i32;
    cursor_px.0 >= monitor_left
        && cursor_px.0 < monitor_right
        && cursor_px.1 >= monitor_top
        && cursor_px.1 < monitor_top.saturating_add(strip_px)
}

/// Returns `true` if global physical cursor `cursor_px` rests on the bottom `4 DIP` screen edge
/// of the monitor (`cursor.y >= monitor_bottom - (4.0 * scale).round()`) horizontally
/// within `[monitor_left, monitor_right)`.
#[inline]
pub fn is_cursor_at_bottom_wake_edge(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_bottom: i32,
    scale: f32,
) -> bool {
    if monitor_right <= monitor_left {
        return false;
    }
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let strip_px = (PEEK_WAKE_STRIP_DIP * effective_scale).round().max(1.0) as i32;
    cursor_px.0 >= monitor_left
        && cursor_px.0 < monitor_right
        && cursor_px.1 >= monitor_bottom.saturating_sub(strip_px)
        && cursor_px.1 <= monitor_bottom
}

/// Returns `true` when physical cursor `cursor_px` lies inside the half-open covered vertical
/// seam band `[monitor_bottom - (COVERED_SEAM_STRIP_DIP * scale).round(), monitor_bottom)`
/// horizontally within `[monitor_left, monitor_right)`.
///
/// Strictly half-open at `monitor_bottom` (`y < monitor_bottom`) so points at `y == monitor_bottom`
/// (which already belong to the lower stacked display) never match the upper monitor's seam band.
#[inline]
pub fn is_cursor_in_covered_seam_band(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_bottom: i32,
    scale: f32,
) -> bool {
    is_cursor_in_covered_seam_band_with_dip(
        cursor_px,
        monitor_left,
        monitor_right,
        monitor_bottom,
        scale,
        COVERED_SEAM_STRIP_DIP,
    )
}

/// Configurable version of [`is_cursor_in_covered_seam_band`] accepting a custom `strip_dip`.
#[inline]
pub fn is_cursor_in_covered_seam_band_with_dip(
    cursor_px: (i32, i32),
    monitor_left: i32,
    monitor_right: i32,
    monitor_bottom: i32,
    scale: f32,
    strip_dip: f32,
) -> bool {
    if monitor_right <= monitor_left || !strip_dip.is_finite() || strip_dip <= 0.0 {
        return false;
    }
    let effective_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let strip_px = (strip_dip * effective_scale).round().max(1.0) as i32;
    cursor_px.0 >= monitor_left
        && cursor_px.0 < monitor_right
        && cursor_px.1 >= monitor_bottom.saturating_sub(strip_px)
        && cursor_px.1 < monitor_bottom
}

/// Computes signed instantaneous cursor velocity `(vx_dip_per_sec, vy_dip_per_sec)` between two
/// physical virtual-desktop cursor samples using overflow-safe `i64` coordinate deltas (safe for
/// negative left/upper display coordinates). Positive `vy` indicates downward movement.
///
/// Returns `(0.0, 0.0)` when `curr_ms <= prev_ms` or `curr_ms - prev_ms > CURSOR_VELOCITY_MAX_DT_MS`.
#[inline]
pub fn compute_cursor_velocity_dip_per_sec(
    prev_cursor_px: (i32, i32),
    prev_ms: u64,
    curr_cursor_px: (i32, i32),
    curr_ms: u64,
    dpi_scale: f32,
) -> (f32, f32) {
    let dt_ms = curr_ms.saturating_sub(prev_ms);
    if dt_ms == 0 || dt_ms > CURSOR_VELOCITY_MAX_DT_MS {
        return (0.0, 0.0);
    }
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let dt_sec = (dt_ms as f32) / 1000.0;
    let dx_dip = (i64::from(curr_cursor_px.0) - i64::from(prev_cursor_px.0)) as f32 / scale;
    let dy_dip = (i64::from(curr_cursor_px.1) - i64::from(prev_cursor_px.1)) as f32 / scale;
    (dx_dip / dt_sec, dy_dip / dt_sec)
}

/// Tunable thresholds controlling covered vertical seam recall (`[mon.bottom - 5 DIP, mon.bottom)`)
/// and fast downward pass-through silencing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoveredSeamRecallConfig {
    pub seam_strip_dip: f32,
    pub passthrough_min_vy_dip_per_sec: f32,
    pub max_abs_vy_dip_per_sec: f32,
    pub max_abs_vx_dip_per_sec: f32,
    pub dwell_ms: u64,
}

impl Default for CoveredSeamRecallConfig {
    fn default() -> Self {
        Self {
            seam_strip_dip: COVERED_SEAM_STRIP_DIP,
            passthrough_min_vy_dip_per_sec: SEAM_PASSTHROUGH_MIN_VY_DIP_PER_SEC,
            max_abs_vy_dip_per_sec: SEAM_RECALL_MAX_ABS_VY_DIP_PER_SEC,
            max_abs_vx_dip_per_sec: SEAM_RECALL_MAX_ABS_VX_DIP_PER_SEC,
            dwell_ms: SEAM_RECALL_DWELL_MS,
        }
    }
}

/// Velocity classification of a cursor sample inside a covered vertical monitor seam band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoveredSeamMotion {
    /// Normal/fast downward pass-through (`vy > 100 DIP/s`) into the lower stacked monitor:
    /// must remain strictly silent (never wake a hidden Dock or migrate across monitors).
    FastDownwardPassthrough,
    /// Deliberate slow hover (`|vy| <= 75 DIP/s && |vx| <= 320 DIP/s`): eligible to advance the
    /// `220 ms` covered-seam recall dwell timer.
    DeliberateSlowHover,
    /// Non-hover motion (`75 < |vy| <= 100`, upward `vy < -75`, `|vx| > 320`, or non-finite):
    /// resets the dwell timer and stays silent.
    RejectedSpeed,
}

/// Pure velocity classifier for cursor samples inside a covered vertical seam band using default
/// thresholds (`vy > 100 DIP/s` pass-through; `|vy| <= 75 DIP/s && |vx| <= 320 DIP/s` slow hover).
#[inline]
pub fn classify_covered_seam_motion(
    vx_dip_per_sec: f32,
    vy_dip_per_sec: f32,
) -> CoveredSeamMotion {
    classify_covered_seam_motion_with_config(
        vx_dip_per_sec,
        vy_dip_per_sec,
        &CoveredSeamRecallConfig::default(),
    )
}

/// Pure velocity classifier for cursor samples inside a covered vertical seam band using `cfg`.
/// `vy_dip_per_sec` must be signed (positive downward).
#[inline]
pub fn classify_covered_seam_motion_with_config(
    vx_dip_per_sec: f32,
    vy_dip_per_sec: f32,
    cfg: &CoveredSeamRecallConfig,
) -> CoveredSeamMotion {
    if !vx_dip_per_sec.is_finite() || !vy_dip_per_sec.is_finite() {
        return CoveredSeamMotion::RejectedSpeed;
    }
    if vy_dip_per_sec > cfg.passthrough_min_vy_dip_per_sec {
        return CoveredSeamMotion::FastDownwardPassthrough;
    }
    if vy_dip_per_sec.abs() <= cfg.max_abs_vy_dip_per_sec
        && vx_dip_per_sec.abs() <= cfg.max_abs_vx_dip_per_sec
    {
        CoveredSeamMotion::DeliberateSlowHover
    } else {
        CoveredSeamMotion::RejectedSpeed
    }
}

/// Computes the physical screen-space expanded interactive bounding box for keeping a peeked Dock
/// open: covers `(resting_x, resting_y, resting_w, resting_h)` union live `animated_x_span_dip`,
/// upward fisheye headroom (`26 DIP`), plus `12 DIP` buffer margin on left/right/top and
/// extends flush to `monitor_bottom`.
pub fn compute_expanded_dock_keep_open_rect_px(
    dock_window_origin_px: (i32, i32),
    monitor_bottom_px: i32,
    resting_pill_dip: (f32, f32, f32, f32),
    animated_x_span_dip: (f32, f32),
    scale: f32,
) -> ScreenRectPx {
    compute_expanded_dock_keep_open_rect_px_with_margin(
        dock_window_origin_px,
        monitor_bottom_px,
        resting_pill_dip,
        animated_x_span_dip,
        scale,
        PEEK_KEEP_OPEN_BUFFER_DIP,
    )
}

/// Configurable version of [`compute_expanded_dock_keep_open_rect_px`] using explicit `margin_dip`
/// (e.g., [`HOME_INDICATOR_KEEP_OPEN_MARGIN_DIP`] = `14.0 DIP`) while clamping bottom strictly to
/// `monitor_bottom_px`.
pub fn compute_expanded_dock_keep_open_rect_px_with_margin(
    dock_window_origin_px: (i32, i32),
    monitor_bottom_px: i32,
    resting_pill_dip: (f32, f32, f32, f32),
    animated_x_span_dip: (f32, f32),
    scale: f32,
    margin_dip: f32,
) -> ScreenRectPx {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let margin = if margin_dip.is_finite() && margin_dip >= 0.0 {
        margin_dip
    } else {
        PEEK_KEEP_OPEN_BUFFER_DIP
    };
    let (rx, ry, rw, _) = resting_pill_dip;
    let min_x_dip = rx.min(animated_x_span_dip.0) - margin;
    let max_x_dip = (rx + rw).max(animated_x_span_dip.1) + margin;
    let min_y_dip = (ry - DOCK_FISHEYE_HEADROOM_DIP - margin).max(0.0);

    let left = dock_window_origin_px
        .0
        .saturating_add((min_x_dip * s).floor() as i32);
    let right = dock_window_origin_px
        .0
        .saturating_add((max_x_dip * s).ceil() as i32);
    let top = dock_window_origin_px
        .1
        .saturating_add((min_y_dip * s).floor() as i32);
    let bottom = monitor_bottom_px.max(top.saturating_add(1));
    ScreenRectPx::new(left, top, right.max(left.saturating_add(1)), bottom)
}

/// Per-tick inputs to [`DockAutoHideMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockAutoHideInput {
    /// Monotonic timestamp in milliseconds.
    pub now_ms: u64,
    /// User's "Always Auto-Hide Dock" setting (`ShellSettings::dock_auto_hide`).
    pub user_auto_hide: bool,
    /// Read-only Smart Dodge detection result (`query_should_dodge_windows`).
    pub should_dodge_windows: bool,
    /// Whether cursor is within the physical `4 DIP` bottom-edge wake strip.
    pub cursor_at_bottom_edge: bool,
    /// Whether cursor is inside the expanded Dock capsule interactive bounding box.
    pub cursor_in_expanded_dock: bool,
    /// Whether a Dock context menu (`PopoverWindow`) is currently open.
    pub dock_popover_open: bool,
}

/// Output of one [`DockAutoHideMachine::update`] evaluation step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockAutoHideDecision {
    /// Whether Dock is currently in Dodge / Auto-Hide mode (`user_auto_hide || should_dodge_windows`).
    pub dodge_mode: bool,
    /// Whether Bottom-Edge Peek (or open Dock popover) is actively holding the Dock visible.
    pub dock_peek_active: bool,
    /// Final visibility command: `true` = slid out below screen edge & 100% click-through;
    /// `false` = visible (`HWND_TOPMOST`).
    pub should_hide: bool,
}

/// Deterministic hysteresis anti-jitter state machine governing macOS Smart Auto-Hide & Peek:
///
/// - **Hidden -> Peek Shown:** requires continuous `60ms` cursor dwell at the bottom `4 DIP` edge.
/// - **Peek Shown -> Hide:** stays open while cursor is in the expanded capsule + fisheye + `12 DIP`
///   buffer (or on the bottom wake edge), OR while a Dock context menu (`PopoverWindow`) is open;
///   only hides after cursor stays outside that zone for **`> 180ms`**.
#[derive(Debug, Default, Clone)]
pub struct DockAutoHideMachine {
    has_ticked: bool,
    prev_dodge_mode: bool,
    dock_peek_active: bool,
    edge_dwell_since_ms: Option<u64>,
    leave_since_ms: Option<u64>,
}

impl DockAutoHideMachine {
    pub const fn new() -> Self {
        Self {
            has_ticked: false,
            prev_dodge_mode: false,
            dock_peek_active: false,
            edge_dwell_since_ms: None,
            leave_since_ms: None,
        }
    }

    /// Resets peek/dwell timers (e.g., when entering true exclusive fullscreen).
    pub fn reset_peek(&mut self) {
        self.dock_peek_active = false;
        self.edge_dwell_since_ms = None;
        self.leave_since_ms = None;
    }

    /// Immediately primes peek-open state (used when woken from bottom Home Indicator).
    pub fn force_peek_open(&mut self) {
        self.dock_peek_active = true;
        self.edge_dwell_since_ms = None;
        self.leave_since_ms = None;
        self.has_ticked = true;
        self.prev_dodge_mode = true;
    }

    /// Advances the hysteresis state machine for `input` using default [`PEEK_WAKE_DWELL_MS`].
    pub fn update(&mut self, input: DockAutoHideInput) -> DockAutoHideDecision {
        self.update_with_delay(input, PEEK_WAKE_DWELL_MS)
    }

    /// Advances the hysteresis state machine for `input` with a configurable `wake_dwell_ms`
    /// (e.g. `200ms` default or `0ms` instant wake) and legacy `> 180ms` hide delay.
    pub fn update_with_delay(
        &mut self,
        input: DockAutoHideInput,
        wake_dwell_ms: u64,
    ) -> DockAutoHideDecision {
        self.update_with_delays(input, wake_dwell_ms, PEEK_HIDE_DELAY_MS + 1)
    }

    /// Advances the hysteresis state machine with explicit `wake_dwell_ms` and inclusive
    /// `hide_delay_ms` (`now_ms - left_at >= hide_delay_ms`).
    pub fn update_with_delays(
        &mut self,
        input: DockAutoHideInput,
        wake_dwell_ms: u64,
        hide_delay_ms: u64,
    ) -> DockAutoHideDecision {
        let dodge_mode = input.user_auto_hide || input.should_dodge_windows;

        if !dodge_mode {
            self.dock_peek_active = false;
            self.edge_dwell_since_ms = None;
            self.leave_since_ms = None;
            self.has_ticked = true;
            self.prev_dodge_mode = false;
            return DockAutoHideDecision {
                dodge_mode: false,
                dock_peek_active: false,
                should_hide: false,
            };
        }

        if self.has_ticked
            && !self.prev_dodge_mode
            && (input.cursor_in_expanded_dock || input.dock_popover_open)
        {
            self.dock_peek_active = true;
            self.edge_dwell_since_ms = None;
            self.leave_since_ms = None;
        }

        if input.dock_popover_open {
            self.dock_peek_active = true;
            self.edge_dwell_since_ms = None;
            self.leave_since_ms = None;
        } else if !self.dock_peek_active {
            self.leave_since_ms = None;
            if input.cursor_at_bottom_edge {
                let start = *self.edge_dwell_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(start) >= wake_dwell_ms {
                    self.dock_peek_active = true;
                    self.edge_dwell_since_ms = None;
                }
            } else {
                self.edge_dwell_since_ms = None;
            }
        } else {
            self.edge_dwell_since_ms = None;
            let keep_open = input.cursor_in_expanded_dock || input.cursor_at_bottom_edge;
            if keep_open {
                self.leave_since_ms = None;
            } else {
                let left_at = *self.leave_since_ms.get_or_insert(input.now_ms);
                if input.now_ms.saturating_sub(left_at) >= hide_delay_ms {
                    self.dock_peek_active = false;
                    self.leave_since_ms = None;
                }
            }
        }

        self.has_ticked = true;
        self.prev_dodge_mode = true;

        DockAutoHideDecision {
            dodge_mode: true,
            dock_peek_active: self.dock_peek_active,
            should_hide: !self.dock_peek_active,
        }
    }
}

// ---------------------------------------------------------------------------
// MenuBar & Popover Toggle / Hover-to-Switch Transition Decisions
// ---------------------------------------------------------------------------

/// Grace window absorbing a click on a MenuBar item immediately after Hover-to-Switch.
pub const HOVER_SWITCH_CLICK_GRACE_MS: u64 = 350;

/// Pure toggle transition decision on `WM_LBUTTONDOWN` / context trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopoverToggleDecision {
    Open,
    ToggleOff,
    KeepOpenAfterHoverSwitch,
}

/// Evaluates whether pressing `incoming` while `active` is open should open/switch, toggle off,
/// or stay open immediately following a MenuBar Hover-to-Switch.
#[inline]
pub fn decide_toggle_transition<T: PartialEq>(
    active: Option<&T>,
    incoming: &T,
    hover_switch_elapsed_ms: Option<u64>,
) -> PopoverToggleDecision {
    if active == Some(incoming) {
        if hover_switch_elapsed_ms.is_some_and(|ms| ms <= HOVER_SWITCH_CLICK_GRACE_MS) {
            PopoverToggleDecision::KeepOpenAfterHoverSwitch
        } else {
            PopoverToggleDecision::ToggleOff
        }
    } else {
        PopoverToggleDecision::Open
    }
}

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
// Sub-Overlay Hold Lock & Dual-Channel Bottom-Edge Summon Gate (Modules 2 & 3)
// ---------------------------------------------------------------------------

/// Default grace period (`180 ms`) keeping the Dock raised after a sub-overlay closes so clicking
/// another icon or re-entering does not flicker the Dock off-screen.
pub const SUB_OVERLAY_RELEASE_GRACE_MS: u64 = 180;

/// Prevents the Dock from hiding while a child popup (`Dock` context menu, native `#32768` menu,
/// Tray Flyout, `AppsLauncher`) is open or within `grace_ms` after it closes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SubOverlayHoldLock {
    was_open: bool,
    release_until_ms: Option<u64>,
    holding: bool,
}

impl SubOverlayHoldLock {
    #[inline]
    pub const fn new() -> Self {
        Self {
            was_open: false,
            release_until_ms: None,
            holding: false,
        }
    }

    #[inline]
    pub const fn is_holding(&self) -> bool {
        self.holding
    }

    #[inline]
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn update(&mut self, now_ms: u64, any_open: bool, grace_ms: u64) -> bool {
        if any_open {
            self.was_open = true;
            self.release_until_ms = None;
            self.holding = true;
            return true;
        }
        if self.was_open {
            self.was_open = false;
            self.release_until_ms = if grace_ms == 0 {
                None
            } else {
                Some(now_ms.saturating_add(grace_ms))
            };
        }
        if let Some(until_ms) = self.release_until_ms {
            if now_ms < until_ms {
                self.holding = true;
                return true;
            }
            self.release_until_ms = None;
        }
        self.holding = false;
        false
    }
}

/// Active scenario evaluated by [`EdgeSummonGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeSummonScenario {
    /// Same-monitor auto-hide / maximized-smart-dodge summon (`4 DIP / 65ms` or `80ms` static dwell).
    AutoHideOrDodge,
    /// Cross-monitor Dock migration (`20 DIP` push in `< 80ms` or `200ms` static dwell).
    CrossMonitorSummon,
    /// Fullscreen bottom peek (`26 DIP` intentional push or `450ms` static dwell).
    FullscreenPeek,
}

/// Channel through which [`EdgeSummonGate`] triggered a summon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeSummonChannel {
    RelativeOverpush,
    StaticDwell,
    /// Triggered by deliberate slow hover (`|vy| <= 75 DIP/s`, `|vx| <= 320 DIP/s`, no button
    /// held, continuous dwell `>= 220 ms`) inside a covered vertical seam band
    /// `[mon.bottom - 5 DIP, mon.bottom)` above a lower stacked monitor.
    CoveredSeamDwell,
}

/// Tunable thresholds for [`EdgeSummonGate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeSummonConfig {
    pub max_horizontal_sweep_dip_per_sec: f32,
    pub autohide_overpush_dip: f32,
    pub autohide_touch_ms: u64,
    pub autohide_static_dwell_ms: u64,
    pub cross_monitor_overpush_dip: f32,
    pub cross_monitor_overpush_max_ms: u64,
    pub cross_monitor_static_dwell_ms: u64,
    pub fullscreen_overpush_dip: f32,
    pub fullscreen_static_dwell_ms: u64,
}

impl Default for EdgeSummonConfig {
    fn default() -> Self {
        Self {
            max_horizontal_sweep_dip_per_sec: 500.0,
            autohide_overpush_dip: 4.0,
            autohide_touch_ms: 65,
            autohide_static_dwell_ms: 80,
            cross_monitor_overpush_dip: 20.0,
            cross_monitor_overpush_max_ms: 80,
            cross_monitor_static_dwell_ms: 200,
            fullscreen_overpush_dip: 26.0,
            fullscreen_static_dwell_ms: 450,
        }
    }
}

/// Per-tick input sample passed to [`EdgeSummonGate::update`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeSummonInput {
    pub now_ms: u64,
    pub scenario: EdgeSummonScenario,
    pub at_bottom_edge: bool,
    pub exposed_bottom_edge: bool,
    pub mouse_button_down: bool,
    pub window_movesize_active: bool,
    pub horizontal_speed_dip_per_sec: f32,
    pub raw_mouse_dy_px: i32,
    pub raw_mouse_is_absolute: bool,
    pub dpi_scale: f32,
}

/// Result returned by [`EdgeSummonGate::update`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeSummonResult {
    pub triggered: bool,
    pub channel: Option<EdgeSummonChannel>,
    pub overpush_dip: f32,
    pub dwell_ms: u64,
    pub edge_ms: u64,
    pub blocked_by_guard: bool,
}

/// Seam-aware per-tick input passed to [`EdgeSummonGate::update_with_seam`].
///
/// Combines [`EdgeSummonInput`] with covered vertical seam membership (`[mon.bottom - 5 DIP, mon.bottom)`)
/// and signed vertical cursor velocity (`vy_dip_per_sec`, positive downward) so fast crossings into
/// a lower stacked display remain silent while deliberate slow hover dwell wakes/recalls the Dock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeSummonSeamInput {
    pub base: EdgeSummonInput,
    /// `true` when cursor is inside `[mon.bottom - 5 DIP, mon.bottom)` above a lower stacked
    /// display (used when `!base.exposed_bottom_edge`).
    pub in_covered_seam_band: bool,
    /// Signed vertical cursor velocity in target monitor DIP/s (positive = moving downward).
    pub vertical_speed_dip_per_sec: f32,
}

/// Dual-channel bottom-edge summon detector:
/// - Channel A (`RelativeOverpush`): accumulates DPI-normalized downward `WM_INPUT` delta (`lLastY > 0`).
/// - Channel B (`StaticDwell`): monotonic edge dwell timer when using absolute pointing (`MOUSE_MOVE_ABSOLUTE`)
///   or zero relative movement.
/// - Channel C (`CoveredSeamDwell`, via [`Self::update_with_seam`]): deliberate slow hover dwell
///   (`|vy| <= 75 DIP/s && |vx| <= 320 DIP/s`, `>= 220 ms`, zero button down) inside
///   `[mon.bottom - 5 DIP, mon.bottom)` on an upper monitor stacked above another display, while
///   silencing fast downward pass-through (`vy > 100 DIP/s`).
#[derive(Debug, Clone, Copy, Default)]
pub struct EdgeSummonGate {
    active_scenario: Option<EdgeSummonScenario>,
    edge_since_ms: Option<u64>,
    overpush_since_ms: Option<u64>,
    overpush_dip: f32,
    saw_relative_motion: bool,
    in_covered_seam_mode: bool,
}

impl EdgeSummonGate {
    #[inline]
    pub const fn new() -> Self {
        Self {
            active_scenario: None,
            edge_since_ms: None,
            overpush_since_ms: None,
            overpush_dip: 0.0,
            saw_relative_motion: false,
            in_covered_seam_mode: false,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Evaluates exposed hard-edge dual-channel summon AND covered vertical seam deliberate slow
    /// hover recall / fast downward pass-through silencing.
    pub fn update_with_seam(
        &mut self,
        cfg: &EdgeSummonConfig,
        seam_cfg: &CoveredSeamRecallConfig,
        input: EdgeSummonSeamInput,
    ) -> EdgeSummonResult {
        if input.base.exposed_bottom_edge {
            if self.in_covered_seam_mode {
                self.reset();
            }
            return self.update(cfg, input.base);
        }

        if !input.in_covered_seam_band {
            self.reset();
            return EdgeSummonResult {
                triggered: false,
                channel: None,
                overpush_dip: 0.0,
                dwell_ms: 0,
                edge_ms: 0,
                blocked_by_guard: input.base.at_bottom_edge,
            };
        }

        if input.base.mouse_button_down || input.base.window_movesize_active {
            self.reset();
            return EdgeSummonResult {
                triggered: false,
                channel: None,
                overpush_dip: 0.0,
                dwell_ms: 0,
                edge_ms: 0,
                blocked_by_guard: true,
            };
        }

        if classify_covered_seam_motion_with_config(
            input.base.horizontal_speed_dip_per_sec,
            input.vertical_speed_dip_per_sec,
            seam_cfg,
        ) != CoveredSeamMotion::DeliberateSlowHover
        {
            self.reset();
            return EdgeSummonResult {
                triggered: false,
                channel: None,
                overpush_dip: 0.0,
                dwell_ms: 0,
                edge_ms: 0,
                blocked_by_guard: true,
            };
        }

        if !self.in_covered_seam_mode || self.active_scenario != Some(input.base.scenario) {
            self.reset();
            self.in_covered_seam_mode = true;
            self.active_scenario = Some(input.base.scenario);
        }

        let edge_since = *self.edge_since_ms.get_or_insert(input.base.now_ms);
        let edge_ms = input.base.now_ms.saturating_sub(edge_since);
        let required_ms = match input.base.scenario {
            EdgeSummonScenario::FullscreenPeek => {
                cfg.fullscreen_static_dwell_ms.max(seam_cfg.dwell_ms)
            }
            EdgeSummonScenario::AutoHideOrDodge | EdgeSummonScenario::CrossMonitorSummon => {
                seam_cfg.dwell_ms
            }
        };
        let triggered = edge_ms >= required_ms;
        EdgeSummonResult {
            triggered,
            channel: triggered.then_some(EdgeSummonChannel::CoveredSeamDwell),
            overpush_dip: 0.0,
            dwell_ms: edge_ms,
            edge_ms,
            blocked_by_guard: false,
        }
    }

    pub fn update(&mut self, cfg: &EdgeSummonConfig, input: EdgeSummonInput) -> EdgeSummonResult {
        if self.in_covered_seam_mode {
            self.reset();
        }
        if !input.at_bottom_edge {
            self.reset();
            return EdgeSummonResult {
                triggered: false,
                channel: None,
                overpush_dip: 0.0,
                dwell_ms: 0,
                edge_ms: 0,
                blocked_by_guard: false,
            };
        }

        if !input.exposed_bottom_edge
            || input.mouse_button_down
            || input.window_movesize_active
            || input.horizontal_speed_dip_per_sec.abs() >= cfg.max_horizontal_sweep_dip_per_sec
        {
            self.reset();
            return EdgeSummonResult {
                triggered: false,
                channel: None,
                overpush_dip: 0.0,
                dwell_ms: 0,
                edge_ms: 0,
                blocked_by_guard: true,
            };
        }

        if self.active_scenario != Some(input.scenario) {
            self.active_scenario = Some(input.scenario);
            self.edge_since_ms = None;
            self.overpush_since_ms = None;
            self.overpush_dip = 0.0;
            self.saw_relative_motion = false;
        }

        let edge_since = *self.edge_since_ms.get_or_insert(input.now_ms);
        let edge_ms = input.now_ms.saturating_sub(edge_since);

        let scale = if input.dpi_scale.is_finite() && input.dpi_scale > 0.0 {
            input.dpi_scale
        } else {
            1.0
        };
        if !input.raw_mouse_is_absolute && input.raw_mouse_dy_px > 0 {
            if let Some(push_start) = self.overpush_since_ms
                && input.scenario == EdgeSummonScenario::CrossMonitorSummon
                && input.now_ms.saturating_sub(push_start) >= cfg.cross_monitor_overpush_max_ms
            {
                self.overpush_since_ms = Some(input.now_ms);
                self.overpush_dip = 0.0;
            }
            if self.overpush_since_ms.is_none() {
                self.overpush_since_ms = Some(input.now_ms);
            }
            self.overpush_dip += (input.raw_mouse_dy_px as f32) / scale;
            self.saw_relative_motion = true;
        }

        let (rel_trigger, static_trigger) = match input.scenario {
            EdgeSummonScenario::AutoHideOrDodge => (
                !input.raw_mouse_is_absolute
                    && (self.overpush_dip >= cfg.autohide_overpush_dip
                        || (self.saw_relative_motion && edge_ms >= cfg.autohide_touch_ms)),
                edge_ms >= cfg.autohide_static_dwell_ms,
            ),
            EdgeSummonScenario::CrossMonitorSummon => {
                let burst_ms = self
                    .overpush_since_ms
                    .map_or(u64::MAX, |s| input.now_ms.saturating_sub(s));
                (
                    !input.raw_mouse_is_absolute
                        && self.overpush_dip >= cfg.cross_monitor_overpush_dip
                        && burst_ms < cfg.cross_monitor_overpush_max_ms,
                    edge_ms >= cfg.cross_monitor_static_dwell_ms,
                )
            }
            EdgeSummonScenario::FullscreenPeek => (
                !input.raw_mouse_is_absolute && self.overpush_dip >= cfg.fullscreen_overpush_dip,
                edge_ms >= cfg.fullscreen_static_dwell_ms,
            ),
        };

        let (triggered, channel) = if rel_trigger {
            (true, Some(EdgeSummonChannel::RelativeOverpush))
        } else if static_trigger {
            (true, Some(EdgeSummonChannel::StaticDwell))
        } else {
            (false, None)
        };

        EdgeSummonResult {
            triggered,
            channel,
            overpush_dip: self.overpush_dip,
            dwell_ms: edge_ms,
            edge_ms,
            blocked_by_guard: false,
        }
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
/// - MenuBar peeks as a pure top overlay when cursor touches the top `2 DIP` edge (`MENU_PEEK_STRIP_DIP`).
/// - Dock peeks as a pure bottom overlay when cursor dwells on the bottom `4 DIP` edge
///   (`DOCK_PEEK_STRIP_DIP`) for `dock_autohide_delay_ms` (default `200ms`, configurable to `0ms`).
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

// ---------------------------------------------------------------------------
// MenuBar Dual-Mode FSM (Click-Sticky vs Press-Drag-Release)
// ---------------------------------------------------------------------------

/// Threshold separating a quick click (`< 400ms` -> `OpenSticky`) from a long press/drag
/// (`>= 400ms` or dragged into PopoverWindow).
pub const MENU_CLICK_VS_DRAG_THRESHOLD_MS: u64 = 400;

/// States of [`MenuBarGestureFsm`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MenuBarGestureState {
    #[default]
    Closed,
    PressedInTitle {
        title_idx: usize,
        down_time_ms: u64,
    },
    DragSelecting {
        active_title_idx: usize,
        hovered_item_id: Option<String>,
    },
    OpenSticky {
        active_title_idx: usize,
    },
}

/// Input events processed by [`MenuBarGestureFsm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarGestureEvent {
    PointerDownOnTitle {
        title_idx: usize,
        now_ms: u64,
    },
    PointerMove {
        inside_original_title: bool,
        over_title: Option<usize>,
        over_popover_item: Option<(String, bool)>,
    },
    PointerUp {
        now_ms: u64,
        inside_original_title: bool,
        over_popover_item: Option<(String, bool)>,
    },
    ClickOutside,
    Escape,
}

/// Deterministic side-effect action emitted by [`MenuBarGestureFsm::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarGestureAction {
    None,
    OpenMenu { title_idx: usize },
    SwitchMenu { title_idx: usize },
    UpdateHover { item_id: Option<String> },
    EnterSticky { title_idx: usize },
    ExecuteAndFlash { title_idx: usize, item_id: String },
    CancelClose,
}

/// Dual-mode MenuBar gesture FSM supporting both macOS sticky click-to-browse and
/// single-gesture press-drag-release menu selection.
#[derive(Debug, Clone)]
pub struct MenuBarGestureFsm {
    state: MenuBarGestureState,
    click_vs_drag_ms: u64,
}

impl Default for MenuBarGestureFsm {
    fn default() -> Self {
        Self::new()
    }
}

impl MenuBarGestureFsm {
    pub const fn new() -> Self {
        Self {
            state: MenuBarGestureState::Closed,
            click_vs_drag_ms: MENU_CLICK_VS_DRAG_THRESHOLD_MS,
        }
    }

    pub const fn with_threshold_ms(click_vs_drag_ms: u64) -> Self {
        Self {
            state: MenuBarGestureState::Closed,
            click_vs_drag_ms,
        }
    }

    pub fn state(&self) -> &MenuBarGestureState {
        &self.state
    }

    pub fn reset(&mut self) {
        self.state = MenuBarGestureState::Closed;
    }

    #[allow(clippy::too_many_lines)]
    pub fn handle(&mut self, event: MenuBarGestureEvent) -> MenuBarGestureAction {
        match event {
            MenuBarGestureEvent::ClickOutside | MenuBarGestureEvent::Escape => {
                if matches!(self.state, MenuBarGestureState::Closed) {
                    MenuBarGestureAction::None
                } else {
                    self.state = MenuBarGestureState::Closed;
                    MenuBarGestureAction::CancelClose
                }
            }
            MenuBarGestureEvent::PointerDownOnTitle { title_idx, now_ms } => match self.state {
                MenuBarGestureState::Closed => {
                    self.state = MenuBarGestureState::PressedInTitle {
                        title_idx,
                        down_time_ms: now_ms,
                    };
                    MenuBarGestureAction::OpenMenu { title_idx }
                }
                MenuBarGestureState::OpenSticky { active_title_idx } => {
                    if active_title_idx == title_idx {
                        self.state = MenuBarGestureState::Closed;
                        MenuBarGestureAction::CancelClose
                    } else {
                        self.state = MenuBarGestureState::PressedInTitle {
                            title_idx,
                            down_time_ms: now_ms,
                        };
                        MenuBarGestureAction::SwitchMenu { title_idx }
                    }
                }
                MenuBarGestureState::PressedInTitle { .. }
                | MenuBarGestureState::DragSelecting { .. } => {
                    self.state = MenuBarGestureState::PressedInTitle {
                        title_idx,
                        down_time_ms: now_ms,
                    };
                    MenuBarGestureAction::SwitchMenu { title_idx }
                }
            },
            MenuBarGestureEvent::PointerMove {
                inside_original_title,
                over_title,
                over_popover_item,
            } => {
                let enabled_hover = over_popover_item
                    .and_then(|(id, enabled)| if enabled { Some(id) } else { None });

                match self.state.clone() {
                    MenuBarGestureState::Closed => MenuBarGestureAction::None,
                    MenuBarGestureState::PressedInTitle {
                        title_idx,
                        down_time_ms: _,
                    } => {
                        if let Some(new_idx) = over_title
                            && new_idx != title_idx
                        {
                            self.state = MenuBarGestureState::DragSelecting {
                                active_title_idx: new_idx,
                                hovered_item_id: None,
                            };
                            return MenuBarGestureAction::SwitchMenu { title_idx: new_idx };
                        }
                        if enabled_hover.is_some() || !inside_original_title {
                            self.state = MenuBarGestureState::DragSelecting {
                                active_title_idx: title_idx,
                                hovered_item_id: enabled_hover.clone(),
                            };
                            return MenuBarGestureAction::UpdateHover {
                                item_id: enabled_hover,
                            };
                        }
                        MenuBarGestureAction::None
                    }
                    MenuBarGestureState::DragSelecting {
                        active_title_idx,
                        hovered_item_id,
                    } => {
                        if let Some(new_idx) = over_title
                            && new_idx != active_title_idx
                        {
                            self.state = MenuBarGestureState::DragSelecting {
                                active_title_idx: new_idx,
                                hovered_item_id: None,
                            };
                            return MenuBarGestureAction::SwitchMenu { title_idx: new_idx };
                        }
                        if hovered_item_id != enabled_hover {
                            self.state = MenuBarGestureState::DragSelecting {
                                active_title_idx,
                                hovered_item_id: enabled_hover.clone(),
                            };
                            return MenuBarGestureAction::UpdateHover {
                                item_id: enabled_hover,
                            };
                        }
                        MenuBarGestureAction::None
                    }
                    MenuBarGestureState::OpenSticky { active_title_idx } => {
                        if let Some(new_idx) = over_title
                            && new_idx != active_title_idx
                        {
                            self.state = MenuBarGestureState::OpenSticky {
                                active_title_idx: new_idx,
                            };
                            return MenuBarGestureAction::SwitchMenu { title_idx: new_idx };
                        }
                        if over_title.is_none() {
                            return MenuBarGestureAction::UpdateHover {
                                item_id: enabled_hover,
                            };
                        }
                        MenuBarGestureAction::None
                    }
                }
            }
            MenuBarGestureEvent::PointerUp {
                now_ms,
                inside_original_title,
                over_popover_item,
            } => match self.state.clone() {
                MenuBarGestureState::Closed => MenuBarGestureAction::None,
                MenuBarGestureState::PressedInTitle {
                    title_idx,
                    down_time_ms,
                } => {
                    if let Some((item_id, true)) = over_popover_item {
                        self.state = MenuBarGestureState::Closed;
                        return MenuBarGestureAction::ExecuteAndFlash { title_idx, item_id };
                    }
                    if let Some((_, false)) = over_popover_item {
                        self.state = MenuBarGestureState::Closed;
                        return MenuBarGestureAction::CancelClose;
                    }
                    if inside_original_title
                        && now_ms.saturating_sub(down_time_ms) < self.click_vs_drag_ms
                    {
                        self.state = MenuBarGestureState::OpenSticky {
                            active_title_idx: title_idx,
                        };
                        MenuBarGestureAction::EnterSticky { title_idx }
                    } else {
                        self.state = MenuBarGestureState::Closed;
                        MenuBarGestureAction::CancelClose
                    }
                }
                MenuBarGestureState::DragSelecting {
                    active_title_idx,
                    hovered_item_id: _,
                } => {
                    self.state = MenuBarGestureState::Closed;
                    if let Some((item_id, true)) = over_popover_item {
                        MenuBarGestureAction::ExecuteAndFlash {
                            title_idx: active_title_idx,
                            item_id,
                        }
                    } else {
                        MenuBarGestureAction::CancelClose
                    }
                }
                MenuBarGestureState::OpenSticky { active_title_idx } => {
                    if let Some((item_id, true)) = over_popover_item {
                        self.state = MenuBarGestureState::Closed;
                        MenuBarGestureAction::ExecuteAndFlash {
                            title_idx: active_title_idx,
                            item_id,
                        }
                    } else if let Some((_, false)) = over_popover_item {
                        // Clicking a disabled menu item in sticky mode keeps menu open or ignores command.
                        MenuBarGestureAction::None
                    } else {
                        MenuBarGestureAction::None
                    }
                }
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Dock 450ms Long-Press Detector
// ---------------------------------------------------------------------------

/// Default macOS Dock icon press-and-hold duration to open the Dock context menu (`450ms`).
pub const DOCK_LONG_PRESS_MS: u64 = 450;
/// Pointer drag tolerance in DIPs before a held press cancels long-press detection.
pub const DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP: f32 = 8.0;

/// Tracks press-and-hold gestures on a Dock icon so holding for `>= 450ms` without dragging
/// triggers the Dock context menu even with left-click only.
#[derive(Debug, Clone)]
pub struct DockLongPressTracker {
    threshold_ms: u64,
    drag_tolerance_dip: f32,
    pressed_index: Option<usize>,
    down_time_ms: u64,
    down_pos_dip: (f32, f32),
    cancelled_by_drag: bool,
    triggered: bool,
}

impl Default for DockLongPressTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl DockLongPressTracker {
    pub const fn new() -> Self {
        Self {
            threshold_ms: DOCK_LONG_PRESS_MS,
            drag_tolerance_dip: DOCK_LONG_PRESS_DRAG_TOLERANCE_DIP,
            pressed_index: None,
            down_time_ms: 0,
            down_pos_dip: (0.0, 0.0),
            cancelled_by_drag: false,
            triggered: false,
        }
    }

    pub const fn with_config(threshold_ms: u64, drag_tolerance_dip: f32) -> Self {
        Self {
            threshold_ms,
            drag_tolerance_dip,
            pressed_index: None,
            down_time_ms: 0,
            down_pos_dip: (0.0, 0.0),
            cancelled_by_drag: false,
            triggered: false,
        }
    }

    pub fn on_pointer_down(&mut self, index: usize, pos_dip: (f32, f32), now_ms: u64) {
        self.pressed_index = Some(index);
        self.down_time_ms = now_ms;
        self.down_pos_dip = pos_dip;
        self.cancelled_by_drag = false;
        self.triggered = false;
    }

    /// Updates pointer position while held. Returns `true` if movement exceeded drag tolerance
    /// and cancelled long-press tracking.
    pub fn on_pointer_move(&mut self, pos_dip: (f32, f32)) -> bool {
        if self.pressed_index.is_none() || self.cancelled_by_drag || self.triggered {
            return self.cancelled_by_drag;
        }
        let dx = pos_dip.0 - self.down_pos_dip.0;
        let dy = pos_dip.1 - self.down_pos_dip.1;
        if (dx * dx + dy * dy).sqrt() > self.drag_tolerance_dip {
            self.cancelled_by_drag = true;
        }
        self.cancelled_by_drag
    }

    /// Polls at `now_ms`. Emits `Some(index)` once when hold reaches `threshold_ms` (`450ms`).
    pub fn poll(&mut self, now_ms: u64) -> Option<usize> {
        let idx = self.pressed_index?;
        if self.cancelled_by_drag || self.triggered {
            return None;
        }
        if now_ms.saturating_sub(self.down_time_ms) >= self.threshold_ms {
            self.triggered = true;
            return Some(idx);
        }
        None
    }

    /// Completes the gesture on pointer release and returns whether long-press already fired
    /// (so callers suppress the normal left-click activation).
    pub fn on_pointer_up(&mut self) -> bool {
        let was_triggered = self.triggered;
        self.reset();
        was_triggered
    }

    pub fn is_active(&self) -> bool {
        self.pressed_index.is_some()
    }

    pub fn reset(&mut self) {
        self.pressed_index = None;
        self.down_time_ms = 0;
        self.down_pos_dip = (0.0, 0.0);
        self.cancelled_by_drag = false;
        self.triggered = false;
    }
}

// ---------------------------------------------------------------------------
// Unified MenuBar & Popover Session FSM (Zero Hold-Time Thresholds)
// ---------------------------------------------------------------------------

/// Top MenuBar trigger group owning a popover surface.
///
/// `ControlCenter` and `NotificationCenter` (Clock) are strictly separate triggers: clicking the
/// Clock opens Notification Center (`Alt+Click` toggles Do Not Disturb) and never opens Control
/// Center.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MenuSessionTrigger {
    Apple,
    Window,
    Workspace,
    Network,
    ControlCenter,
    NotificationCenter,
}

/// Active interactive drag target inside an open popover (e.g., Control Center Volume slider).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DragTarget {
    VolumeSlider,
}

/// Where pointer release occurred inside or outside an active popover window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopoverReleaseHit {
    EnabledMenuItem { item_id: String },
    DisabledOrStaticArea,
    OutsideCard,
}

/// Explicit 4-state MenuBar & Popover session machine with zero millisecond hold thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuSessionState {
    #[default]
    Idle,
    OpeningPress {
        initial_trigger: MenuSessionTrigger,
        entered_popover: bool,
    },
    StickyOpen {
        active_trigger: MenuSessionTrigger,
    },
    ClosingPress,
}

/// Discrete input events processed by [`MenuSessionFsm`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSessionEvent {
    /// Left mouse button pressed over a MenuBar trigger capsule (`Apple`, `Window`, `Workspace`,
    /// or right-cluster `ControlCenter`).
    PressMenuBarTrigger { trigger: MenuSessionTrigger },
    /// Left mouse button pressed over non-trigger MenuBar space (e.g. plain Clock / empty bar).
    PressMenuBarNonTrigger,
    /// Pointer moved over MenuBar while button may be down (`OpeningPress`) or open (`StickyOpen`).
    MoveOverMenuBarTrigger { trigger: Option<MenuSessionTrigger> },
    /// Pointer entered the popover card region while holding during `OpeningPress`.
    EnterPopoverContent,
    /// Pointer released anywhere while a session may be active.
    ReleasePointer {
        on_menubar_trigger: Option<MenuSessionTrigger>,
        in_menubar: bool,
        popover_hit: Option<PopoverReleaseHit>,
    },
    /// Pointer captured for an active slider/control drag (`DragTarget::VolumeSlider`).
    BeginDrag { target: DragTarget },
    /// Pointer drag finished and capture released.
    EndDrag,
    /// Outside click / Alt-tab / Escape dismiss request from compositor guard or hotkey.
    DismissExternal,
}

/// Deterministic output emitted by [`MenuSessionFsm::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuSessionAction {
    NoOp,
    OpenPopover { trigger: MenuSessionTrigger },
    SwitchPopover { trigger: MenuSessionTrigger },
    SettleSticky { trigger: MenuSessionTrigger },
    ExecuteMenuItem {
        trigger: MenuSessionTrigger,
        item_id: String,
    },
    ClosePopover,
}

/// Unified single-authority MenuBar popover state machine.
///
/// Guarantees:
/// - **Zero millisecond threshold**: holding `50ms`, `125ms`, `400ms`, or `1000ms` and releasing on
///   the trigger ALWAYS transitions cleanly to `StickyOpen`.
/// - **No click-through toggle race**: `PressMenuBarTrigger` opens on `WM_LBUTTONDOWN` and enters
///   `OpeningPress`; `ReleasePointer` settles into `StickyOpen` without re-toggling closed.
/// - **Re-clicking active trigger closes cleanly**: enters `ClosingPress` on down and resets to
///   `Idle` on release.
/// - **Outside-click dismiss guard only arms in `StickyOpen` when `active_drag.is_none()`**.
#[derive(Debug, Clone, Default)]
pub struct MenuSessionFsm {
    state: MenuSessionState,
    active_drag: Option<DragTarget>,
}

impl MenuSessionFsm {
    /// Creates a new `MenuSessionFsm` starting in [`MenuSessionState::Idle`].
    pub const fn new() -> Self {
        Self {
            state: MenuSessionState::Idle,
            active_drag: None,
        }
    }

    /// Returns the current 4-state session value.
    pub const fn state(&self) -> MenuSessionState {
        self.state
    }

    /// Returns the currently captured interactive drag target inside an open popover, if any.
    pub const fn active_drag(&self) -> Option<DragTarget> {
        self.active_drag
    }

    /// Returns the currently active MenuBar trigger when a session is open (`OpeningPress` or `StickyOpen`).
    pub const fn active_trigger(&self) -> Option<MenuSessionTrigger> {
        match self.state {
            MenuSessionState::OpeningPress {
                initial_trigger, ..
            } => Some(initial_trigger),
            MenuSessionState::StickyOpen { active_trigger } => Some(active_trigger),
            MenuSessionState::Idle | MenuSessionState::ClosingPress => None,
        }
    }

    /// Returns `true` when any popover session is open.
    pub const fn is_open(&self) -> bool {
        matches!(
            self.state,
            MenuSessionState::OpeningPress { .. } | MenuSessionState::StickyOpen { .. }
        )
    }

    /// Outside-click dismiss tracking is permitted ONLY while settled in `StickyOpen` with no active drag.
    pub const fn is_outside_dismiss_allowed(&self) -> bool {
        matches!(self.state, MenuSessionState::StickyOpen { .. }) && self.active_drag.is_none()
    }

    /// Resets the state machine unconditionally to `Idle`, emitting `ClosePopover` if a menu was open.
    pub fn force_close(&mut self) -> MenuSessionAction {
        self.active_drag = None;
        if self.is_open() {
            self.state = MenuSessionState::Idle;
            MenuSessionAction::ClosePopover
        } else {
            self.state = MenuSessionState::Idle;
            MenuSessionAction::NoOp
        }
    }

    /// Advances the 4-state session FSM deterministically with zero time/hold thresholds.
    #[allow(clippy::too_many_lines)]
    pub fn handle(&mut self, event: MenuSessionEvent) -> MenuSessionAction {
        match event {
            MenuSessionEvent::BeginDrag { target } => {
                self.active_drag = Some(target);
                MenuSessionAction::NoOp
            }
            MenuSessionEvent::EndDrag => {
                self.active_drag = None;
                MenuSessionAction::NoOp
            }
            MenuSessionEvent::DismissExternal => {
                if self.is_outside_dismiss_allowed() {
                    self.state = MenuSessionState::Idle;
                    MenuSessionAction::ClosePopover
                } else {
                    MenuSessionAction::NoOp
                }
            }
            MenuSessionEvent::PressMenuBarTrigger { trigger } => match self.state {
                MenuSessionState::Idle => {
                    self.active_drag = None;
                    self.state = MenuSessionState::OpeningPress {
                        initial_trigger: trigger,
                        entered_popover: false,
                    };
                    MenuSessionAction::OpenPopover { trigger }
                }
                MenuSessionState::StickyOpen { active_trigger } => {
                    self.active_drag = None;
                    if active_trigger == trigger {
                        self.state = MenuSessionState::ClosingPress;
                        MenuSessionAction::ClosePopover
                    } else {
                        self.state = MenuSessionState::OpeningPress {
                            initial_trigger: trigger,
                            entered_popover: false,
                        };
                        MenuSessionAction::SwitchPopover { trigger }
                    }
                }
                MenuSessionState::OpeningPress { .. } => {
                    self.active_drag = None;
                    self.state = MenuSessionState::OpeningPress {
                        initial_trigger: trigger,
                        entered_popover: false,
                    };
                    MenuSessionAction::SwitchPopover { trigger }
                }
                MenuSessionState::ClosingPress => MenuSessionAction::NoOp,
            },
            MenuSessionEvent::PressMenuBarNonTrigger => {
                self.active_drag = None;
                match self.state {
                    MenuSessionState::StickyOpen { .. }
                    | MenuSessionState::OpeningPress { .. } => {
                        self.state = MenuSessionState::ClosingPress;
                        MenuSessionAction::ClosePopover
                    }
                    MenuSessionState::Idle | MenuSessionState::ClosingPress => {
                        MenuSessionAction::NoOp
                    }
                }
            }
            MenuSessionEvent::MoveOverMenuBarTrigger { trigger } => {
                if self.active_drag.is_some() {
                    return MenuSessionAction::NoOp;
                }
                match self.state {
                    MenuSessionState::OpeningPress {
                        initial_trigger, ..
                    } => {
                        if let Some(t) = trigger
                            && t != initial_trigger
                        {
                            self.state = MenuSessionState::OpeningPress {
                                initial_trigger: t,
                                entered_popover: false,
                            };
                            MenuSessionAction::SwitchPopover { trigger: t }
                        } else {
                            MenuSessionAction::NoOp
                        }
                    }
                    MenuSessionState::StickyOpen { active_trigger } => {
                        if let Some(t) = trigger
                            && t != active_trigger
                        {
                            self.state = MenuSessionState::StickyOpen { active_trigger: t };
                            MenuSessionAction::SwitchPopover { trigger: t }
                        } else {
                            MenuSessionAction::NoOp
                        }
                    }
                    MenuSessionState::Idle | MenuSessionState::ClosingPress => {
                        MenuSessionAction::NoOp
                    }
                }
            }
            MenuSessionEvent::EnterPopoverContent => {
                if let MenuSessionState::OpeningPress {
                    initial_trigger,
                    entered_popover: false,
                } = self.state
                {
                    self.state = MenuSessionState::OpeningPress {
                        initial_trigger,
                        entered_popover: true,
                    };
                }
                MenuSessionAction::NoOp
            }
            MenuSessionEvent::ReleasePointer {
                on_menubar_trigger,
                in_menubar,
                popover_hit,
            } => {
                if self.active_drag.take().is_some() {
                    return match self.state {
                        MenuSessionState::OpeningPress {
                            initial_trigger, ..
                        } => {
                            self.state = MenuSessionState::StickyOpen {
                                active_trigger: initial_trigger,
                            };
                            MenuSessionAction::SettleSticky {
                                trigger: initial_trigger,
                            }
                        }
                        MenuSessionState::StickyOpen { active_trigger } => {
                            MenuSessionAction::SettleSticky {
                                trigger: active_trigger,
                            }
                        }
                        MenuSessionState::Idle | MenuSessionState::ClosingPress => {
                            self.state = MenuSessionState::Idle;
                            MenuSessionAction::NoOp
                        }
                    };
                }

                match self.state {
                    MenuSessionState::Idle => MenuSessionAction::NoOp,
                    MenuSessionState::ClosingPress => {
                        self.state = MenuSessionState::Idle;
                        MenuSessionAction::NoOp
                    }
                    MenuSessionState::OpeningPress {
                        initial_trigger,
                        entered_popover,
                    } => {
                        if let Some(t) = on_menubar_trigger {
                            self.state = MenuSessionState::StickyOpen { active_trigger: t };
                            MenuSessionAction::SettleSticky { trigger: t }
                        } else if let Some(PopoverReleaseHit::EnabledMenuItem { item_id }) =
                            popover_hit
                        {
                            self.state = MenuSessionState::Idle;
                            MenuSessionAction::ExecuteMenuItem {
                                trigger: initial_trigger,
                                item_id,
                            }
                        } else if matches!(
                            popover_hit,
                            Some(PopoverReleaseHit::DisabledOrStaticArea)
                        ) || (in_menubar && !entered_popover)
                        {
                            self.state = MenuSessionState::StickyOpen {
                                active_trigger: initial_trigger,
                            };
                            MenuSessionAction::SettleSticky {
                                trigger: initial_trigger,
                            }
                        } else {
                            self.state = MenuSessionState::Idle;
                            MenuSessionAction::ClosePopover
                        }
                    }
                    MenuSessionState::StickyOpen { active_trigger } => {
                        if let Some(PopoverReleaseHit::EnabledMenuItem { item_id }) = popover_hit {
                            self.state = MenuSessionState::Idle;
                            MenuSessionAction::ExecuteMenuItem {
                                trigger: active_trigger,
                                item_id,
                            }
                        } else if in_menubar
                            || on_menubar_trigger.is_some()
                            || matches!(popover_hit, Some(PopoverReleaseHit::DisabledOrStaticArea))
                        {
                            MenuSessionAction::SettleSticky {
                                trigger: active_trigger,
                            }
                        } else if matches!(popover_hit, Some(PopoverReleaseHit::OutsideCard)) {
                            self.state = MenuSessionState::Idle;
                            MenuSessionAction::ClosePopover
                        } else {
                            MenuSessionAction::NoOp
                        }
                    }
                }
            }
        }
    }
}


// ---------------------------------------------------------------------------
// iPadOS-Style Bottom Home Indicator Geometry & Pure WM_MOUSEMOVE Wake FSM
// ---------------------------------------------------------------------------

const HOME_INDICATOR_WIN_W_DIP: f32 = 180.0;
const HOME_INDICATOR_WIN_H_DIP: f32 = 20.0;
const HOME_INDICATOR_HIT_W_DIP: f32 = 168.0;
const HOME_INDICATOR_HIT_H_DIP: f32 = 16.0;
const HOME_INDICATOR_VISUAL_W_DIP: f32 = 134.0;
const HOME_INDICATOR_VISUAL_H_DIP: f32 = 5.0;
const HOME_INDICATOR_VISUAL_GAP_DIP: f32 = 7.0;

/// Exact physical pixel geometry for a monitor's bottom Home Indicator host window, `HTCLIENT`
/// pointer trigger strip (`168 x 16 DIP`), visual capsule (`134 x 5 DIP` floating `7 DIP` above
/// bottom), and covered bottom-seam classification.
///
/// Hard invariant: `window_rect_px.bottom <= monitor_rect_px.bottom` and
/// `pill_hit_screen_rect_px.bottom <= monitor_rect_px.bottom` (0 px intrusion into lower monitors).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HomeIndicatorMonitorGeometry {
    pub hmonitor: isize,
    pub monitor_rect_px: ScreenRectPx,
    pub dpi_scale: f32,
    pub window_rect_px: ScreenRectPx,
    pub pill_hit_screen_rect_px: ScreenRectPx,
    /// Local client `(left, top, right, bottom)` inside `window_rect_px` for `set_interactive_client_rect`.
    pub pill_hit_client_rect_px: (i32, i32, i32, i32),
    pub visual_capsule_screen_rect_px: ScreenRectPx,
    pub has_covered_bottom_seam: bool,
}

/// Computes pixel-exact Home Indicator geometry for `desc`, strictly inside `mon.rc_monitor`.
pub fn compute_home_indicator_geometry(
    desc: &DisplayDescriptor,
    topology: &MonitorTopology,
) -> HomeIndicatorMonitorGeometry {
    let (ml, mt, mr, mb) = desc.metrics.monitor_rect_px();
    let monitor_rect_px = ScreenRectPx::new(ml, mt, mr, mb);
    let scale = if desc.metrics.scale.is_finite() && desc.metrics.scale > 0.0 {
        desc.metrics.scale
    } else {
        1.0
    };
    let mon_w = (mr - ml).max(1);
    let mon_h = (mb - mt).max(1);
    let center_x = ml.saturating_add(mon_w / 2);

    let win_w = (HOME_INDICATOR_WIN_W_DIP * scale)
        .round()
        .clamp(1.0, mon_w as f32) as i32;
    let win_h = (HOME_INDICATOR_WIN_H_DIP * scale)
        .round()
        .clamp(1.0, mon_h as f32) as i32;
    let win_left = (center_x.saturating_sub(win_w / 2)).clamp(ml, mr.saturating_sub(win_w));
    let win_top = mb.saturating_sub(win_h).max(mt);
    let window_rect_px = ScreenRectPx::new(win_left, win_top, win_left.saturating_add(win_w), mb);

    let hit_w = (HOME_INDICATOR_HIT_W_DIP * scale)
        .round()
        .clamp(1.0, win_w as f32) as i32;
    let hit_h = (HOME_INDICATOR_HIT_H_DIP * scale)
        .round()
        .clamp(1.0, win_h as f32) as i32;
    let hit_left =
        (center_x.saturating_sub(hit_w / 2)).clamp(win_left, window_rect_px.right - hit_w);
    let hit_top = mb.saturating_sub(hit_h).max(win_top);
    let hit_right = hit_left.saturating_add(hit_w);
    let pill_hit_screen_rect_px = ScreenRectPx::new(hit_left, hit_top, hit_right, mb);
    let pill_hit_client_rect_px = (
        hit_left.saturating_sub(win_left),
        hit_top.saturating_sub(win_top),
        hit_right.saturating_sub(win_left),
        mb.saturating_sub(win_top),
    );

    let vis_w = (HOME_INDICATOR_VISUAL_W_DIP * scale)
        .round()
        .clamp(1.0, hit_w as f32) as i32;
    let vis_h = (HOME_INDICATOR_VISUAL_H_DIP * scale)
        .round()
        .clamp(1.0, hit_h as f32) as i32;
    let vis_gap = (HOME_INDICATOR_VISUAL_GAP_DIP * scale).round().max(0.0) as i32;
    let vis_bottom = mb.saturating_sub(vis_gap).max(hit_top.saturating_add(vis_h));
    let vis_top = vis_bottom.saturating_sub(vis_h).max(win_top);
    let vis_left =
        (center_x.saturating_sub(vis_w / 2)).clamp(hit_left, hit_right.saturating_sub(vis_w));
    let visual_capsule_screen_rect_px = ScreenRectPx::new(
        vis_left,
        vis_top,
        vis_left.saturating_add(vis_w),
        vis_bottom.min(mb),
    );

    let has_covered_bottom_seam = [hit_left, center_x, hit_right.saturating_sub(1)]
        .into_iter()
        .any(|probe_x| topology.is_covered_bottom_seam(desc.hmonitor, probe_x));

    HomeIndicatorMonitorGeometry {
        hmonitor: desc.hmonitor,
        monitor_rect_px,
        dpi_scale: scale,
        window_rect_px,
        pill_hit_screen_rect_px,
        pill_hit_client_rect_px,
        visual_capsule_screen_rect_px,
        has_covered_bottom_seam,
    }
}

/// Input to [`HomeIndicatorWakeMachine::on_mouse_move`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HomeIndicatorMoveInput {
    pub now_ms: u64,
    pub cursor_px: (i32, i32),
    pub monitor_bottom_px: i32,
    pub dpi_scale: f32,
    pub covered_bottom_seam: bool,
    pub left_button_down: bool,
    pub immersive_hidden: bool,
    /// Optional externally measured downward velocity (`DIP/s`, positive downward). When `None`,
    /// the machine derives `vy` from its previous sample inside `1..=250 ms`.
    pub vertical_speed_override_dip_per_sec: Option<f32>,
}

/// Deterministic decision returned by [`HomeIndicatorWakeMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeIndicatorWakeDecision {
    Idle,
    SuppressedLeftDrag,
    SuppressedImmersive,
    PendingRecheck { deadline_ms: u64 },
    CancelledPassThrough,
    WakeNow,
}

/// Pure `WM_MOUSEMOVE` trigger & covered-seam pass-through filter for a monitor Home Indicator.
///
/// - Physical exposed bottom edges wake at **`0 ms`** immediately on first `WM_MOUSEMOVE` inside the
///   `168 x 16 DIP` `HTCLIENT` strip (zero `WM_INPUT` required — works seamlessly in RDP/ToDesk/Parsec).
/// - Covered upper-monitor seams above a lower display wake immediately (`0 ms`) for normal pointer
///   speeds (`vy <= 1100 DIP/s`), and open a brief **`28 ms`** recheck for ultra-fast downward
///   flings (`vy > 1100 DIP/s`), cancelling cleanly if the cursor has crossed below `mon.bottom`.
#[derive(Debug, Clone, Default)]
pub struct HomeIndicatorWakeMachine {
    pending_deadline_ms: Option<u64>,
    last_sample: Option<((i32, i32), u64)>,
}

impl HomeIndicatorWakeMachine {
    pub const fn new() -> Self {
        Self {
            pending_deadline_ms: None,
            last_sample: None,
        }
    }

    #[inline]
    pub const fn pending_deadline_ms(&self) -> Option<u64> {
        self.pending_deadline_ms
    }

    pub fn reset(&mut self) {
        self.pending_deadline_ms = None;
        self.last_sample = None;
    }

    pub fn on_mouse_move(&mut self, input: HomeIndicatorMoveInput) -> HomeIndicatorWakeDecision {
        let computed_vy = match input.vertical_speed_override_dip_per_sec {
            Some(v) if v.is_finite() => v,
            Some(_) => 0.0,
            None => self
                .last_sample
                .map_or(0.0, |(prev_px, prev_ms)| {
                    compute_cursor_velocity_dip_per_sec(
                        prev_px,
                        prev_ms,
                        input.cursor_px,
                        input.now_ms,
                        input.dpi_scale,
                    )
                    .1
                }),
        };
        self.last_sample = Some((input.cursor_px, input.now_ms));

        if input.immersive_hidden {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::SuppressedImmersive;
        }
        if input.left_button_down {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::SuppressedLeftDrag;
        }
        if !input.covered_bottom_seam {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::WakeNow;
        }

        if let Some(deadline_ms) = self.pending_deadline_ms {
            if input.cursor_px.1 >= input.monitor_bottom_px {
                self.pending_deadline_ms = None;
                return HomeIndicatorWakeDecision::CancelledPassThrough;
            }
            if input.now_ms >= deadline_ms {
                self.pending_deadline_ms = None;
                return HomeIndicatorWakeDecision::WakeNow;
            }
            return HomeIndicatorWakeDecision::PendingRecheck { deadline_ms };
        }

        if computed_vy > HOME_INDICATOR_FAST_FLING_VY_DIP_PER_SEC {
            let deadline_ms = input.now_ms.saturating_add(HOME_INDICATOR_SEAM_RECHECK_MS);
            self.pending_deadline_ms = Some(deadline_ms);
            HomeIndicatorWakeDecision::PendingRecheck { deadline_ms }
        } else {
            HomeIndicatorWakeDecision::WakeNow
        }
    }

    pub fn evaluate_recheck(
        &mut self,
        now_ms: u64,
        cursor_px: Option<(i32, i32)>,
        monitor_bottom_px: i32,
        left_button_down: bool,
        immersive_hidden: bool,
    ) -> HomeIndicatorWakeDecision {
        let Some(deadline_ms) = self.pending_deadline_ms else {
            return HomeIndicatorWakeDecision::Idle;
        };
        if immersive_hidden {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::SuppressedImmersive;
        }
        if left_button_down {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::SuppressedLeftDrag;
        }
        if cursor_px.is_some_and(|(_, cy)| cy >= monitor_bottom_px) {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::CancelledPassThrough;
        }
        if now_ms >= deadline_ms {
            self.pending_deadline_ms = None;
            return HomeIndicatorWakeDecision::WakeNow;
        }
        HomeIndicatorWakeDecision::PendingRecheck { deadline_ms }
    }
}

#[cfg(test)]
mod tests;
