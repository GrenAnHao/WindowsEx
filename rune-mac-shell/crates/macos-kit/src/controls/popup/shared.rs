//! Shared action chains, layout constants, and menu shell builder for `controls::popup`.

use std::any::Any;
use std::rc::Rc;

use rune::{Align, El, Side, Tx, col};

use crate::materials::{
    apply_control_bg, apply_density_glass, apply_elevation_shadow, apply_focus_ring_state,
};
use crate::motion::apply_glass_press_energize;
use crate::overlay_host::menu_overlay_transition;
use crate::theme::{ControlState, MacTheme};
use crate::tokens::colors::ControlBgRole;
use crate::tokens::glass::{FloatingElevation, OpticalDensityTier};
use crate::tokens::sizes::{MENU_CORNER_RADIUS_DIP, MENU_PAD_Y_DIP};

use crate::controls::ControlActs;
use crate::controls::button::BUTTON_ARMED_PRESS_SCALE;

type AnyToggleCb = Rc<dyn Fn(&mut dyn Any, &mut Tx)>;
type ToggleAttachFn = Box<dyn FnOnce(El, Vec<AnyToggleCb>) -> El>;
type AnyFocusCb = Rc<dyn Fn(&mut dyn Any, bool, &mut Tx)>;
type FocusAttachFn = Box<dyn FnOnce(El, Vec<AnyFocusCb>) -> El>;

pub(super) type PopupSelectCb = Rc<dyn Fn(usize, String) -> ControlActs>;
pub(super) type PopupCloseCb = Box<dyn FnOnce(El) -> El>;

/// Official macOS 27 circular corner radius (`r = 100.0`) for label-less `Pop-Up` (`4356:7769`).
pub const POPUP_ICONLESS_CIRCLE_RADIUS_DIP: f32 = 100.0;

/// Official vertical gap (`6.0pt`) between trigger button bottom edge and expanded menu top edge
/// (`4354:7866..7906`, `T3-P1-10`).
pub const POPUP_MENU_ANCHOR_GAP_DIP: f32 = 6.0;

/// Concentric outer horizontal padding (`5.0pt`) inside open Pop-Up / Pull-Down menus (`5 + 7 = 12`).
pub(super) const MENU_CONCENTRIC_OUTER_PAD_X_DIP: f32 = 5.0;
/// Inner row horizontal padding (`7.0pt`) inside open Pop-Up / Pull-Down menus.
pub(super) const MENU_CONCENTRIC_ROW_PAD_X_DIP: f32 = 7.0;

/// Threshold (ms) separating short-click stay-open (`< 200ms`) from single-stroke press-drag-release
/// (`>= 200ms`) in macOS native menus (`interactions.md` §2.2).
pub const POPUP_DUAL_MODE_HOLD_MS: u64 = 200;

/// Non-overwriting press callback chain for `MacPopUpButton` / `MacPullDownButton` triggers that
/// unconditionally executes `tx.blur()` before invoking user toggle callbacks so any previously
/// focused `TextField` / `SearchField` / `ComboBox` releases focus cleanly (zero dual-highlight).
#[derive(Default)]
pub(super) struct PopupToggleChain {
    cbs: Vec<AnyToggleCb>,
    attach: Option<ToggleAttachFn>,
}

impl PopupToggleChain {
    pub(super) fn push_tx<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        self.cbs
            .push(Rc::new(move |any: &mut dyn Any, tx: &mut Tx| {
                if let Some(s) = any.downcast_mut::<S>() {
                    f(s, tx);
                }
            }));
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, cbs| {
                el.on_press(move |s: &mut S, tx: &mut Tx| {
                    // Release any previously focused text input before opening or toggling select.
                    tx.blur();
                    let any: &mut dyn Any = s;
                    for cb in &cbs {
                        cb(any, tx);
                    }
                })
            }));
        }
    }

    pub(super) fn apply(self, el: El, enabled: bool) -> El {
        if !enabled {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            // Even stateless gallery triggers release stale text-field focus when clicked.
            el.on_press(rune::TxHandler::any(|tx: &mut Tx| {
                tx.blur();
            }))
        }
    }
}

#[derive(Default)]
pub(super) struct PopupFocusChain {
    cbs: Vec<AnyFocusCb>,
    attach: Option<FocusAttachFn>,
}

impl PopupFocusChain {
    pub(super) fn push<S: 'static>(&mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) {
        self.cbs
            .push(Rc::new(move |any: &mut dyn Any, focused, tx: &mut Tx| {
                if let Some(s) = any.downcast_mut::<S>() {
                    f(s, focused, tx);
                }
            }));
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, cbs| {
                el.on_focus_change(move |s: &mut S, focused: bool, tx: &mut Tx| {
                    let any: &mut dyn Any = s;
                    for cb in &cbs {
                        cb(any, focused, tx);
                    }
                })
            }));
        }
    }

    pub(super) fn apply(self, el: El, enabled: bool) -> El {
        if !enabled || self.cbs.is_empty() {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            el
        }
    }
}

pub(super) fn style_popup_trigger_surface(
    trigger: El,
    radius: f32,
    eff_state: ControlState,
    window_active: bool,
    theme: &MacTheme,
) -> El {
    let enabled = eff_state != ControlState::Disabled;
    let mut trigger = apply_control_bg(
        trigger,
        ControlBgRole::Bordered,
        eff_state,
        false,
        window_active,
        theme,
    );
    if enabled {
        // Apply canonical concentric single-layer Focus Ring (`r_ring = r_box + 3.0`,
        // `1.0 DIP #007AFF @ 0.88` stroke replacement) across all enabled states.
        trigger = apply_focus_ring_state(
            trigger,
            eff_state == ControlState::Focus,
            Some(radius),
            theme,
        );
        if eff_state == ControlState::Rest {
            trigger = apply_glass_press_energize(trigger, BUTTON_ARMED_PRESS_SCALE, theme);
        }
    }
    trigger
}

pub(super) fn build_popup_menu_shell(
    trigger_key: String,
    role: &'static str,
    min_menu_w: f32,
    anchor_gap: f32,
    close_cb: Option<PopupCloseCb>,
    theme: &MacTheme,
) -> El {
    // Native AppKit dropdown: instantaneous 100% Tier-2 material on Frame 0,
    // crisp 90 ms linear fade-out on dismiss (<= 75 ms under Reduce Motion).
    let (menu_tr, menu_enter, menu_exit) = menu_overlay_transition(theme.reduce_motion);
    let mut menu = col()
        .key(format!("{trigger_key}-menu"))
        .role(role)
        .focus_group()
        .focus_return(trigger_key.clone())
        .min_w(min_menu_w)
        .px(MENU_CONCENTRIC_OUTER_PAD_X_DIP)
        .py(MENU_PAD_Y_DIP)
        .gap(0.0)
        .radius(MENU_CORNER_RADIUS_DIP)
        .instant_changes()
        .hit()
        .anchored_fit(trigger_key, Side::Bottom, Align::Start, anchor_gap)
        .transition(menu_tr)
        .transition_motion(menu_enter, menu_exit);
    menu = apply_density_glass(
        menu,
        OpticalDensityTier::FloatingMenuAndPopover,
        MENU_CORNER_RADIUS_DIP,
        None,
        theme,
    );
    menu = apply_elevation_shadow(menu, FloatingElevation::Popover, theme.dark);
    if let Some(close) = close_cb {
        menu = close(menu);
    }
    menu
}
