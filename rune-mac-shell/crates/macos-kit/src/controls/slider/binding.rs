//! Slider & dial range binding, constants, modes, and `±3.5px` magnetic detent math.

use std::ops::RangeInclusive;

use rune::Spring;

/// Magnetic detent capture half-width in DIPs (`interactions.md` §1.3).
pub const SLIDER_DETENT_RADIUS_PX: f32 = 3.5;

/// `Option / Alt` fine-scrub sensitivity multiplier (`interactions.md` §1.3).
pub const SLIDER_FINE_SCRUB_SCALE: f32 = 0.25;

/// Track-click fly-in spring duration (`0.22s`, `interactions.md` §1.3).
pub const SLIDER_TRACK_FLY_SPRING: Spring = Spring::new(0.22, 0.0);

/// Constant official radial indicator pip width on [`super::MacDial`] (`121:12063`).
pub const DIAL_PIP_WIDTH_DIP: f32 = 2.0;

/// Full-range vertical drag distance (px) for [`super::MacDial`] (`interactions.md` §1.3).
pub const DIAL_DRAG_RANGE_PX: f32 = 150.0;

/// `Shift` fine-scrub multiplier for [`super::MacDial`] (`interactions.md` §1.3).
pub const DIAL_FINE_SCRUB_SCALE: f32 = 0.20;

/// Hard minimum stop angle (degrees from 12 o'clock) for non-wrapping [`super::MacDial`].
pub const DIAL_MIN_ANGLE_DEG: f32 = -135.0;

/// Hard maximum stop angle (degrees from 12 o'clock) for non-wrapping [`super::MacDial`].
pub const DIAL_MAX_ANGLE_DEG: f32 = 135.0;

/// Maximum rubber-band visual angle overshoot (degrees) past dial hard stops (`interactions.md` §1.3).
pub const DIAL_RUBBER_BAND_MAX_DEG: f32 = 6.0;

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
pub(super) struct SliderBinding {
    pub(super) value: f32,
    pub(super) min: f32,
    pub(super) max: f32,
    pub(super) explicit_step: Option<f64>,
    pub(super) kbd_step: f64,
    pub(super) knob_w: f32,
    pub(super) center_biased: bool,
    pub(super) ticks: Option<usize>,
}

impl SliderBinding {
    pub(super) fn new(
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

    pub(super) fn min64(self) -> f64 {
        f64::from(self.min)
    }

    pub(super) fn max64(self) -> f64 {
        f64::from(self.max)
    }

    pub(super) fn span64(self) -> f64 {
        self.max64() - self.min64()
    }

    pub(super) fn frac(self, v: f32) -> f32 {
        let span = self.span64();
        if span > 0.0 && span.is_finite() && !v.is_nan() {
            ((f64::from(v) - self.min64()) / span).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    pub(super) fn snap(self, target: f64, allow_step_snap: bool) -> f32 {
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

    pub(super) fn value_for_frac(self, frac: f32, allow_step_snap: bool) -> f32 {
        let f = f64::from(frac.clamp(0.0, 1.0));
        self.snap(self.min64() + f * self.span64(), allow_step_snap)
    }

    pub(super) fn step_by(self, current: f32, delta: i32) -> f32 {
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

    pub(super) fn value_from_a11y(self, current: f32, target: f64) -> f32 {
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
