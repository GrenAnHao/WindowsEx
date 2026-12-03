//! macOS 27 `MacAlert`, `MacSheet`, and `MacSaveDialog` (`Small 390×318` / `Large 1000×448`).
//!
//! Aligned with Figma Track 5 (`4358:15435`, `171:9049`, `174:9424`, `4361:10562`, `682:4331`,
//! `T5-P0-01`..`T5-P0-04`, `T5-P1-01`..`T5-P1-03`, `T5-P2-01`, `T5-P2-03`, `T1-P0-07`) and
//! `interactions.md` §5.3:
//! - `MacAlert`: `260pt` wide, `r = 34pt` (`ALERT_CORNER_RADIUS_DIP`), `GlassTier::MediumLarge`,
//!   modal scrim using `palette.alert_overlay` (zero blur), `SideBySide 32pt` / `Stacked 28pt`
//!   capsule action buttons (`px = 8pt`, `13pt Medium 510`), text block `pad = [0, 6, 2, 6], gap =
//!   10pt` with `Labels/Primary` body, optional `64×64` app icon slot, and damped horizontal modal
//!   shake helper (`4px`, `180ms`, suppressed under `reduce_motion`).
//! - `MacSheet`: `r = 16pt`, full-bleed `0pt` default padding (`SHEET_PADDING_DIP`), Light zero
//!   border / Dark `1pt #FFF@0.20`, `ShadowElevation::WindowActive` (`r = 54 + r = 1`), `#000@0.20`
//!   parent dim, and nested secondary sheet `scale = 0.96` depth step.
//! - `MacSaveDialog`: `Small 390×318` (2-col `Save As / Tags / File Format / Where`) and `Large
//!   1000×448` (`210pt` full-height `MacSplitView` sidebar, 3-zone toolbar, 4-col `MacOutlineView`,
//!   and `New Folder`), `24pt r = 6pt px = 16pt` equal-width Cancel/Save & hug-width Delete/New
//!   Folder action buttons, and `#000@0.20` modal overlay.

use std::f32::consts::TAU;

use rune::{
    Align, Color, El, Icon, Shadow, Spring, TextStyle, Transition, Vec2, col, el, icon, row,
    spacer, text,
};

use crate::chrome::window::MacTrafficLights;
use crate::containers::list_table::{
    MacOutlineNode, MacOutlineView, MacTableCell, MacTableColumn, SortDirection,
    mac_table_thumbnail_icon,
};
use crate::containers::split_view::MacSplitView;
use crate::icons::MacIcon;
use crate::materials::{
    ShadowElevation, apply_control_bg, apply_density_glass, apply_elevation_shadow,
    apply_elevation_shadow_level, apply_focus_ring_state, apply_liquid_glass_with_spec,
    shadow_wrapper,
};
use crate::motion::{
    AnalyticSpring1D, GLASS_PRESS_BUTTON_SCALE, MacMotion, SPRING_SHEET, apply_glass_press_energize,
};
use crate::overlay_host::{
    OVERLAY_PANEL_ENTER_ALPHA, panel_overlay_transition, sheet_overlay_transition,
};
use crate::theme::{ControlState, MacTheme};
use crate::tokens::sizes::{
    ALERT_BUTTON_RADIUS_DIP, ALERT_BUTTON_SIDE_BY_SIDE_H_DIP, ALERT_BUTTON_STACKED_H_DIP,
    ALERT_CORNER_RADIUS_DIP, ALERT_GAP_DIP, ALERT_PAD_BOTTOM_DIP, ALERT_PAD_LEFT_DIP,
    ALERT_PAD_RIGHT_DIP, ALERT_PAD_TOP_DIP, ALERT_SIDE_BY_SIDE_H_DIP, ALERT_STACKED_H_DIP,
    ALERT_WIDTH_DIP, BUTTON_RADIUS, GLOBAL_HEIGHT, SAVE_DIALOG_CORNER_RADIUS_DIP,
    SAVE_DIALOG_LARGE_H_DIP, SAVE_DIALOG_LARGE_W_DIP, SAVE_DIALOG_SMALL_H_DIP,
    SAVE_DIALOG_SMALL_W_DIP, SHEET_CORNER_RADIUS_DIP, SHEET_PADDING_DIP,
};
use crate::tokens::typography::{
    FONT_WEIGHT_BOLD, FONT_WEIGHT_MEDIUM, MacTextRole, MacTypography,
};
use crate::tokens::{
    ControlBgRole, FloatingElevation, GlassTier, MacAccent, OpticalDensityTier,
    WINDOW_SHADOW_MARGIN_DIP,
};

/// Official macOS 27 `Save Dialog` action button height (`24.0pt`, `Medium` control height).
pub const SAVE_DIALOG_BUTTON_H_DIP: f32 = GLOBAL_HEIGHT.medium;

/// Official macOS 27 `Save Dialog` action button corner radius (`6.0pt`, `T5-P0-03`).
pub const SAVE_DIALOG_BUTTON_RADIUS_DIP: f32 = BUTTON_RADIUS.medium;

/// Official macOS 27 `Save Dialog` action button horizontal padding (`16.0pt`, `T5-P0-03`).
pub const SAVE_DIALOG_BUTTON_PX_DIP: f32 = 16.0;

/// Official macOS 27 `Alert` action button horizontal padding (`8.0pt`, `T5-P1-02`).
pub const ALERT_BUTTON_PX_DIP: f32 = 8.0;

/// Official macOS 27 `Alert` app icon slot dimensions (`56×56pt`, `r = 14pt`).
pub const ALERT_ICON_SIZE_DIP: f32 = 56.0;
pub const ALERT_ICON_RADIUS_DIP: f32 = 14.0;

/// Official macOS 27 modal block horizontal damped shake parameters (`interactions.md` §5.3).
pub const ALERT_SHAKE_AMPLITUDE_DIP: f32 = 4.0;
pub const ALERT_SHAKE_DURATION_MS: f32 = 180.0;

/// Official macOS 27 Sheet reveal scale (`0.94 -> 1.0`) and nested depth step (`0.96`,
/// `interactions.md` §5.3).
pub const SHEET_REVEAL_INITIAL_SCALE: f32 = 0.94;
pub const SHEET_NESTED_DEPTH_SCALE: f32 = 0.96;

/// Official macOS 27 Sheet & Save Dialog modal content scrim opacity (`rgba(0,0,0,0.28)`),
/// clipped strictly to `y >= titlebar_height` inside Plane A `ContentModalLayer`.
pub const SHEET_MODAL_OVERLAY_ALPHA: f32 = 0.28;

/// Shared helper building a macOS 27 action button with explicit weight, height, radius, and `px`.
#[allow(clippy::too_many_arguments)]
fn build_overlay_button(
    key: String,
    label: String,
    role: ControlBgRole,
    state: ControlState,
    height_dip: f32,
    radius_dip: f32,
    padding_x_dip: f32,
    fixed_width_dip: Option<f32>,
    hug_width: bool,
    font_weight: f32,
    theme: &MacTheme,
    binder: Option<Box<dyn FnOnce(El) -> El>>,
) -> El {
    let spec = theme.control_bg(role, state, false, true);
    let label_font = TextStyle {
        weight: font_weight,
        ..MacTypography::style(MacTextRole::Body, false)
    };

    let mut btn = row()
        .key(key)
        .role("button")
        .label(label.clone())
        .h(height_dip)
        .px(padding_x_dip)
        .center()
        .radius(radius_dip);

    if let Some(w) = fixed_width_dip {
        btn = btn.w(w);
    } else if hug_width {
        btn = btn.w_fit();
    } else {
        btn = btn.grow(1.0);
    }

    btn = apply_control_bg(btn, role, state, false, true, theme).radius(radius_dip);
    let enabled = state != ControlState::Disabled;
    if enabled {
        btn = apply_glass_press_energize(btn, GLASS_PRESS_BUTTON_SCALE, theme).hit();
        if let Some(bind) = binder {
            btn = bind(btn);
        }
    } else {
        btn = btn.disabled(true);
    }

    btn.child(text(label).font(label_font).color(spec.fg).truncate())
}

/// Applies the Tier-3 `ModalPanelAndSheet` Liquid Glass surface (`blur_sigma = 36 px`,
/// Dark `rgba(36,36,42,0.88)` / Light `rgba(248,248,250,0.91)`, 100% density from Frame 0) and
/// `WindowActive r=54+1` shadow (with automatic `Panel` fallback for compact `< 60pt` wrappers).
fn apply_sheet_surface_and_shadow(card: El, shadow_margin: f32, theme: &MacTheme) -> El {
    let mut node = apply_density_glass(
        card,
        OpticalDensityTier::ModalPanelAndSheet,
        SHEET_CORNER_RADIUS_DIP,
        None,
        theme,
    );
    if theme.high_contrast {
        node = node.border(theme.hairline_dip(), theme.palette().label_tertiary);
    }

    // Compact wrappers (`0 < margin < 60`, e.g. `POPOVER_SHADOW_MARGIN_DIP = 36`) use `Panel`
    // so shadows decay cleanly to `< 1 LSB` before the soft-clip envelope; full `72pt` / unframed
    // sheets render the official `WindowActive` (`dy=18, r=54 + r=1`) elevation.
    if shadow_margin > 0.0 && shadow_margin < 60.0 {
        apply_elevation_shadow(node, FloatingElevation::Panel, theme.dark)
    } else {
        apply_elevation_shadow_level(node, theme, ShadowElevation::WindowActive)
    }
}

// ---------------------------------------------------------------------------
// MacAlert & AlertModalShakeState
// ---------------------------------------------------------------------------

/// Damped horizontal modal-block feedback shake (`±4.0 DIP`, `180 ms`, `interactions.md` §5.3)
/// triggered when the user clicks outside a non-dismissible modal alert.
///
/// Automatically suppresses motion (`0.0 DIP` offset) when `reduce_motion` is active.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AlertModalShakeState {
    elapsed_ms: f32,
    active: bool,
}

impl AlertModalShakeState {
    pub const fn new() -> Self {
        Self {
            elapsed_ms: 0.0,
            active: false,
        }
    }

    /// Triggers a `180ms` damped horizontal shake (`no-op` under `reduce_motion`).
    pub fn trigger(&mut self, reduce_motion: bool) {
        if reduce_motion {
            self.active = false;
            self.elapsed_ms = 0.0;
        } else {
            self.active = true;
            self.elapsed_ms = 0.0;
        }
    }

    /// Advances the shake timer by `dt_secs`. Returns `true` while still animating.
    pub fn step(&mut self, dt_secs: f32, reduce_motion: bool) -> bool {
        if reduce_motion || !self.active || !dt_secs.is_finite() || dt_secs < 0.0 {
            self.active = false;
            return false;
        }
        self.elapsed_ms += dt_secs * 1000.0;
        if self.elapsed_ms >= ALERT_SHAKE_DURATION_MS {
            self.elapsed_ms = ALERT_SHAKE_DURATION_MS;
            self.active = false;
            false
        } else {
            true
        }
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Current horizontal displacement in DIPs (`±4.0pt` damped 3-cycle oscillation over `180ms`).
    #[inline]
    pub fn offset_x_dip(&self, reduce_motion: bool) -> f32 {
        if reduce_motion || !self.active {
            return 0.0;
        }
        let t = (self.elapsed_ms / ALERT_SHAKE_DURATION_MS).clamp(0.0, 1.0);
        ALERT_SHAKE_AMPLITUDE_DIP * (1.0 - t) * (t * 3.0 * TAU).sin()
    }
}

/// Button stack geometry for [`MacAlert`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum AlertLayout {
    /// Two buttons side-by-side (`152pt` min height, `32pt` pill buttons).
    #[default]
    SideBySide,
    /// Two or three buttons stacked vertically (`216pt` min height, `28pt` pill buttons).
    Stacked,
}

/// Visual role of an action button inside [`MacAlert`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum AlertActionRole {
    #[default]
    Default,
    Primary,
    Destructive,
    Cancel,
}

impl AlertActionRole {
    #[inline]
    const fn to_control_bg_role(self) -> ControlBgRole {
        match self {
            Self::Default | Self::Cancel => ControlBgRole::Bordered,
            Self::Primary => ControlBgRole::Prominent,
            Self::Destructive => ControlBgRole::Destructive,
        }
    }
}

/// Single action button configuration inside [`MacAlert`].
pub struct AlertAction {
    label: String,
    role: AlertActionRole,
    state: ControlState,
    binder: Option<Box<dyn FnOnce(El) -> El>>,
}

impl AlertAction {
    pub fn new(label: impl Into<String>, role: AlertActionRole) -> Self {
        Self {
            label: label.into(),
            role,
            state: ControlState::Rest,
            binder: None,
        }
    }

    pub fn primary(label: impl Into<String>) -> Self {
        Self::new(label, AlertActionRole::Primary)
    }

    pub fn cancel(label: impl Into<String>) -> Self {
        Self::new(label, AlertActionRole::Cancel)
    }

    pub fn destructive(label: impl Into<String>) -> Self {
        Self::new(label, AlertActionRole::Destructive)
    }

    pub fn state(mut self, state: ControlState) -> Self {
        self.state = state;
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.binder = Some(Box::new(move |e| e.on_press(f)));
        self
    }
}

/// Pure geometry summary for [`MacAlert`] layouts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlertLayoutMetrics {
    pub width: f32,
    pub min_height: f32,
    pub corner_radius: f32,
    pub button_height: f32,
    pub button_radius: f32,
    pub stacked_buttons: bool,
}

/// Returns the official macOS 27.0.2 [`AlertLayoutMetrics`] for `layout` (`r = 34pt`,
/// `SideBySide 32pt` / `Stacked 28pt` buttons).
#[inline]
pub const fn alert_layout_metrics(layout: AlertLayout) -> AlertLayoutMetrics {
    match layout {
        AlertLayout::SideBySide => AlertLayoutMetrics {
            width: ALERT_WIDTH_DIP,
            min_height: ALERT_SIDE_BY_SIDE_H_DIP,
            corner_radius: ALERT_CORNER_RADIUS_DIP,
            button_height: ALERT_BUTTON_SIDE_BY_SIDE_H_DIP,
            button_radius: ALERT_BUTTON_RADIUS_DIP,
            stacked_buttons: false,
        },
        AlertLayout::Stacked => AlertLayoutMetrics {
            width: ALERT_WIDTH_DIP,
            min_height: ALERT_STACKED_H_DIP,
            corner_radius: ALERT_CORNER_RADIUS_DIP,
            button_height: ALERT_BUTTON_STACKED_H_DIP,
            button_radius: ALERT_BUTTON_RADIUS_DIP,
            stacked_buttons: true,
        },
    }
}

/// macOS 27.0.2 Alert modal (`260pt` wide, `r = 34pt`, `GlassTier::MediumLarge`,
/// `SideBySide 32pt` / `Stacked 28pt` pill buttons, `palette.alert_overlay` scrim with zero blur).
pub struct MacAlert {
    key: Option<String>,
    key_prefix: Option<String>,
    title: String,
    message: String,
    layout: AlertLayout,
    icon: Option<&'static Icon>,
    icon_slot: Option<El>,
    accessory: Option<El>,
    actions: Vec<AlertAction>,
    show_overlay: bool,
    shadow_margin: f32,
    shake_offset_x: f32,
    on_overlay_press: Option<Box<dyn FnOnce(El) -> El>>,
}

impl MacAlert {
    pub fn new(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            key: None,
            key_prefix: None,
            title: title.into(),
            message: message.into(),
            layout: AlertLayout::SideBySide,
            // Official macOS 27 Tahoe Alert (`alerts_light.png`) is iconless left-aligned by
            // default; callers may opt into a `64×64` app icon slot via `.icon(...)` / `.icon_slot(...)`.
            icon: None,
            icon_slot: None,
            accessory: None,
            actions: Vec::new(),
            show_overlay: false,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            shake_offset_x: 0.0,
            on_overlay_press: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Namespaces internal button/slot keys so concurrent modal & inline alerts never collide.
    pub fn key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = Some(prefix.into());
        self
    }

    pub fn layout(mut self, layout: AlertLayout) -> Self {
        self.layout = layout;
        self
    }

    pub fn icon(mut self, glyph: &'static Icon) -> Self {
        self.icon = Some(glyph);
        self.icon_slot = None;
        self
    }

    pub fn no_icon(mut self) -> Self {
        self.icon = None;
        self.icon_slot = None;
        self
    }

    pub fn icon_slot(mut self, slot: El) -> Self {
        self.icon_slot = Some(slot);
        self
    }

    pub fn accessory(mut self, accessory: El) -> Self {
        self.accessory = Some(accessory);
        self
    }

    pub fn action(mut self, action: AlertAction) -> Self {
        self.actions.push(action);
        self
    }

    pub fn actions(mut self, actions: impl IntoIterator<Item = AlertAction>) -> Self {
        self.actions.extend(actions);
        self
    }

    /// Enables the full-container `Miscellaneous/Alerts/Overlay` (`palette.alert_overlay`) backdrop.
    pub fn overlay(mut self, show: bool) -> Self {
        self.show_overlay = show;
        self
    }

    pub fn on_overlay_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.show_overlay = true;
        self.on_overlay_press = Some(Box::new(move |e| e.on_background_press(f)));
        self
    }

    /// Applies horizontal modal-block shake displacement from [`AlertModalShakeState::offset_x_dip`].
    pub fn shake_offset_x(mut self, offset_dip: f32) -> Self {
        self.shake_offset_x = if offset_dip.is_finite() {
            offset_dip
        } else {
            0.0
        };
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    /// Builds the declarative Rune `El` tree for this alert (with optional `palette.alert_overlay`).
    pub fn build(mut self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let use_stacked = self.layout == AlertLayout::Stacked || self.actions.len() > 2;
        let effective_layout = if use_stacked {
            AlertLayout::Stacked
        } else {
            AlertLayout::SideBySide
        };
        let metrics = alert_layout_metrics(effective_layout);

        if self.actions.is_empty() {
            self.actions
                .push(AlertAction::cancel(theme.tr("Cancel", "取消")));
            self.actions
                .push(AlertAction::primary(theme.tr("OK", "好")));
        }

        // Enforce macOS HIG horizontal dual-button order: `[ Cancel / Secondary ]` on LEFT,
        // `[ Primary / Destructive ]` on RIGHT (never placing the primary action button on the left).
        if !use_stacked && self.actions.len() == 2 {
            let left_is_primary = matches!(
                self.actions[0].role,
                AlertActionRole::Primary | AlertActionRole::Destructive
            );
            let right_is_cancel_or_default = matches!(
                self.actions[1].role,
                AlertActionRole::Cancel | AlertActionRole::Default
            );
            if left_is_primary && right_is_cancel_or_default {
                self.actions.swap(0, 1);
            }
        }

        let kp = self.key_prefix.as_deref().unwrap_or("mac-alert");
        // Official `56×56` (`r = 14pt`, `DROP_SHADOW(0, 1, r=2, #000@0.25)`) top-centered app icon.
        let badge = if let Some(slot) = self.icon_slot {
            Some(slot)
        } else {
            self.icon.map(|glyph| {
                let accent = theme.accent_color();
                let top_sheen = el()
                    .pin(Some(1.0), Some(1.0), Some(1.0), None)
                    .h(22.0)
                    .radius(ALERT_ICON_RADIUS_DIP - 1.0)
                    .gradient(Color::WHITE.alpha(0.30), Color::TRANSPARENT)
                    .a11y_hidden();
                el().key(format!("{kp}-icon-badge"))
                    .size(ALERT_ICON_SIZE_DIP, ALERT_ICON_SIZE_DIP)
                    .radius(ALERT_ICON_RADIUS_DIP)
                    .continuous_corners()
                    .center()
                    .gradient(accent, theme.accent_vibrant())
                    .border_gradient(
                        theme.hairline_dip(),
                        Color::WHITE.alpha(0.42),
                        Color::WHITE.alpha(0.10),
                    )
                    .box_shadow(Shadow {
                        x: 0.0,
                        y: 1.0,
                        blur: 2.0,
                        spread: 0.0,
                        color: Color::BLACK.alpha(0.25),
                        inset: false,
                    })
                    .child(top_sheen)
                    .child(icon(glyph, 28.0).color(Color::WHITE))
            })
        };

        let title_style = MacTypography::style(MacTextRole::Headline, true);
        let msg_style = MacTypography::style(MacTextRole::Subheadline, false);
        let msg_color = if theme.high_contrast {
            palette.label_primary
        } else {
            palette.label_secondary
        };
        let has_badge = badge.is_some();
        let copy_align = if has_badge { Align::Center } else { Align::Start };

        // Official `Text` block (`T5-P1-02`): `pad = [0, 6, 2, 6]`, `gap = 10pt`.
        let mut text_block = col()
            .key(format!("{kp}-text"))
            .w_full()
            .pt(0.0)
            .pr(6.0)
            .pb(2.0)
            .pl(6.0)
            .gap(10.0);
        text_block = if has_badge {
            text_block.items_center()
        } else {
            text_block.items_start()
        };
        let text_block = text_block
            .child(
                text(self.title.clone())
                    .font(title_style)
                    .color(palette.label_primary)
                    .align(copy_align)
                    .wrap()
                    .w_full(),
            )
            .child(
                text(self.message.clone())
                    .font(msg_style)
                    .color(msg_color)
                    .align(copy_align)
                    .wrap()
                    .w_full(),
            );

        let mut buttons_wrap = if use_stacked {
            col().key(format!("{kp}-buttons")).w_full().gap(6.0)
        } else {
            row().key(format!("{kp}-buttons")).w_full().gap(8.0)
        };

        for (idx, act) in self.actions.into_iter().enumerate() {
            let btn = build_overlay_button(
                format!("{kp}-btn-{idx}"),
                act.label,
                act.role.to_control_bg_role(),
                act.state,
                metrics.button_height,
                metrics.button_radius,
                ALERT_BUTTON_PX_DIP,
                None,
                false,
                FONT_WEIGHT_MEDIUM,
                theme,
                act.binder,
            );
            let btn = if use_stacked { btn.w_full() } else { btn };
            buttons_wrap = buttons_wrap.child(btn);
        }

        let mut clip_body = col()
            .key(format!("{kp}-body"))
            .w_full()
            .min_h(metrics.min_height)
            .pl(ALERT_PAD_LEFT_DIP)
            .pt(ALERT_PAD_TOP_DIP)
            .pr(ALERT_PAD_RIGHT_DIP)
            .pb(ALERT_PAD_BOTTOM_DIP)
            .items_center()
            .gap(ALERT_GAP_DIP)
            .radius(metrics.corner_radius)
            .continuous_corners()
            .clip_rounded(metrics.corner_radius);

        if let Some(b) = badge {
            clip_body = clip_body.child(b);
        }
        clip_body = clip_body.child(text_block);
        if let Some(acc) = self.accessory {
            clip_body = clip_body.child(acc);
        }
        clip_body = clip_body.child(spacer()).child(buttons_wrap);

        // Keep `.clip_rounded` on inner `clip_body` so outer `box_shadow` stays unclipped.
        // `.hit()` prevents clicks on the alert body from bubbling to modal background-press dismiss.
        // `.instant_changes()` guarantees internal icon, text, and buttons mount at 100% on Frame 0.
        let (tr, enter_anim, exit_anim) =
            panel_overlay_transition(Vec2::new(0.5, 0.5), theme.reduce_motion);
        let mut card = col()
            .role("alertdialog")
            .label(self.title)
            .description(self.message)
            .w(metrics.width)
            .min_h(metrics.min_height)
            .origin(0.5, 0.5)
            .instant_changes()
            .hit()
            .transition(tr)
            .transition_motion(enter_anim, exit_anim);

        if let Some(key) = self.key {
            card = card.key(key);
        }
        if self.shake_offset_x.abs() > 0.01 && !theme.reduce_motion {
            card = card.offset(self.shake_offset_x, 0.0);
        }

        // Tier 4 `SystemAlert` (UltraThick near-solid): `blur_sigma = 42 px`, Dark
        // `rgba(42,42,48,0.94)` / Light `rgba(250,250,252,0.96)`, fixed at 100% from Frame 0.
        card = apply_density_glass(
            card,
            OpticalDensityTier::SystemAlert,
            metrics.corner_radius,
            None,
            theme,
        );
        if self.shadow_margin > 0.0 && self.shadow_margin < 60.0 {
            card = apply_elevation_shadow(card, FloatingElevation::Panel, theme.dark);
        } else {
            // Large two-layer macOS window shadow: ambient `(0, 18) blur = 44 DIP (sigma = 22)`
            // + crisp contact layer `(0, 2) blur = 8 DIP (sigma = 4)`.
            card = card
                .box_shadow(Shadow::core_animation(
                    0.0,
                    18.0,
                    22.0,
                    Color::BLACK.alpha(if theme.dark { 0.56 } else { 0.28 }),
                ))
                .box_shadow(Shadow::core_animation(
                    0.0,
                    2.0,
                    4.0,
                    Color::BLACK.alpha(if theme.dark { 0.36 } else { 0.14 }),
                ));
        }
        card = card.child(clip_body);

        let card_wrapped = if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        };

        if self.show_overlay {
            // Official `Miscellaneous/Alerts/Overlay` (`palette.alert_overlay`, ZERO blur!).
            let base_scrim = palette.alert_overlay;
            let scrim_fill = if theme.high_contrast {
                base_scrim.alpha((base_scrim.a + 0.12).min(0.85))
            } else {
                base_scrim
            };
            let mut scrim = el()
                .key("mac-alert-overlay")
                .w_full()
                .h_full()
                .fill(scrim_fill)
                .center()
                .transition(Transition::none())
                .motion(Spring::NONE);
            if let Some(on_scrim) = self.on_overlay_press {
                scrim = on_scrim(scrim);
            }
            scrim.child(card_wrapped)
        } else {
            card_wrapped
        }
    }
}

// ---------------------------------------------------------------------------
// MacSheet & SPRING_SHEET Drop/Rise + Nested Depth Helpers
// ---------------------------------------------------------------------------

/// Returns the official Rune [`Transition`] for a macOS modal sheet sliding down flush from
/// `titlebar_height` at locked Frame-0 material opacity (`1.0`, collapsing spatial slide under
/// `Reduce Motion`).
pub fn sheet_transition(reduce_motion: bool) -> Transition {
    sheet_overlay_transition(reduce_motion).0
}

/// Deterministic spring driver for modal [`MacSheet`] drop/rise animations (`SPRING_SHEET`,
/// `scale = 0.94 -> 1.0`, `translate_y = -12 -> 0`, `opacity = 0 -> 1`, parent dim, and nested
/// secondary sheet `scale = 0.96^depth` depth step per `interactions.md` §5.3).
#[derive(Clone, Copy, Debug)]
pub struct SheetMotionState {
    pub open: bool,
    pub drop_distance_dip: f32,
    pub nested_depth: u8,
    progress: AnalyticSpring1D,
}

impl Default for SheetMotionState {
    fn default() -> Self {
        Self::new(false, 12.0)
    }
}

impl SheetMotionState {
    /// Creates a new sheet motion state settled at `open` with vertical travel `drop_distance_dip`.
    pub fn new(open: bool, drop_distance_dip: f32) -> Self {
        let initial = if open { 1.0 } else { 0.0 };
        Self {
            open,
            drop_distance_dip: if drop_distance_dip.is_finite() && drop_distance_dip >= 0.0 {
                drop_distance_dip
            } else {
                12.0
            },
            nested_depth: 0,
            progress: AnalyticSpring1D::normalized(initial),
        }
    }

    /// Configures nested sheet depth (`0` = frontmost sheet, `1+` = parent sheet recessed behind a
    /// secondary modal sheet at `0.96^depth` scale per `interactions.md` §5.3).
    pub const fn with_nested_depth(mut self, depth: u8) -> Self {
        self.nested_depth = depth;
        self
    }

    /// Updates nested depth for a parent sheet when a child modal sheet opens/closes above it.
    pub fn set_nested_depth(&mut self, depth: u8) {
        self.nested_depth = depth;
    }

    /// Targets `open` (dropping from `-drop_distance_dip` to `0.0`), snapping under `reduce_motion`.
    pub fn set_open(&mut self, open: bool, reduce_motion: bool) {
        self.open = open;
        self.progress
            .set_target_with_motion(if open { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Advances the sheet spring by `dt` seconds. Returns `true` if values changed.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> bool {
        self.progress
            .step_with_motion(SPRING_SHEET, dt, reduce_motion)
    }

    /// Normalized openness `[0.0..=1.0]`.
    #[inline]
    pub const fn progress(&self) -> f32 {
        self.progress.pos
    }

    /// Current vertical offset in DIPs (`-drop_distance_dip` closed -> `0.0` settled open).
    #[inline]
    pub fn offset_y_dip(&self) -> f32 {
        -(1.0 - self.progress.pos.clamp(0.0, 1.0)) * self.drop_distance_dip
    }

    /// Current sheet scale combining entrance (`0.94 -> 1.0`) and nested depth (`0.96^depth`).
    /// Returns `1.0` under `reduce_motion`.
    #[inline]
    pub fn scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            return 1.0;
        }
        let p = self.progress.pos.clamp(0.0, 1.0);
        let reveal = SHEET_REVEAL_INITIAL_SCALE + (1.0 - SHEET_REVEAL_INITIAL_SCALE) * p;
        let depth_step = SHEET_NESTED_DEPTH_SCALE.powi(i32::from(self.nested_depth));
        reveal * depth_step
    }

    /// Current sheet opacity `[0.0..=1.0]`.
    #[inline]
    pub fn opacity(&self) -> f32 {
        self.progress.pos.clamp(0.0, 1.0)
    }

    /// Current backdrop scrim opacity `[0.0..=1.0]`.
    #[inline]
    pub fn scrim_opacity(&self) -> f32 {
        self.progress.pos.clamp(0.0, 1.0)
    }

    /// Parent dimming overlay alpha (`#000@0.20 * scrim_opacity()`, boosted when nested).
    #[inline]
    pub fn parent_dim_alpha(&self) -> f32 {
        let base = SHEET_MODAL_OVERLAY_ALPHA * self.scrim_opacity();
        let nested_extra = f32::from(self.nested_depth) * 0.10;
        (base + nested_extra).min(0.60)
    }

    #[inline]
    pub const fn is_settled(&self) -> bool {
        self.progress.settled
    }

    #[inline]
    pub fn spring(&self, reduce_motion: bool) -> Spring {
        MacMotion::resolve(SPRING_SHEET, reduce_motion)
    }
}

/// macOS 27.0.2 modal sheet (`r = 16pt`, full-bleed `0pt` default padding [`SHEET_PADDING_DIP`],
/// Light zero inner border / Dark `1pt #FFF@0.20`, `ShadowElevation::WindowActive`, parent dim &
/// nested `scale = 0.96` depth step).
pub struct MacSheet {
    key: Option<String>,
    title: Option<String>,
    subtitle: Option<String>,
    width: f32,
    height: Option<f32>,
    content_padding: f32,
    nested_depth: u8,
    show_overlay: bool,
    shadow_margin: f32,
    motion_state: Option<SheetMotionState>,
    body: Vec<El>,
    footer: Option<El>,
}

impl Default for MacSheet {
    fn default() -> Self {
        Self::new()
    }
}

impl MacSheet {
    pub fn new() -> Self {
        Self {
            key: None,
            title: None,
            subtitle: None,
            width: 440.0,
            height: None,
            content_padding: SHEET_PADDING_DIP,
            nested_depth: 0,
            show_overlay: false,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            motion_state: None,
            body: Vec::new(),
            footer: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        if width.is_finite() && width > 0.0 {
            self.width = width;
        }
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        if height.is_finite() && height > 0.0 {
            self.height = Some(height);
        }
        self
    }

    /// Overrides inner content padding (default `SHEET_PADDING_DIP = 0.0pt` full-bleed per `T5-P1-03`).
    pub fn content_padding(mut self, padding_dip: f32) -> Self {
        self.content_padding = padding_dip.max(0.0);
        self
    }

    /// Sets nested modal sheet depth (`0` = frontmost, `1+` = recessed behind secondary sheet at
    /// `0.96^depth` scale + parent dim per `interactions.md` §5.3).
    pub fn nested_depth(mut self, depth: u8) -> Self {
        self.nested_depth = depth;
        self
    }

    pub fn overlay(mut self, show: bool) -> Self {
        self.show_overlay = show;
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    pub fn motion_state(mut self, state: SheetMotionState) -> Self {
        self.motion_state = Some(state);
        self
    }

    pub fn child(mut self, child: El) -> Self {
        self.body.push(child);
        self
    }

    pub fn children(mut self, children: impl IntoIterator<Item = El>) -> Self {
        self.body.extend(children);
        self
    }

    pub fn footer(mut self, footer: El) -> Self {
        self.footer = Some(footer);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let pad = self.content_padding;
        let mut inner = col()
            .key("mac-sheet-inner")
            .w_full()
            .padding(pad)
            .gap(if pad > 0.0 { 14.0 } else { 0.0 })
            .radius(SHEET_CORNER_RADIUS_DIP)
            .continuous_corners()
            .clip_rounded(SHEET_CORNER_RADIUS_DIP);
        if self.height.is_some() {
            inner = inner.h_full();
        }

        if self.title.is_some() || self.subtitle.is_some() {
            let mut header = col().key("mac-sheet-header").w_full().gap(4.0);
            if pad <= 0.01 {
                header = header.pt(18.0).px(20.0).pb(12.0);
            }
            if let Some(t) = &self.title {
                header = header.child(
                    text(t.as_str())
                        .font(MacTypography::style(MacTextRole::Title3, true))
                        .color(palette.label_primary),
                );
            }
            if let Some(sub) = &self.subtitle {
                header = header.child(
                    text(sub.as_str())
                        .font(MacTypography::style(MacTextRole::Subheadline, false))
                        .color(palette.label_secondary)
                        .wrap()
                        .w_full(),
                );
            }
            inner = inner.child(header);
        }

        inner = inner.children(self.body);
        if let Some(footer) = self.footer {
            let footer_node = if pad <= 0.01 {
                el().w_full().pt(12.0).px(20.0).pb(20.0).child(footer)
            } else {
                footer
            };
            inner = inner.child(footer_node);
        }

        let effective_depth = self
            .motion_state
            .map_or(self.nested_depth, |ms| ms.nested_depth.max(self.nested_depth));

        // Subtle parent dim curtain over a recessed parent sheet when a secondary sheet sits above.
        if effective_depth > 0 {
            let dim_alpha = (f32::from(effective_depth) * 0.14).min(0.40);
            inner = inner.child(
                el().key("mac-sheet-nested-dim")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .fill(Color::BLACK.alpha(dim_alpha))
                    .a11y_hidden(),
            );
        }

        // Keep `.clip_rounded` on inner `inner` so outer `box_shadow` stays unclipped.
        // `.instant_changes()` guarantees internal header/body/footer mount at 100% on Frame 0.
        let (sheet_tr, sheet_enter, sheet_exit) = sheet_overlay_transition(theme.reduce_motion);
        let mut card = col()
            .role("dialog")
            .w(self.width)
            .radius(SHEET_CORNER_RADIUS_DIP)
            .origin(0.5, 0.0)
            .instant_changes()
            .hit()
            .transition(sheet_tr)
            .transition_motion(sheet_enter, sheet_exit);

        if let Some(key) = self.key {
            card = card.key(key);
        }
        if let Some(title) = self.title {
            card = card.label(title);
        }
        if let Some(h) = self.height {
            card = card.h(h);
        }

        if let Some(ms) = self.motion_state {
            let eff_ms = ms.with_nested_depth(effective_depth);
            let sc = eff_ms.scale(theme.reduce_motion);
            // Never attenuate a newly opening sheet below `1.0` on Frame 0 so Rune keeps
            // `in_layer == false` and renders full Tier-3 frosted backdrop density immediately.
            let layer_alpha = if eff_ms.open {
                OVERLAY_PANEL_ENTER_ALPHA
                    + (1.0 - OVERLAY_PANEL_ENTER_ALPHA) * eff_ms.opacity()
            } else {
                eff_ms.opacity()
            };
            card = card.offset(0.0, eff_ms.offset_y_dip()).opacity(layer_alpha);
            if (sc - 1.0).abs() > 0.001 {
                card = card.scale(sc);
            }
        } else if effective_depth > 0 && !theme.reduce_motion {
            let sc = SHEET_NESTED_DEPTH_SCALE.powi(i32::from(effective_depth));
            card = card.scale(sc);
        }

        let effective_shadow_margin = if self.show_overlay {
            0.0
        } else {
            self.shadow_margin
        };
        card = apply_sheet_surface_and_shadow(card, effective_shadow_margin, theme);
        card = card.child(inner);

        if self.show_overlay {
            // Modal sheet mounts inside Plane A (`y >= titlebar_height`): slide down FLUSH from
            // the top of Plane A (`justify_start` + `items_center`) with `rgba(0,0,0,0.28)` scrim
            // clipped strictly below the titlebar — NEVER dimming titlebar or traffic lights!
            let base_alpha = match self.motion_state {
                Some(ms) if ms.open => {
                    let eff = ms.with_nested_depth(effective_depth);
                    let nested_extra = f32::from(eff.nested_depth) * 0.10;
                    (SHEET_MODAL_OVERLAY_ALPHA + nested_extra).min(0.60)
                }
                Some(ms) => ms.with_nested_depth(effective_depth).parent_dim_alpha(),
                None => SHEET_MODAL_OVERLAY_ALPHA,
            };
            let scrim_alpha = if theme.high_contrast {
                (base_alpha + 0.12).min(0.65)
            } else {
                base_alpha
            };
            col()
                .key("mac-sheet-overlay")
                .w_full()
                .h_full()
                .items_center()
                .justify_start()
                .fill(Color::BLACK.alpha(scrim_alpha))
                .transition(Transition::none())
                .motion(Spring::NONE)
                .child(card)
        } else if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        }
    }
}

// ---------------------------------------------------------------------------
// MacSaveDialog
// ---------------------------------------------------------------------------

/// Official macOS 27.0.2 Save Dialog size presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SaveDialogSize {
    /// Collapsed compact Save sheet (`390 × 318`, `r = 16pt`, `171:9049`).
    #[default]
    Small,
    /// Expanded browser Save sheet (`1000 × 448`, `r = 16pt`, `174:9424` + `4361:10562`).
    Large,
}

impl SaveDialogSize {
    /// Exact official `(width, height)` in DIPs.
    #[inline]
    pub const fn dimensions(self) -> (f32, f32) {
        match self {
            Self::Small => (SAVE_DIALOG_SMALL_W_DIP, SAVE_DIALOG_SMALL_H_DIP),
            Self::Large => (SAVE_DIALOG_LARGE_W_DIP, SAVE_DIALOG_LARGE_H_DIP),
        }
    }
}

/// Deterministic button-width metrics enforcing the macOS 27.0 rule:
/// **Cancel and Save share equal width**, while **Delete** and **New Folder** hug their labels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SaveDialogButtonMetrics {
    pub cancel_width: f32,
    pub save_width: f32,
    pub delete_width: Option<f32>,
    pub button_height: f32,
    pub button_radius: f32,
    pub button_padding_x: f32,
}

fn approx_label_width(label: &str) -> f32 {
    let glyphs: f32 = label
        .chars()
        .map(|c| if u32::from(c) >= 0x2E80 { 13.8 } else { 7.6 })
        .sum();
    (glyphs + SAVE_DIALOG_BUTTON_PX_DIP * 2.0).ceil()
}

/// Computes the exact macOS 27.0 Save Dialog button metrics (`24pt` height, `r = 6pt`, `px = 16pt`,
/// `cancel_width == save_width >= 74pt`, hug-width `delete_width`).
pub fn save_dialog_button_metrics(
    cancel_label: &str,
    save_label: &str,
    delete_label: Option<&str>,
) -> SaveDialogButtonMetrics {
    let equal = approx_label_width(cancel_label)
        .max(approx_label_width(save_label))
        .max(74.0);
    let delete_width = delete_label.map(|lbl| approx_label_width(lbl).max(64.0));
    SaveDialogButtonMetrics {
        cancel_width: equal,
        save_width: equal,
        delete_width,
        button_height: SAVE_DIALOG_BUTTON_H_DIP,
        button_radius: SAVE_DIALOG_BUTTON_RADIUS_DIP,
        button_padding_x: SAVE_DIALOG_BUTTON_PX_DIP,
    }
}

/// macOS 27.0.2 Save Dialog (`Small 390×318` / `Large 1000×448`, `r = 16pt`, `24pt r = 6pt px =
/// 16pt` equal-width Cancel/Save + hug-width New Folder / Delete, `MacSplitView` `210pt` sidebar +
/// 4-col `MacOutlineView` on `Large`, `#000@0.20` modal overlay).
pub struct MacSaveDialog {
    key: Option<String>,
    key_prefix: Option<String>,
    size: SaveDialogSize,
    title: Option<String>,
    description: Option<String>,
    filename: String,
    tags: String,
    file_format: Option<String>,
    location: String,
    save_label: Option<String>,
    cancel_label: Option<String>,
    delete_label: Option<String>,
    new_folder_label: Option<String>,
    show_new_folder: Option<bool>,
    show_overlay: bool,
    shadow_margin: f32,
    filename_field: Option<El>,
    tags_field: Option<El>,
    format_popup: Option<El>,
    location_popup: Option<El>,
    on_toggle_expand: Option<Box<dyn FnOnce(El) -> El>>,
    browser_content: Option<El>,
    on_save: Option<Box<dyn FnOnce(El) -> El>>,
    on_cancel: Option<Box<dyn FnOnce(El) -> El>>,
    on_delete: Option<Box<dyn FnOnce(El) -> El>>,
    on_new_folder: Option<Box<dyn FnOnce(El) -> El>>,
}

impl Default for MacSaveDialog {
    fn default() -> Self {
        Self::new(SaveDialogSize::Small)
    }
}

impl MacSaveDialog {
    pub fn new(size: SaveDialogSize) -> Self {
        Self {
            key: None,
            key_prefix: None,
            size,
            title: None,
            description: None,
            filename: "Untitled.rtf".to_string(),
            tags: String::new(),
            file_format: None,
            location: "Documents".to_string(),
            save_label: None,
            cancel_label: None,
            delete_label: None,
            new_folder_label: None,
            show_new_folder: None,
            show_overlay: false,
            shadow_margin: WINDOW_SHADOW_MARGIN_DIP,
            filename_field: None,
            tags_field: None,
            format_popup: None,
            location_popup: None,
            on_toggle_expand: None,
            browser_content: None,
            on_save: None,
            on_cancel: None,
            on_delete: None,
            on_new_folder: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Namespaces internal slot & button keys so concurrent modal & inline dialogs never collide.
    pub fn key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = Some(prefix.into());
        self
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Sets the `Subheadline/Regular` helper description shown below the title in `Small`.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = filename.into();
        self
    }

    /// Sets the `Tags` field content shown in the `Small` and `Large` form header.
    pub fn tags(mut self, tags: impl Into<String>) -> Self {
        self.tags = tags.into();
        self
    }

    /// Sets the selected `File Format` popup value (default `"Rich Text Document"`).
    pub fn file_format(mut self, format: impl Into<String>) -> Self {
        self.file_format = Some(format.into());
        self
    }

    pub fn location(mut self, location: impl Into<String>) -> Self {
        self.location = location.into();
        self
    }

    pub fn save_label(mut self, label: impl Into<String>) -> Self {
        self.save_label = Some(label.into());
        self
    }

    pub fn cancel_label(mut self, label: impl Into<String>) -> Self {
        self.cancel_label = Some(label.into());
        self
    }

    /// Shows a hug-width leading destructive `Delete` button when `Some(...)`.
    pub fn delete_label(mut self, label: impl Into<String>) -> Self {
        self.delete_label = Some(label.into());
        self
    }

    /// Sets or overrides the leading `New Folder` button label (shown by default on `Large`).
    pub fn new_folder_label(mut self, label: impl Into<String>) -> Self {
        self.new_folder_label = Some(label.into());
        self.show_new_folder = Some(true);
        self
    }

    /// Explicitly shows or hides the `New Folder` button (defaults to `true` on `Large`, `false`
    /// on `Small`).
    pub fn show_new_folder(mut self, show: bool) -> Self {
        self.show_new_folder = Some(show);
        self
    }

    pub fn overlay(mut self, show: bool) -> Self {
        self.show_overlay = show;
        self
    }

    pub fn shadow_margin(mut self, margin_dip: f32) -> Self {
        self.shadow_margin = if margin_dip.is_finite() {
            margin_dip.max(0.0)
        } else {
            0.0
        };
        self
    }

    pub fn no_shadow_margin(mut self) -> Self {
        self.shadow_margin = 0.0;
        self
    }

    /// Injects a live interactive [`crate::controls::MacTextField`] for the `Save As:` row.
    pub fn filename_field(mut self, field: El) -> Self {
        self.filename_field = Some(field);
        self
    }

    /// Injects a live interactive [`crate::controls::MacTextField`] for the `Tags:` row.
    pub fn tags_field(mut self, field: El) -> Self {
        self.tags_field = Some(field);
        self
    }

    /// Injects a live interactive [`crate::controls::MacPopUpButton`] for the `File Format:` row.
    pub fn format_popup(mut self, popup: El) -> Self {
        self.format_popup = Some(popup);
        self
    }

    /// Injects a live interactive [`crate::controls::MacPopUpButton`] for the `Where:` row.
    pub fn location_popup(mut self, popup: El) -> Self {
        self.location_popup = Some(popup);
        self
    }

    /// Wires the disclosure chevron beside `Where:` to toggle `Small <-> Large` dialog size.
    pub fn on_toggle_expand<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_toggle_expand = Some(Box::new(move |e| e.hit().on_press(f)));
        self
    }

    /// Custom directory/file browser slot shown in the body (especially [`SaveDialogSize::Large`]).
    pub fn browser_content(mut self, content: El) -> Self {
        self.browser_content = Some(content);
        self
    }

    pub fn on_save<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_save = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_cancel<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_cancel = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_delete<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.on_delete = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn on_new_folder<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.show_new_folder = Some(true);
        self.on_new_folder = Some(Box::new(move |e| e.on_press(f)));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let palette = theme.palette();
        let hairline = theme.hairline_dip();
        let (w, h) = self.size.dimensions();
        let title_str = self
            .title
            .unwrap_or_else(|| theme.tr("Save Document", "存储文稿").to_string());
        let desc_str = self.description.unwrap_or_else(|| {
            theme
                .tr(
                    "Enter a name and choose a location to save this file.",
                    "输入文件名并选择此文件的存储位置。",
                )
                .to_string()
        });
        let format_str = self
            .file_format
            .unwrap_or_else(|| theme.tr("Rich Text Document", "多信息文本文稿").to_string());
        let cancel_str = self
            .cancel_label
            .unwrap_or_else(|| theme.tr("Cancel", "取消").to_string());
        let save_str = self
            .save_label
            .unwrap_or_else(|| theme.tr("Save", "存储").to_string());
        let new_folder_visible = self
            .show_new_folder
            .unwrap_or(self.size == SaveDialogSize::Large);
        let new_folder_str = self
            .new_folder_label
            .unwrap_or_else(|| theme.tr("New Folder", "新建文件夹").to_string());
        let btn_metrics = save_dialog_button_metrics(
            &cancel_str,
            &save_str,
            self.delete_label.as_deref(),
        );

        let body_style = MacTypography::style(MacTextRole::Body, false);
        let sub_style = MacTypography::style(MacTextRole::Subheadline, false);
        // Official `Small` right-aligned form labels: `13pt Medium (510) lh 14`, `ls = -2%` (`-0.26`).
        let form_label_tight = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            line_height: 14.0,
            ..body_style
        }
        .tracking(-0.26);
        let form_label_normal = TextStyle {
            weight: FONT_WEIGHT_MEDIUM,
            line_height: 14.0,
            ..body_style
        };

        let field_bg = if theme.reduce_transparency {
            theme.surface_fill()
        } else if theme.dark {
            Color::BLACK.alpha(0.28)
        } else {
            Color::WHITE
        };
        let field_border = if theme.high_contrast {
            palette.label_secondary
        } else if theme.dark {
            Color::WHITE.alpha(0.14)
        } else {
            Color::BLACK.alpha(0.14)
        };
        let popup_bg = if theme.reduce_transparency {
            theme.surface_fill()
        } else if theme.dark {
            Color::WHITE.alpha(0.10)
        } else {
            Color::BLACK.alpha(0.06)
        };

        let make_focused_field = |value: String, field_w: f32| {
            let inner = row()
                .w(field_w)
                .h(24.0)
                .px(8.0)
                .gap(2.0)
                .center_y()
                .radius(6.0)
                .continuous_corners()
                .fill(field_bg)
                .border(hairline, field_border)
                .child(
                    text(value)
                        .font(body_style)
                        .color(palette.label_primary)
                        .truncate(),
                )
                .child(
                    el().w(1.5)
                        .h(16.0)
                        .radius(1.0)
                        .fill(theme.accent_color())
                        .a11y_hidden(),
                );
            apply_focus_ring_state(inner, true, Some(6.0), theme)
        };

        let make_plain_field = |value: String, placeholder: &str, field_w: f32| {
            let is_empty = value.is_empty();
            row()
                .w(field_w)
                .h(24.0)
                .px(8.0)
                .center_y()
                .radius(6.0)
                .continuous_corners()
                .fill(field_bg)
                .border(hairline, field_border)
                .child(
                    text(if is_empty {
                        placeholder.to_string()
                    } else {
                        value
                    })
                    .font(body_style)
                    .color(if is_empty {
                        palette.label_tertiary
                    } else {
                        palette.label_primary
                    })
                    .truncate(),
                )
        };

        let make_popup = |leading_icon: Option<&'static Icon>, label: String, popup_w: f32| {
            let mut pill = row()
                .w(popup_w)
                .h(24.0)
                .px(8.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .continuous_corners()
                .fill(popup_bg);
            if let Some(ic) = leading_icon {
                pill = pill.child(icon(ic, 13.0).color(theme.accent_color()));
            }
            pill = pill
                .child(
                    text(label)
                        .font(body_style)
                        .color(palette.label_primary)
                        .truncate()
                        .grow(1.0),
                )
                .child(icon(&MacIcon::CHEVRON_UP_DOWN, 10.5).color(palette.label_secondary));
            if theme.high_contrast {
                pill = pill.border(hairline, field_border);
            }
            pill
        };

        let make_disclosure_btn = |expanded: bool| {
            let mut btn = row()
                .size(24.0, 24.0)
                .center()
                .radius(6.0)
                .continuous_corners()
                .fill(popup_bg)
                .child(
                    icon(
                        if expanded {
                            &MacIcon::CHEVRON_UP
                        } else {
                            &MacIcon::CHEVRON_DOWN
                        },
                        10.5,
                    )
                    .color(palette.label_secondary),
                );
            if theme.high_contrast {
                btn = btn.border(hairline, field_border);
            }
            btn
        };

        let kp = self.key_prefix.as_deref().unwrap_or("mac-save-dialog");
        // Shared `56pt` footer (`pt=12, px=20, pb=20`, `gap=8`, `24pt r=6 px=16` buttons, `T5-P0-03`).
        let mut footer = row()
            .key(format!("{kp}-footer"))
            .w_full()
            .h(56.0)
            .pt(12.0)
            .px(20.0)
            .pb(20.0)
            .gap(8.0)
            .center_y();

        if new_folder_visible {
            footer = footer.child(build_overlay_button(
                format!("{kp}-new-folder"),
                new_folder_str,
                ControlBgRole::Bordered,
                ControlState::Rest,
                btn_metrics.button_height,
                btn_metrics.button_radius,
                btn_metrics.button_padding_x,
                None,
                true,
                FONT_WEIGHT_MEDIUM,
                theme,
                self.on_new_folder,
            ));
        }

        if let Some(del_label) = self.delete_label {
            footer = footer.child(build_overlay_button(
                format!("{kp}-delete"),
                del_label,
                ControlBgRole::Destructive,
                ControlState::Rest,
                btn_metrics.button_height,
                btn_metrics.button_radius,
                btn_metrics.button_padding_x,
                None,
                true,
                FONT_WEIGHT_MEDIUM,
                theme,
                self.on_delete,
            ));
        }

        let cancel_btn = build_overlay_button(
            format!("{kp}-cancel"),
            cancel_str,
            ControlBgRole::Bordered,
            ControlState::Rest,
            btn_metrics.button_height,
            btn_metrics.button_radius,
            btn_metrics.button_padding_x,
            Some(btn_metrics.cancel_width),
            false,
            FONT_WEIGHT_MEDIUM,
            theme,
            self.on_cancel,
        );
        let save_btn = build_overlay_button(
            format!("{kp}-save"),
            save_str,
            ControlBgRole::Prominent,
            ControlState::Rest,
            btn_metrics.button_height,
            btn_metrics.button_radius,
            btn_metrics.button_padding_x,
            Some(btn_metrics.save_width),
            false,
            FONT_WEIGHT_MEDIUM,
            theme,
            self.on_save,
        );
        footer = footer.child(spacer()).child(cancel_btn).child(save_btn);

        let inner_body = match self.size {
            SaveDialogSize::Small => {
                // Official `Save Dialog - Small` (`390×318`, `171:9049`, `T5-P0-04`):
                // Clean 2-col layout (`pad = [20, 40, 10, 40]`, `80pt` right-aligned labels +
                // `223pt` controls: `Save As`, `Tags`, `File Format`, `Where`).
                let header_block = col()
                    .w_full()
                    .pl(87.0)
                    .pb(6.0)
                    .gap(6.0)
                    .child(
                        text(title_str.clone())
                            .font(MacTypography::style(MacTextRole::Headline, false))
                            .color(palette.label_primary)
                            .truncate(),
                    )
                    .child(
                        text(desc_str)
                            .font(sub_style)
                            .color(palette.label_primary)
                            .wrap()
                            .w_full(),
                    );

                let label_slot = |lbl: &str, style: TextStyle| {
                    row()
                        .w(81.0)
                        .h(24.0)
                        .justify_end()
                        .center_y()
                        .child(text(lbl).font(style).color(palette.label_secondary))
                };

                let save_as_el = self
                    .filename_field
                    .unwrap_or_else(|| make_focused_field(self.filename, 223.0));
                let tags_el = self.tags_field.unwrap_or_else(|| {
                    make_plain_field(self.tags, theme.tr("Add Tags…", "添加标签…"), 223.0)
                });
                let format_el = self
                    .format_popup
                    .unwrap_or_else(|| make_popup(None, format_str, 223.0));
                let where_el = self
                    .location_popup
                    .unwrap_or_else(|| make_popup(Some(&MacIcon::FOLDER), self.location, 191.0));
                let mut disc_btn = make_disclosure_btn(false);
                if let Some(toggle) = self.on_toggle_expand {
                    disc_btn = toggle(disc_btn);
                }

                let save_as_row = row()
                    .key(format!("{kp}-filename-row"))
                    .w_full()
                    .min_h(24.0)
                    .gap(6.0)
                    .center_y()
                    .child(label_slot(theme.tr("Save As:", "存储为："), form_label_tight))
                    .child(save_as_el);

                let tags_row = row()
                    .key(format!("{kp}-tags-row"))
                    .w_full()
                    .min_h(24.0)
                    .gap(6.0)
                    .center_y()
                    .child(label_slot(theme.tr("Tags:", "标签："), form_label_tight))
                    .child(tags_el);

                let format_row = row()
                    .key(format!("{kp}-format-row"))
                    .w_full()
                    .min_h(24.0)
                    .gap(6.0)
                    .center_y()
                    .child(label_slot(
                        theme.tr("File Format:", "文件格式："),
                        form_label_tight,
                    ))
                    .child(format_el);

                let where_row = row()
                    .key(format!("{kp}-where-row"))
                    .w_full()
                    .min_h(24.0)
                    .gap(6.0)
                    .center_y()
                    .child(label_slot(theme.tr("Where:", "位置："), form_label_normal))
                    .child(
                        row()
                            .w(223.0)
                            .gap(8.0)
                            .center_y()
                            .child(where_el)
                            .child(disc_btn),
                    );

                let top_section = col()
                    .key(format!("{kp}-top-section"))
                    .w_full()
                    .grow(1.0)
                    .pt(20.0)
                    .pr(40.0)
                    .pb(10.0)
                    .pl(40.0)
                    .gap(12.0)
                    .child(header_block)
                    .child(save_as_row)
                    .child(tags_row)
                    .child(format_row)
                    .child(where_row);

                col()
                    .w_full()
                    .h_full()
                    .radius(SAVE_DIALOG_CORNER_RADIUS_DIP)
                    .continuous_corners()
                    .clip_rounded(SAVE_DIALOG_CORNER_RADIUS_DIP)
                    .child(top_section)
                    .child(footer)
            }
            SaveDialogSize::Large => {
                // Official `Save Dialog - Large` (`1000×448`, `174:9424` + `4361:10562`, `T5-P0-04`):
                // Full-height `210pt` `MacSplitView::save_dialog()` dual-blur sidebar + `790pt`
                // trailing pane (centered `Save As / Tags` + 3-zone toolbar + 4-col `MacOutlineView`
                // + `56pt` footer with `New Folder`).
                let sidebar_toggle_btn = apply_liquid_glass_with_spec(
                    row()
                        .key("mac-save-dialog-sidebar-toggle")
                        .size(36.0, 36.0)
                        .center()
                        .child(icon(&MacIcon::SIDEBAR_LEFT, 14.0).color(palette.label_primary)),
                    theme,
                    GlassTier::Small,
                    18.0,
                    None,
                    1.0,
                );

                let sb_top_chrome = row()
                    .w_full()
                    .h(52.0)
                    .px(14.0)
                    .center_y()
                    .justify_between()
                    .child(
                        MacTrafficLights::new()
                            .key("mac-save-dialog-traffic-lights")
                            .window_active(true)
                            .build(theme),
                    )
                    .child(sidebar_toggle_btn);

                let sb_sec_style = TextStyle {
                    weight: FONT_WEIGHT_BOLD,
                    ..MacTypography::style(MacTextRole::Caption1, true)
                };
                let sb_item_style = TextStyle {
                    weight: FONT_WEIGHT_MEDIUM,
                    ..sub_style
                };

                let sb_section = |title: &str| {
                    row()
                        .w_full()
                        .h(22.0)
                        .px(14.0)
                        .items_end()
                        .pb(2.0)
                        .child(text(title).font(sb_sec_style).color(palette.label_tertiary))
                };

                let sb_row = |ic: &'static Icon, label: &str, selected: bool| {
                    let pill_bg = if selected {
                        if theme.dark {
                            Color::WHITE.alpha(0.14)
                        } else {
                            Color::BLACK.alpha(0.08)
                        }
                    } else {
                        Color::TRANSPARENT
                    };
                    row()
                        .w_full()
                        .h(24.0)
                        .px(10.0)
                        .child(
                            row()
                                .w_full()
                                .h(24.0)
                                .px(8.0)
                                .gap(6.0)
                                .center_y()
                                .radius(8.0)
                                .continuous_corners()
                                .fill(pill_bg)
                                .child(icon(ic, 12.0).color(if selected {
                                    theme.accent_color()
                                } else {
                                    palette.label_secondary
                                }))
                                .child(
                                    text(label)
                                        .font(sb_item_style)
                                        .color(palette.label_primary)
                                        .truncate(),
                                ),
                        )
                };

                let sb_tag_row = |label: &str, dot: Color| {
                    row()
                        .w_full()
                        .h(24.0)
                        .px(18.0)
                        .gap(8.0)
                        .center_y()
                        .child(el().size(9.0, 9.0).radius(4.5).fill(dot).a11y_hidden())
                        .child(
                            text(label)
                                .font(sb_item_style)
                                .color(palette.label_primary)
                                .truncate(),
                        )
                };

                let sidebar_content = col()
                    .key("mac-save-dialog-sidebar")
                    .w_full()
                    .h_full()
                    .pb(12.0)
                    .gap(1.0)
                    .child(sb_top_chrome)
                    .child(sb_section(theme.tr("Favorites", "个人收藏")))
                    .child(sb_row(
                        &MacIcon::REFRESH,
                        theme.tr("Recents", "最近项目"),
                        false,
                    ))
                    .child(sb_row(&MacIcon::STAR, theme.tr("Desktop", "桌面"), false))
                    .child(sb_row(
                        &MacIcon::FOLDER,
                        theme.tr("Documents", "文稿"),
                        true,
                    ))
                    .child(sb_row(&MacIcon::DOC, theme.tr("Downloads", "下载"), false))
                    .child(sb_section(theme.tr("Locations", "位置")))
                    .child(sb_row(&MacIcon::SPARKLES, "iCloud Drive", false))
                    .child(sb_row(&MacIcon::FOLDER, "Macintosh HD", false))
                    .child(sb_section(theme.tr("Tags", "标签")))
                    .child(sb_tag_row(
                        theme.tr("Red", "红色"),
                        MacAccent::Red.color(theme.dark, theme.high_contrast),
                    ))
                    .child(sb_tag_row(
                        theme.tr("Blue", "蓝色"),
                        MacAccent::Blue.color(theme.dark, theme.high_contrast),
                    ));

                let save_as_el_lg = self
                    .filename_field
                    .unwrap_or_else(|| make_focused_field(self.filename, 330.0));
                let tags_el_lg = self.tags_field.unwrap_or_else(|| {
                    make_plain_field(self.tags, theme.tr("Add Tags…", "添加标签…"), 330.0)
                });
                let where_el_lg = self
                    .location_popup
                    .unwrap_or_else(|| make_popup(Some(&MacIcon::FOLDER), self.location, 184.0));
                let mut disc_btn_lg = make_disclosure_btn(true);
                if let Some(toggle) = self.on_toggle_expand {
                    disc_btn_lg = toggle(disc_btn_lg);
                }

                // Top centered form header (`Save As` + `Tags`).
                let save_as_row = row()
                    .key(format!("{kp}-filename-row"))
                    .w(410.0)
                    .min_h(24.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        row()
                            .w(72.0)
                            .justify_end()
                            .child(
                                text(theme.tr("Save As:", "存储为："))
                                    .font(form_label_tight)
                                    .color(palette.label_secondary),
                            ),
                    )
                    .child(save_as_el_lg);

                let tags_row = row()
                    .key(format!("{kp}-tags-row"))
                    .w(410.0)
                    .min_h(24.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        row()
                            .w(72.0)
                            .justify_end()
                            .child(
                                text(theme.tr("Tags:", "标签："))
                                    .font(form_label_tight)
                                    .color(palette.label_secondary),
                            ),
                    )
                    .child(tags_el_lg);

                // 3-zone Browser Toolbar: Left (Back/Forward + View/Sort), Center (`Where` +
                // collapse), Right (`168×24 r=8` Search).
                let nav_seg = row()
                    .w(48.0)
                    .h(24.0)
                    .radius(6.0)
                    .continuous_corners()
                    .fill(popup_bg)
                    .center_y()
                    .child(
                        row()
                            .w(23.5)
                            .h(24.0)
                            .center()
                            .child(icon(&MacIcon::CHEVRON_LEFT, 10.0).color(palette.label_secondary)),
                    )
                    .child(
                        el().w(hairline)
                            .h(14.0)
                            .fill(palette.table_column_separator)
                            .a11y_hidden(),
                    )
                    .child(
                        row()
                            .w(23.5)
                            .h(24.0)
                            .center()
                            .child(icon(&MacIcon::CHEVRON_RIGHT, 10.0).color(palette.label_tertiary)),
                    );

                let view_sort = row()
                    .w(67.0)
                    .h(24.0)
                    .px(8.0)
                    .gap(6.0)
                    .radius(6.0)
                    .continuous_corners()
                    .fill(popup_bg)
                    .center()
                    .child(icon(&MacIcon::SLIDERS_HORIZONTAL, 12.0).color(palette.label_primary))
                    .child(icon(&MacIcon::CHEVRON_DOWN, 9.0).color(palette.label_secondary));

                let toolbar_left = row().gap(8.0).center_y().child(nav_seg).child(view_sort);
                let toolbar_center = row()
                    .key(format!("{kp}-where-row"))
                    .gap(8.0)
                    .center_y()
                    .child(where_el_lg)
                    .child(disc_btn_lg);

                let toolbar_search = row()
                    .key(format!("{kp}-search"))
                    .w(168.0)
                    .h(24.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(8.0)
                    .continuous_corners()
                    .fill(field_bg)
                    .border(hairline, field_border)
                    .child(icon(&MacIcon::SEARCH, 11.5).color(palette.label_tertiary))
                    .child(
                        text(theme.tr("Search", "搜索"))
                            .font(body_style)
                            .color(palette.label_tertiary),
                    );

                let toolbar_strip = row()
                    .key(format!("{kp}-toolbar"))
                    .w_full()
                    .h(24.0)
                    .center_y()
                    .justify_between()
                    .child(toolbar_left)
                    .child(toolbar_center)
                    .child(toolbar_search);

                let top_area = col()
                    .w_full()
                    .pt(14.0)
                    .px(18.0)
                    .pb(10.0)
                    .gap(8.0)
                    .items_center()
                    .child(save_as_row)
                    .child(tags_row)
                    .child(toolbar_strip);

                // Middle 4-column `MacOutlineView` (`Name`, `Date Modified`, `Size`, `Kind`).
                let file_browser = if let Some(custom) = self.browser_content {
                    custom.w_full().grow(1.0).min_h(0.0)
                } else {
                    let outline = MacOutlineView::new()
                        .key("mac-save-dialog-filelist")
                        .column(MacTableColumn::new("name", theme.tr("Name", "名称")).flex(2.0).sortable(true))
                        .column(
                            MacTableColumn::new("modified", theme.tr("Date Modified", "修改日期"))
                                .width(148.0),
                        )
                        .column(
                            MacTableColumn::new("size", theme.tr("Size", "大小"))
                                .width(84.0)
                                .align(Align::End),
                        )
                        .column(MacTableColumn::new("kind", theme.tr("Kind", "种类")).width(136.0))
                        .sort("name", SortDirection::Ascending)
                        .root(
                            MacOutlineNode::new("dlg-f0", "Design Assets")
                                .thumbnail(mac_table_thumbnail_icon(
                                    &MacIcon::FOLDER,
                                    theme.accent_color(),
                                    theme,
                                ))
                                .expanded(true)
                                .cells(vec![
                                    MacTableCell::text("Today, 14:20"),
                                    MacTableCell::tabular("--"),
                                    MacTableCell::text("Folder"),
                                ])
                                .child(
                                    MacOutlineNode::new("dlg-f0-a", "LiquidGlass.fig")
                                        .thumbnail(mac_table_thumbnail_icon(
                                            &MacIcon::DOC,
                                            MacAccent::Purple.color(theme.dark, theme.high_contrast),
                                            theme,
                                        ))
                                        .selected(true)
                                        .cells(vec![
                                            MacTableCell::text("Today, 13:05"),
                                            MacTableCell::tabular("48.2 MB"),
                                            MacTableCell::text("Figma Document"),
                                        ]),
                                ),
                        )
                        .root(
                            MacOutlineNode::new("dlg-f1", "Release Notes.md")
                                .thumbnail(mac_table_thumbnail_icon(
                                    &MacIcon::DOC,
                                    palette.label_secondary,
                                    theme,
                                ))
                                .cells(vec![
                                    MacTableCell::text("Yesterday, 19:42"),
                                    MacTableCell::tabular("18 KB"),
                                    MacTableCell::text("Markdown"),
                                ]),
                        )
                        .root(
                            MacOutlineNode::new("dlg-f2", "Quarterly Report.rtf")
                                .thumbnail(mac_table_thumbnail_icon(
                                    &MacIcon::DOC,
                                    MacAccent::Blue.color(theme.dark, theme.high_contrast),
                                    theme,
                                ))
                                .cells(vec![
                                    MacTableCell::text("Nov 26, 09:15"),
                                    MacTableCell::tabular("244 KB"),
                                    MacTableCell::text(format_str),
                                ]),
                        )
                        .min_visible_rows(9)
                        .build(theme);

                    el().key("mac-save-dialog-browser")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .clip_rounded(0.0)
                        .border_sides(
                            [hairline, 0.0, hairline, 0.0],
                            palette.table_column_separator,
                        )
                        .child(outline)
                };

                let trailing_pane = col()
                    .w_full()
                    .h_full()
                    .child(top_area)
                    .child(file_browser)
                    .child(footer);

                MacSplitView::save_dialog()
                    .key(format!("{kp}-split"))
                    .size(w, h)
                    .corner_radius(SAVE_DIALOG_CORNER_RADIUS_DIP)
                    .resizable(false)
                    .sidebar(sidebar_content)
                    .content(trailing_pane)
                    .build(theme)
            }
        };

        // Keep `.clip_rounded` strictly on inner `inner_body` so outer `box_shadow` stays unclipped.
        // Pre-composited Frame-0 entrance: locked 1.0 whole-layer opacity + 110 ms micro-scale
        // (`0.96 -> 1.0`) on Tier-3 `ModalPanelAndSheet` material (0.0% sharp glyph bleed).
        let (dlg_tr, dlg_enter, dlg_exit) =
            panel_overlay_transition(Vec2::new(0.5, 0.5), theme.reduce_motion);
        let mut card = col()
            .role("dialog")
            .label(title_str)
            .size(w, h)
            .radius(SAVE_DIALOG_CORNER_RADIUS_DIP)
            .continuous_corners()
            .origin(0.5, 0.5)
            .instant_changes()
            .hit()
            .transition(dlg_tr)
            .transition_motion(dlg_enter, dlg_exit);

        if let Some(key) = self.key {
            card = card.key(key);
        }

        // Tier 3 `ModalPanelAndSheet`: fixed 36px blur sigma, Dark rgba(36,36,42,0.88) /
        // Light rgba(248,248,250,0.91) at 100% density from Frame 0.
        card = apply_density_glass(
            card,
            OpticalDensityTier::ModalPanelAndSheet,
            SAVE_DIALOG_CORNER_RADIUS_DIP,
            None,
            theme,
        );
        if self.shadow_margin > 0.0 && self.shadow_margin < 60.0 {
            card = apply_elevation_shadow(card, FloatingElevation::Panel, theme.dark);
        } else {
            card = apply_elevation_shadow_level(card, theme, ShadowElevation::WindowActive);
        }
        card = card.child(inner_body);

        let wrapped = if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        };

        if self.show_overlay {
            let scrim_a = if theme.high_contrast {
                0.38
            } else {
                SHEET_MODAL_OVERLAY_ALPHA
            };
            el().key("mac-save-dialog-overlay")
                .w_full()
                .h_full()
                .fill(Color::BLACK.alpha(scrim_a))
                .center()
                .transition(Transition::none())
                .motion(Spring::NONE)
                .child(wrapped)
        } else {
            wrapped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Cx, Env, Runtime};

    #[test]
    fn alert_layouts_and_dimensions_match_macos27_spec() {
        let sbs = alert_layout_metrics(AlertLayout::SideBySide);
        assert_eq!(
            (sbs.width, sbs.min_height, sbs.corner_radius),
            (260.0, 152.0, ALERT_CORNER_RADIUS_DIP)
        );
        assert!((sbs.corner_radius - 34.0).abs() < 1e-3);
        assert!(!sbs.stacked_buttons);
        assert_eq!((sbs.button_height, sbs.button_radius), (32.0, 100.0));

        let stk = alert_layout_metrics(AlertLayout::Stacked);
        assert_eq!(
            (stk.width, stk.min_height, stk.corner_radius),
            (260.0, 216.0, ALERT_CORNER_RADIUS_DIP)
        );
        assert!(stk.stacked_buttons);
        assert_eq!((stk.button_height, stk.button_radius), (28.0, 100.0));

        // Verify damped modal shake (`4px`, `180ms`) & `reduce_motion` suppression.
        let mut shake = AlertModalShakeState::new();
        shake.trigger(false);
        assert!(shake.is_active());
        assert!(shake.step(0.015, false));
        assert!(shake.offset_x_dip(false).abs() > 0.1);
        assert_eq!(shake.offset_x_dip(true), 0.0);
        assert!(!shake.step(0.20, false));
        assert!(!shake.is_active());
        assert_eq!(shake.offset_x_dip(false), 0.0);

        fn view(stacked: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::dark();
            col().w_full().h_full().center().child(
                MacAlert::new("Delete item?", "This action cannot be undone.")
                    .key("alert-card")
                    .no_shadow_margin()
                    .layout(if *stacked {
                        AlertLayout::Stacked
                    } else {
                        AlertLayout::SideBySide
                    })
                    .action(AlertAction::cancel("Cancel"))
                    .action(AlertAction::destructive("Delete"))
                    .build(&theme),
            )
        }

        let mut rt = Runtime::new(false, view, (400.0, 400.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let (card_sbs, _) = rt.presented("alert-card").expect("sbs alert");
        let (b0, _) = rt.presented("mac-alert-btn-0").expect("btn0");
        let (b1, _) = rt.presented("mac-alert-btn-1").expect("btn1");
        assert!((card_sbs[2] - 260.0).abs() < 1.0);
        assert!(card_sbs[3] >= 152.0 - 1.0);
        assert!(
            (b0[1] - b1[1]).abs() < 1.0,
            "SideBySide buttons must align on same row"
        );
        assert!(
            (b0[3] - ALERT_BUTTON_SIDE_BY_SIDE_H_DIP).abs() < 1.0,
            "SideBySide buttons must be 32pt tall"
        );

        rt.update(|s, tx| {
            *s = true;
            tx.instant();
        });
        rt.frame(0.0);
        let (card_stk, _) = rt.presented("alert-card").expect("stk alert");
        let (sb0, _) = rt.presented("mac-alert-btn-0").expect("sbtn0");
        let (sb1, _) = rt.presented("mac-alert-btn-1").expect("sbtn1");
        assert!(card_stk[3] >= 216.0 - 1.0);
        assert!(
            (sb0[3] - ALERT_BUTTON_STACKED_H_DIP).abs() < 1.0,
            "Stacked buttons must be 28pt tall"
        );
        assert!(sb1[1] > sb0[1] + 20.0, "Stacked buttons must stack vertically");
    }

    #[test]
    fn sheet_spring_and_save_dialog_button_width_invariants_hold() {
        let mut sheet = SheetMotionState::new(false, 12.0);
        assert_eq!(sheet.offset_y_dip(), -12.0);
        assert_eq!(sheet.opacity(), 0.0);
        assert!((sheet.scale(false) - SHEET_REVEAL_INITIAL_SCALE).abs() < 1e-4);
        assert_eq!(sheet.scale(true), 1.0);
        sheet.set_open(true, false);
        for _ in 0..120 {
            if !sheet.step(1.0 / 120.0, false) {
                break;
            }
        }
        assert!(sheet.is_settled());
        assert!((sheet.offset_y_dip() - 0.0).abs() < 1e-3);
        assert!((sheet.opacity() - 1.0).abs() < 1e-3);
        assert!((sheet.scale(false) - 1.0).abs() < 1e-3);

        // Nested secondary sheet depth step scales recessed parent to `0.96`.
        sheet.set_nested_depth(1);
        assert!((sheet.scale(false) - SHEET_NESTED_DEPTH_SCALE).abs() < 1e-4);
        assert_eq!(sheet.scale(true), 1.0);

        // Reduce motion snaps immediately.
        sheet.set_open(false, true);
        assert!(sheet.is_settled());
        assert_eq!(sheet.offset_y_dip(), -12.0);

        let metrics = save_dialog_button_metrics("Cancel", "Save Document As…", Some("Delete"));
        assert_eq!(metrics.cancel_width, metrics.save_width);
        assert!(metrics.delete_width.unwrap_or(0.0) < metrics.cancel_width);
        assert!((metrics.button_height - 24.0).abs() < 1e-3);
        assert!((metrics.button_radius - 6.0).abs() < 1e-3);
        assert!((metrics.button_padding_x - 16.0).abs() < 1e-3);

        fn dialog_view(large: &bool, _: &mut Cx<bool>) -> El {
            let theme = MacTheme::light();
            col().w_full().h_full().center().child(
                MacSaveDialog::new(if *large {
                    SaveDialogSize::Large
                } else {
                    SaveDialogSize::Small
                })
                .key("save-dlg")
                .no_shadow_margin()
                .save_label("Save Document")
                .cancel_label("Cancel")
                .delete_label("Delete")
                .build(&theme),
            )
        }

        let mut rt = Runtime::new(false, dialog_view, (1100.0, 600.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let (dlg_sm, _) = rt.presented("save-dlg").expect("small dlg");
        assert_eq!((dlg_sm[2].round(), dlg_sm[3].round()), (390.0, 318.0));
        assert!(rt.presented("mac-save-dialog-tags-row").is_some());
        assert!(rt.presented("mac-save-dialog-format-row").is_some());

        let (del_r, _) = rt.presented("mac-save-dialog-delete").expect("del btn");
        let (can_r, _) = rt.presented("mac-save-dialog-cancel").expect("cancel btn");
        let (sav_r, _) = rt.presented("mac-save-dialog-save").expect("save btn");
        assert!(
            (can_r[2] - sav_r[2]).abs() < 1.0,
            "Cancel and Save must have equal width"
        );
        assert!(
            (can_r[3] - 24.0).abs() < 0.5,
            "Save Dialog action buttons must be 24pt tall"
        );
        assert!(del_r[2] < can_r[2], "Delete must hug its short label");

        rt.update(|l, tx| {
            *l = true;
            tx.instant();
        });
        rt.frame(0.0);
        let (dlg_lg, _) = rt.presented("save-dlg").expect("large dlg");
        assert_eq!((dlg_lg[2].round(), dlg_lg[3].round()), (1000.0, 448.0));
        assert!(rt.presented("mac-save-dialog-new-folder").is_some());
        let (sb_lg, _) = rt
            .presented("mac-save-dialog-split-sidebar")
            .expect("210pt split sidebar");
        assert!((sb_lg[2] - 210.0).abs() <= 0.5);

        // Verify MacSheet full-bleed `0pt` default padding (`SHEET_PADDING_DIP`) and overlay backdrop.
        fn sheet_view(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::dark();
            let ms = SheetMotionState::new(true, 12.0);
            MacSheet::new()
                .key("mac-sheet")
                .title("Export Archive")
                .subtitle("Choose destination and compression format.")
                .width(420.0)
                .overlay(true)
                .no_shadow_margin()
                .motion_state(ms)
                .child(el().key("sheet-body-slot").w_full().h(60.0))
                .build(&theme)
        }

        let mut rt_sheet = Runtime::new((), sheet_view, (600.0, 400.0), Env::new(true, 1.5));
        rt_sheet.frame(0.0);
        let (sheet_rect, _) = rt_sheet.presented("mac-sheet").expect("sheet");
        let (slot_rect, _) = rt_sheet.presented("sheet-body-slot").expect("sheet slot");
        assert!((slot_rect[0] - (sheet_rect[0] + SHEET_PADDING_DIP)).abs() < 1.0);
        assert!((slot_rect[2] - (sheet_rect[2] - SHEET_PADDING_DIP * 2.0)).abs() < 1.0);
        assert!(rt_sheet.presented("mac-sheet-overlay").is_some());
    }

    #[test]
    fn batch5_visual_qa_sheets_render_cleanly() {
        use crate::containers::{
            FormLeadingAccessory, FormTrailingAccessory, MacFormBadge, MacFormBadgeSize,
            MacFormRow, MacGroupBox, MacGroupedForm, MacSplitView, MacTable, MacTableCell,
            MacTableColumn, MacTableRow, mac_table_thumbnail_icon,
        };
        use crate::overlays::notification::{MacNotificationBanner, NotificationPresentation};
        use crate::overlays::shell_preview::{
            DockPreviewState, MacDockPreview, MacMenuBarPreview, MenuBarHeightMode,
            MenuBarPolarity,
        };
        use crate::tokens::colors::srgb_rgba;
        use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};

        let Ok(out_dir_raw) = std::env::var("MACOS_KIT_B5_QA_DIR") else {
            return;
        };
        let out_dir = std::path::PathBuf::from(out_dir_raw);
        let _ = std::fs::create_dir_all(&out_dir);

        let gpu = Gpu::test_headless().expect("headless GPU");
        let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let scale = 1.5_f32;

        let mut render_sheet =
            |filename: &str, w: f32, h: f32, dark: bool, view: fn(&(), &mut Cx<()>) -> El| {
                let mut rt = Runtime::new((), view, (w, h), Env::new(dark, scale));
                rt.frame(0.0);
                rt.frame(1.0 / 60.0);
                let pw = (w * scale).round() as u32;
                let ph = (h * scale).round() as u32;
                let target = Offscreen::new(&gpu.device, pw, ph);
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, &mut rt);
                let rgba = target.read(&gpu.device);
                assert!(
                    rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 200),
                    "{filename} must render visible pixels"
                );
                let path = out_dir.join(filename);
                let file = std::fs::File::create(&path).expect("create QA png");
                let mut enc = png::Encoder::new(std::io::BufWriter::new(file), pw, ph);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let mut writer = enc.write_header().expect("png header");
                writer.write_image_data(&rgba).expect("png data");
            };

        // Sheet 1: Light `#F8F7F4` — SaveDialog Small + Large + Alert (SideBySide + 64x64 Icon)
        // + Notification (56pt / 72pt + 32x32 thumb + clipped 312x68 stack) + MenuBar PROLED + Dock 55pt
        fn sheet1_light(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::light();
            let top_row = row()
                .w_full()
                .gap(20.0)
                .items_start()
                .child(
                    MacAlert::new("Archive Workspace?", "All build artifacts remain safely cached on disk.")
                        .layout(AlertLayout::SideBySide)
                        .no_shadow_margin()
                        .action(AlertAction::cancel("Cancel"))
                        .action(AlertAction::primary("Archive"))
                        .build(&theme),
                )
                .child(
                    MacAlert::new("Force Quit App?", "Unsaved document changes may be lost.")
                        .icon(&MacIcon::EXCLAMATION_TRIANGLE)
                        .layout(AlertLayout::Stacked)
                        .no_shadow_margin()
                        .action(AlertAction::destructive("Force Quit"))
                        .action(AlertAction::cancel("Cancel"))
                        .build(&theme),
                )
                .child(
                    MacSaveDialog::new(SaveDialogSize::Small)
                        .title("Save Report")
                        .filename("Quarterly.rtf")
                        .tags("Finance")
                        .delete_label("Delete")
                        .no_shadow_margin()
                        .build(&theme),
                )
                .child(
                    col()
                        .gap(14.0)
                        .child(
                            MacNotificationBanner::new("Build OK", "0 warnings.")
                                .timestamp("now")
                                .build(&theme),
                        )
                        .child(
                            MacNotificationBanner::new(
                                "Snapshots Ready",
                                "Light, Dark and Split captures finished cleanly at 1.5x DPI.",
                            )
                            .timestamp("2m ago")
                            .attachment_thumbnail(&MacIcon::SPARKLES, MacAccent::Purple)
                            .presentation(NotificationPresentation::Stack { count: 3 })
                            .build(&theme),
                        ),
                );

            let shell_row = col()
                .w_full()
                .gap(12.0)
                .child(
                    el().w_full()
                        .h(45.0)
                        .radius(10.0)
                        .continuous_corners()
                        .clip_rounded(10.0)
                        .linear_gradient(
                            1.57,
                            [
                                (0.0, srgb_rgba(24, 52, 118, 1.0)),
                                (1.0, srgb_rgba(88, 36, 128, 1.0)),
                            ],
                        )
                        .child(
                            MacMenuBarPreview::new()
                                .height_mode(MenuBarHeightMode::Notch45)
                                .polarity(MenuBarPolarity::OverDark)
                                .active_item(Some(1))
                                .build(&theme),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .justify_center()
                        .child(
                            MacDockPreview::new(DockPreviewState::default())
                                .hovered_slot(Some(2))
                                .build(&theme),
                        ),
                );

            col()
                .w_full()
                .h_full()
                .padding(24.0)
                .gap(20.0)
                .fill(srgb_rgba(248, 247, 244, 1.0))
                .child(top_row)
                .child(
                    MacSaveDialog::new(SaveDialogSize::Large)
                        .filename("DesignSystem.fig")
                        .tags("Tahoe")
                        .delete_label("Delete")
                        .no_shadow_margin()
                        .build(&theme),
                )
                .child(shell_row)
        }

        // Sheet 2: Dark + Split — MacSplitView, MacTable (28pt + Sticky Hard + GroupTitle + Blank),
        // MacGroupedForm + MacGroupBox, and Dark SaveDialog Large
        fn sheet2_dark(_: &(), _: &mut Cx<()>) -> El {
            let theme = MacTheme::dark();
            let rt_theme = MacTheme::dark().with_reduce_transparency(true);

            let table = MacTable::new()
                .sticky_header_edge(true)
                .column(MacTableColumn::new("name", "Name").flex(1.6).sortable(true))
                .column(MacTableColumn::new("kind", "Kind").width(110.0))
                .column(MacTableColumn::new("size", "Size").width(82.0).align(Align::End))
                .sort("name", SortDirection::Ascending)
                .group_title("Today")
                .row(
                    MacTableRow::new(
                        "qa-r0",
                        vec![
                            MacTableCell::text("split_view.rs"),
                            MacTableCell::text("Rust Source"),
                            MacTableCell::tabular("14.2 KB"),
                        ],
                    )
                    .thumbnail(mac_table_thumbnail_icon(&MacIcon::DOC, theme.accent_color(), &theme))
                    .selected(true),
                )
                .row(
                    MacTableRow::new(
                        "qa-r1",
                        vec![
                            MacTableCell::text("list_table.rs"),
                            MacTableCell::text("Rust Source"),
                            MacTableCell::tabular("32.8 KB"),
                        ],
                    )
                    .thumbnail(mac_table_thumbnail_icon(&MacIcon::DOC, theme.palette().label_secondary, &theme)),
                )
                .min_visible_rows(5)
                .build(&theme);

            let form = MacGroupedForm::new()
                .header("General Settings")
                .row(
                    MacFormRow::new("Wi-Fi")
                        .subtitle("Tahoe-5G")
                        .badge(MacFormBadge::new(&MacIcon::WIFI, MacAccent::Blue.color(true, false)))
                        .trailing_accessory(FormTrailingAccessory::DetailWithChevron("Connected".into())),
                )
                .row(
                    MacFormRow::new("Security")
                        .leading_accessory(FormLeadingAccessory::DisclosureWithSmallIcon {
                            expanded: true,
                            badge: MacFormBadge::new(&MacIcon::LOCK, MacAccent::Green.color(true, false))
                                .size(MacFormBadgeSize::Small),
                        })
                        .trailing_accessory(FormTrailingAccessory::DetailWithInfo("Active".into())),
                )
                .build(&theme);

            let gbox = MacGroupBox::new()
                .title("Storage (0.015 Fill · Zero Border)")
                .child(
                    text("Official Group Box recess without harsh wireframe outlines.")
                        .font(MacTypography::style(MacTextRole::Footnote, false))
                        .color(theme.palette().label_secondary),
                )
                .build(&theme);

            let split = MacSplitView::new()
                .size(640.0, 240.0)
                .corner_radius(14.0)
                .sidebar(
                    col()
                        .w_full()
                        .h_full()
                        .padding(14.0)
                        .gap(6.0)
                        .child(
                            text("240pt Dual-Blur Sidebar")
                                .font(MacTypography::style(MacTextRole::Headline, false))
                                .color(theme.palette().label_primary),
                        ),
                )
                .content(
                    col()
                        .w_full()
                        .h_full()
                        .padding(16.0)
                        .child(table),
                )
                .build(&theme);

            let split_rt = MacSplitView::new()
                .size(460.0, 150.0)
                .corner_radius(14.0)
                .sidebar(
                    col()
                        .padding(12.0)
                        .child(
                            text("Reduce Transparency (>=0.96 Matte)")
                                .font(MacTypography::style(MacTextRole::Subheadline, true))
                                .color(rt_theme.palette().label_primary),
                        ),
                )
                .content(
                    col()
                        .padding(12.0)
                        .child(
                            MacNotificationBanner::new("Opaque Fallback", "Zero GPU blur passes.")
                                .build(&rt_theme),
                        ),
                )
                .build(&rt_theme);

            col()
                .w_full()
                .h_full()
                .padding(24.0)
                .gap(20.0)
                .linear_gradient(
                    1.57,
                    [
                        (0.0, srgb_rgba(16, 22, 42, 1.0)),
                        (1.0, srgb_rgba(24, 18, 44, 1.0)),
                    ],
                )
                .child(
                    row()
                        .w_full()
                        .gap(20.0)
                        .items_start()
                        .child(split)
                        .child(col().w(360.0).gap(12.0).child(form).child(gbox)),
                )
                .child(
                    row()
                        .w_full()
                        .gap(20.0)
                        .items_start()
                        .child(
                            MacSaveDialog::new(SaveDialogSize::Large)
                                .filename("Release.dmg")
                                .delete_label("Delete")
                                .no_shadow_margin()
                                .build(&theme),
                        ),
                )
                .child(split_rt)
        }

        render_sheet("batch5_sheet1_light.png", 1360.0, 1020.0, false, sheet1_light);
        render_sheet("batch5_sheet2_dark.png", 1080.0, 960.0, true, sheet2_dark);
    }

    #[test]
    fn alert_56px_icon_sheet_flush_titlebar_and_frame0_materialization_hold() {
        use crate::overlay_host::{DualPlaneOverlayHost, OVERLAY_PANEL_ENTER_ALPHA};

        assert!((ALERT_ICON_SIZE_DIP - 56.0).abs() < 1e-4);
        assert!((SHEET_MODAL_OVERLAY_ALPHA - 0.28).abs() < 1e-4);

        const TITLEBAR_H: f32 = 46.0;

        fn view(mode: &u8, _: &mut Cx<u8>) -> El {
            let theme = MacTheme::dark();
            let mut host = DualPlaneOverlayHost::new(TITLEBAR_H);
            match *mode {
                1 => {
                    let alert = MacAlert::new("Save Changes?", "Unsaved edits will be lost.")
                        .key("f0-alert")
                        .key_prefix("f0-alert")
                        .icon(&MacIcon::SPARKLES)
                        .action(AlertAction::primary("Save"))
                        .action(AlertAction::cancel("Cancel"))
                        .build(&theme);
                    host.push_dialog_modal(
                        el().w_full()
                            .h_full()
                            .center()
                            .transition(Transition::none())
                            .motion(Spring::NONE)
                            .child(alert),
                    );
                }
                2 => {
                    let sheet = MacSheet::new()
                        .key("f0-sheet")
                        .title("Export Settings")
                        .width(420.0)
                        .content_padding(20.0)
                        .overlay(true)
                        .build(&theme);
                    host.push_content_modal(sheet);
                }
                3 => {
                    let dlg = MacSaveDialog::new(SaveDialogSize::Small)
                        .key("f0-save")
                        .overlay(true)
                        .build(&theme);
                    host.push_dialog_modal(dlg);
                }
                _ => {}
            }
            el().w_full()
                .h_full()
                .child(
                    el().key("next-btn")
                        .size(80.0, 28.0)
                        .on_press(|m: &mut u8| *m = (*m + 1) % 4),
                )
                .children(host.build_layers())
        }

        let mut rt = Runtime::new(0u8, view, (900.0, 640.0), Env::new(true, 1.5));
        rt.frame(0.0);

        // Mode 1: MacAlert on Frame 0 after animated click
        rt.pointer_down(20.0, 14.0);
        rt.pointer_up(20.0, 14.0);
        rt.frame(1.0 / 60.0);
        let (alert_r0, alert_op) = rt.presented("f0-alert").expect("alert mounted on Frame 0");
        assert!(
            alert_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
            "MacAlert must open at locked 1.0 opacity on Frame 0, got {alert_op}"
        );
        assert!(
            alert_r0[2] >= 260.0 * crate::overlay_host::OVERLAY_PANEL_ENTER_SCALE - 1.0
                && alert_r0[2] <= 260.0 + 1.0,
            "MacAlert Frame 0 micro-scale width must stay in [249, 261], got {}",
            alert_r0[2]
        );
        // Settle the 110ms entrance and verify exact 260 DIP width, 56x56 icon, and Cancel-left/Primary-right order.
        rt.frame(0.25);
        let (alert_r, alert_settled_op) = rt.presented("f0-alert").expect("alert settled");
        let (icon_r, _) = rt
            .presented("f0-alert-icon-badge")
            .expect("56x56 icon badge");
        let (b0, _) = rt.presented("f0-alert-btn-0").expect("left cancel btn");
        let (b1, _) = rt.presented("f0-alert-btn-1").expect("right primary btn");
        assert!(alert_settled_op >= 0.999);
        assert!(
            (alert_r[2] - 260.0).abs() < 1.0,
            "Settled MacAlert width must be 260 DIP, got {}",
            alert_r[2]
        );
        assert!(
            (icon_r[2] - 56.0).abs() < 0.5 && (icon_r[3] - 56.0).abs() < 0.5,
            "MacAlert icon badge must be 56x56 DIP, got {icon_r:?}"
        );
        assert!(
            b0[0] < b1[0],
            "MacAlert must place Cancel on left and Primary on right"
        );

        // Mode 2: MacSheet on Frame 0 — flush with y == titlebar_height (46.0), opacity == 1.0
        rt.pointer_down(20.0, 14.0);
        rt.pointer_up(20.0, 14.0);
        rt.frame(0.25 + 1.0 / 60.0);
        let (plane_a, plane_op) = rt
            .presented("macos-overlay-content-modal")
            .expect("Plane A ContentModalLayer");
        let (sheet_r, sheet_op) = rt.presented("f0-sheet").expect("sheet mounted on Frame 0");
        assert!(plane_op >= 0.999);
        assert!(
            (plane_a[1] - TITLEBAR_H).abs() < 0.5,
            "Plane A scrim must start strictly at titlebar_height={TITLEBAR_H}, got {plane_a:?}"
        );
        assert!(
            sheet_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
            "MacSheet must open at locked 1.0 opacity on Frame 0, got {sheet_op}"
        );
        assert!(
            sheet_r[1] <= TITLEBAR_H + 1.0,
            "MacSheet must slide down flush from titlebar_height={TITLEBAR_H}, got y={}",
            sheet_r[1]
        );
        rt.frame(0.55);
        let (sheet_settled_r, sheet_settled_op) = rt.presented("f0-sheet").expect("sheet settled");
        assert!(sheet_settled_op >= 0.999);
        assert!(
            (sheet_settled_r[1] - TITLEBAR_H).abs() < 0.5,
            "Settled MacSheet top must sit flush at titlebar_height={TITLEBAR_H}, got y={}",
            sheet_settled_r[1]
        );

        // Mode 3: MacSaveDialog on Frame 0 — opacity == 1.0
        rt.pointer_down(20.0, 14.0);
        rt.pointer_up(20.0, 14.0);
        rt.frame(0.55 + 1.0 / 60.0);
        let (_, save_op) = rt
            .presented("f0-save")
            .expect("SaveDialog mounted on Frame 0");
        assert!(
            save_op >= OVERLAY_PANEL_ENTER_ALPHA - 0.001,
            "MacSaveDialog must open at locked 1.0 opacity on Frame 0, got {save_op}"
        );
        rt.frame(0.85);
        let (_, save_settled_op) = rt.presented("f0-save").expect("SaveDialog settled");
        assert!(save_settled_op >= 0.999);
    }
}
