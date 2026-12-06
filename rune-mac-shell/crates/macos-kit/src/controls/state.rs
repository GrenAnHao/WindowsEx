//! Shared control state/theme helpers for `controls` builders.
//!
//! Pure resolution and overlay helpers used by every control: effective theme
//! and state resolution, shared-cell access, and calibrated hover/press overlays.

use std::cell::RefCell;
use std::rc::Rc;

use rune::Color;

use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::sizes::ControlSize;

/// Resolves an effective `MacTheme` with optional builder-level `size` and `context` overrides.
#[inline]
pub(crate) fn resolved_theme(
    base: &MacTheme,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
) -> MacTheme {
    let mut th = *base;
    if let Some(s) = size {
        th = th.with_size(s);
    }
    if let Some(c) = context {
        th = th.with_context(c);
    }
    th
}

/// Resolves effective [`ControlState`], normalizing `.disabled(true)` into [`ControlState::Disabled`].
#[inline]
pub(crate) const fn effective_state(state: ControlState, disabled: bool) -> ControlState {
    if disabled {
        ControlState::Disabled
    } else {
        state
    }
}

/// Reads a `Copy` value from a shared `RefCell` without invoking `.get()`.
#[inline]
pub(crate) fn read_ref<T: Copy>(cell: &Rc<RefCell<T>>) -> T {
    *cell.borrow()
}

/// Writes a value into a shared `RefCell`.
#[inline]
pub(crate) fn write_ref<T>(cell: &Rc<RefCell<T>>, value: T) {
    *cell.borrow_mut() = value;
}

/// Bounds-checked slice element lookup without invoking `.get()`.
#[inline]
pub(crate) fn slice_at<T: Copy>(slice: &[T], index: usize) -> Option<T> {
    if index < slice.len() {
        Some(slice[index])
    } else {
        None
    }
}

/// Calibrated neutral hover overlay matching theme polarity and `SurfaceContext`.
#[inline]
pub(crate) fn hover_overlay_color(theme: &MacTheme) -> Color {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    if theme.dark {
        Color::WHITE.alpha(if over_glass { 0.10 } else { 0.07 })
    } else {
        Color::BLACK.alpha(if over_glass { 0.08 } else { 0.05 })
    }
}

/// Calibrated neutral press overlay matching theme polarity and `SurfaceContext`.
#[inline]
pub(crate) fn press_overlay_color(theme: &MacTheme) -> Color {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    if theme.dark {
        Color::WHITE.alpha(if over_glass { 0.16 } else { 0.12 })
    } else {
        Color::BLACK.alpha(if over_glass { 0.13 } else { 0.10 })
    }
}
