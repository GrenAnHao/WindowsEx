//! macOS 27.0.2 `MacProgressBar`, `MacProgressRing`, and 8-blade `MacSpinner`.
//!
//! Enforces official macOS 27 Liquid Glass specs (`track-2-glass-controls.md` §5 & `interactions.md` §4.3):
//! - `MacProgressBar`: `Small 6pt` / `Medium 10pt`, fixed `0.5 DIP` track outline (`4347:9852`),
//!   always-visible `0%` origin dot (`bar_h × bar_h`), `window_active` (`Active=True/False`)
//!   active/inactive tinting, Over-Glass `Accents - Vibrant/Blue` & `LINEAR_BURN`/`LINEAR_DODGE`
//!   blending, `48%` 2-stop indeterminate comet, and `0.25s` critically-damped determinate smoothing.
//! - `MacProgressRing`: `Small 16×16` / `Large 32×32` with unified `5.0 DIP` ring stroke (`4349:10450`),
//!   dual `0.5 DIP` inner/outer `Track - Outline`, 12 o'clock `5.0 DIP` `0%` origin dot, and
//!   `window_active` neutral gray demotion (`0.85 × 0.17 = 0.1445`).
//! - `MacSpinner`: official `16 / 32 DIP` sizes, container `opacity = 0.55`, 8 rounded blades
//!   (`2×5` covering `r = 3..8` at 16pt; `4×10` covering `r = 6..16` at 32pt), and strict
//!   arithmetic 8-step decay `[1.00, 0.15, 0.27, 0.39, 0.51, 0.63, 0.75, 0.87]`.

use std::f32::consts::{FRAC_PI_2, TAU};

use rune::shape::{LineCap, Shape};
use rune::{Color, Cycle, El, LoopSpec, Shadow, Spring, canvas, col, el, row, spacer, text};

use crate::interaction::Spring1D;
use crate::materials::apply_vibrant_blend;
use crate::motion::MacMotion;
use crate::theme::{ControlState, MacTheme, SurfaceContext};
use crate::tokens::colors::{FigmaBlendMode, srgb_rgba};
use crate::tokens::sizes::{
    CAPSULE_RADIUS_DIP, ControlSize, PROGRESS_BAR_MEDIUM_H_DIP, PROGRESS_BAR_SMALL_H_DIP,
    PROGRESS_RING_LARGE_DIP, PROGRESS_RING_SMALL_DIP,
};
use crate::tokens::typography::{MacTextStyleExt, MacTypography};

use super::{effective_state, resolved_theme};

/// Unified ring stroke thickness (`5.0 DIP`) for both `Small (16×16)` and `Large (32×32)`
/// `Circular - Determinate` progress rings (`4349:10450`).
pub const PROGRESS_RING_STROKE_WIDTH_DIP: f32 = 5.0;

/// Fixed track outline width (`0.5 DIP`) for Linear and Circular determinate tracks (`4347:9852`).
pub const PROGRESS_OUTLINE_WIDTH_DIP: f32 = 0.5;

/// Official `Linear - Indeterminate` (`488:144`) comet mask fraction (`48 / 100 DIP`).
pub const PROGRESS_INDETERMINATE_COMET_FRAC: f32 = 0.48;

/// Critically-damped `0.25s` spring for determinate progress bar transitions (`interactions.md` §4.3).
pub const PROGRESS_DETERMINATE_SPRING: Spring = Spring::new(0.25, 0.0);

/// Official `Circular - Indeterminate ("Spinner")` (`4349:11606`) container opacity (`0.55`).
pub const SPINNER_CONTAINER_OPACITY: f32 = 0.55;

/// Official 8-blade clockwise opacity decay ladder (`0°..315°`, arithmetic step `0.12`, `4349:11606`).
pub const SPINNER_BLADE_OPACITIES: [f32; 8] = [1.00, 0.15, 0.27, 0.39, 0.51, 0.63, 0.75, 0.87];

/// Critically-damped `0.25s` value smoother for determinate progress indicators
/// (`interactions.md` §4.3).
///
/// Feed jumping external progress updates (e.g. `0.20 -> 0.45`) into [`Self::set_target`] and step
/// per frame with [`Self::step`] to obtain a smooth, overshoot-free progress value. Under
/// `reduce_motion`, updates snap immediately without animation.
#[derive(Clone, Copy, Debug)]
pub struct MacProgressSmoothing {
    spring: Spring1D,
}

impl MacProgressSmoothing {
    /// Creates a new progress smoother settled at `initial` (clamped to `0.0..=1.0`).
    pub fn new(initial: f32) -> Self {
        let clamped = if initial.is_finite() {
            initial.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            spring: Spring1D::from_apple(clamped, 0.25, 1.0),
        }
    }

    /// Sets the target determinate progress (`0.0..=1.0`). Snaps immediately when `reduce_motion`
    /// is enabled.
    pub fn set_target(&mut self, target: f32, reduce_motion: bool) {
        let clamped = if target.is_finite() {
            target.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if reduce_motion {
            self.spring.snap(clamped);
        } else {
            self.spring.set_target(clamped);
        }
    }

    /// Snaps immediately to `value` (`0.0..=1.0`) with zero velocity.
    pub fn snap(&mut self, value: f32) {
        let clamped = if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.spring.snap(clamped);
    }

    /// Advances the critically-damped `0.25s` spring by `dt_secs` and returns the smoothed value.
    pub fn step(&mut self, dt_secs: f32) -> f32 {
        self.spring.step(dt_secs).clamp(0.0, 1.0)
    }

    /// Current smoothed progress value in `0.0..=1.0`.
    #[inline]
    pub fn value(&self) -> f32 {
        self.spring.value().clamp(0.0, 1.0)
    }

    /// Current target progress value in `0.0..=1.0`.
    #[inline]
    pub fn target(&self) -> f32 {
        self.spring.target().clamp(0.0, 1.0)
    }

    /// Returns `true` while the progress bar is actively animating toward its target.
    #[inline]
    pub fn is_animating(&self) -> bool {
        self.spring.is_animating()
    }
}

impl Default for MacProgressSmoothing {
    fn default() -> Self {
        Self::new(0.0)
    }
}

/// Height preset for [`MacProgressBar`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ProgressBarSize {
    /// `6.0 DIP` (`PROGRESS_BAR_SMALL_H_DIP`).
    Small,
    /// `10.0 DIP` (`PROGRESS_BAR_MEDIUM_H_DIP`).
    #[default]
    Medium,
}

impl ProgressBarSize {
    #[inline]
    pub const fn height_dip(self) -> f32 {
        match self {
            Self::Small => PROGRESS_BAR_SMALL_H_DIP,
            Self::Medium => PROGRESS_BAR_MEDIUM_H_DIP,
        }
    }

    #[inline]
    pub const fn from_control_size(size: ControlSize) -> Self {
        match size {
            ControlSize::Mini | ControlSize::Small => Self::Small,
            ControlSize::Medium | ControlSize::Large | ControlSize::ExtraLarge => Self::Medium,
        }
    }
}

/// Diameter preset for [`MacProgressRing`] and [`MacSpinner`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ProgressRingSize {
    /// `16.0 DIP` (`PROGRESS_RING_SMALL_DIP`).
    #[default]
    Small,
    /// `32.0 DIP` (`PROGRESS_RING_LARGE_DIP`).
    Large,
}

impl ProgressRingSize {
    #[inline]
    pub const fn diameter_dip(self) -> f32 {
        match self {
            Self::Small => PROGRESS_RING_SMALL_DIP,
            Self::Large => PROGRESS_RING_LARGE_DIP,
        }
    }

    /// Unified `5.0 DIP` ring stroke thickness for both `Small (16×16)` and `Large (32×32)`
    /// (`4349:10450`: `Outer 16 - Inner 6` and `Outer 32 - Inner 22`).
    #[inline]
    pub const fn stroke_width(self) -> f32 {
        let _ = self;
        PROGRESS_RING_STROKE_WIDTH_DIP
    }

    /// Maps a `ControlSize` onto the two official macOS 27 ring/spinner tiers (`16 / 32 DIP`).
    #[inline]
    pub const fn from_control_size(size: ControlSize) -> Self {
        match size {
            ControlSize::Mini | ControlSize::Small | ControlSize::Medium => Self::Small,
            ControlSize::Large | ControlSize::ExtraLarge => Self::Large,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ProgressColors {
    track_fill: Color,
    track_outline: Color,
    fill_color: Color,
    blend_track_over_glass: bool,
    blend_fill_over_glass: bool,
}

fn resolve_progress_colors(
    theme: &MacTheme,
    enabled: bool,
    window_active: bool,
) -> ProgressColors {
    let palette = theme.palette();
    let over_glass = theme.context == SurfaceContext::OverGlass && !theme.reduce_transparency;
    let base_ink = if theme.dark { Color::WHITE } else { Color::BLACK };

    if theme.reduce_transparency {
        let track_fill = if theme.dark {
            srgb_rgba(52, 54, 62, 0.96)
        } else {
            srgb_rgba(220, 222, 228, 0.96)
        };
        let track_outline = base_ink.alpha(if theme.high_contrast { 0.45 } else { 0.24 });
        let fill_color = if enabled && window_active {
            theme.accent_color().alpha(0.99)
        } else if theme.dark {
            srgb_rgba(124, 126, 134, 0.96)
        } else {
            srgb_rgba(150, 152, 160, 0.96)
        };
        return ProgressColors {
            track_fill,
            track_outline,
            fill_color,
            blend_track_over_glass: false,
            blend_fill_over_glass: false,
        };
    }

    // `_Tracks - Unfilled (4346:10438)`:
    // - Active=True Idle: Labels/Primary (0.85) * 0.10 = 0.085; Disabled: 0.85 * 0.06 = 0.051.
    // - Active=False Idle: 0.85 * 0.06 = 0.051; Disabled: 0.85 * 0.10 = 0.085.
    let track_alpha = match (window_active, enabled) {
        (true, true) => 0.85 * 0.10,
        (true, false) => 0.85 * 0.06,
        (false, true) => 0.85 * 0.06,
        (false, false) => 0.85 * 0.10,
    };
    let track_fill = base_ink.alpha(track_alpha);
    let track_outline = if theme.high_contrast {
        base_ink.alpha(if theme.dark { 0.30 } else { 0.28 })
    } else {
        palette.progress_track_stroke
    };

    // `_Tracks - Filled (4346:10480)`:
    // - Active=True enabled: Accents/Blue (ContentArea) or Accents - Vibrant/Blue (OverGlass).
    // - Active=False enabled: neutral Labels/Primary (0.85) * 0.17 = 0.1445.
    // - Disabled: neutral Labels/Primary (0.85) * 0.06 = 0.051.
    let (fill_color, blend_fill_over_glass) = if enabled && window_active {
        let c = if over_glass {
            theme.accent.vibrant(theme.dark, theme.high_contrast)
        } else {
            theme.accent_color()
        };
        (c, false)
    } else if enabled {
        (base_ink.alpha(0.85 * 0.17), over_glass)
    } else {
        (base_ink.alpha(0.85 * 0.06), over_glass)
    };

    ProgressColors {
        track_fill,
        track_outline,
        fill_color,
        blend_track_over_glass: over_glass,
        blend_fill_over_glass,
    }
}

/// Linear macOS 27 determinate or indeterminate progress bar (`Small 6pt` / `Medium 10pt`).
pub struct MacProgressBar {
    value: Option<f32>,
    bar_size: Option<ProgressBarSize>,
    width: Option<f32>,
    label: Option<String>,
    show_percentage: bool,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
}

impl MacProgressBar {
    pub fn new(value: Option<f32>) -> Self {
        Self {
            value,
            bar_size: None,
            width: Some(180.0),
            label: None,
            show_percentage: false,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
        }
    }

    pub fn bar_size(mut self, size: ProgressBarSize) -> Self {
        self.bar_size = Some(size);
        self
    }

    pub fn width(mut self, width: Option<f32>) -> Self {
        self.width = width.map(|w| w.max(20.0));
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn show_percentage(mut self, show: bool) -> Self {
        self.show_percentage = show;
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

    /// Controls `Active=True` (accent blue) vs `Active=False` (inactive window neutral gray
    /// `0.85 × 0.17 = 0.1445`) styling (`4347:9803..9845`).
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    #[allow(clippy::too_many_lines)]
    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();

        let bar_sz = self
            .bar_size
            .unwrap_or_else(|| ProgressBarSize::from_control_size(eff_theme.control_size));
        let bar_h = bar_sz.height_dip();
        let clamped = self.value.map(|v| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });

        let colors = resolve_progress_colors(&eff_theme, enabled, self.window_active);
        let vib_blend = if eff_theme.dark {
            FigmaBlendMode::LinearDodge
        } else {
            FigmaBlendMode::LinearBurn
        };

        let mut root = col().role("progressbar").gap(4.0);
        if let Some(k) = self.key {
            root = root.key(k);
        }
        root = match self.width {
            Some(w) => root.w(w),
            None => root.w_full(),
        };

        if let Some(v) = clamped {
            root = root
                .range_value(f64::from(v), 0.0, 1.0)
                .a11y_value(format!("{}%", (v * 100.0).round()));
        } else if let Some(l) = &self.label {
            root = root.label(l.clone());
        }

        if self.label.is_some() || (self.show_percentage && clamped.is_some()) {
            let mut hdr = row().key("header").w_full().gap(8.0).center_y().a11y_hidden();
            if let Some(l) = self.label {
                root = root.label(l.clone());
                hdr = hdr.child(
                    text(l)
                        .key("label")
                        .font(MacTypography::control_label(eff_theme.control_size, false))
                        .color(if enabled {
                            palette.label_primary
                        } else {
                            palette.label_tertiary
                        }),
                );
            }
            hdr = hdr.child(spacer());
            if let (true, Some(v)) = (self.show_percentage, clamped) {
                hdr = hdr.child(
                    text(format!("{}%", (v * 100.0).round()))
                        .key("pct")
                        .font(
                            MacTypography::control_label(eff_theme.control_size, false)
                                .tabular_nums(),
                        )
                        .color(if enabled {
                            palette.label_secondary
                        } else {
                            palette.label_tertiary
                        }),
                );
            }
            root = root.child(hdr);
        }

        // Fixed `0.5 DIP` track outline (`4347:9852`, `1.0 DIP` under High Contrast) via inset
        // stroke on a dedicated unclipped overlay sibling so it never snaps up to `1.0 DIP` at 1x
        // DPI and never mixes outer shadow + `clip_rounded`.
        let outline_w = if eff_theme.high_contrast {
            1.0
        } else {
            PROGRESS_OUTLINE_WIDTH_DIP
        };

        let mut track_clip = row()
            .key("track-clip")
            .w_full()
            .h(bar_h)
            .radius(CAPSULE_RADIUS_DIP)
            .clip_rounded(CAPSULE_RADIUS_DIP)
            .a11y_hidden();
        track_clip = if colors.blend_track_over_glass {
            apply_vibrant_blend(track_clip, &eff_theme, colors.track_fill, vib_blend)
        } else {
            track_clip.fill(colors.track_fill)
        };

        let det_motion = MacMotion::resolve(PROGRESS_DETERMINATE_SPRING, eff_theme.reduce_motion);

        track_clip = track_clip.child(match clamped {
            Some(v) => {
                // Official `121:12208` (`486:10444`, `487:177`): ALWAYS enforce `.min_w(bar_h)`
                // even at `v == 0.0` so the leading `0%` origin dot (`bar_h × bar_h`) is visible.
                let mut f = el()
                    .key("fill")
                    .h_full()
                    .w_frac(v)
                    .min_w(bar_h)
                    .radius(CAPSULE_RADIUS_DIP)
                    .token_motion(det_motion)
                    .a11y_hidden();
                f = if colors.blend_fill_over_glass {
                    apply_vibrant_blend(f, &eff_theme, colors.fill_color, vib_blend)
                } else {
                    f.fill(colors.fill_color)
                };
                f
            }
            None => {
                // Official `Linear - Indeterminate` (`488:144`): `48%` mask width with clean
                // 2-stop linear transparency gradient (`0.0 -> 1.0`) to rounded solid leading head.
                let comet = el()
                    .key("fill")
                    .h_full()
                    .w_frac(PROGRESS_INDETERMINATE_COMET_FRAC)
                    .radius(CAPSULE_RADIUS_DIP)
                    .linear_gradient(
                        FRAC_PI_2,
                        [
                            (0.0, colors.fill_color.alpha(0.0)),
                            (1.0, colors.fill_color),
                        ],
                    )
                    .a11y_hidden();
                if eff_theme.reduce_motion || !enabled {
                    row()
                        .key("fill-static-host")
                        .w_full()
                        .h_full()
                        .center()
                        .a11y_hidden()
                        .child(comet)
                } else {
                    comet.looping(LoopSpec::slide(1.35, [-0.95, 0.0], [2.05, 0.0]))
                }
            }
        });

        let track_outline = el()
            .key("track-outline")
            .w_full()
            .h(bar_h)
            .absolute(0.0, 0.0)
            .radius(CAPSULE_RADIUS_DIP)
            .box_shadow(Shadow {
                x: 0.0,
                y: 0.0,
                blur: 0.0,
                spread: outline_w,
                color: colors.track_outline,
                inset: true,
            })
            .a11y_hidden();

        let track = el()
            .key("track")
            .w_full()
            .h(bar_h)
            .a11y_hidden()
            .child(track_clip)
            .child(track_outline);

        root.child(track)
    }
}

/// Circular macOS 27 progress ring (`Small 16pt` / `Large 32pt`) with unified `5.0 DIP` ring
/// stroke, dual `0.5 DIP` inner/outer outlines, and `0%` 12 o'clock origin dot.
pub struct MacProgressRing {
    value: Option<f32>,
    ring_size: Option<ProgressRingSize>,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    window_active: bool,
    key: Option<String>,
}

impl MacProgressRing {
    pub fn new(value: Option<f32>) -> Self {
        Self {
            value,
            ring_size: None,
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            window_active: true,
            key: None,
        }
    }

    pub fn ring_size(mut self, ring_size: ProgressRingSize) -> Self {
        self.ring_size = Some(ring_size);
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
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

    /// Controls `Active=True` (accent blue) vs `Active=False` (inactive window neutral gray
    /// `0.85 × 0.17 = 0.1445`) styling (`4349:10998..11106`).
    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    fn circle_points(cx: f32, cy: f32, r: f32, frac: f32) -> Vec<[f32; 2]> {
        let clamped = frac.clamp(0.0, 1.0);
        if clamped <= 0.0 || r <= 0.0 {
            return Vec::new();
        }
        let steps = ((clamped * 48.0).ceil() as usize).max(2);
        (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                let a = t * clamped * TAU - FRAC_PI_2;
                [cx + r * a.cos(), cy + r * a.sin()]
            })
            .collect()
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;

        let ring_sz = self
            .ring_size
            .unwrap_or_else(|| ProgressRingSize::from_control_size(eff_theme.control_size));
        let d = ring_sz.diameter_dip();
        let sw = ring_sz.stroke_width();
        let r = (d - sw) * 0.5;
        let c = d * 0.5;

        let colors = resolve_progress_colors(&eff_theme, enabled, self.window_active);
        let outline_w = if eff_theme.high_contrast {
            1.0
        } else {
            PROGRESS_OUTLINE_WIDTH_DIP
        };

        // Paint circular strokes at full alpha onto a single composited layer (`layer_opacity`)
        // whenever `alpha < 1.0` so neighbouring polyline joints never double-blend (`shape.rs:8-11`).
        let track_pts = Self::circle_points(c, c, r, 1.0);
        let track_shape = Shape::new().stroke_with(
            track_pts,
            true,
            sw,
            LineCap::Round,
            colors.track_fill.alpha(1.0),
        );

        // Dual `0.5 DIP` inner + outer `Track - Outline` strokes (`4349:10824`, `4349:10439`).
        let r_outer = (c - outline_w * 0.5).max(0.5);
        let r_inner = (c - sw + outline_w * 0.5).max(0.5);
        let outer_pts = Self::circle_points(c, c, r_outer, 1.0);
        let inner_pts = Self::circle_points(c, c, r_inner, 1.0);
        let outline_rgb = colors.track_outline.alpha(1.0);
        let outline_shape = Shape::new()
            .stroke_with(outer_pts, true, outline_w, LineCap::Round, outline_rgb)
            .stroke_with(inner_pts, true, outline_w, LineCap::Round, outline_rgb);

        let mut root = el().role("progressbar").size(d, d);
        if let Some(k) = self.key {
            root = root.key(k);
        }
        if let Some(l) = self.label {
            root = root.label(l);
        }

        let clamped = self.value.map(|v| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        if let Some(v) = clamped {
            root = root
                .range_value(f64::from(v), 0.0, 1.0)
                .a11y_value(format!("{}%", (v * 100.0).round()));
        }

        let mut track_el = canvas(track_shape)
            .key("ring-track")
            .size(d, d)
            .absolute(0.0, 0.0)
            .a11y_hidden();
        if colors.track_fill.a < 0.999 {
            track_el = track_el.layer_opacity(colors.track_fill.a);
        }

        let mut outline_el = canvas(outline_shape)
            .key("ring-track-outline")
            .size(d, d)
            .absolute(0.0, 0.0)
            .a11y_hidden();
        if colors.track_outline.a < 0.999 {
            outline_el = outline_el.layer_opacity(colors.track_outline.a);
        }

        root = root.child(track_el).child(outline_el);

        match clamped {
            Some(v) if v <= 0.0001 => {
                // Official `0%` 12 o'clock origin dot (`4349:10818`, `4349:10430`): `5.0 × 5.0 DIP`.
                root = root.child(
                    el().key("ring-origin-dot")
                        .size(sw, sw)
                        .absolute(c - sw * 0.5, 0.0)
                        .radius(sw * 0.5)
                        .fill(colors.fill_color)
                        .a11y_hidden(),
                );
            }
            Some(v) => {
                let arc_pts = Self::circle_points(c, c, r, v);
                if !arc_pts.is_empty() {
                    let translucent = colors.fill_color.a < 0.999;
                    let arc_rgb = if translucent {
                        colors.fill_color.alpha(1.0)
                    } else {
                        colors.fill_color
                    };
                    let arc_shape =
                        Shape::new().stroke_with(arc_pts, v >= 0.999, sw, LineCap::Round, arc_rgb);
                    let mut arc_el = canvas(arc_shape)
                        .key("ring-arc")
                        .size(d, d)
                        .absolute(0.0, 0.0)
                        .a11y_hidden();
                    if translucent {
                        arc_el = arc_el.layer_opacity(colors.fill_color.a);
                    }
                    root = root.child(arc_el);
                }
            }
            None => {
                let arc_pts = Self::circle_points(c, c, r, 0.72);
                if !arc_pts.is_empty() {
                    let translucent = colors.fill_color.a < 0.999;
                    let arc_rgb = if translucent {
                        colors.fill_color.alpha(1.0)
                    } else {
                        colors.fill_color
                    };
                    let arc_shape =
                        Shape::new().stroke_with(arc_pts, false, sw, LineCap::Round, arc_rgb);
                    let mut arc_el = canvas(arc_shape)
                        .key("ring-arc")
                        .size(d, d)
                        .absolute(0.0, 0.0)
                        .a11y_hidden();
                    if translucent {
                        arc_el = arc_el.layer_opacity(colors.fill_color.a);
                    }
                    if enabled && !eff_theme.reduce_motion {
                        arc_el = arc_el.looping(LoopSpec::rotation(0.9));
                    }
                    root = root.child(arc_el);
                }
            }
        }

        root
    }
}

/// Official macOS 27 8-blade radial spinner (`Small 16×16` / `Large 32×32`, container `opacity = 0.55`,
/// arithmetic 8-step decay `[1.00, 0.15, 0.27, 0.39, 0.51, 0.63, 0.75, 0.87]`).
pub struct MacSpinner {
    diameter: Option<f32>,
    spinner_size: Option<ProgressRingSize>,
    color: Option<Color>,
    label: Option<String>,
    size: Option<ControlSize>,
    context: Option<SurfaceContext>,
    state: ControlState,
    disabled: bool,
    key: Option<String>,
}

/// Exact arithmetic 8-step decay cycle stops matching [`SPINNER_BLADE_OPACITIES`] at `t = 0.0`
/// for clockwise phases `i / 8.0` (`Cycle::sample` uses `frac(t / period - phase)`).
const SPINNER_STOPS: &[(f32, f32)] = &[
    (0.000, 1.00),
    (0.125, 0.87),
    (0.250, 0.75),
    (0.375, 0.63),
    (0.500, 0.51),
    (0.625, 0.39),
    (0.750, 0.27),
    (0.875, 0.15),
    (1.000, 0.15),
];

impl MacSpinner {
    /// Official macOS 27 Tahoe radial spinner uses 8 rounded blades (`4349:11606`).
    pub const BLADE_COUNT: usize = 8;

    pub fn new() -> Self {
        Self {
            diameter: None,
            spinner_size: None,
            color: None,
            label: None,
            size: None,
            context: None,
            state: ControlState::Rest,
            disabled: false,
            key: None,
        }
    }

    /// Explicitly selects `Small (16×16)` or `Large (32×32)` official macOS 27 spinner size.
    pub fn spinner_size(mut self, spinner_size: ProgressRingSize) -> Self {
        self.spinner_size = Some(spinner_size);
        self
    }

    pub fn diameter(mut self, diameter: f32) -> Self {
        self.diameter = diameter.is_finite().then_some(diameter.clamp(10.0, 64.0));
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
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

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Official blade stroke width (`d * 0.125`: `2.0 DIP` at `16×16`, `4.0 DIP` at `32×32`).
    #[inline]
    pub fn blade_width_for(diameter: f32) -> f32 {
        diameter * 0.125
    }

    /// Computes `[inner_pt, outer_pt]` centerline coordinates for blade `index` in `0..8`.
    ///
    /// Endpoints are inset by `blade_width * 0.5` so that `LineCap::Round` extends to the exact
    /// official visual radial bounds:
    /// - `16×16`: `2.0 × 5.0 DIP` blades spanning `r = 3.0..8.0` (flush with outer diameter, zero clip)
    /// - `32×32`: `4.0 × 10.0 DIP` blades spanning `r = 6.0..16.0`
    pub fn blade_segment(index: usize, diameter: f32) -> ([f32; 2], [f32; 2]) {
        let c = diameter * 0.5;
        let half_w = Self::blade_width_for(diameter) * 0.5;
        let r_in_visual = diameter * (3.0 / 16.0);
        let r_out_visual = diameter * 0.5;
        let seg_r_in = r_in_visual + half_w;
        let seg_r_out = r_out_visual - half_w;
        let angle = (index as f32 / Self::BLADE_COUNT as f32) * TAU - FRAC_PI_2;
        let (dx, dy) = (angle.cos(), angle.sin());
        (
            [c + seg_r_in * dx, c + seg_r_in * dy],
            [c + seg_r_out * dx, c + seg_r_out * dy],
        )
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let eff_theme = resolved_theme(theme, self.size, self.context);
        let eff_state = effective_state(self.state, self.disabled);
        let enabled = eff_state != ControlState::Disabled;
        let palette = eff_theme.palette();

        let d = self.diameter.unwrap_or_else(|| {
            self.spinner_size
                .unwrap_or_else(|| ProgressRingSize::from_control_size(eff_theme.control_size))
                .diameter_dip()
        });
        let blade_width = Self::blade_width_for(d);
        let ink = self.color.unwrap_or(if enabled {
            palette.label_primary
        } else {
            palette.label_tertiary
        });
        let container_opacity = if eff_theme.high_contrast {
            0.88
        } else {
            SPINNER_CONTAINER_OPACITY
        };

        let mut root = el()
            .role("progressbar")
            .label(
                self.label
                    .unwrap_or_else(|| eff_theme.tr("Loading", "正在加载").to_owned()),
            )
            .size(d, d)
            .layer_opacity(container_opacity)
            .pixel_snap(false);
        if let Some(k) = self.key {
            root = root.key(k);
        }

        for (i, &still) in SPINNER_BLADE_OPACITIES.iter().enumerate() {
            let (p0, p1) = Self::blade_segment(i, d);
            let blade_shape = Shape::new().line(p0, p1, blade_width, LineCap::Round, ink);
            let phase = i as f32 / Self::BLADE_COUNT as f32;

            let blade = canvas(blade_shape)
                .key(format!("blade-{i}"))
                .size(d, d)
                .absolute(0.0, 0.0)
                .a11y_hidden();

            let blade = if eff_theme.reduce_motion || !enabled {
                blade.opacity(still)
            } else {
                blade.cycle(Cycle {
                    period: 0.85,
                    phase,
                    stops: SPINNER_STOPS,
                    still,
                    fps: Cycle::DISPLAY_RATE,
                })
            };
            root = root.child(blade);
        }

        root
    }
}

impl Default for MacSpinner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
