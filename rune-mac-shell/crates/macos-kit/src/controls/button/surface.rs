//! Shared button roles, glyph sizing, and Liquid Glass / bordered surface styling.

use rune::{Color, El, Icon, Shadow};

use crate::icons::MacIcon;
use crate::materials::{
    apply_control_bg, apply_focus_ring_state, apply_liquid_glass_for_component,
};
use crate::motion::{MacMotion, SPRING_CONTROL, apply_glass_press_energize};
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, FigmaBlendMode, blend_srgb_over};
use crate::tokens::glass::GlassTier;
use crate::tokens::sizes::ControlSize;

use crate::controls::{hover_overlay_color, press_overlay_color};

use super::BUTTON_ARMED_PRESS_SCALE;

/// macOS 27 / SwiftUI-aligned button roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ButtonRole {
    /// Standard bordered push button (`_Control BG/Bordered`).
    #[default]
    Default,
    /// Accent-filled primary CTA (`_Control BG/Bordered - Prominent`).
    Prominent,
    /// Subtle destructive tint (`_Control BG/Bordered - Destructive`).
    Destructive,
    /// Solid red destructive CTA (`_Control BG/Bordered - Prominent - Destructive`).
    ProminentDestructive,
    /// Accent-tinted secondary action (`_Control BG/Bordered - Tinted`).
    Tinted,
    /// Borderless / inline text or icon button (`hover` / `press` surface only).
    Borderless,
    /// Floating Liquid Glass pill / button (`GlassTier::Small`).
    Glass,
}

/// Direction for [`super::MacArrowButton`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ArrowDirection {
    Up,
    Down,
    Left,
    #[default]
    Right,
}

impl ArrowDirection {
    pub(super) const fn icon(self) -> &'static Icon {
        match self {
            Self::Up => &MacIcon::CHEVRON_UP,
            Self::Down => &MacIcon::CHEVRON_DOWN,
            Self::Left => &MacIcon::CHEVRON_LEFT,
            Self::Right => &MacIcon::CHEVRON_RIGHT,
        }
    }

    pub(super) const fn default_label(self, theme: &MacTheme) -> &'static str {
        match self {
            Self::Up => theme.tr("Up", "向上"),
            Self::Down => theme.tr("Down", "向下"),
            Self::Left => theme.tr("Previous", "上一项"),
            Self::Right => theme.tr("Next", "下一项"),
        }
    }
}

pub(super) fn button_icon_size(size: ControlSize) -> f32 {
    match size {
        ControlSize::Mini => 10.0,
        ControlSize::Small => 12.0,
        ControlSize::Medium => 13.0,
        ControlSize::Large => 14.0,
        ControlSize::ExtraLarge => 16.0,
    }
}

/// Fixed pixel-grid-aligned DIP icon size for [`super::MacIconButton`], ensuring integer physical
/// size and integer top-left alignment inside square/circular buttons at `1.0x`, `1.5x`, and `2.0x` DPI.
pub(super) fn icon_button_glyph_size(size: ControlSize, icon_view: f32) -> f32 {
    match size {
        ControlSize::Mini => {
            if icon_view >= 24.0 {
                12.0
            } else {
                10.0
            }
        }
        ControlSize::Small => 12.0,
        ControlSize::Medium => {
            if icon_view >= 24.0 {
                16.0
            } else {
                12.0
            }
        }
        ControlSize::Large | ControlSize::ExtraLarge => 16.0,
    }
}

#[derive(Clone, Copy)]
pub(super) struct ButtonSurfaceArgs {
    pub(super) role: ButtonRole,
    pub(super) state: ControlState,
    pub(super) on: bool,
    pub(super) window_active: bool,
    pub(super) radius: f32,
    pub(super) override_scale: Option<f32>,
}

pub(super) fn apply_button_surface(
    el_in: El,
    args: ButtonSurfaceArgs,
    theme: &MacTheme,
) -> (El, Color) {
    let ButtonSurfaceArgs {
        role,
        state,
        on,
        window_active,
        radius,
        override_scale,
    } = args;
    let palette = theme.palette();
    let disabled = state == ControlState::Disabled;
    let motion = MacMotion::resolve(SPRING_CONTROL, theme.reduce_motion);

    let (mut node, fg) = match role {
        ButtonRole::Default => {
            let spec = theme.control_bg(ControlBgRole::Bordered, state, on, window_active);
            let styled =
                apply_control_bg(el_in, ControlBgRole::Bordered, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::Prominent => {
            let spec = theme.control_bg(ControlBgRole::Prominent, state, on, window_active);
            let styled =
                apply_control_bg(el_in, ControlBgRole::Prominent, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::Destructive => {
            let spec = theme.control_bg(ControlBgRole::Destructive, state, on, window_active);
            let styled = apply_control_bg(
                el_in,
                ControlBgRole::Destructive,
                state,
                on,
                window_active,
                theme,
            );
            (styled, spec.fg)
        }
        ButtonRole::ProminentDestructive => {
            let spec =
                theme.control_bg(ControlBgRole::ProminentDestructive, state, on, window_active);
            let styled = apply_control_bg(
                el_in,
                ControlBgRole::ProminentDestructive,
                state,
                on,
                window_active,
                theme,
            );
            (styled, spec.fg)
        }
        ButtonRole::Tinted => {
            let spec = theme.control_bg(ControlBgRole::Tinted, state, on, window_active);
            let styled =
                apply_control_bg(el_in, ControlBgRole::Tinted, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::Borderless => {
            // Official macOS 27 `_Labels - Borderless` (`4341:2333`, `4341:3261`, `4341:3093`,
            // `T3-P0-02`): ZERO painted hover/pressed background box, NO double-dimming
            // `layer_opacity(0.45)`, single `0.50` foreground alpha when disabled, and direct
            // `LINEAR_BURN / LINEAR_DODGE` `0.18` text tinting when pressed.
            let mut n = el_in.continuous_corners().fill(Color::TRANSPARENT);
            if state == ControlState::Focus {
                n = apply_focus_ring_state(n, true, Some(radius), theme);
            }
            let accent = if theme.context == SurfaceContext::OverGlass && !theme.dark {
                theme.accent_vibrant()
            } else {
                theme.accent_color()
            };
            let fg = if disabled {
                accent.alpha(0.50)
            } else if state == ControlState::Pressed {
                if theme.dark {
                    blend_srgb_over(accent, Color::WHITE.alpha(0.18), FigmaBlendMode::LinearDodge)
                } else {
                    blend_srgb_over(accent, Color::BLACK.alpha(0.18), FigmaBlendMode::LinearBurn)
                }
            } else {
                accent
            };
            (n, fg)
        }
        ButtonRole::Glass => {
            let tier = if !window_active {
                GlassTier::SmallInactive
            } else if on {
                GlassTier::SmallTinted
            } else {
                GlassTier::Small
            };
            let mut n = apply_liquid_glass_for_component(
                el_in,
                theme,
                tier,
                OpticalComponentKind::GlassButton,
                radius,
                None,
                1.0,
                [1.0, 1.0, 0.0, 0.0],
            );
            if state == ControlState::Hover {
                n = n.fill(hover_overlay_color(theme));
            } else if state == ControlState::Pressed {
                n = n.fill(press_overlay_color(theme));
            } else if state == ControlState::Rest {
                n = n.hover(hover_overlay_color(theme));
            }
            if state == ControlState::Focus {
                n = apply_focus_ring_state(n, true, Some(radius), theme);
            }
            if disabled {
                n = n.layer_opacity(0.45);
            } else if window_active && !theme.reduce_transparency {
                n = n.box_shadow(Shadow::core_animation(
                    0.0,
                    4.0,
                    10.0,
                    Color::BLACK.alpha(if theme.dark { 0.24 } else { 0.12 }),
                ));
            }
            let fg = if disabled {
                palette.label_tertiary
            } else if on && window_active {
                Color::WHITE
            } else {
                palette.label_primary
            };
            (n, fg)
        }
    };

    node = node.token_motion(motion);

    if let Some(scale) = override_scale {
        if !theme.reduce_motion {
            node = node.scale(scale);
        }
    } else if state == ControlState::Rest {
        if role == ButtonRole::Borderless {
            // Borderless keeps zero painted press box while still honoring `0.97` ArmedInside shrink.
            let (down, up) = MacMotion::press_pair(theme.reduce_motion);
            node = node.press_motion(down, up);
            if !theme.reduce_motion {
                node = node.press_scale(BUTTON_ARMED_PRESS_SCALE);
            }
        } else {
            // All solid and `ButtonRole::Glass` buttons share the single critically damped
            // (`ζ = 1.00`, zero bounce, `<= 180ms` settle) press motion pair — never overriding
            // `ButtonRole::Glass` with underdamped `jelly_damping`.
            node = apply_glass_press_energize(node, BUTTON_ARMED_PRESS_SCALE, theme);
        }
    } else if state == ControlState::Pressed && !theme.reduce_motion {
        node = node.scale(BUTTON_ARMED_PRESS_SCALE);
    }

    (node, fg)
}
