//! Shared pure-Rust visual effect & animation mode tokens for `shell-ui`.
//!
//! Mirrors the persisted `shell-win32` settings without pulling any Win32 dependency into
//! `shell-ui` so headless snapshot and interaction tests compile cleanly everywhere.

/// Window minimize/restore animation style selectable in Control Center and Dock settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum WindowAnimationStyle {
    /// Classic macOS Genie funnel warp animation.
    #[default]
    Genie,
    /// Uniform rectangular scale toward or from the Dock icon.
    Scale,
    /// Gentle shrink paired with smooth opacity fade.
    Fade,
    /// Instant snap with minimize/restore window animations disabled.
    Off,
}

/// Backdrop glass & blur rendering preset selectable in Control Center and Dock settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum GlassEffectStyle {
    /// Full Liquid Glass refraction, chromatic rim, and balanced Gaussian blur.
    #[default]
    LiquidGlass,
    /// Speed-optimized lighter backdrop blur without heavy optical refraction.
    LightBlur,
    /// Clean semi-transparent tinted surfaces without live DWM Gaussian blur passes.
    Translucent,
    /// High-contrast near-opaque matte surfaces matching Reduce Transparency.
    Solid,
}
