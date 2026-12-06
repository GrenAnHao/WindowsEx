use crate::dpi::DisplayDescriptor;
use crate::monitor_topology::MonitorTopology;
use crate::window_tracker::ScreenRectPx;

use super::edge_seam::{
    HOME_INDICATOR_FAST_FLING_VY_DIP_PER_SEC, HOME_INDICATOR_SEAM_RECHECK_MS,
    compute_cursor_velocity_dip_per_sec,
};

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
            None => self.last_sample.map_or(0.0, |(prev_px, prev_ms)| {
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
