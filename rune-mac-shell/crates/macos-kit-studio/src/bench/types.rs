use std::sync::Arc;

use macos_kit::tokens::colors::srgb_rgba;
use macos_kit::MacLanguage;
use rune::{Color, Pixels};

/// Phase A 1:1 Alignment Bench specimen families.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum BenchKind {
    #[default]
    Switches,
    Sliders,
    Segmented,
}

impl BenchKind {
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Switches => 0,
            Self::Sliders => 1,
            Self::Segmented => 2,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Switches,
            1 => Self::Sliders,
            _ => Self::Segmented,
        }
    }

    #[inline]
    pub const fn title(self, lang: MacLanguage) -> &'static str {
        match (self, lang) {
            (Self::Switches, MacLanguage::En) => "Toggles (Switch)",
            (Self::Switches, MacLanguage::Zh) => "开关 (Switch)",
            (Self::Sliders, MacLanguage::En) => "Sliders & Dials",
            (Self::Sliders, MacLanguage::Zh) => "滑块与旋钮 (Sliders)",
            (Self::Segmented, MacLanguage::En) => "Segmented Controls",
            (Self::Segmented, MacLanguage::Zh) => "分段控件 (Segmented)",
        }
    }

    #[inline]
    pub const fn figma_node_tag(self, dark: bool) -> &'static str {
        match (self, dark) {
            (Self::Switches, false) => "Figma 478:932 · Light Examples (380×380)",
            (Self::Switches, true) => "Figma 4347:10671 · Dark Examples (380×380)",
            (Self::Sliders, false) => "Figma 293:1110 · Light Examples (1140×650)",
            (Self::Sliders, true) => "Figma 4348:4625 · Dark Examples (1140×650)",
            (Self::Segmented, false) => "Figma 4346:8879 · Light Examples (340×220)",
            (Self::Segmented, true) => "Figma 4346:8895 · Dark Examples (340×220)",
        }
    }

    /// Exact logical `(width_pt, height_pt)` of the Figma Examples section.
    #[inline]
    pub const fn logical_size(self) -> (f32, f32) {
        match self {
            Self::Switches => (380.0, 380.0),
            Self::Sliders => (1140.0, 650.0),
            Self::Segmented => (340.0, 220.0),
        }
    }

    /// Relative path under `docs/macos27-audit/renders/` and exact 4x pixel crop `(x, y, w, h)`.
    #[inline]
    pub const fn png_spec(self, dark: bool) -> (&'static str, (u32, u32, u32, u32)) {
        match (self, dark) {
            (Self::Switches, false) => ("track-2/toggles_switches_light.png", (218, 206, 1520, 1520)),
            (Self::Switches, true) => ("track-2/toggles_switches_dark.png", (218, 206, 1520, 1520)),
            (Self::Sliders, false) => ("track-2/sliders_light_examples.png", (160, 160, 4560, 2600)),
            (Self::Sliders, true) => ("track-2/sliders_dark_examples.png", (160, 160, 4560, 2600)),
            (Self::Segmented, false) => ("track-3/segmented_light.png", (160, 160, 1360, 880)),
            (Self::Segmented, true) => ("track-3/segmented_dark.png", (160, 160, 1360, 880)),
        }
    }

    /// Exact background color sampled from the official Figma Examples section PNG.
    #[inline]
    pub fn board_bg(self, dark: bool) -> Color {
        match (self, dark) {
            (Self::Switches, true) => srgb_rgba(31, 31, 31, 1.0),
            (Self::Sliders | Self::Segmented, true) => srgb_rgba(30, 30, 30, 1.0),
            (_, false) => Color::WHITE,
        }
    }
}

/// Decoded, cropped, and 2x box-downsampled official Figma reference asset.
#[derive(Clone)]
pub struct RefAsset {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub pixels: Pixels,
}

/// Quantitative error summary computed from `|Figma_RGB - Rune_RGB|`.
#[derive(Clone, Copy, Debug)]
pub struct DiffStats {
    pub mae_lsb: f32,
    pub rmse_lsb: f32,
    pub over_2_lsb_pct: f32,
    pub within_8_pct: f32,
    pub hot_over_24_pct: f32,
    pub max_diff: u8,
}

/// Cached offscreen GPU diff heatmap and quantitative stats.
#[derive(Clone)]
pub struct DiffAsset {
    pub pixels: Pixels,
    pub stats: DiffStats,
}
