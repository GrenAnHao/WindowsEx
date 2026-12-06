//! `MacButton`: standard macOS 27 push button.

use rune::{El, Icon, icon, row, text};

use crate::materials::apply_focus_ring_state;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::sizes::{ButtonSizeMetrics, ControlSize};
use crate::tokens::typography::MacTypography;

use crate::controls::{ControlActs, effective_state, resolved_theme};

use super::{
    ButtonRole, ButtonSurfaceArgs, MacButtonInteractionState, apply_button_surface,
    button_icon_size,
};

/// Standard macOS 27 push button (`MacButton`).
pub struct MacButton {
    label: String,
    role: ButtonRole,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    default_button: bool,
    cancel_button: bool,
    armed_scale: Option<f32>,
    icon: Option<&'static Icon>,
    trailing_icon: Option<&'static Icon>,
    width: Option<f32>,
    fill_width: bool,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacButton {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            role: ButtonRole::Default,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            default_button: false,
            cancel_button: false,
            armed_scale: None,
            icon: None,
            trailing_icon: None,
            width: None,
            fill_width: false,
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

    /// Marks this button as the window/sheet default button (`Return` key equivalent).
    pub fn default_button(mut self, default: bool) -> Self {
        self.default_button = default;
        self
    }

    /// Marks this button as the window/sheet cancel button (`Escape` key equivalent).
    pub fn cancel_button(mut self, cancel: bool) -> Self {
        self.cancel_button = cancel;
        self
    }

    /// Binds an external [`MacButtonInteractionState`] driving `ArmedInside` (`0.97`) /
    /// `ArmedOutside` (`1.0`) press scaling and `90ms` `Return`/`Escape` visual pulses.
    pub fn interaction(mut self, interaction: &MacButtonInteractionState, theme: &MacTheme) -> Self {
        self.state = interaction.effective_visual_state(self.state);
        self.armed_scale = Some(interaction.press_scale(theme.reduce_motion));
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing_icon(mut self, icon: &'static Icon) -> Self {
        self.trailing_icon = Some(icon);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.is_finite().then_some(width.max(0.0));
        self
    }

    pub fn fill_width(mut self, fill: bool) -> Self {
        self.fill_width = fill;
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
        let gap = if eff_theme.control_size == ControlSize::Mini {
            4.0
        } else {
            6.0
        };
        // Official macOS 27 (`_Labels - Preferred 4341:7625`, `T3-P1-06`): ALL buttons—including
        // `Prominent` and `ProminentDestructive`—use SF Pro Medium (`510.0`), never Semibold `600`.
        let style = MacTypography::control_label(eff_theme.control_size, false);

        let mut root = row()
            .role("button")
            .label(self.label.clone())
            .h(metrics.height)
            .px(metrics.padding_x)
            .gap(gap)
            .center()
            .radius(metrics.radius)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(metrics.radius);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(w) = self.width {
            root = root.w(w);
        } else if self.fill_width {
            root = root.w_full();
        }
        if let Some(h) = self.help {
            root = root.help(h);
        } else if self.cancel_button {
            root = root.shortcut_hint("Esc");
        }
        if self.default_button && enabled {
            root = root.default_button();
        }

        let (mut styled, fg) = apply_button_surface(
            root,
            ButtonSurfaceArgs {
                role: self.role,
                state: eff_state,
                on: false,
                window_active: self.window_active,
                radius: metrics.radius,
                override_scale: self.armed_scale,
            },
            &eff_theme,
        );
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(metrics.radius), &eff_theme);
        }

        let ic_size = button_icon_size(eff_theme.control_size);
        if let Some(ic) = self.icon {
            styled = styled.child(icon(ic, ic_size).key("icon").color(fg).a11y_hidden());
        }
        if !self.label.is_empty() {
            styled = styled.child(
                text(self.label)
                    .key("label")
                    .font(style)
                    .color(fg)
                    .truncate()
                    .a11y_hidden(),
            );
        }
        if let Some(ic) = self.trailing_icon {
            styled = styled.child(
                icon(ic, ic_size)
                    .key("trailing-icon")
                    .color(fg)
                    .a11y_hidden(),
            );
        }

        self.acts.apply(styled, enabled)
    }
}
