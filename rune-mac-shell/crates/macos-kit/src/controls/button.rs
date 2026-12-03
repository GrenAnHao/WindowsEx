//! macOS 27.0.2 push buttons, toggle buttons, icon buttons, and arrow buttons.
//!
//! Aligned with SwiftUI / macOS 27 `ButtonRole`:
//! `Default`, `Prominent`, `Destructive`, `ProminentDestructive`, `Tinted`, `Borderless`, `Glass`
//! (removing deprecated `Colored` and `Secondary` variants).
//! - `Mini` / `Small` / `Medium` use rounded corners (`4 / 5 / 6 DIP`), while `Large` / `ExtraLarge`
//!   automatically adopt full capsule pills (`1000.0 DIP`).
//! - All button labels (including `Prominent` and `ProminentDestructive`, `_Labels - Preferred
//!   4341:7625`) use SF Pro Medium (`510.0`).
//! - `Borderless` (`4341:2333`/`3261`) renders zero hover/press background rectangle and applies a
//!   single `0.50` foreground opacity when disabled (no double-dimming).
//! - `MacArrowButton` (`483:5553`) is circular (`r = 1000.0`) across all 5 sizes using
//!   `_Control BG/Controls` (`0.10 / 0.19 / 0.05` zero-stroke) and native `Arrow Button/Font Size`.
//! - Supports `interactions.md` §2.1 `ArmedInside` (`0.97`) / `ArmedOutside` (`1.0`) press escape
//!   and `90ms` `Return` / `Escape` keyboard visual pulse via [`MacButtonInteractionState`].

use rune::{Color, El, Icon, Shadow, Spring, el, icon, row, text};

use crate::icons::MacIcon;
use crate::interaction::{PointerEndOutcome, PointerPhase, PointerSession, Spring1D};
use crate::materials::{
    apply_control_bg, apply_focus_ring_state, apply_liquid_glass_for_component,
};
use crate::motion::{MacMotion, SPRING_CONTROL, apply_glass_press_energize};
use crate::optical::OpticalComponentKind;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{ControlBgRole, FigmaBlendMode, blend_srgb_over};
use crate::tokens::glass::GlassTier;
use crate::tokens::sizes::{ButtonSizeMetrics, CAPSULE_RADIUS_DIP, ControlSize, GLOBAL_HEIGHT};
use crate::tokens::typography::MacTypography;

use super::{ControlActs, effective_state, hover_overlay_color, press_overlay_color, resolved_theme};

/// Armed-inside button press shrink factor (`interactions.md` §2.1: `0.97` inside, `1.0` outside).
pub const BUTTON_ARMED_PRESS_SCALE: f32 = 0.97;

/// Visual press-rebound pulse duration in milliseconds when `Return` or `Escape` activates a button
/// (`interactions.md` §2.1: `90ms`).
pub const BUTTON_KEY_PULSE_MS: u32 = 90;

/// Button interaction & keyboard-pulse state machine (`interactions.md` §2.1).
///
/// Tracks `PointerSession` hit-zone enter/leave (`ArmedInside` `0.97` shrink vs `ArmedOutside`
/// `1.0` escape), critically damped (`ζ = 1.00`, zero bounce) unit-progress `press_progress` and
/// `hover_progress` springs with Snap-and-Freeze deadzone locking (`<= 180ms <= 200ms`), local
/// pointer UV for Fresnel edge highlights on Glass/Prominent buttons, and `90ms` visual
/// press-rebound feedback for `Return` (default button) / `Escape` (cancel button).
#[derive(Clone, Debug)]
pub struct MacButtonInteractionState {
    pointer: PointerSession,
    press_progress: Spring1D,
    hover_progress: Spring1D,
    hovered: bool,
    local_pointer_uv: [f32; 2],
    key_pulse_remaining_secs: f32,
}

/// Critically damped press engagement response (`0.10s`, `ζ = 1.00`, zero bounce).
const BUTTON_PRESS_ENGAGE_RESPONSE_S: f32 = 0.10;
/// Critically damped release response (`0.14s`, `ζ = 1.00`, zero bounce): crosses `< 0.003`
/// Snap-and-Freeze lock in `~178ms` (`<= 180ms <= 200ms`) from full saturation.
const BUTTON_PRESS_RELEASE_RESPONSE_S: f32 = 0.14;

impl Default for MacButtonInteractionState {
    fn default() -> Self {
        Self::new()
    }
}

impl MacButtonInteractionState {
    /// Creates an idle button interaction controller settled at `press_progress = 0.0` (`scale = 1.0`).
    #[inline]
    pub fn new() -> Self {
        Self {
            pointer: PointerSession::new(),
            press_progress: Spring1D::critically_damped(0.0, BUTTON_PRESS_ENGAGE_RESPONSE_S),
            hover_progress: Spring1D::critically_damped(0.0, BUTTON_PRESS_ENGAGE_RESPONSE_S),
            hovered: false,
            local_pointer_uv: [0.5, 0.5],
            key_pulse_remaining_secs: 0.0,
        }
    }

    #[inline]
    fn engage_press(&mut self, reduce_motion: bool) {
        self.press_progress
            .set_apple_params(BUTTON_PRESS_ENGAGE_RESPONSE_S, 1.0);
        self.press_progress
            .set_target_with_motion(1.0, reduce_motion);
    }

    #[inline]
    fn release_press(&mut self, reduce_motion: bool) {
        self.press_progress
            .set_apple_params(BUTTON_PRESS_RELEASE_RESPONSE_S, 1.0);
        // Clamp upward velocity to <= 0.0 on release so `press_progress` is strictly monotonically
        // non-increasing (`p[i+1] <= p[i]`) for ALL hold durations, including 1-frame taps.
        if self.press_progress.velocity > 0.0 {
            self.press_progress.velocity = 0.0;
        }
        self.press_progress
            .set_target_with_motion(0.0, reduce_motion);
    }

    /// Current pointer capture phase (`Idle`, `ArmedInside`, or `ArmedOutside`).
    #[inline]
    pub const fn pointer_phase(&self) -> PointerPhase {
        self.pointer.phase()
    }

    /// Last normalized local pointer coordinate `[u, v]` in `[0.0, 1.0]^2` for Fresnel highlights.
    #[inline]
    pub const fn local_pointer_uv(&self) -> [f32; 2] {
        self.local_pointer_uv
    }

    /// Updates local pointer tracking UV (`[0.0..=1.0, 0.0..=1.0]`) on hover or drag.
    #[inline]
    pub fn set_pointer_uv(&mut self, uv: [f32; 2]) {
        let u = if uv[0].is_finite() {
            uv[0].clamp(0.0, 1.0)
        } else {
            0.5
        };
        let v = if uv[1].is_finite() {
            uv[1].clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.local_pointer_uv = [u, v];
    }

    /// Normalized critically damped press progress strictly in `[0.0, 1.0]` (zero overshoot).
    #[inline]
    pub fn press_progress(&self) -> f32 {
        self.press_progress.value().clamp(0.0, 1.0)
    }

    /// Normalized critically damped hover progress strictly in `[0.0, 1.0]` (zero overshoot).
    #[inline]
    pub fn hover_progress(&self) -> f32 {
        self.hover_progress.value().clamp(0.0, 1.0)
    }

    /// Updates hover state with critically damped engagement (`0.10s`) / release (`0.14s`).
    pub fn set_hovered(&mut self, hovered: bool, reduce_motion: bool) {
        self.hovered = hovered;
        let response = if hovered {
            BUTTON_PRESS_ENGAGE_RESPONSE_S
        } else {
            BUTTON_PRESS_RELEASE_RESPONSE_S
        };
        self.hover_progress.set_apple_params(response, 1.0);
        if !hovered && self.hover_progress.velocity > 0.0 {
            self.hover_progress.velocity = 0.0;
        }
        self.hover_progress
            .set_target_with_motion(if hovered { 1.0 } else { 0.0 }, reduce_motion);
    }

    /// Returns `true` when visually depressed (`ArmedInside` or active `Return`/`Escape` pulse).
    #[inline]
    pub fn is_visually_pressed(&self) -> bool {
        self.pointer.is_armed_inside() || self.key_pulse_remaining_secs > 0.0
    }

    /// Current visual press scale (`0.97` when armed inside, `1.0` outside or under `reduce_motion`).
    /// Strictly bounded in `[BUTTON_ARMED_PRESS_SCALE, 1.0]` with zero rebound overshoot.
    #[inline]
    pub fn press_scale(&self, reduce_motion: bool) -> f32 {
        if reduce_motion {
            1.0
        } else {
            1.0 - (1.0 - BUTTON_ARMED_PRESS_SCALE) * self.press_progress()
        }
    }

    /// Returns `true` while any button progress spring or keyboard visual pulse requires ticks.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.press_progress.is_animating()
            || self.hover_progress.is_animating()
            || self.key_pulse_remaining_secs > 0.0
    }

    /// Starts pointer capture on `MouseDown(Left)` inside the button hit zone.
    pub fn on_pointer_down(&mut self, pos: [f32; 2], reduce_motion: bool) {
        self.pointer.begin(pos);
        self.engage_press(reduce_motion);
    }

    /// Updates armed state on `MouseMove`: shrinks to `0.97` inside, recovers to `1.0` outside.
    pub fn on_pointer_move(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerPhase {
        let phase = self.pointer.update_button(pos, inside_hit_zone);
        if phase == PointerPhase::ArmedInside {
            self.engage_press(reduce_motion);
        } else {
            self.release_press(reduce_motion);
        }
        phase
    }

    /// Completes pointer capture on `MouseUp`: fires `Clicked` inside, `Cancelled` outside.
    pub fn on_pointer_up(
        &mut self,
        pos: [f32; 2],
        inside_hit_zone: bool,
        reduce_motion: bool,
    ) -> PointerEndOutcome {
        let outcome = self.pointer.end(pos, inside_hit_zone);
        self.release_press(reduce_motion);
        outcome
    }

    /// Aborts capture on `WindowLostFocus` or `Escape`.
    pub fn cancel(&mut self, reduce_motion: bool) -> PointerEndOutcome {
        let outcome = self.pointer.cancel();
        self.release_press(reduce_motion);
        outcome
    }

    /// Plays the `90ms` visual press-rebound pulse triggered by `Return` (default button) or
    /// `Escape` (cancel button). Collapses cleanly under `reduce_motion`.
    pub fn trigger_key_pulse(&mut self, reduce_motion: bool) {
        if reduce_motion {
            self.key_pulse_remaining_secs = 0.0;
            self.press_progress.snap_to(0.0);
        } else {
            self.key_pulse_remaining_secs = BUTTON_KEY_PULSE_MS as f32 / 1000.0;
            self.engage_press(false);
        }
    }

    /// Convenience alias for `Return` key activation on a default button.
    #[inline]
    pub fn trigger_return_pulse(&mut self, reduce_motion: bool) {
        self.trigger_key_pulse(reduce_motion);
    }

    /// Convenience alias for `Escape` key activation on a cancel button.
    #[inline]
    pub fn trigger_escape_pulse(&mut self, reduce_motion: bool) {
        self.trigger_key_pulse(reduce_motion);
    }

    /// Advances the springs and keyboard pulse timer by `dt` seconds with Snap-and-Freeze locking.
    pub fn step(&mut self, dt: f32, reduce_motion: bool) -> f32 {
        if self.key_pulse_remaining_secs > 0.0 && dt.is_finite() && dt > 0.0 {
            self.key_pulse_remaining_secs = (self.key_pulse_remaining_secs - dt).max(0.0);
            if self.key_pulse_remaining_secs <= 0.0 && !self.pointer.is_armed_inside() {
                self.release_press(reduce_motion);
            }
        }
        if reduce_motion {
            let pt = self.press_progress.target().clamp(0.0, 1.0);
            let ht = self.hover_progress.target().clamp(0.0, 1.0);
            self.press_progress.snap_to(pt);
            self.hover_progress.snap_to(ht);
        } else {
            self.press_progress.step_unit_clamped(dt);
            self.hover_progress.step_unit_clamped(dt);
        }
        self.press_scale(reduce_motion)
    }

    /// Maps the current interaction state onto an effective [`ControlState`] for declarative views.
    #[inline]
    pub fn effective_visual_state(&self, base_state: ControlState) -> ControlState {
        if base_state == ControlState::Disabled {
            return ControlState::Disabled;
        }
        if self.is_visually_pressed() {
            ControlState::Pressed
        } else {
            base_state
        }
    }
}

/// macOS 27 / SwiftUI-aligned button roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ButtonRole {
    /// Standard bordered push button (`_Control BG/Bordered`).
    #[default]
    Default,
    /// Accent-filled primary CTA (`_Control BG/Bordered - Prominent`).
    Prominent,
    /// Subtle destructive tint (`_Control BG/Bordered - Destructive`).
    Destructive,
    /// Solid red destructive CTA (`_Control BG/Bordered - Prominent - Destructive`).
    ProminentDestructive,
    /// Accent-tinted secondary action (`_Control BG/Bordered - Tinted`).
    Tinted,
    /// Borderless / inline text or icon button (`hover` / `press` surface only).
    Borderless,
    /// Floating Liquid Glass pill / button (`GlassTier::Small`).
    Glass,
}

/// Direction for [`MacArrowButton`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ArrowDirection {
    Up,
    Down,
    Left,
    #[default]
    Right,
}

impl ArrowDirection {
    const fn icon(self) -> &'static Icon {
        match self {
            Self::Up => &MacIcon::CHEVRON_UP,
            Self::Down => &MacIcon::CHEVRON_DOWN,
            Self::Left => &MacIcon::CHEVRON_LEFT,
            Self::Right => &MacIcon::CHEVRON_RIGHT,
        }
    }

    const fn default_label(self, theme: &MacTheme) -> &'static str {
        match self {
            Self::Up => theme.tr("Up", "向上"),
            Self::Down => theme.tr("Down", "向下"),
            Self::Left => theme.tr("Previous", "上一项"),
            Self::Right => theme.tr("Next", "下一项"),
        }
    }
}

fn button_icon_size(size: ControlSize) -> f32 {
    match size {
        ControlSize::Mini => 10.0,
        ControlSize::Small => 12.0,
        ControlSize::Medium => 13.0,
        ControlSize::Large => 14.0,
        ControlSize::ExtraLarge => 16.0,
    }
}

/// Fixed pixel-grid-aligned DIP icon size for [`MacIconButton`], ensuring integer physical size
/// and integer top-left alignment inside square/circular buttons at `1.0x`, `1.5x`, and `2.0x` DPI.
fn icon_button_glyph_size(size: ControlSize, icon_view: f32) -> f32 {
    match size {
        ControlSize::Mini => {
            if icon_view >= 24.0 {
                12.0
            } else {
                10.0
            }
        }
        ControlSize::Small => 12.0,
        ControlSize::Medium => {
            if icon_view >= 24.0 {
                16.0
            } else {
                12.0
            }
        }
        ControlSize::Large | ControlSize::ExtraLarge => 16.0,
    }
}

#[derive(Clone, Copy)]
struct ButtonSurfaceArgs {
    role: ButtonRole,
    state: ControlState,
    on: bool,
    window_active: bool,
    radius: f32,
    override_scale: Option<f32>,
}

fn apply_button_surface(
    el_in: El,
    args: ButtonSurfaceArgs,
    theme: &MacTheme,
) -> (El, Color) {
    let ButtonSurfaceArgs {
        role,
        state,
        on,
        window_active,
        radius,
        override_scale,
    } = args;
    let palette = theme.palette();
    let disabled = state == ControlState::Disabled;
    let motion = MacMotion::resolve(SPRING_CONTROL, theme.reduce_motion);

    let (mut node, fg) = match role {
        ButtonRole::Default => {
            let spec = theme.control_bg(ControlBgRole::Bordered, state, on, window_active);
            let styled = apply_control_bg(el_in, ControlBgRole::Bordered, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::Prominent => {
            let spec = theme.control_bg(ControlBgRole::Prominent, state, on, window_active);
            let styled = apply_control_bg(el_in, ControlBgRole::Prominent, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::Destructive => {
            let spec = theme.control_bg(ControlBgRole::Destructive, state, on, window_active);
            let styled = apply_control_bg(el_in, ControlBgRole::Destructive, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::ProminentDestructive => {
            let spec = theme.control_bg(ControlBgRole::ProminentDestructive, state, on, window_active);
            let styled = apply_control_bg(
                el_in,
                ControlBgRole::ProminentDestructive,
                state,
                on,
                window_active,
                theme,
            );
            (styled, spec.fg)
        }
        ButtonRole::Tinted => {
            let spec = theme.control_bg(ControlBgRole::Tinted, state, on, window_active);
            let styled = apply_control_bg(el_in, ControlBgRole::Tinted, state, on, window_active, theme);
            (styled, spec.fg)
        }
        ButtonRole::Borderless => {
            // Official macOS 27 `_Labels - Borderless` (`4341:2333`, `4341:3261`, `4341:3093`,
            // `T3-P0-02`): ZERO painted hover/pressed background box, NO double-dimming
            // `layer_opacity(0.45)`, single `0.50` foreground alpha when disabled, and direct
            // `LINEAR_BURN / LINEAR_DODGE` `0.18` text tinting when pressed.
            let mut n = el_in.continuous_corners().fill(Color::TRANSPARENT);
            if state == ControlState::Focus {
                n = apply_focus_ring_state(n, true, Some(radius), theme);
            }
            let accent = if theme.context == SurfaceContext::OverGlass && !theme.dark {
                theme.accent_vibrant()
            } else {
                theme.accent_color()
            };
            let fg = if disabled {
                accent.alpha(0.50)
            } else if state == ControlState::Pressed {
                if theme.dark {
                    blend_srgb_over(accent, Color::WHITE.alpha(0.18), FigmaBlendMode::LinearDodge)
                } else {
                    blend_srgb_over(accent, Color::BLACK.alpha(0.18), FigmaBlendMode::LinearBurn)
                }
            } else {
                accent
            };
            (n, fg)
        }
        ButtonRole::Glass => {
            let tier = if !window_active {
                GlassTier::SmallInactive
            } else if on {
                GlassTier::SmallTinted
            } else {
                GlassTier::Small
            };
            let mut n = apply_liquid_glass_for_component(
                el_in,
                theme,
                tier,
                OpticalComponentKind::GlassButton,
                radius,
                None,
                1.0,
                [1.0, 1.0, 0.0, 0.0],
            );
            if state == ControlState::Hover {
                n = n.fill(hover_overlay_color(theme));
            } else if state == ControlState::Pressed {
                n = n.fill(press_overlay_color(theme));
            } else if state == ControlState::Rest {
                n = n.hover(hover_overlay_color(theme));
            }
            if state == ControlState::Focus {
                n = apply_focus_ring_state(n, true, Some(radius), theme);
            }
            if disabled {
                n = n.layer_opacity(0.45);
            } else if window_active && !theme.reduce_transparency {
                n = n.box_shadow(Shadow::core_animation(
                    0.0,
                    4.0,
                    10.0,
                    Color::BLACK.alpha(if theme.dark { 0.24 } else { 0.12 }),
                ));
            }
            let fg = if disabled {
                palette.label_tertiary
            } else if on && window_active {
                Color::WHITE
            } else {
                palette.label_primary
            };
            (n, fg)
        }
    };

    node = node.token_motion(motion);

    if let Some(scale) = override_scale {
        if !theme.reduce_motion {
            node = node.scale(scale);
        }
    } else if state == ControlState::Rest {
        if role == ButtonRole::Borderless {
            // Borderless keeps zero painted press box while still honoring `0.97` ArmedInside shrink.
            let (down, up) = MacMotion::press_pair(theme.reduce_motion);
            node = node.press_motion(down, up);
            if !theme.reduce_motion {
                node = node.press_scale(BUTTON_ARMED_PRESS_SCALE);
            }
        } else {
            // All solid and `ButtonRole::Glass` buttons share the single critically damped
            // (`ζ = 1.00`, zero bounce, `<= 180ms` settle) press motion pair — never overriding
            // `ButtonRole::Glass` with underdamped `jelly_damping`.
            node = apply_glass_press_energize(node, BUTTON_ARMED_PRESS_SCALE, theme);
        }
    } else if state == ControlState::Pressed && !theme.reduce_motion {
        node = node.scale(BUTTON_ARMED_PRESS_SCALE);
    }

    (node, fg)
}

/// Standard macOS 27 push button (`MacButton`).
pub struct MacButton {
    label: String,
    role: ButtonRole,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    default_button: bool,
    cancel_button: bool,
    armed_scale: Option<f32>,
    icon: Option<&'static Icon>,
    trailing_icon: Option<&'static Icon>,
    width: Option<f32>,
    fill_width: bool,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacButton {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            role: ButtonRole::Default,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            default_button: false,
            cancel_button: false,
            armed_scale: None,
            icon: None,
            trailing_icon: None,
            width: None,
            fill_width: false,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
    }

    pub fn role(mut self, role: ButtonRole) -> Self {
        self.role = role;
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

    /// Marks this button as the window/sheet default button (`Return` key equivalent).
    pub fn default_button(mut self, default: bool) -> Self {
        self.default_button = default;
        self
    }

    /// Marks this button as the window/sheet cancel button (`Escape` key equivalent).
    pub fn cancel_button(mut self, cancel: bool) -> Self {
        self.cancel_button = cancel;
        self
    }

    /// Binds an external [`MacButtonInteractionState`] driving `ArmedInside` (`0.97`) /
    /// `ArmedOutside` (`1.0`) press scaling and `90ms` `Return`/`Escape` visual pulses.
    pub fn interaction(mut self, interaction: &MacButtonInteractionState, theme: &MacTheme) -> Self {
        self.state = interaction.effective_visual_state(self.state);
        self.armed_scale = Some(interaction.press_scale(theme.reduce_motion));
        self
    }

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn trailing_icon(mut self, icon: &'static Icon) -> Self {
        self.trailing_icon = Some(icon);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.is_finite().then_some(width.max(0.0));
        self
    }

    pub fn fill_width(mut self, fill: bool) -> Self {
        self.fill_width = fill;
        self
    }

    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut rune::Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = ButtonSizeMetrics::for_size(eff_theme.control_size);
        let gap = if eff_theme.control_size == ControlSize::Mini {
            4.0
        } else {
            6.0
        };
        // Official macOS 27 (`_Labels - Preferred 4341:7625`, `T3-P1-06`): ALL buttons—including
        // `Prominent` and `ProminentDestructive`—use SF Pro Medium (`510.0`), never Semibold `600`.
        let style = MacTypography::control_label(eff_theme.control_size, false);

        let mut root = row()
            .role("button")
            .label(self.label.clone())
            .h(metrics.height)
            .px(metrics.padding_x)
            .gap(gap)
            .center()
            .radius(metrics.radius)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(metrics.radius);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(w) = self.width {
            root = root.w(w);
        } else if self.fill_width {
            root = root.w_full();
        }
        if let Some(h) = self.help {
            root = root.help(h);
        } else if self.cancel_button {
            root = root.shortcut_hint("Esc");
        }
        if self.default_button && enabled {
            root = root.default_button();
        }

        let (mut styled, fg) = apply_button_surface(
            root,
            ButtonSurfaceArgs {
                role: self.role,
                state: eff_state,
                on: false,
                window_active: self.window_active,
                radius: metrics.radius,
                override_scale: self.armed_scale,
            },
            &eff_theme,
        );
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(metrics.radius), &eff_theme);
        }

        let ic_size = button_icon_size(eff_theme.control_size);
        if let Some(ic) = self.icon {
            styled = styled.child(icon(ic, ic_size).key("icon").color(fg).a11y_hidden());
        }
        if !self.label.is_empty() {
            styled = styled.child(
                text(self.label)
                    .key("label")
                    .font(style)
                    .color(fg)
                    .truncate()
                    .a11y_hidden(),
            );
        }
        if let Some(ic) = self.trailing_icon {
            styled = styled.child(
                icon(ic, ic_size)
                    .key("trailing-icon")
                    .color(fg)
                    .a11y_hidden(),
            );
        }

        self.acts.apply(styled, enabled)
    }
}

/// macOS 27 `Off / On` Toggle Button (`_Control BG/Bordered - Toggle`).
pub struct MacToggleButton {
    label: String,
    on: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    icon: Option<&'static Icon>,
    width: Option<f32>,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacToggleButton {
    pub fn new(label: impl Into<String>, on: bool) -> Self {
        Self {
            label: label.into(),
            on,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            icon: None,
            width: None,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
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

    pub fn icon(mut self, icon: &'static Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width.is_finite().then_some(width.max(0.0));
        self
    }

    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut rune::Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = ButtonSizeMetrics::for_size(eff_theme.control_size);
        let spec = eff_theme.control_bg(ControlBgRole::Toggle, eff_state, self.on, self.window_active);
        let motion = MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion);
        let gap = if eff_theme.control_size == ControlSize::Mini {
            4.0
        } else {
            6.0
        };

        let mut root = row()
            .role("button")
            .label(self.label.clone())
            .checked(self.on)
            .h(metrics.height)
            .px(metrics.padding_x)
            .gap(gap)
            .center()
            .radius(metrics.radius)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(metrics.radius)
            .token_motion(motion);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(w) = self.width {
            root = root.w(w);
        }
        if let Some(h) = self.help {
            root = root.help(h);
        }

        let mut styled = apply_control_bg(
            root,
            ControlBgRole::Toggle,
            eff_state,
            self.on,
            self.window_active,
            &eff_theme,
        );
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(metrics.radius), &eff_theme);
            styled = apply_glass_press_energize(styled, BUTTON_ARMED_PRESS_SCALE, &eff_theme);
        } else if eff_state == ControlState::Pressed && !eff_theme.reduce_motion {
            styled = styled.scale(BUTTON_ARMED_PRESS_SCALE);
        }

        let ic_size = button_icon_size(eff_theme.control_size);
        if let Some(ic) = self.icon {
            styled = styled.child(icon(ic, ic_size).key("icon").color(spec.fg).a11y_hidden());
        }
        if !self.label.is_empty() {
            // Official `_Labels - Toggle` (`4341:7322`): SF Pro Medium (`510.0`) across Off & On.
            let style = MacTypography::control_label(eff_theme.control_size, false);
            styled = styled.child(
                text(self.label)
                    .key("label")
                    .font(style)
                    .color(spec.fg)
                    .truncate()
                    .a11y_hidden(),
            );
        }

        self.acts.apply(styled, enabled)
    }
}

/// Square / circular icon-only macOS 27 button.
pub struct MacIconButton {
    icon: &'static Icon,
    role: ButtonRole,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    circular: bool,
    on: bool,
    label: Option<String>,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacIconButton {
    pub fn new(icon: &'static Icon) -> Self {
        Self {
            icon,
            role: ButtonRole::Default,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            circular: false,
            on: false,
            label: None,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
    }

    pub fn role(mut self, role: ButtonRole) -> Self {
        self.role = role;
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

    pub fn circular(mut self, circular: bool) -> Self {
        self.circular = circular;
        self
    }

    pub fn on(mut self, on: bool) -> Self {
        self.on = on;
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut rune::Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = ButtonSizeMetrics::for_size(eff_theme.control_size);
        let side = metrics.height;
        let radius = if self.circular {
            1000.0
        } else {
            metrics.radius
        };

        // Locked fixed-size outer box (`side × side DIP`) with two physically isolated siblings:
        // - Sibling 0: interactive Glass / surface disc holding `.key`, `.role`, `.hit()`,
        //   Liquid Glass (`presence = 1.0`), and critically damped `.press_scale(0.97)`.
        // - Sibling 1: topmost unscaled vector icon overlay (NO `.hit()`, NO `.press_scale()`,
        //   fixed DIP glyph size) so the icon is never sampled into Pass 1 backdrop/refraction
        //   and stays permanently in Rune's crisp `resting == true` 1:1 `textureLoad` path.
        let mut frame = el().size(side, side);
        let mut surface = el()
            .role("button")
            .absolute(0.0, 0.0)
            .size(side, side)
            .radius(radius)
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius);

        if let Some(k) = self.key {
            frame = frame.key(format!("{k}-frame"));
            surface = surface.key(k);
        }
        if let Some(l) = self.label {
            surface = surface.label(l);
        } else if let Some(h) = &self.help {
            surface = surface.label(h.clone());
        } else {
            surface = surface.label(self.icon.name);
        }
        if let Some(h) = self.help {
            surface = surface.help(h);
        }

        let (mut styled, fg) = apply_button_surface(
            surface,
            ButtonSurfaceArgs {
                role: self.role,
                state: eff_state,
                on: self.on,
                window_active: self.window_active,
                radius,
                override_scale: None,
            },
            &eff_theme,
        );
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(radius), &eff_theme);
        }
        let surface_interactive = self.acts.apply(styled, enabled);

        let glyph = icon_button_glyph_size(eff_theme.control_size, self.icon.view);
        let icon_overlay = el()
            .absolute(0.0, 0.0)
            .size(side, side)
            .center()
            .token_motion(Spring::NONE)
            .a11y_hidden()
            .child(
                icon(self.icon, glyph)
                    .key("icon")
                    .color(fg)
                    .token_motion(Spring::NONE)
                    .a11y_hidden(),
            );

        frame.child(surface_interactive).child(icon_overlay)
    }
}

/// Official macOS 27 circular directional / double-chevron button (`Buttons - Arrow Buttons`,
/// `483:5553`: `r = 1000.0`, `_Control BG/Controls`, exact `Arrow Button/Font Size`).
pub struct MacArrowButton {
    direction: ArrowDirection,
    double_chevron: bool,
    role: ButtonRole,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    label: Option<String>,
    help: Option<String>,
    key: Option<String>,
    acts: ControlActs,
}

impl MacArrowButton {
    pub fn new(direction: ArrowDirection) -> Self {
        Self {
            direction,
            double_chevron: false,
            role: ButtonRole::Default,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            label: None,
            help: None,
            key: None,
            acts: ControlActs::default(),
        }
    }

    /// Creates the official Figma `483:5553` circular `chevron.up.chevron.down` (`U+10018F`) arrow button.
    pub fn up_down() -> Self {
        Self::new(ArrowDirection::Down).double_chevron(true)
    }

    /// Switches the glyph to `MacIcon::CHEVRON_UP_DOWN` (`U+10018F`) when `true`.
    pub fn double_chevron(mut self, enabled: bool) -> Self {
        self.double_chevron = enabled;
        self
    }

    pub fn role(mut self, role: ButtonRole) -> Self {
        self.role = role;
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

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn help(mut self, text: impl Into<String>) -> Self {
        self.help = Some(text.into());
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn on_press<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_press_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut rune::Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let metrics = ButtonSizeMetrics::for_size(eff_theme.control_size);
        let side = GLOBAL_HEIGHT.for_size(eff_theme.control_size);
        // Official `Arrow Buttons` (`483:5553`, `T3-P0-04`): ALL 5 sizes are pure circles (`r = 1000`).
        let radius = CAPSULE_RADIUS_DIP;
        let a11y_label = self
            .label
            .unwrap_or_else(|| self.direction.default_label(&eff_theme).to_owned());

        let mut root = el()
            .role("button")
            .label(a11y_label)
            .size(side, side)
            .center()
            .radius(radius)
            .continuous_corners()
            .focusable(enabled)
            .disabled(!enabled)
            .focus_ring_radius(radius);

        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(h) = self.help {
            root = root.help(h);
        }

        // Official `Arrow Buttons` (`483:5553`, `T3-P0-04`): Default role binds `_Control BG/Controls`
        // (`0.10 / 0.19 / 0.05` zero-stroke) rather than `_Control BG/Bordered`.
        let (mut styled, fg) = if self.role == ButtonRole::Default {
            let spec = eff_theme.control_bg(
                ControlBgRole::Controls,
                eff_state,
                false,
                self.window_active,
            );
            let mut n = apply_control_bg(
                root,
                ControlBgRole::Controls,
                eff_state,
                false,
                self.window_active,
                &eff_theme,
            );
            let motion = MacMotion::resolve(SPRING_CONTROL, eff_theme.reduce_motion);
            n = n.token_motion(motion);
            if eff_state == ControlState::Rest {
                n = apply_glass_press_energize(n, BUTTON_ARMED_PRESS_SCALE, &eff_theme);
            } else if eff_state == ControlState::Pressed && !eff_theme.reduce_motion {
                n = n.scale(BUTTON_ARMED_PRESS_SCALE);
            }
            (n, spec.fg)
        } else {
            apply_button_surface(
                root,
                ButtonSurfaceArgs {
                    role: self.role,
                    state: eff_state,
                    on: false,
                    window_active: self.window_active,
                    radius,
                    override_scale: None,
                },
                &eff_theme,
            )
        };
        if eff_state == ControlState::Rest {
            styled = apply_focus_ring_state(styled, false, Some(radius), &eff_theme);
        }

        // Official `Arrow Button/Font Size` (`11 / 13 / 13 / 13 / 13`, `T3-P0-04`).
        let glyph = metrics.arrow_font_size;
        let glyph_icon = if self.double_chevron {
            &MacIcon::CHEVRON_UP_DOWN
        } else {
            self.direction.icon()
        };
        let styled = styled.child(
            icon(glyph_icon, glyph)
                .key("arrow")
                .color(fg)
                .a11y_hidden(),
        );
        self.acts.apply(styled, enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::sizes::{BUTTON_RADIUS, CAPSULE_RADIUS_DIP};
    use rune::{Cx, Env, Runtime, col};

    #[derive(Default)]
    struct App {
        clicks: u32,
        toggled: bool,
        arrows: u32,
    }

    fn rect_of(rt: &Runtime<App>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .expect("keyed element")
            .rect
    }

    #[test]
    fn button_sizes_and_pill_radii_match_macos27_spec() {
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Mini), 4.0);
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Small), 5.0);
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Medium), 6.0);
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::Large), CAPSULE_RADIUS_DIP);
        assert_eq!(BUTTON_RADIUS.for_size(ControlSize::ExtraLarge), CAPSULE_RADIUS_DIP);

        fn view(_: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            let mut c = col().gap(6.0);
            for sz in ControlSize::ALL {
                c = c.child(
                    MacButton::new("Save")
                        .key(format!("btn-{}", sz.short_label()))
                        .role(ButtonRole::Prominent)
                        .size(sz)
                        .build(&th),
                );
                c = c.child(
                    MacArrowButton::new(ArrowDirection::Right)
                        .key(format!("arr-{}", sz.short_label()))
                        .size(sz)
                        .build(&th),
                );
            }
            c
        }

        let mut rt = Runtime::new(App::default(), view, (320.0, 520.0), Env::new(true, 1.5));
        rt.frame(0.0);

        for (sz, expected_h) in [
            (ControlSize::Mini, 16.0),
            (ControlSize::Small, 20.0),
            (ControlSize::Medium, 24.0),
            (ControlSize::Large, 28.0),
            (ControlSize::ExtraLarge, 36.0),
        ] {
            let br = rect_of(&rt, &format!("btn-{}", sz.short_label()));
            assert!((br[3] - expected_h).abs() < 0.1, "button height at {sz:?}: {br:?}");
            let ar = rect_of(&rt, &format!("arr-{}", sz.short_label()));
            assert!((ar[2] - expected_h).abs() < 0.1 && (ar[3] - expected_h).abs() < 0.1);
        }
    }

    #[test]
    fn button_roles_toggle_and_disabled_gate_interactions() {
        fn view(s: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::light();
            col()
                .gap(8.0)
                .child(
                    MacButton::new("Primary")
                        .key("primary")
                        .role(ButtonRole::Prominent)
                        .on_press(|s: &mut App| s.clicks += 1)
                        .build(&th),
                )
                .child(
                    MacButton::new("Disabled")
                        .key("disabled")
                        .role(ButtonRole::Destructive)
                        .disabled(true)
                        .on_press(|s: &mut App| s.clicks += 100)
                        .build(&th),
                )
                .child(
                    MacToggleButton::new("Pin", s.toggled)
                        .key("toggle")
                        .on_toggle(|s: &mut App| s.toggled = !s.toggled)
                        .build(&th),
                )
                .child(
                    MacIconButton::new(&MacIcon::PLUS)
                        .key("plus")
                        .role(ButtonRole::Glass)
                        .label("Add")
                        .on_press(|s: &mut App| s.clicks += 10)
                        .build(&th),
                )
                .child(
                    MacArrowButton::new(ArrowDirection::Left)
                        .key("back")
                        .on_press(|s: &mut App| s.arrows += 1)
                        .build(&th),
                )
        }

        let mut rt = Runtime::new(App::default(), view, (300.0, 300.0), Env::new(false, 1.0));
        rt.frame(0.0);

        for (key, expected) in [("primary", (1, false, 0)), ("toggle", (1, true, 0)), ("plus", (11, true, 0)), ("back", (11, true, 1))] {
            let r = rect_of(&rt, key);
            rt.pointer_down(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.pointer_up(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
            rt.frame(1.0 / 60.0);
            assert_eq!((rt.state.clicks, rt.state.toggled, rt.state.arrows), expected);
        }

        // Disabled button ignores clicks.
        let dr = rect_of(&rt, "disabled");
        rt.pointer_down(dr[0] + dr[2] * 0.5, dr[1] + dr[3] * 0.5);
        rt.pointer_up(dr[0] + dr[2] * 0.5, dr[1] + dr[3] * 0.5);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.clicks, 11);
    }

    #[test]
    fn borderless_arrow_and_button_interaction_match_macos27_spec() {
        // Prominent & Bordered buttons share weight 510.0 (never Semibold 600).
        let med_style = MacTypography::control_label(ControlSize::Medium, false);
        assert_eq!(med_style.weight, 510.0);

        // Borderless disabled has single 0.50 alpha (no layer_opacity double-dimming) and transparent fill.
        let light = MacTheme::light();
        let (_, bl_dis_fg) = apply_button_surface(
            el().size(60.0, 24.0),
            ButtonSurfaceArgs {
                role: ButtonRole::Borderless,
                state: ControlState::Disabled,
                on: false,
                window_active: true,
                radius: 6.0,
                override_scale: None,
            },
            &light,
        );
        assert!((bl_dis_fg.a - 0.50).abs() < 1e-4);

        // Arrow buttons use exact Arrow Button/Font Size (11/13/13/13/13) and circular radius 1000.
        assert_eq!(ButtonSizeMetrics::for_size(ControlSize::Mini).arrow_font_size, 11.0);
        assert_eq!(ButtonSizeMetrics::for_size(ControlSize::Medium).arrow_font_size, 13.0);

        // ArmedInside (0.97) -> ArmedOutside (1.0) -> Return/Escape 90ms pulse + Reduce Motion.
        let mut inter = MacButtonInteractionState::new();
        assert_eq!(inter.pointer_phase(), PointerPhase::Idle);
        assert!((inter.press_scale(false) - 1.0).abs() < 1e-4);

        inter.on_pointer_down([10.0, 10.0], false);
        assert_eq!(inter.pointer_phase(), PointerPhase::ArmedInside);
        assert!(inter.is_visually_pressed());
        for _ in 0..30 {
            inter.step(1.0 / 60.0, false);
        }
        assert!((inter.press_scale(false) - BUTTON_ARMED_PRESS_SCALE).abs() < 0.005);

        // Dragging outside disarms and restores scale toward 1.0; releasing outside cancels.
        assert_eq!(
            inter.on_pointer_move([80.0, 10.0], false, false),
            PointerPhase::ArmedOutside
        );
        assert!(!inter.is_visually_pressed());
        for _ in 0..30 {
            inter.step(1.0 / 60.0, false);
        }
        assert!((inter.press_scale(false) - 1.0).abs() < 0.005);
        assert_eq!(
            inter.on_pointer_up([80.0, 10.0], false, false),
            PointerEndOutcome::Cancelled
        );

        // Return / Escape triggers 90ms visual press pulse and settles cleanly.
        inter.trigger_return_pulse(false);
        assert!(inter.is_visually_pressed());
        inter.step(0.045, false);
        assert!(inter.is_visually_pressed());
        assert!(inter.press_scale(false) < 1.0);
        inter.step(0.050, false);
        assert!(!inter.is_visually_pressed());
        for _ in 0..40 {
            inter.step(1.0 / 60.0, false);
        }
        assert!((inter.press_scale(false) - 1.0).abs() < 1e-3);
        assert!(!inter.is_animating());

        // Reduce Motion suppresses shrink scale completely.
        inter.trigger_escape_pulse(true);
        assert_eq!(inter.press_scale(true), 1.0);
        assert!(!inter.is_animating());
    }

    #[test]
    fn button_interaction_state_critically_damped_monotonic_release_and_snap_freeze() {
        let dt = 0.0166_f32;
        for hold_frames in [1usize, 3, 6, 15] {
            let mut inter = MacButtonInteractionState::new();
            inter.on_pointer_down([14.0, 14.0], false);
            for _ in 0..hold_frames {
                inter.step(dt, false);
                assert!(
                    (0.0..=1.0).contains(&inter.press_progress()),
                    "press_progress out of [0,1] during hold={hold_frames}: {}",
                    inter.press_progress()
                );
            }
            let peak_press = inter.press_progress();
            assert!(peak_press > 0.0, "hold={hold_frames} must move press_progress > 0");

            let outcome = inter.on_pointer_up([14.0, 14.0], true, false);
            assert_eq!(outcome, PointerEndOutcome::Clicked);

            let mut prev = peak_press;
            let mut settled_ms: Option<f32> = None;
            for step in 1..=31 {
                inter.step(dt, false);
                let p = inter.press_progress();
                assert!(
                    p >= 0.0 && p <= prev + 1e-6,
                    "hold={hold_frames} step={step}: press_progress not monotonically non-increasing ({prev} -> {p})"
                );
                let sc = inter.press_scale(false);
                assert!(
                    (BUTTON_ARMED_PRESS_SCALE - 1e-6..=1.0 + 1e-6).contains(&sc),
                    "hold={hold_frames} step={step}: press_scale overshot bounds: {sc}"
                );
                if !inter.is_animating() && p == 0.0 && settled_ms.is_none() {
                    settled_ms = Some(step as f32 * dt * 1000.0);
                }
                prev = p;
            }
            let ms = settled_ms.expect("MacButtonInteractionState must settle within 500ms");
            assert!(
                ms <= 200.0,
                "hold={hold_frames}: press_progress must Snap-and-Freeze to 0.0 within <= 200ms, got {ms:.1}ms"
            );
            assert_eq!(inter.press_progress(), 0.0);
            assert_eq!(inter.press_scale(false), 1.0);
            assert!(!inter.is_animating());
        }

        // Hover progress also engages/releases monotonically and freezes <= 200ms.
        let mut inter = MacButtonInteractionState::new();
        inter.set_hovered(true, false);
        for _ in 0..8 {
            inter.step(dt, false);
        }
        assert!(inter.hover_progress() > 0.9);
        inter.set_hovered(false, false);
        let mut prev_h = inter.hover_progress();
        for step in 1..=13 {
            inter.step(dt, false);
            let h = inter.hover_progress();
            assert!(h >= 0.0 && h <= prev_h + 1e-6, "hover step={step} bounced: {prev_h} -> {h}");
            prev_h = h;
        }
        assert_eq!(inter.hover_progress(), 0.0);
        assert!(!inter.is_animating());
    }

    #[test]
    fn glass_icon_button_live_runtime_monotonic_release_and_isolated_icon() {
        fn view(_: &App, _: &mut Cx<App>) -> El {
            let th = MacTheme::dark();
            el().size(120.0, 120.0).center().child(
                MacIconButton::new(&MacIcon::SUN)
                    .key("glass-circle-btn")
                    .role(ButtonRole::Glass)
                    .size(ControlSize::Large)
                    .circular(true)
                    .label("Theme")
                    .on_press(|s: &mut App| s.clicks += 1)
                    .build(&th),
            )
        }

        let mut rt = Runtime::new(App::default(), view, (120.0, 120.0), Env::new(true, 2.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let info = |rt: &Runtime<App>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element '{key}'"))
        };

        let rest_btn = info(&rt, "glass-circle-btn");
        assert!(
            (rest_btn.rect[2] - 28.0).abs() < 0.1 && (rest_btn.rect[3] - 28.0).abs() < 0.1,
            "Large circular MacIconButton must stay locked at 28x28: {:?}",
            rest_btn.rect
        );
        let (cx, cy) = (
            rest_btn.rect[0] + rest_btn.rect[2] * 0.5,
            rest_btn.rect[1] + rest_btn.rect[3] * 0.5,
        );

        // Hold for 6 frames (~100ms) so P_PRESS & P_PRESS_SCALE fully engage before release.
        let dt = 0.0166_f64;
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        for _ in 0..6 {
            rt.frame(dt);
            let ic = info(&rt, "icon");
            assert!(
                (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
                "isolated icon sibling must stay unscaled (resting) during hold: scale={} moving={}",
                ic.scale,
                ic.moving
            );
        }
        let armed = info(&rt, "glass-circle-btn");
        assert!(armed.press > 0.3, "expected engaged press > 0.3, got {}", armed.press);
        assert!(armed.scale < 0.995, "expected inward shrink < 0.995, got {}", armed.scale);

        // Release and step 0..500ms @ 16.6ms.
        rt.pointer_up(cx, cy);
        rt.frame(0.0);
        assert_eq!(rt.state.clicks, 1, "icon overlay sibling must not swallow pointer click");

        let mut prev_press = info(&rt, "glass-circle-btn").press;
        let mut prev_scale = info(&rt, "glass-circle-btn").scale;
        let mut settled_ms: Option<f64> = None;

        for step in 1..=31 {
            rt.frame(dt);
            let e = info(&rt, "glass-circle-btn");
            let ic = info(&rt, "icon");
            assert!(
                (ic.scale - 1.0).abs() < 1e-6 && !ic.moving,
                "step={step}: icon sibling must stay unscaled (1:1 textureLoad) during release: scale={} moving={}",
                ic.scale,
                ic.moving
            );
            assert!(
                e.press >= 0.0 && e.press <= prev_press + 1e-6,
                "step={step}: Glass MacIconButton e.press bounced ({prev_press} -> {})",
                e.press
            );
            assert!(
                e.scale <= 1.0 + 1e-6 && e.scale >= prev_scale - 1e-6,
                "step={step}: Glass MacIconButton e.scale overshot or regressed ({prev_scale} -> {})",
                e.scale
            );
            if e.press == 0.0
                && (e.scale - 1.0).abs() < 1e-6
                && !e.moving
                && rt.wake_deadline().is_none()
                && settled_ms.is_none()
            {
                settled_ms = Some(step as f64 * dt * 1000.0);
            }
            prev_press = e.press;
            prev_scale = e.scale;
        }

        let ms = settled_ms.expect("Glass MacIconButton must reach exact rest within 500ms");
        assert!(
            ms <= 200.0,
            "Glass MacIconButton must settle to exact rest within <= 200ms, got {ms:.1}ms"
        );
    }
}
