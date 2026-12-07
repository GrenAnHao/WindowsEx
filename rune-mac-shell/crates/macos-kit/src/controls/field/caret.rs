//! Caret metrics, prefix measurement, and the cosine-breathing blink state machine.

use std::time::{Duration, Instant};

use rune::{Color, TextEdit, TextStyle};

use crate::interaction::{CARET_TYPING_SOLID_SECS, caret_breathing_alpha, caret_needs_redraw};
use crate::tokens::colors::srgb_rgba;

use super::{CARET_ACCENT_BLUE_RGB, CARET_HEIGHT_FONT_RATIO};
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
