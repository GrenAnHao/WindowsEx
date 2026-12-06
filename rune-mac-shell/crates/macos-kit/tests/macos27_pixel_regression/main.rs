//! Layer 2 Quantitative macOS 27 (Liquid Glass) GPU Pixel Regression Suite.
//!
//! Implements `docs/macos27-audit/RUNE_REFACTOR_ROADMAP.md` §2.1–2.2 quantitative automated GPU
//! gates using `rune::render::Offscreen` at `scale = 2.0` / `4.0` across BOTH bright `#F8F7F4`
//! and dark/split backdrops, emitting diagnostic PNGs to `$env:MACOS_KIT_QA_DIR` when set.

#![forbid(unsafe_code)]

mod accessibility_and_pointers;
mod harness;
mod optical;
mod overlays_perimeter;
mod popover_12way;
