//! Shared constants and callback type aliases for `controls::field` submodules.

use std::any::Any;
use std::rc::Rc;

use rune::{Cycle, El, KeyEvent, Spring, TextEdit, Tx};

use crate::interaction::{
    CARET_BREATHE_PERIOD_SECS, INPUT_FOCUS_SPRING_SECS, INPUT_HOVER_TRANSITION_SECS,
};
use crate::materials::{FOCUS_BORDER_WIDTH_DIP, FOCUS_RING_OUTER_SPREAD_DIP};

use super::CaretBlinkState;
pub(super) type EditLens<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut TextEdit>;
pub(super) type BlinkLens<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState>;
pub(super) type EditHook = Box<dyn FnOnce(El) -> El>;
pub(super) type AnyTxCb = Rc<dyn Fn(&mut dyn Any, &mut Tx)>;
pub(super) type AnyBoolTxCb = Rc<dyn Fn(&mut dyn Any, bool, &mut Tx)>;
pub(super) type AnyKeyTxCb = Rc<dyn Fn(&mut dyn Any, &KeyEvent, &mut Tx) -> bool>;
pub(super) type TxAttachFn = Box<dyn FnOnce(El, Vec<AnyTxCb>) -> El>;
pub(super) type FocusAttachFn = Box<dyn FnOnce(El, Vec<AnyBoolTxCb>) -> El>;
pub(super) type KeyAttachFn = Box<dyn FnOnce(El, Vec<AnyTxCb>, Vec<AnyKeyTxCb>, Vec<AnyKeyTxCb>) -> El>;

/// Native macOS 27 GPU insertion caret width (`2.0 DIP`).
pub const CARET_WIDTH_DIP: f32 = 2.0;

/// Native macOS 27 GPU insertion caret corner radius (`1.0 DIP`, full semicircular cap for `2.0 DIP` width).
pub const CARET_CORNER_RADIUS_DIP: f32 = 1.0;

/// Caret vertical height proportion relative to text `font_size` (`round(font_size * 1.22)`).
pub const CARET_HEIGHT_FONT_RATIO: f32 = 1.22;

/// Legacy line-height caret ratio preserved for compatibility diagnostics.
pub const CARET_HEIGHT_LINE_RATIO: f32 = 0.84;

/// Fixed macOS system accent blue RGB (`#007AFF`) used for the insertion caret and focus ring.
pub const CARET_ACCENT_BLUE_RGB: (u8, u8, u8) = (0x00, 0x7A, 0xFF);

/// Official macOS 27 insertion caret breathing cycle period (`1000 ms`).
pub const CARET_BLINK_PERIOD_MS: u64 = 1000;

/// Duration (`500 ms`) after typing, deletion, arrow move, or click focus during which the caret
/// stays forced solid (`alpha = 1.0`) before entering smooth cosine breathing.
pub const CARET_TYPING_SOLID_MS: u64 = 500;

/// Smooth `120 ms` transition for Rest <-> Hovered input surface elevation.
pub const INPUT_HOVER_SPRING: Spring = Spring::new(INPUT_HOVER_TRANSITION_SECS, 0.0);

/// Snappy `150 ms` spring for Focused high-contrast backing & `#007AFF` focus ring entry.
pub const INPUT_FOCUS_SPRING: Spring = Spring::new(INPUT_FOCUS_SPRING_SECS, 0.0);

/// Focus ring tighten-in spring (`150 ms`, critically damped).
pub const FOCUS_RING_ENTER_SPRING: Spring = INPUT_FOCUS_SPRING;

/// Focus ring fade-out spring (`120 ms`, critically damped).
pub const FOCUS_RING_EXIT_SPRING: Spring = INPUT_HOVER_SPRING;

/// Initial unfocused outer focus ring spread (`6.5 DIP`, matching `1.04x -> 1.00x` contraction).
pub const FOCUS_RING_START_SPREAD_DIP: f32 = 6.5;

/// Locked focused outer focus ring halo spread (`3.0 DIP`, flush `d = 0.0..+3.0 DIP`).
pub const FOCUS_RING_TARGET_OUTER_SPREAD_DIP: f32 = FOCUS_RING_OUTER_SPREAD_DIP;

/// Locked focused crisp border stroke width (`1.0 DIP`, `#007AFF @ 0.88`).
pub const FOCUS_RING_INNER_SPREAD_DIP: f32 = FOCUS_BORDER_WIDTH_DIP;

/// Module 1.1 full-height sidebar `SearchField` fixed height (`28.0 DIP`).
pub const SIDEBAR_SEARCH_HEIGHT_DIP: f32 = 28.0;

/// Module 1.1 full-height sidebar `SearchField` superellipse corner radius (`8.0 DIP`).
pub const SIDEBAR_SEARCH_RADIUS_DIP: f32 = 8.0;

/// Module 1.1 / Module 6 `SearchField` horizontal inset (`8.0 DIP` leading magnifying glass).
pub const SIDEBAR_SEARCH_INSET_X_DIP: f32 = 8.0;

/// Module 1.1 / Module 6 `SearchField` vector magnifying glass size (`13.0 DIP`).
pub const SIDEBAR_SEARCH_GLYPH_DIP: f32 = 13.0;

/// Content Area Search Field pill corner radius (`480:760`, `r = 100.0 pt`).
pub(super) const CONTENT_AREA_SEARCH_RADIUS_DIP: f32 = 100.0;

/// Save Dialog Search Field rounded-rect corner radius override (`4361:10588`, `r = 8.0 pt`).
pub(super) const DIALOG_SEARCH_RADIUS_DIP: f32 = 8.0;

/// Smooth `1.0 s` cosine breathing opacity cycle (`0.06 + 0.94 * (0.5 + 0.5 * cos(u * TAU))`)
/// sampled at 17 points across `[0.0, 1.0]` for seamless GPU display-rate animation without per-frame
/// view rebuilds; locks solid `1.0` under `Reduce Motion` and halts immediately when unmounted.
pub(super) const CARET_BREATHE_CYCLE: Cycle = Cycle {
    period: CARET_BREATHE_PERIOD_SECS,
    phase: 0.0,
    stops: &[
        (0.0000, 1.0000),
        (0.0625, 0.9642),
        (0.1250, 0.8623),
        (0.1875, 0.7099),
        (0.2500, 0.5300),
        (0.3125, 0.3501),
        (0.3750, 0.1977),
        (0.4375, 0.0958),
        (0.5000, 0.0600),
        (0.5625, 0.0958),
        (0.6250, 0.1977),
        (0.6875, 0.3501),
        (0.7500, 0.5300),
        (0.8125, 0.7099),
        (0.8750, 0.8623),
        (0.9375, 0.9642),
        (1.0000, 1.0000),
    ],
    still: 1.0,
    fps: Cycle::DISPLAY_RATE,
};