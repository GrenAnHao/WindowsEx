//! Press-and-Scrub roaming `MagnifyLens` controller and live drag stepper for segmented controls.

use std::sync::atomic::Ordering;
use std::time::Instant;

use rune::{Direction, Drag, Phase, Tx};

use crate::interaction::{
    PointerEndOutcome, PointerPhase, PointerSession, RUBBER_BAND_CONTROL_COEFF,
    RUBBER_BAND_CONTROL_LIMIT, Spring1D, TransientGlassDriver, rubber_band_signed,
};

use super::SegmentedSeparatorTracker;

/// Shared roaming indicator & Press-and-Scrub `MagnifyLens` controller (`interactions.md` §1.4).
///
/// - Clicking another segment smoothly glides the shared `(indicator_x, indicator_w)` springs to
///   the new segment width without resetting velocity.
/// - Pressing and holding on the currently selected segment liquefies it (`active_spring -> 1.0`)
///   into a transparent `MagnifyLens` droplet that scrubs continuously across segments with
///   asymptotic rubber-band damping at both track ends, snapping on release to the segment with
///   greatest horizontal overlap.
#[derive(Clone, Debug)]
pub struct MacSegmentedScrubState {
    pointer: PointerSession,
    indicator_x: Spring1D,
    indicator_w: Spring1D,
    glass: TransientGlassDriver,
    scrubbing: bool,
    grab_offset_x: f32,
    active_segment: Option<usize>,
    hovered_segment: Option<usize>,
}

impl Default for MacSegmentedScrubState {
    fn default() -> Self {
        Self::new(0.0, 0.0)
    }
}

impl MacSegmentedScrubState {
    /// Creates a settled roaming indicator controller initialized at `(x, width)`.
    #[inline]
    pub fn new(initial_x: f32, initial_w: f32) -> Self {
        Self {
            pointer: PointerSession::new(),
            indicator_x: Spring1D::snappy(initial_x),
            indicator_w: Spring1D::snappy(initial_w.max(0.0)),
            glass: TransientGlassDriver::segmented_lens(),
            scrubbing: false,
            grab_offset_x: 0.0,
            active_segment: None,
            hovered_segment: None,
        }
    }

    /// Current horizontal `(x, width)` of the shared roaming indicator in track-local DIPs.
    #[inline]
    pub const fn indicator_rect(&self) -> (f32, f32) {
        (self.indicator_x.value(), self.indicator_w.value())
    }

    /// Current `MagnifyLens` liquefaction presence in `[0.0, 1.0]`.
    #[inline]
    pub fn lens_presence(&self) -> f32 {
        self.glass.presence()
    }

    /// Returns `true` while Press-and-Scrub lensing is actively engaged.
    #[inline]
    pub const fn is_scrubbing(&self) -> bool {
        self.scrubbing
    }

    /// Currently hovered or scrubbed-over segment index (used to hide adjacent separators).
    #[inline]
    pub const fn hovered_segment(&self) -> Option<usize> {
        self.hovered_segment
    }

    /// Current live target segment under the roaming capsule while scrubbing.
    #[inline]
    pub const fn active_segment(&self) -> Option<usize> {
        self.active_segment
    }

    /// Current pointer capture phase.
    #[inline]
    pub const fn pointer_phase(&self) -> PointerPhase {
        self.pointer.phase()
    }

    /// Returns `true` when any position, width, or lens spring still requires frame ticks.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.indicator_x.is_animating()
            || self.indicator_w.is_animating()
            || self.glass.is_animating()
    }

    /// Updates hover state when pointer moves over the control without pressing.
    #[inline]
    pub fn set_hovered_segment(&mut self, index: Option<usize>) {
        self.hovered_segment = index;
    }

    /// Glides the shared indicator cleanly to `seg_rect = (x, width)` while inheriting velocity.
    pub fn glide_to(&mut self, seg_rect: (f32, f32), index: usize, reduce_motion: bool) {
        self.active_segment = Some(index);
        self.indicator_x
            .set_target_with_motion(seg_rect.0, reduce_motion);
        self.indicator_w
            .set_target_with_motion(seg_rect.1.max(0.0), reduce_motion);
    }

    /// Starts pointer capture on `MouseDown(Left)`. When `on_selected_segment == true`, activates
    /// Press-and-Scrub `MagnifyLens` liquefaction immediately (`active_spring -> 1.0`).
    pub fn begin_press(
        &mut self,
        pos: [f32; 2],
        selected: Option<usize>,
        seg_rects: &[(f32, f32)],
        reduce_motion: bool,
    ) {
        self.pointer.begin(pos);
        let hit_idx = Self::segment_at_x(pos[0], seg_rects);
        self.hovered_segment = hit_idx;
        let on_selected = selected.is_some() && hit_idx == selected;
        if let Some(sel) = selected
            && sel < seg_rects.len()
        {
            let (sx, sw) = seg_rects[sel];
            if self.indicator_w.value() <= 0.0 {
                self.indicator_x.snap(sx);
                self.indicator_w.snap(sw);
            }
            if on_selected {
                self.scrubbing = true;
                self.active_segment = Some(sel);
                self.grab_offset_x = pos[0] - (sx + sw * 0.5);
                self.glass.set_active(true, reduce_motion);
                let u = if sw > 1e-3 {
                    ((pos[0] - sx) / sw).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                self.glass.set_pointer_uv([u, 0.5]);
            }
        }
    }

    /// Updates pointer motion: tracks Press-and-Scrub roaming lens with asymptotic rubber-band
    /// overscroll at both track edges, or updates hovered segment.
    pub fn update_pointer(
        &mut self,
        pos: [f32; 2],
        inside_track: bool,
        seg_rects: &[(f32, f32)],
        reduce_motion: bool,
    ) -> PointerPhase {
        let phase = self.pointer.update(pos, inside_track);
        if seg_rects.is_empty() {
            return phase;
        }
        if self.scrubbing {
            let first = seg_rects[0];
            let last = seg_rects[seg_rects.len() - 1];
            let track_min = first.0;
            let track_max = last.0 + last.1;
            let track_span = (track_max - track_min).max(1.0);
            let pill_w = self.indicator_w.target().max(first.1);
            let min_x = track_min;
            let max_x = (track_max - pill_w).max(min_x);
            let raw_x = pos[0] - self.grab_offset_x - pill_w * 0.5;
            let limit_px = track_span * RUBBER_BAND_CONTROL_LIMIT;
            let damped_x =
                rubber_band_signed(raw_x, min_x, max_x, limit_px, RUBBER_BAND_CONTROL_COEFF);
            self.indicator_x
                .set_target_with_motion(damped_x, reduce_motion);

            let best = Self::segment_with_max_overlap(damped_x, pill_w, seg_rects);
            self.active_segment = best;
            self.hovered_segment = best;
            if let Some(idx) = best {
                self.indicator_w
                    .set_target_with_motion(seg_rects[idx].1, reduce_motion);
            }
            let vx = self.pointer.velocity_px_per_sec()[0];
            self.glass.set_drag_velocity(vx, reduce_motion);
            let u = ((pos[0] - track_min) / track_span).clamp(0.0, 1.0);
            self.glass.set_pointer_uv([u, 0.5]);
        } else {
            self.hovered_segment = if inside_track {
                Self::segment_at_x(pos[0], seg_rects)
            } else {
                None
            };
        }
        phase
    }

    /// Finishes pointer capture on `MouseUp`, returning the committed segment index (if any) and
    /// snapping the roaming indicator cleanly onto the winning segment while collapsing the lens.
    pub fn end_press(
        &mut self,
        pos: [f32; 2],
        inside_track: bool,
        seg_rects: &[(f32, f32)],
        reduce_motion: bool,
    ) -> (PointerEndOutcome, Option<usize>) {
        let was_scrubbing = self.scrubbing;
        let outcome = self.pointer.end(pos, inside_track);
        self.scrubbing = false;
        self.glass.set_active(false, reduce_motion);

        if seg_rects.is_empty() {
            return (outcome, None);
        }

        let chosen = if was_scrubbing {
            let (ix, iw) = self.indicator_rect();
            Self::segment_with_max_overlap(ix, iw, seg_rects)
                .or_else(|| Self::segment_at_x(pos[0], seg_rects))
        } else if matches!(outcome, PointerEndOutcome::Clicked) {
            Self::segment_at_x(pos[0], seg_rects)
        } else {
            None
        };

        if let Some(idx) = chosen {
            let vel_x = self.pointer.velocity_px_per_sec()[0] * 0.15;
            if !reduce_motion {
                self.indicator_x.set_velocity(vel_x);
            }
            self.glide_to(seg_rects[idx], idx, reduce_motion);
        }
        (outcome, chosen)
    }

    /// Cancels an active capture session (e.g. `Escape` or `WindowLostFocus`).
    pub fn cancel(&mut self, reduce_motion: bool) -> PointerEndOutcome {
        self.scrubbing = false;
        self.glass.set_active(false, reduce_motion);
        self.pointer.cancel()
    }

    /// Advances indicator position, width, and `MagnifyLens` springs by `dt` seconds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) {
        self.indicator_x.step_with_motion(dt, reduce_motion);
        self.indicator_w.step_with_motion(dt, reduce_motion);
        self.glass.step(dt, reduce_motion);
    }

    /// Finds the segment index containing `x` (clamping to edges when inside track bounds).
    pub fn segment_at_x(x: f32, seg_rects: &[(f32, f32)]) -> Option<usize> {
        for (i, &(sx, sw)) in seg_rects.iter().enumerate() {
            if x >= sx && x <= sx + sw {
                return Some(i);
            }
        }
        None
    }

    /// Finds the segment index with the largest horizontal overlap against `[pill_x, pill_x + pill_w]`.
    pub fn segment_with_max_overlap(
        pill_x: f32,
        pill_w: f32,
        seg_rects: &[(f32, f32)],
    ) -> Option<usize> {
        let p0 = pill_x;
        let p1 = pill_x + pill_w.max(0.0);
        let mut best_idx = None;
        let mut best_overlap = -1.0_f32;
        for (i, &(sx, sw)) in seg_rects.iter().enumerate() {
            let overlap = (p1.min(sx + sw) - p0.max(sx)).max(0.0);
            if overlap > best_overlap {
                best_overlap = overlap;
                best_idx = Some(i);
            }
        }
        if best_overlap > 0.0 {
            best_idx
        } else if seg_rects.is_empty() {
            None
        } else {
            let center = p0 + pill_w * 0.5;
            if center < seg_rects[0].0 {
                Some(0)
            } else {
                Some(seg_rects.len() - 1)
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct SegScrubEnv {
    pub(super) seg_count: usize,
    pub(super) use_proportional: bool,
    pub(super) sel_idx: usize,
    pub(super) track_h: f32,
    pub(super) reduce_motion: bool,
    pub(super) velocity_stretch: f32,
    pub(super) lens_expand_scale: f32,
    pub(super) rubber_limit: f32,
    pub(super) rubber_coeff: f32,
    pub(super) total_width_hint: f32,
}

pub(super) fn step_segmented_scrub_live(
    tracker: &SegmentedSeparatorTracker,
    env: SegScrubEnv,
    d: &mut Drag,
    tx: &mut Tx,
) -> Option<usize> {
    let rects = tracker.resolved_rects(env.seg_count, env.use_proportional, env.total_width_hint);
    let (sel_x, sel_w) = rects
        .get(env.sel_idx)
        .copied()
        .unwrap_or((0.0, 48.0));
    let rtl = d.direction() == Direction::Rtl;
    let local_seg_x = if rtl { d.w - d.x } else { d.x };
    let local_seg_start = if rtl { d.w - d.start_x } else { d.start_x };
    let track_x = sel_x + local_seg_x;
    let grab_off = (sel_x + local_seg_start) - (sel_x + sel_w * 0.5);

    let exp_mul = (env.lens_expand_scale / 1.55).clamp(0.82, 1.32);
    let pad_w = 8.0 * exp_mul;
    let base_lw = sel_w + pad_w;
    let base_lh = env.track_h + 6.0 * exp_mul;

    let first = rects.first().copied().unwrap_or((sel_x, sel_w));
    let last = rects.last().copied().unwrap_or((sel_x, sel_w));
    let track_min = first.0;
    let track_max = last.0 + last.1;
    let track_span = (track_max - track_min).max(1.0);
    let min_cx = track_min + sel_w * 0.5;
    let max_cx = (track_max - sel_w * 0.5).max(min_cx);

    match d.phase {
        Phase::Down => {
            tracker.scrub_active.store(true, Ordering::Relaxed);
            if let Ok(mut slot) = tracker.last_drag.lock() {
                *slot = Some((Instant::now(), track_x));
            }
            let cx = sel_x + sel_w * 0.5;
            let rect = [cx - base_lw * 0.5, (env.track_h - base_lh) * 0.5, base_lw, base_lh];
            if env.reduce_motion {
                tracker.scrub_lens_rect.snap(rect);
                tracker.scrub_lens_opacity.snap(1.0);
            } else {
                tracker.scrub_lens_rect.set(rect);
                tracker.scrub_lens_opacity.set(1.0);
            }
            tx.live_only();
            None
        }
        Phase::Move => {
            let now = Instant::now();
            let vx = if let Ok(mut slot) = tracker.last_drag.lock() {
                let vel = if let Some((prev_t, prev_x)) = *slot {
                    let dt = now.saturating_duration_since(prev_t).as_secs_f32().max(0.004);
                    ((track_x - prev_x) / dt).clamp(-2400.0, 2400.0)
                } else {
                    0.0
                };
                *slot = Some((now, track_x));
                vel
            } else {
                0.0
            };

            let raw_cx = track_x - grab_off;
            let damped_cx = if env.reduce_motion {
                raw_cx.clamp(min_cx, max_cx)
            } else {
                rubber_band_signed(
                    raw_cx,
                    min_cx,
                    max_cx,
                    track_span * env.rubber_limit,
                    env.rubber_coeff,
                )
            };
            let (sx, sy) = if env.reduce_motion {
                (1.0, 1.0)
            } else {
                let overscroll = (raw_cx - raw_cx.clamp(min_cx, max_cx)).abs() / track_span;
                let vel_gain = (env.velocity_stretch / 0.14).clamp(0.0, 3.0);
                let stretch = (vx.abs() * 0.00010 * vel_gain + overscroll * 0.36).clamp(0.0, 0.22);
                let sx = 1.0 + stretch;
                (sx, 1.0 / sx.sqrt())
            };

            let best = MacSegmentedScrubState::segment_with_max_overlap(
                damped_cx - sel_w * 0.5,
                sel_w,
                &rects,
            );
            let target_w = best
                .and_then(|idx| rects.get(idx).map(|r| r.1))
                .unwrap_or(sel_w);
            let lw = (target_w + pad_w) * sx;
            let lh = base_lh * sy;
            let rect = [damped_cx - lw * 0.5, (env.track_h - lh) * 0.5, lw, lh];
            if env.reduce_motion {
                tracker.scrub_lens_rect.snap(rect);
            } else {
                tracker.scrub_lens_rect.set(rect);
            }
            if let Some(b_idx) = best {
                tracker.set_hover(b_idx, true, Some(env.sel_idx), best, env.reduce_motion);
            }
            tx.live_only();
            None
        }
        Phase::Up => {
            tracker.scrub_active.store(false, Ordering::Relaxed);
            if let Ok(mut slot) = tracker.last_drag.lock() {
                *slot = None;
            }
            let moved = (d.x - d.start_x).hypot(d.y - d.start_y);
            let chosen = if d.cancelled() || moved < 3.0 {
                None
            } else {
                let raw_cx = track_x - grab_off;
                let clamped_cx = raw_cx.clamp(min_cx, max_cx);
                MacSegmentedScrubState::segment_with_max_overlap(
                    clamped_cx - sel_w * 0.5,
                    sel_w,
                    &rects,
                )
            };
            let rest_idx = chosen.unwrap_or(env.sel_idx);
            let (rx, rw) = rects.get(rest_idx).copied().unwrap_or((sel_x, sel_w));
            let rest_w = rw + pad_w * 0.5;
            let rest_h = env.track_h;
            let rest_rect = [
                rx + (rw - rest_w) * 0.5,
                (env.track_h - rest_h) * 0.5,
                rest_w,
                rest_h,
            ];
            if env.reduce_motion {
                tracker.scrub_lens_rect.snap(rest_rect);
                tracker.scrub_lens_opacity.snap(0.0);
            } else {
                tracker.scrub_lens_rect.set(rest_rect);
                tracker.scrub_lens_opacity.set(0.0);
            }
            if let Some(next_idx) = chosen.filter(|&idx| idx != env.sel_idx) {
                Some(next_idx)
            } else {
                tx.live_only();
                None
            }
        }
    }
}
