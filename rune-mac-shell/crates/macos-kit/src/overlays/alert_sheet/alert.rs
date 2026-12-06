//! [`MacAlert`], [`AlertAction`], [`AlertLayout`], and [`AlertModalShakeState`].

use std::f32::consts::TAU;

use rune::{Align, Color, El, Icon, Shadow, Spring, Transition, Vec2, col, el, icon, row, spacer, text};

use crate::materials::{apply_density_glass, apply_elevation_shadow, shadow_wrapper};
use crate::overlay_host::panel_overlay_transition;
use crate::theme::{ControlState, MacTheme};
use crate::tokens::sizes::{
    ALERT_BUTTON_RADIUS_DIP, ALERT_BUTTON_SIDE_BY_SIDE_H_DIP, ALERT_BUTTON_STACKED_H_DIP,
    ALERT_CORNER_RADIUS_DIP, ALERT_GAP_DIP, ALERT_PAD_BOTTOM_DIP, ALERT_PAD_LEFT_DIP,
    ALERT_PAD_RIGHT_DIP, ALERT_PAD_TOP_DIP, ALERT_SIDE_BY_SIDE_H_DIP, ALERT_STACKED_H_DIP,
    ALERT_WIDTH_DIP,
};
use crate::tokens::typography::{FONT_WEIGHT_MEDIUM, MacTextRole, MacTypography};
use crate::tokens::{
    ControlBgRole, FloatingElevation, OpticalDensityTier, WINDOW_SHADOW_MARGIN_DIP,
};

use super::shared::build_overlay_button;

/// Official macOS 27 `Alert` action button horizontal padding (`8.0pt`, `T5-P1-02`).
pub const ALERT_BUTTON_PX_DIP: f32 = 8.0;

/// Official macOS 27 `Alert` app icon slot dimensions (`56×56pt`, `r = 14pt`).
pub const ALERT_ICON_SIZE_DIP: f32 = 56.0;
pub const ALERT_ICON_RADIUS_DIP: f32 = 14.0;

/// Official macOS 27 modal block horizontal damped shake parameters (`interactions.md` §5.3).
pub const ALERT_SHAKE_AMPLITUDE_DIP: f32 = 4.0;
pub const ALERT_SHAKE_DURATION_MS: f32 = 180.0;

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
        let use_stacked = self.layout == AlertLayout::Stacked || self.actions.len() > 2;
        let effective_layout = if use_stacked {
            AlertLayout::Stacked
        } else {
            AlertLayout::SideBySide
        };
        let metrics = alert_layout_metrics(effective_layout);
        normalize_alert_actions(&mut self.actions, use_stacked, theme);

        let kp = self.key_prefix.as_deref().unwrap_or("mac-alert");
        let badge = build_alert_icon_badge(kp, self.icon_slot, self.icon, theme);
        let text_block =
            build_alert_text_block(kp, &self.title, &self.message, badge.is_some(), theme);
        let buttons_wrap =
            build_alert_buttons_wrap(kp, self.actions, use_stacked, metrics, theme);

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
        card = apply_alert_shadow(card, self.shadow_margin, theme.dark).child(clip_body);

        let card_wrapped = if self.shadow_margin > 0.0 {
            shadow_wrapper(self.shadow_margin, card)
        } else {
            card
        };

        wrap_alert_overlay(card_wrapped, self.show_overlay, self.on_overlay_press, theme)
    }
}

fn normalize_alert_actions(actions: &mut Vec<AlertAction>, use_stacked: bool, theme: &MacTheme) {
    if actions.is_empty() {
        actions.push(AlertAction::cancel(theme.tr("Cancel", "取消")));
        actions.push(AlertAction::primary(theme.tr("OK", "好")));
    }

    // Enforce macOS HIG horizontal dual-button order: `[ Cancel / Secondary ]` on LEFT,
    // `[ Primary / Destructive ]` on RIGHT (never placing the primary action button on the left).
    if !use_stacked && actions.len() == 2 {
        let left_is_primary = matches!(
            actions[0].role,
            AlertActionRole::Primary | AlertActionRole::Destructive
        );
        let right_is_cancel_or_default = matches!(
            actions[1].role,
            AlertActionRole::Cancel | AlertActionRole::Default
        );
        if left_is_primary && right_is_cancel_or_default {
            actions.swap(0, 1);
        }
    }
}

fn build_alert_icon_badge(
    kp: &str,
    icon_slot: Option<El>,
    glyph_opt: Option<&'static Icon>,
    theme: &MacTheme,
) -> Option<El> {
    // Official `56×56` (`r = 14pt`, `DROP_SHADOW(0, 1, r=2, #000@0.25)`) top-centered app icon.
    if let Some(slot) = icon_slot {
        return Some(slot);
    }
    glyph_opt.map(|glyph| {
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
}

fn build_alert_text_block(
    kp: &str,
    title: &str,
    message: &str,
    has_badge: bool,
    theme: &MacTheme,
) -> El {
    let palette = theme.palette();
    let title_style = MacTypography::style(MacTextRole::Headline, true);
    let msg_style = MacTypography::style(MacTextRole::Subheadline, false);
    let msg_color = if theme.high_contrast {
        palette.label_primary
    } else {
        palette.label_secondary
    };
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
    text_block
        .child(
            text(title.to_owned())
                .font(title_style)
                .color(palette.label_primary)
                .align(copy_align)
                .wrap()
                .w_full(),
        )
        .child(
            text(message.to_owned())
                .font(msg_style)
                .color(msg_color)
                .align(copy_align)
                .wrap()
                .w_full(),
        )
}

fn build_alert_buttons_wrap(
    kp: &str,
    actions: Vec<AlertAction>,
    use_stacked: bool,
    metrics: AlertLayoutMetrics,
    theme: &MacTheme,
) -> El {
    let mut buttons_wrap = if use_stacked {
        col().key(format!("{kp}-buttons")).w_full().gap(6.0)
    } else {
        row().key(format!("{kp}-buttons")).w_full().gap(8.0)
    };

    for (idx, act) in actions.into_iter().enumerate() {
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
    buttons_wrap
}

fn apply_alert_shadow(card: El, shadow_margin: f32, dark: bool) -> El {
    if shadow_margin > 0.0 && shadow_margin < 60.0 {
        apply_elevation_shadow(card, FloatingElevation::Panel, dark)
    } else {
        // Large two-layer macOS window shadow: ambient `(0, 18) blur = 44 DIP (sigma = 22)`
        // + crisp contact layer `(0, 2) blur = 8 DIP (sigma = 4)`.
        card.box_shadow(Shadow::core_animation(
            0.0,
            18.0,
            22.0,
            Color::BLACK.alpha(if dark { 0.56 } else { 0.28 }),
        ))
        .box_shadow(Shadow::core_animation(
            0.0,
            2.0,
            4.0,
            Color::BLACK.alpha(if dark { 0.36 } else { 0.14 }),
        ))
    }
}

fn wrap_alert_overlay(
    card_wrapped: El,
    show_overlay: bool,
    on_overlay_press: Option<Box<dyn FnOnce(El) -> El>>,
    theme: &MacTheme,
) -> El {
    if !show_overlay {
        return card_wrapped;
    }
    let palette = theme.palette();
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
    if let Some(on_scrim) = on_overlay_press {
        scrim = on_scrim(scrim);
    }
    scrim.child(card_wrapped)
}
