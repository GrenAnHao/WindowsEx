//! Layer 2 Automated Gate: Headless GPU Quantitative Pixel-Probe Visual Verification.
//!
//! Renders MenuBar, Floating Dock (resting + cosine-bell fisheye), non-square aspect-ratio icons,
//! Popover Menu, Control Center, and Spotlight via Rune Headless GPU at `scale = 1.0` and
//! `scale = 2.0`, writes inspectable PNG artifacts, and asserts quantitative RGBA pixel probes:
//! 1. Dock capsule left/right end-cap symmetry (`|left_pad_px - right_pad_px| <= 1`).
//! 2. 1:1 non-square icon anti-distortion (`64x128` vertical & `128x64` horizontal circles: `|w - h| <= 1`).
//! 3. Flat running-dot bottom baseline under 1.48x fisheye magnification (`max_cy - min_cy <= 1.0 px`).
//! 4. Zero hard-clipped perimeter shadows on offscreen Popover/ControlCenter/Spotlight (`alpha == 0`).

mod dpi_probes;
mod helpers;
mod liquid_glass_and_polish;
mod shadows_and_sync_qa;
