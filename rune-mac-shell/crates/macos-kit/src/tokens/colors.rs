//! Official macOS 27.0.2 `Colors` (63 tokens across official Light / Dark modes plus calibrated
//! Increased Contrast `IC - Light` / `IC - Dark` accessibility palettes), 13 system accents
//! (12 chromatic + Graphite/Gray) + vibrant variants, 10 `Materials` fills (including dual-layer
//! `Ultrathick`), and `_Control BG` state palettes.

mod accents;
mod blend;
mod control_bg;
mod material_fills;
mod palette;

#[cfg(test)]
use rune::Color;

#[cfg(test)]
use crate::theme::{ControlState, SurfaceContext};

#[cfg(test)]
mod tests;

pub use accents::MacAccent;
pub use blend::{
    BlendFillLayer, FigmaBlendMode, blend_srgb_over, contrast_ratio, lerp_color, over_color,
    srgb_hex, srgb_rgba,
};
pub use control_bg::{ControlBgRole, ControlBgSpec, resolve_control_bg};
pub use material_fills::{
    material_dark_medium, material_dark_thick, material_dark_thin, material_dark_ultra_thick,
    material_dark_ultra_thin, material_light_medium, material_light_thick, material_light_thin,
    material_light_ultra_thick, material_light_ultra_thick_base,
    material_light_ultra_thick_layers, material_light_ultra_thin,
};
pub use palette::{MAC_COLOR_ENTRIES, MAC_COLOR_TOKEN_COUNT, MacColorEntry, MacColorPalette};
