use rune::{El, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::{apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::FigmaBlendMode;
use crate::tokens::sizes::{
    CHECKBOX_CHECKMARK_HEIGHT, CHECKBOX_CHECKMARK_WIDTH, CHECKBOX_RADIUS, CHECKBOX_WIDTH,
    ControlSize, RADIO_DASH_HEIGHT, RADIO_DASH_WIDTH, RADIO_SPACING,
};
use crate::tokens::typography::MacTypography;

use super::super::{ControlActs, effective_state, resolved_theme};
use super::shared::{
    CHECKMARK_VIEWBOX_FILL_RATIO, CheckState, TOGGLE_ARMED_PRESS_SCALE, resolve_toggle_box_style,
};

/// Official macOS 27 tri-state checkbox (`Unchecked / Checked / Mixed`).
pub struct MacCheckbox {
    check: CheckState,
    label: Option<String>,
    hide_label: bool,
    description: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacCheckbox {
    pub fn new(check: CheckState) -> Self {
        Self {
            check,
            label: None,
            hide_label: false,
            description: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            acts: ControlActs::default(),
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    /// Official icon box size so `MacIcon::CHECKMARK`'s filled bezier renders at exact
    /// `CHECKBOX_CHECKMARK_WIDTH × CHECKBOX_CHECKMARK_HEIGHT` (`7.78×7.55`..`11.72×11.30`).
    #[inline]
    pub fn checkmark_icon_size(size: ControlSize) -> f32 {
        let box_side = CHECKBOX_WIDTH.for_size(size);
        let check_w = CHECKBOX_CHECKMARK_WIDTH.for_size(size);
        let check_h = CHECKBOX_CHECKMARK_HEIGHT.for_size(size);
        let target = check_w.max(check_h);
        (target / CHECKMARK_VIEWBOX_FILL_RATIO).min(box_side * 0.94)
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let box_side = CHECKBOX_WIDTH.for_size(sz);
        let radius = CHECKBOX_RADIUS.for_size(sz);
        let label_gap = RADIO_SPACING.for_size(sz);
        let dash_w = RADIO_DASH_WIDTH.for_size(sz);
        let dash_h = RADIO_DASH_HEIGHT.for_size(sz);
        let on = self.check.is_on();
        let style = resolve_toggle_box_style(&eff_theme, eff_state, on, self.window_active, false);

        let glyph = match self.check {
            CheckState::Checked => icon(&MacIcon::CHECKMARK, Self::checkmark_icon_size(sz))
                .key("mark")
                .color(style.glyph_color)
                .a11y_hidden(),
            CheckState::Mixed => el()
                .key("mark")
                .size(dash_w, dash_h)
                .radius(dash_h * 0.5)
                .fill(style.glyph_color)
                .a11y_hidden(),
            CheckState::Unchecked => el().key("mark").opacity(0.0).a11y_hidden(),
        };

        let mut box_el = el()
            .key("control")
            .size(box_side, box_side)
            .center()
            .radius(radius)
            .continuous_corners()
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion))
            .focus_ring_radius(radius);

        if style.use_over_glass_blend {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            box_el = apply_vibrant_blend(box_el, &eff_theme, style.fill, blend);
        } else {
            box_el = box_el.fill(style.fill);
        }
        if style.border.a > 0.0 {
            box_el = box_el.border(eff_theme.hairline_dip(), style.border);
        }
        if eff_state == ControlState::Rest && enabled {
            box_el = box_el
                .hover(style.hover_overlay)
                .press(style.press_overlay);
            let (down, up) = MacMotion::press_pair(eff_theme.reduce_motion);
            box_el = box_el.press_motion(down, up);
            if !eff_theme.reduce_motion {
                box_el = box_el.press_scale(TOGGLE_ARMED_PRESS_SCALE);
            }
        }
        box_el = apply_focus_ring_state(
            box_el,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        )
        .child(glyph);

        let mut root = row()
            .role("checkbox")
            .gap(label_gap)
            .center_y()
            .focusable(enabled)
            .disabled(!enabled)
            .child(box_el);

        root = match self.check {
            CheckState::Unchecked => root.checked(false),
            CheckState::Checked => root.checked(true),
            CheckState::Mixed => root.checked_mixed(),
        };

        if let Some(k) = self.key {
            root = root.key(k);
        }

        if let Some(l) = self.label {
            root = root.label(l.clone());
            if !self.hide_label || self.description.is_some() {
                let mut text_col = col().key("content").gap(2.0).shrink().a11y_hidden();
                if !self.hide_label {
                    let font = MacTypography::control_label(sz, false);
                    let fg = if enabled {
                        palette.label_primary
                    } else {
                        palette.label_tertiary
                    };
                    text_col = text_col.child(text(l).key("label").font(font).color(fg));
                }
                if let Some(d) = &self.description {
                    let desc_font = MacTypography::style(
                        crate::tokens::typography::MacTextRole::Subheadline,
                        false,
                    );
                    text_col = text_col.child(
                        text(d.clone())
                            .key("description")
                            .font(desc_font)
                            .color(palette.label_secondary)
                            .wrap(),
                    );
                }
                root = root.child(text_col);
            }
        }
        if let Some(d) = self.description {
            root = root.description(d);
        }

        self.acts.apply(root, enabled)
    }
}
