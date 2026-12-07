use rune::{Color, El, Shadow, Spring, Transition, el};

use crate::theme::MacTheme;
use crate::tokens::glass::{
    ElevationShadowSpec, FloatingElevation, POPOVER_SHADOW_MARGIN_DIP, SOFT_CLIP_BOTTOM,
    SOFT_CLIP_EDGE, ShadowLayerSpec, WINDOW_SHADOW_MARGIN_DIP,
};

/// Complete semantic elevation ladder including all 6 [`FloatingElevation`] tiers plus `Hud` and
/// `Subtle` for compact floating indicators, tooltips, and control knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ShadowElevation {
    /// Active macOS 27 Window / Sheet / Save Dialog (`dy=18, r=54, a=0.57/0.30` + `r=1 a=0.80`).
    WindowActive,
    /// Inactive macOS 27 Window (`dy=7, r=21, a=0.35/0.20` + `r=1 a=0.80`).
    WindowInactive,
    /// Opaque `Utility Panel` (`dy=5, r=20, a=0.30`).
    UtilityPanel,
    /// Official macOS 27 `Menu` / `Popover` / `Notification` deep ambient shadow (`dy=8, r=48`).
    MenuPopover,
    /// Larger compact shell panels (`dy=9, sigma=12.5, a=0.28` + micro-contact).
    Panel,
    /// Compact shell popovers (`dy=7, sigma=10.5, a=0.24` + micro-contact).
    #[default]
    Popover,
    /// Floating HUD / Volume / Toast pill (`dy=6, r=24, a=0.32/0.20` + contact `dy=1.5, r=4`).
    Hud,
    /// Subtle control / tooltip / resting knob drop shadow (`dy=1.5, r=5, a=0.18/0.10` + `r=1`).
    Subtle,
}

impl From<FloatingElevation> for ShadowElevation {
    #[inline]
    fn from(e: FloatingElevation) -> Self {
        match e {
            FloatingElevation::WindowActive => Self::WindowActive,
            FloatingElevation::WindowInactive => Self::WindowInactive,
            FloatingElevation::UtilityPanel => Self::UtilityPanel,
            FloatingElevation::MenuPopover => Self::MenuPopover,
            FloatingElevation::Panel => Self::Panel,
            FloatingElevation::Popover => Self::Popover,
        }
    }
}

impl ShadowElevation {
    /// Resolves exact primary + optional secondary shadow layers and recommended headroom margin.
    #[inline]
    pub const fn shadow_spec(self, dark: bool) -> ElevationShadowSpec {
        match self {
            Self::WindowActive => FloatingElevation::WindowActive.shadow_spec(dark),
            Self::WindowInactive => FloatingElevation::WindowInactive.shadow_spec(dark),
            Self::UtilityPanel => FloatingElevation::UtilityPanel.shadow_spec(dark),
            Self::MenuPopover => FloatingElevation::MenuPopover.shadow_spec(dark),
            Self::Panel => FloatingElevation::Panel.shadow_spec(dark),
            Self::Popover => FloatingElevation::Popover.shadow_spec(dark),
            Self::Hud => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(6.0, 24.0, 12.0, if dark { 0.32 } else { 0.20 }),
                secondary: Some(ShadowLayerSpec::new(
                    1.5,
                    4.0,
                    2.0,
                    if dark { 0.14 } else { 0.09 },
                )),
                recommended_margin_dip: POPOVER_SHADOW_MARGIN_DIP,
            },
            Self::Subtle => ElevationShadowSpec {
                primary: ShadowLayerSpec::new(1.5, 5.0, 2.5, if dark { 0.18 } else { 0.10 }),
                secondary: Some(ShadowLayerSpec::new(
                    0.5,
                    1.0,
                    0.5,
                    if dark { 0.10 } else { 0.06 },
                )),
                recommended_margin_dip: 12.0,
            },
        }
    }
}

fn apply_shadow_spec(el: El, spec: ElevationShadowSpec) -> El {
    let mut node = el.box_shadow(Shadow::core_animation(
        0.0,
        spec.primary.offset_y_dip,
        spec.primary.blur_sigma_dip,
        Color::BLACK.alpha(spec.primary.alpha),
    ));
    if let Some(sec) = spec.secondary {
        node = node.box_shadow(Shadow::core_animation(
            0.0,
            sec.offset_y_dip,
            sec.blur_sigma_dip,
            Color::BLACK.alpha(sec.alpha),
        ));
    }
    node
}

/// Applies calibrated one- or two-layer downward optical shadows (`Ambient + Contact/Contour`)
/// matched to [`FloatingElevation`] (`WindowActive`, `WindowInactive`, `UtilityPanel`,
/// `MenuPopover`, `Panel`, `Popover`) and theme polarity.
///
/// Never applies `.clip_rounded(...)` to the shadowed element (shadow + clip rule).
#[inline]
pub fn apply_elevation_shadow(el: El, elevation: FloatingElevation, dark: bool) -> El {
    apply_shadow_spec(el, elevation.shadow_spec(dark))
}

/// Applies calibrated elevation shadows for any of the 8 [`ShadowElevation`] levels
/// (`WindowActive`, `WindowInactive`, `UtilityPanel`, `MenuPopover`, `Panel`, `Popover`,
/// `Hud`, `Subtle`), reading polarity from `theme.dark`.
#[inline]
pub fn apply_elevation_shadow_level(el: El, theme: &MacTheme, level: ShadowElevation) -> El {
    apply_shadow_spec(el, level.shadow_spec(theme.dark))
}

/// Applies calibrated floating HUD / toast shadows (`dy=6, r=24` + micro-contact).
#[inline]
pub fn apply_hud_shadow(el: El, dark: bool) -> El {
    apply_shadow_spec(el, ShadowElevation::Hud.shadow_spec(dark))
}

/// Applies subtle control / tooltip / knob shadows (`dy=1.5, r=5` + hairline contact).
#[inline]
pub fn apply_subtle_shadow(el: El, dark: bool) -> El {
    apply_shadow_spec(el, ShadowElevation::Subtle.shadow_spec(dark))
}

/// Wraps a floating `card` inside a transparent `margin`-padded soft-clip container so elevation
/// shadows decay cleanly to `< 1 LSB` before clipping and keep the outermost `1px` border strictly
/// `Alpha == 0`.
pub fn shadow_wrapper(margin: f32, card: El) -> El {
    if !margin.is_finite() || margin <= 0.0 {
        return card;
    }
    let outer_pad = 1.0_f32.min(margin);
    let inner_pad = (margin - outer_pad).max(0.0);
    let (fade_edge, fade_bottom) = if margin >= 60.0 {
        (16.0_f32.min(inner_pad * 0.5), 18.0_f32.min(inner_pad * 0.5))
    } else {
        (
            SOFT_CLIP_EDGE.min(inner_pad * 0.5),
            SOFT_CLIP_BOTTOM.min(inner_pad * 0.5),
        )
    };
    let soft_clip = el()
        .transition(Transition::none())
        .motion(Spring::NONE)
        .clip_fade(fade_edge, fade_edge, fade_edge, fade_bottom)
        .padding(inner_pad)
        .child(card);
    el().transition(Transition::none())
        .motion(Spring::NONE)
        .padding(outer_pad)
        .child(soft_clip)
}

/// Wraps `card` with the standard [`POPOVER_SHADOW_MARGIN_DIP`] (`36.0 DIP`) shadow headroom.
#[inline]
pub fn shadow_wrapper_default(card: El) -> El {
    shadow_wrapper(POPOVER_SHADOW_MARGIN_DIP, card)
}

/// Wraps `card` with the extended [`WINDOW_SHADOW_MARGIN_DIP`] (`72.0 DIP`) headroom required by
/// `WindowActive` (`r=54`) and `MenuPopover` (`r=48`) deep shadows.
#[inline]
pub fn shadow_wrapper_window(card: El) -> El {
    shadow_wrapper(WINDOW_SHADOW_MARGIN_DIP, card)
}

/// Wraps `card` using the exact `recommended_margin_dip` of `elevation` (`36.0` or `72.0 DIP`).
#[inline]
pub fn shadow_wrapper_for_elevation(elevation: FloatingElevation, card: El) -> El {
    shadow_wrapper(elevation.shadow_spec(true).recommended_margin_dip, card)
}
