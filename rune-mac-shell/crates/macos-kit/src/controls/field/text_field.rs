//! `MacTextField`: single-line text field with smoked liquid glass surface and GPU caret.

use std::rc::Rc;

use rune::{Align, Color, El, Icon, KeyEvent, TextEdit, Tx, col, el, icon, row, text, text_input};

use crate::icons::MacIcon;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, FIELDS_INSET_LEFT, FIELDS_INSET_RIGHT,
    FIELDS_SEARCH_GLYPH_FONT_SIZE, FIELDS_SEARCH_GLYPH_LEADING, GLOBAL_HEIGHT, GLOBAL_RADIUS,
};
use crate::tokens::typography::{
    MacTypography, normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use crate::controls::{effective_state, resolved_theme};

use super::{
    CaretBlinkState, EditHook, EditLens, FocusActionChain, KeyActionChain, TxActionChain,
    attach_edit_hooks, build_editor_layer, caret_accent_blue, field_placeholder_color,
    field_surface, field_text_ink, field_text_style, wire_caret_blink_lens,
};
fn build_text_clear_button(
    h: f32,
    enabled: bool,
    clear_acts: TxActionChain,
    theme: &MacTheme,
) -> El {
    let sz = theme.control_size;
    let palette = theme.palette();
    let slot_w = (h - 8.0).clamp(12.0, 16.0);
    let slot_h = FIELDS_SEARCH_GLYPH_LEADING.for_size(sz).min(h);
    let glyph_sz = (FIELDS_SEARCH_GLYPH_LEADING.for_size(sz) + 1.0).min(h - 2.0);
    let clr = el()
        .key("clear")
        .role("button")
        .label(theme.tr("Clear", "清除"))
        .size(slot_w, slot_h)
        .center()
        .radius(CAPSULE_RADIUS_DIP)
        .focusable(false)
        .disabled(!enabled)
        .child(
            icon(&MacIcon::XMARK_CIRCLE_FILL, glyph_sz)
                .color(if enabled {
                    palette.label_secondary
                } else {
                    palette.label_quaternary
                })
                .a11y_hidden(),
        );
    if enabled && !clear_acts.is_empty() {
        clear_acts.apply(clr, true)
    } else {
        clr
    }
}

fn wrap_text_field_label(
    styled: El,
    key: Option<String>,
    label: String,
    enabled: bool,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    col()
        .key(format!("{}-wrap", key.unwrap_or_else(|| "field".into())))
        .gap(4.0)
        .items_start()
        .child(
            text(label)
                .key("label")
                .font(MacTypography::control_label(theme.control_size, false))
                .color(if enabled {
                    palette.label_primary
                } else {
                    palette.label_tertiary
                })
                .a11y_hidden(),
        )
        .child(styled)
}

/// Official macOS 27 single-line text field with 3-state smoked Liquid Glass surface & native GPU
/// `#007AFF` breathing caret.
pub struct MacTextField {
    edit: TextEdit,
    placeholder: String,
    label: Option<String>,
    show_label: bool,
    description: Option<String>,
    width: Option<f32>,
    leading_icon: Option<&'static Icon>,
    trailing: Option<El>,
    clear_button: bool,
    always_show_clear: bool,
    invalid: bool,
    read_only: bool,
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
    clear_acts: TxActionChain,
}

impl MacTextField {
    pub fn new(edit: &TextEdit) -> Self {
        Self {
            edit: edit.clone(),
            placeholder: String::new(),
            label: None,
            show_label: false,
            description: None,
            width: Some(220.0),
            leading_icon: None,
            trailing: None,
            clear_button: false,
            always_show_clear: false,
            invalid: false,
            read_only: false,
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
            clear_acts: TxActionChain::default(),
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

    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(60.0));
        self
    }

    pub fn leading_icon(mut self, icon: &'static Icon) -> Self {
        self.leading_icon = Some(icon);
        self
    }

    pub fn trailing(mut self, trailing: El) -> Self {
        self.trailing = Some(trailing);
        self
    }

    pub fn clear_button(mut self, show: bool) -> Self {
        self.clear_button = show;
        self
    }

    pub fn always_show_clear(mut self, always: bool) -> Self {
        self.always_show_clear = always;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = Some(size);
        self
    }

    /// Preserved for builder ergonomics; inputs follow the unified 3-state smoked Liquid Glass contract.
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

    /// Auto-updates a [`CaretBlinkState`] (`last_edit_ts`) on every key input, delete, arrow move,
    /// click focus, or clear action.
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
            Some(&mut self.clear_acts),
        );
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        lens: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        let lens: EditLens<S> = Rc::new(lens);
        let lens_edit = Rc::clone(&lens);
        self.hooks
            .push(Box::new(move |e: El| e.on_edit(move |s: &mut S| lens_edit(s))));
        self.clear_acts.push_press(true, move |s: &mut S, tx: &mut Tx| {
            let ed = lens(s);
            ed.clear();
            ed.focused = true;
            tx.instant();
        });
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

    /// Fires whenever this field gains (`true`) or loses (`false`) focus, enabling synchronization
    /// with a window-wide [`crate::FocusManager`].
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

    pub fn on_clear<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.clear_acts.push_press(false, f);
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
            .unwrap_or_else(|| placeholder_text.clone());

        // Silence Rune's sharp 1.5pt non-breathing caret so our independent 2.0 DIP rounded-cap
        // `#007AFF` breathing GPU caret renders cleanly without double carets.
        // Full-height `h` + optical `pt` + `Align::Start` aligns BOTH live text and placeholder
        // identically onto `y_mid = h * 0.5` with zero baseline drift.
        let mut editor = text_input(&self.edit, style)
            .single_line()
            .key("input")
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
            .read_only(self.read_only)
            .invalid(self.invalid)
            .disabled(!enabled);

        if !a11y_name.is_empty() {
            editor = editor.label(a11y_name);
        }
        if let Some(d) = &self.description {
            editor = editor.description(d.clone());
        }
        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        let show_clear =
            self.clear_button && (self.always_show_clear || !self.edit.text.is_empty());
        let clear_slot_w = if show_clear {
            (h - 8.0).clamp(12.0, 16.0) + 6.0
        } else {
            0.0
        };
        let leading_w = self.leading_icon.map_or(0.0, |_| {
            FIELDS_SEARCH_GLYPH_FONT_SIZE.for_size(sz).min(h - 4.0) + 5.0
        });
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - inset_r - leading_w - clear_slot_w).max(16.0));

        let editor_layer = build_editor_layer(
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

        let mut content = row()
            .key("value")
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .h(h)
            .gap(5.0)
            .center_y();

        if let Some(ic) = self.leading_icon {
            let ic_sz = FIELDS_SEARCH_GLYPH_FONT_SIZE.for_size(sz).min(h - 4.0);
            content = content.child(
                icon(ic, ic_sz)
                    .key("leading")
                    .color(if enabled {
                        palette.label_secondary
                    } else {
                        palette.label_tertiary
                    })
                    .a11y_hidden(),
            );
        }
        content = content.child(editor_layer);

        let mut box_row = row()
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(inset_r)
            .gap(6.0)
            .center_y()
            .child(content);

        if let Some(k) = &self.key {
            box_row = box_row.key(k.clone());
        }
        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        if let Some(tr) = self.trailing {
            box_row = box_row.child(tr);
        }

        if show_clear {
            box_row = box_row.child(build_text_clear_button(
                h,
                enabled,
                self.clear_acts,
                &eff_theme,
            ));
        }

        let styled = field_surface(
            box_row,
            radius,
            eff_state,
            self.invalid,
            self.edit.focused && enabled,
            &eff_theme,
        );

        if self.show_label
            && let Some(l) = self.label
        {
            wrap_text_field_label(styled, self.key, l, enabled, &eff_theme)
        } else {
            styled
        }
    }
}
