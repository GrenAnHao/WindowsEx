//! `MacArrowButton`: circular directional / double-chevron button (`483:5553`).

use rune::{El, el, icon};

use crate::icons::MacIcon;
use crate::materials::{apply_control_bg, apply_focus_ring_state};
use crate::motion::{MacMotion, SPRING_CONTROL, apply_glass_press_energize};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::ControlBgRole;
use crate::tokens::sizes::{ButtonSizeMetrics, CAPSULE_RADIUS_DIP, ControlSize, GLOBAL_HEIGHT};

use crate::controls::{ControlActs, effective_state, resolved_theme};

use super::{
    ArrowDirection, BUTTON_ARMED_PRESS_SCALE, ButtonRole, ButtonSurfaceArgs, apply_button_surface,
};

/// Official macOS 27 circular directional / double-chevron button (`Buttons - Arrow Buttons`,
/// `483:5553`: `r = 1000.0`, `_Control BG/Controls`, exact `Arrow Button/Font Size`).
pub struct MacArrowButton {
    direction: ArrowDirection,
    double_chevron: bool,
    role: ButtonRole,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    label: Option<String>,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacArrowButton {
    pub fn new(direction: ArrowDirection) -> Self {
        Self {
            direction,
            double_chevron: false,
            role: ButtonRole::Default,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            label: None,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
    }

    /// Creates the official Figma `483:5553` circular `chevron.up.chevron.down` (`U+10018F`) arrow button.
    pub fn up_down() -> Self {
        Self::new(ArrowDirection::Down).double_chevron(true)
    }

    /// Switches the glyph to `MacIcon::CHEVRON_UP_DOWN` (`U+10018F`) when `true`.
    pub fn double_chevron(mut self, enabled: bool) -> Self {
        self.double_chevron = enabled;
        self
    }

    pub fn role(mut self, role: ButtonRole) -> Self {
        self.role = role;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(mut self, context: SurfaceContext) -> Self {
        self.context = Some(context);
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

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut rune::Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = ButtonSizeMetrics::for_size(eff_theme.control_size);
        let side = GLOBAL_HEIGHT.for_size(eff_theme.control_size);
        // Official `Arrow Buttons` (`483:5553`, `T3-P0-04`): ALL 5 sizes are pure circles (`r = 1000`).
        let radius = CAPSULE_RADIUS_DIP;
        let a11y_label = self
            .label
            .unwrap_or_else(|| self.direction.default_label(&eff_theme).to_owned());

        let mut root = el()
            .role("button")
            .label(a11y_label)
            .size(side, side)
            .center()
            .radius(radius)
            .continuous_corners()
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(h) = self.help {
            root = root.help(h);
        }

        // Official `Arrow Buttons` (`483:5553`, `T3-P0-04`): Default role binds `_Control BG/Controls`
        // (`0.10 / 0.19 / 0.05` zero-stroke) rather than `_Control BG/Bordered`.
        let (mut styled, fg) = if self.role == ButtonRole::Default {
            let spec = eff_theme.control_bg(
                ControlBgRole::Controls,
                eff_state,
                false,
                self.window_active,
            );
            let mut n = apply_control_bg(
                root,
                ControlBgRole::Controls,
                eff_state,
                false,
                self.window_active,
                &eff_theme,
            );
            let motion = MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion);
            n = n.token_motion(motion);
            if eff_state == ControlState::Rest {
                n = apply_glass_press_energize(n, BUTTON_ARMED_PRESS_SCALE, &eff_theme);
            } else if eff_state == ControlState::Pressed && !eff_theme.reduce_motion {
                n = n.scale(BUTTON_ARMED_PRESS_SCALE);
            }
            (n, spec.fg)
        } else {
            apply_button_surface(
                root,
                ButtonSurfaceArgs {
                    role: self.role,
                    state: eff_state,
                    on: false,
                    window_active: self.window_active,
                    radius,
                    override_scale: None,
                },
                &eff_theme,
            )
        };
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(radius), &eff_theme);
        }

        // Official `Arrow Button/Font Size` (`11 / 13 / 13 / 13 / 13`, `T3-P0-04`).
        let glyph = metrics.arrow_font_size;
        let glyph_icon = if self.double_chevron {
            &MacIcon::CHEVRON_UP_DOWN
        } else {
            self.direction.icon()
        };
        let styled = styled.child(
            icon(glyph_icon, glyph)
                .key("arrow")
                .color(fg)
                .a11y_hidden(),
        );
        self.acts.apply(styled, enabled)
    }
}
