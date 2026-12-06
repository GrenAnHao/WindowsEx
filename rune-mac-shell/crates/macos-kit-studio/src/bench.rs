//! 1:1 Figma Official Ground-Truth vs Rune Live Render Alignment Bench (`Phase A`).
//!
//! Loads the verbatim 4x `figma-native` WebGPU composite PNGs from `docs/macos27-audit/renders/`,
//! crops each board to its exact Figma `Light Examples` / `Dark Examples` card rectangle, renders
//! coordinate-matched live Rune controls at identical logical dimensions and backgrounds, and
//! provides all 3 visual verification modes:
//! - [`CompareMode::SideBySide`]: Official Figma PNG alongside live Rune rendering at 1:1 scale.
//! - [`CompareMode::OnionSkin`]: Semi-transparent Figma PNG (`50%` default, scrubbable `0%..100%`)
//!   overlaid directly on top of live Rune controls for instant sub-pixel geometric inspection.
//! - [`CompareMode::PixelDiff`]: Offscreen GPU-rendered Rune buffer vs Figma PNG computing
//!   `|Figma_RGB - Rune_RGB| * 5.0` thermal error heatmap + quantitative MAE / match-rate metrics.

mod alignment_view;
mod pixel_diff;
mod reference;
mod refraction_sandbox;
mod specimens;
mod types;

pub use alignment_view::build_alignment_bench;
pub use pixel_diff::clear_bench_caches;
#[cfg(test)]
pub use pixel_diff::compute_pixel_diff;
pub use refraction_sandbox::build_refraction_sandbox;
pub use types::BenchKind;
