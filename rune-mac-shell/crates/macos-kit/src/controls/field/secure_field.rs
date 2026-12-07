//! `MacSecureField`: masked password field with reveal toggle and GPU caret.

use std::rc::Rc;

use rune::{Align, Color, El, KeyEvent, TextEdit, Tx, el, icon, row, text_input};

use crate::icons::MacIcon;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, FIELDS_INSET_LEFT, FIELDS_INSET_RIGHT, GLOBAL_HEIGHT,
    GLOBAL_RADIUS,
};
use crate::tokens::typography::{
    normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use crate::controls::{ControlActs, effective_state, resolved_theme};

use super::{
    CaretBlinkState, EditHook, FocusActionChain, KeyActionChain, TxActionChain, attach_edit_hooks,
    build_editor_layer, caret_accent_blue, field_placeholder_color, field_surface, field_text_ink,
    field_text_style, wire_caret_blink_lens,
};
/// Official macOS 27 secure password field with masked bullets, reveal toggle, 3-state smoked
/// Liquid Glass backing, and native GPU `#007AFF` breathing caret.
pub struct MacSecureField {
    edit: TextEdit,
    placeholder: String,
    label: Option<String>,
    width: Option<f32>,
    revealed: bool,
    reveal_toggle: bool,
    invalid: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    reveal_acts: ControlActs,
}

impl MacSecureField {
    pub fn new(edit: &TextEdit) -> Self {
        let mut secure_edit = edit.clone();
        secure_edit.set_secure(true);
        Self {
            edit: secure_edit,
            placeholder: String::new(),
            label: None,
            width: Some(220.0),
            revealed: edit.is_revealed(),
            reveal_toggle: true,
            invalid: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            reveal_acts: ControlActs::default(),
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(60.0));
        self
    }

    pub fn revealed(mut self, revealed: bool) -> Self {
        self.revealed = revealed;
        self.edit.set_revealed(revealed);
        self
    }

    pub fn reveal_toggle(mut self, show: bool) -> Self {
        self.reveal_toggle = show;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    pub fn context(self, _context: SurfaceContext) -> Self {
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Binds a [`CaretBlinkState`] driving `500 ms` solid hold and `1000 ms` cosine breathing.
    pub fn caret_blink(mut self, blink: &CaretBlinkState) -> Self {
        self.caret_blink = Some(*blink);
        self
    }

    /// Overrides the caret elapsed time `dt` (seconds) deterministically for unit tests & `--snap`.
    pub fn caret_elapsed_secs(mut self, dt_secs: f32) -> Self {
        self.caret_elapsed_secs = Some(dt_secs);
        self
    }

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on edit, caret move, key, or focus gain.
    pub fn on_caret_blink<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut CaretBlinkState + 'static,
    ) -> Self {
        wire_caret_blink_lens(
            Rc::new(lens),
            &mut self.change_acts,
            &mut self.selection_acts,
            &mut self.key_acts,
            &mut self.focus_acts,
            None,
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(lens)));
        self
    }

    pub fn on_change<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.change_acts.push_input_change(f);
        self
    }

    pub fn on_submit<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.submit_acts.push_submit(f);
        self
    }

    pub fn on_blur<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(move |s: &mut S, focused: bool, tx: &mut Tx| {
            if !focused {
                f(s, tx);
            }
        });
        self
    }

    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
        self
    }

    pub fn on_key<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.key_acts.push_handler(f);
        self
    }

    pub fn on_toggle_reveal<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.reveal_acts.press(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, Some(SurfaceContext::ContentArea));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let radius = GLOBAL_RADIUS.for_size(sz);
        let inset_l = FIELDS_INSET_LEFT.for_size(sz);
        let inset_r = FIELDS_INSET_RIGHT.for_size(sz);
        let style = field_text_style(sz);
        let optical_top_pad =
            single_line_text_optical_top_pad_at_scale(h, style, eff_theme.safe_dpi_scale());
        let placeholder_text = normalize_placeholder_ellipsis(&self.placeholder);
        let ink = field_text_ink(&eff_theme, enabled);
        let placeholder_ink = field_placeholder_color(&eff_theme, enabled);
        let sel_bg = caret_accent_blue(0.30);

        let field_focused = enabled && (eff_state == ControlState::Focus || self.edit.focused);
        let has_range_selection = self.edit.anchor != self.edit.focus && !self.edit.is_composing();
        let show_caret = field_focused && !has_range_selection;

        let a11y_name = self
            .label
            .clone()
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| eff_theme.tr("Password", "密码").to_owned());

        let mut editor = text_input(&self.edit, style)
            .single_line()
            .secure()
            .revealed(self.revealed)
            .key("input")
            .label(a11y_name)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .pt(optical_top_pad)
            .align_y(Align::Start)
            .color(ink)
            .placeholder(placeholder_text, placeholder_ink)
            .placeholder_font(style)
            .caret(Color::TRANSPARENT, sel_bg)
            .invalid(self.invalid)
            .disabled(!enabled);

        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        let rev_w = if self.reveal_toggle {
            (h - 6.0).clamp(12.0, 18.0) + 6.0
        } else {
            0.0
        };
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - inset_r - rev_w).max(16.0));

        let value_row = build_editor_layer(
            editor,
            &self.edit,
            style,
            h,
            avail_text_w,
            show_caret,
            &eff_theme,
            self.caret_blink,
            self.caret_elapsed_secs,
        );

        let mut box_row = row()
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(inset_r)
            .gap(6.0)
            .center_y()
            .child(value_row);

        if let Some(k) = self.key {
            box_row = box_row.key(k);
        }
        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        if self.reveal_toggle {
            let ic = if self.revealed {
                &MacIcon::EYE_SLASH
            } else {
                &MacIcon::EYE
            };
            let btn_sz = (h - 6.0).clamp(12.0, 18.0);
            let mut rev = el()
                .key("reveal")
                .role("button")
                .label(if self.revealed {
                    eff_theme.tr("Hide password", "隐藏密码")
                } else {
                    eff_theme.tr("Show password", "显示密码")
                })
                .size(btn_sz, btn_sz)
                .center()
                .radius(CAPSULE_RADIUS_DIP)
                .focusable(false)
                .disabled(!enabled)
                .child(
                    icon(ic, btn_sz)
                        .color(if enabled {
                            palette.label_secondary
                        } else {
                            palette.label_quaternary
                        })
                        .a11y_hidden(),
                );
            if enabled {
                rev = self.reveal_acts.apply(rev, true);
            }
            box_row = box_row.child(rev);
        }

        field_surface(
            box_row,
            radius,
            eff_state,
            self.invalid,
            self.edit.focused && enabled,
            &eff_theme,
        )
    }
}
