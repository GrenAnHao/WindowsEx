//! Shared button and surface helpers for [`super::MacAlert`], [`super::MacSheet`], and
//! [`super::MacSaveDialog`].

use rune::{El, TextStyle, row, text};

use crate::materials::{
    ShadowElevation, apply_control_bg, apply_density_glass, apply_elevation_shadow,
    apply_elevation_shadow_level,
};
use crate::motion::{GLASS_PRESS_BUTTON_SCALE, apply_glass_press_energize};
use crate::theme::{ControlState, MacTheme};
use crate::tokens::sizes::SHEET_CORNER_RADIUS_DIP;
use crate::tokens::typography::{MacTextRole, MacTypography};
use crate::tokens::{ControlBgRole, FloatingElevation, OpticalDensityTier};

/// Shared helper building a macOS 27 action button with explicit weight, height, radius, and `px`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_overlay_button(
    key: String,
    label: String,
    role: ControlBgRole,
    state: ControlState,
    height_dip: f32,
    radius_dip: f32,
    padding_x_dip: f32,
    fixed_width_dip: Option<f32>,
    hug_width: bool,
    font_weight: f32,
    theme: &MacTheme,
    binder: Option<Box<dyn FnOnce(El) -> El>>,
) -> El {
    let spec = theme.control_bg(role, state, false, true);
    let label_font = TextStyle {
        weight: font_weight,
        ..MacTypography::style(MacTextRole::Body, false)
    };

    let mut btn = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .h(height_dip)
        .px(padding_x_dip)
        .center()
        .radius(radius_dip);

    if let Some(w) = fixed_width_dip {
        btn = btn.w(w);
    } else if hug_width {
        btn = btn.w_fit();
    } else {
        btn = btn.grow(1.0);
    }

    btn = apply_control_bg(btn, role, state, false, true, theme).radius(radius_dip);
    let enabled = state != ControlState::Disabled;
    if enabled {
        btn = apply_glass_press_energize(btn, GLASS_PRESS_BUTTON_SCALE, theme).hit();
        if let Some(bind) = binder {
            btn = bind(btn);
        }
    } else {
        btn = btn.disabled(true);
    }

    btn.child(text(label).font(label_font).color(spec.fg).truncate())
}

/// Applies the Tier-3 `ModalPanelAndSheet` Liquid Glass surface (`blur_sigma = 36 px`,
/// Dark `rgba(36,36,42,0.88)` / Light `rgba(248,248,250,0.91)`, 100% density from Frame 0) and
/// `WindowActive r=54+1` shadow (with automatic `Panel` fallback for compact `< 60pt` wrappers).
pub(super) fn apply_sheet_surface_and_shadow(
    card: El,
    shadow_margin: f32,
    theme: &MacTheme,
) -> El {
    let mut node = apply_density_glass(
        card,
        OpticalDensityTier::ModalPanelAndSheet,
        SHEET_CORNER_RADIUS_DIP,
        None,
        theme,
    );
    if theme.high_contrast {
        node = node.border(theme.hairline_dip(), theme.palette().label_tertiary);
    }

    // Compact wrappers (`0 < margin < 60`, e.g. `POPOVER_SHADOW_MARGIN_DIP = 36`) use `Panel`
    // so shadows decay cleanly to `< 1 LSB` before the soft-clip envelope; full `72pt` / unframed
    // sheets render the official `WindowActive` (`dy=18, r=54 + r=1`) elevation.
    if shadow_margin > 0.0 && shadow_margin < 60.0 {
        apply_elevation_shadow(node, FloatingElevation::Panel, theme.dark)
    } else {
        apply_elevation_shadow_level(node, theme, ShadowElevation::WindowActive)
    }
}
