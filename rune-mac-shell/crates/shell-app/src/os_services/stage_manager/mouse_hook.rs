//! Seam speed-bump pressure pool pure-Rust model (zero global `WH_MOUSE_LL` OS hooks).
//!
//! Global `WH_MOUSE_LL` hooks stall the entire OS cursor whenever message delivery slows or a
//! multi-monitor UI freezes. Stage Manager now wakes auto-hidden sidebars strictly via the
//! compact `14 × 160 DIP` [`super::overlay_wnd::StageSidebarWindow`] edge wake strip's local
//! `WM_MOUSEMOVE` events with zero system-wide hooks.

use std::sync::Arc;

use shell_ui::SidebarEdge;

use super::bus::{LockFreeShellBus, SeamBarrierSnapshot, SeamBarrierZone};

/// Preserved tag constant for seam unit tests (`0x5354_4147`).
pub const STAGE_SYNTHETIC_MOUSE_TAG: usize = 0x5354_4147;
const SEAM_PRESSURE_BASE_PX: f32 = 56.0;
const SEAM_BLEED_IDLE_MS: u64 = 45;
const SEAM_BLEED_RATE_PX_PER_SEC: f32 = 180.0;
const SEAM_COOLDOWN_MS: u64 = 400;

/// Outcome emitted by [`SeamSpeedBumpState::on_mouse_move`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamHookAction {
    PassThrough,
    PinAtSeam {
        pin_x: i32,
        pin_y: i32,
        start_dwell_mon: Option<usize>,
    },
    BreakThrough,
}

/// Pure-Rust testable pressure pool & hysteresis model for monitor-seam edge resistance.
#[derive(Debug, Default)]
pub struct SeamSpeedBumpState {
    prev_pos: Option<(i32, i32)>,
    prev_move_ms: u64,
    pressure_px: f32,
    active_seam_mon: Option<usize>,
    dwell_armed_mon: Option<usize>,
    cooldown_until_ms: u64,
}

/// Input descriptor passed into [`SeamSpeedBumpState::on_mouse_move`].
#[derive(Clone, Copy, Debug)]
pub struct SeamPointerInput {
    pub x: i32,
    pub y: i32,
    pub lmb_down: bool,
    pub ctrl_or_alt_down: bool,
    pub extra_info: usize,
    pub now_ms: u64,
}

impl SeamSpeedBumpState {
    /// Evaluates one pointer movement against `snapshot`.
    pub fn on_mouse_move(
        &mut self,
        input: SeamPointerInput,
        snapshot: &SeamBarrierSnapshot,
    ) -> SeamHookAction {
        let SeamPointerInput { x, y, lmb_down, ctrl_or_alt_down, extra_info, now_ms } = input;
        let prev = self.prev_pos.replace((x, y));

        if !snapshot.enabled
            || snapshot.is_rdp_session
            || lmb_down
            || ctrl_or_alt_down
            || extra_info == STAGE_SYNTHETIC_MOUSE_TAG
            || snapshot.barriers.is_empty()
        {
            self.reset_pressure();
            return SeamHookAction::PassThrough;
        }

        if now_ms < self.cooldown_until_ms {
            return SeamHookAction::PassThrough;
        }

        let elapsed_ms = now_ms.saturating_sub(self.prev_move_ms);
        self.prev_move_ms = now_ms;
        if elapsed_ms >= SEAM_BLEED_IDLE_MS {
            let bleed_secs = ((elapsed_ms - SEAM_BLEED_IDLE_MS) as f32) / 1000.0;
            self.pressure_px =
                (self.pressure_px - SEAM_BLEED_RATE_PX_PER_SEC * bleed_secs).max(0.0);
        }

        let Some((px, py)) = prev else {
            return SeamHookAction::PassThrough;
        };

        for b in &snapshot.barriers {
            if !point_in_seam_y(b, y) && !point_in_seam_y(b, py) {
                continue;
            }
            let crossing_delta = detect_seam_crossing(b, px, x);
            if crossing_delta <= 0.0 {
                continue;
            }

            if self.active_seam_mon != Some(b.mon_idx) {
                self.active_seam_mon = Some(b.mon_idx);
                self.pressure_px = 0.0;
                self.dwell_armed_mon = None;
            }

            self.pressure_px += crossing_delta;
            let threshold =
                SEAM_PRESSURE_BASE_PX * ((b.dpi_scale_milli as f32) / 1000.0).max(1.0);
            if self.pressure_px > threshold {
                self.reset_pressure();
                self.cooldown_until_ms = now_ms.saturating_add(SEAM_COOLDOWN_MS);
                return SeamHookAction::BreakThrough;
            }

            let start_dwell_mon = if self.dwell_armed_mon != Some(b.mon_idx) {
                self.dwell_armed_mon = Some(b.mon_idx);
                Some(b.mon_idx)
            } else {
                None
            };
            let pin_x = b.seam_x_phys;
            self.prev_pos = Some((pin_x, y));
            return SeamHookAction::PinAtSeam {
                pin_x,
                pin_y: y,
                start_dwell_mon,
            };
        }

        SeamHookAction::PassThrough
    }

    pub fn current_dwell_mon(&self) -> Option<usize> {
        self.dwell_armed_mon
    }

    pub fn clear_dwell(&mut self) {
        self.dwell_armed_mon = None;
    }

    fn reset_pressure(&mut self) {
        self.pressure_px = 0.0;
        self.active_seam_mon = None;
        self.dwell_armed_mon = None;
    }
}

fn point_in_seam_y(b: &SeamBarrierZone, y: i32) -> bool {
    y >= b.seam_top_phys && y <= b.seam_bottom_phys
}

fn detect_seam_crossing(b: &SeamBarrierZone, prev_x: i32, new_x: i32) -> f32 {
    match b.edge {
        SidebarEdge::Left => {
            if prev_x >= b.seam_x_phys && new_x < b.seam_x_phys {
                (b.seam_x_phys - new_x) as f32
            } else {
                0.0
            }
        }
        SidebarEdge::Right => {
            if prev_x <= b.seam_x_phys && new_x > b.seam_x_phys {
                (new_x - b.seam_x_phys) as f32
            } else {
                0.0
            }
        }
    }
}

/// Zero-hook placeholder preserving orchestrator lifecycle compatibility after removing global
/// `WH_MOUSE_LL`. Spawns zero threads and installs zero system hooks.
#[allow(dead_code)]
pub(super) struct MouseSeamHookGuard;

impl MouseSeamHookGuard {
    pub(super) fn start(_bus: Arc<LockFreeShellBus>) -> Self {
        Self
    }

    pub(super) fn sync_requirements(&self, _want_hook: bool, _click_wallpaper: bool) {}
}
