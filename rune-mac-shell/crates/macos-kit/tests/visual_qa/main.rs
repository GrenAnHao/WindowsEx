//! Layer 2 Headless GPU Visual & Quantitative Pixel-Probe Verification for `macos-kit`.
//!
//! Wave 1 (Foundations) & Wave 2 (Controls, Containers/Chrome, and Overlays):
//! - Quantitative shadow-margin decay & `Alpha == 0` outer 1px perimeter assertions at `1.5x` DPI.
//! - Renders inspectable `1.5x` DPI PNG sheets across dark, light, off-white (`#F8F7F4`), and
//!   split backdrops covering foundations, controls, chrome/containers, and overlays.

mod containers_chrome;
mod controls;
mod harness;
mod overlays;
mod wave1_foundations;
mod wave2_qa;
