//! All 22 official macOS 27.0.2 `Text Styles` (11 semantic roles × Regular / Emphasized)
//! plus `.tabular_nums()` (`'tnum' 1`) and control-size label helpers.

use rune::TextStyle;

use crate::tokens::sizes::{ControlSize, GLOBAL_FONT_SIZE};

/// Total official macOS 27 text style definitions (11 roles × 2 weights).
pub const MAC_TEXT_STYLE_COUNT: usize = 22;

/// Official SF Pro variable weight axis stops decoded from `macOS 27 (Community).fig`
/// (`tokens/styles.json` & `0:1531`).
pub const FONT_WEIGHT_REGULAR: f32 = 400.0;
pub const FONT_WEIGHT_MEDIUM: f32 = 510.0;
pub const FONT_WEIGHT_SEMIBOLD: f32 = 590.0;
pub const FONT_WEIGHT_BOLD: f32 = 700.0;
pub const FONT_WEIGHT_HEAVY: f32 = 860.0;

/// Recommended sans-serif font stack pairing bundled `Inter` Latin with crisp variable-weight
/// Simplified Chinese (`Noto Sans SC`) and Windows UI fallback (`Microsoft YaHei UI`, `Segoe UI`).
///
/// Resolved by Rune's targeted `load_installed` lookup without any full-disk `load_system_fonts` scan.
pub const MACOS_KIT_FONT_SANS: &str = "Inter, Noto Sans SC, Microsoft YaHei UI, Segoe UI";

/// Recommended monospace font slot (`ui-monospace`).
pub const MACOS_KIT_FONT_MONO: &str = "ui-monospace";

/// Semantic Apple HIG / macOS 27 typography hierarchy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum MacTextRole {
    LargeTitle,
    Title1,
    Title2,
    Title3,
    Headline,
    #[default]
    Body,
    Callout,
    Subheadline,
    Footnote,
    Caption1,
    Caption2,
}

/// Emphasis axis of an official macOS 27 text style.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum TextEmphasis {
    #[default]
    Regular,
    Emphasized,
}

impl MacTextRole {
    /// All 11 official roles ordered from largest display title to smallest caption.
    pub const ALL: [MacTextRole; 11] = [
        Self::LargeTitle,
        Self::Title1,
        Self::Title2,
        Self::Title3,
        Self::Headline,
        Self::Body,
        Self::Callout,
        Self::Subheadline,
        Self::Footnote,
        Self::Caption1,
        Self::Caption2,
    ];

    /// Human-readable role label.
    pub const fn name(self) -> &'static str {
        match self {
            Self::LargeTitle => "Large Title",
            Self::Title1 => "Title 1",
            Self::Title2 => "Title 2",
            Self::Title3 => "Title 3",
            Self::Headline => "Headline",
            Self::Body => "Body",
            Self::Callout => "Callout",
            Self::Subheadline => "Subheadline",
            Self::Footnote => "Footnote",
            Self::Caption1 => "Caption 1",
            Self::Caption2 => "Caption 2",
        }
    }
}

/// Extension trait adding `.tabular_nums()` directly on [`rune::TextStyle`].
pub trait MacTextStyleExt {
    /// Enables OpenType tabular lining figures (`'tnum' 1`) so numeric readouts align vertically
    /// without horizontal layout jitter.
    fn tabular_nums(self) -> Self;
}

impl MacTextStyleExt for TextStyle {
    #[inline]
    fn tabular_nums(self) -> Self {
        self.features("'tnum' 1")
    }
}

/// Standard mixed Latin + CJK + digit reference probe string used to measure true rasterized
/// glyph ink bounds `[ink_top, ink_bottom]` via Rune's Parley + Swash text pipeline.
pub const SINGLE_LINE_OPTICAL_PROBE: &str = "Hx中8";

/// Measured vertical ink bounds and optical centering metrics for a single-line [`TextStyle`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SingleLineOpticalMetrics {
    /// Measured single-line Parley line-box height in DIPs (`line_box_h`).
    pub line_box_h: f32,
    /// Top Y of rasterized non-transparent glyph ink relative to line-box top (`0.0`), in DIPs.
    pub ink_top: f32,
    /// Bottom Y of rasterized non-transparent glyph ink relative to line-box top (`0.0`), in DIPs.
    pub ink_bottom: f32,
    /// Vertical center of rasterized glyph ink relative to line-box top (`(ink_top + ink_bottom) * 0.5`).
    pub ink_center_y: f32,
    /// Downward optical compensation shift relative to geometric line-box centering:
    /// `optical_dy = (line_box_h * 0.5) - ink_center_y`.
    pub optical_dy: f32,
}

/// Measures the true rasterized ink bounds `[ink_top, ink_bottom]` and vertical optical shift
/// `optical_dy` for `sample` rendered with `style` via Rune's live Parley + Swash pipeline.
///
/// Falls back to [`SINGLE_LINE_OPTICAL_PROBE`] (`"Hx中8"`) when `sample` produces no ink
/// (e.g. empty/whitespace), and to primary font extents if rasterization is unavailable.
pub fn measure_single_line_optical_metrics_for(
    sample: &str,
    style: TextStyle,
) -> SingleLineOpticalMetrics {
    let probe = if sample.trim().is_empty() {
        SINGLE_LINE_OPTICAL_PROBE
    } else {
        sample
    };
    let (_, raw_h) = rune::text::measure(probe, &[], style, None);
    let line_box_h = if raw_h.is_finite() && raw_h > 0.0 {
        raw_h
    } else {
        style.line_px().max(style.size.max(1.0))
    };

    let ink = rune::text::ink(probe, style)
        .or_else(|| rune::text::ink(SINGLE_LINE_OPTICAL_PROBE, style));

    if let Some(ti) = ink {
        let ink_top = ti.bounds[1];
        let ink_bottom = ti.bounds[1] + ti.bounds[3];
        let ink_center_y = (ink_top + ink_bottom) * 0.5;
        let optical_dy = (line_box_h * 0.5) - ink_center_y;
        return SingleLineOpticalMetrics {
            line_box_h,
            ink_top,
            ink_bottom,
            ink_center_y,
            optical_dy,
        };
    }

    // Defensive fallback using primary font ascent/descent if ink rasterization is unavailable.
    let (asc_em, desc_em) = rune::text::primary_extents(style).unwrap_or((0.80, 0.20));
    let asc = asc_em * style.size;
    let desc = desc_em.abs() * style.size;
    let half_leading = ((line_box_h - (asc + desc)) * 0.5).max(0.0);
    let baseline = half_leading + asc;
    let cap_h = asc * 0.72;
    let ink_top = (baseline - cap_h).max(0.0);
    let ink_bottom = baseline.min(line_box_h);
    let ink_center_y = (ink_top + ink_bottom) * 0.5;
    SingleLineOpticalMetrics {
        line_box_h,
        ink_top,
        ink_bottom,
        ink_center_y,
        optical_dy: (line_box_h * 0.5) - ink_center_y,
    }
}

/// Measures the true rasterized ink bounds `[ink_top, ink_bottom]` and optical centering offset
/// `optical_dy` for `style` using the canonical mixed Latin + CJK + digit probe `"Hx中8"`.
#[inline]
pub fn measure_single_line_optical_metrics(style: TextStyle) -> SingleLineOpticalMetrics {
    measure_single_line_optical_metrics_for(SINGLE_LINE_OPTICAL_PROBE, style)
}

/// Returns the downward optical compensation shift `optical_dy = (line_box_h * 0.5) - (ink_top + ink_bottom) * 0.5`
/// in DIPs required to align single-line glyphs rendered with `style` to a container's true midline.
#[inline]
pub fn single_line_optical_dy(style: TextStyle) -> f32 {
    measure_single_line_optical_metrics(style).optical_dy
}

/// Oversample factor used internally by `rune::text::ink` (`8×`).
const RUNE_INK_OVERSAMPLE: f32 = 8.0;

/// Computes Parley's quantized single-line baseline offset (in DIPs) at device pixel scale `scale`
/// from the primary font's `(ascent_em, descent_em)` extents.
fn parley_quantized_baseline_dip(style: TextStyle, scale: f32) -> Option<f32> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let (asc_em, desc_em) = rune::text::primary_extents(style)?;
    let a = (asc_em * style.size * scale).round();
    let d = (desc_em.abs() * style.size * scale).round();
    let lh = (style.line_px() * scale).round();
    let half_lead = ((lh - a - d) * 0.5).floor();
    Some((a + half_lead) / scale)
}

/// Computes the exact top Y coordinate (`line_top_y`) of a single-line text box inside a container
/// spanning `[container_y, container_y + container_h]` so the true rasterized glyph ink center
/// `(ink_top + ink_bottom) * 0.5` lands directly on `y_mid = container_y + container_h * 0.5`.
///
/// Algebraically equivalent to `(y_mid - line_box_h * 0.5) + optical_dy = y_mid - ink_center_y`.
#[inline]
pub fn single_line_text_optical_y(container_y: f32, container_h: f32, style: TextStyle) -> f32 {
    let m = measure_single_line_optical_metrics(style);
    let y_mid = container_y + container_h * 0.5;
    (y_mid - m.line_box_h * 0.5) + m.optical_dy
}

/// DPI-scale-aware variant of [`single_line_text_optical_y`] compensating for Parley's quantized
/// baseline rounding delta between `rune::text::ink` (`8×`) and the target display `dpi_scale`
/// (`1.0`, `1.25`, `1.5`, `2.0`, ...), ensuring `|top_gap - bottom_gap| <= 1 px` across all scales.
pub fn single_line_text_optical_y_at_scale(
    container_y: f32,
    container_h: f32,
    style: TextStyle,
    dpi_scale: f32,
) -> f32 {
    let base_y = single_line_text_optical_y(container_y, container_h, style);
    let quant_delta = match (
        parley_quantized_baseline_dip(style, RUNE_INK_OVERSAMPLE),
        parley_quantized_baseline_dip(style, dpi_scale),
    ) {
        (Some(bl_8), Some(bl_s)) => (bl_8 - bl_s).clamp(-0.5, 0.5),
        _ => 0.0,
    };
    base_y + quant_delta
}

/// Computes the non-negative top padding (`pt`, in DIPs) inside a full-height single-line
/// container of height `container_h` so a top-aligned (`Align::Start`) single-line text or
/// `text_input` (both live text and placeholder!) centers its real glyph ink on `container_h * 0.5`.
#[inline]
pub fn single_line_text_optical_top_pad(container_h: f32, style: TextStyle) -> f32 {
    single_line_text_optical_y(0.0, container_h, style).max(0.0)
}

/// DPI-scale-aware variant of [`single_line_text_optical_top_pad`] matching Parley's quantized
/// baseline at `dpi_scale`.
#[inline]
pub fn single_line_text_optical_top_pad_at_scale(
    container_h: f32,
    style: TextStyle,
    dpi_scale: f32,
) -> f32 {
    single_line_text_optical_y_at_scale(0.0, container_h, style, dpi_scale).max(0.0)
}

/// Normalizes ASCII triple-dot ellipses (`"..."`) inside placeholder strings to the typographic
/// horizontal ellipsis character `…` (`U+2026`) so placeholders share a consistent single-line
/// baseline and optical rhythm.
pub fn normalize_placeholder_ellipsis(raw: &str) -> String {
    if raw.contains("...") {
        raw.replace("...", "…")
    } else {
        raw.to_owned()
    }
}

/// Official macOS 27.0.2 typography resolver.
pub struct MacTypography;

impl MacTypography {
    /// Returns the official [`TextStyle`] for `role` and `emphasized` (`11 × 2 = 22` styles)
    /// using exact SF Pro variable weight axes (`400 / 510 / 590 / 700 / 860`).
    #[inline]
    pub const fn style(role: MacTextRole, emphasized: bool) -> TextStyle {
        match (role, emphasized) {
            (MacTextRole::LargeTitle, false) => TextStyle::new(26.0, FONT_WEIGHT_REGULAR).lh(32.0),
            (MacTextRole::LargeTitle, true) => TextStyle::new(26.0, FONT_WEIGHT_BOLD).lh(32.0),
            (MacTextRole::Title1, false) => TextStyle::new(22.0, FONT_WEIGHT_REGULAR).lh(26.0),
            (MacTextRole::Title1, true) => TextStyle::new(22.0, FONT_WEIGHT_BOLD).lh(26.0),
            (MacTextRole::Title2, false) => TextStyle::new(17.0, FONT_WEIGHT_REGULAR).lh(22.0),
            (MacTextRole::Title2, true) => TextStyle::new(17.0, FONT_WEIGHT_BOLD).lh(22.0),
            (MacTextRole::Title3, false) => TextStyle::new(15.0, FONT_WEIGHT_REGULAR).lh(20.0),
            (MacTextRole::Title3, true) => TextStyle::new(15.0, FONT_WEIGHT_SEMIBOLD).lh(20.0),
            (MacTextRole::Headline, false) => TextStyle::new(13.0, FONT_WEIGHT_BOLD).lh(16.0),
            (MacTextRole::Headline, true) => TextStyle::new(13.0, FONT_WEIGHT_HEAVY).lh(16.0),
            (MacTextRole::Body, false) => TextStyle::new(13.0, FONT_WEIGHT_REGULAR).lh(16.0),
            (MacTextRole::Body, true) => TextStyle::new(13.0, FONT_WEIGHT_SEMIBOLD).lh(16.0),
            (MacTextRole::Callout, false) => TextStyle::new(12.0, FONT_WEIGHT_REGULAR).lh(15.0),
            (MacTextRole::Callout, true) => TextStyle::new(12.0, FONT_WEIGHT_SEMIBOLD).lh(15.0),
            (MacTextRole::Subheadline, false) => TextStyle::new(11.0, FONT_WEIGHT_REGULAR).lh(14.0),
            (MacTextRole::Subheadline, true) => TextStyle::new(11.0, FONT_WEIGHT_SEMIBOLD).lh(14.0),
            (MacTextRole::Footnote, false) => TextStyle::new(10.0, FONT_WEIGHT_REGULAR).lh(13.0),
            (MacTextRole::Footnote, true) => TextStyle::new(10.0, FONT_WEIGHT_SEMIBOLD).lh(13.0),
            (MacTextRole::Caption1, false) => TextStyle::new(10.0, FONT_WEIGHT_REGULAR).lh(13.0),
            (MacTextRole::Caption1, true) => TextStyle::new(10.0, FONT_WEIGHT_MEDIUM).lh(13.0),
            (MacTextRole::Caption2, false) => TextStyle::new(10.0, FONT_WEIGHT_MEDIUM).lh(13.0),
            (MacTextRole::Caption2, true) => TextStyle::new(10.0, FONT_WEIGHT_SEMIBOLD).lh(13.0),
        }
    }

    /// Resolves a [`TextStyle`] from [`MacTextRole`] + [`TextEmphasis`].
    #[inline]
    pub const fn style_for(role: MacTextRole, emphasis: TextEmphasis) -> TextStyle {
        Self::style(role, matches!(emphasis, TextEmphasis::Emphasized))
    }

    /// Returns a control label [`TextStyle`] matching `Global/Font Size` (`10/11/13/13/13`) for `size`
    /// with SF Pro Medium (`510.0`) default weight and Semibold (`590.0`) emphasized weight.
    ///
    /// Deliberately omits fixed `.lh(...)` so single-line buttons, pills, segmented controls, and
    /// badges center glyphs mathematically along their true Latin + CJK cap-box with zero vertical
    /// baseline drift.
    #[inline]
    pub const fn control_label(size: ControlSize, emphasized: bool) -> TextStyle {
        let pt = GLOBAL_FONT_SIZE.for_size(size);
        let weight = if emphasized {
            FONT_WEIGHT_SEMIBOLD
        } else {
            FONT_WEIGHT_MEDIUM
        };
        TextStyle::new(pt, weight)
    }

    /// Returns a single-line variant of `style(role, emphasized)` omitting fixed `.lh(...)` for
    /// exact vertical centering inside pills, badges, and fixed-height bars.
    #[inline]
    pub const fn single_line(role: MacTextRole, emphasized: bool) -> TextStyle {
        let base = Self::style(role, emphasized);
        TextStyle::new(base.size, base.weight)
    }

    /// Enables OpenType tabular numerals (`'tnum' 1`) on `style`.
    #[inline]
    pub const fn tabular_nums(style: TextStyle) -> TextStyle {
        style.features("'tnum' 1")
    }

    /// Returns a monospaced UI style using platform system mono.
    #[inline]
    pub const fn mono(size: f32, line_height: f32) -> TextStyle {
        TextStyle::new(size, 400.0)
            .family(rune::Family::SystemMono)
            .lh(line_height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_22_text_styles_match_official_macos27_metrics() {
        assert_eq!(MacTextRole::ALL.len() * 2, MAC_TEXT_STYLE_COUNT);
        for role in MacTextRole::ALL {
            let reg = MacTypography::style_for(role, TextEmphasis::Regular);
            let emp = MacTypography::style_for(role, TextEmphasis::Emphasized);
            assert_eq!(reg.size, emp.size);
            assert_eq!(reg.line_height, emp.line_height);
            assert!(emp.weight > reg.weight);
        }

        assert_eq!(MacTypography::style(MacTextRole::LargeTitle, false).size, 26.0);
        assert_eq!(MacTypography::style(MacTextRole::LargeTitle, false).line_height, 32.0);
        assert_eq!(MacTypography::style(MacTextRole::Title3, true).weight, 590.0);
        assert_eq!(MacTypography::style(MacTextRole::Headline, false).weight, 700.0);
        assert_eq!(MacTypography::style(MacTextRole::Headline, true).weight, 860.0);
        assert_eq!(MacTypography::style(MacTextRole::Body, false).size, 13.0);
        assert_eq!(MacTypography::style(MacTextRole::Body, false).line_height, 16.0);
        assert_eq!(MacTypography::style(MacTextRole::Body, true).weight, 590.0);
        assert_eq!(MacTypography::style(MacTextRole::Caption1, false).weight, 400.0);
        assert_eq!(MacTypography::style(MacTextRole::Caption1, true).weight, 510.0);
        assert_eq!(MacTypography::style(MacTextRole::Caption2, false).weight, 510.0);
        assert_eq!(MacTypography::style(MacTextRole::Caption2, true).weight, 590.0);

        // `control_label` matches exact `Global/Font Size` (Mini = 10.0pt) & Medium 510.0 weight.
        let mini_ctrl = MacTypography::control_label(ControlSize::Mini, false);
        assert_eq!((mini_ctrl.size, mini_ctrl.weight), (10.0, 510.0));
        let med_emp = MacTypography::control_label(ControlSize::Medium, true);
        assert_eq!((med_emp.size, med_emp.weight), (13.0, 590.0));

        let tnum = MacTypography::style(MacTextRole::Body, false).tabular_nums();
        assert_eq!(tnum.features, "'tnum' 1");
        assert_eq!(MacTypography::tabular_nums(MacTypography::style(MacTextRole::Callout, true)).features, "'tnum' 1");
    }

    #[test]
    fn single_line_optical_metrics_and_y_align_across_sizes_and_scales() {
        let _guard = rune::text::with_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
        assert_eq!(SINGLE_LINE_OPTICAL_PROBE, "Hx中8");

        let cases = [
            (MacTypography::control_label(ControlSize::Mini, false).lh(16.0), 16.0_f32),
            (MacTypography::control_label(ControlSize::Small, false).lh(16.0), 20.0_f32),
            (MacTypography::control_label(ControlSize::Medium, false).lh(16.0), 22.0_f32),
            (MacTypography::control_label(ControlSize::Medium, false).lh(16.0), 24.0_f32),
            (MacTypography::control_label(ControlSize::Large, false).lh(16.0), 28.0_f32),
            (MacTypography::control_label(ControlSize::ExtraLarge, false).lh(16.0), 36.0_f32),
            (MacTypography::control_label(ControlSize::Medium, false), 24.0_f32),
            (TextStyle::new(14.0, FONT_WEIGHT_MEDIUM).lh(18.0), 32.0_f32),
        ];

        for (style, h) in cases {
            let m = measure_single_line_optical_metrics(style);
            assert!(m.line_box_h > 0.0 && m.line_box_h.is_finite());
            assert!(m.ink_bottom > m.ink_top, "real ink bounds expected: {m:?}");
            assert!((m.ink_center_y - (m.ink_top + m.ink_bottom) * 0.5).abs() < 1e-4);
            assert!((m.optical_dy - ((m.line_box_h * 0.5) - m.ink_center_y)).abs() < 1e-4);
            assert!((single_line_optical_dy(style) - m.optical_dy).abs() < 1e-4);

            // Placing the line box at `single_line_text_optical_y(y, h, style)` centers the
            // rasterized ink midpoint strictly on `y + h * 0.5`.
            let container_y = 48.0_f32;
            let line_top_y = single_line_text_optical_y(container_y, h, style);
            let placed_ink_center = line_top_y + m.ink_center_y;
            assert!(
                (placed_ink_center - (container_y + h * 0.5)).abs() < 1e-3,
                "ink center {placed_ink_center} != container midline {}",
                container_y + h * 0.5
            );

            // Top padding variant is non-negative and matches `container_y = 0.0`.
            let pad = single_line_text_optical_top_pad(h, style);
            assert!(pad >= 0.0 && pad < h);
            assert!((pad - single_line_text_optical_y(0.0, h, style).max(0.0)).abs() < 1e-4);

            // Scale-aware optical Y stays finite and bounded within ±0.5 DIP of the 8x value.
            for scale in [1.0_f32, 1.25, 1.5, 2.0] {
                let y_s = single_line_text_optical_y_at_scale(container_y, h, style, scale);
                assert!(y_s.is_finite());
                assert!(
                    (y_s - line_top_y).abs() <= 0.5 + 1e-4,
                    "scale={scale} quant shift too large: {y_s} vs {line_top_y}"
                );
            }
        }

        // Mixed CJK + Latin probe stays closely aligned with real Chinese/Latin placeholders.
        let med = MacTypography::control_label(ControlSize::Medium, false).lh(16.0);
        let probe_m = measure_single_line_optical_metrics(med);
        for sample in ["搜索笔记…", "搜索全部 10 个页面…", "筛选列表…", "Data Table"] {
            let sm = measure_single_line_optical_metrics_for(sample, med);
            assert!(
                (sm.ink_center_y - probe_m.ink_center_y).abs() <= 0.5,
                "sample {sample:?} ink center {} diverged from probe {}",
                sm.ink_center_y,
                probe_m.ink_center_y
            );
        }

        // Placeholder ellipsis normalization converts ASCII `...` to `…` (U+2026).
        assert_eq!(normalize_placeholder_ellipsis("搜索笔记..."), "搜索笔记…");
        assert_eq!(normalize_placeholder_ellipsis("Search notes..."), "Search notes…");
        assert_eq!(normalize_placeholder_ellipsis("筛选列表…"), "筛选列表…");
        assert_eq!(normalize_placeholder_ellipsis("Plain"), "Plain");
    }
}
