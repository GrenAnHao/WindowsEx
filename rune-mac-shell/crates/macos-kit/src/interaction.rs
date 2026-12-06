//! Shared macOS 27 (Liquid Glass) interaction state machines & gesture physics primitives
//! (`.agents/skills/macos27-rune-spec/interactions.md` §0 & `SKILL.md` §4).
//!
//! Provides the 5 foundational primitives shared across Switch, Slider, Dial, Segmented Control,
//! Stepper, Button, Menu, Popover, and Scrollbar without duplicating physics code:
//! 1. [`PointerSession`] + [`VelocityTracker`] (`DRAG_SLOP_PX = 3.0`, `80ms` sliding window)
//! 2. [`Spring1D`] & [`Spring2D`] (Apple SwiftUI `response / dampingFraction`, zero-hitch momentum inheritance)
//! 3. [`rubber_band`] & [`rubber_band_signed`] (Apple asymptotic overscroll damping)
//! 4. [`HoldRepeater`] (immediate first fire -> `400ms` delay -> `90ms` -> `1500ms` turbo `35ms`, pauses outside)
//! 5. [`TransientGlassDriver`] (continuous Rest <-> MagnifyLens refraction, frost, rim, overhang & velocity stretch)

mod caret_surface;
mod hold_repeater;
mod pointer;
mod rubber_band;
mod spring;
mod transient_glass;

#[cfg(test)]
mod tests;

pub use caret_surface::{
    CARET_BREATHE_ALPHA_MIN, CARET_BREATHE_ALPHA_SPAN, CARET_BREATHE_PERIOD_SECS,
    CARET_TYPING_SOLID_SECS, INPUT_FOCUS_RING_START_SCALE, INPUT_FOCUS_SPRING_SECS,
    INPUT_HOVER_TRANSITION_SECS, InputSurfaceTransition, caret_breathing_alpha, caret_needs_redraw,
};
pub use hold_repeater::{
    HOLD_INITIAL_DELAY_MS, HOLD_REPEAT_INTERVAL_MS, HOLD_TURBO_INTERVAL_MS,
    HOLD_TURBO_THRESHOLD_MS, HoldRepeater,
};
pub use pointer::{
    DRAG_SLOP_PX, PointerEndOutcome, PointerPhase, PointerSession, VELOCITY_WINDOW_MS,
    VelocityTracker,
};
pub use rubber_band::{
    RUBBER_BAND_CONTROL_COEFF, RUBBER_BAND_CONTROL_LIMIT, RUBBER_BAND_SCROLL_COEFF, rubber_band,
    rubber_band_signed,
};
pub use spring::{Spring1D, Spring2D, SpringPreset};
pub use transient_glass::{TransientGlassDriver, TransientGlassSample};
