use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, FigmaBlendMode, blend_srgb_over, over_color, srgb_rgba};
use crate::tokens::sizes::BySize;
use rune::Color;

/// Porter-Duff 3-layer white composite opacity (`1 - (1-0.651)(1-0.451)(1-0.349)`) from
/// `_Kit/Knobs` (`4348:4744`) used for Dark, Over-Glass, and Disabled resting knobs.
pub const KIT_KNOB_COMPOSITE_ALPHA: f32 = 0.8753;

/// Maximum click dwell duration (ms) that still commits a binary tap toggle (`interactions.md` §1.1).
pub const SWITCH_TAP_MAX_DURATION_MS: u128 = 350;

/// Pre-press normalized micro-retraction distance (`0.06` from Off, `0.94` from On).
pub const SWITCH_PRE_PRESS_INSET: f32 = 0.06;

/// Flick velocity projection horizon (seconds) from `interactions.md` §1.1 (`pos + vt * 0.12`).
pub const SWITCH_FLICK_PROJECTION_SECS: f32 = 0.12;

/// Armed-inside press shrink factor for Checkbox and Radio controls (`interactions.md` §1.2).
pub const TOGGLE_ARMED_PRESS_SCALE: f32 = 0.94;

/// Dedicated vertical row spacing between items inside a vertical [`MacRadioGroup`] (decoupled
/// from horizontal `RADIO_SPACING`).
pub const RADIO_GROUP_VERTICAL_GAP: BySize<f32> = BySize::new(6.0, 6.0, 8.0, 8.0, 10.0);

/// Dedicated horizontal item spacing inside a horizontal [`MacRadioGroup`] (decoupled from
/// label-to-control `RADIO_SPACING`).
pub const RADIO_GROUP_HORIZONTAL_GAP: BySize<f32> = BySize::new(12.0, 14.0, 16.0, 18.0, 20.0);

/// Ratio of `MacIcon::CHECKMARK` painted glyph width to its `16.0` SVG viewBox (`10.706 / 16.0`).
pub(super) const CHECKMARK_VIEWBOX_FILL_RATIO: f32 = 10.706 / 16.0;

/// Checkbox and Radio tri-state value (`Unchecked`, `Checked`, `Mixed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum CheckState {
    #[default]
    Unchecked,
    Checked,
    Mixed,
}

impl CheckState {
    #[inline]
    pub const fn is_on(self) -> bool {
        !matches!(self, Self::Unchecked)
    }

    /// Standard user click cycle (`Unchecked <-> Checked`, `Mixed -> Checked`).
    #[inline]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Unchecked | Self::Mixed => Self::Checked,
            Self::Checked => Self::Unchecked,
        }
    }
}

impl From<bool> for CheckState {
    #[inline]
    fn from(checked: bool) -> Self {
        if checked {
            Self::Checked
        } else {
            Self::Unchecked
        }
    }
}

/// Official `_Kit/Knobs` (`4348:4744`) resting solid knob fill: pure `1.00` white for Content Area
/// switches/sliders (matching Figma's rendered `(255,255,255)` pixels in both Light & Dark across
/// Idle and Disabled rows), and 3-layer composite `0.8753` white for Over-Glass knobs.
#[inline]
pub(crate) fn kit_knob_idle_fill(theme: &MacTheme, enabled: bool) -> Color {
    if theme.reduce_transparency {
        return if enabled {
            Color::WHITE
        } else {
            Color::WHITE.alpha(0.95)
        };
    }
    if theme.context == SurfaceContext::ContentArea {
        Color::WHITE
    } else {
        Color::WHITE.alpha(KIT_KNOB_COMPOSITE_ALPHA)
    }
}


// ---------------------------------------------------------------------------
// Shared Checkbox & Radio Color / Blend Helpers (`497:3757`, `121:12141`, `_Kit/Glyphs`)
// ---------------------------------------------------------------------------

pub(super) struct ToggleBoxStyle {
    pub(super) fill: Color,
    pub(super) glyph_color: Color,
    pub(super) border: Color,
    pub(super) use_over_glass_blend: bool,
    pub(super) hover_overlay: Color,
    pub(super) press_overlay: Color,
}

pub(super) fn resolve_toggle_box_style(
    theme: &MacTheme,
    state: ControlState,
    on: bool,
    window_active: bool,
    is_radio: bool,
) -> ToggleBoxStyle {
    let over_glass = theme.context == SurfaceContext::OverGlass;
    let disabled = state == ControlState::Disabled;
    let pressed = state == ControlState::Pressed;
    let hovered = state == ControlState::Hover;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };
    let vib_blend = if theme.dark {
        FigmaBlendMode::LinearDodge
    } else {
        FigmaBlendMode::LinearBurn
    };

    if theme.reduce_transparency {
        let fill = if on && window_active {
            let a = theme.accent_color();
            if disabled {
                a.alpha(0.95)
            } else if pressed {
                over_color(base_ink.alpha(0.14), a).alpha(0.99)
            } else {
                a.alpha(0.99)
            }
        } else if theme.dark {
            srgb_rgba(52, 54, 62, if disabled { 0.95 } else { 0.98 })
        } else {
            srgb_rgba(224, 226, 232, if disabled { 0.95 } else { 0.98 })
        };
        let glyph_color = if on && window_active {
            Color::WHITE.alpha(if disabled { 0.72 } else { 1.0 })
        } else if disabled {
            base_ink.alpha(0.45)
        } else {
            base_ink.alpha(0.85)
        };
        let border = base_ink.alpha(if theme.high_contrast { 0.60 } else { 0.28 });
        return ToggleBoxStyle {
            fill,
            glyph_color,
            border,
            use_over_glass_blend: false,
            hover_overlay: base_ink.alpha(0.06),
            press_overlay: base_ink.alpha(0.12),
        };
    }

    if on && window_active {
        let spec = theme.control_bg(ControlBgRole::Controls, state, true, true);
        // Official `497:3837` / `497:3130`: Active Disabled On applies `0.45` ONLY to the BG layer
        // and `0.50` to the white glyph, while keeping label at `Labels/Tertiary` without
        // compounding `layer_opacity`.
        let fill = if disabled {
            spec.fill.alpha(0.45)
        } else if pressed {
            let mod_c = if theme.dark {
                srgb_rgba(20, 20, 20, 1.0)
            } else {
                srgb_rgba(230, 230, 230, 1.0)
            };
            blend_srgb_over(
                if over_glass {
                    theme.accent.vibrant(theme.dark, theme.high_contrast)
                } else {
                    theme.accent_color()
                },
                mod_c,
                vib_blend,
            )
        } else {
            spec.fill
        };
        let glyph_color = if disabled {
            spec.fg.alpha(0.50)
        } else {
            spec.fg
        };
        return ToggleBoxStyle {
            fill,
            glyph_color,
            border: spec.border,
            use_over_glass_blend: false,
            hover_overlay: spec.hover_overlay,
            press_overlay: spec.press_overlay,
        };
    }

    // Off or Inactive On (`!window_active`):
    // - Inactive Idle On: Checkbox BG `0.14` (`497:3787`), Radio BG `0.10` (`495:6876`).
    // - Off Idle: `0.10`, Pressed: `0.19`, Disabled: `0.05`, zero stroke.
    // - Glyph (`_Kit/Glyphs Style=Neutral`): `0.70` Idle/Pressed, `0.22` Disabled.
    let bg_alpha = if disabled {
        0.05
    } else if pressed {
        0.19
    } else if hovered {
        if on {
            if is_radio { 0.14 } else { 0.17 }
        } else {
            0.14
        }
    } else if on {
        if is_radio { 0.10 } else { 0.14 }
    } else {
        0.10
    };
    let glyph_alpha = if disabled { 0.22 } else { 0.70 };
    let border = if theme.high_contrast {
        base_ink.alpha(0.55)
    } else {
        Color::TRANSPARENT
    };

    ToggleBoxStyle {
        fill: base_ink.alpha(bg_alpha),
        glyph_color: base_ink.alpha(glyph_alpha),
        border,
        use_over_glass_blend: over_glass,
        hover_overlay: base_ink.alpha(if over_glass { 0.05 } else { 0.03 }),
        press_overlay: base_ink.alpha(if over_glass { 0.10 } else { 0.09 }),
    }
}
