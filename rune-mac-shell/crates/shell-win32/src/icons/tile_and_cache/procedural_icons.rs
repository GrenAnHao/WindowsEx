use std::sync::OnceLock;

use super::super::normalize::{DEFAULT_PLACEHOLDER_ICON_SIZE, IconRgba, StraightIconRgba};
use super::squircle_math::{squircle_pixel_coverage, squircle_signed_dist_px};

/// Offline procedural generator for the Dock Apps Launcher (`rune:apps`) icon at `size_px x size_px`
/// premultiplied RGBA8: renders an `n = 4.0` continuous squircle dark liquid-glass tile with subtle
/// drop shadow (`Alpha == 0` along the outer 1px perimeter), `1.5px` top-lit specular rim, and a
/// centered 3×3 grid of vibrant macOS-palette rounded-square tiles.
pub fn build_apps_launcher_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // 3x3 colorful macOS palette (`row * 3 + col`), linear-like sRGB floats in `0.0..=1.0`.
    const GRID_COLORS: [[f32; 3]; 9] = [
        [1.0, 69.0 / 255.0, 58.0 / 255.0],             // (0,0) Coral Red
        [1.0, 159.0 / 255.0, 10.0 / 255.0],            // (0,1) Vibrant Orange
        [1.0, 214.0 / 255.0, 10.0 / 255.0],            // (0,2) Warm Yellow
        [48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0],   // (1,0) Fresh Green
        [64.0 / 255.0, 200.0 / 255.0, 224.0 / 255.0],  // (1,1) Mint Teal
        [10.0 / 255.0, 132.0 / 255.0, 1.0],            // (1,2) Vivid Blue
        [94.0 / 255.0, 92.0 / 255.0, 230.0 / 255.0],   // (2,0) Indigo
        [191.0 / 255.0, 90.0 / 255.0, 242.0 / 255.0],  // (2,1) Purple
        [1.0, 55.0 / 255.0, 95.0 / 255.0],             // (2,2) Pink
    ];

    let cell_size = tile_diam * 0.195;
    let cell_half = cell_size * 0.5;
    let cell_step = tile_diam * 0.262;
    let bg_top = [52.0 / 255.0, 57.0 / 255.0, 70.0 / 255.0];
    let bg_bot = [28.0 / 255.0, 31.0 / 255.0, 40.0 / 255.0];

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.22
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.22 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

                // Evaluate centered 3x3 rounded-square grid cells.
                for gy in 0..3i32 {
                    let cell_cy = cy + (gy - 1) as f32 * cell_step;
                    if (py - cell_cy).abs() > cell_half + 1.5 {
                        continue;
                    }
                    for gx in 0..3i32 {
                        let cell_cx = cx + (gx - 1) as f32 * cell_step;
                        if (px - cell_cx).abs() > cell_half + 1.5 {
                            continue;
                        }
                        let cell_sd = squircle_signed_dist_px(px, py, cell_cx, cell_cy, cell_half);
                        let cell_cov = squircle_pixel_coverage(px, py, cell_cx, cell_cy, cell_half, cell_sd);
                        if cell_cov > 0.0 {
                            let base = GRID_COLORS[(gy * 3 + gx) as usize];
                            // Subtle top-lit sheen across each small tile.
                            let cell_v = ((py - (cell_cy - cell_half)) / cell_size).clamp(0.0, 1.0);
                            let sheen = (1.0 - cell_v) * 0.16;
                            let cr = (base[0] + (1.0 - base[0]) * sheen).clamp(0.0, 1.0);
                            let cg = (base[1] + (1.0 - base[1]) * sheen).clamp(0.0, 1.0);
                            let cb = (base[2] + (1.0 - base[2]) * sheen).clamp(0.0, 1.0);
                            let inv = 1.0 - cell_cov;
                            r = cr * cell_cov + r * inv;
                            g = cg * cell_cov + g * inv;
                            b = cb * cell_cov + b * inv;
                        }
                    }
                }

                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;

                // 1.5px top-lit specular hairline rim matching squircle Dock icon tiles.
                if sd <= 0.5 && sd > -1.5 {
                    let rim_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_strength = if v_norm < 0.35 {
                        0.40 - (v_norm / 0.35) * 0.28
                    } else {
                        0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// GPU-ready unclipped variant of [`build_apps_launcher_icon`] with centered `(0.5, 0.5)` plate
/// (`r = 0.4375`) + `3 px` outward bleed and crisp inner `3x3` colored grid tiles.
pub fn build_apps_launcher_icon_bleed(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * (224.0 / 512.0);
    let bleed_radius = radius + (size_f * (6.0 / 256.0)).max(3.0);
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.5;
    let tile_top = cy - radius;

    const GRID_COLORS: [[f32; 3]; 9] = [
        [1.0, 69.0 / 255.0, 58.0 / 255.0],
        [1.0, 159.0 / 255.0, 10.0 / 255.0],
        [1.0, 214.0 / 255.0, 10.0 / 255.0],
        [48.0 / 255.0, 209.0 / 255.0, 88.0 / 255.0],
        [64.0 / 255.0, 200.0 / 255.0, 224.0 / 255.0],
        [10.0 / 255.0, 132.0 / 255.0, 1.0],
        [94.0 / 255.0, 92.0 / 255.0, 230.0 / 255.0],
        [191.0 / 255.0, 90.0 / 255.0, 242.0 / 255.0],
        [1.0, 55.0 / 255.0, 95.0 / 255.0],
    ];

    let cell_size = tile_diam * 0.195;
    let cell_half = cell_size * 0.5;
    let cell_step = tile_diam * 0.262;
    let bg_top = [52.0 / 255.0, 57.0 / 255.0, 70.0 / 255.0];
    let bg_bot = [28.0 / 255.0, 31.0 / 255.0, 40.0 / 255.0];

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            if squircle_signed_dist_px(px, py, cx, cy, bleed_radius) > 0.75 {
                continue;
            }
            let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
            let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
            let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

            for gy in 0..3i32 {
                let cell_cy = cy + (gy - 1) as f32 * cell_step;
                if (py - cell_cy).abs() > cell_half + 1.5 {
                    continue;
                }
                for gx in 0..3i32 {
                    let cell_cx = cx + (gx - 1) as f32 * cell_step;
                    if (px - cell_cx).abs() > cell_half + 1.5 {
                        continue;
                    }
                    let cell_sd = squircle_signed_dist_px(px, py, cell_cx, cell_cy, cell_half);
                    let cell_cov =
                        squircle_pixel_coverage(px, py, cell_cx, cell_cy, cell_half, cell_sd);
                    if cell_cov > 0.0 {
                        let base = GRID_COLORS[(gy * 3 + gx) as usize];
                        let cell_v = ((py - (cell_cy - cell_half)) / cell_size).clamp(0.0, 1.0);
                        let sheen = (1.0 - cell_v) * 0.16;
                        let cr = (base[0] + (1.0 - base[0]) * sheen).clamp(0.0, 1.0);
                        let cg = (base[1] + (1.0 - base[1]) * sheen).clamp(0.0, 1.0);
                        let cb = (base[2] + (1.0 - base[2]) * sheen).clamp(0.0, 1.0);
                        let inv = 1.0 - cell_cov;
                        r = cr * cell_cov + r * inv;
                        g = cg * cell_cov + g * inv;
                        b = cb * cell_cov + b * inv;
                    }
                }
            }

            let idx = row_out + (x as usize) * 4;
            out[idx] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
            out[idx + 3] = 255;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Offline procedural generator for the built-in macOS-style generic app placeholder icon
/// (`n = 4.0` continuous squircle frosted slate tile with centered soft app glyph, subtle drop
/// shadow with `Alpha == 0` along the outer 1px edge, and `1.5px` top-lit specular rim).
///
/// Used on Dock Frame 0 when an application icon misses the binary disk cache so Frame 0 renders
/// instantaneously (`< 0.1 ms` via [`default_placeholder_app_icon_straight`]) with zero COM/GDI.
pub fn build_default_placeholder_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    // Neutral macOS frosted glass-slate gradient (`#5B6478` -> `#363D4D`).
    let bg_top = [91.0 / 255.0, 100.0 / 255.0, 120.0 / 255.0];
    let bg_bot = [54.0 / 255.0, 61.0 / 255.0, 77.0 / 255.0];

    // Centered subtle rounded-window emblem inside the tile.
    let emblem_r = tile_diam * 0.23;
    let emblem_bar_y = cy - emblem_r * 0.42;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;

        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;

                // Subtle centered frosted squircle window emblem.
                let em_sd = squircle_signed_dist_px(px, py, cx, cy, emblem_r);
                let em_cov = squircle_pixel_coverage(px, py, cx, cy, emblem_r, em_sd);
                if em_cov > 0.0 {
                    let is_header = py < emblem_bar_y;
                    let fg_a = if is_header { 0.34 } else { 0.22 } * em_cov;
                    let inv = 1.0 - fg_a;
                    r = 0.94 * fg_a + r * inv;
                    g = 0.96 * fg_a + g * inv;
                    b = 1.00 * fg_a + b * inv;
                }

                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;

                // 1.5px top-lit specular hairline rim matching macOS Dock icon tiles.
                if sd <= 0.5 && sd > -1.5 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_strength = if v_norm < 0.35 {
                        0.40 - (v_norm / 0.35) * 0.28
                    } else {
                        0.12 - ((v_norm - 0.35) / 0.65) * 0.06
                    };
                    let rim_a = (rim_band * rim_strength * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Offline procedural Frame-0 placeholder icon for the Downloads Stack folder tile (macOS sky-blue
/// squircle gradient with subtle folder tab crease, zero COM/Shell I/O).
pub fn build_default_placeholder_folder_icon(size_px: u32) -> IconRgba {
    let size = size_px.max(16);
    let size_f = size as f32;
    let radius = size_f * 0.44;
    let tile_diam = radius * 2.0;
    let cx = size_f * 0.5;
    let cy = size_f * 0.488;
    let shadow_cy = cy + size_f * 0.020;
    let shadow_blur = (size_f * 0.035).max(1.5);
    let tile_top = cy - radius;

    let bg_top = [104.0 / 255.0, 200.0 / 255.0, 252.0 / 255.0];
    let bg_bot = [18.0 / 255.0, 132.0 / 255.0, 240.0 / 255.0];
    let crease_y = tile_top + tile_diam * 0.28;

    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for y in 0..size {
        let py = y as f32 + 0.5;
        let v_norm = ((py - tile_top) / tile_diam).clamp(0.0, 1.0);
        let row_out = (y as usize) * (size as usize) * 4;
        for x in 0..size {
            let px = x as f32 + 0.5;
            let sd = squircle_signed_dist_px(px, py, cx, cy, radius);
            let cov = squircle_pixel_coverage(px, py, cx, cy, radius, sd);

            let shadow_a = if x == 0 || y == 0 || x + 1 == size || y + 1 == size {
                0.0
            } else {
                let sd_sh = squircle_signed_dist_px(px, py, cx, shadow_cy, radius);
                if sd_sh >= shadow_blur {
                    0.0
                } else if sd_sh <= 0.0 {
                    0.20
                } else {
                    let t = 1.0 - (sd_sh / shadow_blur);
                    0.20 * t * t
                }
            };

            if cov <= 0.0 && shadow_a <= 0.0 {
                continue;
            }

            let mut rgb_pm = [0.0f32; 3];
            let mut tile_a = 0.0f32;
            if cov > 0.0 {
                let mut r = bg_top[0] + (bg_bot[0] - bg_top[0]) * v_norm;
                let mut g = bg_top[1] + (bg_bot[1] - bg_top[1]) * v_norm;
                let mut b = bg_top[2] + (bg_bot[2] - bg_top[2]) * v_norm;
                if py < crease_y {
                    r *= 0.88;
                    g *= 0.90;
                    b *= 0.94;
                }
                rgb_pm = [r * cov, g * cov, b * cov];
                tile_a = cov;
                if sd <= 0.5 && sd > -1.5 {
                    let raw_band = (1.0 - (sd.min(0.0).abs() / 1.5)).clamp(0.0, 1.0);
                    let rim_band = raw_band * raw_band * (3.0 - 2.0 * raw_band);
                    let rim_a = (rim_band * 0.32 * tile_a).clamp(0.0, 1.0);
                    let inv_rim = 1.0 - rim_a;
                    rgb_pm[0] = rim_a + rgb_pm[0] * inv_rim;
                    rgb_pm[1] = rim_a + rgb_pm[1] * inv_rim;
                    rgb_pm[2] = rim_a + rgb_pm[2] * inv_rim;
                    tile_a = (rim_a + tile_a * inv_rim).min(1.0);
                }
            }

            let final_a = (tile_a + shadow_a * (1.0 - tile_a)).clamp(0.0, 1.0);
            let a_u8 = (final_a * 255.0).round().clamp(0.0, 255.0) as u8;
            let max_rgb = a_u8 as f32;
            let idx = row_out + (x as usize) * 4;
            out[idx] = (rgb_pm[0] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 1] = (rgb_pm[1] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 2] = (rgb_pm[2] * 255.0).round().clamp(0.0, max_rgb) as u8;
            out[idx + 3] = a_u8;
        }
    }

    IconRgba {
        width: size,
        height: size,
        pixels: out,
    }
}

/// Returns the cached `128x128` premultiplied default placeholder app [`IconRgba`] (computed once).
pub fn default_placeholder_app_icon() -> &'static IconRgba {
    static ICON: OnceLock<IconRgba> = OnceLock::new();
    ICON.get_or_init(|| build_default_placeholder_icon(DEFAULT_PLACEHOLDER_ICON_SIZE))
}

/// Returns the cached `128x128` straight-alpha default placeholder app [`StraightIconRgba`] for
/// instant Frame-0 Dock rendering on cache miss (zero COM/GDI/allocation on repeated reads).
pub fn default_placeholder_app_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| StraightIconRgba::from_premultiplied(default_placeholder_app_icon()))
}

/// Returns a cached `128x128` straight-alpha placeholder [`StraightIconRgba`] for the Dock Trash
/// slot on cold Frame 0 before the STA worker extracts the stock Windows Recycle Bin icon.
pub fn default_placeholder_recycle_bin_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| StraightIconRgba::from_premultiplied(default_placeholder_app_icon()))
}

/// Returns a cached `128x128` straight-alpha placeholder [`StraightIconRgba`] for the Downloads
/// Stack folder slot on cold Frame 0 before the STA worker extracts the native folder icon.
pub fn default_placeholder_folder_icon_straight() -> &'static StraightIconRgba {
    static ICON: OnceLock<StraightIconRgba> = OnceLock::new();
    ICON.get_or_init(|| {
        let pm = build_default_placeholder_folder_icon(DEFAULT_PLACEHOLDER_ICON_SIZE);
        StraightIconRgba::from_premultiplied(&pm)
    })
}
