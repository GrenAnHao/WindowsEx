use rune::Color;

use super::blend::{BlendFillLayer, FigmaBlendMode, srgb_rgba};

/// Official Light `Materials/Ultra Thick` top RGBA (`#ECECEC@0.88 NORMAL`).
///
/// For full dual-layer compositing (`#333333@1.0 LINEAR_DODGE` base + `#ECECEC@0.88 NORMAL` top),
/// use [`material_light_ultra_thick_layers`].
pub fn material_light_ultra_thick() -> Color {
    srgb_rgba(236, 236, 236, 0.88)
}

/// Official Light `Materials/Ultra Thick` brightening base layer (`#333333@1.00 LINEAR_DODGE`,
/// `4331:12156`).
pub fn material_light_ultra_thick_base() -> Color {
    srgb_rgba(0x33, 0x33, 0x33, 1.0)
}

/// Complete official dual-layer stack for Light `Materials/Ultra Thick` (`4331:12156`):
/// 1. Base: `#333333@1.00 LINEAR_DODGE`
/// 2. Top:  `#ECECEC@0.88 NORMAL`
pub fn material_light_ultra_thick_layers() -> [BlendFillLayer; 2] {
    [
        BlendFillLayer::new(material_light_ultra_thick_base(), FigmaBlendMode::LinearDodge),
        BlendFillLayer::new(material_light_ultra_thick(), FigmaBlendMode::Normal),
    ]
}

/// Official Light `Materials/Thick` RGBA (`#F6F6F6@0.72`).
pub fn material_light_thick() -> Color {
    srgb_rgba(246, 246, 246, 0.72)
}

/// Official Light `Materials/Medium` RGBA (`#F6F6F6@0.60`).
pub fn material_light_medium() -> Color {
    srgb_rgba(246, 246, 246, 0.60)
}

/// Official Light `Materials/Thin` RGBA (`#F6F6F6@0.48`).
pub fn material_light_thin() -> Color {
    srgb_rgba(246, 246, 246, 0.48)
}

/// Official Light `Materials/Ultra Thin` RGBA (`#F6F6F6@0.36`).
pub fn material_light_ultra_thin() -> Color {
    srgb_rgba(246, 246, 246, 0.36)
}

/// Official Dark `Materials/Ultra Thick` RGBA (`#000000@0.50`).
pub fn material_dark_ultra_thick() -> Color {
    srgb_rgba(0, 0, 0, 0.50)
}

/// Official Dark `Materials/Thick` RGBA (`#000000@0.40`).
pub fn material_dark_thick() -> Color {
    srgb_rgba(0, 0, 0, 0.40)
}

/// Official Dark `Materials/Medium` RGBA (`#000000@0.29`).
pub fn material_dark_medium() -> Color {
    srgb_rgba(0, 0, 0, 0.29)
}

/// Official Dark `Materials/Thin` RGBA (`#000000@0.20`).
pub fn material_dark_thin() -> Color {
    srgb_rgba(0, 0, 0, 0.20)
}

/// Official Dark `Materials/Ultra Thin` RGBA (`#000000@0.10`).
pub fn material_dark_ultra_thin() -> Color {
    srgb_rgba(0, 0, 0, 0.10)
}
