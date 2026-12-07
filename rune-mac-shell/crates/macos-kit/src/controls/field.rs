//! macOS 27.0.2 text input controls: `MacTextField`, `MacSecureField`, `MacSearchField`,
//! and `MacComboBox`.
//!
//! Module 6 — Real GPU Breathing Caret + 3-State High-Contrast Liquid Glass Input:
//! - Independent GPU rounded-rectangle caret primitive (`2.0 DIP` wide, `round(line_height * 0.84)`
//!   tall, `r = 1.0 DIP`, fixed system accent blue `#007AFF`), positioned via exact Parley prefix
//!   width measurement (`measure_prefix_caret_x` / `measure_edit_caret_x`) across Latin, digits,
//!   CJK, secure bullets, and IME composition — zero ASCII `|` concatenation anywhere.
//! - Native smooth cosine breathing blink state machine ([`CaretBlinkState`]): `0.50 s` solid hold
//!   after typing, deletion, arrow movement, or click focus (`alpha = 1.0`), followed by a `1.0 s`
//!   smooth cosine breathing cycle (`0.06 + 0.94 * (0.5 + 0.5 * cos(phase))`); stops redraws and
//!   hides immediately when unfocused, and locks solid with zero redraws under `Reduce Motion` or
//!   OS blink-off accessibility settings.
//! - 3-State High-Contrast Smoked Liquid Glass surface (`Rest` `blur_sigma = 12px` Dark
//!   `rgba(20,22,28,0.58)` + sheen `0.07` / Light `rgba(255,255,255,0.74)` + `0.04`; `Hovered`
//!   `120 ms` smooth lift to `0.66` + border `0.24`; `Focused` `150 ms` spring jump to Dark
//!   `rgba(34,36,46,0.88)` / Light `rgba(255,255,255,0.96)` + dual `#007AFF` `1.0 DIP` crisp inner
//!   ring and `3.5 DIP` `alpha = 0.42` outer glow contracting from `1.04x` to `1.00x`).
//! - All 4 `MacSearchField` styles: `ToolbarPill`, `ContentAreaPill`, `DialogRoundedRect`, and
//!   `Sidebar` (`28 DIP` tall, `8 DIP` continuous squircle, `8 DIP` left inset with `13 DIP` vector
//!   magnifying glass, dual-stage `Escape`, and focus-preserving circular `(×)` clear button).

mod action_chain;
mod caret;
mod combo_box;
mod search_field;
mod secure_field;
mod shared;
mod surface;
mod text_field;

#[cfg(test)]
mod tests;

pub use caret::{
    CaretBlinkState, caret_accent_blue, caret_height_dip, caret_y_dip, hit_test_char_offset,
    measure_edit_caret_x, measure_prefix_caret_x,
};
pub use combo_box::MacComboBox;
pub use search_field::MacSearchField;
pub use secure_field::MacSecureField;
pub use shared::{
    CARET_ACCENT_BLUE_RGB, CARET_BLINK_PERIOD_MS, CARET_CORNER_RADIUS_DIP, CARET_HEIGHT_FONT_RATIO,
    CARET_HEIGHT_LINE_RATIO, CARET_TYPING_SOLID_MS, CARET_WIDTH_DIP, FOCUS_RING_ENTER_SPRING,
    FOCUS_RING_EXIT_SPRING, FOCUS_RING_INNER_SPREAD_DIP, FOCUS_RING_START_SPREAD_DIP,
    FOCUS_RING_TARGET_OUTER_SPREAD_DIP, SIDEBAR_SEARCH_GLYPH_DIP, SIDEBAR_SEARCH_HEIGHT_DIP,
    SIDEBAR_SEARCH_INSET_X_DIP, SIDEBAR_SEARCH_RADIUS_DIP,
};
pub use surface::SearchFieldStyle;
pub use text_field::MacTextField;

// Internal cross-submodule items (visible to `field` children via these re-exports).
use action_chain::{FocusActionChain, KeyActionChain, TxActionChain};
use shared::{
    AnyBoolTxCb, AnyKeyTxCb, AnyTxCb, BlinkLens, CARET_BREATHE_CYCLE, CONTENT_AREA_SEARCH_RADIUS_DIP,
    DIALOG_SEARCH_RADIUS_DIP, EditHook, EditLens, FocusAttachFn, INPUT_FOCUS_SPRING,
    INPUT_HOVER_SPRING, KeyAttachFn, TxAttachFn,
};
use surface::{
    attach_edit_hooks, build_editor_layer, field_placeholder_color, field_surface, field_text_ink,
    field_text_style, wire_caret_blink_lens,
};
