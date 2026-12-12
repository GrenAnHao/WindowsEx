use serde::{Deserialize, Serialize};

/// Semantic foreground/platter roles mapped dynamically across `FullColor`, `Vibrant`, `Clear`, and `Tinted`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SemanticRole {
    #[default]
    Primary,
    Secondary,
    Tertiary,
    Accent,
    Positive,
    Warning,
    Critical,
    OnColor,
    PlatterFill,
}

impl SemanticRole {
    /// Compact role index shared with centralized color lookup tables.
    #[inline]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Primary => 0,
            Self::Secondary => 1,
            Self::Tertiary => 2,
            Self::Accent => 3,
            Self::Positive => 4,
            Self::Warning => 5,
            Self::Critical => 6,
            Self::OnColor => 7,
            Self::PlatterFill => 8,
        }
    }

    /// Parses a semantic color role name from script inputs.
    pub fn from_str_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "primary" => Some(Self::Primary),
            "secondary" => Some(Self::Secondary),
            "tertiary" => Some(Self::Tertiary),
            "accent" => Some(Self::Accent),
            "positive" | "green" => Some(Self::Positive),
            "warning" | "amber" | "orange" => Some(Self::Warning),
            "critical" | "red" => Some(Self::Critical),
            "on_color" | "oncolor" | "white" => Some(Self::OnColor),
            "platter" | "platter_fill" | "surface" => Some(Self::PlatterFill),
            _ => None,
        }
    }
}

/// Declarative widget card background material/fill specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum WidgetBackground {
    #[default]
    SystemGlass,
    Gradient {
        from_rgb: [u8; 3],
        to_rgb: [u8; 3],
        angle_deg: f32,
    },
    SolidRgb([u8; 3]),
    PhotoPalette {
        theme_id: String,
        scrim_alpha: f32,
    },
    LocalPhoto {
        path: String,
        fallback_theme_id: String,
        scrim_alpha: f32,
    },
}

impl WidgetBackground {
    /// Sanitizes floating-point angles/alphas and string lengths in-place so deserialized or
    /// host-constructed backgrounds never carry `NaN`, `±Infinity`, or unbounded strings.
    pub fn sanitize(&mut self) {
        match self {
            Self::SystemGlass | Self::SolidRgb(_) => {}
            Self::Gradient { angle_deg, .. } => {
                *angle_deg = if angle_deg.is_finite() {
                    angle_deg.rem_euclid(360.0)
                } else {
                    150.0
                };
            }
            Self::PhotoPalette {
                theme_id,
                scrim_alpha,
            } => {
                truncate_utf8(theme_id, 256);
                *scrim_alpha = if scrim_alpha.is_finite() {
                    scrim_alpha.clamp(0.0, 0.85)
                } else {
                    0.32
                };
            }
            Self::LocalPhoto {
                path,
                fallback_theme_id,
                scrim_alpha,
            } => {
                truncate_utf8(path, 4096);
                truncate_utf8(fallback_theme_id, 256);
                *scrim_alpha = if scrim_alpha.is_finite() {
                    scrim_alpha.clamp(0.0, 0.85)
                } else {
                    0.42
                };
            }
        }
    }
}

fn truncate_utf8(s: &mut String, max_bytes: usize) {
    if s.len() > max_bytes {
        let mut end = max_bytes;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
}

/// Semantic typography hierarchy (enforces Apple HIG `>= 11.0 DIP` legibility floor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum FontRole {
    Display,
    Title,
    Headline,
    #[default]
    Body,
    Caption,
    MonoTabular,
    Micro,
}

impl FontRole {
    /// Canonical default point/DIP size for each typography role.
    #[inline]
    pub const fn default_size_dip(self) -> f32 {
        match self {
            Self::Display => 34.0,
            Self::Title => 20.0,
            Self::Headline => 14.0,
            Self::Body => 12.5,
            Self::Caption => 11.5,
            Self::MonoTabular => 12.0,
            Self::Micro => 11.0,
        }
    }

    /// Parses a typography role name from script inputs.
    pub fn from_str_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "display" => Some(Self::Display),
            "title" => Some(Self::Title),
            "headline" => Some(Self::Headline),
            "body" => Some(Self::Body),
            "caption" => Some(Self::Caption),
            "mono" | "mono_tabular" | "tabular" => Some(Self::MonoTabular),
            "micro" => Some(Self::Micro),
            _ => None,
        }
    }
}

/// Cross-axis alignment inside declarative `Row` / `Column` containers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum CrossAlign {
    #[default]
    Start,
    Center,
    End,
    Stretch,
}

impl CrossAlign {
    /// Parses a cross-axis alignment identifier.
    pub fn from_str_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "start" | "leading" | "top" => Some(Self::Start),
            "center" | "middle" => Some(Self::Center),
            "end" | "trailing" | "bottom" => Some(Self::End),
            "stretch" | "fill" => Some(Self::Stretch),
            _ => None,
        }
    }
}

/// Widget Gallery organization categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum WidgetCategory {
    Clock,
    Weather,
    Productivity,
    System,
    Media,
    Finance,
    Photos,
    #[default]
    Utilities,
}

impl WidgetCategory {
    /// Parses a category string declared by a widget manifest.
    pub fn from_str_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "clock" | "calendar" => Self::Clock,
            "weather" => Self::Weather,
            "productivity" | "tasks" | "focus" => Self::Productivity,
            "system" | "battery" | "batteries" => Self::System,
            "media" | "music" | "desk" => Self::Media,
            "finance" | "stocks" | "crypto" => Self::Finance,
            "photos" | "memories" => Self::Photos,
            _ => Self::Utilities,
        }
    }
}
