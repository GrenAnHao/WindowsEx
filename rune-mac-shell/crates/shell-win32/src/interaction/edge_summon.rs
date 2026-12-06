use super::edge_seam::{
    CoveredSeamMotion, CoveredSeamRecallConfig, classify_covered_seam_motion_with_config,
};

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
