//! `MacIconButton`: square / circular icon-only macOS 27 button.

use rune::{El, Icon, Spring, el, icon};

use crate::materials::apply_focus_ring_state;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::sizes::{ButtonSizeMetrics, ControlSize};

use crate::controls::{ControlActs, effective_state, resolved_theme};

use super::{ButtonRole, ButtonSurfaceArgs, apply_button_surface, icon_button_glyph_size};

/// Square / circular icon-only macOS 27 button.
pub struct MacIconButton {
    icon: &'static Icon,
    role: ButtonRole,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    circular: bool,
    on: bool,
    label: Option<String>,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacIconButton {
    pub fn new(icon: &'static Icon) -> Self {
        Self {
            icon,
            role: ButtonRole::Default,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            circular: false,
            on: false,
            label: None,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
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

    pub fn circular(mut self, circular: bool) -> Self {
        self.circular = circular;
        self
    }

    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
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
        let side = metrics.height;
        let radius = if self.circular {
            1000.0
        } else {
            metrics.radius
        };

        // Locked fixed-size outer box (`side × side DIP`) with two physically isolated siblings:
        // - Sibling 0: interactive Glass / surface disc holding `.key`, `.role`, `.hit()`,
        //   Liquid Glass (`presence = 1.0`), and critically damped `.press_scale(0.97)`.
        // - Sibling 1: topmost unscaled vector icon overlay (NO `.hit()`, NO `.press_scale()`,
        //   fixed DIP glyph size) so the icon is never sampled into Pass 1 backdrop/refraction
        //   and stays permanently in Rune's crisp `resting == true` 1:1 `textureLoad` path.
        let mut frame = el().size(side, side);
        let mut surface = el()
            .role("button")
            .absolute(0.0, 0.0)
            .size(side, side)
            .radius(radius)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius);

        if let Some(k) = self.key {
            frame = frame.key(format!("{k}-frame"));
            surface = surface.key(k);
        }
        if let Some(l) = self.label {
            surface = surface.label(l);
        } else if let Some(h) = &self.help {
            surface = surface.label(h.clone());
        } else {
            surface = surface.label(self.icon.name);
        }
        if let Some(h) = self.help {
            surface = surface.help(h);
        }

        let (mut styled, fg) = apply_button_surface(
            surface,
            ButtonSurfaceArgs {
                role: self.role,
                state: eff_state,
                on: self.on,
                window_active: self.window_active,
                radius,
                override_scale: None,
            },
            &eff_theme,
        );
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(radius), &eff_theme);
        }
        let surface_interactive = self.acts.apply(styled, enabled);

        let glyph = icon_button_glyph_size(eff_theme.control_size, self.icon.view);
        let icon_overlay = el()
            .absolute(0.0, 0.0)
            .size(side, side)
            .center()
            .token_motion(Spring::NONE)
            .a11y_hidden()
            .child(
                icon(self.icon, glyph)
                    .key("icon")
                    .color(fg)
                    .token_motion(Spring::NONE)
                    .a11y_hidden(),
            );

        frame.child(surface_interactive).child(icon_overlay)
    }
}
