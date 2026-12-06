//! macOS 27.0.2 `MacPopUpButton` and `MacPullDownButton`.
//!
//! Per macOS 27.0.2 specification (`207:14484`, `T3-P1-08`..`T3-P1-10`, `interactions.md` §2.2):
//! - `MacPopUpButton` (`121:11978`):
//!   - `show_label(true)` (`218:4483`): `pl = POPUP_INSET_LEFT`, `pr = 0`, `gap = 8.0`, trailing
//!     `Double Chevron` box strictly `h × h` with `POPUP_CHEVRON_FONT_SIZE` (`10/11/11/13/13`).
//!   - `show_label(false)` (`4356:7769`): strictly circular `h × h` (`r = 100.0`, `pad = 0.0`).
//! - `MacPullDownButton` (`202:2935`):
//!   - Chevron font size binds `DISCLOSURE_FONT_SIZE` (`10/10/13/13/13`), `pr = 0`, `gap = 8.0`,
//!     trailing `Chevron` box strictly `h × h`.
//! - Both open menus with `6.0pt` vertical anchor gap (`4354:7857..7906`), standard concentric menu
//!   padding (`outer px = 5`, `row px = 7`, `py = 5`, `gap = 0`, `r_item = 8.0`), and expose
//!   `interactions.md` §2.2 dual-mode (`MouseDown` immediate open, `< 200ms` click-stay vs
//!   `>= 200ms` press-drag-release) and Pop-Up checked-row baseline alignment helpers.

use std::any::Any;
use std::rc::Rc;

use rune::{Align, El, HasPopup, Icon, Side, Tx, col, el, icon, row, text};

use crate::icons::MacIcon;
use crate::materials::{
    apply_control_bg, apply_density_glass, apply_elevation_shadow, apply_focus_ring_state,
};
use crate::motion::{MacMotion, SPRING_CONTROL, apply_glass_press_energize};
use crate::overlay_host::menu_overlay_transition;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::ControlBgRole;
use crate::tokens::glass::{FloatingElevation, OpticalDensityTier};
use crate::tokens::sizes::{
    BUTTON_RADIUS, CAPSULE_RADIUS_DIP, ControlSize, DISCLOSURE_FONT_SIZE, GLOBAL_HEIGHT,
    MENU_CORNER_RADIUS_DIP, MENU_HEIGHT, MENU_ITEM_RADIUS_DIP, MENU_PAD_Y_DIP,
    POPUP_CHEVRON_FONT_SIZE, POPUP_INSET_LEFT,
};
use crate::tokens::typography::{
    MacTypography, normalize_placeholder_ellipsis, single_line_text_optical_top_pad_at_scale,
};

use super::button::BUTTON_ARMED_PRESS_SCALE;
use super::{
    ControlActs, effective_state, hover_overlay_color, resolved_theme, slice_at,
};

type AnyToggleCb = Rc<dyn Fn(&mut dyn Any, &mut Tx)>;
type ToggleAttachFn = Box<dyn FnOnce(El, Vec<AnyToggleCb>) -> El>;
type AnyFocusCb = Rc<dyn Fn(&mut dyn Any, bool, &mut Tx)>;
type FocusAttachFn = Box<dyn FnOnce(El, Vec<AnyFocusCb>) -> El>;

/// Non-overwriting press callback chain for `MacPopUpButton` / `MacPullDownButton` triggers that
/// unconditionally executes `tx.blur()` before invoking user toggle callbacks so any previously
/// focused `TextField` / `SearchField` / `ComboBox` releases focus cleanly (zero dual-highlight).
#[derive(Default)]
struct PopupToggleChain {
    cbs: Vec<AnyToggleCb>,
    attach: Option<ToggleAttachFn>,
}

impl PopupToggleChain {
    fn push_tx<S: 'static>(&mut self, f: impl Fn(&mut S, &mut Tx) + 'static) {
        self.cbs
            .push(Rc::new(move |any: &mut dyn Any, tx: &mut Tx| {
                if let Some(s) = any.downcast_mut::<S>() {
                    f(s, tx);
                }
            }));
        if self.attach.is_none() {
            self.attach = Some(Box::new(|el: El, cbs| {
                el.on_press_tx(move |s: &mut S, tx: &mut Tx| {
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

    fn apply(self, el: El, enabled: bool) -> El {
        if !enabled {
            return el;
        }
        if let Some(attach) = self.attach {
            attach(el, self.cbs)
        } else {
            // Even stateless gallery triggers release stale text-field focus when clicked.
            el.on_press_tx_any(|tx: &mut Tx| {
                tx.blur();
            })
        }
    }
}

#[derive(Default)]
struct PopupFocusChain {
    cbs: Vec<AnyFocusCb>,
    attach: Option<FocusAttachFn>,
}

impl PopupFocusChain {
    fn push<S: 'static>(&mut self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) {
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

    fn apply(self, el: El, enabled: bool) -> El {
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

/// Official macOS 27 circular corner radius (`r = 100.0`) for label-less `Pop-Up` (`4356:7769`).
pub const POPUP_ICONLESS_CIRCLE_RADIUS_DIP: f32 = 100.0;

/// Official vertical gap (`6.0pt`) between trigger button bottom edge and expanded menu top edge
/// (`4354:7866..7906`, `T3-P1-10`).
pub const POPUP_MENU_ANCHOR_GAP_DIP: f32 = 6.0;

/// Concentric outer horizontal padding (`5.0pt`) inside open Pop-Up / Pull-Down menus (`5 + 7 = 12`).
const MENU_CONCENTRIC_OUTER_PAD_X_DIP: f32 = 5.0;
/// Inner row horizontal padding (`7.0pt`) inside open Pop-Up / Pull-Down menus.
const MENU_CONCENTRIC_ROW_PAD_X_DIP: f32 = 7.0;

/// Threshold (ms) separating short-click stay-open (`< 200ms`) from single-stroke press-drag-release
/// (`>= 200ms`) in macOS native menus (`interactions.md` §2.2).
pub const POPUP_DUAL_MODE_HOLD_MS: u64 = 200;

/// Phase of a macOS dual-mode Pop-Up / Pull-Down trigger (`interactions.md` §2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum PopupTriggerPhase {
    #[default]
    Closed,
    /// Menu opened immediately on `MouseDown`; awaiting `MouseUp` to classify `<200ms` vs `>=200ms`.
    TrackingInitialPress,
    /// Short click completed; menu stays open waiting for hover + second click or outside dismiss.
    OpenStay,
}

/// Outcome returned when `MouseUp` completes during a [`PopupMenuTriggerSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupTriggerRelease {
    NoOp,
    /// Short click (`< 200ms`): keep the menu open for subsequent hover and second click.
    StayOpen,
    /// Commit item `index` (either Press-Drag-Release `>= 200ms` or second click in `OpenStay`).
    CommitItem(usize),
    /// Dismiss menu without committing (released outside or canceled).
    Dismiss,
}

/// Dual-mode macOS Pop-Up / Pull-Down menu trigger controller (`interactions.md` §2.2):
/// 1. Opens immediately on `MouseDown` (never waiting for `MouseUp`).
/// 2. `< 200ms` release on trigger -> keeps menu open (`StayOpen`).
/// 3. `>= 200ms` release on an item -> commits immediately (`CommitItem`, Press-Drag-Release).
/// 4. `>= 200ms` release outside -> dismisses cleanly (`Dismiss`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PopupMenuTriggerSession {
    phase: PopupTriggerPhase,
    opened_at_ms: Option<u64>,
}

impl PopupMenuTriggerSession {
    #[inline]
    pub const fn new() -> Self {
        Self {
            phase: PopupTriggerPhase::Closed,
            opened_at_ms: None,
        }
    }

    #[inline]
    pub const fn phase(&self) -> PopupTriggerPhase {
        self.phase
    }

    #[inline]
    pub const fn is_open(&self) -> bool {
        !matches!(self.phase, PopupTriggerPhase::Closed)
    }

    /// Handles `MouseDown(Left)` on the trigger button at monotonic timestamp `now_ms`.
    /// Opens immediately if closed; toggles closed if already in `OpenStay`.
    pub fn on_trigger_mouse_down(&mut self, now_ms: u64) -> bool {
        match self.phase {
            PopupTriggerPhase::Closed => {
                self.phase = PopupTriggerPhase::TrackingInitialPress;
                self.opened_at_ms = Some(now_ms);
                true
            }
            PopupTriggerPhase::OpenStay => {
                self.dismiss();
                false
            }
            PopupTriggerPhase::TrackingInitialPress => true,
        }
    }

    /// Handles `MouseUp(Left)` at monotonic timestamp `now_ms` with optional `hovered_item`.
    pub fn on_mouse_up(
        &mut self,
        now_ms: u64,
        hovered_item: Option<usize>,
    ) -> PopupTriggerRelease {
        match self.phase {
            PopupTriggerPhase::Closed => PopupTriggerRelease::NoOp,
            PopupTriggerPhase::TrackingInitialPress => {
                let elapsed = self
                    .opened_at_ms
                    .map_or(0, |t0| now_ms.saturating_sub(t0));
                if elapsed < POPUP_DUAL_MODE_HOLD_MS && hovered_item.is_none() {
                    self.phase = PopupTriggerPhase::OpenStay;
                    PopupTriggerRelease::StayOpen
                } else if let Some(idx) = hovered_item {
                    self.dismiss();
                    PopupTriggerRelease::CommitItem(idx)
                } else if elapsed < POPUP_DUAL_MODE_HOLD_MS {
                    self.phase = PopupTriggerPhase::OpenStay;
                    PopupTriggerRelease::StayOpen
                } else {
                    self.dismiss();
                    PopupTriggerRelease::Dismiss
                }
            }
            PopupTriggerPhase::OpenStay => {
                self.dismiss();
                match hovered_item {
                    Some(idx) => PopupTriggerRelease::CommitItem(idx),
                    None => PopupTriggerRelease::Dismiss,
                }
            }
        }
    }

    /// Dismisses the open menu (e.g. `Escape` or outside click).
    #[inline]
    pub fn dismiss(&mut self) {
        self.phase = PopupTriggerPhase::Closed;
        self.opened_at_ms = None;
    }
}

/// Computed vertical placement for a `MacPopUpButton` menu aligning the checked item's baseline
/// 1:1 over the underlying trigger button (`interactions.md` §2.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupMenuBaselineAlignment {
    /// Computed top Y coordinate of the menu frame in viewport DIPs.
    pub menu_top_y: f32,
    /// Computed top Y coordinate of the checked row inside the viewport.
    pub checked_row_y: f32,
    /// Total unclamped height of the menu frame.
    pub menu_height: f32,
    /// `true` when the checked row overlaps the button baseline without viewport clamping.
    pub baseline_aligned: bool,
    /// `true` when the menu was clamped at the top edge and should show a top scroll arrow.
    pub show_top_overflow_arrow: bool,
    /// `true` when the menu was clamped at the bottom edge and should show a bottom scroll arrow.
    pub show_bottom_overflow_arrow: bool,
}

/// Computes the exact vertical offset so a `MacPopUpButton`'s currently checked row overlaps the
/// underlying button's text baseline 1:1 (`interactions.md` §2.2), clamping cleanly to
/// `[viewport_top, viewport_bottom]` and reporting top/bottom overflow scroll arrow visibility.
#[allow(clippy::too_many_arguments)]
pub fn compute_popup_checked_row_alignment(
    button_y: f32,
    button_h: f32,
    selected_index: usize,
    item_h: f32,
    menu_pad_y: f32,
    item_count: usize,
    viewport_top: f32,
    viewport_bottom: f32,
) -> PopupMenuBaselineAlignment {
    let count = item_count.max(1);
    let sel = selected_index.min(count - 1);
    let menu_height = menu_pad_y * 2.0 + item_h * count as f32;
    let target_row_y = button_y + (button_h - item_h) * 0.5;
    let ideal_top = target_row_y - (menu_pad_y + sel as f32 * item_h);

    let max_top = (viewport_bottom - menu_height).max(viewport_top);
    let clamped_top = ideal_top.clamp(viewport_top, max_top);
    let show_top_overflow_arrow = ideal_top < viewport_top - 0.25;
    let show_bottom_overflow_arrow = ideal_top + menu_height > viewport_bottom + 0.25;
    let checked_row_y = clamped_top + menu_pad_y + sel as f32 * item_h;

    PopupMenuBaselineAlignment {
        menu_top_y: clamped_top,
        checked_row_y,
        menu_height,
        baseline_aligned: (clamped_top - ideal_top).abs() < 0.25,
        show_top_overflow_arrow,
        show_bottom_overflow_arrow,
    }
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
    select_cb: Option<Rc<dyn Fn(usize, String) -> ControlActs>>,
    close_cb: Option<Box<dyn FnOnce(El) -> El>>,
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

    #[allow(clippy::too_many_lines)]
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

        trigger = apply_control_bg(
            trigger,
            ControlBgRole::Bordered,
            eff_state,
            false,
            self.window_active,
            &eff_theme,
        );
        if enabled {
            // Apply canonical concentric single-layer Focus Ring (`r_ring = r_box + 3.0`,
            // `1.0 DIP #007AFF @ 0.88` stroke replacement) across all enabled states.
            trigger = apply_focus_ring_state(
                trigger,
                eff_state == ControlState::Focus,
                Some(radius),
                &eff_theme,
            );
            if eff_state == ControlState::Rest {
                trigger = apply_glass_press_energize(trigger, BUTTON_ARMED_PRESS_SCALE, &eff_theme);
            }
        }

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
            let item_h = MENU_HEIGHT.for_size(sz);
            let item_top_pad = single_line_text_optical_top_pad_at_scale(
                item_h,
                label_style,
                eff_theme.safe_dpi_scale(),
            );
            let sel_idx = self
                .selected
                .unwrap_or(0)
                .min(self.options.len().saturating_sub(1));
            // Align the checked menu item 1:1 directly over the underlying Pop-Up button text
            // (`NSPopUpButton` baseline alignment: negative gap lifts menu up so checked row sits on button).
            let anchor_gap = if self.baseline_align {
                -(h + MENU_PAD_Y_DIP + sel_idx as f32 * item_h + (item_h - h) * 0.5)
            } else {
                POPUP_MENU_ANCHOR_GAP_DIP
            };
            let min_menu_w = self.width.unwrap_or(140.0).max(140.0);
            // Native AppKit Pop-Up dropdown: instantaneous 100% Tier-2 material on Frame 0,
            // crisp 90 ms linear fade-out on dismiss (<= 75 ms under Reduce Motion).
            let (menu_tr, menu_enter, menu_exit) =
                menu_overlay_transition(eff_theme.reduce_motion);
            let mut menu = col()
                .key(format!("{}-menu", self.key))
                .role("listbox")
                .focus_group()
                .focus_return(self.key.clone())
                .min_w(min_menu_w)
                .px(MENU_CONCENTRIC_OUTER_PAD_X_DIP)
                .py(MENU_PAD_Y_DIP)
                .gap(0.0)
                .radius(MENU_CORNER_RADIUS_DIP)
                .instant_changes()
                .hit()
                .anchored_fit(
                    self.key.clone(),
                    Side::Bottom,
                    Align::Start,
                    anchor_gap,
                )
                .transition(menu_tr)
                .transition_motion(menu_enter, menu_exit);
            menu = apply_density_glass(
                menu,
                OpticalDensityTier::FloatingMenuAndPopover,
                MENU_CORNER_RADIUS_DIP,
                None,
                &eff_theme,
            );
            menu = apply_elevation_shadow(menu, FloatingElevation::Popover, eff_theme.dark);
            if let Some(close) = self.close_cb {
                menu = close(menu);
            }

            let count = self.options.len();
            for (i, opt) in self.options.into_iter().enumerate() {
                let is_sel = self.selected == Some(i);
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
                    .focus_highlight(eff_theme.accent_color().alpha(0.18))
                    .hover(hover_overlay_color(&eff_theme))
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
                            .font(label_style)
                            .color(palette.label_primary)
                            .h(item_h)
                            .pt(item_top_pad)
                            .align_y(Align::Start)
                            .truncate()
                            .a11y_hidden(),
                    );
                if let Some(cb) = &self.select_cb {
                    item = cb(i, opt).apply(item, true);
                }
                menu = menu.child(item);
            }
            layer.push(menu);
        }

        let _ = slice_at(&[0usize], 0);
        trigger
    }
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
    select_cb: Option<Rc<dyn Fn(usize, String) -> ControlActs>>,
    close_cb: Option<Box<dyn FnOnce(El) -> El>>,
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

    #[allow(clippy::too_many_lines)]
    pub fn build_with_layer(self, theme: &MacTheme, layer: &mut Vec<El>) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();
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

        trigger = apply_control_bg(
            trigger,
            ControlBgRole::Bordered,
            eff_state,
            false,
            self.window_active,
            &eff_theme,
        );
        if enabled {
            trigger = apply_focus_ring_state(
                trigger,
                eff_state == ControlState::Focus,
                Some(radius),
                &eff_theme,
            );
            if eff_state == ControlState::Rest {
                trigger = apply_glass_press_energize(trigger, BUTTON_ARMED_PRESS_SCALE, &eff_theme);
            }
        }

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
            let item_h = MENU_HEIGHT.for_size(sz);
            let item_top_pad = single_line_text_optical_top_pad_at_scale(
                item_h,
                label_style,
                eff_theme.safe_dpi_scale(),
            );
            // Native AppKit Pull-Down dropdown: instantaneous 100% Tier-2 material on Frame 0,
            // crisp 90 ms linear fade-out on dismiss (<= 75 ms under Reduce Motion).
            let (menu_tr, menu_enter, menu_exit) =
                menu_overlay_transition(eff_theme.reduce_motion);
            let mut menu = col()
                .key(format!("{}-menu", self.key))
                .role("menu")
                .focus_group()
                .focus_return(self.key.clone())
                .min_w(140.0)
                .px(MENU_CONCENTRIC_OUTER_PAD_X_DIP)
                .py(MENU_PAD_Y_DIP)
                .gap(0.0)
                .radius(MENU_CORNER_RADIUS_DIP)
                .instant_changes()
                .hit()
                .anchored_fit(
                    self.key.clone(),
                    Side::Bottom,
                    Align::Start,
                    POPUP_MENU_ANCHOR_GAP_DIP,
                )
                .transition(menu_tr)
                .transition_motion(menu_enter, menu_exit);
            menu = apply_density_glass(
                menu,
                OpticalDensityTier::FloatingMenuAndPopover,
                MENU_CORNER_RADIUS_DIP,
                None,
                &eff_theme,
            );
            menu = apply_elevation_shadow(menu, FloatingElevation::Popover, eff_theme.dark);
            if let Some(close) = self.close_cb {
                menu = close(menu);
            }

            let count = self.items.len();
            for (i, item_lbl) in self.items.into_iter().enumerate() {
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
                    .focus_highlight(eff_theme.accent_color().alpha(0.18))
                    .hover(hover_overlay_color(&eff_theme))
                    .child(
                        text(item_lbl.clone())
                            .font(label_style)
                            .color(palette.label_primary)
                            .h(item_h)
                            .pt(item_top_pad)
                            .align_y(Align::Start)
                            .truncate()
                            .a11y_hidden(),
                    );
                if let Some(cb) = &self.select_cb {
                    row_el = cb(i, item_lbl).apply(row_el, true);
                }
                menu = menu.child(row_el);
            }
            layer.push(menu);
        }

        trigger
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[derive(Default)]
    struct App {
        selected: usize,
        open_pop: bool,
        open_pull: bool,
        pulled: Option<String>,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn popup_chevron_only_is_square_circle_and_pulldown_menus_work() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light();
            let mut layer = Vec::new();
            let pop = MacPopUpButton::chevron_only("pop", &["Low", "Medium", "High"], Some(s.selected))
                .open(s.open_pop)
                .on_toggle(|s: &mut App| s.open_pop = !s.open_pop)
                .on_select(|s: &mut App, idx, _| {
                    s.selected = idx;
                    s.open_pop = false;
                })
                .build_with_layer(&th, &mut layer);
            let pull = MacPullDownButton::new("pull", "Actions", &["Duplicate", "Export"])
                .open(s.open_pull)
                .on_toggle(|s: &mut App| s.open_pull = !s.open_pull)
                .on_select(|s: &mut App, _, lbl| {
                    s.pulled = Some(lbl.to_owned());
                    s.open_pull = false;
                })
                .build_with_layer(&th, &mut layer);

            col().padding(12.0).gap(12.0).child(pop).child(pull).children(layer)
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 260.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Label-less Pop-Up is strictly circular `h × h` (`24 × 24` at Medium).
        let pr = rect_of(&rt, "pop");
        assert!((pr[2] - 24.0).abs() < 0.2 && (pr[3] - 24.0).abs() < 0.2, "got {pr:?}");
        rt.pointer_down(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
        rt.pointer_up(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.open_pop);

        // Open menu sits 6.0pt below trigger bottom edge (`T3-P1-10`) and materializes at full 1.0
        // Frame-0 opacity with zero slow fade-in.
        let mr = rect_of(&rt, "pop-menu");
        let (_, menu_op) = rt.presented("pop-menu").expect("pop-menu presented");
        assert!(
            menu_op >= 0.999,
            "PopUpButton dropdown must open at 1.0 opacity on Frame 0, got {menu_op}"
        );
        assert!(
            (mr[1] - (pr[1] + pr[3] + POPUP_MENU_ANCHOR_GAP_DIP)).abs() < 1.0,
            "expected 6.0pt gap, trigger={pr:?}, menu={mr:?}"
        );

        let o2 = rect_of(&rt, "popup-opt-2");
        rt.pointer_down(o2[0] + o2[2] * 0.5, o2[1] + o2[3] * 0.5);
        rt.pointer_up(o2[0] + o2[2] * 0.5, o2[1] + o2[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.selected, 2);
        assert!(!rt.state.open_pop);
    }

    #[test]
    fn dual_mode_trigger_and_popup_checked_row_baseline_alignment_match_spec() {
        // 1. Short click (< 200ms) opens on MouseDown and stays open on MouseUp; 2nd click commits.
        let mut trig = PopupMenuTriggerSession::new();
        assert!(trig.on_trigger_mouse_down(1000));
        assert!(trig.is_open());
        assert_eq!(trig.on_mouse_up(1120, None), PopupTriggerRelease::StayOpen);
        assert_eq!(trig.phase(), PopupTriggerPhase::OpenStay);
        assert_eq!(trig.on_mouse_up(1400, Some(2)), PopupTriggerRelease::CommitItem(2));
        assert!(!trig.is_open());

        // 2. Press-Drag-Release (>= 200ms) commits hovered item in one stroke or dismisses outside.
        assert!(trig.on_trigger_mouse_down(2000));
        assert_eq!(trig.on_mouse_up(2260, Some(1)), PopupTriggerRelease::CommitItem(1));
        assert!(!trig.is_open());

        assert!(trig.on_trigger_mouse_down(3000));
        assert_eq!(trig.on_mouse_up(3300, None), PopupTriggerRelease::Dismiss);
        assert!(!trig.is_open());

        // 3. Pop-Up checked row aligns 1:1 with button baseline (`button_y = 200, h = 24, sel = 2`).
        let aligned = compute_popup_checked_row_alignment(200.0, 24.0, 2, 24.0, 5.0, 5, 0.0, 600.0);
        assert!(aligned.baseline_aligned);
        assert!((aligned.checked_row_y - 200.0).abs() < 1e-4);
        assert!((aligned.menu_top_y - (200.0 - 5.0 - 48.0)).abs() < 1e-4);
        assert!(!aligned.show_top_overflow_arrow && !aligned.show_bottom_overflow_arrow);

        // Near top screen edge -> clamps and flags top overflow arrow.
        let clamped = compute_popup_checked_row_alignment(16.0, 24.0, 4, 24.0, 5.0, 6, 0.0, 400.0);
        assert!(!clamped.baseline_aligned);
        assert_eq!(clamped.menu_top_y, 0.0);
        assert!(clamped.show_top_overflow_arrow);
    }

    #[test]
    fn clicking_popup_or_pulldown_releases_previous_text_field_focus() {
        use crate::controls::MacTextField;
        use rune::TextEdit;

        #[derive(Default)]
        struct FocusApp {
            edit: TextEdit,
            open_pop: bool,
            open_pull: bool,
            focus_events: Vec<bool>,
        }

        fn view(s: &FocusApp, _: &mut Cx<FocusApp>) -> El {
            let th = MacTheme::dark();
            let mut layer = Vec::new();
            let tf = MacTextField::new(&s.edit)
                .key("tf")
                .label("Name")
                .width(Some(180.0))
                .on_edit(|s: &mut FocusApp| &mut s.edit)
                .on_focus(|s: &mut FocusApp, f, _| s.focus_events.push(f))
                .build(&th);
            let pop = MacPopUpButton::new("pop", &["Automatic", "Matte Opaque"], Some(0))
                .open(s.open_pop)
                .on_toggle(|s: &mut FocusApp| s.open_pop = !s.open_pop)
                .build_with_layer(&th, &mut layer);
            let pull = MacPullDownButton::new("pull", "Actions", &["Export"])
                .open(s.open_pull)
                .on_toggle_tx(|s: &mut FocusApp, _tx| s.open_pull = !s.open_pull)
                .build_with_layer(&th, &mut layer);
            col().padding(12.0).gap(12.0).child(tf).child(pop).child(pull).children(layer)
        }

        let mut rt = Runtime::new(FocusApp::default(), view, (320.0, 240.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let rect = |rt: &Runtime<FocusApp>, k: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(k))
                .unwrap()
                .rect
        };

        // Focus text field first.
        let tfr = rect(&rt, "tf");
        rt.pointer_down(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
        rt.pointer_up(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.edit.focused, "text field should gain focus");

        // Click PopUpButton -> opens popup AND cleanly blurs text field.
        let pr = rect(&rt, "pop");
        rt.pointer_down(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
        rt.pointer_up(pr[0] + pr[2] * 0.5, pr[1] + pr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.open_pop, "popup should open");
        assert!(
            !rt.state.edit.focused,
            "clicking MacPopUpButton must release focus from previously focused TextField"
        );
        assert_eq!(rt.state.focus_events.last(), Some(&false));

        // Re-focus text field, then click PullDownButton -> also cleanly blurs text field.
        rt.pointer_down(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
        rt.pointer_up(tfr[0] + 20.0, tfr[1] + tfr[3] * 0.5);
        rt.frame(2.0 / 60.0);
        assert!(rt.state.edit.focused);

        let plr = rect(&rt, "pull");
        rt.pointer_down(plr[0] + plr[2] * 0.5, plr[1] + plr[3] * 0.5);
        rt.pointer_up(plr[0] + plr[2] * 0.5, plr[1] + plr[3] * 0.5);
        rt.frame(3.0 / 60.0);
        assert!(rt.state.open_pull);
        assert!(
            !rt.state.edit.focused,
            "clicking MacPullDownButton must release focus from previously focused TextField"
        );
    }
}
