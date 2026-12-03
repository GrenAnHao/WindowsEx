//! Industrial-Grade Optical & Physics Laboratory (`Optical & Physics Lab`).
//!
//! Precision instrument layout calibrated for `1280×820 DIP` (`210` left nav + `726` center lab +
//! `320` right independently scrollable tuning rack + `24` margins):
//! - Top Bar (`64 DIP`): 10 neutral specimen capsules + contextual status + real `MacPopUpButton`
//!   5-backdrop menu + `[ ▶ Auto Flick ]`.
//! - Upper Split (`348 DIP`): `1x Live Stage` hosting real interactive `macos-kit` controls over live
//!   refraction backdrops (plus real GPU `Free Lens` click-leap/drag-toss & 5-channel `ShaderDebugView`)
//!   & true `wgpu::FilterMode::Nearest` `4x` Texel Loupe with crosshair `RGB` & `ΔUV (px)` readout.
//! - Lower Split (`grow(1.0)` ~`318 DIP`): Left `2D Cross-Section & 17-Ray Snell Raytracer` &
//!   Right `5-Channel ShaderDebugView` + `120Hz` `2.5s` Dual-Spring Oscilloscope.
//! - Right Fixed `320 DIP` Tuning Rack (`MacScrollArea` + native `Overlay Scrollbar`): Sticky Header
//!   (`Active Lock`, `Time Scale`, Reset `↺`), 3 collapsible drawers (`28 DIP` rows, `Option+drag`
//!   fine scrub, double-click row resets single param), Sticky Footer (`Copy Rust Constants` &
//!   `Save to motion_config.json`).

mod layout;
mod plots;
mod rack;
mod stage;

#[allow(unused_imports)]
pub use layout::LAB_RACK_WIDTH_DIP;
pub use layout::build;
pub use plots::clear_plot_caches;
