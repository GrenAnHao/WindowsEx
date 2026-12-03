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

use std::any::Any;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rune::{
    Align, AutoComplete, Color, Cycle, El, HasPopup, Icon, Key, KeyEvent, Shadow, Side, Spring,
    TextEdit, TextStyle, Tx, col, el, icon, row, text, text_input,
};

use crate::icons::MacIcon;
use crate::interaction::{
    CARET_BREATHE_PERIOD_SECS, CARET_TYPING_SOLID_SECS, INPUT_FOCUS_SPRING_SECS,
    INPUT_HOVER_TRANSITION_SECS, caret_breathing_alpha, caret_needs_redraw,
};
use crate::materials::{
    FOCUS_BORDER_WIDTH_DIP, FOCUS_RING_OUTER_SPREAD_DIP, apply_elevation_shadow,
    apply_input_focus_ring, apply_liquid_glass, apply_liquid_glass_with_spec,
};
use crate::motion::{MacMotion, SPRING_MENU_OPEN};
use crate::theme::{ControlState, GlassBackdropMode, MacTheme, SurfaceContext};
use crate::tokens::colors::{MacAccent, over_color, srgb_rgba};
use crate::tokens::glass::{
    FloatingElevation, GlassTier, InputSurfaceSpec, InputSurfaceState, input_surface_spec,
};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, COMBO_BUTTON_WIDTH, COMBO_CHEVRON_FONT_SIZE, ControlSize,
    FIELDS_INSET_LEFT, FIELDS_INSET_RIGHT, FIELDS_SEARCH_GLYPH_FONT_SIZE,
    FIELDS_SEARCH_GLYPH_LEADING, GLOBAL_HEIGHT, GLOBAL_RADIUS, MENU_CORNER_RADIUS_DIP,
    MENU_HEIGHT, MENU_ITEM_RADIUS_DIP, MENU_PAD_X_DIP, MENU_PAD_Y_DIP,
};
use crate::tokens::typography::{
    MacTypography, normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use super::{ControlActs, effective_state, hover_overlay_color, resolved_theme};

type EditLens<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut TextEdit>;
type BlinkLens<S> = Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState>;
type EditHook = Box<dyn FnOnce(El) -> El>;
type AnyTxCb = Rc<dyn Fn(&mut dyn Any, &mut Tx)>;
type AnyBoolTxCb = Rc<dyn Fn(&mut dyn Any, bool, &mut Tx)>;
type AnyKeyTxCb = Rc<dyn Fn(&mut dyn Any, &KeyEvent, &mut Tx) -> bool>;
type TxAttachFn = Box<dyn FnOnce(El, Vec<AnyTxCb>) -> El>;
type FocusAttachFn = Box<dyn FnOnce(El, Vec<AnyBoolTxCb>) -> El>;
type KeyAttachFn = Box<dyn FnOnce(El, Vec<AnyTxCb>, Vec<AnyKeyTxCb>, Vec<AnyKeyTxCb>) -> El>;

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
const CONTENT_AREA_SEARCH_RADIUS_DIP: f32 = 100.0;

/// Save Dialog Search Field rounded-rect corner radius override (`4361:10588`, `r = 8.0 pt`).
const DIALOG_SEARCH_RADIUS_DIP: f32 = 8.0;

/// Smooth `1.0 s` cosine breathing opacity cycle (`0.06 + 0.94 * (0.5 + 0.5 * cos(u * TAU))`)
/// sampled at 17 points across `[0.0, 1.0]` for seamless GPU display-rate animation without per-frame
/// view rebuilds; locks solid `1.0` under `Reduce Motion` and halts immediately when unmounted.
const CARET_BREATHE_CYCLE: Cycle = Cycle {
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

// ---------------------------------------------------------------------------
// Safe Non-Generic Event Chains (Zero Overwrite Across Multiple Builder Hooks)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct TxActionChain {
    cbs: Vec<AnyTxCb>,
    attach: Option<TxAttachFn>,
}

impl TxActionChain {
    fn is_empty(&self) -> bool {
        self.cbs.is_empty()
    }

    fn push_with<S: 'static>(
        &mut self,
        front: bool,
        f: impl Fn(&mut S, &mut Tx) + 'static,
        make_attach: fn(El, Vec<AnyTxCb>) -> El,
    ) {
        let cb: AnyTxCb = Rc::new(move |any: &mut dyn Any, tx: &mut Tx| {
            if let Some(s) = any.downcast_mut::<S>() {
                f(s, tx);
            }
        });
        if front {
            self.cbs.insert(0, cb);
        } else {
            self.cbs.push(cb);
        }
        if self.attach.is_none() {
            self.attach = Some(Box::new(make_attach));
        }
    }

    fn push_press<S: 'static>(&mut self, front: bool, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_press<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_press_tx(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(front, f, attach_press::<S>);
    }

    fn push_input_change<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_change<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_input_change(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(false, f, attach_change::<S>);
    }

    fn push_input_selection<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_sel<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_input_selection(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(false, f, attach_sel::<S>);
    }

    fn push_submit<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        fn attach_submit<S: 'static>(el: El, cbs: Vec<AnyTxCb>) -> El {
            el.on_submit(move |s: &mut S, tx: &mut Tx| {
                let any: &mut dyn Any = s;
                for cb in &cbs {
                    cb(any, tx);
                }
            })
        }
        self.push_with(false, f, attach_submit::<S>);
    }

    fn apply(self, el: El, enabled: bool) -> El {
        if !enabled || self.cbs.is_empty() {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            el
        }
    }
}

#[derive(Default)]
struct FocusActionChain {
    cbs: Vec<AnyBoolTxCb>,
    attach: Option<FocusAttachFn>,
}

impl FocusActionChain {
    fn push<S: 'static>(&mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) {
        self.cbs.push(Rc::new(move |any: &mut dyn Any, focused, tx: &mut Tx| {
            if let Some(s) = any.downcast_mut::<S>() {
                f(s, focused, tx);
            }
        }));
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, cbs| {
                el.on_focus_change(move |s: &mut S, focused: bool, tx: &mut Tx| {
                    let any: &mut dyn Any = s;
                    for cb in &cbs {
                        cb(any, focused, tx);
                    }
                })
            }));
        }
    }

    fn apply(self, el: El, enabled: bool) -> El {
        if !enabled || self.cbs.is_empty() {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            el
        }
    }
}

#[derive(Default)]
struct KeyActionChain {
    observers: Vec<AnyTxCb>,
    handlers: Vec<AnyKeyTxCb>,
    fallback: Vec<AnyKeyTxCb>,
    attach: Option<KeyAttachFn>,
}

impl KeyActionChain {
    fn ensure_attacher<S: 'static>(&mut self) {
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, observers, handlers, fallback| {
                el.on_input_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                    let any: &mut dyn Any = s;
                    for obs in &observers {
                        obs(any, tx);
                    }
                    for h in &handlers {
                        if h(any, ev, tx) {
                            return true;
                        }
                    }
                    for fb in &fallback {
                        if fb(any, ev, tx) {
                            return true;
                        }
                    }
                    false
                })
            }));
        }
    }

    fn push_observer<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        self.observers.push(Rc::new(move |any: &mut dyn Any, tx: &mut Tx| {
            if let Some(s) = any.downcast_mut::<S>() {
                f(s, tx);
            }
        }));
        self.ensure_attacher::<S>();
    }

    fn push_handler<S: 'static>(&mut self, f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static) {
        self.handlers
            .push(Rc::new(move |any: &mut dyn Any, ev: &KeyEvent, tx: &mut Tx| {
                any.downcast_mut::<S>().is_some_and(|s| f(s, ev, tx))
            }));
        self.ensure_attacher::<S>();
    }

    fn push_fallback<S: 'static>(
        &mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) {
        self.fallback
            .push(Rc::new(move |any: &mut dyn Any, ev: &KeyEvent, tx: &mut Tx| {
                any.downcast_mut::<S>().is_some_and(|s| f(s, ev, tx))
            }));
        self.ensure_attacher::<S>();
    }

    fn apply(self, el: El, enabled: bool) -> El {
        if !enabled
            || (self.observers.is_empty()
                && self.handlers.is_empty()
                && self.fallback.is_empty())
        {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.observers, self.handlers, self.fallback)
        } else {
            el
        }
    }
}

// ---------------------------------------------------------------------------
// Caret Metrics, Prefix Measurement & Cosine Breathing Blink State Machine
// ---------------------------------------------------------------------------

/// Returns the fixed system accent blue `#007AFF` caret color with straight opacity `alpha`.
#[inline]
pub fn caret_accent_blue(alpha: f32) -> Color {
    srgb_rgba(
        CARET_ACCENT_BLUE_RGB.0,
        CARET_ACCENT_BLUE_RGB.1,
        CARET_ACCENT_BLUE_RGB.2,
        alpha.clamp(0.0, 1.0),
    )
}

/// Computes the exact GPU insertion caret height (`(font_size * 1.22).round()`), clamped inside
/// `field_h` so the rounded cap never clips vertically or extends disproportionately below CJK ink.
#[inline]
pub fn caret_height_dip(font_size: f32, field_h: f32) -> f32 {
    let raw = if font_size.is_finite() && font_size > 0.0 {
        (font_size * CARET_HEIGHT_FONT_RATIO).round()
    } else {
        16.0
    };
    let max_h = (field_h - 2.0).max(8.0);
    raw.clamp(8.0, max_h)
}

/// Computes the exact GPU insertion caret top Y coordinate (`(y_mid - caret_h * 0.5).round()`)
/// centered strictly on the single-line container midline `y_mid = container_y + field_h * 0.5`.
#[inline]
pub fn caret_y_dip(container_y: f32, field_h: f32, caret_h: f32) -> f32 {
    let y_mid = container_y + field_h * 0.5;
    (y_mid - caret_h * 0.5).round().max(container_y)
}

/// Measures the exact horizontal offset `caret_x` (in DIPs) for `cursor_char_offset` characters
/// into `text` using Rune's Parley text shaper (`rune::text::advance`), accurately handling Latin,
/// digits, CJK ideographs, and punctuation.
pub fn measure_prefix_caret_x(text: &str, cursor_char_offset: usize, style: TextStyle) -> f32 {
    if text.is_empty() || cursor_char_offset == 0 {
        return 0.0;
    }
    let prefix_end = text
        .char_indices()
        .nth(cursor_char_offset)
        .map_or(text.len(), |(byte_idx, _)| byte_idx);
    if prefix_end == 0 {
        return 0.0;
    }
    let w = rune::text::advance(&text[..prefix_end], style);
    if w.is_finite() && w > 0.0 { w } else { 0.0 }
}

/// Measures the exact horizontal offset `caret_x` (in DIPs) for a [`TextEdit`]'s active cursor
/// position, supporting plain text, masked secure bullets (`•`), and active IME preedit slices.
pub fn measure_edit_caret_x(edit: &TextEdit, style: TextStyle) -> f32 {
    if edit.is_secure() && !edit.is_revealed() {
        let clamped = edit.text.floor_char_boundary(edit.focus.min(edit.text.len()));
        let char_offset = edit.text[..clamped].chars().count();
        let (disp, _) = edit.display();
        return measure_prefix_caret_x(&disp, char_offset, style);
    }
    if let Some((pre, cursor)) = edit.preedit() {
        let (disp, pre_range) = edit.display();
        let pre_start = pre_range.map_or(edit.range().0, |(s, _)| s);
        let caret_in_pre = cursor.map_or(pre.len(), |(_, end)| end.min(pre.len()));
        let disp_byte = disp.floor_char_boundary((pre_start + caret_in_pre).min(disp.len()));
        if disp_byte == 0 {
            return 0.0;
        }
        let w = rune::text::advance(&disp[..disp_byte], style);
        return if w.is_finite() && w > 0.0 { w } else { 0.0 };
    }
    let clamped = edit.text.floor_char_boundary(edit.focus.min(edit.text.len()));
    let char_offset = edit.text[..clamped].chars().count();
    measure_prefix_caret_x(&edit.text, char_offset, style)
}

/// Maps a local horizontal click coordinate `click_x_dip` inside a single-line field to the
/// nearest character offset (`0..=text.chars().count()`) using midpoint boundary hit-testing
/// across Latin, digits, and CJK characters.
pub fn hit_test_char_offset(text: &str, click_x_dip: f32, style: TextStyle) -> usize {
    if text.is_empty() || !click_x_dip.is_finite() || click_x_dip <= 0.0 {
        return 0;
    }
    let mut prev_x = 0.0_f32;
    let mut prev_chars = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        let next_end = byte_idx + ch.len_utf8();
        let next_chars = prev_chars + 1;
        let next_x = rune::text::advance(&text[..next_end], style).max(prev_x);
        let mid = 0.5 * (prev_x + next_x);
        if click_x_dip < mid {
            return prev_chars;
        }
        prev_x = next_x;
        prev_chars = next_chars;
    }
    prev_chars
}

/// Deterministic macOS 27 smooth cosine-breathing caret state machine (`500 ms` solid hold after
/// typing/deletion/arrow movement/click focus, then `1000 ms` period cosine breathing
/// `0.06 + 0.94 * (0.5 + 0.5 * cos(phase))`; stops redraws immediately when unfocused, under
/// `Reduce Motion`, or when OS caret blinking is disabled).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaretBlinkState {
    last_activity: Option<Instant>,
    /// Optional deterministic elapsed time (microseconds) for reproducible unit tests & `--snap`.
    deterministic_dt_us: Option<u64>,
    /// Mirrors OS caret blink accessibility setting (`true` by default; `false` locks solid & stops redraws).
    blink_enabled: bool,
}

impl Default for CaretBlinkState {
    fn default() -> Self {
        Self::new()
    }
}

impl CaretBlinkState {
    /// Creates a fresh caret blink state (solid until first `0.50 s` pause elapses).
    #[inline]
    pub const fn new() -> Self {
        Self {
            last_activity: None,
            deterministic_dt_us: None,
            blink_enabled: true,
        }
    }

    /// Creates a caret blink state seeded with `now` as the latest typing/cursor activity.
    #[inline]
    pub const fn started_at(now: Instant) -> Self {
        Self {
            last_activity: Some(now),
            deterministic_dt_us: None,
            blink_enabled: true,
        }
    }

    /// Creates a deterministic caret blink state locked at `dt_secs` elapsed since the last edit
    /// (for unit tests & deterministic `--snap` verification: e.g. `0.10` -> solid `1.0`,
    /// `0.75` -> mid-breath `0.53`, `1.00` -> trough `0.06`).
    #[inline]
    pub fn with_elapsed_secs(dt_secs: f32) -> Self {
        let clamped = if dt_secs.is_finite() {
            dt_secs.max(0.0)
        } else {
            0.0
        };
        Self {
            last_activity: None,
            deterministic_dt_us: Some((clamped * 1_000_000.0).round() as u64),
            blink_enabled: true,
        }
    }

    /// Configures whether OS caret blinking is enabled (`false` holds caret solid with 0 redraws).
    #[inline]
    pub const fn with_blink_enabled(mut self, enabled: bool) -> Self {
        self.blink_enabled = enabled;
        self
    }

    /// Updates the OS caret blink enabled flag in place.
    #[inline]
    pub fn set_blink_enabled(&mut self, enabled: bool) {
        self.blink_enabled = enabled;
    }

    /// Returns whether OS caret blinking is enabled.
    #[inline]
    pub const fn blink_enabled(&self) -> bool {
        self.blink_enabled
    }

    /// Locks or clears a deterministic `dt_secs` override for reproducible `--snap` captures.
    #[inline]
    pub fn set_deterministic_dt_secs(&mut self, dt_secs: Option<f32>) {
        self.deterministic_dt_us = dt_secs.map(|dt| {
            let clamped = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
            (clamped * 1_000_000.0).round() as u64
        });
    }

    /// Returns the deterministic elapsed seconds override, if set.
    #[inline]
    pub fn deterministic_dt_secs(&self) -> Option<f32> {
        self.deterministic_dt_us.map(|us| us as f32 / 1_000_000.0)
    }

    /// Returns the timestamp of the most recent edit, caret movement, or focus gain (`last_edit_ts`).
    #[inline]
    pub const fn last_edit_ts(&self) -> Option<Instant> {
        self.last_activity
    }

    /// Records typing, deletion, arrow move, or click focus at `Instant::now()`, locking the caret
    /// solid (`alpha = 1.0`) for `0.50 s` and clearing any deterministic `--snap` override.
    #[inline]
    pub fn notify_activity(&mut self) {
        self.notify_activity_at(Instant::now());
    }

    /// Deterministic variant of [`Self::notify_activity`] accepting an explicit timestamp.
    #[inline]
    pub fn notify_activity_at(&mut self, now: Instant) {
        self.last_activity = Some(now);
        self.deterministic_dt_us = None;
    }

    /// Elapsed seconds `dt = now - last_edit_ts` (or deterministic override when active).
    #[inline]
    pub fn elapsed_secs_at(&self, now: Instant) -> f32 {
        if let Some(us) = self.deterministic_dt_us {
            return us as f32 / 1_000_000.0;
        }
        self.last_activity
            .map_or(0.0, |t0| now.saturating_duration_since(t0).as_secs_f32())
    }

    /// Returns `true` while within the `0.50 s` post-typing solid hold window (`dt < 0.50s`).
    #[inline]
    pub fn is_solid_at(&self, now: Instant) -> bool {
        if let Some(us) = self.deterministic_dt_us {
            return (us as f32 / 1_000_000.0) < CARET_TYPING_SOLID_SECS;
        }
        self.last_activity.is_none_or(|t0| {
            now.saturating_duration_since(t0).as_secs_f32() < CARET_TYPING_SOLID_SECS
        })
    }

    /// Pure deterministic evaluator for caret alpha at elapsed time `dt_secs`:
    /// - `dt < 0.50s` or `reduce_motion` or `!blink_enabled` -> `1.0`
    /// - `dt >= 0.50s` -> `0.06 + 0.94 * (0.5 + 0.5 * cos(((dt - 0.50) % 1.0) * TAU))`.
    #[inline]
    pub fn alpha_for_dt(dt_secs: f32, blink_enabled: bool, reduce_motion: bool) -> f32 {
        caret_breathing_alpha(dt_secs, true, blink_enabled, reduce_motion)
    }

    /// Evaluates focused caret opacity in `[0.06, 1.0]` at `now`:
    /// - Always `1.0` when `reduce_motion == true`, `!self.blink_enabled`, or `dt < 0.50 s`.
    /// - When `dt >= 0.50 s`, evaluates smooth `1.0 s` cosine breathing.
    pub fn alpha_at(&self, now: Instant, reduce_motion: bool) -> f32 {
        let dt = self.elapsed_secs_at(now);
        Self::alpha_for_dt(dt, self.blink_enabled, reduce_motion)
    }

    /// Focus-aware caret opacity evaluator returning `0.0` immediately when `!focused`.
    #[inline]
    pub fn alpha_for_focus_at(&self, now: Instant, focused: bool, reduce_motion: bool) -> f32 {
        if !focused {
            0.0
        } else {
            self.alpha_at(now, reduce_motion)
        }
    }

    /// Returns `true` strictly while a focused field requires local redraw ticks (immediately
    /// `false` when unfocused, under `reduce_motion`, when OS blink is disabled, or under a
    /// frozen deterministic `--snap` override).
    #[inline]
    pub const fn needs_redraw(&self, focused: bool, reduce_motion: bool) -> bool {
        self.deterministic_dt_us.is_none()
            && caret_needs_redraw(focused, self.blink_enabled, reduce_motion)
    }

    /// Returns the delay until the next caret redraw tick (`None` under `reduce_motion`,
    /// `!blink_enabled`, or deterministic `--snap` override).
    pub fn next_wake_delay(&self, now: Instant, reduce_motion: bool) -> Option<Duration> {
        if reduce_motion || !self.blink_enabled || self.deterministic_dt_us.is_some() {
            return None;
        }
        let t0 = self.last_activity?;
        let elapsed_s = now.saturating_duration_since(t0).as_secs_f32();
        if elapsed_s < CARET_TYPING_SOLID_SECS {
            let rem_s = (CARET_TYPING_SOLID_SECS - elapsed_s).max(0.001);
            Some(Duration::from_secs_f32(rem_s))
        } else {
            Some(Duration::from_millis(16))
        }
    }

    /// Focus-aware wake scheduler returning `None` immediately when `!focused` (0 idle GPU frames).
    #[inline]
    pub fn next_wake_delay_for_focus(
        &self,
        now: Instant,
        focused: bool,
        reduce_motion: bool,
    ) -> Option<Duration> {
        if !focused {
            return None;
        }
        self.next_wake_delay(now, reduce_motion)
    }
}

/// Official macOS 27 search field context/shape styles:
/// 1. [`SearchFieldStyle::ToolbarPill`] — `Toolbars/Search` (`r = 1000` capsule, 3-state smoked glass)
/// 2. [`SearchFieldStyle::ContentAreaPill`] — Content Area `Search Field` (`r = 100` pill, 3-state smoked glass)
/// 3. [`SearchFieldStyle::DialogRoundedRect`] — Save Dialog `Search Field` (`r = 8.0` squircle)
/// 4. [`SearchFieldStyle::Sidebar`] — Full-Height Sidebar `Search Field` (`h = 28.0`, `r = 8.0` squircle,
///    `8.0 DIP` left inset, `13.0 DIP` vector magnifying glass)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SearchFieldStyle {
    /// Full pill capsule (`r = 1000`) inside window toolbars (`Active=False` degrades to
    /// `GlassTier::SmallInactive` Vibrant flat surface).
    #[default]
    ToolbarPill,
    /// Full pill capsule (`r = 100`) inside Content Area views (`480:760`), with leading
    /// magnifying glass and focus-preserving circular `(×)` clear button.
    ContentAreaPill,
    /// Rounded-rectangle search field (`r = 8.0 DIP`, `4361:10588`) inside Save Dialogs & sheets.
    DialogRoundedRect,
    /// Full-height Sidebar search field (`h = 28.0 DIP`, `r = 8.0 DIP` superellipse, `8.0 DIP`
    /// left inset, `13.0 DIP` vector magnifying glass, smoked 3-state Liquid Glass backing).
    Sidebar,
}

/// Official macOS 27 field typography (`Global/Font Size` `10/11/13/13/13`, `SF Pro Medium 510`,
/// `lineHeight = 16.0pt`).
#[inline]
fn field_text_style(size: ControlSize) -> TextStyle {
    MacTypography::control_label(size, false).lh(16.0)
}

/// High-contrast enabled text color ensuring `>= 4.5:1` legibility even directly over bright
/// 45° rainbow stripes beneath the `0.58` smoked glass resting fill.
#[inline]
fn field_text_ink(theme: &MacTheme, enabled: bool) -> Color {
    if !enabled {
        return theme.palette().label_tertiary;
    }
    if theme.dark {
        if theme.high_contrast {
            Color::WHITE
        } else {
            srgb_rgba(250, 251, 255, 0.96)
        }
    } else if theme.high_contrast {
        Color::BLACK
    } else {
        srgb_rgba(20, 22, 28, 0.92)
    }
}

/// Calibrated Module 6 placeholder color: Dark `rgba(235, 235, 245, 0.45)` / Light accessible muted gray.
#[inline]
fn field_placeholder_color(theme: &MacTheme, enabled: bool) -> Color {
    if !enabled {
        return theme.palette().label_quaternary;
    }
    if theme.dark {
        let a = if theme.high_contrast || theme.reduce_transparency {
            0.64
        } else {
            0.45
        };
        srgb_rgba(235, 235, 245, a)
    } else {
        let a = if theme.high_contrast || theme.reduce_transparency {
            0.68
        } else {
            0.54
        };
        srgb_rgba(60, 60, 67, a)
    }
}

/// Resolves `(static_alpha, attach_breathe_cycle)` for the independent GPU caret.
fn resolve_caret_paint(
    blink: Option<CaretBlinkState>,
    elapsed_override: Option<f32>,
    theme: &MacTheme,
) -> (f32, bool) {
    if let Some(dt) = elapsed_override {
        let enabled = blink.is_none_or(|b| b.blink_enabled());
        return (
            CaretBlinkState::alpha_for_dt(dt, enabled, theme.reduce_motion),
            false,
        );
    }
    if let Some(b) = blink {
        if b.deterministic_dt_secs().is_some() {
            return (b.alpha_at(Instant::now(), theme.reduce_motion), false);
        }
        if !b.blink_enabled() || theme.reduce_motion {
            return (1.0, false);
        }
        if b.is_solid_at(Instant::now()) {
            return (1.0, false);
        }
        return (1.0, true);
    }
    (1.0, !theme.reduce_motion)
}

/// Builds the independent `2.0 DIP × round(font_size * 1.22)` rounded-cap (`r = 1.0 DIP`)
/// `#007AFF` GPU caret primitive positioned at exact measured prefix width `caret_x` and centered
/// strictly on `y_mid = field_h * 0.5`.
fn build_gpu_caret(
    edit: &TextEdit,
    style: TextStyle,
    field_h: f32,
    avail_text_w: Option<f32>,
    theme: &MacTheme,
    blink: Option<CaretBlinkState>,
    elapsed_override: Option<f32>,
) -> El {
    let caret_h = caret_height_dip(style.size, field_h);
    let top = caret_y_dip(0.0, field_h, caret_h);
    let raw_x = measure_edit_caret_x(edit, style);
    let spaced_x = if raw_x > 0.0 { raw_x + 0.5 } else { 0.0 };
    let caret_x = match avail_text_w {
        Some(w) => spaced_x.clamp(0.0, (w - CARET_WIDTH_DIP).max(0.0)),
        None => spaced_x.max(0.0),
    };
    let (alpha, attach_cycle) = resolve_caret_paint(blink, elapsed_override, theme);
    let mut caret = el()
        .key("caret")
        .absolute(caret_x, top)
        .size(CARET_WIDTH_DIP, caret_h)
        .radius(CARET_CORNER_RADIUS_DIP)
        .fill(caret_accent_blue(alpha))
        .transition(rune::Transition::none())
        .motion(Spring::NONE)
        .inert()
        .a11y_hidden();
    if attach_cycle {
        caret = caret.cycle(CARET_BREATHE_CYCLE);
    }
    caret
}

/// Composes the base fill + highlight sheen from an [`InputSurfaceSpec`].
#[inline]
fn compose_input_backing(spec: &InputSurfaceSpec, include_sheen: bool) -> Color {
    if include_sheen && spec.sheen.a > 0.0 {
        over_color(spec.sheen, spec.fill)
    } else {
        spec.fill
    }
}

/// Applies the Module 6 3-State High-Contrast Liquid Glass Input Surface Contract with the native
/// macOS 27 single-layer seamless Focus Ring (`apply_input_focus_ring`):
/// - **Rest** (`blur_sigma = 12.0 px`): smoked Dark/Light fill + sheen, `1.0 DIP` recessed top
///   inner shadow, subtle neutral border.
/// - **Hovered** (`120 ms` smooth transition): lifted smoked fill + brighter neutral border.
/// - **Focused** (`150 ms` spring transition): high-contrast Dark `rgba(34, 36, 46, 0.88)` / Light
///   `rgba(255, 255, 255, 0.96)`, directly replacing the resting neutral border with `1.0 DIP`
///   `#007AFF @ 0.88` plus a single continuous `0.0..+3.0 DIP` concentric outer halo (zero inner
///   grey stroke, zero black moat, zero floating cyan hairline).
///
/// Never puts `.clip_rounded(...)` on `el_in` (preserves unclipped outer `3.0 DIP` focus halo).
fn field_surface(
    el_in: El,
    radius: f32,
    state: ControlState,
    invalid: bool,
    focused_override: bool,
    theme: &MacTheme,
) -> El {
    let disabled = state == ControlState::Disabled;
    let focused = !disabled && (state == ControlState::Focus || focused_override);
    let hovered = !disabled && !focused && state == ControlState::Hover;

    let rest_spec = input_surface_spec(
        InputSurfaceState::Rest,
        theme.dark,
        theme.reduce_transparency,
        theme.high_contrast,
    );
    let hover_spec = input_surface_spec(
        InputSurfaceState::Hovered,
        theme.dark,
        theme.reduce_transparency,
        theme.high_contrast,
    );
    let focus_spec = input_surface_spec(
        InputSurfaceState::Focused,
        theme.dark,
        theme.reduce_transparency,
        theme.high_contrast,
    );

    let active_spec = if focused {
        focus_spec
    } else if hovered {
        hover_spec
    } else {
        rest_spec
    };

    let fill = if disabled {
        if theme.reduce_transparency {
            if theme.dark {
                srgb_rgba(32, 34, 42, 0.96)
            } else {
                srgb_rgba(244, 244, 247, 0.96)
            }
        } else {
            rest_spec.fill.alpha((rest_spec.fill.a * 0.65).clamp(0.28, 0.60))
        }
    } else if focused {
        // Unmistakable solid-brightened calm editing surface (`0.88` Dark / `0.96` Light).
        compose_input_backing(&focus_spec, false)
    } else {
        compose_input_backing(&active_spec, true)
    };

    let invalid_stroke = MacAccent::Red.color(theme.dark, theme.high_contrast);

    let stroke_color = if invalid && !disabled {
        invalid_stroke
    } else if disabled {
        active_spec.border_color.alpha(active_spec.border_color.a * 0.6)
    } else {
        active_spec.border_color
    };

    let motion = if focused {
        MacMotion::resolve_opacity(INPUT_FOCUS_SPRING, theme.reduce_motion)
    } else {
        MacMotion::resolve_opacity(INPUT_HOVER_SPRING, theme.reduce_motion)
    };

    let mut box_el = el_in
        .radius(radius)
        .continuous_corners()
        .fill(fill)
        .border(active_spec.border_width_dip, stroke_color)
        .token_motion(motion);

    if !theme.reduce_transparency
        && theme.backdrop_mode == GlassBackdropMode::InWindowBlur
        && active_spec.blur_sigma_px > 0.0
    {
        box_el = box_el.backdrop_blur(active_spec.blur_sigma_px);
    }

    if !disabled && !focused && !hovered {
        let hover_fill = compose_input_backing(&hover_spec, true);
        let hover_bdr = if invalid {
            invalid_stroke
        } else {
            hover_spec.border_color
        };
        box_el = box_el.hover_fill(hover_fill).hover_border(hover_bdr);
    }

    // Recessed `1.0 DIP` top inner shadow only when unfocused so the `#007AFF @ 0.88` focused top
    // stroke stays crisp and uniform with zero darkening.
    if !focused {
        box_el = box_el.box_shadow(Shadow {
            x: 0.0,
            y: active_spec.top_inner_shadow_dip,
            blur: 1.5,
            spread: 0.0,
            color: active_spec.top_inner_shadow,
            inset: true,
        });
    }

    if disabled {
        return box_el;
    }

    // Unified single-layer seamless Focus Ring: replaces border with `1.0 DIP #007AFF @ 0.88` and
    // emits one flush `0.0..+3.0 DIP` concentric outer halo (`r_ring = r_box + 3.0 DIP`).
    apply_input_focus_ring(box_el, focused, invalid, radius, theme)
}

fn attach_edit_hooks(mut editor: El, hooks: Vec<EditHook>, disabled: bool) -> El {
    if !disabled {
        for hook in hooks {
            editor = hook(editor);
        }
    }
    editor
}

/// Wires automatic `CaretBlinkState::notify_activity()` + `500 ms` wake onto all input activity
/// channels (`change`, `selection`, `key`, `focus`, and `clear`).
fn wire_caret_blink_lens<S: 'static>(
    lens: BlinkLens<S>,
    change: &mut TxActionChain,
    selection: &mut TxActionChain,
    keys: &mut KeyActionChain,
    focus: &mut FocusActionChain,
    clear: Option<&mut TxActionChain>,
) {
    let solid_dur = Duration::from_millis(CARET_TYPING_SOLID_MS);
    let l1 = Rc::clone(&lens);
    change.push_input_change(move |s: &mut S, tx: &mut Tx| {
        l1(s).notify_activity();
        tx.wake_after(solid_dur);
    });
    let l2 = Rc::clone(&lens);
    selection.push_input_selection(move |s: &mut S, tx: &mut Tx| {
        l2(s).notify_activity();
        tx.wake_after(solid_dur);
    });
    let l3 = Rc::clone(&lens);
    keys.push_observer(move |s: &mut S, tx: &mut Tx| {
        l3(s).notify_activity();
        tx.wake_after(solid_dur);
    });
    let l4 = Rc::clone(&lens);
    focus.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
        if focused {
            l4(s).notify_activity();
            tx.wake_after(solid_dur);
        }
    });
    if let Some(clr) = clear {
        let l5 = lens;
        clr.push_press(false, move |s: &mut S, tx: &mut Tx| {
            l5(s).notify_activity();
            tx.wake_after(solid_dur);
        });
    }
}

/// Wraps `editor` and an optional independent GPU caret inside a shared origin container so
/// `caret_x = 0.0` ALWAYS matches the exact left edge of the text regardless of leading icons.
#[allow(clippy::too_many_arguments)]
fn build_editor_layer(
    editor: El,
    edit: &TextEdit,
    style: TextStyle,
    field_h: f32,
    avail_text_w: Option<f32>,
    show_caret: bool,
    theme: &MacTheme,
    blink: Option<CaretBlinkState>,
    elapsed_override: Option<f32>,
) -> El {
    let mut layer = row()
        .key("editor-layer")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(field_h)
        .center_y()
        .clip_rounded(0.0)
        .child(editor);
    if show_caret {
        layer = layer.child(build_gpu_caret(
            edit,
            style,
            field_h,
            avail_text_w,
            theme,
            blink,
            elapsed_override,
        ));
    }
    layer
}

// ---------------------------------------------------------------------------
// 1. MacTextField
// ---------------------------------------------------------------------------

/// Official macOS 27 single-line text field with 3-state smoked Liquid Glass surface & native GPU
/// `#007AFF` breathing caret.
pub struct MacTextField {
    edit: TextEdit,
    placeholder: String,
    label: Option<String>,
    show_label: bool,
    description: Option<String>,
    width: Option<f32>,
    leading_icon: Option<&'static Icon>,
    trailing: Option<El>,
    clear_button: bool,
    always_show_clear: bool,
    invalid: bool,
    read_only: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    clear_acts: TxActionChain,
}

impl MacTextField {
    pub fn new(edit: &TextEdit) -> Self {
        Self {
            edit: edit.clone(),
            placeholder: String::new(),
            label: None,
            show_label: false,
            description: None,
            width: Some(220.0),
            leading_icon: None,
            trailing: None,
            clear_button: false,
            always_show_clear: false,
            invalid: false,
            read_only: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            clear_acts: TxActionChain::default(),
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(60.0));
        self
    }

    pub fn leading_icon(mut self, icon: &'static Icon) -> Self {
        self.leading_icon = Some(icon);
        self
    }

    pub fn trailing(mut self, trailing: El) -> Self {
        self.trailing = Some(trailing);
        self
    }

    pub fn clear_button(mut self, show: bool) -> Self {
        self.clear_button = show;
        self
    }

    pub fn always_show_clear(mut self, always: bool) -> Self {
        self.always_show_clear = always;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    /// Preserved for builder ergonomics; inputs follow the unified 3-state smoked Liquid Glass contract.
    pub fn context(self, _context: SurfaceContext) -> Self {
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Binds a [`CaretBlinkState`] driving `500 ms` solid hold and `1000 ms` cosine breathing.
    pub fn caret_blink(mut self, blink: &CaretBlinkState) -> Self {
        self.caret_blink = Some(*blink);
        self
    }

    /// Overrides the caret elapsed time `dt` (seconds) deterministically for unit tests & `--snap`.
    pub fn caret_elapsed_secs(mut self, dt_secs: f32) -> Self {
        self.caret_elapsed_secs = Some(dt_secs);
        self
    }

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on every key input, delete, arrow move,
    /// click focus, or clear action.
    pub fn on_caret_blink<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState + 'static,
    ) -> Self {
        wire_caret_blink_lens(
            Rc::new(lens),
            &mut self.change_acts,
            &mut self.selection_acts,
            &mut self.key_acts,
            &mut self.focus_acts,
            Some(&mut self.clear_acts),
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        let lens: EditLens<S> = Rc::new(lens);
        let lens_edit = Rc::clone(&lens);
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(move |s: &mut S| lens_edit(s))));
        self.clear_acts.push_press(true, move |s: &mut S, tx: &mut Tx| {
            let ed = lens(s);
            ed.clear();
            ed.focused = true;
            tx.instant();
        });
        self
    }

    pub fn on_change<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.change_acts.push_input_change(f);
        self
    }

    pub fn on_submit<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.submit_acts.push_submit(f);
        self
    }

    pub fn on_blur<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
            if !focused {
                f(s, tx);
            }
        });
        self
    }

    /// Fires whenever this field gains (`true`) or loses (`false`) focus, enabling synchronization
    /// with a window-wide [`crate::FocusManager`].
    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
        self
    }

    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_acts.push_handler(f);
        self
    }

    pub fn on_clear<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.clear_acts.push_press(false, f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, Some(SurfaceContext::ContentArea));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let radius = GLOBAL_RADIUS.for_size(sz);
        let inset_l = FIELDS_INSET_LEFT.for_size(sz);
        let inset_r = FIELDS_INSET_RIGHT.for_size(sz);
        let style = field_text_style(sz);
        let optical_top_pad =
            single_line_text_optical_top_pad_at_scale(h, style, eff_theme.safe_dpi_scale());
        let placeholder_text = normalize_placeholder_ellipsis(&self.placeholder);
        let ink = field_text_ink(&eff_theme, enabled);
        let placeholder_ink = field_placeholder_color(&eff_theme, enabled);
        let sel_bg = caret_accent_blue(0.30);

        let field_focused = enabled && (eff_state == ControlState::Focus || self.edit.focused);
        let has_range_selection = self.edit.anchor != self.edit.focus && !self.edit.is_composing();
        let show_caret = field_focused && !has_range_selection;

        let a11y_name = self
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| placeholder_text.clone());

        // Silence Rune's sharp 1.5pt non-breathing caret so our independent 2.0 DIP rounded-cap
        // `#007AFF` breathing GPU caret renders cleanly without double carets.
        // Full-height `h` + optical `pt` + `Align::Start` aligns BOTH live text and placeholder
        // identically onto `y_mid = h * 0.5` with zero baseline drift.
        let mut editor = text_input(&self.edit, style)
            .single_line()
            .key("input")
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .pt(optical_top_pad)
            .align_y(Align::Start)
            .color(ink)
            .placeholder(placeholder_text, placeholder_ink)
            .placeholder_font(style)
            .caret(Color::TRANSPARENT, sel_bg)
            .read_only(self.read_only)
            .invalid(self.invalid)
            .disabled(!enabled);

        if !a11y_name.is_empty() {
            editor = editor.label(a11y_name);
        }
        if let Some(d) = &self.description {
            editor = editor.description(d.clone());
        }
        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        let show_clear =
            self.clear_button && (self.always_show_clear || !self.edit.text.is_empty());
        let clear_slot_w = if show_clear {
            (h - 8.0).clamp(12.0, 16.0) + 6.0
        } else {
            0.0
        };
        let leading_w = self.leading_icon.map_or(0.0, |_| {
            FIELDS_SEARCH_GLYPH_FONT_SIZE.for_size(sz).min(h - 4.0) + 5.0
        });
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - inset_r - leading_w - clear_slot_w).max(16.0));

        let editor_layer = build_editor_layer(
            editor,
            &self.edit,
            style,
            h,
            avail_text_w,
            show_caret,
            &eff_theme,
            self.caret_blink,
            self.caret_elapsed_secs,
        );

        let mut content = row()
            .key("value")
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .gap(5.0)
            .center_y();

        if let Some(ic) = self.leading_icon {
            let ic_sz = FIELDS_SEARCH_GLYPH_FONT_SIZE.for_size(sz).min(h - 4.0);
            content = content.child(
                icon(ic, ic_sz)
                    .key("leading")
                    .color(if enabled {
                        palette.label_secondary
                    } else {
                        palette.label_tertiary
                    })
                    .a11y_hidden(),
            );
        }
        content = content.child(editor_layer);

        let mut box_row = row()
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(inset_r)
            .gap(6.0)
            .center_y()
            .child(content);

        if let Some(k) = &self.key {
            box_row = box_row.key(k.clone());
        }
        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        if let Some(tr) = self.trailing {
            box_row = box_row.child(tr);
        }

        if show_clear {
            let slot_w = (h - 8.0).clamp(12.0, 16.0);
            let slot_h = FIELDS_SEARCH_GLYPH_LEADING.for_size(sz).min(h);
            let glyph_sz = (FIELDS_SEARCH_GLYPH_LEADING.for_size(sz) + 1.0).min(h - 2.0);
            let mut clr = el()
                .key("clear")
                .role("button")
                .label(eff_theme.tr("Clear", "清除"))
                .size(slot_w, slot_h)
                .center()
                .radius(CAPSULE_RADIUS_DIP)
                .focusable(false)
                .disabled(!enabled)
                .child(
                    icon(&MacIcon::XMARK_CIRCLE_FILL, glyph_sz)
                        .color(if enabled {
                            palette.label_secondary
                        } else {
                            palette.label_quaternary
                        })
                        .a11y_hidden(),
                );
            if enabled && !self.clear_acts.is_empty() {
                clr = self.clear_acts.apply(clr, true);
            }
            box_row = box_row.child(clr);
        }

        let styled = field_surface(
            box_row,
            radius,
            eff_state,
            self.invalid,
            self.edit.focused && enabled,
            &eff_theme,
        );

        if self.show_label
            && let Some(l) = self.label
        {
            col()
                .key(format!("{}-wrap", self.key.unwrap_or_else(|| "field".into())))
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
                .child(styled)
        } else {
            styled
        }
    }
}

// ---------------------------------------------------------------------------
// 2. MacSecureField
// ---------------------------------------------------------------------------

/// Official macOS 27 secure password field with masked bullets, reveal toggle, 3-state smoked
/// Liquid Glass backing, and native GPU `#007AFF` breathing caret.
pub struct MacSecureField {
    edit: TextEdit,
    placeholder: String,
    label: Option<String>,
    width: Option<f32>,
    revealed: bool,
    reveal_toggle: bool,
    invalid: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    reveal_acts: ControlActs,
}

impl MacSecureField {
    pub fn new(edit: &TextEdit) -> Self {
        let mut secure_edit = edit.clone();
        secure_edit.set_secure(true);
        Self {
            edit: secure_edit,
            placeholder: String::new(),
            label: None,
            width: Some(220.0),
            revealed: edit.is_revealed(),
            reveal_toggle: true,
            invalid: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            reveal_acts: ControlActs::default(),
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(60.0));
        self
    }

    pub fn revealed(mut self, revealed: bool) -> Self {
        self.revealed = revealed;
        self.edit.set_revealed(revealed);
        self
    }

    pub fn reveal_toggle(mut self, show: bool) -> Self {
        self.reveal_toggle = show;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(self, _context: SurfaceContext) -> Self {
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Binds a [`CaretBlinkState`] driving `500 ms` solid hold and `1000 ms` cosine breathing.
    pub fn caret_blink(mut self, blink: &CaretBlinkState) -> Self {
        self.caret_blink = Some(*blink);
        self
    }

    /// Overrides the caret elapsed time `dt` (seconds) deterministically for unit tests & `--snap`.
    pub fn caret_elapsed_secs(mut self, dt_secs: f32) -> Self {
        self.caret_elapsed_secs = Some(dt_secs);
        self
    }

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on edit, caret move, key, or focus gain.
    pub fn on_caret_blink<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState + 'static,
    ) -> Self {
        wire_caret_blink_lens(
            Rc::new(lens),
            &mut self.change_acts,
            &mut self.selection_acts,
            &mut self.key_acts,
            &mut self.focus_acts,
            None,
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(lens)));
        self
    }

    pub fn on_change<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.change_acts.push_input_change(f);
        self
    }

    pub fn on_submit<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.submit_acts.push_submit(f);
        self
    }

    pub fn on_blur<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
            if !focused {
                f(s, tx);
            }
        });
        self
    }

    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
        self
    }

    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_acts.push_handler(f);
        self
    }

    pub fn on_toggle_reveal<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.reveal_acts.press(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, Some(SurfaceContext::ContentArea));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let radius = GLOBAL_RADIUS.for_size(sz);
        let inset_l = FIELDS_INSET_LEFT.for_size(sz);
        let inset_r = FIELDS_INSET_RIGHT.for_size(sz);
        let style = field_text_style(sz);
        let optical_top_pad =
            single_line_text_optical_top_pad_at_scale(h, style, eff_theme.safe_dpi_scale());
        let placeholder_text = normalize_placeholder_ellipsis(&self.placeholder);
        let ink = field_text_ink(&eff_theme, enabled);
        let placeholder_ink = field_placeholder_color(&eff_theme, enabled);
        let sel_bg = caret_accent_blue(0.30);

        let field_focused = enabled && (eff_state == ControlState::Focus || self.edit.focused);
        let has_range_selection = self.edit.anchor != self.edit.focus && !self.edit.is_composing();
        let show_caret = field_focused && !has_range_selection;

        let a11y_name = self
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| eff_theme.tr("Password", "密码").to_owned());

        let mut editor = text_input(&self.edit, style)
            .single_line()
            .secure()
            .revealed(self.revealed)
            .key("input")
            .label(a11y_name)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .pt(optical_top_pad)
            .align_y(Align::Start)
            .color(ink)
            .placeholder(placeholder_text, placeholder_ink)
            .placeholder_font(style)
            .caret(Color::TRANSPARENT, sel_bg)
            .invalid(self.invalid)
            .disabled(!enabled);

        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        let rev_w = if self.reveal_toggle {
            (h - 6.0).clamp(12.0, 18.0) + 6.0
        } else {
            0.0
        };
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - inset_r - rev_w).max(16.0));

        let value_row = build_editor_layer(
            editor,
            &self.edit,
            style,
            h,
            avail_text_w,
            show_caret,
            &eff_theme,
            self.caret_blink,
            self.caret_elapsed_secs,
        );

        let mut box_row = row()
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(inset_r)
            .gap(6.0)
            .center_y()
            .child(value_row);

        if let Some(k) = self.key {
            box_row = box_row.key(k);
        }
        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        if self.reveal_toggle {
            let ic = if self.revealed {
                &MacIcon::EYE_SLASH
            } else {
                &MacIcon::EYE
            };
            let btn_sz = (h - 6.0).clamp(12.0, 18.0);
            let mut rev = el()
                .key("reveal")
                .role("button")
                .label(if self.revealed {
                    eff_theme.tr("Hide password", "隐藏密码")
                } else {
                    eff_theme.tr("Show password", "显示密码")
                })
                .size(btn_sz, btn_sz)
                .center()
                .radius(CAPSULE_RADIUS_DIP)
                .focusable(false)
                .disabled(!enabled)
                .child(
                    icon(ic, btn_sz)
                        .color(if enabled {
                            palette.label_secondary
                        } else {
                            palette.label_quaternary
                        })
                        .a11y_hidden(),
                );
            if enabled {
                rev = self.reveal_acts.apply(rev, true);
            }
            box_row = box_row.child(rev);
        }

        field_surface(
            box_row,
            radius,
            eff_state,
            self.invalid,
            self.edit.focused && enabled,
            &eff_theme,
        )
    }
}

// ---------------------------------------------------------------------------
// 3. MacSearchField
// ---------------------------------------------------------------------------

/// Official macOS 27.0.2 search field covering all 4 styles:
/// - [`SearchFieldStyle::ToolbarPill`] (`r = 1000` capsule + `Active=False` Vibrant downgrade)
/// - [`SearchFieldStyle::ContentAreaPill`] (`r = 100` pill)
/// - [`SearchFieldStyle::DialogRoundedRect`] (`r = 8.0` rounded-rect)
/// - [`SearchFieldStyle::Sidebar`] (`h = 28.0 DIP`, `r = 8.0 DIP` superellipse, `8.0 DIP` leading
///   inset with `13.0 DIP` vector magnifying glass)
///
/// Includes dual-stage `Escape` (1st clears text preserving focus; 2nd blurs), focus-preserving
/// circular `(×)` clear button (`MacIcon::XMARK_CIRCLE_FILL`), 3-state smoked high-contrast Liquid
/// Glass surface, and native GPU `#007AFF` breathing caret.
pub struct MacSearchField {
    edit: TextEdit,
    placeholder: String,
    label: Option<String>,
    style: SearchFieldStyle,
    width: Option<f32>,
    height: Option<f32>,
    corner_radius: Option<f32>,
    always_show_clear: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    clear_acts: TxActionChain,
}

impl MacSearchField {
    pub fn new(edit: &TextEdit) -> Self {
        Self {
            edit: edit.clone(),
            placeholder: "Search".to_owned(),
            label: None,
            style: SearchFieldStyle::ToolbarPill,
            width: Some(200.0),
            height: None,
            corner_radius: None,
            always_show_clear: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            clear_acts: TxActionChain::default(),
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn field_style(mut self, style: SearchFieldStyle) -> Self {
        self.style = style;
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(80.0));
        self
    }

    /// Explicit height override in DIPs (e.g. `28.0` for Sidebar SearchField).
    pub fn height(mut self, height_dip: f32) -> Self {
        if height_dip.is_finite() && height_dip >= 16.0 {
            self.height = Some(height_dip);
        }
        self
    }

    /// Explicit continuous corner radius override in DIPs (e.g. `8.0` squircle).
    pub fn corner_radius(mut self, radius_dip: f32) -> Self {
        if radius_dip.is_finite() && radius_dip >= 0.0 {
            self.corner_radius = Some(radius_dip);
        }
        self
    }

    pub fn always_show_clear(mut self, always: bool) -> Self {
        self.always_show_clear = always;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(self, _context: SurfaceContext) -> Self {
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

    /// Controls `Active=True` (3-state smoked glass + focus ring) vs `Active=False` (flat Vibrant
    /// `GlassTier::SmallInactive` downgrade, hidden focus ring & caret) on [`SearchFieldStyle::ToolbarPill`].
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Binds a [`CaretBlinkState`] driving `500 ms` solid hold and `1000 ms` cosine breathing.
    pub fn caret_blink(mut self, blink: &CaretBlinkState) -> Self {
        self.caret_blink = Some(*blink);
        self
    }

    /// Overrides the caret elapsed time `dt` (seconds) deterministically for unit tests & `--snap`.
    pub fn caret_elapsed_secs(mut self, dt_secs: f32) -> Self {
        self.caret_elapsed_secs = Some(dt_secs);
        self
    }

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on key input, delete, arrow move,
    /// click focus, or clear `(×)` press.
    pub fn on_caret_blink<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState + 'static,
    ) -> Self {
        wire_caret_blink_lens(
            Rc::new(lens),
            &mut self.change_acts,
            &mut self.selection_acts,
            &mut self.key_acts,
            &mut self.focus_acts,
            Some(&mut self.clear_acts),
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        let lens: EditLens<S> = Rc::new(lens);
        let lens_edit = Rc::clone(&lens);
        let lens_esc = Rc::clone(&lens);
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(move |s: &mut S| lens_edit(s))));
        // Dual-stage `Escape` (`interactions.md` §3.2):
        // Stage 1: non-empty -> clear text while keeping input focused & caret active.
        // Stage 2: already empty -> release focus via `tx.blur()`.
        self.key_acts.push_fallback(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Escape {
                let ed = lens_esc(s);
                if !ed.text.is_empty() {
                    ed.clear();
                    ed.focused = true;
                    tx.instant();
                } else {
                    ed.focused = false;
                    tx.blur();
                }
                return true;
            }
            false
        });
        // Clicking circular `(×)` clear button ALWAYS empties text in one click while KEEPING
        // keyboard focus and the `#007AFF` caret active inside the field (even when `on_clear`
        // is also chained!).
        self.clear_acts.push_press(true, move |s: &mut S, tx: &mut Tx| {
            let ed = lens(s);
            ed.clear();
            ed.focused = true;
            tx.instant();
        });
        self
    }

    pub fn on_change<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.change_acts.push_input_change(f);
        self
    }

    pub fn on_submit<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.submit_acts.push_submit(f);
        self
    }

    pub fn on_blur<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
            if !focused {
                f(s, tx);
            }
        });
        self
    }

    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
        self
    }

    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_acts.push_handler(f);
        self
    }

    pub fn on_clear<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.clear_acts.push_press(false, f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let is_toolbar = self.style == SearchFieldStyle::ToolbarPill;
        let is_sidebar = self.style == SearchFieldStyle::Sidebar;
        let eff_ctx = if is_toolbar {
            SurfaceContext::OverGlass
        } else {
            SurfaceContext::ContentArea
        };
        let eff_theme = resolved_theme(theme, self.size, Some(eff_ctx));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let h = self.height.unwrap_or_else(|| {
            if is_sidebar {
                SIDEBAR_SEARCH_HEIGHT_DIP
            } else {
                GLOBAL_HEIGHT.for_size(sz)
            }
        });
        let radius = self.corner_radius.unwrap_or_else(|| match self.style {
            SearchFieldStyle::ToolbarPill => CAPSULE_RADIUS_DIP,
            SearchFieldStyle::ContentAreaPill => CONTENT_AREA_SEARCH_RADIUS_DIP,
            SearchFieldStyle::DialogRoundedRect => DIALOG_SEARCH_RADIUS_DIP.min(h * 0.5),
            SearchFieldStyle::Sidebar => SIDEBAR_SEARCH_RADIUS_DIP.min(h * 0.5),
        });
        let glyph_sz = if is_sidebar {
            SIDEBAR_SEARCH_GLYPH_DIP.min(h - 4.0)
        } else {
            FIELDS_SEARCH_GLYPH_FONT_SIZE.for_size(sz).min(h - 4.0)
        };
        let glyph_leading = FIELDS_SEARCH_GLYPH_LEADING.for_size(sz).min(h);
        let (inset_l, inset_r, gap) = if is_sidebar {
            (SIDEBAR_SEARCH_INSET_X_DIP, SIDEBAR_SEARCH_INSET_X_DIP, 6.0)
        } else if is_toolbar {
            match sz {
                ControlSize::ExtraLarge => (10.0, 10.0, 6.0),
                ControlSize::Mini => (6.0, 6.0, 4.0),
                _ => (SIDEBAR_SEARCH_INSET_X_DIP, SIDEBAR_SEARCH_INSET_X_DIP, 5.0),
            }
        } else {
            let side_in = if sz == ControlSize::Mini {
                FIELDS_INSET_LEFT.for_size(sz)
            } else {
                FIELDS_INSET_LEFT.for_size(sz).max(SIDEBAR_SEARCH_INSET_X_DIP)
            };
            (side_in, side_in, 5.0)
        };
        let text_sz = if is_sidebar { ControlSize::Medium } else { sz };
        let style = field_text_style(text_sz);
        let optical_top_pad =
            single_line_text_optical_top_pad_at_scale(h, style, eff_theme.safe_dpi_scale());
        let placeholder_text = normalize_placeholder_ellipsis(&self.placeholder);

        let ink = if is_toolbar && !self.window_active {
            palette.label_vibrant_tertiary
        } else {
            field_text_ink(&eff_theme, enabled)
        };
        let placeholder_color = if is_toolbar && !self.window_active {
            palette.label_vibrant_tertiary
        } else {
            field_placeholder_color(&eff_theme, enabled)
        };
        let magnifier_color = if !enabled || (is_toolbar && !self.window_active) {
            palette.label_tertiary
        } else {
            palette.label_secondary
        };
        let clear_color = if enabled {
            palette.label_secondary
        } else {
            palette.label_quaternary
        };

        let field_focused = enabled
            && (!is_toolbar || self.window_active)
            && (eff_state == ControlState::Focus || self.edit.focused);
        let has_range_selection = self.edit.anchor != self.edit.focus && !self.edit.is_composing();
        let show_caret = field_focused && !has_range_selection;
        let sel_bg = caret_accent_blue(0.30);

        let a11y_name = self
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| placeholder_text.clone());

        let mut editor = text_input(&self.edit, style)
            .single_line()
            .role("searchbox")
            .key("input")
            .label(a11y_name)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .pt(optical_top_pad)
            .align_y(Align::Start)
            .color(ink)
            .placeholder(placeholder_text, placeholder_color)
            .placeholder_font(style)
            .caret(Color::TRANSPARENT, sel_bg)
            .disabled(!enabled);

        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        let mag_box_w = if is_sidebar { 14.0 } else { 15.0_f32.min(h) };
        let mag_box_h = if is_toolbar || is_sidebar {
            16.0_f32.min(h)
        } else {
            glyph_leading
        };
        let magnifier = el()
            .key("magnifier-slot")
            .size(mag_box_w, mag_box_h)
            .center()
            .child(
                icon(&MacIcon::SEARCH, glyph_sz)
                    .key("magnifier")
                    .color(magnifier_color)
                    .a11y_hidden(),
            )
            .a11y_hidden();

        let show_clear = self.always_show_clear || !self.edit.text.is_empty();
        let clr_reserve_w = if show_clear {
            16.0_f32.min(h) + gap
        } else {
            0.0
        };
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - inset_r - mag_box_w - gap - clr_reserve_w).max(16.0));

        let value_row = build_editor_layer(
            editor,
            &self.edit,
            style,
            h,
            avail_text_w,
            show_caret,
            &eff_theme,
            self.caret_blink,
            self.caret_elapsed_secs,
        );

        let mut box_row = row()
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(inset_r)
            .gap(gap)
            .center_y()
            .child(magnifier)
            .child(value_row);

        if let Some(k) = self.key {
            box_row = box_row.key(k);
        }
        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        if show_clear {
            let clr_slot_w = 16.0_f32.min(h);
            let clr_slot_h = glyph_leading.min(h);
            let clr_glyph_sz = (glyph_leading + 1.0).min(h - 2.0);
            let clr_anim = MacMotion::resolve_anim(INPUT_FOCUS_SPRING, eff_theme.reduce_motion);
            let clr_transition = if eff_theme.reduce_motion {
                rune::Transition::opacity()
            } else {
                rune::Transition::scale(0.84)
            };
            let mut clr = el()
                .key("clear")
                .role("button")
                .label(eff_theme.tr("Clear search", "清除搜索"))
                .size(clr_slot_w, clr_slot_h)
                .center()
                .radius(CAPSULE_RADIUS_DIP)
                .focusable(false)
                .disabled(!enabled)
                .transition(clr_transition)
                .transition_motion(clr_anim, clr_anim)
                .child(
                    icon(&MacIcon::XMARK_CIRCLE_FILL, clr_glyph_sz)
                        .color(clear_color)
                        .a11y_hidden(),
                );
            if enabled && !self.clear_acts.is_empty() {
                clr = self.clear_acts.apply(clr, true);
            }
            box_row = box_row.child(clr);
        }

        if is_toolbar && !self.window_active {
            let exit_motion =
                MacMotion::resolve_opacity(INPUT_HOVER_SPRING, eff_theme.reduce_motion);
            return apply_liquid_glass_with_spec(
                box_row.token_motion(exit_motion),
                &eff_theme,
                GlassTier::SmallInactive,
                radius,
                None,
                1.0,
            );
        }

        field_surface(
            box_row,
            radius,
            eff_state,
            false,
            self.edit.focused && enabled,
            &eff_theme,
        )
    }
}

// ---------------------------------------------------------------------------
// 4. MacComboBox
// ---------------------------------------------------------------------------

/// Official macOS 27 editable combo box with embedded `Combo Button`, 3-state smoked Liquid Glass
/// surface, and native GPU `#007AFF` breathing caret.
pub struct MacComboBox {
    edit: TextEdit,
    options: Vec<String>,
    placeholder: String,
    label: Option<String>,
    width: Option<f32>,
    open: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: String,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    toggle_acts: TxActionChain,
    select_cb: Option<Rc<dyn Fn(usize, String) -> ControlActs>>,
    close_cb: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacComboBox {
    pub fn new<S: AsRef<str>>(key: impl Into<String>, edit: &TextEdit, options: &[S]) -> Self {
        Self {
            edit: edit.clone(),
            options: options.iter().map(|o| o.as_ref().to_owned()).collect(),
            placeholder: String::new(),
            label: None,
            width: Some(220.0),
            open: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: key.into(),
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            toggle_acts: TxActionChain::default(),
            select_cb: None,
            close_cb: None,
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(80.0));
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(self, _context: SurfaceContext) -> Self {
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

    /// Binds a [`CaretBlinkState`] driving `500 ms` solid hold and `1000 ms` cosine breathing.
    pub fn caret_blink(mut self, blink: &CaretBlinkState) -> Self {
        self.caret_blink = Some(*blink);
        self
    }

    /// Overrides the caret elapsed time `dt` (seconds) deterministically for unit tests & `--snap`.
    pub fn caret_elapsed_secs(mut self, dt_secs: f32) -> Self {
        self.caret_elapsed_secs = Some(dt_secs);
        self
    }

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on edit, caret move, key, or focus gain.
    pub fn on_caret_blink<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState + 'static,
    ) -> Self {
        wire_caret_blink_lens(
            Rc::new(lens),
            &mut self.change_acts,
            &mut self.selection_acts,
            &mut self.key_acts,
            &mut self.focus_acts,
            None,
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(lens)));
        self
    }

    pub fn on_change<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.change_acts.push_input_change(f);
        self
    }

    pub fn on_submit<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.submit_acts.push_submit(f);
        self
    }

    pub fn on_blur<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
            if !focused {
                f(s, tx);
            }
        });
        self
    }

    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
        self
    }

    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_acts.push_handler(f);
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.toggle_acts
            .push_press(false, move |s: &mut S, _tx: &mut Tx| f(s));
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle_acts.push_press(false, f);
        self
    }

    pub fn on_select<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &str) + Clone + 'static,
    ) -> Self {
        self.select_cb = Some(Rc::new(move |idx, val| {
            let f = f.clone();
            let mut acts = ControlActs::default();
            acts.press(move |s: &mut S| f(s, idx, &val));
            acts
        }));
        self
    }

    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.close_cb = Some(Box::new(move |e: El| e.modal(true, f)));
        self
    }

    /// Builds the ComboBox trigger element (single outer shell + vertical hairline + right chevron well).
    pub fn build(self, theme: &MacTheme) -> El {
        let mut dummy_layer = Vec::new();
        self.build_with_layer(theme, &mut dummy_layer)
    }

    /// Builds the ComboBox trigger element and pushes its open popup menu into `layer`.
    pub fn build_with_layer(self, theme: &MacTheme, layer: &mut Vec<El>) -> El {
        let eff_theme = resolved_theme(theme, self.size, Some(SurfaceContext::ContentArea));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let radius = GLOBAL_RADIUS.for_size(sz);
        let inset_l = FIELDS_INSET_LEFT.for_size(sz);
        let btn_w = COMBO_BUTTON_WIDTH.for_size(sz);
        let chev_sz = COMBO_CHEVRON_FONT_SIZE.for_size(sz);
        let style = field_text_style(sz);
        let optical_top_pad =
            single_line_text_optical_top_pad_at_scale(h, style, eff_theme.safe_dpi_scale());
        let placeholder_text = normalize_placeholder_ellipsis(&self.placeholder);
        let ink = field_text_ink(&eff_theme, enabled);
        let placeholder_ink = field_placeholder_color(&eff_theme, enabled);
        let sel_bg = caret_accent_blue(0.30);

        let field_focused = enabled && (eff_state == ControlState::Focus || self.edit.focused);
        let has_range_selection = self.edit.anchor != self.edit.focus && !self.edit.is_composing();
        let show_caret = field_focused && !has_range_selection;

        let a11y_name = self
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| placeholder_text.clone());

        let mut editor = text_input(&self.edit, style)
            .single_line()
            .role("combobox")
            .has_popup(HasPopup::Listbox)
            .auto_complete(AutoComplete::List)
            .expanded(self.open)
            .key("input")
            .label(a11y_name)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .pt(optical_top_pad)
            .align_y(Align::Start)
            .color(ink)
            .placeholder(placeholder_text, placeholder_ink)
            .placeholder_font(style)
            .caret(Color::TRANSPARENT, sel_bg)
            .disabled(!enabled);

        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        // Unified single-outer-frame ComboBox right trigger compartment:
        // Strictly NO separate inner border or inner focus ring! Separated from the text area by
        // a subtle 1px vertical hairline (`rgba(255,255,255,0.10)` Dark / `rgba(0,0,0,0.10)` Light)
        // with the vector chevron centered on `y_mid = h * 0.5`.
        let divider_color = if !enabled {
            if eff_theme.dark {
                srgb_rgba(255, 255, 255, 0.06)
            } else {
                srgb_rgba(0, 0, 0, 0.06)
            }
        } else if eff_theme.high_contrast {
            if eff_theme.dark {
                srgb_rgba(255, 255, 255, 0.24)
            } else {
                srgb_rgba(0, 0, 0, 0.22)
            }
        } else if eff_theme.dark {
            srgb_rgba(255, 255, 255, 0.10)
        } else {
            srgb_rgba(0, 0, 0, 0.10)
        };
        let inner_h = (h - 2.0).max(8.0);
        let divider = el()
            .key("combo-divider")
            .w(1.0)
            .h(inner_h)
            .fill(divider_color)
            .a11y_hidden();

        let inner_r = (radius - 1.0).max(0.0);
        let chev_color = if !enabled {
            palette.label_quaternary
        } else if self.open || field_focused {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let mut btn = el()
            .key("combo-button")
            .role("button")
            .label(eff_theme.tr("Show options", "显示选项"))
            .size(btn_w, inner_h)
            .mr(1.0)
            .center()
            .corners([0.0, inner_r, inner_r, 0.0])
            .continuous_corners()
            .focusable(false)
            .disabled(!enabled)
            .child(
                icon(&MacIcon::CHEVRON_DOWN, chev_sz)
                    .key("combo-chevron")
                    .color(chev_color)
                    .a11y_hidden(),
            );
        if enabled {
            if self.open {
                btn = btn.fill(hover_overlay_color(&eff_theme));
            } else {
                btn = btn.hover(hover_overlay_color(&eff_theme));
            }
            btn = self.toggle_acts.apply(btn, true);
        }

        let trigger_key = self.key.clone();
        let text_to_divider_gap = 4.0_f32;
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - text_to_divider_gap - 1.0 - btn_w - 1.0).max(16.0));

        let value_row = build_editor_layer(
            editor,
            &self.edit,
            style,
            h,
            avail_text_w,
            show_caret,
            &eff_theme,
            self.caret_blink,
            self.caret_elapsed_secs,
        )
        .pr(text_to_divider_gap);

        let mut box_row = row()
            .key(trigger_key.clone())
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(0.0)
            .gap(0.0)
            .center_y()
            .child(value_row)
            .child(divider)
            .child(btn);

        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        let trigger = field_surface(
            box_row,
            radius,
            eff_state,
            false,
            self.edit.focused && enabled,
            &eff_theme,
        );

        if self.open && enabled && !self.options.is_empty() {
            let item_h = MENU_HEIGHT.for_size(sz);
            let item_style = MacTypography::control_label(sz, false);
            let item_top_pad = single_line_text_optical_top_pad_at_scale(
                item_h,
                item_style,
                eff_theme.safe_dpi_scale(),
            );
            let mut list = col()
                .key(format!("{}-menu", self.key))
                .role("listbox")
                .focus_group()
                .focus_return(trigger_key.clone())
                .w(self.width.unwrap_or(220.0))
                .px(MENU_PAD_X_DIP * 0.5)
                .py(MENU_PAD_Y_DIP)
                .gap(2.0)
                .radius(MENU_CORNER_RADIUS_DIP)
                .anchored_fit(trigger_key, Side::Bottom, Align::Start, 4.0)
                .transition(rune::Transition::none())
                .transition_motion(
                    MacMotion::resolve_anim(SPRING_MENU_OPEN, eff_theme.reduce_motion),
                    MacMotion::resolve_anim(SPRING_MENU_OPEN, eff_theme.reduce_motion),
                );
            list = apply_liquid_glass(list, GlassTier::Menu, &eff_theme);
            list = apply_elevation_shadow(list, FloatingElevation::Popover, eff_theme.dark);
            if let Some(close) = self.close_cb {
                list = close(list);
            }

            let count = self.options.len();
            for (i, opt) in self.options.into_iter().enumerate() {
                let selected = self.edit.text == opt;
                let mut item = row()
                    .key(format!("combo-opt-{i}"))
                    .role("option")
                    .label(opt.clone())
                    .focusable(true)
                    .focus_selected(selected)
                    .position_in_set(i + 1, count)
                    .w_full()
                    .h(item_h)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(MENU_ITEM_RADIUS_DIP)
                    .focus_highlight(eff_theme.accent_color().alpha(0.18))
                    .hover(hover_overlay_color(&eff_theme))
                    .child(
                        icon(&MacIcon::CHECKMARK, 11.0)
                            .color(palette.label_primary)
                            .opacity(if selected { 1.0 } else { 0.0 })
                            .a11y_hidden(),
                    )
                    .child(
                        text(opt.clone())
                            .font(item_style)
                            .color(palette.label_primary)
                            .h(item_h)
                            .pt(item_top_pad)
                            .align_y(Align::Start)
                            .truncate()
                            .a11y_hidden(),
                    );
                if let Some(cb) = &self.select_cb {
                    item = cb(i, opt).apply(item, true);
                }
                list = list.child(item);
            }
            layer.push(list);
        }

        trigger
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[derive(Default)]
    struct App {
        text: TextEdit,
        secret: TextEdit,
        revealed: bool,
        search: TextEdit,
        combo: TextEdit,
        combo_open: bool,
        blink: CaretBlinkState,
        clear_count: usize,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn fields_clear_retains_focus_and_combo_renders() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark().over_glass();
            let mut layer = Vec::new();
            let combo = MacComboBox::new("cb", &s.combo, &["Apple", "Apricot", "Banana"])
                .open(s.combo_open)
                .on_edit(|s: &mut App| &mut s.combo)
                .on_toggle(|s: &mut App| s.combo_open = !s.combo_open)
                .on_select(|s: &mut App, _, val| {
                    s.combo.replace_text(val);
                    s.combo_open = false;
                })
                .build_with_layer(&th, &mut layer);
            col()
                .gap(8.0)
                .child(
                    MacTextField::new(&s.text)
                        .key("tf")
                        .placeholder("Name")
                        .on_edit(|s: &mut App| &mut s.text)
                        .build(&th),
                )
                .child(
                    MacSecureField::new(&s.secret)
                        .key("sf")
                        .revealed(s.revealed)
                        .on_edit(|s: &mut App| &mut s.secret)
                        .on_toggle_reveal(|s: &mut App| s.revealed = !s.revealed)
                        .build(&th),
                )
                .child(
                    MacSearchField::new(&s.search)
                        .key("search")
                        .field_style(SearchFieldStyle::Sidebar)
                        .caret_blink(&s.blink)
                        .on_edit(|s: &mut App| &mut s.search)
                        .on_caret_blink(|s: &mut App| &mut s.blink)
                        .on_clear(|s: &mut App, _| s.clear_count += 1)
                        .build(&th),
                )
                .child(combo)
                .children(layer)
        }

        let app = App {
            search: TextEdit::new("hello"),
            ..Default::default()
        };
        let mut rt = Runtime::new(app, view, (360.0, 320.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // Sidebar SearchField honors fixed 28.0 DIP height.
        let sr = rect_of(&rt, "search");
        assert_eq!(sr[3], SIDEBAR_SEARCH_HEIGHT_DIP);

        // Clicking search clear `(×)` empties `search`, invokes `on_clear`, preserves focus,
        // and mounts the `#007AFF` GPU caret at `x = 0` inside the field.
        let cr = rect_of(&rt, "clear");
        rt.pointer_down(cr[0] + cr[2] * 0.5, cr[1] + cr[3] * 0.5);
        rt.pointer_up(cr[0] + cr[2] * 0.5, cr[1] + cr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.search.text.is_empty());
        assert!(rt.state.search.focused);
        assert_eq!(rt.state.clear_count, 1);
        assert!(rt.state.blink.last_edit_ts().is_some());
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("caret")));

        // Clicking combo-button opens popup menu.
        let cbr = rect_of(&rt, "combo-button");
        rt.pointer_down(cbr[0] + cbr[2] * 0.5, cbr[1] + cbr[3] * 0.5);
        rt.pointer_up(cbr[0] + cbr[2] * 0.5, cbr[1] + cbr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.combo_open);
        assert!(rt.elements().iter().any(|e| e.key.as_deref() == Some("cb-menu")));
    }

    #[test]
    fn search_field_dual_stage_escape_clears_then_blurs() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light();
            col().padding(12.0).child(
                MacSearchField::new(&s.search)
                    .key("search")
                    .field_style(SearchFieldStyle::ContentAreaPill)
                    .on_edit(|s: &mut App| &mut s.search)
                    .build(&th),
            )
        }

        let app = App {
            search: TextEdit::new("query"),
            ..Default::default()
        };
        let mut rt = Runtime::new(app, view, (320.0, 120.0), Env::new(false, 1.0));
        rt.frame(0.0);

        let sr = rect_of(&rt, "search");
        rt.pointer_down(sr[0] + 40.0, sr[1] + sr[3] * 0.5);
        rt.pointer_up(sr[0] + 40.0, sr[1] + sr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.search.focused);
        assert_eq!(rt.state.search.text, "query");

        // Stage 1 Escape: clears query text while keeping focus on the field.
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(1.0 / 60.0);
        assert!(rt.state.search.text.is_empty());
        assert!(rt.state.search.focused);

        // Stage 2 Escape: already empty -> releases focus and unmounts caret.
        rt.key(KeyEvent::from(Key::Escape));
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.search.focused);
        assert!(!rt.elements().iter().any(|e| e.key.as_deref() == Some("caret")));
    }

    #[test]
    fn search_field_styles_and_toolbar_inactive_downgrade_render() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            col()
                .padding(16.0)
                .gap(12.0)
                .child(
                    MacSearchField::new(&s.search)
                        .key("content-pill")
                        .field_style(SearchFieldStyle::ContentAreaPill)
                        .state(ControlState::Focus)
                        .build(&th),
                )
                .child(
                    MacSearchField::new(&s.search)
                        .key("dialog-rect")
                        .field_style(SearchFieldStyle::DialogRoundedRect)
                        .build(&th),
                )
                .child(
                    MacSearchField::new(&s.search)
                        .key("sidebar-search")
                        .field_style(SearchFieldStyle::Sidebar)
                        .build(&th),
                )
                .child(
                    MacSearchField::new(&s.search)
                        .key("toolbar-active")
                        .field_style(SearchFieldStyle::ToolbarPill)
                        .window_active(true)
                        .state(ControlState::Focus)
                        .build(&th),
                )
                .child(
                    MacSearchField::new(&s.search)
                        .key("toolbar-inactive")
                        .field_style(SearchFieldStyle::ToolbarPill)
                        .window_active(false)
                        .state(ControlState::Focus)
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 280.0), Env::new(true, 1.0));
        rt.frame(0.0);

        for key in ["content-pill", "dialog-rect", "toolbar-active", "toolbar-inactive"] {
            let r = rect_of(&rt, key);
            assert_eq!(r[3], 24.0, "{key} height");
        }
        assert_eq!(rect_of(&rt, "sidebar-search")[3], SIDEBAR_SEARCH_HEIGHT_DIP);

        // Toolbar active + content pill focused fields mount the independent 2pt GPU caret;
        // Toolbar inactive hides its caret and focus ring.
        let carets: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|e| e.key.as_deref() == Some("caret"))
            .collect();
        assert_eq!(carets.len(), 2);
        assert_eq!(carets[0].rect[2], CARET_WIDTH_DIP);
        let expected_h = caret_height_dip(field_text_style(ControlSize::Medium).size, 24.0);
        assert_eq!(carets[0].rect[3], expected_h);
    }

    #[test]
    fn gpu_caret_measures_latin_digits_cjk_moves_with_arrows_and_never_appends_pipe() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            col().padding(16.0).child(
                MacTextField::new(&s.text)
                    .key("tf-cjk")
                    .width(Some(280.0))
                    .caret_blink(&s.blink)
                    .on_edit(|s: &mut App| &mut s.text)
                    .on_caret_blink(|s: &mut App| &mut s.blink)
                    .build(&th),
            )
        }

        let style = field_text_style(ControlSize::Medium);
        let sample = "Tahoe 2026 液态玻璃";
        let x0 = measure_prefix_caret_x(sample, 0, style);
        let x_latin = measure_prefix_caret_x(sample, 5, style);
        let x_digits = measure_prefix_caret_x(sample, 10, style);
        let x_cjk_mid = measure_prefix_caret_x(sample, 13, style);
        let x_end = measure_prefix_caret_x(sample, sample.chars().count(), style);
        assert_eq!(x0, 0.0);
        assert!(x_latin > 20.0);
        assert!(x_digits > x_latin + 20.0);
        assert!(x_cjk_mid > x_digits + 16.0);
        assert!(x_end > x_cjk_mid + 16.0);

        // Click-to-position midpoint hit-testing maps accurately across Latin, digits, and CJK.
        assert_eq!(hit_test_char_offset(sample, 0.0, style), 0);
        assert_eq!(hit_test_char_offset(sample, x_digits, style), 10);
        assert_eq!(hit_test_char_offset(sample, x_cjk_mid, style), 13);
        assert_eq!(hit_test_char_offset(sample, x_end + 40.0, style), sample.chars().count());

        let mut edit = TextEdit::new(sample);
        edit.focused = true;
        let app = App {
            text: edit,
            ..Default::default()
        };
        let mut rt = Runtime::new(app, view, (360.0, 120.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // Verify zero fake ASCII `|` pipe character ever concatenated into text.
        assert!(!rt.state.text.text.contains('|'));
        for elem in rt.elements() {
            if let Some(lbl) = &elem.label {
                assert!(!lbl.contains('|'), "unexpected '|' in label: {lbl}");
            }
        }

        let caret_end_x = rect_of(&rt, "caret")[0];
        // Press Left arrow twice across CJK characters -> caret shifts left accurately.
        rt.key(KeyEvent::from(Key::Left));
        rt.frame(1.0 / 60.0);
        let caret_after_1_left = rect_of(&rt, "caret")[0];
        assert!(caret_after_1_left < caret_end_x - 8.0);

        rt.key(KeyEvent::from(Key::Left));
        rt.frame(1.0 / 60.0);
        let caret_after_2_left = rect_of(&rt, "caret")[0];
        assert!(caret_after_2_left < caret_after_1_left - 8.0);

        // Press Right arrow once -> caret moves back right cleanly.
        rt.key(KeyEvent::from(Key::Right));
        rt.frame(1.0 / 60.0);
        let caret_after_right = rect_of(&rt, "caret")[0];
        assert!((caret_after_right - caret_after_1_left).abs() < 0.5);

        // Click near left edge inside field -> repositions caret cleanly to start.
        let field_rect = rect_of(&rt, "tf-cjk");
        rt.pointer_down(field_rect[0] + 10.0, field_rect[1] + field_rect[3] * 0.5);
        rt.pointer_up(field_rect[0] + 10.0, field_rect[1] + field_rect[3] * 0.5);
        rt.frame(1.0 / 60.0);
        let caret_after_click = rect_of(&rt, "caret")[0];
        assert!(caret_after_click < caret_after_2_left);
        assert!(!rt.state.text.text.contains('|'));
    }

    #[test]
    fn field_typography_510_cosine_breathing_caret_and_combo_gap_match_spec() {
        use crate::tokens::sizes::{COMBO_BUTTON_INSET, COMBO_TEXT_INSET_RIGHT};
        for sz in ControlSize::ALL {
            let st = field_text_style(sz);
            assert_eq!(st.weight, 510.0);
            assert_eq!(st.line_height, 16.0);
            let gap = (COMBO_TEXT_INSET_RIGHT.for_size(sz)
                - COMBO_BUTTON_WIDTH.for_size(sz)
                - COMBO_BUTTON_INSET.for_size(sz))
            .max(1.0);
            assert!(gap <= 2.0, "combo gap at {sz:?} = {gap}");
        }

        let t0 = Instant::now();
        let blink = CaretBlinkState::started_at(t0);
        // Solid throughout the 0.50 s post-typing hold.
        assert!(blink.is_solid_at(t0 + Duration::from_millis(499)));
        assert_eq!(blink.alpha_at(t0 + Duration::from_millis(499), false), 1.0);
        assert!(blink.needs_redraw(true, false));
        assert!(!blink.needs_redraw(false, false));

        // Smooth 1.0 s cosine breathing for dt >= 0.50 s:
        // dt = 0.50 s -> 1.00, dt = 0.75 s -> 0.53, dt = 1.00 s -> 0.06, dt = 1.50 s -> 1.00
        assert!(!blink.is_solid_at(t0 + Duration::from_millis(500)));
        assert!((blink.alpha_at(t0 + Duration::from_millis(500), false) - 1.0).abs() < 1e-5);
        assert!((blink.alpha_at(t0 + Duration::from_millis(750), false) - 0.53).abs() < 1e-4);
        assert!((blink.alpha_at(t0 + Duration::from_millis(1000), false) - 0.06).abs() < 1e-5);
        assert!((blink.alpha_at(t0 + Duration::from_millis(1500), false) - 1.0).abs() < 1e-5);

        // Deterministic `--snap` helper matches exact solid & mid-breath values.
        let solid_snap = CaretBlinkState::with_elapsed_secs(0.10);
        let mid_snap = CaretBlinkState::with_elapsed_secs(0.75);
        assert_eq!(solid_snap.alpha_at(t0, false), 1.0);
        assert!((mid_snap.alpha_at(t0, false) - 0.53).abs() < 1e-4);
        assert!(!mid_snap.needs_redraw(true, false));

        // Reduce Motion / OS blink-off / unfocused stop redraws cleanly.
        assert_eq!(blink.alpha_at(t0 + Duration::from_millis(1000), true), 1.0);
        assert_eq!(blink.next_wake_delay(t0 + Duration::from_millis(1000), true), None);
        assert_eq!(
            blink.next_wake_delay_for_focus(t0 + Duration::from_millis(750), false, false),
            None
        );
        let blink_off = blink.with_blink_enabled(false);
        assert_eq!(blink_off.alpha_at(t0 + Duration::from_millis(1000), false), 1.0);
        assert!(!blink_off.needs_redraw(true, false));
        assert_eq!(blink_off.next_wake_delay(t0 + Duration::from_millis(750), false), None);
        assert_eq!(blink.alpha_for_focus_at(t0 + Duration::from_millis(100), false, false), 0.0);
    }

    fn maybe_save_qa_png(name: &str, w: u32, h: u32, rgba: &[u8]) {
        if let Ok(dir) = std::env::var("MACOS_KIT_B3B_QA_DIR") {
            let path = std::path::PathBuf::from(dir).join(name);
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Ok(file) = std::fs::File::create(&path) {
                let writer = std::io::BufWriter::new(file);
                let mut enc = png::Encoder::new(writer, w, h);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                if let Ok(mut pw) = enc.write_header() {
                    let _ = pw.write_image_data(rgba);
                }
            }
        }
    }

    #[test]
    fn offscreen_gpu_fields_and_search_styles_visual_qa() {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, precompiled_misses};

        let Some(gpu) = Gpu::test_headless() else {
            return;
        };
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

        fn build_sheet(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            let empty = TextEdit::new("");
            let filled = TextEdit::new("Value");
            let search_q = TextEdit::new("Search");
            let secret = TextEdit::new("hunter2");
            let combo_ed = TextEdit::new("Apple");

            let bg = if theme.dark {
                srgb_rgba(30, 30, 30, 1.0)
            } else {
                srgb_rgba(248, 247, 244, 1.0)
            };

            let mut tf_idle = row().gap(10.0).center_y();
            let mut tf_focus = row().gap(10.0).center_y();
            let mut tf_dis = row().gap(10.0).center_y();
            for sz in ControlSize::ALL {
                tf_idle = tf_idle.child(
                    MacTextField::new(&filled)
                        .size(sz)
                        .width(Some(104.0))
                        .build(theme),
                );
                tf_focus = tf_focus.child(
                    MacTextField::new(&empty)
                        .size(sz)
                        .width(Some(104.0))
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                );
                tf_dis = tf_dis.child(
                    MacTextField::new(&filled)
                        .size(sz)
                        .width(Some(104.0))
                        .disabled(true)
                        .build(theme),
                );
            }

            let content_search = row()
                .gap(12.0)
                .center_y()
                .child(
                    MacSearchField::new(&empty)
                        .field_style(SearchFieldStyle::ContentAreaPill)
                        .width(Some(160.0))
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&search_q)
                        .field_style(SearchFieldStyle::ContentAreaPill)
                        .width(Some(160.0))
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&search_q)
                        .field_style(SearchFieldStyle::Sidebar)
                        .width(Some(168.0))
                        .build(theme),
                );

            let toolbar_strip = row()
                .w_full()
                .h(56.0)
                .radius(12.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .child(
                    row()
                        .absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .clip_rounded(12.0)
                        .child(el().w(140.0).h_full().fill(srgb_rgba(248, 247, 244, 1.0)))
                        .child(el().w(140.0).h_full().fill(srgb_rgba(0, 136, 255, 1.0)))
                        .child(el().w(140.0).h_full().fill(srgb_rgba(255, 56, 60, 1.0)))
                        .child(el().grow(1.0).h_full().fill(srgb_rgba(24, 26, 32, 1.0))),
                )
                .child(
                    MacSearchField::new(&empty)
                        .field_style(SearchFieldStyle::ToolbarPill)
                        .width(Some(130.0))
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&empty)
                        .field_style(SearchFieldStyle::ToolbarPill)
                        .width(Some(130.0))
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.75)
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&search_q)
                        .field_style(SearchFieldStyle::ToolbarPill)
                        .width(Some(130.0))
                        .window_active(false)
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&search_q)
                        .field_style(SearchFieldStyle::ToolbarPill)
                        .width(Some(130.0))
                        .disabled(true)
                        .build(theme),
                );

            let extras = row()
                .gap(12.0)
                .center_y()
                .child(MacSecureField::new(&secret).width(Some(160.0)).build(theme))
                .child(
                    MacTextField::new(&filled)
                        .width(Some(140.0))
                        .invalid(true)
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacComboBox::new("cb-qa", &combo_ed, &["Apple", "Banana"])
                        .width(Some(140.0))
                        .build(theme),
                )
                .child(
                    MacComboBox::new("cb-qa-dis", &combo_ed, &["Apple", "Banana"])
                        .width(Some(140.0))
                        .disabled(true)
                        .build(theme),
                );

            col()
                .w_full()
                .h_full()
                .fill(bg)
                .padding(16.0)
                .gap(14.0)
                .child(tf_idle)
                .child(tf_focus)
                .child(tf_dis)
                .child(content_search)
                .child(toolbar_strip)
                .child(extras)
        }

        let (w_pt, h_pt, scale) = (640.0, 340.0, 2.0_f32);
        let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
        let off = Offscreen::new(&gpu.device, pw, ph);

        for (name, theme) in [
            ("b3b_fields_light.png", MacTheme::light()),
            ("b3b_fields_dark.png", MacTheme::dark()),
            (
                "b3b_fields_dark_rt.png",
                MacTheme::dark().with_reduce_transparency(true),
            ),
        ] {
            let mut rt = Runtime::new(theme, build_sheet, (w_pt, h_pt), Env::new(theme.dark, scale));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &off, &mut rt);
            let rgba = off.read(&gpu.device);
            assert_eq!(rgba.len(), (pw * ph * 4) as usize);
            maybe_save_qa_png(name, pw, ph, &rgba);
        }
        if let Some(misses) = precompiled_misses(&gpu.device) {
            assert_eq!(misses, 0);
        }
    }

    #[test]
    fn offscreen_gpu_three_state_backing_and_breathing_caret_pixels() {
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

        let Some(gpu) = Gpu::test_headless() else {
            return;
        };
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

        fn build_demo(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            let rest_ed = TextEdit::new("Rest Input");
            let hover_ed = TextEdit::new("Hover Input");
            let mut solid_ed = TextEdit::new("Tahoe 2026");
            solid_ed.set_caret(solid_ed.text.len());
            let mut breath_ed = TextEdit::new("Tahoe 2026");
            breath_ed.set_caret(breath_ed.text.len());
            let search_ed = TextEdit::new("Liquid");

            let stripes = el()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .linear_gradient(
                    0.785,
                    [
                        (0.00, srgb_rgba(255, 59, 48, 1.0)),
                        (0.25, srgb_rgba(255, 204, 0, 1.0)),
                        (0.50, srgb_rgba(52, 199, 89, 1.0)),
                        (0.75, srgb_rgba(0, 122, 255, 1.0)),
                        (1.00, srgb_rgba(175, 82, 222, 1.0)),
                    ],
                );

            el().w_full()
                .h_full()
                .child(stripes)
                .child(
                    col()
                        .w_full()
                        .h_full()
                        .padding(18.0)
                        .gap(16.0)
                        .child(
                            row()
                                .gap(16.0)
                                .center_y()
                                .child(
                                    MacTextField::new(&rest_ed)
                                        .key("qa-rest")
                                        .size(ControlSize::Large)
                                        .width(Some(200.0))
                                        .state(ControlState::Rest)
                                        .build(theme),
                                )
                                .child(
                                    MacTextField::new(&hover_ed)
                                        .key("qa-hover")
                                        .size(ControlSize::Large)
                                        .width(Some(200.0))
                                        .state(ControlState::Hover)
                                        .build(theme),
                                ),
                        )
                        .child(
                            row()
                                .gap(16.0)
                                .center_y()
                                .child(
                                    MacTextField::new(&solid_ed)
                                        .key("qa-focus-solid")
                                        .size(ControlSize::Large)
                                        .width(Some(200.0))
                                        .state(ControlState::Focus)
                                        .caret_elapsed_secs(0.10)
                                        .build(theme),
                                )
                                .child(
                                    MacTextField::new(&breath_ed)
                                        .key("qa-focus-breath")
                                        .size(ControlSize::Large)
                                        .width(Some(200.0))
                                        .state(ControlState::Focus)
                                        .caret_elapsed_secs(0.75)
                                        .build(theme),
                                ),
                        )
                        .child(
                            MacSearchField::new(&search_ed)
                                .key("qa-sidebar-search")
                                .field_style(SearchFieldStyle::Sidebar)
                                .width(Some(200.0))
                                .state(ControlState::Focus)
                                .caret_elapsed_secs(0.10)
                                .build(theme),
                        ),
                )
        }

        let (w_pt, h_pt, scale) = (460.0, 180.0, 2.0_f32);
        let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
        let off = Offscreen::new(&gpu.device, pw, ph);

        let sample_rgba = |buf: &[u8], x_pt: f32, y_pt: f32| -> [u8; 4] {
            let px = ((x_pt * scale).round() as u32).min(pw - 1);
            let py = ((y_pt * scale).round() as u32).min(ph - 1);
            let idx = ((py * pw + px) * 4) as usize;
            [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
        };

        for (name, theme) in [
            ("module6_inputs_dark.png", MacTheme::dark()),
            ("module6_inputs_light.png", MacTheme::light()),
        ] {
            let mut rt = Runtime::new(theme, build_demo, (w_pt, h_pt), Env::new(theme.dark, scale));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &off, &mut rt);
            let rgba = off.read(&gpu.device);

            if let Ok(dir) = std::env::var("MACOS_KIT_INPUT_QA_DIR") {
                let path = std::path::PathBuf::from(dir).join(name);
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(file) = std::fs::File::create(&path) {
                    let writer = std::io::BufWriter::new(file);
                    let mut enc = png::Encoder::new(writer, pw, ph);
                    enc.set_color(png::ColorType::Rgba);
                    enc.set_depth(png::BitDepth::Eight);
                    if let Ok(mut pw_enc) = enc.write_header() {
                        let _ = pw_enc.write_image_data(&rgba);
                    }
                }
            }

            // Locate solid vs mid-breath carets in rendered scene and verify `#007AFF` blue dominance
            // plus lower blue contrast in mid-breath (`dt = 0.75s`) vs solid (`dt = 0.10s`).
            let carets: Vec<[f32; 4]> = rt
                .elements()
                .into_iter()
                .filter(|e| e.key.as_deref() == Some("caret"))
                .map(|e| e.rect)
                .collect();
            assert_eq!(carets.len(), 3, "solid + mid-breath + focused sidebar search carets");

            let c_solid = sample_rgba(
                &rgba,
                carets[0][0] + carets[0][2] * 0.5,
                carets[0][1] + carets[0][3] * 0.5,
            );
            let c_breath = sample_rgba(
                &rgba,
                carets[1][0] + carets[1][2] * 0.5,
                carets[1][1] + carets[1][3] * 0.5,
            );
            assert!(
                c_solid[2] > c_solid[0].saturating_add(60),
                "{name}: solid caret must be #007AFF accent blue (not white), got {c_solid:?}"
            );
            if theme.dark {
                assert!(
                    c_solid[2] > c_breath[2],
                    "{name}: mid-breath caret should have lower blue intensity than solid: solid={c_solid:?}, breath={c_breath:?}"
                );
            } else {
                // Over white light-mode focused surface, solid #007AFF has lower R than blended mid-breath.
                assert!(
                    c_solid[0] < c_breath[0],
                    "{name}: mid-breath caret should blend lighter over white than solid: solid={c_solid:?}, breath={c_breath:?}"
                );
            }
        }
    }

    #[test]
    fn caret_metrics_collinear_with_midline_across_all_control_sizes() {
        for sz in ControlSize::ALL {
            let h = GLOBAL_HEIGHT.for_size(sz);
            let st = field_text_style(sz);
            let expected_ch = (st.size * CARET_HEIGHT_FONT_RATIO)
                .round()
                .clamp(8.0, (h - 2.0).max(8.0));
            let ch = caret_height_dip(st.size, h);
            assert_eq!(ch, expected_ch, "caret height at {sz:?}");
            let cy = caret_y_dip(0.0, h, ch);
            let expected_cy = (h * 0.5 - ch * 0.5).round().max(0.0);
            assert_eq!(cy, expected_cy, "caret top Y at {sz:?}");
            let caret_mid = cy + ch * 0.5;
            assert!(
                (caret_mid - h * 0.5).abs() <= 0.5 + 1e-4,
                "caret center {caret_mid} off midline {} at {sz:?}",
                h * 0.5
            );
        }
        // Medium (24 DIP, 13pt) & Sidebar/Large (28 DIP, 13pt): exact integer symmetric bounds.
        assert_eq!(caret_height_dip(13.0, 24.0), 16.0);
        assert_eq!(caret_y_dip(0.0, 24.0, 16.0), 4.0);
        assert_eq!(caret_height_dip(13.0, 28.0), 16.0);
        assert_eq!(caret_y_dip(0.0, 28.0, 16.0), 6.0);
    }

    #[test]
    fn offscreen_gpu_single_line_optical_alignment_and_single_combo_focus_frame() {
        use crate::controls::MacPopUpButton;
        use crate::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

        let Some(gpu) = Gpu::test_headless() else {
            return;
        };
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);

        fn build_probe(theme: &MacTheme, _: &mut Cx<MacTheme>) -> El {
            let empty = TextEdit::new("");
            let combo_ed = TextEdit::new("Data Table");
            let mut text_ed = TextEdit::new("Liquid Glass Studio");
            text_ed.set_caret(text_ed.text.len());
            let mut zh_ed = TextEdit::new("搜索笔记…");
            zh_ed.set_caret(zh_ed.text.len());
            col()
                .w_full()
                .h_full()
                .fill(srgb_rgba(24, 24, 28, 1.0))
                .padding(20.0)
                .gap(16.0)
                .child(
                    MacSearchField::new(&empty)
                        .key("p-sidebar-ph")
                        .field_style(SearchFieldStyle::Sidebar)
                        .width(Some(220.0))
                        .placeholder("搜索全部 10 个页面...")
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&empty)
                        .key("p-notes-ph")
                        .field_style(SearchFieldStyle::ContentAreaPill)
                        .width(Some(220.0))
                        .placeholder("搜索笔记...")
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacSearchField::new(&zh_ed)
                        .key("p-notes-val")
                        .field_style(SearchFieldStyle::ContentAreaPill)
                        .width(Some(220.0))
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacComboBox::new("p-combo", &combo_ed, &["Data Table"])
                        .width(Some(220.0))
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacTextField::new(&text_ed)
                        .key("p-text")
                        .width(Some(220.0))
                        .state(ControlState::Focus)
                        .caret_elapsed_secs(0.10)
                        .build(theme),
                )
                .child(
                    MacPopUpButton::new("p-popup", &["Matte Opaque", "Automatic"], Some(0))
                        .width(220.0)
                        .state(ControlState::Rest)
                        .build(theme),
                )
        }

        for scale in [1.0_f32, 1.25_f32, 1.5_f32, 2.0_f32] {
            let (w_pt, h_pt) = (280.0_f32, 310.0_f32);
            let (pw, ph) = ((w_pt * scale) as u32, (h_pt * scale) as u32);
            let off = Offscreen::new(&gpu.device, pw, ph);
            let theme = MacTheme::dark().with_dpi_scale(scale);
            let mut rt = Runtime::new(theme, build_probe, (w_pt, h_pt), Env::new(true, scale));
            rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &off, &mut rt);
            let rgba = off.read(&gpu.device);

            let elems = rt.elements();

            // Verify ASCII `...` placeholder was normalized to typographic `…` (U+2026).
            assert!(
                elems.iter().any(|e| e.label.as_deref() == Some("搜索全部 10 个页面…")),
                "placeholder ellipsis must normalize to U+2026"
            );

            // Verify ComboBox has a single outer focus frame, 1px vertical inner divider, and
            // ZERO secondary inner blue focus border around `[⌄]`.
            let combo_r = elems
                .iter()
                .find(|e| e.key.as_deref() == Some("p-combo"))
                .unwrap()
                .rect;
            let div_r = elems
                .iter()
                .find(|e| e.key.as_deref() == Some("combo-divider"))
                .unwrap()
                .rect;
            let btn_r = elems
                .iter()
                .find(|e| e.key.as_deref() == Some("combo-button"))
                .unwrap()
                .rect;
            assert!(
                (div_r[2] - 1.0).abs() < 0.1,
                "combo divider must be 1 DIP wide: {div_r:?}"
            );
            let combo_mid_y = combo_r[1] + combo_r[3] * 0.5;
            assert!(
                ((btn_r[1] + btn_r[3] * 0.5) - combo_mid_y).abs() < 0.1,
                "combo-button center must align with combo midline"
            );
            let inner_btn_x = ((btn_r[0] + 4.0) * scale).round() as u32;
            let inner_btn_y = ((btn_r[1] + 1.5) * scale).round() as u32;
            let b_idx = ((inner_btn_y * pw + inner_btn_x) * 4) as usize;
            let btn_top_px = [rgba[b_idx], rgba[b_idx + 1], rgba[b_idx + 2]];
            assert!(
                btn_top_px[2] <= btn_top_px[0].saturating_add(45),
                "scale={scale}: combo-button must NOT have an inner blue focus border, got RGB {btn_top_px:?}"
            );

            // Verify 4-element collinearity (magnifier, caret, text ink, clear button) in p-notes-val.
            let notes_r = elems
                .iter()
                .find(|e| e.key.as_deref() == Some("p-notes-val"))
                .unwrap()
                .rect;
            let notes_mid = notes_r[1] + notes_r[3] * 0.5;
            let mag_r = elems
                .iter()
                .filter(|e| e.key.as_deref() == Some("magnifier-slot"))
                .find(|e| (e.rect[1] - notes_r[1]).abs() < notes_r[3])
                .unwrap()
                .rect;
            let caret_r = elems
                .iter()
                .filter(|e| e.key.as_deref() == Some("caret"))
                .find(|e| (e.rect[1] - notes_r[1]).abs() < notes_r[3])
                .unwrap()
                .rect;
            let clr_r = elems
                .iter()
                .find(|e| e.key.as_deref() == Some("clear"))
                .unwrap()
                .rect;
            assert!(((mag_r[1] + mag_r[3] * 0.5) - notes_mid).abs() <= 0.5);
            assert!(((caret_r[1] + caret_r[3] * 0.5) - notes_mid).abs() <= 0.5);
            assert!(((clr_r[1] + clr_r[3] * 0.5) - notes_mid).abs() <= 0.5);

            // Verify rasterized ink bounds satisfy |top_gap - bottom_gap| <= 1 px at every DPI scale.
            for (key, x_start_dip, x_end_dip) in [
                ("p-sidebar-ph", 30.0_f32, 160.0_f32),
                ("p-notes-ph", 30.0_f32, 140.0_f32),
                ("p-notes-val", 30.0_f32, 140.0_f32),
                ("p-combo", 10.0_f32, 120.0_f32),
            ] {
                let r = elems
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect;
                let y0_px = (r[1] * scale).round() as u32;
                let y1_px = ((r[1] + r[3]) * scale).round() as u32;
                let bg_x = ((r[0] + r[2] - 40.0) * scale).round() as u32;
                let bg_y = ((r[1] + r[3] * 0.5) * scale).round() as u32;
                let bg_idx = ((bg_y * pw + bg_x) * 4) as usize;
                let bg = [rgba[bg_idx], rgba[bg_idx + 1], rgba[bg_idx + 2]];

                let tx0 = ((r[0] + x_start_dip) * scale).round() as u32;
                let tx1 = ((r[0] + x_end_dip) * scale).round() as u32;
                let inner_y0 = y0_px + (1.0 * scale).round() as u32;
                let inner_y1 = y1_px - (1.0 * scale).round() as u32;
                let mut min_y = u32::MAX;
                let mut max_y = 0u32;
                for py in (inner_y0 + 1)..(inner_y1 - 1) {
                    for px in tx0..tx1 {
                        let idx = ((py * pw + px) * 4) as usize;
                        let dr = (rgba[idx] as i32 - bg[0] as i32).abs();
                        let dg = (rgba[idx + 1] as i32 - bg[1] as i32).abs();
                        let db = (rgba[idx + 2] as i32 - bg[2] as i32).abs();
                        if dr.max(dg).max(db) > 22 && !(rgba[idx + 2] > rgba[idx].saturating_add(45))
                        {
                            min_y = min_y.min(py);
                            max_y = max_y.max(py);
                        }
                    }
                }
                assert!(min_y <= max_y, "{key} at scale={scale}: no ink pixels detected");
                let top_gap = min_y as f32 - inner_y0 as f32;
                let bot_gap = (inner_y1 as f32 - 1.0) - max_y as f32;
                assert!(
                    (top_gap - bot_gap).abs() <= 1.0,
                    "{key} at scale={scale}: |top_gap({top_gap}) - bot_gap({bot_gap})| > 1.0 px"
                );
            }
        }
    }
}
