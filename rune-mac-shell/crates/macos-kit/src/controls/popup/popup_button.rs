//! `MacPopUpButton`: macOS 27 Pop-Up selection button with baseline-aligned dropdown menu.

use std::rc::Rc;

use rune::{Align, El, HasPopup, Icon, TextStyle, Tx, el, icon, row, text};

use crate::icons::MacIcon;
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::ControlBgRole;
use crate::tokens::sizes::{
    BUTTON_RADIUS, CAPSULE_RADIUS_DIP, ControlSize, GLOBAL_HEIGHT, MENU_HEIGHT,
    MENU_ITEM_RADIUS_DIP, MENU_PAD_Y_DIP, POPUP_CHEVRON_FONT_SIZE, POPUP_INSET_LEFT,
};
use crate::tokens::typography::{
    MacTypography, normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use crate::controls::{
    ControlActs, effective_state, hover_overlay_color, resolved_theme, slice_at,
};

use super::{
    MENU_CONCENTRIC_ROW_PAD_X_DIP, POPUP_ICONLESS_CIRCLE_RADIUS_DIP, POPUP_MENU_ANCHOR_GAP_DIP,
    PopupCloseCb, PopupFocusChain, PopupSelectCb, PopupToggleChain, build_popup_menu_shell,
    style_popup_trigger_surface,
};

struct PopUpMenuArgs<'a> {
    key: String,
    options: Vec<String>,
    selected: Option<usize>,
    baseline_align: bool,
    width: Option<f32>,
    label_style: TextStyle,
    select_cb: Option<PopupSelectCb>,
    close_cb: Option<PopupCloseCb>,
    theme: &'a MacTheme,
}

fn push_popup_menu(args: PopUpMenuArgs<'_>, h: f32, layer: &mut Vec<El>) {
    let theme = args.theme;
    let palette = theme.palette();
    let sz = theme.control_size;
    let item_h = MENU_HEIGHT.for_size(sz);
    let item_top_pad = single_line_text_optical_top_pad_at_scale(
        item_h,
        args.label_style,
        theme.safe_dpi_scale(),
    );
    let sel_idx = args
        .selected
        .unwrap_or(0)
        .min(args.options.len().saturating_sub(1));
    // Align the checked menu item 1:1 directly over the underlying Pop-Up button text
    // (`NSPopUpButton` baseline alignment: negative gap lifts menu up so checked row sits on button).
    let anchor_gap = if args.baseline_align {
        -(h + MENU_PAD_Y_DIP + sel_idx as f32 * item_h + (item_h - h) * 0.5)
    } else {
        POPUP_MENU_ANCHOR_GAP_DIP
    };
    let min_menu_w = args.width.unwrap_or(140.0).max(140.0);
    let mut menu = build_popup_menu_shell(
        args.key,
        "listbox",
        min_menu_w,
        anchor_gap,
        args.close_cb,
        theme,
    );

    let count = args.options.len();
    for (i, opt) in args.options.into_iter().enumerate() {
        let is_sel = args.selected == Some(i);
        let mut item = row()
            .key(format!("popup-opt-{i}"))
            .role("option")
            .label(opt.clone())
            .focusable(true)
            .focus_selected(is_sel)
            .position_in_set(i + 1, count)
            .w_full()
            .h(item_h)
            .px(MENU_CONCENTRIC_ROW_PAD_X_DIP)
            .gap(6.0)
            .center_y()
            .radius(MENU_ITEM_RADIUS_DIP)
            .continuous_corners()
            .focus_highlight(theme.accent_color().alpha(0.18))
            .hover(hover_overlay_color(theme))
            .child(
                el().size(12.0, 12.0)
                    .center()
                    .child(
                        icon(&MacIcon::CHECKMARK, 10.0)
                            .color(palette.label_primary)
                            .opacity(if is_sel { 1.0 } else { 0.0 })
                            .a11y_hidden(),
                    )
                    .a11y_hidden(),
            )
            .child(
                text(opt.clone())
                    .font(args.label_style)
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
        menu = menu.child(item);
    }
    layer.push(menu);
}

/// Official macOS 27 Pop-Up button with optional label (supporting label-less `h × h` circular
/// double-chevron variant `4356:7769`).
pub struct MacPopUpButton {
    key: String,
    options: Vec<String>,
    selected: Option<usize>,
    placeholder: String,
    leading_icon: Option<&'static Icon>,
    baseline_align: bool,
    show_label: bool,
    pill: bool,
    open: bool,
    width: Option<f32>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    toggle_acts: PopupToggleChain,
    focus_acts: PopupFocusChain,
    select_cb: Option<PopupSelectCb>,
    close_cb: Option<PopupCloseCb>,
}

impl MacPopUpButton {
    pub fn new<S: AsRef<str>>(
        key: impl Into<String>,
        options: &[S],
        selected: Option<usize>,
    ) -> Self {
        Self {
            key: key.into(),
            options: options.iter().map(|s| s.as_ref().to_owned()).collect(),
            selected,
            placeholder: String::new(),
            leading_icon: None,
            baseline_align: true,
            show_label: true,
            pill: false,
            open: false,
            width: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            toggle_acts: PopupToggleChain::default(),
            focus_acts: PopupFocusChain::default(),
            select_cb: None,
            close_cb: None,
        }
    }

    /// Optional leading icon displayed before the selected value (e.g. folder icon for `Where:` pop-up).
    pub fn leading_icon(mut self, glyph: &'static Icon) -> Self {
        self.leading_icon = Some(glyph);
        self
    }

    /// When `true` (default), aligns the open pop-up menu's currently checked item 1:1 over the
    /// underlying button's text baseline per macOS AppKit `NSPopUpButton` specification.
    pub fn baseline_align(mut self, align: bool) -> Self {
        self.baseline_align = align;
        self
    }

    /// Creates the macOS 27.0 label-less circular (`h × h`, `r = 100`) double-chevron pop-up button.
    pub fn chevron_only<S: AsRef<str>>(
        key: impl Into<String>,
        options: &[S],
        selected: Option<usize>,
    ) -> Self {
        Self::new(key, options, selected)
            .show_label(false)
            .baseline_align(false)
            .pill(true)
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn show_label(mut self, show: bool) -> Self {
        self.show_label = show;
        self
    }

    pub fn pill(mut self, pill: bool) -> Self {
        self.pill = pill;
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.is_finite().then_some(width.max(16.0));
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

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.toggle_acts
            .push_tx(move |s: &mut S, _tx: &mut Tx| f(s));
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.toggle_acts.push_tx(f);
        self
    }

    pub fn on_focus<S: 'static>(mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self {
        self.focus_acts.push(f);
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

    pub fn build(self, theme: &MacTheme) -> El {
        let mut dummy = Vec::new();
        self.build_with_layer(theme, &mut dummy)
    }

    pub fn build_with_layer(self, theme: &MacTheme, layer: &mut Vec<El>) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        // Official `Pop-Up Button Show Label=False` (`4356:7769`, `T3-P1-09`): pure `h × h` circle (`r = 100`).
        let radius = if !self.show_label {
            POPUP_ICONLESS_CIRCLE_RADIUS_DIP
        } else if self.pill {
            CAPSULE_RADIUS_DIP
        } else {
            BUTTON_RADIUS.for_size(sz)
        };
        let inset_l = POPUP_INSET_LEFT.for_size(sz);
        let chev_sz = POPUP_CHEVRON_FONT_SIZE.for_size(sz);
        let label_style = MacTypography::control_label(sz, false);
        let label_top_pad =
            single_line_text_optical_top_pad_at_scale(h, label_style, eff_theme.safe_dpi_scale());

        let selected_label = self
            .selected
            .and_then(|idx| {
                if idx < self.options.len() {
                    Some(self.options[idx].clone())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| normalize_placeholder_ellipsis(&self.placeholder));

        let spec = eff_theme.control_bg(
            ControlBgRole::Bordered,
            eff_state,
            false,
            self.window_active,
        );

        let mut trigger = row()
            .key(self.key.clone())
            .role("combobox")
            .has_popup(HasPopup::Menu)
            .expanded(self.open)
            .label(if selected_label.is_empty() {
                eff_theme.tr("Select option", "选择选项").to_owned()
            } else {
                selected_label.clone()
            })
            .h(h)
            .center_y()
            .radius(radius)
            .continuous_corners()
            .focusable(enabled)
            .disabled(!enabled)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion));

        if self.show_label {
            // Official `218:4483` (`T3-P1-09`): `pl = Popup/Inset - Left`, `pr = 0`, `gap = 8.0`.
            trigger = trigger.pl(inset_l).pr(0.0).gap(8.0);
            trigger = match self.width {
                Some(w) => trigger.w(w),
                None => trigger.w_fit(),
            };
        } else {
            // Official `4356:7769` (`T3-P1-09`): `h × h` circle, `pad = 0`.
            trigger = trigger.w(self.width.unwrap_or(h)).center();
        }

        trigger = style_popup_trigger_surface(
            trigger,
            radius,
            eff_state,
            self.window_active,
            &eff_theme,
        );

        if self.show_label {
            if let Some(ic) = self.leading_icon {
                let ic_sz = (h - 10.0).clamp(11.0, 14.0);
                trigger = trigger.child(
                    icon(ic, ic_sz)
                        .key("leading-icon")
                        .color(if enabled {
                            eff_theme.accent_color()
                        } else {
                            palette.label_tertiary
                        })
                        .a11y_hidden(),
                );
            }
            trigger = trigger.child(
                text(selected_label)
                    .key("value")
                    .font(label_style)
                    .color(spec.fg)
                    .h(h)
                    .pt(label_top_pad)
                    .align_y(Align::Start)
                    .grow(1.0)
                    .shrink()
                    .truncate()
                    .a11y_hidden(),
            );
        }

        // Official `218:4483` / `4356:7769`: trailing `Double Chevron` box strictly `h × h`.
        let chev_box = el()
            .key("chevron")
            .size(h, h)
            .center()
            .child(icon(&MacIcon::CHEVRON_UP_DOWN, chev_sz).color(spec.fg))
            .a11y_hidden();

        trigger = trigger.child(chev_box);
        trigger = self.toggle_acts.apply(trigger, enabled);
        trigger = self.focus_acts.apply(trigger, enabled);

        if self.open && enabled && !self.options.is_empty() {
            push_popup_menu(
                PopUpMenuArgs {
                    key: self.key,
                    options: self.options,
                    selected: self.selected,
                    baseline_align: self.baseline_align,
                    width: self.width,
                    label_style,
                    select_cb: self.select_cb,
                    close_cb: self.close_cb,
                    theme: &eff_theme,
                },
                h,
                layer,
            );
        }

        let _ = slice_at(&[0usize], 0);
        trigger
    }
}
