//! macOS 27.0.2 `MacSlider` (`Continuous`, `Ticked`, `CenterBiased`, `CenterBiased + Ticked`)
//! and circular `MacDial` (`Dial (Circular Slider) 121:12063`).
//!
//! Enforces `track-2-glass-controls.md` & `interactions.md` §1.3:
//! - Orthogonal `center_biased: bool` + `ticks: Option<usize>` (supporting all 4 official columns
//!   including `Center-biased + Ticked` and Mini `8×16` / Small `10×18` vertical ticked knobs).
//! - Exact track heights `[4.0, 4.0, 4.0, 6.0, 6.0]`, unfilled track deepening to `0.19` on press,
//!   on-track `Midline 2×4 r=0` (`4352:16468`), sub-track `Tick - Center 2×4 r=10`, single-end
//!   square-anchor `r = MIXED` center-biased fill, and real 3-layer WGSL `apply_magnify_lens`
//!   (`hollow_shadow = true`) with zero track clipping.
//! - Grab-offset zero-jump vs `0.22s` track spring fly-in, `±3.5px` magnetic detents, `Option/Alt`
//!   `0.25x` fine-scrub disabling detents, and rubber-band visual overshoot.
//! - `MacDial`: official `16/20/24/28/36 DIP` diameters (`GLOBAL_HEIGHT`), zero fabricated internal
//!   ticks, shadowless Over-Glass `OVERLAY + LINEAR_BURN/DODGE`, constant `2.0 DIP` continuously
//!   rotated radial indicator pip, and vertical `150px` linear drag (`Shift` `0.2x`, `-135°..+135°`
//!   hard stops with `±6°` rubber-band).

use std::cell::RefCell;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::{
    Color, Direction, Drag, El, Live, Phase, Shadow, Spring, Tx, WheelEvent, col, el, text,
};

use crate::controls::toggle::kit_knob_idle_fill;
use crate::interaction::{
    PointerSession, RUBBER_BAND_CONTROL_COEFF, RUBBER_BAND_CONTROL_LIMIT, Spring1D,
    TransientGlassDriver, rubber_band, rubber_band_signed,
};
use crate::materials::{
    apply_focus_ring_state, apply_magnify_lens_for_component, apply_vibrant_blend,
};
use crate::motion::{MacMotion, SPRING_SLIDER_MAGNIFY};
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, over_color, srgb_rgba};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, DIAL_KNOB_HEIGHT, DIAL_KNOB_INSET, GLOBAL_HEIGHT,
    SliderSizeMetrics,
};
use crate::tokens::typography::{MacTextStyleExt, MacTypography};

use super::{effective_state, read_ref, resolved_theme, write_ref};

/// Magnetic detent capture half-width in DIPs (`interactions.md` §1.3).
pub const SLIDER_DETENT_RADIUS_PX: f32 = 3.5;

/// `Option / Alt` fine-scrub sensitivity multiplier (`interactions.md` §1.3).
pub const SLIDER_FINE_SCRUB_SCALE: f32 = 0.25;

/// Track-click fly-in spring duration (`0.22s`, `interactions.md` §1.3).
pub const SLIDER_TRACK_FLY_SPRING: Spring = Spring::new(0.22, 0.0);

/// Constant official radial indicator pip width on [`MacDial`] (`121:12063`).
pub const DIAL_PIP_WIDTH_DIP: f32 = 2.0;

/// Full-range vertical drag distance (px) for [`MacDial`] (`interactions.md` §1.3).
pub const DIAL_DRAG_RANGE_PX: f32 = 150.0;

/// `Shift` fine-scrub multiplier for [`MacDial`] (`interactions.md` §1.3).
pub const DIAL_FINE_SCRUB_SCALE: f32 = 0.20;

/// Hard minimum stop angle (degrees from 12 o'clock) for non-wrapping [`MacDial`].
pub const DIAL_MIN_ANGLE_DEG: f32 = -135.0;

/// Hard maximum stop angle (degrees from 12 o'clock) for non-wrapping [`MacDial`].
pub const DIAL_MAX_ANGLE_DEG: f32 = 135.0;

/// Maximum rubber-band visual angle overshoot (degrees) past dial hard stops (`interactions.md` §1.3).
pub const DIAL_RUBBER_BAND_MAX_DEG: f32 = 6.0;

const MAX_CACHED_SLIDER_TRACKERS: usize = 256;

/// Slider track/tick behavior mode (preserving compatibility with existing callers while exposing
/// column 4 `CenterBiasedTicked` alongside orthogonal `.center_biased()` / `.ticks()` builders).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SliderMode {
    #[default]
    Continuous,
    Ticked {
        count: usize,
    },
    CenterBiased,
    CenterBiasedTicked {
        count: usize,
    },
}

impl SliderMode {
    #[inline]
    pub const fn is_center_biased(self) -> bool {
        matches!(self, Self::CenterBiased | Self::CenterBiasedTicked { .. })
    }

    #[inline]
    pub const fn tick_count(self) -> Option<usize> {
        match self {
            Self::Ticked { count } | Self::CenterBiasedTicked { count } => Some(count),
            Self::Continuous | Self::CenterBiased => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct SliderBinding {
    value: f32,
    min: f32,
    max: f32,
    explicit_step: Option<f64>,
    kbd_step: f64,
    knob_w: f32,
    center_biased: bool,
    ticks: Option<usize>,
}

impl SliderBinding {
    fn new(
        value: f32,
        range: RangeInclusive<f32>,
        step: f32,
        center_biased: bool,
        ticks: Option<usize>,
        knob_w: f32,
    ) -> Self {
        let (raw_min, raw_max) = (*range.start(), *range.end());
        let (min, max) = if !raw_min.is_finite() || !raw_max.is_finite() {
            (0.0, 1.0)
        } else if raw_min <= raw_max {
            (raw_min, raw_max)
        } else {
            (raw_min, raw_min)
        };
        let span = f64::from(max) - f64::from(min);
        let current = if value.is_nan() {
            min
        } else {
            value.clamp(min, max)
        };
        let explicit_step = if step > 0.0 && step.is_finite() {
            Some(f64::from(step))
        } else {
            None
        };
        let kbd_step = explicit_step.unwrap_or_else(|| {
            if let Some(count) = ticks {
                let n = count.clamp(2, 51);
                if span > 0.0 {
                    span / (n - 1) as f64
                } else {
                    0.0
                }
            } else if span > 0.0 {
                span / 20.0
            } else {
                0.0
            }
        });
        Self {
            value: current,
            min,
            max,
            explicit_step,
            kbd_step,
            knob_w,
            center_biased,
            ticks,
        }
    }

    fn min64(self) -> f64 {
        f64::from(self.min)
    }

    fn max64(self) -> f64 {
        f64::from(self.max)
    }

    fn span64(self) -> f64 {
        self.max64() - self.min64()
    }

    fn frac(self, v: f32) -> f32 {
        let span = self.span64();
        if span > 0.0 && span.is_finite() && !v.is_nan() {
            ((f64::from(v) - self.min64()) / span).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    fn snap(self, target: f64, allow_step_snap: bool) -> f32 {
        let (min64, max64) = (self.min64(), self.max64());
        let clamped = target.clamp(min64, max64);
        let snapped = if allow_step_snap {
            match self.explicit_step {
                Some(step) if step > 0.0 => {
                    let n = ((clamped - min64) / step).round();
                    (min64 + n * step).clamp(min64, max64)
                }
                _ => clamped,
            }
        } else {
            clamped
        };
        (snapped as f32).clamp(self.min, self.max)
    }

    fn value_for_frac(self, frac: f32, allow_step_snap: bool) -> f32 {
        let f = f64::from(frac.clamp(0.0, 1.0));
        self.snap(self.min64() + f * self.span64(), allow_step_snap)
    }

    fn step_by(self, current: f32, delta: i32) -> f32 {
        if self.span64() <= 0.0 || self.kbd_step <= 0.0 {
            return self.min;
        }
        let target = f64::from(current) + f64::from(delta) * self.kbd_step;
        if let Some(count) = self.ticks
            && self.explicit_step.is_none()
        {
            let n = count.clamp(2, 51);
            let tick_step = self.span64() / (n - 1) as f64;
            let idx = ((target - self.min64()) / tick_step).round();
            return ((self.min64() + idx * tick_step).clamp(self.min64(), self.max64()) as f32)
                .clamp(self.min, self.max);
        }
        self.snap(target, true)
    }

    fn value_from_a11y(self, current: f32, target: f64) -> f32 {
        if !target.is_finite() {
            return current;
        }
        self.snap(target, true)
    }
}

/// Applies `±3.5px` soft magnetic detents (`interactions.md` §1.3) for tick marks and/or center
/// zero anchor (`0.5`), returning the adjusted normalized fraction in `[0.0, 1.0]`.
///
/// Disabled completely when `fine_scrub == true` (`Option / Alt` held).
pub fn apply_slider_magnetic_detent(
    raw_frac: f32,
    travel_px: f32,
    center_biased: bool,
    ticks: Option<usize>,
    fine_scrub: bool,
) -> f32 {
    let clamped = raw_frac.clamp(0.0, 1.0);
    if fine_scrub || !travel_px.is_finite() || travel_px <= 1.0 {
        return clamped;
    }

    let radius_frac = (SLIDER_DETENT_RADIUS_PX / travel_px).clamp(0.0, 0.25);
    let mut best_target: Option<(f32, f32)> = None;

    let mut consider = |detent: f32| {
        let dist = (clamped - detent).abs();
        if dist <= radius_frac {
            match best_target {
                Some((best_dist, _)) if best_dist <= dist => {}
                _ => best_target = Some((dist, detent)),
            }
        }
    };

    if center_biased {
        consider(0.5);
    }
    if let Some(count) = ticks {
        let n = count.clamp(2, 51);
        for i in 0..n {
            consider(i as f32 / (n - 1) as f32);
        }
    }

    if let Some((dist, detent)) = best_target {
        // Soft potential well: lock tightly within the inner 60% of the well and ease smoothly out
        // across the outer 40% so exiting a detent never exhibits a jarring jump.
        let inner = radius_frac * 0.60;
        if dist <= inner {
            return detent;
        }
        let u = ((dist - inner) / (radius_frac - inner).max(1e-5)).clamp(0.0, 1.0);
        let smooth = u * u * (3.0 - 2.0 * u);
        return detent + (clamped - detent) * smooth;
    }
    clamped
}

// ---------------------------------------------------------------------------
// Continuous Slider Interaction Controller (`interactions.md` §1.3)
// ---------------------------------------------------------------------------

/// Stateful macOS 27 continuous physics controller for [`MacSlider`] (`interactions.md` §1.3):
/// - Grab-offset zero-jump on knob hit vs `0.22s` spring fly-in on track click.
/// - `±3.5px` magnetic detents (ticks + center-biased midpoint).
/// - `Option / Alt` `0.25x` fine-scrub disabling all detents.
/// - Rubber-band visual overshoot outside `[0.0, 1.0]` while keeping logical value clamped.
/// - `TransientGlassDriver::slider_lens()` (`Convex Squircle`, `frost_mix -> 0.0`).
#[derive(Clone, Debug)]
pub struct MacSliderInteraction {
    pub session: PointerSession,
    pub visual_frac: Spring1D,
    pub glass: TransientGlassDriver,
    grab_offset_x: f32,
    hit_knob: bool,
    last_pointer_x: f32,
    fine_anchor_px: Option<f32>,
    fine_anchor_frac: f32,
    last_logical_frac: f32,
    pre_drag_frac: f32,
    travel_px: f32,
    knob_w: f32,
    center_biased: bool,
    ticks: Option<usize>,
}

impl MacSliderInteraction {
    /// Creates a settled slider interaction controller initialized at `frac ∈ [0.0, 1.0]`.
    pub fn new(initial_frac: f32, center_biased: bool, ticks: Option<usize>) -> Self {
        let f = initial_frac.clamp(0.0, 1.0);
        Self {
            session: PointerSession::new(),
            visual_frac: Spring1D::from_apple(f, 0.22, 1.0),
            glass: TransientGlassDriver::slider_lens(),
            grab_offset_x: 0.0,
            hit_knob: false,
            last_pointer_x: 0.0,
            fine_anchor_px: None,
            fine_anchor_frac: f,
            last_logical_frac: f,
            pre_drag_frac: f,
            travel_px: 160.0,
            knob_w: 20.0,
            center_biased,
            ticks,
        }
    }

    /// Starts a pointer press at logical `x` inside `[0, track_width]`.
    /// Returns `(jumped_to_frac, hit_knob)`: `Some(new_frac)` when clicking empty track (fly-in),
    /// or `None` when grabbing the knob (zero-jump).
    #[allow(clippy::too_many_arguments)]
    pub fn pointer_down(
        &mut self,
        logical_x: f32,
        y: f32,
        track_width: f32,
        knob_w: f32,
        current_frac: f32,
        fine_scrub: bool,
        reduce_motion: bool,
    ) -> (Option<f32>, bool) {
        let f = current_frac.clamp(0.0, 1.0);
        self.knob_w = knob_w.max(4.0);
        self.travel_px = (track_width - self.knob_w).max(1.0);
        self.pre_drag_frac = f;
        self.last_logical_frac = f;
        self.last_pointer_x = logical_x;
        self.fine_anchor_px = None;
        self.session.begin([logical_x, y]);
        self.glass.set_active(true, reduce_motion);

        let knob_center = self.knob_w * 0.5 + f * self.travel_px;
        let offset = logical_x - knob_center;
        if offset.abs() <= self.knob_w * 0.5 + 2.0 {
            self.hit_knob = true;
            self.grab_offset_x = offset;
            self.visual_frac.snap(f);
            (None, true)
        } else {
            self.hit_knob = false;
            self.grab_offset_x = 0.0;
            let raw = ((logical_x - self.knob_w * 0.5) / self.travel_px).clamp(0.0, 1.0);
            let snapped = apply_slider_magnetic_detent(
                raw,
                self.travel_px,
                self.center_biased,
                self.ticks,
                fine_scrub,
            );
            self.last_logical_frac = snapped;
            // Track click triggers 0.22s spring fly-in (`interactions.md` §1.3).
            self.visual_frac
                .set_target_with_motion(snapped, reduce_motion);
            (Some(snapped), false)
        }
    }

    /// Updates continuous drag at logical `x`, returning `(logical_frac, visual_overshoot_frac)`.
    pub fn pointer_move(
        &mut self,
        logical_x: f32,
        y: f32,
        fine_scrub: bool,
        reduce_motion: bool,
    ) -> (f32, f32) {
        self.session.update([logical_x, y], true);
        let raw_unclamped = if fine_scrub {
            let anchor_x = *self.fine_anchor_px.get_or_insert_with(|| {
                self.fine_anchor_frac = self.last_logical_frac;
                self.last_pointer_x
            });
            self.fine_anchor_frac
                + ((logical_x - anchor_x) * SLIDER_FINE_SCRUB_SCALE) / self.travel_px
        } else {
            self.fine_anchor_px = None;
            ((logical_x - self.grab_offset_x) - self.knob_w * 0.5) / self.travel_px
        };
        self.last_pointer_x = logical_x;

        let logical = if (0.0..=1.0).contains(&raw_unclamped) {
            apply_slider_magnetic_detent(
                raw_unclamped,
                self.travel_px,
                self.center_biased,
                self.ticks,
                fine_scrub,
            )
        } else {
            raw_unclamped.clamp(0.0, 1.0)
        };
        let visual = if reduce_motion {
            logical
        } else {
            rubber_band_signed(
                raw_unclamped,
                0.0,
                1.0,
                RUBBER_BAND_CONTROL_LIMIT,
                RUBBER_BAND_CONTROL_COEFF,
            )
        };
        self.last_logical_frac = logical;
        self.visual_frac.snap(visual);
        self.glass
            .set_drag_velocity(self.session.velocity_px_per_sec()[0], reduce_motion);
        (logical, visual)
    }

    /// Completes drag or reverts to `pre_drag_frac` on cancel, returning final logical fraction.
    pub fn pointer_up(&mut self, cancelled: bool, reduce_motion: bool) -> f32 {
        if cancelled {
            self.session.cancel();
            self.last_logical_frac = self.pre_drag_frac;
        } else {
            let pos = self.session.current_pos();
            self.session.end(pos, true);
        }
        self.fine_anchor_px = None;
        self.glass.set_active(false, reduce_motion);
        self.glass.set_drag_velocity(0.0, reduce_motion);
        self.visual_frac
            .set_target_with_motion(self.last_logical_frac, reduce_motion);
        self.last_logical_frac
    }

    /// Steps internal fly-in & `MagnifyLens` springs by `dt` seconds.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> (f32, f32) {
        let vf = self.visual_frac.step_with_motion(dt, reduce_motion);
        let glass = self.glass.step(dt, reduce_motion);
        (vf, glass.presence)
    }

    /// Current grab offset recorded on `pointer_down` (`0.0` for track clicks).
    #[inline]
    pub const fn grab_offset_x(&self) -> f32 {
        self.grab_offset_x
    }

    /// Whether the most recent `pointer_down` hit the knob directly (`true`) or track (`false`).
    #[inline]
    pub const fn hit_knob(&self) -> bool {
        self.hit_knob
    }

    /// Returns `true` while any internal spring needs frames.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.visual_frac.is_animating() || self.glass.is_animating()
    }
}

// ---------------------------------------------------------------------------
// Live MagnifyLens Tracker for Declarative `MacSlider`
// ---------------------------------------------------------------------------

struct SliderLiveTracker {
    dragging_active: AtomicBool,
    idle_opacity: Live<f32>,
    lens_opacity: Live<f32>,
    lens_rect: Live<[f32; 4]>,
    track_fill: Live<Color>,
    fine_anchor: Mutex<Option<(f32, f32)>>,
    last_drag_sample: Mutex<Option<(Instant, f32)>>,
}

impl SliderLiveTracker {
    fn new(lens_rect: [f32; 4], track_fill: Color) -> Self {
        Self {
            dragging_active: AtomicBool::new(false),
            idle_opacity: Live::new(1.0),
            lens_opacity: Live::new(0.0),
            lens_rect: Live::new(lens_rect),
            track_fill: Live::new(track_fill),
            fine_anchor: Mutex::new(None),
            last_drag_sample: Mutex::new(None),
        }
    }

    fn sync_rest(&self, lens_rect: [f32; 4], forced_lens: bool, track_fill: Color, reduce_motion: bool) {
        if self.dragging_active.load(Ordering::Relaxed) {
            return;
        }
        if forced_lens {
            self.idle_opacity.snap(0.0);
            self.lens_opacity.snap(1.0);
            self.lens_rect.snap(lens_rect);
            self.track_fill.snap(track_fill);
        } else if reduce_motion {
            self.idle_opacity.snap(1.0);
            self.lens_opacity.snap(0.0);
            self.lens_rect.snap(lens_rect);
            self.track_fill.snap(track_fill);
        } else {
            self.idle_opacity.set(1.0);
            self.lens_opacity.set(0.0);
            self.lens_rect.set(lens_rect);
            self.track_fill.set(track_fill);
        }
    }
}

type SliderTrackerCache = Vec<((u64, String), Arc<SliderLiveTracker>)>;

thread_local! {
    static SLIDER_TRACKERS: RefCell<SliderTrackerCache> = const { RefCell::new(Vec::new()) };
}

fn cached_slider_tracker(key: &str, lens_rect: [f32; 4], track_fill: Color) -> Arc<SliderLiveTracker> {
    let cache_key = (rune::current_runtime_id(), key.to_owned());
    SLIDER_TRACKERS.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some((_, existing)) = entries.iter().find(|(k, _)| *k == cache_key) {
            return Arc::clone(existing);
        }
        if entries.len() >= MAX_CACHED_SLIDER_TRACKERS {
            entries.retain(|(_, t)| Arc::strong_count(t) > 1);
            if entries.len() >= MAX_CACHED_SLIDER_TRACKERS {
                entries.clear();
            }
        }
        let tracker = Arc::new(SliderLiveTracker::new(lens_rect, track_fill));
        entries.push((cache_key, Arc::clone(&tracker)));
        tracker
    })
}

#[derive(Clone, Copy)]
struct SliderVisualEnv {
    rest_kw: f32,
    clicked_kw: f32,
    clicked_kh: f32,
    hit_h: f32,
    edge_to_edge: bool,
    track_idle_fill: Color,
    track_pressed_fill: Color,
    reduce_motion: bool,
    velocity_stretch: f32,
    lens_expand_scale: f32,
    rubber_limit: f32,
    rubber_coeff: f32,
}

#[allow(clippy::too_many_lines)]
fn handle_slider_drag(
    b: SliderBinding,
    live: &Rc<RefCell<f32>>,
    tracker: &SliderLiveTracker,
    vis: SliderVisualEnv,
    d: &mut Drag,
    tx: &mut Tx,
    mut emit: impl FnMut(f32, bool, &mut Tx),
) {
    let rtl = d.direction() == Direction::Rtl;
    let logical = |x: f32| if rtl { d.w - x } else { x };
    let w = d.w.max(b.knob_w);
    let travel = (w - b.knob_w).max(0.0);
    let fine_scrub = tx.mods().alt;
    let allow_step_snap = !fine_scrub;
    let exp_mul = (vis.lens_expand_scale / 1.55).clamp(0.82, 1.32);

    let raw_frac_for_lx = |lx: f32| {
        if travel > 0.0 {
            (lx - b.knob_w * 0.5) / travel
        } else {
            0.0
        }
    };
    let to_value = |raw_frac: f32| {
        let detented = if (0.0..=1.0).contains(&raw_frac) {
            apply_slider_magnetic_detent(raw_frac, travel, b.center_biased, b.ticks, fine_scrub)
        } else {
            raw_frac.clamp(0.0, 1.0)
        };
        b.value_for_frac(detented, allow_step_snap)
    };
    let grab_offset = |pre_value: f32| {
        let knob_center = b.knob_w * 0.5 + b.frac(pre_value) * travel;
        let start_lx = logical(d.start_x);
        if (start_lx - knob_center).abs() <= b.knob_w * 0.5 + 2.0 {
            start_lx - knob_center
        } else {
            0.0
        }
    };
    let lens_rect_for_frac = |visual_frac: f32, sx: f32, sy: f32| {
        let cx = if vis.edge_to_edge {
            visual_frac * w
        } else {
            vis.rest_kw * 0.5 + visual_frac * travel
        };
        let gw = (vis.clicked_kw * exp_mul + 2.0) * sx;
        let gh = (vis.clicked_kh * exp_mul + 2.0) * sy;
        let lx = cx - gw * 0.5;
        let ly = (vis.hit_h - gh) * 0.5;
        [lx, ly, gw, gh]
    };

    match d.phase {
        Phase::Down => {
            let pre = read_ref(live);
            d.data = pre;
            if let Ok(mut slot) = tracker.fine_anchor.lock() {
                *slot = None;
            }
            let lx = logical(d.x);
            if let Ok(mut slot) = tracker.last_drag_sample.lock() {
                *slot = Some((Instant::now(), lx));
            }
            tracker.dragging_active.store(true, Ordering::Relaxed);
            let knob_center = b.knob_w * 0.5 + b.frac(pre) * travel;
            let hit_knob = (lx - knob_center).abs() <= b.knob_w * 0.5 + 2.0;

            let visual_f = if !hit_knob {
                // Track click: jump value and fly thumb smoothly on 0.22s spring.
                let next = to_value(raw_frac_for_lx(lx));
                write_ref(live, next);
                if !vis.reduce_motion {
                    tx.motion(SLIDER_TRACK_FLY_SPRING);
                }
                emit(next, false, tx);
                b.frac(next)
            } else {
                tx.live_only();
                b.frac(pre)
            };

            let lr = lens_rect_for_frac(visual_f, 1.0, 1.0);
            if vis.reduce_motion {
                tracker.idle_opacity.snap(0.0);
                tracker.lens_opacity.snap(1.0);
                tracker.lens_rect.snap(lr);
                tracker.track_fill.snap(vis.track_pressed_fill);
            } else {
                tracker.idle_opacity.set(0.0);
                tracker.lens_opacity.set(1.0);
                tracker.lens_rect.set(lr);
                tracker.track_fill.set(vis.track_pressed_fill);
            }
        }
        Phase::Move => {
            let grab = grab_offset(d.data);
            let lx = logical(d.x);
            let now = Instant::now();
            let vx = if let Ok(mut slot) = tracker.last_drag_sample.lock() {
                let vel = if let Some((prev_t, prev_x)) = *slot {
                    let dt = now.saturating_duration_since(prev_t).as_secs_f32().max(0.004);
                    ((lx - prev_x) / dt).clamp(-2400.0, 2400.0)
                } else {
                    0.0
                };
                *slot = Some((now, lx));
                vel
            } else {
                0.0
            };

            let raw_frac = if fine_scrub {
                let mut guard = tracker
                    .fine_anchor
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let (anchor_x, anchor_frac) = *guard.get_or_insert_with(|| {
                    let cur = b.frac(read_ref(live));
                    (lx, cur)
                });
                if travel > 0.0 {
                    anchor_frac + ((lx - anchor_x) * SLIDER_FINE_SCRUB_SCALE) / travel
                } else {
                    anchor_frac
                }
            } else {
                if let Ok(mut guard) = tracker.fine_anchor.lock() {
                    *guard = None;
                }
                raw_frac_for_lx(lx - grab)
            };

            let next = to_value(raw_frac);
            let visual_frac = if vis.reduce_motion {
                b.frac(next)
            } else if raw_frac < 0.0 || raw_frac > 1.0 {
                rubber_band_signed(raw_frac, 0.0, 1.0, vis.rubber_limit, vis.rubber_coeff)
            } else {
                b.frac(next)
            };
            let (sx, sy) = if vis.reduce_motion {
                (1.0, 1.0)
            } else {
                let overscroll = (raw_frac - raw_frac.clamp(0.0, 1.0)).abs();
                let vel_gain = (vis.velocity_stretch / 0.14).clamp(0.0, 3.0);
                let stretch = (vx.abs() * 0.00011 * vel_gain + overscroll * 0.36).clamp(0.0, 0.22);
                let sx = 1.0 + stretch;
                (sx, 1.0 / sx.sqrt())
            };
            let lr = lens_rect_for_frac(visual_frac, sx, sy);
            if vis.reduce_motion {
                tracker.lens_rect.snap(lr);
            } else {
                tracker.lens_rect.set(lr);
            }
            write_ref(live, next);
            tx.instant();
            emit(next, false, tx);
        }
        Phase::Up => {
            tracker.dragging_active.store(false, Ordering::Relaxed);
            if let Ok(mut slot) = tracker.fine_anchor.lock() {
                *slot = None;
            }
            if let Ok(mut slot) = tracker.last_drag_sample.lock() {
                *slot = None;
            }
            let final_val = if d.cancelled() {
                write_ref(live, d.data);
                emit(d.data, true, tx);
                d.data
            } else {
                let grab = grab_offset(d.data);
                let lx = logical(d.x);
                let next = if fine_scrub {
                    read_ref(live)
                } else {
                    to_value(raw_frac_for_lx(lx - grab))
                };
                write_ref(live, next);
                emit(next, true, tx);
                next
            };
            let lr = lens_rect_for_frac(b.frac(final_val), 1.0, 1.0);
            if vis.reduce_motion {
                tracker.idle_opacity.snap(1.0);
                tracker.lens_opacity.snap(0.0);
                tracker.lens_rect.snap(lr);
                tracker.track_fill.snap(vis.track_idle_fill);
            } else {
                tracker.idle_opacity.set(1.0);
                tracker.lens_opacity.set(0.0);
                tracker.lens_rect.set(lr);
                tracker.track_fill.set(vis.track_idle_fill);
            }
        }
    }
}

type BindSliderFn = Box<dyn FnOnce(El, SliderBinding, Arc<SliderLiveTracker>, SliderVisualEnv) -> El>;

/// Official macOS 27 linear slider supporting orthogonal `center_biased` + `ticks` (all 4 official
/// columns) and real 3-layer WGSL `MagnifyLens` convex squircle refraction.
pub struct MacSlider {
    key: String,
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    center_biased: bool,
    ticks: Option<usize>,
    width: f32,
    label: Option<String>,
    hide_label: bool,
    value_text: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    dragging: bool,
    edge_to_edge_scale: bool,
    bind: Option<BindSliderFn>,
}

impl MacSlider {
    pub fn new(key: impl Into<String>, value: f32) -> Self {
        Self {
            key: key.into(),
            value,
            range: 0.0..=1.0,
            step: 0.0,
            center_biased: false,
            ticks: None,
            width: 180.0,
            label: None,
            hide_label: false,
            value_text: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            dragging: false,
            edge_to_edge_scale: false,
            bind: None,
        }
    }

    pub fn range(mut self, range: RangeInclusive<f32>) -> Self {
        self.range = range;
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// Sets mode using the [`SliderMode`] shorthand (`Continuous`, `Ticked`, `CenterBiased`, or
    /// `CenterBiasedTicked`). For orthogonal composition, also see [`Self::center_biased`] and
    /// [`Self::ticks`].
    pub fn mode(mut self, mode: SliderMode) -> Self {
        self.center_biased = mode.is_center_biased();
        self.ticks = mode.tick_count();
        self
    }

    /// Enables or disables bidirectional center-zero anchoring (orthogonal to [`Self::ticks`]).
    pub fn center_biased(mut self, center_biased: bool) -> Self {
        self.center_biased = center_biased;
        self
    }

    /// Sets or clears tick marks below the track (orthogonal to [`Self::center_biased`]).
    /// When `Some(count)`, Mini/Small automatically adopt vertical ticked capsules (`8×16`, `10×18`).
    pub fn ticks(mut self, ticks: Option<usize>) -> Self {
        self.ticks = ticks;
        self
    }

    /// Convenience shorthand for `.ticks(Some(count))`.
    pub fn tick_count(mut self, count: usize) -> Self {
        self.ticks = Some(count);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = if width.is_finite() {
            width.max(40.0)
        } else {
            180.0
        };
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
        self
    }

    pub fn value_text(mut self, text: impl Into<String>) -> Self {
        self.value_text = Some(text.into());
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Engages the `GlassTier::MagnifyLens` pressed/dragged knob swell (`!done` from `on_change`).
    pub fn dragging(mut self, dragging: bool) -> Self {
        self.dragging = dragging;
        self
    }

    /// Enables exact Figma `293:1110` edge-to-edge `[0..width]` knob-center & tick span with
    /// `[-3 + track_inset_x .. width + 3 - track_inset_x]` track overhang (used by 1:1 Figma
    /// alignment benches while keeping standard layout-contained padding by default).
    pub fn edge_to_edge_scale(mut self, enabled: bool) -> Self {
        self.edge_to_edge_scale = enabled;
        self
    }

    pub fn on_change<S: 'static>(self, f: impl Fn(&mut S, f32, bool) + 'static) -> Self {
        self.on_change_tx(move |s: &mut S, value, done, _| f(s, value, done))
    }

    pub fn on_change_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, f32, bool, &mut Tx) + 'static,
    ) -> Self {
        let f = Rc::new(f);
        self.bind = Some(Box::new(
            move |el_in: El,
                  b: SliderBinding,
                  tracker: Arc<SliderLiveTracker>,
                  vis: SliderVisualEnv| {
                let live = Rc::new(RefCell::new(b.value));
                let (f_drag, live_drag) = (Rc::clone(&f), Rc::clone(&live));
                let node = el_in.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    handle_slider_drag(b, &live_drag, &tracker, vis, d, tx, |v, done, tx| {
                        f_drag(s, v, done, tx)
                    });
                });
                let (f_step, live_step) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step(move |s: &mut S, delta: i32, tx: &mut Tx| {
                    let next = b.step_by(read_ref(&live_step), delta);
                    write_ref(&live_step, next);
                    f_step(s, next, true, tx);
                });
                let (f_limit, live_limit) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step_limit(move |s: &mut S, to_max: bool, tx: &mut Tx| {
                    let next = if to_max { b.max } else { b.min };
                    write_ref(&live_limit, next);
                    f_limit(s, next, true, tx);
                });
                let (f_set, live_set) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_set_value(move |s: &mut S, target: f64, tx: &mut Tx| {
                    let next = b.value_from_a11y(read_ref(&live_set), target);
                    write_ref(&live_set, next);
                    f_set(s, next, true, tx);
                });
                // Hover wheel micro-stepping (`interactions.md` §1.3).
                let (f_wheel, live_wheel) = (Rc::clone(&f), Rc::clone(&live));
                node.on_wheel(move |s: &mut S, ev: WheelEvent, tx: &mut Tx| {
                    let primary = if ev.dx.abs() > ev.dy.abs() {
                        ev.dx
                    } else {
                        -ev.dy
                    };
                    if primary.abs() < 0.01 {
                        return false;
                    }
                    let delta = if primary > 0.0 { 1 } else { -1 };
                    let next = b.step_by(read_ref(&live_wheel), delta);
                    write_ref(&live_wheel, next);
                    f_wheel(s, next, true, tx);
                    true
                })
            },
        ));
        self
    }

    /// Official macOS 27 linear slider track height (`VariableID:512:2985`): `[4, 4, 4, 6, 6]`.
    #[inline]
    pub const fn track_height(size: ControlSize) -> f32 {
        match size {
            ControlSize::Mini | ControlSize::Small | ControlSize::Medium => 4.0,
            ControlSize::Large | ControlSize::ExtraLarge => 6.0,
        }
    }

    /// Returns `(rest_w, rest_h, clicked_w, clicked_h)` from official macOS 27 `SliderSizeMetrics`.
    #[inline]
    pub fn knob_dimensions(metrics: SliderSizeMetrics, mode: SliderMode) -> (f32, f32, f32, f32) {
        Self::knob_dimensions_for(metrics, mode.tick_count().is_some())
    }

    /// Orthogonal helper returning `(rest_w, rest_h, clicked_w, clicked_h)` for `has_ticks`.
    #[inline]
    pub const fn knob_dimensions_for(
        metrics: SliderSizeMetrics,
        has_ticks: bool,
    ) -> (f32, f32, f32, f32) {
        if has_ticks {
            (
                metrics.ticked_width,
                metrics.ticked_height,
                metrics.ticked_clicked_width,
                metrics.ticked_clicked_height,
            )
        } else {
            (
                metrics.knob_width,
                metrics.knob_height,
                metrics.knob_clicked_width,
                metrics.knob_clicked_height,
            )
        }
    }

    #[allow(clippy::too_many_lines)]
    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;
        let m = SliderSizeMetrics::for_size(sz);
        let hit_h = GLOBAL_HEIGHT.for_size(sz);
        let bar_h = Self::track_height(sz);
        let has_ticks = self.ticks.is_some();
        let (rest_kw, rest_kh, clicked_kw, clicked_kh) = Self::knob_dimensions_for(m, has_ticks);
        let lens_active = eff_state == ControlState::Pressed || (self.dragging && enabled);

        let w = self.width.max(rest_kw);
        let travel = if self.edge_to_edge_scale {
            w
        } else {
            (w - rest_kw).max(0.0)
        };
        let b = SliderBinding::new(
            self.value,
            self.range,
            self.step,
            self.center_biased,
            self.ticks,
            rest_kw,
        );
        let frac = b.frac(b.value);
        let knob_center_x = if self.edge_to_edge_scale {
            frac * w
        } else {
            rest_kw * 0.5 + frac * travel
        };
        let slider_kind = if self.center_biased {
            OpticalComponentKind::CenterSlider
        } else {
            OpticalComponentKind::Slider
        };
        let phys = eff_theme.resolve_component_tuning(slider_kind).physics;
        let settle_bounce = (1.0 - phys.settle_damping).clamp(0.0, 0.45);
        let motion = MacMotion::resolve(
            Spring::new(phys.settle_response_s.clamp(0.06, 0.80), settle_bounce),
            eff_theme.reduce_motion,
        );
        let press_bounce = (1.0 - phys.press_damping).clamp(0.0, 0.45);
        let lens_spring = MacMotion::resolve(
            Spring::new(phys.press_response_s.clamp(0.05, 0.60), press_bounce),
            eff_theme.reduce_motion,
        );
        let jelly_spring = MacMotion::resolve(
            Spring::new(0.24, (1.0 - phys.jelly_damping).clamp(0.0, 0.72)),
            eff_theme.reduce_motion,
        );

        let over_glass = eff_theme.context == SurfaceContext::OverGlass;
        let base_ink = if eff_theme.dark {
            Color::WHITE
        } else {
            Color::BLACK
        };
        let vib_blend = if eff_theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };

        // `_Tracks - Unfilled (4346:10438)`: Labels/Primary (0.85) × {0.10 Idle, 0.19 Clicked,
        // 0.06 Disabled/Inactive Idle, 0.10 Inactive Disabled}; Over-Glass uses LINEAR_BURN/DODGE.
        let (track_idle_fill, track_pressed_fill) = if eff_theme.reduce_transparency {
            let idle = if eff_theme.dark {
                srgb_rgba(56, 58, 66, 0.97)
            } else {
                srgb_rgba(220, 222, 228, 0.98)
            };
            let pressed = if eff_theme.dark {
                srgb_rgba(74, 76, 86, 0.98)
            } else {
                srgb_rgba(196, 198, 206, 0.98)
            };
            (idle, pressed)
        } else {
            let idle_op = match (self.window_active, enabled) {
                (true, true) => 0.10,
                (true, false) => 0.06,
                (false, true) => 0.10,
                (false, false) => 0.10,
            };
            (base_ink.alpha(0.85 * idle_op), base_ink.alpha(0.85 * 0.19))
        };
        let active_track_fill = if lens_active {
            track_pressed_fill
        } else {
            track_idle_fill
        };

        // `_Tracks - Filled (4346:10480)`: Active Content Area `Accents/Blue`, Active Over-Glass
        // `Accents - Vibrant/Blue`, Clicked overlays `0.08` (also activates on click-through in
        // inactive windows, matching Figma `293:1110` / `4348:4625` Inactive+Clicked rows);
        // Inactive Idle & Disabled render neutral `0.85 * 0.06` over the `0.10` track (`221` Light / `60` Dark).
        let (fill_color, fill_uses_vib_blend) = if eff_theme.reduce_transparency {
            let c = if (self.window_active || lens_active) && enabled {
                eff_theme.accent_color().alpha(0.99)
            } else if eff_theme.dark {
                srgb_rgba(110, 112, 122, 0.97)
            } else {
                srgb_rgba(154, 156, 164, 0.97)
            };
            (c, false)
        } else if (self.window_active || lens_active) && enabled {
            let base = if over_glass {
                eff_theme
                    .accent
                    .vibrant(eff_theme.dark, eff_theme.high_contrast)
            } else {
                eff_theme.accent_color()
            };
            let c = if lens_active {
                over_color(base_ink.alpha(0.08), base)
            } else {
                base
            };
            (c, false)
        } else {
            let op = 0.06;
            (base_ink.alpha(0.85 * op), over_glass)
        };

        let track_y = (hit_h - bar_h) * 0.5;
        let track_box_y = (hit_h - 6.0) * 0.5;
        let (track_x, track_w) = if self.edge_to_edge_scale {
            let ext = 3.0 - m.track_inset_x;
            (-ext, w + ext * 2.0)
        } else {
            (0.0, w)
        };
        let use_live_tracker = enabled && eff_state == ControlState::Rest;

        // Official `4350:10340` / `4352:10354` `Glass Effect` envelope expands `+1.0 DIP` on all
        // 4 sides around `_Knob Clicked` (`(W+2)×(H+2)`), scaled dynamically by `lens_expand_scale`.
        let exp_mul = (phys.lens_expand_scale / 1.55).clamp(0.82, 1.32);
        let lens_gw = clicked_kw * exp_mul + 2.0;
        let lens_gh = clicked_kh * exp_mul + 2.0;
        let initial_lens_rect = [
            knob_center_x - lens_gw * 0.5,
            (hit_h - lens_gh) * 0.5,
            lens_gw,
            lens_gh,
        ];
        let tracker = cached_slider_tracker(&self.key, initial_lens_rect, active_track_fill);
        tracker.sync_rest(
            initial_lens_rect,
            lens_active,
            active_track_fill,
            eff_theme.reduce_motion,
        );

        let mut track = el()
            .key("track")
            .size(track_w, bar_h)
            .absolute(track_x, track_y)
            .radius(bar_h * 0.5)
            .a11y_hidden();

        if over_glass && !eff_theme.reduce_transparency {
            track = apply_vibrant_blend(track, &eff_theme, active_track_fill, vib_blend);
            if use_live_tracker {
                track = track.live_fill(tracker.track_fill.smooth(lens_spring));
            }
        } else if use_live_tracker {
            track = track.live_fill(tracker.track_fill.smooth(lens_spring));
        } else {
            track = track.fill(active_track_fill);
        }

        // Single-end square-anchor `r = MIXED` fill for Center-biased sliders (`532:19512`),
        // spanning beneath the `2.0pt` center `Midline` (`mid - 1 .. mid + 1`) so `LINEAR_BURN`
        // blends the midline directly over the active blue fill (`(0, 72, 191)` on `#0088FF`).
        let half_r = bar_h * 0.5;
        let (fill_x, fill_w, fill_corners) = if self.center_biased {
            let mid = w * 0.5;
            if knob_center_x >= mid + 0.5 {
                let start = (mid - 1.0).max(track_x);
                (
                    start,
                    (knob_center_x - start).min(track_x + track_w - start).max(0.0),
                    [0.0, half_r, half_r, 0.0],
                )
            } else if knob_center_x <= mid - 0.5 {
                let end = (mid + 1.0).min(track_x + track_w);
                let left = knob_center_x.max(track_x);
                (left, (end - left).max(0.0), [half_r, 0.0, 0.0, half_r])
            } else {
                (mid, 0.0, [0.0; 4])
            }
        } else {
            (
                track_x,
                (knob_center_x - track_x).clamp(0.0, track_w),
                [half_r; 4],
            )
        };

        let mut fill = el()
            .key("fill")
            .size(fill_w, bar_h)
            .absolute(fill_x, track_y)
            .corners(fill_corners)
            .token_motion(motion)
            .a11y_hidden();
        if fill_uses_vib_blend {
            fill = apply_vibrant_blend(fill, &eff_theme, fill_color, vib_blend);
        } else {
            fill = fill.fill(fill_color);
        }

        let mut control = el()
            .key(self.key.clone())
            .role("slider")
            .range_value(f64::from(b.value), b.min64(), b.max64())
            .size(w, hit_h)
            .token_motion(motion)
            .child(track)
            .child(fill);

        if b.kbd_step > 0.0 {
            control = control.range_step(b.kbd_step);
        }

        // Dual center anchors for `Center-biased` (`_Slider Midline 4352:16468` + sub-track tick):
        if self.center_biased {
            let mid_x = (w * 0.5 - 1.0).max(0.0);
            let mut on_track_mid = el()
                .key("center-midline-track")
                .size(2.0, bar_h)
                .absolute(mid_x, track_y)
                .radius(0.0)
                .a11y_hidden();
            if eff_theme.reduce_transparency {
                on_track_mid = on_track_mid.fill(palette.label_secondary.alpha(0.95));
            } else if (self.window_active || lens_active) && enabled {
                let mid_c = if eff_theme.dark {
                    srgb_rgba(0x40, 0x40, 0x40, 1.0)
                } else {
                    srgb_rgba(0xBF, 0xBF, 0xBF, 1.0)
                };
                on_track_mid = apply_vibrant_blend(on_track_mid, &eff_theme, mid_c, vib_blend);
            } else {
                on_track_mid = on_track_mid.fill(base_ink.alpha(0.85 * 0.17));
            }
            control = control.child(on_track_mid);

            // Sub-track center tick (`293:1110`): `2.0 × 2.0 DIP`, `r = 1.0`, `Labels/Primary * 0.25`
            // aligned on the exact same baseline (`track_box_y + 7.0 + m.tick_spacing`) as regular ticks.
            let sub_tick_y = track_box_y + 7.0 + m.tick_spacing;
            let sub_tick_c = base_ink.alpha(if enabled { 0.85 * 0.25 } else { 0.85 * 0.10 });
            let mut center_tick = el()
                .key("center-midline")
                .size(2.0, 2.0)
                .absolute(mid_x, sub_tick_y)
                .radius(1.0)
                .a11y_hidden();
            if over_glass && !eff_theme.reduce_transparency {
                center_tick = apply_vibrant_blend(center_tick, &eff_theme, sub_tick_c, vib_blend);
            } else {
                center_tick = center_tick.fill(sub_tick_c);
            }
            control = control.child(center_tick);
        }

        // Regular ticks (`_Ticks 4346:10459`): `2.0 × 2.0 DIP`, `r = 1.0`, `0.85 * 0.25` Idle /
        // `0.85 * 0.10` Disabled, Over-Glass `LINEAR_BURN / LINEAR_DODGE`.
        if let Some(count) = self.ticks {
            let ticks = count.clamp(2, 25);
            let tick_y = track_box_y + 7.0 + m.tick_spacing;
            let tick_c = base_ink.alpha(if enabled { 0.85 * 0.25 } else { 0.85 * 0.10 });
            let mid_x = w * 0.5 - 1.0;
            for i in 0..ticks {
                let tf = i as f32 / (ticks - 1) as f32;
                let tx = if self.edge_to_edge_scale {
                    tf * w - 1.0
                } else {
                    (rest_kw * 0.5 + tf * travel - 1.0).clamp(0.0, w - 2.0)
                };
                // Column 4 (`Center-biased + Ticked`): center position already carries `Tick - Center 2×4`.
                if self.center_biased && (tx - mid_x).abs() < 0.75 {
                    continue;
                }
                let mut dot = el()
                    .key(format!("tick-{i}"))
                    .size(2.0, 2.0)
                    .absolute(tx, tick_y)
                    .radius(1.0)
                    .a11y_hidden();
                if over_glass && !eff_theme.reduce_transparency {
                    dot = apply_vibrant_blend(dot, &eff_theme, tick_c, vib_blend);
                } else {
                    dot = dot.fill(tick_c);
                }
                control = control.child(dot);
            }
        }

        // Idle solid stadium capsule knob (`16×12..24×20` horizontal or `8×16/10×18` vertical ticked,
        // true circular end-caps `r = min(w,h)/2` with NO continuous-corner egg squishing!)
        // + real 2-pass WGSL `Convex Squircle` `MagnifyLens` (`hollow_shadow = true`).
        let rest_x = knob_center_x - rest_kw * 0.5;
        let rest_y = (hit_h - rest_kh) * 0.5;
        let rest_radius = (rest_kw.min(rest_kh) * 0.5).max(3.0);
        let idle_fill = kit_knob_idle_fill(&eff_theme, enabled);
        let idle_fill = if eff_state == ControlState::Hover && enabled {
            over_color(Color::BLACK.alpha(0.04), idle_fill)
        } else {
            idle_fill
        };
        let idle_shadow = Shadow {
            x: 0.0,
            y: 0.5,
            blur: 6.0,
            spread: 0.0,
            color: Color::BLACK.alpha(0.12),
            inset: false,
        };

        let mut idle_knob = el()
            .key("knob")
            .size(rest_kw, rest_kh)
            .absolute(rest_x, rest_y)
            .radius(rest_radius)
            .fill(idle_fill)
            .box_shadow(idle_shadow)
            .token_motion(motion)
            .focus_ring_radius(rest_radius)
            .a11y_hidden();
        if eff_theme.high_contrast || eff_theme.reduce_transparency {
            let ring = if eff_theme.dark {
                Color::BLACK.alpha(0.32)
            } else {
                Color::BLACK.alpha(0.24)
            };
            idle_knob = idle_knob.border(eff_theme.hairline_dip(), ring);
        }
        idle_knob = apply_focus_ring_state(
            idle_knob,
            eff_state == ControlState::Focus,
            Some(rest_radius),
            &eff_theme,
        );

        let lens_radius = (lens_gw.min(lens_gh) * 0.5).max(4.0);
        let lens_el = apply_magnify_lens_for_component(
            el().key("knob-lens")
                .size(lens_gw, lens_gh)
                .absolute(initial_lens_rect[0], initial_lens_rect[1])
                .token_motion(jelly_spring)
                .a11y_hidden(),
            &eff_theme,
            slider_kind,
            lens_radius,
            1.0,
            true,
            [1.0, 1.0, 0.0, 0.0],
        );

        if use_live_tracker {
            let live_idle = idle_knob.live_opacity(tracker.idle_opacity.smooth(lens_spring));
            let live_lens = lens_el
                .live_rect(tracker.lens_rect.smooth(jelly_spring))
                .live_opacity(tracker.lens_opacity.smooth(lens_spring));
            control = control.child(live_idle).child(live_lens);
        } else if lens_active {
            control = control.child(lens_el);
        } else {
            control = control.child(idle_knob);
        }

        if let Some(l) = &self.label {
            control = control.label(l.clone());
        }
        if let Some(vt) = self.value_text {
            control = control.a11y_value(vt);
        }
        if !enabled {
            control = control.focusable(false).disabled(true);
        } else {
            control = control.focusable(true).disabled(false);
            let vis_env = SliderVisualEnv {
                rest_kw,
                clicked_kw,
                clicked_kh,
                hit_h,
                edge_to_edge: self.edge_to_edge_scale,
                track_idle_fill,
                track_pressed_fill,
                reduce_motion: eff_theme.reduce_motion,
                velocity_stretch: phys.velocity_stretch,
                lens_expand_scale: phys.lens_expand_scale,
                rubber_limit: phys.rubber_limit,
                rubber_coeff: phys.rubber_coeff,
            };
            if let Some(bind) = self.bind {
                control = bind(control, b, tracker, vis_env);
            } else {
                let live_preview = Rc::new(RefCell::new(b.value));
                control = control.on_drag_any(move |d: &mut Drag, tx: &mut Tx| {
                    handle_slider_drag(b, &live_preview, &tracker, vis_env, d, tx, |_, _, _| {});
                });
            }
        }

        match (self.label, self.hide_label) {
            (Some(l), false) => col()
                .key(format!("{}-field", self.key))
                .gap(4.0)
                .items_start()
                .child(
                    text(l)
                        .key("label")
                        .font(MacTypography::control_label(sz, false))
                        .color(if enabled {
                            palette.label_primary
                        } else {
                            palette.label_tertiary
                        })
                        .a11y_hidden(),
                )
                .child(control),
            _ => control,
        }
    }
}

// ---------------------------------------------------------------------------
// Circular Slider / Dial (`121:12063`) & Vertical Linear Drag Physics (`interactions.md` §1.3)
// ---------------------------------------------------------------------------

/// Stateful macOS 27 vertical linear drag physics controller for [`MacDial`] (`interactions.md` §1.3):
/// - Dragging UP increases value, dragging DOWN decreases value (`150px` full range).
/// - `Shift` scales sensitivity to `0.2x`.
/// - Hard stops at `-135°..+135°` with `±6°` asymptotic rubber-band damping (zero bottom dead-zone jump).
#[derive(Clone, Debug)]
pub struct MacDialInteraction {
    pub session: PointerSession,
    pub angle_overshoot: Spring1D,
    start_frac: f32,
    current_frac: f32,
    anchor_y: f32,
    anchor_frac: f32,
    last_shift: bool,
    wrap: bool,
}

impl MacDialInteraction {
    pub fn new(initial_frac: f32, wrap: bool) -> Self {
        let f = initial_frac.clamp(0.0, 1.0);
        Self {
            session: PointerSession::new(),
            angle_overshoot: Spring1D::interactive(0.0),
            start_frac: f,
            current_frac: f,
            anchor_y: 0.0,
            anchor_frac: f,
            last_shift: false,
            wrap,
        }
    }

    pub fn pointer_down(&mut self, pos: [f32; 2], current_frac: f32, shift: bool) {
        let f = current_frac.clamp(0.0, 1.0);
        self.session.begin(pos);
        self.start_frac = f;
        self.current_frac = f;
        self.anchor_y = pos[1];
        self.anchor_frac = f;
        self.last_shift = shift;
        self.angle_overshoot.snap(0.0);
    }

    /// Updates vertical drag at `pos`, returning `(logical_frac, visual_angle_deg)`.
    pub fn pointer_move(
        &mut self,
        pos: [f32; 2],
        shift: bool,
        reduce_motion: bool,
    ) -> (f32, f32) {
        self.session.update(pos, true);
        if shift != self.last_shift {
            self.anchor_y = pos[1];
            self.anchor_frac = self.current_frac;
            self.last_shift = shift;
        }
        let scale = if shift { DIAL_FINE_SCRUB_SCALE } else { 1.0 };
        let dy_up = self.anchor_y - pos[1];
        let raw_frac = self.anchor_frac + (dy_up * scale) / DIAL_DRAG_RANGE_PX;

        if self.wrap {
            self.current_frac = raw_frac.rem_euclid(1.0);
            self.angle_overshoot.snap(0.0);
            return (self.current_frac, self.current_frac * 360.0);
        }

        let clamped = raw_frac.clamp(0.0, 1.0);
        self.current_frac = clamped;
        let overshoot_deg = if reduce_motion {
            0.0
        } else if raw_frac < 0.0 {
            let over_deg = (-raw_frac) * (DIAL_MAX_ANGLE_DEG - DIAL_MIN_ANGLE_DEG);
            -rubber_band(over_deg, DIAL_RUBBER_BAND_MAX_DEG, 0.35)
        } else if raw_frac > 1.0 {
            let over_deg = (raw_frac - 1.0) * (DIAL_MAX_ANGLE_DEG - DIAL_MIN_ANGLE_DEG);
            rubber_band(over_deg, DIAL_RUBBER_BAND_MAX_DEG, 0.35)
        } else {
            0.0
        };
        self.angle_overshoot.snap(overshoot_deg);
        (clamped, self.visual_angle_deg())
    }

    pub fn pointer_up(&mut self, cancelled: bool, reduce_motion: bool) -> f32 {
        if cancelled {
            self.session.cancel();
            self.current_frac = self.start_frac;
        } else {
            let pos = self.session.current_pos();
            self.session.end(pos, true);
        }
        self.angle_overshoot
            .set_target_with_motion(0.0, reduce_motion);
        self.current_frac
    }

    #[inline]
    pub fn visual_angle_deg(&self) -> f32 {
        MacDial::angle_deg_for_frac(self.current_frac, self.wrap) + self.angle_overshoot.value()
    }

    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> f32 {
        self.angle_overshoot.step_with_motion(dt, reduce_motion);
        self.visual_angle_deg()
    }
}

struct DialLiveTracker {
    rotation: Live<f32>,
    interaction: Mutex<MacDialInteraction>,
}

impl DialLiveTracker {
    fn new(angle_rad: f32, frac: f32, wrap: bool) -> Self {
        Self {
            rotation: Live::new(angle_rad),
            interaction: Mutex::new(MacDialInteraction::new(frac, wrap)),
        }
    }
}

type BindDialFn = Box<dyn FnOnce(El, SliderBinding, Arc<DialLiveTracker>, bool, bool) -> El>;

/// Official macOS 27 circular rotary dial (`Dial (Circular Slider) 121:12063`):
/// - Exact diameters `16 / 20 / 24 / 28 / 36 DIP` (`GLOBAL_HEIGHT`)
/// - Zero internal tick dots
/// - Shadowless Over-Glass `OVERLAY + LINEAR_BURN / LINEAR_DODGE`
/// - Constant `2.0 DIP` width continuously rotated radial indicator pip
/// - Vertical linear drag (`150px` full range, `Shift` `0.2x`, `-135°..+135°` hard stops + `±6°` rubber-band)
pub struct MacDial {
    key: String,
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    wrap: bool,
    diameter: Option<f32>,
    show_value: bool,
    label: Option<String>,
    hide_label: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    bind: Option<BindDialFn>,
}

impl MacDial {
    pub fn new(key: impl Into<String>, value: f32) -> Self {
        Self {
            key: key.into(),
            value,
            range: 0.0..=360.0,
            step: 1.0,
            wrap: false,
            diameter: None,
            show_value: false,
            label: None,
            hide_label: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            bind: None,
        }
    }

    pub fn range(mut self, range: RangeInclusive<f32>) -> Self {
        self.range = range;
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    pub fn diameter(mut self, diameter: f32) -> Self {
        self.diameter = diameter.is_finite().then_some(diameter.clamp(12.0, 140.0));
        self
    }

    pub fn show_value(mut self, show: bool) -> Self {
        self.show_value = show;
        self
    }

    /// Retained for builder compatibility; macOS 27 `Dial (121:12063)` has zero internal tick dots.
    pub fn tick_count(self, _count: usize) -> Self {
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
        self
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// Official macOS 27 `Dial (Circular Slider)` diameter (`Global/Height VariableID:465:61`):
    /// `16 / 20 / 24 / 28 / 36 DIP`.
    #[inline]
    pub const fn official_diameter(size: ControlSize) -> f32 {
        GLOBAL_HEIGHT.for_size(size)
    }

    /// Maps normalized fraction `[0.0, 1.0]` to continuous clockwise degrees from 12 o'clock:
    /// `-135°..+135°` with hard stops when `!wrap`, or `0°..360°` when `wrap`.
    #[inline]
    pub fn angle_deg_for_frac(frac: f32, wrap: bool) -> f32 {
        let f = frac.clamp(0.0, 1.0);
        if wrap {
            f * 360.0
        } else {
            DIAL_MIN_ANGLE_DEG + f * (DIAL_MAX_ANGLE_DEG - DIAL_MIN_ANGLE_DEG)
        }
    }

    /// Maps local pointer `(x, y)` inside a `diameter × diameter` box to `[0.0, 1.0]` clockwise
    /// from 12 o'clock (retained for callers computing angular coordinates).
    pub fn fraction_from_point(x: f32, y: f32, diameter: f32) -> f32 {
        let half = diameter * 0.5;
        let dx = x - half;
        let dy = y - half;
        if dx.abs() < 1e-4 && dy.abs() < 1e-4 {
            return 0.0;
        }
        let angle = dy.atan2(dx) + FRAC_PI_2;
        let normalized = angle.rem_euclid(TAU) / TAU;
        normalized.clamp(0.0, 1.0)
    }

    pub fn on_change<S: 'static>(self, f: impl Fn(&mut S, f32, bool) + 'static) -> Self {
        self.on_change_tx(move |s: &mut S, value, done, _| f(s, value, done))
    }

    pub fn on_change_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, f32, bool, &mut Tx) + 'static,
    ) -> Self {
        let f = Rc::new(f);
        self.bind = Some(Box::new(
            move |el_in: El,
                  b: SliderBinding,
                  tracker: Arc<DialLiveTracker>,
                  wrap: bool,
                  reduce_motion: bool| {
                let live = Rc::new(RefCell::new(b.value));
                let (f_drag, live_drag) = (Rc::clone(&f), Rc::clone(&live));
                let node = el_in.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    let shift = tx.mods().shift;
                    let mut inter = tracker
                        .interaction
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    match d.phase {
                        Phase::Down => {
                            let pre = read_ref(&live_drag);
                            d.data = pre;
                            inter.pointer_down([d.x, d.y], b.frac(pre), shift);
                            tx.live_only();
                        }
                        Phase::Move => {
                            let (frac, visual_deg) = inter.pointer_move([d.x, d.y], shift, reduce_motion);
                            let next = b.value_for_frac(frac, !shift);
                            write_ref(&live_drag, next);
                            tracker.rotation.snap(visual_deg.to_radians());
                            tx.instant();
                            f_drag(s, next, false, tx);
                        }
                        Phase::Up => {
                            let frac = inter.pointer_up(d.cancelled(), reduce_motion);
                            let next = if d.cancelled() {
                                d.data
                            } else {
                                b.value_for_frac(frac, !shift)
                            };
                            write_ref(&live_drag, next);
                            let settled_rad =
                                MacDial::angle_deg_for_frac(b.frac(next), wrap).to_radians();
                            if reduce_motion {
                                tracker.rotation.snap(settled_rad);
                            } else {
                                tracker.rotation.set(settled_rad);
                            }
                            f_drag(s, next, true, tx);
                        }
                    }
                });

                let (f_step, live_step) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step(move |s: &mut S, delta: i32, tx: &mut Tx| {
                    let cur = read_ref(&live_step);
                    let next = if wrap && b.span64() > 0.0 && b.kbd_step > 0.0 {
                        let raw = f64::from(cur) + f64::from(delta) * b.kbd_step;
                        let wrapped = (raw - b.min64()).rem_euclid(b.span64()) + b.min64();
                        b.snap(wrapped, true)
                    } else {
                        b.step_by(cur, delta)
                    };
                    write_ref(&live_step, next);
                    f_step(s, next, true, tx);
                });
                let (f_limit, live_limit) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_step_limit(move |s: &mut S, to_max: bool, tx: &mut Tx| {
                    let next = if to_max { b.max } else { b.min };
                    write_ref(&live_limit, next);
                    f_limit(s, next, true, tx);
                });
                let (f_set, live_set) = (Rc::clone(&f), Rc::clone(&live));
                let node = node.on_set_value(move |s: &mut S, target: f64, tx: &mut Tx| {
                    let next = b.value_from_a11y(read_ref(&live_set), target);
                    write_ref(&live_set, next);
                    f_set(s, next, true, tx);
                });
                let (f_wheel, live_wheel) = (Rc::clone(&f), Rc::clone(&live));
                node.on_wheel(move |s: &mut S, ev: WheelEvent, tx: &mut Tx| {
                    if ev.dy.abs() < 0.01 {
                        return false;
                    }
                    let delta = if ev.dy < 0.0 { 1 } else { -1 };
                    let next = b.step_by(read_ref(&live_wheel), delta);
                    write_ref(&live_wheel, next);
                    f_wheel(s, next, true, tx);
                    true
                })
            },
        ));
        self
    }

    #[allow(clippy::too_many_lines)]
    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let diameter = self.diameter.unwrap_or_else(|| Self::official_diameter(sz));
        let pip_h = DIAL_KNOB_HEIGHT.for_size(sz);
        let pip_inset = DIAL_KNOB_INSET.for_size(sz);
        let b = SliderBinding::new(self.value, self.range, self.step, false, None, pip_h);
        let frac = b.frac(b.value);
        let angle_rad = Self::angle_deg_for_frac(frac, self.wrap).to_radians();
        let radius = diameter * 0.5;
        let motion = MacMotion::resolve(SPRING_SLIDER_MAGNIFY, eff_theme.reduce_motion);

        let tracker = Arc::new(DialLiveTracker::new(angle_rad, frac, self.wrap));

        let mut dial = el()
            .key(self.key.clone())
            .role("slider")
            .range_value(f64::from(b.value), b.min64(), b.max64())
            .size(diameter, diameter)
            .radius(radius)
            .focus_ring_radius(radius)
            .token_motion(motion);

        let base_ink = if eff_theme.dark {
            Color::WHITE
        } else {
            Color::BLACK
        };
        let burn_or_dodge = if eff_theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };

        if eff_theme.reduce_transparency {
            let matte = match (eff_theme.dark, eff_state) {
                (true, ControlState::Pressed) => srgb_rgba(78, 80, 90, 0.98),
                (true, ControlState::Hover) => srgb_rgba(64, 66, 75, 0.98),
                (true, ControlState::Disabled) => srgb_rgba(44, 46, 52, 0.95),
                (true, _) => srgb_rgba(54, 56, 64, 0.97),
                (false, ControlState::Pressed) => srgb_rgba(198, 200, 208, 0.98),
                (false, ControlState::Hover) => srgb_rgba(216, 218, 224, 0.98),
                (false, ControlState::Disabled) => srgb_rgba(232, 234, 238, 0.95),
                (false, _) => srgb_rgba(224, 226, 232, 0.97),
            };
            dial = dial
                .fill(matte)
                .border(eff_theme.hairline_dip(), base_ink.alpha(0.28));
        } else if eff_theme.context == SurfaceContext::OverGlass {
            // Official `Dial (121:12063)` Over-Glass: ZERO `apply_liquid_glass`, ZERO drop shadow.
            // Exact dual blend: `OVERLAY` (`0.12` / `0.06` Disabled) + `LINEAR_BURN/DODGE`
            // (`0.07` Idle, `0.13` Clicked, `0.03` Disabled).
            let (ov_a, bd_a) = match eff_state {
                ControlState::Disabled => (0.06, 0.03),
                ControlState::Pressed => (0.12, 0.13),
                ControlState::Hover => (0.12, 0.10),
                _ => (0.12, 0.07),
            };
            dial = apply_vibrant_blend(
                dial,
                &eff_theme,
                base_ink.alpha(ov_a),
                FigmaBlendMode::Overlay,
            );
            let inner_blend = apply_vibrant_blend(
                el().key("dial-blend")
                    .size(diameter, diameter)
                    .absolute(0.0, 0.0)
                    .radius(radius)
                    .a11y_hidden(),
                &eff_theme,
                base_ink.alpha(bd_a),
                burn_or_dodge,
            );
            dial = dial.child(inner_blend);
        } else if eff_state == ControlState::Disabled {
            // Official Content Area Disabled (`4350:9305`): `OVERLAY(0.06)` + `LINEAR_BURN/DODGE(0.03)`.
            dial = apply_vibrant_blend(
                dial,
                &eff_theme,
                base_ink.alpha(0.06),
                FigmaBlendMode::Overlay,
            );
            let inner_blend = apply_vibrant_blend(
                el().key("dial-blend")
                    .size(diameter, diameter)
                    .absolute(0.0, 0.0)
                    .radius(radius)
                    .a11y_hidden(),
                &eff_theme,
                base_ink.alpha(0.03),
                burn_or_dodge,
            );
            dial = dial.child(inner_blend);
        } else {
            // Official Content Area (`4350:9311` Idle `0.08`, `4350:9308` Clicked `0.16`).
            let alpha = match eff_state {
                ControlState::Pressed => 0.16,
                ControlState::Hover => 0.11,
                _ => 0.08,
            };
            dial = dial.fill(base_ink.alpha(alpha));
            if eff_state == ControlState::Rest {
                dial = dial
                    .hover(base_ink.alpha(0.03))
                    .press(base_ink.alpha(0.08));
            }
        }

        if eff_theme.high_contrast && !eff_theme.reduce_transparency {
            dial = dial.border(eff_theme.hairline_dip(), base_ink.alpha(0.45));
        }

        dial = apply_focus_ring_state(
            dial,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        // Continuous arbitrary-angle radial indicator pip (`Knob`, constant `2.0 DIP` width,
        // `DIAL_KNOB_HEIGHT`, `DIAL_KNOB_INSET`, `r = 1000`, zero 0°/90° snapping!).
        let pip_fill = if !enabled {
            palette.label_tertiary
        } else if self.window_active {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let pip_x = (diameter - DIAL_PIP_WIDTH_DIP) * 0.5;
        let pip = el()
            .key("dial-pip")
            .size(DIAL_PIP_WIDTH_DIP, pip_h)
            .absolute(pip_x, pip_inset)
            .radius(CAPSULE_RADIUS_DIP)
            .fill(pip_fill)
            .a11y_hidden();
        let rotor = el()
            .key("dial-rotor")
            .size(diameter, diameter)
            .absolute(0.0, 0.0)
            .origin(0.5, 0.5)
            .live_rotation(tracker.rotation.smooth(motion))
            .a11y_hidden()
            .child(pip);
        dial = dial.child(rotor);

        // Place inline numeric readout inside the face ONLY on oversized custom dials (`>= 44pt`);
        // on all 5 official macOS 27 sizes (`16..36pt`), render the tabular readout cleanly beneath
        // the dial face so it never collides with the rotating `2.0pt` radial indicator pip.
        let value_el = if self.show_value {
            let style = MacTypography::control_label(ControlSize::Mini, true).tabular_nums();
            Some(
                text(format!("{:.0}", b.value))
                    .key("dial-value")
                    .font(style)
                    .color(palette.label_secondary)
                    .a11y_hidden(),
            )
        } else {
            None
        };
        let mut external_value: Option<El> = None;
        if let Some(val_node) = value_el {
            if diameter >= 44.0 {
                dial = dial.center().child(val_node);
            } else {
                external_value = Some(val_node);
            }
        }

        if let Some(l) = &self.label {
            dial = dial.label(l.clone());
        }
        if !enabled {
            dial = dial.focusable(false).disabled(true);
        } else {
            dial = dial.focusable(true).disabled(false);
            if let Some(bind) = self.bind {
                dial = bind(dial, b, tracker, self.wrap, eff_theme.reduce_motion);
            }
        }

        let visible_label = if self.hide_label { None } else { self.label };
        if visible_label.is_some() || external_value.is_some() {
            let mut wrap = col()
                .key(format!("{}-wrap", self.key))
                .gap(3.0)
                .items_center()
                .child(dial);
            if let Some(val_node) = external_value {
                wrap = wrap.child(val_node);
            }
            if let Some(l) = visible_label {
                wrap = wrap.child(
                    text(l)
                        .key("label")
                        .font(MacTypography::control_label(ControlSize::Small, false))
                        .color(if enabled {
                            palette.label_secondary
                        } else {
                            palette.label_tertiary
                        })
                        .a11y_hidden(),
                );
            }
            wrap
        } else {
            dial
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

    #[derive(Default)]
    struct App {
        val: f32,
        done: bool,
        dial: f32,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn slider_track_heights_orthogonal_center_ticked_and_detents_work() {
        assert_eq!(MacSlider::track_height(ControlSize::Mini), 4.0);
        assert_eq!(MacSlider::track_height(ControlSize::Small), 4.0);
        assert_eq!(MacSlider::track_height(ControlSize::Medium), 4.0);
        assert_eq!(MacSlider::track_height(ControlSize::Large), 6.0);
        assert_eq!(MacSlider::track_height(ControlSize::ExtraLarge), 6.0);

        // Mini & Small ticked knobs (including CenterBiasedTicked column 4!) are vertical pills.
        let mini = SliderSizeMetrics::for_size(ControlSize::Mini);
        assert_eq!(
            MacSlider::knob_dimensions(mini, SliderMode::CenterBiasedTicked { count: 5 }),
            (8.0, 16.0, 10.0, 20.0)
        );
        let small = SliderSizeMetrics::for_size(ControlSize::Small);
        assert_eq!(
            MacSlider::knob_dimensions(small, SliderMode::CenterBiasedTicked { count: 5 }),
            (10.0, 18.0, 13.0, 23.0)
        );

        // Magnetic detent captures within ±3.5px of 0.5, and Option/Alt fine_scrub disables it.
        let travel = 160.0;
        let near_center = 0.5 + 1.5 / travel;
        let snapped = apply_slider_magnetic_detent(near_center, travel, true, None, false);
        assert!((snapped - 0.5).abs() < 1e-5, "expected center detent snap, got {snapped}");
        let unsnapped = apply_slider_magnetic_detent(near_center, travel, true, None, true);
        assert!((unsnapped - near_center).abs() < 1e-6, "fine_scrub must bypass detents");

        // MacSliderInteraction: grab-offset zero-jump vs track fly-in, Alt 0.25x fine-scrub, rubber-band.
        let mut inter = MacSliderInteraction::new(0.5, true, Some(5));
        let (jump_on_knob, hit_knob) = inter.pointer_down(104.0, 12.0, 200.0, 20.0, 0.5, false, false);
        assert!(hit_knob);
        assert!(jump_on_knob.is_none(), "grabbing knob must not jump");
        assert!((inter.grab_offset_x() - 4.0).abs() < 1e-4);

        let (fine_frac, _) = inter.pointer_move(124.0, 12.0, true, false);
        // +20px * 0.25 / 180px travel = +0.02777...
        assert!((fine_frac - (0.5 + 5.0 / 180.0)).abs() < 1e-3, "Alt 0.25x fine-scrub: {fine_frac}");

        let (clamped_hi, vis_hi) = inter.pointer_move(400.0, 12.0, false, false);
        assert_eq!(clamped_hi, 1.0);
        assert!(vis_hi > 1.0 && vis_hi < 1.0 + RUBBER_BAND_CONTROL_LIMIT);
    }

    #[test]
    fn dial_official_diameters_zero_ticks_and_vertical_linear_drag_hard_stops() {
        assert_eq!(MacDial::official_diameter(ControlSize::Mini), 16.0);
        assert_eq!(MacDial::official_diameter(ControlSize::Small), 20.0);
        assert_eq!(MacDial::official_diameter(ControlSize::Medium), 24.0);
        assert_eq!(MacDial::official_diameter(ControlSize::Large), 28.0);
        assert_eq!(MacDial::official_diameter(ControlSize::ExtraLarge), 36.0);

        // Vertical linear drag: 150px up = full range; Shift = 0.2x; hard stops -135..+135 + ±6° rubber-band.
        let mut dial = MacDialInteraction::new(0.5, false);
        assert!((dial.visual_angle_deg() - 0.0).abs() < 1e-4);
        dial.pointer_down([12.0, 12.0], 0.5, false);
        let (f1, deg1) = dial.pointer_move([12.0, 12.0 - 75.0], false, false);
        assert!((f1 - 1.0).abs() < 1e-4);
        assert!((deg1 - 135.0).abs() < 1e-3);
        // Dragging further up past max applies +6° rubber-band without jumping to -135°!
        let (f_over, deg_over) = dial.pointer_move([12.0, 12.0 - 300.0], false, false);
        assert_eq!(f_over, 1.0);
        assert!(deg_over > 135.0 && deg_over < 135.0 + DIAL_RUBBER_BAND_MAX_DEG);

        // Shift 0.2x fine-scrub from midpoint: 75px up moves only 0.10 instead of 0.50.
        let mut fine = MacDialInteraction::new(0.5, false);
        fine.pointer_down([12.0, 12.0], 0.5, true);
        let (f_shift, _) = fine.pointer_move([12.0, 12.0 - 75.0], true, false);
        assert!((f_shift - 0.60).abs() < 1e-3, "Shift 0.2x fine dial: {f_shift}");
    }

    #[test]
    fn slider_magnify_lens_metrics_and_modes_work() {
        let med = SliderSizeMetrics::for_size(ControlSize::Medium);
        assert_eq!(
            MacSlider::knob_dimensions(med, SliderMode::Continuous),
            (20.0, 16.0, 25.0, 20.0)
        );
        let mini = SliderSizeMetrics::for_size(ControlSize::Mini);
        assert_eq!(
            MacSlider::knob_dimensions(mini, SliderMode::Ticked { count: 5 }),
            (8.0, 16.0, 10.0, 20.0)
        );

        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            col()
                .padding(16.0)
                .gap(12.0)
                .child(
                    MacSlider::new("sl", s.val)
                        .range(0.0..=100.0)
                        .center_biased(true)
                        .ticks(Some(5))
                        .width(200.0)
                        .dragging(!s.done)
                        .on_change(|s: &mut App, v, done| {
                            s.val = v;
                            s.done = done;
                        })
                        .build(&th),
                )
                .child(
                    MacDial::new("dial", s.dial)
                        .range(0.0..=100.0)
                        .context(SurfaceContext::OverGlass)
                        .on_change(|s: &mut App, v, _| s.dial = v)
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(
            App {
                val: 50.0,
                done: true,
                dial: 50.0,
            },
            view,
            (320.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        // Verify CenterBiased + Ticked has BOTH on-track midline and sub-track Tick - Center,
        // and MacDial has official 24 DIP Medium diameter with ZERO internal tick dots.
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("center-midline-track")));
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("center-midline")));
        assert!(
            !rt.elements()
                .iter()
                .any(|e| e.key.as_deref().is_some_and(|k| k.starts_with("dial-tick-"))),
            "MacDial must have zero fabricated internal tick dots"
        );
        let dr = rect_of(&rt, "dial");
        assert!((dr[2] - 24.0).abs() < 0.1 && (dr[3] - 24.0).abs() < 0.1);
        let pip = rect_of(&rt, "dial-pip");
        assert!((pip[2] - DIAL_PIP_WIDTH_DIP).abs() < 0.1);

        let r = rect_of(&rt, "sl");
        let y = r[1] + r[3] * 0.5;
        // Drag right and cancel via Escape -> value reverts to 50.0.
        rt.pointer_down(r[0] + r[2] - 12.0, y);
        rt.pointer_move(r[0] + r[2] - 6.0, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.val > 80.0);
        assert!(!rt.state.done);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!((rt.state.val - 50.0).abs() < 1e-4);
        assert!(rt.state.done);
        rt.pointer_up(r[0] + r[2] - 6.0, y);
        rt.frame(1.0 / 60.0);

        // Dial vertical upward drag of 75px moves from 50.0 -> 100.0 (150px full range).
        let dcx = dr[0] + dr[2] * 0.5;
        let dcy = dr[1] + dr[3] * 0.5;
        rt.pointer_down(dcx, dcy);
        rt.pointer_move(dcx, dcy - 75.0);
        rt.pointer_up(dcx, dcy - 75.0);
        rt.frame(1.0 / 60.0);
        assert!(
            (rt.state.dial - 100.0).abs() < 1.5,
            "vertical 75px upward drag should reach 100, got {}",
            rt.state.dial
        );
    }
}
