use serde::{Deserialize, Serialize};

macro_rules! impl_str_enum_parser {
    ($name:ty, $($var:ident => $lit:literal $(| $alias:literal)*),* $(,)?) => {
        impl $name {
            /// Parses identifier from script inputs (case-insensitive, zero-alloc).
            pub fn from_str_name(raw: &str) -> Option<Self> {
                let s = raw.trim();
                $(if s.eq_ignore_ascii_case($lit) $(|| s.eq_ignore_ascii_case($alias))* { return Some(Self::$var); })*
                None
            }
        }
    };
}

/// Semantic foreground/platter roles mapped dynamically across `FullColor`, `Vibrant`, `Clear`, and `Tinted`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SemanticRole { #[default] Primary, Secondary, Tertiary, Accent, Positive, Warning, Critical, OnColor, PlatterFill }

impl SemanticRole { #[inline] pub const fn as_u8(self) -> u8 { self as u8 } }

impl_str_enum_parser!(
    SemanticRole,
    Primary => "primary", Secondary => "secondary", Tertiary => "tertiary", Accent => "accent",
    Positive => "positive" | "green", Warning => "warning" | "amber" | "orange", Critical => "critical" | "red",
    OnColor => "on_color" | "oncolor" | "white", PlatterFill => "platter" | "platter_fill" | "surface",
);

/// Declarative widget card background material/fill specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum WidgetBackground {
    #[default] SystemGlass,
    Gradient { from_rgb: [u8; 3], to_rgb: [u8; 3], angle_deg: f32 },
    SolidRgb([u8; 3]),
    PhotoPalette { theme_id: String, scrim_alpha: f32 },
    LocalPhoto { path: String, fallback_theme_id: String, scrim_alpha: f32 },
}

impl WidgetBackground {
    /// Sanitizes floating-point angles/alphas and string lengths in-place.
    pub fn sanitize(&mut self) {
        match self {
            Self::SystemGlass | Self::SolidRgb(_) => {}
            Self::Gradient { angle_deg, .. } => *angle_deg = if angle_deg.is_finite() { angle_deg.rem_euclid(360.0) } else { 150.0 },
            Self::PhotoPalette { theme_id, scrim_alpha } => {
                truncate_utf8_in_place(theme_id, 256);
                *scrim_alpha = sanitize_f32(*scrim_alpha, 0.32, 0.0, 0.85);
            }
            Self::LocalPhoto { path, fallback_theme_id, scrim_alpha } => {
                truncate_utf8_in_place(path, 4096);
                truncate_utf8_in_place(fallback_theme_id, 256);
                *scrim_alpha = sanitize_f32(*scrim_alpha, 0.42, 0.0, 0.85);
            }
        }
    }
}

#[inline]
pub(crate) fn sanitize_f32(v: f32, default: f32, min: f32, max: f32) -> f32 {
    if v.is_finite() { v.clamp(min, max) } else { default.clamp(min, max) }
}

pub(crate) fn truncate_utf8_in_place(s: &mut String, max_bytes: usize) {
    if s.len() > max_bytes {
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) { end -= 1; }
        s.truncate(end);
    }
}

/// Semantic typography hierarchy (enforces Apple HIG `>= 11.0 DIP` legibility floor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FontRole { Display, Title, Headline, #[default] Body, Caption, MonoTabular, Micro }

impl FontRole { #[inline] pub const fn default_size_dip(self) -> f32 { [34.0, 20.0, 14.0, 12.5, 11.5, 12.0, 11.0][self as usize] } }

impl_str_enum_parser!(
    FontRole, Display => "display", Title => "title", Headline => "headline", Body => "body",
    Caption => "caption", MonoTabular => "mono" | "mono_tabular" | "tabular", Micro => "micro",
);

/// Cross-axis alignment inside declarative `Row` / `Column` containers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum CrossAlign { #[default] Start, Center, End, Stretch }

impl_str_enum_parser!(
    CrossAlign, Start => "start" | "leading" | "top", Center => "center" | "middle",
    End => "end" | "trailing" | "bottom", Stretch => "stretch" | "fill",
);

/// Widget Gallery organization categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum WidgetCategory { Clock, Weather, Productivity, System, Media, Finance, Photos, #[default] Utilities }

impl WidgetCategory {
    /// Parses a category string declared by a widget manifest.
    pub fn from_str_name(raw: &str) -> Self {
        let s = raw.trim();
        let table: &[(&[&str], Self)] = &[
            (&["clock", "calendar"], Self::Clock), (&["weather"], Self::Weather),
            (&["productivity", "tasks", "focus"], Self::Productivity), (&["system", "battery", "batteries"], Self::System),
            (&["media", "music", "desk"], Self::Media), (&["finance", "stocks", "crypto"], Self::Finance),
            (&["photos", "memories"], Self::Photos),
        ];
        table.iter().find(|(ns, _)| ns.iter().any(|n| s.eq_ignore_ascii_case(n))).map_or(Self::Utilities, |&(_, c)| c)
    }
}
