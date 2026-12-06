use crate::dock::{DOCK_ATTENTION_BOUNCE_HOPS, DOCK_ATTENTION_BOUNCE_PEAK_DIP};
use crate::motion_config::{BouncePolicy, should_trigger_informational_bounce};

use super::super::dock::{BounceState, DockState};

impl DockState {
    /// Starts an analytic continuous launch bounce on item `index` (used when clicking a closed
    /// Dock app), jumping cleanly until `stop_bounce(index)` or the `6.0s` cap. Suppressed when
    /// `reduce_motion` is `true`.
    pub fn trigger_launch_bounce(&mut self, index: usize) {
        if self.reduce_motion || self.is_slot_leaving(index) {
            return;
        }
        self.sync_slot_count();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: 6.0,
                hop_period_secs: 0.72,
                active_hop_secs: 0.72,
                peak_dip: 20.0,
                decay: false,
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Triggers an informational Dock attention bounce (`official.dock_bounce_informational_ms`,
    /// default `1000ms`), skipping if `is_foreground_app` or `reduce_motion` is true.
    pub fn trigger_informational_bounce(&mut self, index: usize, is_foreground_app: bool) {
        if self.reduce_motion
            || self.is_slot_leaving(index)
            || !should_trigger_informational_bounce(is_foreground_app)
        {
            return;
        }
        self.sync_slot_count();
        let dur_secs =
            f64::from(self.motion_config.official.dock_bounce_informational_ms.max(100)) / 1000.0;
        let hop_period = (dur_secs * 0.5).max(0.25);
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: dur_secs,
                hop_period_secs: hop_period,
                active_hop_secs: hop_period,
                peak_dip: 18.0,
                decay: true,
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
        }
        self.sync_animation_active();
    }

    /// Triggers a critical Dock attention bounce according to `official.dock_bounce_critical`.
    pub fn trigger_critical_bounce(&mut self, index: usize) {
        if self.reduce_motion || self.is_slot_leaving(index) {
            return;
        }
        let dur_secs = match self.motion_config.official.dock_bounce_critical {
            BouncePolicy::None => return,
            BouncePolicy::Informational => {
                f64::from(self.motion_config.official.dock_bounce_informational_ms.max(100)) / 1000.0
            }
            BouncePolicy::ContinuousUntilActivated => f64::INFINITY,
        };
        self.sync_slot_count();
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration: dur_secs,
                hop_period_secs: 0.72,
                active_hop_secs: 0.72,
                peak_dip: 18.0,
                decay: dur_secs.is_finite(),
                sine_wave: false,
                peek_above_hidden_dock: false,
            });
        }
        self.sync_animation_active();
    }

    /// Starts a 5-hop macOS-style attention bounce (`580 ms` gravity-sine hop + `550 ms` pause,
    /// 5 hops -> finishes cleanly with 0 idle wakeups). When Dock is hidden off-screen, ONLY this
    /// single icon hops above the bottom screen edge while the pill and running dot remain hidden.
    ///
    /// Suppressed (returns `false`) when `reduce_motion` is enabled, when `index` is out of range
    /// or leaving, or when the target app is already active foreground (`items[index].is_active`).
    pub fn start_attention_bounce(&mut self, index: usize) -> bool {
        if self.reduce_motion
            || index >= self.items.len()
            || self.is_slot_leaving(index)
            || self.items[index].is_active
        {
            return false;
        }
        self.sync_slot_count();
        let active_hop_secs =
            (f64::from(self.motion_config.measured.dock_attention_hop_ms) / 1000.0).clamp(0.25, 1.0);
        let cycle_secs = active_hop_secs + 0.55;
        let total_duration =
            f64::from(DOCK_ATTENTION_BOUNCE_HOPS.saturating_sub(1)) * cycle_secs + active_hop_secs;
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = Some(BounceState {
                started_at: None,
                total_duration,
                hop_period_secs: cycle_secs,
                active_hop_secs,
                peak_dip: DOCK_ATTENTION_BOUNCE_PEAK_DIP,
                decay: false,
                sine_wave: true,
                peek_above_hidden_dock: true,
            });
            let _ = self.refresh_live_transforms();
            self.sync_animation_active();
            true
        } else {
            false
        }
    }

    /// Convenience wrapper resolving `app_id` among live Dock slots and invoking
    /// [`start_attention_bounce`](Self::start_attention_bounce).
    pub fn start_attention_bounce_for_app(&mut self, app_id: &str) -> bool {
        let Some(idx) = self.find_live_app_index(app_id) else {
            return false;
        };
        self.start_attention_bounce(idx)
    }

    /// Cleanly finishes an active bounce on slot `index` at the end of its current hop (without
    /// snapping mid-air) or stops immediately if currently in the rest pause between hops.
    pub fn finish_bounce_after_current_hop(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index)
            && let Some(b) = slot.bounce_phase
        {
            slot.bounce_phase = trim_bounce_to_end_of_current_hop(b, self.clock_now);
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Convenience wrapper finishing any active bounce for `app_id` at the end of its current hop.
    pub fn finish_bounce_after_current_hop_for_app(&mut self, app_id: &str) {
        if let Some(idx) = self.find_live_app_index(app_id) {
            self.finish_bounce_after_current_hop(idx);
        }
    }

    /// Stops any active bounce animation on slot `index` (e.g., when a critical-alert app activates).
    pub fn stop_bounce(&mut self, index: usize) {
        if let Some(slot) = self.slots.get_mut(index) {
            slot.bounce_phase = None;
            let _ = self.refresh_live_transforms();
        }
        self.sync_animation_active();
    }

    /// Returns whether any item currently has an active launch bounce animation.
    pub fn has_active_bounce(&self) -> bool {
        self.slots.iter().any(|s| s.bounce_phase.is_some())
    }
}

pub(in crate::state) fn trim_bounce_to_end_of_current_hop(
    mut b: BounceState,
    now: f64,
) -> Option<BounceState> {
    let start = b.started_at?;
    let elapsed = (now - start).max(0.0);
    if elapsed >= b.total_duration {
        return None;
    }
    let cycle = b.hop_period_secs.max(0.1);
    let active_hop = b.active_hop_secs.clamp(0.05, cycle);
    let hop_idx = (elapsed / cycle).floor();
    let in_cycle = elapsed - hop_idx * cycle;
    if in_cycle >= active_hop {
        return None;
    }
    b.total_duration = b.total_duration.min(hop_idx * cycle + active_hop);
    Some(b)
}
