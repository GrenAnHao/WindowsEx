//! Unified macOS 27 `MacTheme` context, `SurfaceContext`, `GlassBackdropMode`, `ControlState`,
//! and bilingual (`En / Zh`) helpers.

use rune::Color;

use crate::motion::MacMotionProfile;
use crate::optical::{ComponentTuningSpec, OpticalComponentKind, resolve_registered_tuning};
use crate::tokens::colors::{
    ControlBgRole, ControlBgSpec, MacAccent, MacColorPalette, resolve_control_bg, srgb_rgba,
};
use crate::tokens::sizes::ControlSize;

/// Surface context matching macOS 27 Figma `Context` variable mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum SurfaceContext {
    /// Standard window/sheet/form content area (`Context = "Content Area"`).
    #[default]
    ContentArea,
    /// Floating controls rendered directly atop translucent Liquid Glass (`Context = "Over-glass"`).
    OverGlass,
}

/// Backdrop blur backend selection allowing `macos-kit-studio` and desktop shells to share
/// identical `macos-kit` component trees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum GlassBackdropMode {
    /// Real-time GPU in-window backdrop blur (`El::backdrop_blur(sigma)`). Default for apps and Studio.
    #[default]
    InWindowBlur,
    /// Blur provided externally by the host window compositor (e.g. Win11 DirectComposition
    /// `HostBackdropController`); disables redundant in-window `backdrop_blur` passes.
    ExternalHostBackdrop,
}

/// UI localization language for built-in macOS 27 controls and overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacLanguage {
    #[default]
    En,
    Zh,
}

/// Shared visual/interactive state for controls, chrome, containers, and overlays.
///
/// `Rest` delegates live hover and press feedback to Rune's runtime; other variants force
/// a deterministic visual state for component galleries, testing, or disabled states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum ControlState {
    #[default]
    Rest,
    Hover,
    Pressed,
    Focus,
    Disabled,
}

/// Immutable, `Copy` theme configuration threaded into every `macos-kit` component builder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MacTheme {
    pub dark: bool,
    pub high_contrast: bool,
    pub accent: MacAccent,
    pub control_size: ControlSize,
    pub context: SurfaceContext,
    pub backdrop_mode: GlassBackdropMode,
    pub reduce_transparency: bool,
    pub reduce_motion: bool,
    pub dpi_scale: f32,
    pub language: MacLanguage,
    /// Optional registered live optical/physics tuning profile (`0` = official presets only).
    pub optical_profile_id: u32,
}

impl Default for MacTheme {
    fn default() -> Self {
        Self::light()
    }
}

impl MacTheme {
    /// Default macOS 27 Light appearance (`Medium` controls, `ContentArea`, `InWindowBlur`).
    #[inline]
    pub const fn light() -> Self {
        Self {
            dark: false,
            high_contrast: false,
            accent: MacAccent::Blue,
            control_size: ControlSize::Medium,
            context: SurfaceContext::ContentArea,
            backdrop_mode: GlassBackdropMode::InWindowBlur,
            reduce_transparency: false,
            reduce_motion: false,
            dpi_scale: 1.0,
            language: MacLanguage::En,
            optical_profile_id: 0,
        }
    }

    /// Default macOS 27 Dark appearance (`Medium` controls, `ContentArea`, `InWindowBlur`).
    #[inline]
    pub const fn dark() -> Self {
        Self {
            dark: true,
            ..Self::light()
        }
    }

    #[inline]
    pub const fn with_dark(mut self, dark: bool) -> Self {
        self.dark = dark;
        self
    }

    #[inline]
    pub const fn with_high_contrast(mut self, high_contrast: bool) -> Self {
        self.high_contrast = high_contrast;
        self
    }

    #[inline]
    pub const fn with_accent(mut self, accent: MacAccent) -> Self {
        self.accent = accent;
        self
    }

    #[inline]
    pub const fn with_size(mut self, size: ControlSize) -> Self {
        self.control_size = size;
        self
    }

    #[inline]
    pub const fn with_context(mut self, context: SurfaceContext) -> Self {
        self.context = context;
        self
    }

    #[inline]
    pub const fn with_backdrop_mode(mut self, mode: GlassBackdropMode) -> Self {
        self.backdrop_mode = mode;
        self
    }

    #[inline]
    pub const fn with_reduce_transparency(mut self, reduce_transparency: bool) -> Self {
        self.reduce_transparency = reduce_transparency;
        self
    }

    #[inline]
    pub const fn with_reduce_motion(mut self, reduce_motion: bool) -> Self {
        self.reduce_motion = reduce_motion;
        self
    }

    #[inline]
    pub const fn with_dpi_scale(mut self, dpi_scale: f32) -> Self {
        self.dpi_scale = dpi_scale;
        self
    }

    #[inline]
    pub const fn with_language(mut self, language: MacLanguage) -> Self {
        self.language = language;
        self
    }

    #[inline]
    pub const fn with_optical_profile(mut self, optical_profile_id: u32) -> Self {
        self.optical_profile_id = optical_profile_id;
        self
    }

    /// Resolves effective optical & physics tuning for `kind`, honoring any live tuning profile
    /// attached via [`Self::with_optical_profile`].
    #[inline]
    pub fn resolve_component_tuning(self, kind: OpticalComponentKind) -> ComponentTuningSpec {
        resolve_registered_tuning(self.optical_profile_id, kind, self.control_size)
    }

    /// Returns a copy configured for [`SurfaceContext::OverGlass`].
    #[inline]
    pub const fn over_glass(self) -> Self {
        self.with_context(SurfaceContext::OverGlass)
    }

    /// Returns a copy configured for [`SurfaceContext::ContentArea`].
    #[inline]
    pub const fn content_area(self) -> Self {
        self.with_context(SurfaceContext::ContentArea)
    }

    /// Sanitized DPI scale factor (`>= 1.0` fallback for invalid values).
    #[inline]
    pub fn safe_dpi_scale(self) -> f32 {
        if self.dpi_scale.is_finite() && self.dpi_scale > 0.0 {
            self.dpi_scale
        } else {
            1.0
        }
    }

    /// Physical 1px hairline width expressed in DIPs (`(1.0 / dpi_scale).clamp(0.25, 1.0)`).
    #[inline]
    pub fn hairline_dip(self) -> f32 {
        (1.0 / self.safe_dpi_scale()).clamp(0.25, 1.0)
    }

    /// Resolves the complete 63-token semantic palette for this theme's `(dark, high_contrast)`.
    #[inline]
    pub fn palette(self) -> MacColorPalette {
        MacColorPalette::resolve(self.dark, self.high_contrast)
    }

    /// Active system accent color (honoring Light/Dark and Increased Contrast).
    #[inline]
    pub fn accent_color(self) -> Color {
        self.accent.color(self.dark, self.high_contrast)
    }

    /// Active Vibrant accent color (honoring Light/Dark and Increased Contrast).
    #[inline]
    pub fn accent_vibrant(self) -> Color {
        self.accent.vibrant(self.dark, self.high_contrast)
    }

    /// Standard window background fill (`#FFFFFF` light / `#1E1E1E` dark).
    #[inline]
    pub fn window_bg(self) -> Color {
        self.palette().window_bg
    }

    /// Primary content surface fill adapted to `ContentArea` vs `OverGlass` and `reduce_transparency`.
    #[inline]
    pub fn surface_fill(self) -> Color {
        if self.reduce_transparency {
            if self.dark {
                srgb_rgba(32, 34, 42, 0.97)
            } else {
                srgb_rgba(248, 249, 252, 0.98)
            }
        } else if self.context == SurfaceContext::OverGlass {
            if self.dark {
                Color::WHITE.alpha(0.11)
            } else {
                Color::BLACK.alpha(0.06)
            }
        } else if self.dark {
            srgb_rgba(38, 38, 42, 0.92)
        } else {
            srgb_rgba(255, 255, 255, 0.96)
        }
    }

    #[inline]
    pub fn label_primary(self) -> Color {
        self.palette().label_primary
    }

    #[inline]
    pub fn label_secondary(self) -> Color {
        self.palette().label_secondary
    }

    #[inline]
    pub fn label_tertiary(self) -> Color {
        self.palette().label_tertiary
    }

    /// Keyboard focus ring color derived from active system accent (`0.50` default opacity
    /// matching macOS 27 `479:5498` / `4336:13801`; elevated `0.95` opacity in IC mode).
    #[inline]
    pub fn focus_ring_color(self) -> Color {
        self.accent_color()
            .alpha(if self.high_contrast { 0.95 } else { 0.50 })
    }

    /// Resolves `_Control BG` state colors for this theme's polarity, IC, accent, and context.
    #[inline]
    pub fn control_bg(
        self,
        role: ControlBgRole,
        state: ControlState,
        on: bool,
        window_active: bool,
    ) -> ControlBgSpec {
        resolve_control_bg(
            role,
            self.dark,
            self.high_contrast,
            self.accent,
            self.context,
            state,
            on,
            window_active,
        )
    }

    /// Selects localized English or Simplified Chinese text according to `self.language`.
    #[inline]
    pub const fn tr(self, en: &'static str, zh: &'static str) -> &'static str {
        match self.language {
            MacLanguage::En => en,
            MacLanguage::Zh => zh,
        }
    }

    /// Motion policy profile synchronized with `self.reduce_motion`.
    #[inline]
    pub const fn motion_profile(self) -> MacMotionProfile {
        MacMotionProfile::new(self.reduce_motion)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fluent_builders_and_hairline_math_behave_correctly() {
        let t = MacTheme::dark()
            .with_size(ControlSize::Large)
            .with_accent(MacAccent::Purple)
            .with_high_contrast(true)
            .with_dpi_scale(2.0)
            .over_glass()
            .with_language(MacLanguage::Zh);

        assert!(t.dark);
        assert!(t.high_contrast);
        assert_eq!(t.control_size, ControlSize::Large);
        assert_eq!(t.context, SurfaceContext::OverGlass);
        assert!((t.hairline_dip() - 0.5).abs() < 1e-6);
        assert_eq!(t.tr("Open", "打开"), "打开");

        // Official macOS 27 focus ring default opacity is 0.50 (IC boosts to 0.95).
        assert!((MacTheme::light().focus_ring_color().a - 0.50).abs() < 1e-6);
        assert!((MacTheme::dark().focus_ring_color().a - 0.50).abs() < 1e-6);
        assert!((t.focus_ring_color().a - 0.95).abs() < 1e-6);

        // Invalid DPI falls back safely to 1.0 DIP hairline.
        let bad = t.with_dpi_scale(f32::NAN);
        assert!((bad.hairline_dip() - 1.0).abs() < 1e-6);
    }
}
