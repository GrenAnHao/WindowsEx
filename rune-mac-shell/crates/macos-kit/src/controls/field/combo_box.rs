//! `MacComboBox`: editable combo box with embedded combo button and GPU caret.

use std::rc::Rc;

use rune::{
    Align, AutoComplete, Color, El, HasPopup, KeyEvent, Side, TextEdit, Tx, col, el, icon, row,
    text, text_input,
};

use crate::icons::MacIcon;
use crate::materials::{apply_elevation_shadow, apply_liquid_glass};
use crate::motion::{MacMotion, SPRING_MENU_OPEN};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::srgb_rgba;
use crate::tokens::glass::{FloatingElevation, GlassTier};
use crate::tokens::sizes::{
    COMBO_BUTTON_WIDTH, COMBO_CHEVRON_FONT_SIZE, ControlSize, FIELDS_INSET_LEFT, GLOBAL_HEIGHT,
    GLOBAL_RADIUS, MENU_CORNER_RADIUS_DIP, MENU_HEIGHT, MENU_ITEM_RADIUS_DIP, MENU_PAD_X_DIP,
    MENU_PAD_Y_DIP,
};
use crate::tokens::typography::{
    MacTypography, normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use crate::controls::{ControlActs, effective_state, hover_overlay_color, resolved_theme};

use super::{
    CaretBlinkState, EditHook, FocusActionChain, KeyActionChain, TxActionChain, attach_edit_hooks,
    build_editor_layer, caret_accent_blue, field_placeholder_color, field_surface, field_text_ink,
    field_text_style, wire_caret_blink_lens,
};
type ComboSelectCb = Rc<dyn Fn(usize, String) -> ControlActs>;

struct ComboMenuArgs<'a> {
    trigger_key: String,
    width: Option<f32>,
    options: Vec<String>,
    current_text: &'a str,
    select_cb: Option<ComboSelectCb>,
    close_cb: Option<Box<dyn FnOnce(El) -> El>>,
    theme: &'a MacTheme,
}

fn combo_divider_color(theme: &MacTheme, enabled: bool) -> Color {
    if !enabled {
        if theme.dark {
            srgb_rgba(255, 255, 255, 0.06)
        } else {
            srgb_rgba(0, 0, 0, 0.06)
        }
    } else if theme.high_contrast {
        if theme.dark {
            srgb_rgba(255, 255, 255, 0.24)
        } else {
            srgb_rgba(0, 0, 0, 0.22)
        }
    } else if theme.dark {
        srgb_rgba(255, 255, 255, 0.10)
    } else {
        srgb_rgba(0, 0, 0, 0.10)
    }
}

fn build_combo_right_compartment(
    h: f32,
    radius: f32,
    open: bool,
    enabled: bool,
    field_focused: bool,
    toggle_acts: TxActionChain,
    theme: &MacTheme,
) -> (El, El, f32) {
    let sz = theme.control_size;
    let palette = theme.palette();
    let btn_w = COMBO_BUTTON_WIDTH.for_size(sz);
    let chev_sz = COMBO_CHEVRON_FONT_SIZE.for_size(sz);
    let inner_h = (h - 2.0).max(8.0);
    let divider = el()
        .key("combo-divider")
        .w(1.0)
        .h(inner_h)
        .fill(combo_divider_color(theme, enabled))
        .a11y_hidden();

    let inner_r = (radius - 1.0).max(0.0);
    let chev_color = if !enabled {
        palette.label_quaternary
    } else if open || field_focused {
        palette.label_primary
    } else {
        palette.label_secondary
    };
    let mut btn = el()
        .key("combo-button")
        .role("button")
        .label(theme.tr("Show options", "显示选项"))
        .size(btn_w, inner_h)
        .mr(1.0)
        .center()
        .corners([0.0, inner_r, inner_r, 0.0])
        .continuous_corners()
        .focusable(false)
        .disabled(!enabled)
        .child(
            icon(&MacIcon::CHEVRON_DOWN, chev_sz)
                .key("combo-chevron")
                .color(chev_color)
                .a11y_hidden(),
        );
    if enabled {
        if open {
            btn = btn.fill(hover_overlay_color(theme));
        } else {
            btn = btn.hover(hover_overlay_color(theme));
        }
        btn = toggle_acts.apply(btn, true);
    }
    (divider, btn, btn_w)
}

fn push_combo_menu(args: ComboMenuArgs<'_>, layer: &mut Vec<El>) {
    let theme = args.theme;
    let palette = theme.palette();
    let sz = theme.control_size;
    let item_h = MENU_HEIGHT.for_size(sz);
    let item_style = MacTypography::control_label(sz, false);
    let item_top_pad =
        single_line_text_optical_top_pad_at_scale(item_h, item_style, theme.safe_dpi_scale());
    let mut list = col()
        .key(format!("{}-menu", args.trigger_key))
        .role("listbox")
        .focus_group()
        .focus_return(args.trigger_key.clone())
        .w(args.width.unwrap_or(220.0))
        .px(MENU_PAD_X_DIP * 0.5)
        .py(MENU_PAD_Y_DIP)
        .gap(2.0)
        .radius(MENU_CORNER_RADIUS_DIP)
        .anchored_fit(args.trigger_key, Side::Bottom, Align::Start, 4.0)
        .transition(rune::Transition::none())
        .transition_motion(
            MacMotion::resolve_anim(SPRING_MENU_OPEN, theme.reduce_motion),
            MacMotion::resolve_anim(SPRING_MENU_OPEN, theme.reduce_motion),
        );
    list = apply_liquid_glass(list, GlassTier::Menu, theme);
    list = apply_elevation_shadow(list, FloatingElevation::Popover, theme.dark);
    if let Some(close) = args.close_cb {
        list = close(list);
    }

    let count = args.options.len();
    for (i, opt) in args.options.into_iter().enumerate() {
        let selected = args.current_text == opt;
        let mut item = row()
            .key(format!("combo-opt-{i}"))
            .role("option")
            .label(opt.clone())
            .focusable(true)
            .focus_selected(selected)
            .position_in_set(i + 1, count)
            .w_full()
            .h(item_h)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(MENU_ITEM_RADIUS_DIP)
            .focus_highlight(theme.accent_color().alpha(0.18))
            .hover(hover_overlay_color(theme))
            .child(
                icon(&MacIcon::CHECKMARK, 11.0)
                    .color(palette.label_primary)
                    .opacity(if selected { 1.0 } else { 0.0 })
                    .a11y_hidden(),
            )
            .child(
                text(opt.clone())
                    .font(item_style)
                    .color(palette.label_primary)
                    .h(item_h)
                    .pt(item_top_pad)
                    .align_y(Align::Start)
                    .truncate()
                    .a11y_hidden(),
            );
        if let Some(cb) = &args.select_cb {
            item = cb(i, opt).apply(item, true);
        }
        list = list.child(item);
    }
    layer.push(list);
}

/// Official macOS 27 editable combo box with embedded `Combo Button`, 3-state smoked Liquid Glass
/// surface, and native GPU `#007AFF` breathing caret.
pub struct MacComboBox {
    edit: TextEdit,
    options: Vec<String>,
    placeholder: String,
    label: Option<String>,
    width: Option<f32>,
    open: bool,
    size: Option<ControlSize>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: String,
    caret_blink: Option<CaretBlinkState>,
    caret_elapsed_secs: Option<f32>,
    hooks: Vec<EditHook>,
    change_acts: TxActionChain,
    selection_acts: TxActionChain,
    submit_acts: TxActionChain,
    focus_acts: FocusActionChain,
    key_acts: KeyActionChain,
    toggle_acts: TxActionChain,
    select_cb: Option<Rc<dyn Fn(usize, String) -> ControlActs>>,
    close_cb: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacComboBox {
    pub fn new<S: AsRef<str>>(key: impl Into<String>, edit: &TextEdit, options: &[S]) -> Self {
        Self {
            edit: edit.clone(),
            options: options.iter().map(|o| o.as_ref().to_owned()).collect(),
            placeholder: String::new(),
            label: None,
            width: Some(220.0),
            open: false,
            size: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: key.into(),
            caret_blink: None,
            caret_elapsed_secs: None,
            hooks: Vec::new(),
            change_acts: TxActionChain::default(),
            selection_acts: TxActionChain::default(),
            submit_acts: TxActionChain::default(),
            focus_acts: FocusActionChain::default(),
            key_acts: KeyActionChain::default(),
            toggle_acts: TxActionChain::default(),
            select_cb: None,
            close_cb: None,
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
        self.width = width.map(|w| w.max(80.0));
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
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

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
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

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.toggle_acts
            .push_press(false, move |s: &mut S, _tx: &mut Tx| f(s));
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle_acts.push_press(false, f);
        self
    }

    pub fn on_select<S: 'static>(
        mut self,
        f: impl Fn(&mut S, usize, &str) + Clone + 'static,
    ) -> Self {
        self.select_cb = Some(Rc::new(move |idx, val| {
            let f = f.clone();
            let mut acts = ControlActs::default();
            acts.press(move |s: &mut S| f(s, idx, &val));
            acts
        }));
        self
    }

    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.close_cb = Some(Box::new(move |e: El| e.modal(true, f)));
        self
    }

    /// Builds the ComboBox trigger element (single outer shell + vertical hairline + right chevron well).
    pub fn build(self, theme: &MacTheme) -> El {
        let mut dummy_layer = Vec::new();
        self.build_with_layer(theme, &mut dummy_layer)
    }

    /// Builds the ComboBox trigger element and pushes its open popup menu into `layer`.
    pub fn build_with_layer(self, theme: &MacTheme, layer: &mut Vec<El>) -> El {
        let eff_theme = resolved_theme(theme, self.size, Some(SurfaceContext::ContentArea));
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let radius = GLOBAL_RADIUS.for_size(sz);
        let inset_l = FIELDS_INSET_LEFT.for_size(sz);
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

        let mut editor = text_input(&self.edit, style)
            .single_line()
            .role("combobox")
            .has_popup(HasPopup::Listbox)
            .auto_complete(AutoComplete::List)
            .expanded(self.open)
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
            .disabled(!enabled);

        editor = attach_edit_hooks(editor, self.hooks, !enabled);
        editor = self.change_acts.apply(editor, enabled);
        editor = self.selection_acts.apply(editor, enabled);
        editor = self.submit_acts.apply(editor, enabled);
        editor = self.focus_acts.apply(editor, enabled);
        editor = self.key_acts.apply(editor, enabled);

        // Unified single-outer-frame ComboBox right trigger compartment:
        // Strictly NO separate inner border or inner focus ring! Separated from the text area by
        // a subtle 1px vertical hairline (`rgba(255,255,255,0.10)` Dark / `rgba(0,0,0,0.10)` Light)
        // with the vector chevron centered on `y_mid = h * 0.5`.
        let (divider, btn, btn_w) = build_combo_right_compartment(
            h,
            radius,
            self.open,
            enabled,
            field_focused,
            self.toggle_acts,
            &eff_theme,
        );

        let trigger_key = self.key.clone();
        let text_to_divider_gap = 4.0_f32;
        let avail_text_w = self
            .width
            .map(|w| (w - inset_l - text_to_divider_gap - 1.0 - btn_w - 1.0).max(16.0));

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
        )
        .pr(text_to_divider_gap);

        let mut box_row = row()
            .key(trigger_key.clone())
            .role("textbox")
            .h(h)
            .pl(inset_l)
            .pr(0.0)
            .gap(0.0)
            .center_y()
            .child(value_row)
            .child(divider)
            .child(btn);

        box_row = match self.width {
            Some(w) => box_row.w(w),
            None => box_row.w_full(),
        };

        let trigger = field_surface(
            box_row,
            radius,
            eff_state,
            false,
            self.edit.focused && enabled,
            &eff_theme,
        );

        if self.open && enabled && !self.options.is_empty() {
            push_combo_menu(
                ComboMenuArgs {
                    trigger_key: self.key,
                    width: self.width,
                    options: self.options,
                    current_text: &self.edit.text,
                    select_cb: self.select_cb,
                    close_cb: self.close_cb,
                    theme: &eff_theme,
                },
                layer,
            );
        }

        trigger
    }
}
