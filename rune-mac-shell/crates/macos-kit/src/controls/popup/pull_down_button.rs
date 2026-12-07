//! `MacPullDownButton`: macOS 27 Pull-Down action menu button (`202:2935`).

use std::rc::Rc;

use rune::{Align, El, HasPopup, Icon, TextStyle, Tx, el, icon, row, text};

use crate::icons::MacIcon;
use crate::motion::{MacMotion, SPRING_CONTROL};
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::ControlBgRole;
use crate::tokens::sizes::{
    BUTTON_RADIUS, CAPSULE_RADIUS_DIP, ControlSize, DISCLOSURE_FONT_SIZE, GLOBAL_HEIGHT,
    MENU_HEIGHT, MENU_ITEM_RADIUS_DIP, POPUP_INSET_LEFT,
};
use crate::tokens::typography::{MacTypography, single_line_text_optical_top_pad_at_scale};

use crate::controls::{ControlActs, effective_state, hover_overlay_color, resolved_theme};

use super::{
    MENU_CONCENTRIC_ROW_PAD_X_DIP, POPUP_ICONLESS_CIRCLE_RADIUS_DIP, POPUP_MENU_ANCHOR_GAP_DIP,
    PopupCloseCb, PopupFocusChain, PopupSelectCb, PopupToggleChain, build_popup_menu_shell,
    style_popup_trigger_surface,
};

struct PullDownMenuArgs<'a> {
    key: String,
    items: Vec<String>,
    label_style: TextStyle,
    select_cb: Option<PopupSelectCb>,
    close_cb: Option<PopupCloseCb>,
    theme: &'a MacTheme,
}

fn push_pulldown_menu(args: PullDownMenuArgs<'_>, layer: &mut Vec<El>) {
    let theme = args.theme;
    let palette = theme.palette();
    let item_h = MENU_HEIGHT.for_size(theme.control_size);
    let item_top_pad = single_line_text_optical_top_pad_at_scale(
        item_h,
        args.label_style,
        theme.safe_dpi_scale(),
    );
    let mut menu = build_popup_menu_shell(
        args.key,
        "menu",
        140.0,
        POPUP_MENU_ANCHOR_GAP_DIP,
        args.close_cb,
        theme,
    );

    let count = args.items.len();
    for (i, item_lbl) in args.items.into_iter().enumerate() {
        let mut row_el = row()
            .key(format!("pulldown-opt-{i}"))
            .role("menuitem")
            .label(item_lbl.clone())
            .focusable(true)
            .position_in_set(i + 1, count)
            .w_full()
            .h(item_h)
            .px(MENU_CONCENTRIC_ROW_PAD_X_DIP)
            .center_y()
            .radius(MENU_ITEM_RADIUS_DIP)
            .continuous_corners()
            .focus_highlight(theme.accent_color().alpha(0.18))
            .hover(hover_overlay_color(theme))
            .child(
                text(item_lbl.clone())
                    .font(args.label_style)
                    .color(palette.label_primary)
                    .h(item_h)
                    .pt(item_top_pad)
                    .align_y(Align::Start)
                    .truncate()
                    .a11y_hidden(),
            );
        if let Some(cb) = &args.select_cb {
            row_el = cb(i, item_lbl).apply(row_el, true);
        }
        menu = menu.child(row_el);
    }
    layer.push(menu);
}

/// Official macOS 27 Pull-Down action button (`202:2935`) with single downward chevron bound to
/// `DISCLOSURE_FONT_SIZE` (`10/10/13/13/13`), `pr = 0`, `gap = 8.0`, and `h × h` chevron box.
pub struct MacPullDownButton {
    key: String,
    title: String,
    items: Vec<String>,
    icon: Option<&'static Icon>,
    hide_label: bool,
    pill: bool,
    open: bool,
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

impl MacPullDownButton {
    pub fn new<S: AsRef<str>>(
        key: impl Into<String>,
        title: impl Into<String>,
        items: &[S],
    ) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            items: items.iter().map(|s| s.as_ref().to_owned()).collect(),
            icon: None,
            hide_label: false,
            pill: false,
            open: false,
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

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn hide_label(mut self) -> Self {
        self.hide_label = true;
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
        let sz = eff_theme.control_size;

        let h = GLOBAL_HEIGHT.for_size(sz);
        let show_text = !self.hide_label && !self.title.is_empty();
        let iconless_compact = !show_text && self.icon.is_none();
        let radius = if iconless_compact {
            POPUP_ICONLESS_CIRCLE_RADIUS_DIP
        } else if self.pill {
            CAPSULE_RADIUS_DIP
        } else {
            BUTTON_RADIUS.for_size(sz)
        };
        let inset_l = POPUP_INSET_LEFT.for_size(sz);
        // Official `Pulldown Button` (`202:2943`, `202:2951`, `T3-P1-08`): binds
        // `Disclosure/Font Size` (`10 / 10 / 13 / 13 / 13`), NOT `Popup/Font Size - Chevron`.
        let chev_sz = DISCLOSURE_FONT_SIZE.for_size(sz);
        let label_style = MacTypography::control_label(sz, false);
        let label_top_pad =
            single_line_text_optical_top_pad_at_scale(h, label_style, eff_theme.safe_dpi_scale());
        let spec = eff_theme.control_bg(
            ControlBgRole::Bordered,
            eff_state,
            false,
            self.window_active,
        );

        let mut trigger = row()
            .key(self.key.clone())
            .role("button")
            .has_popup(HasPopup::Menu)
            .expanded(self.open)
            .label(self.title.clone())
            .h(h)
            .center_y()
            .radius(radius)
            .continuous_corners()
            .focusable(enabled)
            .disabled(!enabled)
            .token_motion(MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion));

        if iconless_compact {
            trigger = trigger.w(h).center();
        } else if self.hide_label {
            trigger = trigger.w_fit().pl(inset_l.min(8.0)).pr(0.0).gap(4.0);
        } else {
            // Official `202:2935` (`T3-P1-08`): `pl = Popup/Inset - Left`, `pr = 0`, `gap = 8.0`.
            trigger = trigger.w_fit().pl(inset_l).pr(0.0).gap(8.0);
        }

        trigger = style_popup_trigger_surface(
            trigger,
            radius,
            eff_state,
            self.window_active,
            &eff_theme,
        );

        if let Some(ic) = self.icon {
            trigger = trigger.child(icon(ic, chev_sz).key("icon").color(spec.fg).a11y_hidden());
        }
        if show_text {
            trigger = trigger.child(
                text(self.title)
                    .key("label")
                    .font(label_style)
                    .color(spec.fg)
                    .h(h)
                    .pt(label_top_pad)
                    .align_y(Align::Start)
                    .truncate()
                    .a11y_hidden(),
            );
        }
        // Official `202:2935`: trailing chevron centered inside `h × h` end-cap box.
        trigger = trigger.child(
            el().key("chevron")
                .size(h, h)
                .center()
                .child(icon(&MacIcon::CHEVRON_DOWN, chev_sz).color(spec.fg))
                .a11y_hidden(),
        );
        trigger = self.toggle_acts.apply(trigger, enabled);
        trigger = self.focus_acts.apply(trigger, enabled);

        if self.open && enabled && !self.items.is_empty() {
            push_pulldown_menu(
                PullDownMenuArgs {
                    key: self.key,
                    items: self.items,
                    label_style,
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
