//! `MacToggleButton`: macOS 27 `Off / On` Toggle Button (`_Control BG/Bordered - Toggle`).

use rune::{El, Icon, icon, row, text};

use crate::materials::{apply_control_bg, apply_focus_ring_state};
use crate::motion::{MacMotion, SPRING_CONTROL, apply_glass_press_energize};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::ControlBgRole;
use crate::tokens::sizes::{ButtonSizeMetrics, ControlSize};
use crate::tokens::typography::MacTypography;

use crate::controls::{ControlActs, effective_state, resolved_theme};

use super::{BUTTON_ARMED_PRESS_SCALE, button_icon_size};

/// macOS 27 `Off / On` Toggle Button (`_Control BG/Bordered - Toggle`).
pub struct MacToggleButton {
    label: String,
    on: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    icon: Option<&'static Icon>,
    width: Option<f32>,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacToggleButton {
    pub fn new(label: impl Into<String>, on: bool) -> Self {
        Self {
            label: label.into(),
            on,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            icon: None,
            width: None,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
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

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.is_finite().then_some(width.max(0.0));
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

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut rune::Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = ButtonSizeMetrics::for_size(eff_theme.control_size);
        let spec = eff_theme.control_bg(ControlBgRole::Toggle, eff_state, self.on, self.window_active);
        let motion = MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion);
        let gap = if eff_theme.control_size == ControlSize::Mini {
            4.0
        } else {
            6.0
        };

        let mut root = row()
            .role("button")
            .label(self.label.clone())
            .checked(self.on)
            .h(metrics.height)
            .px(metrics.padding_x)
            .gap(gap)
            .center()
            .radius(metrics.radius)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(metrics.radius)
            .token_motion(motion);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(w) = self.width {
            root = root.w(w);
        }
        if let Some(h) = self.help {
            root = root.help(h);
        }

        let mut styled = apply_control_bg(
            root,
            ControlBgRole::Toggle,
            eff_state,
            self.on,
            self.window_active,
            &eff_theme,
        );
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(metrics.radius), &eff_theme);
            styled = apply_glass_press_energize(styled, BUTTON_ARMED_PRESS_SCALE, &eff_theme);
        } else if eff_state == ControlState::Pressed && !eff_theme.reduce_motion {
            styled = styled.scale(BUTTON_ARMED_PRESS_SCALE);
        }

        let ic_size = button_icon_size(eff_theme.control_size);
        if let Some(ic) = self.icon {
            styled = styled.child(icon(ic, ic_size).key("icon").color(spec.fg).a11y_hidden());
        }
        if !self.label.is_empty() {
            // Official `_Labels - Toggle` (`4341:7322`): SF Pro Medium (`510.0`) across Off & On.
            let style = MacTypography::control_label(eff_theme.control_size, false);
            styled = styled.child(
                text(self.label)
                    .key("label")
                    .font(style)
                    .color(spec.fg)
                    .truncate()
                    .a11y_hidden(),
            );
        }

        self.acts.apply(styled, enabled)
    }
}
