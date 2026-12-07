//! macOS 27.0.2 toggle controls: `MacSwitch`, `MacCheckbox`, `MacRadio`, and `MacRadioGroup`.
//!
//! Enforces macOS 27 Liquid Glass specification rules (`track-2-glass-controls.md` & `interactions.md` §1.1–1.2):
//! - `MacSwitch`: strict `Off / On`, exact 5-size symmetric pressed `MagnifyLens` overhang
//!   `(-5,8) / (-5,9) / (-6,10) / (-6.5,11.5) / (-9,16)`, real 3-layer WGSL `apply_magnify_lens`
//!   (`hollow_shadow = true`), `_Kit/Knobs` `1.00 / 0.8753` idle opacity with `(0,3) r=36 a=0.05`
//!   soft shadow and zero stroke, continuous pointer drag + rubber-band + velocity stretch +
//!   inertial flick (`MacSwitchInteraction`).
//! - `MacCheckbox`: tri-state `Unchecked / Checked / Mixed`, official `3/3/3/5/7 DIP` label gap,
//!   proportional variable-width checkmark glyph, `_Kit/Glyphs` inactive neutral `0.70 / 0.22`,
//!   and armed-inside `0.94` press shrink with escape-cancel.
//! - `MacRadio` / `MacRadioGroup`: tri-state `Unchecked / Checked / Mixed` (`RADIO_DOT_WIDTH` dot
//!   with zero shadow, `RADIO_DASH_WIDTH × RADIO_DASH_HEIGHT` dash), `3/3/3/5/7 DIP` label gap,
//!   decoupled group row/column gaps, and roving keyboard arrow selection.

mod checkbox;
mod interaction;
mod radio;
mod shared;
mod switch;
mod switch_tracker;

#[cfg(test)]
mod tests;

pub use checkbox::MacCheckbox;
pub use interaction::{MacPressArmInteraction, MacSwitchInteraction, SwitchFrameSample};
pub use radio::{MacRadio, MacRadioGroup};
pub(crate) use shared::kit_knob_idle_fill;
pub use shared::{
    CheckState, KIT_KNOB_COMPOSITE_ALPHA, RADIO_GROUP_HORIZONTAL_GAP, RADIO_GROUP_VERTICAL_GAP,
    SWITCH_FLICK_PROJECTION_SECS, SWITCH_PRE_PRESS_INSET, SWITCH_TAP_MAX_DURATION_MS,
    TOGGLE_ARMED_PRESS_SCALE,
};
pub use switch::MacSwitch;
pub use switch_tracker::switch_knob_rect_at;
