use std::rc::Rc;

use rune::{El, Key, KeyEvent, Orientation, Tx, col, el, row, text};

use crate::materials::{apply_focus_ring_state, apply_vibrant_blend};
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::FigmaBlendMode;
use crate::tokens::sizes::{
    ControlSize, RADIO_DASH_HEIGHT, RADIO_DASH_WIDTH, RADIO_DOT_WIDTH, RADIO_SPACING,
    RADIO_WIDTH,
};
use crate::tokens::typography::MacTypography;

use super::super::{ControlActs, effective_state, resolved_theme};
use super::shared::{
    CheckState, RADIO_GROUP_HORIZONTAL_GAP, RADIO_GROUP_VERTICAL_GAP, TOGGLE_ARMED_PRESS_SCALE,
    resolve_toggle_box_style,
};

/// Official macOS 27 circular radio button supporting `Unchecked / Checked / Mixed` tri-state
/// (`Toggles - Radio Buttons 121:12141`).
pub struct MacRadio {
    label: String,
    check: CheckState,
    description: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    acts: ControlActs,
}

impl MacRadio {
    /// Creates a binary radio button (`selected == true` -> `CheckState::Checked`).
    pub fn new(label: impl Into<String>, selected: bool) -> Self {
        Self::with_state(label, CheckState::from(selected))
    }

    /// Creates a tri-state radio button (`Unchecked`, `Checked`, or `Mixed` dash).
    pub fn with_state(label: impl Into<String>, check: CheckState) -> Self {
        Self {
            label: label.into(),
            check,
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

    /// Overrides the tri-state selection (`Unchecked / Checked / Mixed`).
    pub fn check_state(mut self, check: CheckState) -> Self {
        self.check = check;
        self
    }

    /// Convenience toggle for `CheckState::Mixed` horizontal dash state.
    pub fn mixed(mut self, mixed: bool) -> Self {
        if mixed {
            self.check = CheckState::Mixed;
        }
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

    pub fn on_select<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_select_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let outer = RADIO_WIDTH.for_size(sz);
        let dot_side = RADIO_DOT_WIDTH.for_size(sz);
        let dash_w = RADIO_DASH_WIDTH.for_size(sz);
        let dash_h = RADIO_DASH_HEIGHT.for_size(sz);
        let label_gap = RADIO_SPACING.for_size(sz);
        let radius = outer * 0.5;
        let on = self.check.is_on();
        let style = resolve_toggle_box_style(&eff_theme, eff_state, on, self.window_active, true);

        let mut circle = el()
            .key("control")
            .size(outer, outer)
            .center()
            .radius(radius)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion))
            .focus_ring_radius(radius);

        if style.use_over_glass_blend {
            let blend = if eff_theme.dark {
                FigmaBlendMode::LinearDodge
            } else {
                FigmaBlendMode::LinearBurn
            };
            circle = apply_vibrant_blend(circle, &eff_theme, style.fill, blend);
        } else {
            circle = circle.fill(style.fill);
        }
        if style.border.a > 0.0 {
            circle = circle.border(eff_theme.hairline_dip(), style.border);
        }
        if eff_state == ControlState::Rest && enabled {
            circle = circle
                .hover(style.hover_overlay)
                .press(style.press_overlay);
            let (down, up) = MacMotion::press_pair(eff_theme.reduce_motion);
            circle = circle.press_motion(down, up);
            if !eff_theme.reduce_motion {
                circle = circle.press_scale(TOGGLE_ARMED_PRESS_SCALE);
            }
        }
        circle = apply_focus_ring_state(
            circle,
            eff_state == ControlState::Focus,
            Some(radius),
            &eff_theme,
        );

        // Official `Dot (4348:8545)` has ZERO shadow (`effects: []`); `Mixed` renders rounded dash.
        match self.check {
            CheckState::Checked => {
                let dot = el()
                    .key("dot")
                    .size(dot_side, dot_side)
                    .radius(dot_side * 0.5)
                    .fill(style.glyph_color)
                    .a11y_hidden();
                circle = circle.child(dot);
            }
            CheckState::Mixed => {
                let dash = el()
                    .key("dash")
                    .size(dash_w, dash_h)
                    .radius(dash_h * 0.5)
                    .fill(style.glyph_color)
                    .a11y_hidden();
                circle = circle.child(dash);
            }
            CheckState::Unchecked => {}
        }

        let label_style = MacTypography::control_label(sz, false);
        let label_fg = if enabled {
            palette.label_primary
        } else {
            palette.label_tertiary
        };
        let mut words = col()
            .key("content")
            .gap(2.0)
            .shrink()
            .a11y_hidden()
            .child(
                text(self.label.clone())
                    .key("label")
                    .font(label_style)
                    .color(label_fg),
            );
        if let Some(d) = &self.description {
            let desc_style = MacTypography::style(
                crate::tokens::typography::MacTextRole::Subheadline,
                false,
            );
            words = words.child(
                text(d.clone())
                    .key("description")
                    .font(desc_style)
                    .color(palette.label_secondary)
                    .wrap(),
            );
        }

        let mut root = row()
            .role("radio")
            .label(self.label)
            .gap(label_gap)
            .center_y()
            .focusable(enabled)
            .focus_selected(self.check == CheckState::Checked)
            .disabled(!enabled)
            .child(circle)
            .child(words);

        root = match self.check {
            CheckState::Unchecked => root.checked(false),
            CheckState::Checked => root.checked(true),
            CheckState::Mixed => root.checked_mixed(),
        };

        if let Some(d) = self.description {
            root = root.description(d);
        }
        if let Some(k) = self.key {
            root = root.key(k);
        }

        self.acts.apply(root, enabled)
    }
}

type BindRadioGroupKeysFn = Box<dyn FnOnce(El, usize, Option<usize>) -> El>;

/// Group of mutually exclusive [`MacRadio`] options with single-Tab-stop roving focus,
/// keyboard arrow selection wrap-around (`interactions.md` §1.2), and dedicated row/column gaps.
pub struct MacRadioGroup {
    options: Vec<String>,
    selected: Option<usize>,
    label: Option<String>,
    orientation: Orientation,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
    on_select: Option<Rc<dyn Fn(usize) -> ControlActs>>,
    bind_keys: Option<BindRadioGroupKeysFn>,
}

impl MacRadioGroup {
    pub fn new<S: AsRef<str>>(options: &[S], selected: Option<usize>) -> Self {
        Self {
            options: options.iter().map(|s| s.as_ref().to_owned()).collect(),
            selected,
            label: None,
            orientation: Orientation::Vertical,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
            on_select: None,
            bind_keys: None,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn orientation(mut self, orientation: Orientation) -> Self {
        self.orientation = orientation;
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

    pub fn on_select<S: 'static>(self, f: impl Fn(&mut S, usize) + Clone + 'static) -> Self {
        self.on_select_tx(move |s: &mut S, idx, _| f(s, idx))
    }

    pub fn on_select_tx<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
    ) -> Self {
        let f_item = f.clone();
        self.on_select = Some(Rc::new(move |idx| {
            let f_cb = f_item.clone();
            let mut acts = ControlActs::default();
            acts.press_tx(move |s: &mut S, tx: &mut Tx| f_cb(s, idx, tx));
            acts
        }));
        self.bind_keys = Some(Box::new(move |el_in: El, count: usize, selected: Option<usize>| {
            if count == 0 {
                return el_in;
            }
            let f_key = f.clone();
            el_in.on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                let step = match ev.key {
                    Key::Down | Key::Right => 1isize,
                    Key::Up | Key::Left => -1isize,
                    _ => return false,
                };
                let cur = selected.unwrap_or(0).min(count - 1) as isize;
                let next = (cur + step).rem_euclid(count as isize) as usize;
                f_key(s, next, tx);
                tx.focus(format!("radio-{next}"), true);
                true
            })
        }));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let mut items = match self.orientation {
            Orientation::Vertical => col()
                .gap(RADIO_GROUP_VERTICAL_GAP.for_size(sz))
                .items_start(),
            Orientation::Horizontal => row()
                .gap(RADIO_GROUP_HORIZONTAL_GAP.for_size(sz))
                .center_y(),
        };

        let n = self.options.len();
        for (i, opt) in self.options.into_iter().enumerate() {
            let is_sel = self.selected == Some(i);
            let mut radio = MacRadio::new(opt, is_sel)
                .key(format!("radio-{i}"))
                .size(sz)
                .context(eff_theme.context)
                .state(eff_state)
                .disabled(!enabled)
                .window_active(self.window_active);
            if let Some(cb) = &self.on_select {
                radio.acts = cb(i);
            }
            items = items.child(radio.build(&eff_theme).position_in_set(i + 1, n));
        }

        let mut root = col()
            .role("radiogroup")
            .orientation(self.orientation)
            .focus_group()
            .gap(6.0)
            .items_start()
            .disabled(!enabled);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(l) = self.label {
            let style = MacTypography::control_label(sz, true);
            root = root.label(l.clone()).child(
                text(l)
                    .key("group-label")
                    .font(style)
                    .color(palette.label_secondary)
                    .a11y_hidden(),
            );
        }

        root = root.child(items);
        if enabled && let Some(bind) = self.bind_keys {
            root = bind(root, n, self.selected);
        }
        root
    }
}
