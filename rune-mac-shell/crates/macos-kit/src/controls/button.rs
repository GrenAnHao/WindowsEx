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
mod tests;
