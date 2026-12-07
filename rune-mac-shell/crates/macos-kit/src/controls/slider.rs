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

mod binding;
mod dial;
mod interaction;
mod linear;

#[cfg(test)]
mod tests;

pub use binding::{
    DIAL_DRAG_RANGE_PX, DIAL_FINE_SCRUB_SCALE, DIAL_MAX_ANGLE_DEG, DIAL_MIN_ANGLE_DEG,
    DIAL_PIP_WIDTH_DIP, DIAL_RUBBER_BAND_MAX_DEG, SLIDER_DETENT_RADIUS_PX,
    SLIDER_FINE_SCRUB_SCALE, SLIDER_TRACK_FLY_SPRING, SliderMode, apply_slider_magnetic_detent,
};
pub use dial::{MacDial, MacDialInteraction};
pub use interaction::MacSliderInteraction;
pub use linear::MacSlider;

use binding::SliderBinding;
use interaction::{SliderLiveTracker, SliderVisualEnv, cached_slider_tracker, handle_slider_drag};
