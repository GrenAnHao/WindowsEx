//! Soda Music-inspired album cover dominant palette extractor and friendly GSMTC app names.

use shell_ui::UiLocale;

/// Neutral dark charcoal fallback when an album cover has too little color saturation.
const NEUTRAL_BG_TOP: [u8; 3] = [62, 64, 72];
const NEUTRAL_BG_BOTTOM: [u8; 3] = [34, 36, 42];
/// BT.709 relative luminance ceilings guaranteeing `>= 4.9:1` WCAG AA contrast for white ink.
const TOP_MAX_REL_LUM: f32 = 0.155;
const BOT_MAX_REL_LUM: f32 = 0.090;

/// Extracts a 180-degree Soda Music gradient pair `(bg_top, bg_bottom)` (`--color-base-5` to
/// `--color-base-7`) from straight-alpha RGBA8 album cover pixels.
pub fn extract_soda_cover_palette(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Option<([u8; 3], [u8; 3])> {
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if rgba.len() < pixel_count.checked_mul(4)? {
        return None;
    }

    const BUCKETS: usize = 24;
    let mut bucket_w = [0.0_f64; BUCKETS];
    let mut bucket_r = [0.0_f64; BUCKETS];
    let mut bucket_g = [0.0_f64; BUCKETS];
    let mut bucket_b = [0.0_f64; BUCKETS];

    let cols = width.min(32);
    let rows = height.min(32);
    let mut opaque_samples = 0_u32;
    let mut colorful_samples = 0_u32;

    for sy in 0..rows {
        let py = ((sy as u64 * height as u64) / rows as u64) as usize;
        let ny = (sy as f64 + 0.5) / rows as f64;
        for sx in 0..cols {
            let px = ((sx as u64 * width as u64) / cols as u64) as usize;
            let idx = (py * width as usize + px) * 4;
            let a = rgba[idx + 3];
            if a < 128 {
                continue;
            }
            opaque_samples += 1;
            let r = f32::from(rgba[idx]) / 255.0;
            let g = f32::from(rgba[idx + 1]) / 255.0;
            let b = f32::from(rgba[idx + 2]) / 255.0;
            let (h, s, l) = rgb_to_hsl(r, g, b);
            if s < 0.08 || !(0.06..=0.94).contains(&l) {
                continue;
            }
            colorful_samples += 1;
            let nx = (sx as f64 + 0.5) / cols as f64;
            let in_center = (0.15..=0.85).contains(&nx) && (0.15..=0.85).contains(&ny);
            let pos_w = if in_center { 1.15_f64 } else { 0.85_f64 };
            let mid_w = f64::from((1.0 - (l - 0.48).abs() * 1.45).clamp(0.08, 1.0));
            let sat_w = f64::from(0.18 + s.powf(1.25));
            let w = mid_w * sat_w * pos_w;

            let bi = (((h / 15.0).floor() as isize).rem_euclid(BUCKETS as isize)) as usize;
            bucket_w[bi] += w;
            bucket_r[bi] += f64::from(r) * w;
            bucket_g[bi] += f64::from(g) * w;
            bucket_b[bi] += f64::from(b) * w;
        }
    }

    if opaque_samples == 0 {
        return None;
    }
    let colorful_ratio = f64::from(colorful_samples) / f64::from(opaque_samples);
    let Some((best_idx, &best_w)) = bucket_w
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
    else {
        return Some((NEUTRAL_BG_TOP, NEUTRAL_BG_BOTTOM));
    };
    if colorful_ratio < 0.04 || best_w <= 0.0 {
        return Some((NEUTRAL_BG_TOP, NEUTRAL_BG_BOTTOM));
    }

    let prev_idx = (best_idx + BUCKETS - 1) % BUCKETS;
    let next_idx = (best_idx + 1) % BUCKETS;
    let tot_w = bucket_w[best_idx] + 0.5 * (bucket_w[prev_idx] + bucket_w[next_idx]);
    let avg_r = ((bucket_r[best_idx] + 0.5 * (bucket_r[prev_idx] + bucket_r[next_idx])) / tot_w) as f32;
    let avg_g = ((bucket_g[best_idx] + 0.5 * (bucket_g[prev_idx] + bucket_g[next_idx])) / tot_w) as f32;
    let avg_b = ((bucket_b[best_idx] + 0.5 * (bucket_b[prev_idx] + bucket_b[next_idx])) / tot_w) as f32;

    let (dom_h, dom_s, dom_l) = rgb_to_hsl(avg_r, avg_g, avg_b);
    let s_top = dom_s.clamp(0.10, 0.88);
    let s_bot = (s_top * 1.12).min(0.95);
    let (l_top, top_rgb) = clamp_hsl_for_luminance(dom_h, s_top, dom_l.clamp(0.28, 0.43), 0.14, TOP_MAX_REL_LUM);
    let bot_target_l = (l_top * 0.66).clamp(0.14, 0.29);
    let (_, bot_rgb) = clamp_hsl_for_luminance(dom_h, s_bot, bot_target_l, 0.10, BOT_MAX_REL_LUM);
    Some((top_rgb, bot_rgb))
}

/// Formats a GSMTC `SourceAppUserModelId` into a concise localized app label.
pub fn friendly_media_app_name(app_id: &str, locale: UiLocale) -> String {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let tr = |cn: &str, tw: &str, en: &str| match locale {
        UiLocale::ZhCn => cn.to_string(),
        UiLocale::ZhTw | UiLocale::ZhHk => tw.to_string(),
        UiLocale::EnUs => en.to_string(),
    };
    if lower.contains("sodamusic") || lower.contains("qishui") {
        return tr("汽水音乐", "汽水音樂", "Soda Music");
    }
    if lower.contains("cloudmusic") {
        return tr("网易云音乐", "網易雲音樂", "NetEase Music");
    }
    if lower.contains("qqmusic") {
        return tr("QQ音乐", "QQ音樂", "QQ Music");
    }
    if lower.contains("kugou") {
        return tr("酷狗音乐", "酷狗音樂", "KuGou Music");
    }
    if lower.contains("kuwo") {
        return tr("酷我音乐", "酷我音樂", "KuWo Music");
    }
    if lower.contains("spotify") {
        return "Spotify".to_string();
    }
    if lower.contains("applemusic") || lower.contains("apple.music") {
        return "Apple Music".to_string();
    }
    if lower.contains("itunes") {
        return "iTunes".to_string();
    }
    if lower.contains("zunemusic") || lower.contains("microsoft.media") || lower.contains("music.ui") {
        return tr("媒体播放器", "媒體播放器", "Media Player");
    }
    if lower.contains("chrome") {
        return "Chrome".to_string();
    }
    if lower.contains("msedge") {
        return "Edge".to_string();
    }
    if lower.contains("firefox") {
        return "Firefox".to_string();
    }
    if lower.contains("foobar2000") {
        return "foobar2000".to_string();
    }
    if lower.contains("potplayer") {
        return "PotPlayer".to_string();
    }
    if lower.contains("vlc") {
        return "VLC".to_string();
    }
    if lower.contains("yesplaymusic") {
        return "YesPlayMusic".to_string();
    }
    if lower.contains("lx-music") || lower.contains("lxmusic") {
        return tr("洛雪音乐", "洛雪音樂", "LX Music");
    }
    let clean = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .split('!')
        .next()
        .unwrap_or(trimmed);
    let stem = clean.strip_suffix(".exe").or_else(|| clean.strip_suffix(".EXE")).unwrap_or(clean).trim();
    if stem.chars().count() <= 24 {
        stem.to_string()
    } else {
        String::new()
    }
}

fn clamp_hsl_for_luminance(
    h_deg: f32,
    s: f32,
    l_init: f32,
    l_floor: f32,
    max_rel_lum: f32,
) -> (f32, [u8; 3]) {
    let init_rgb = hsl_to_rgb(h_deg, s, l_init);
    if relative_luminance(init_rgb) <= max_rel_lum || l_init <= l_floor {
        return (l_init, init_rgb);
    }
    let mut lo = l_floor.min(l_init);
    let mut hi = l_init;
    let mut best_l = lo;
    let mut best_rgb = hsl_to_rgb(h_deg, s, lo);
    for _ in 0..14 {
        let mid = 0.5 * (lo + hi);
        let cand = hsl_to_rgb(h_deg, s, mid);
        if relative_luminance(cand) <= max_rel_lum {
            best_l = mid;
            best_rgb = cand;
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (best_l, best_rgb)
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let l = 0.5 * (max_c + min_c);
    let d = max_c - min_c;
    if d <= 1.0e-5 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max_c - min_c) } else { d / (max_c + min_c) };
    let h_raw = if (max_c - r).abs() <= 1.0e-5 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max_c - g).abs() <= 1.0e-5 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    ((h_raw * 60.0).rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h_deg: f32, s: f32, l: f32) -> [u8; 3] {
    if s <= 1.0e-5 {
        let v = (l * 255.0).round().clamp(0.0, 255.0) as u8;
        return [v, v, v];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hk = (h_deg / 360.0).rem_euclid(1.0);
    let chan = |t: f32| -> u8 {
        let t = t.rem_euclid(1.0);
        let c = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (c * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [chan(hk + 1.0 / 3.0), chan(hk), chan(hk - 1.0 / 3.0)]
}

fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let ch = |c: u8| {
        let s = f32::from(c) / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * ch(rgb[0]) + 0.7152 * ch(rgb[1]) + 0.0722 * ch(rgb[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_cover(rgb: [u8; 3], w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        out
    }

    #[test]
    fn soda_palette_handles_blue_warm_bright_and_bw_covers() {
        let blue_px = solid_cover([28, 96, 206], 32, 32);
        let (b_top, b_bot) = extract_soda_cover_palette(32, 32, &blue_px).expect("blue");
        assert!(b_top[2] > b_top[0] && b_bot[2] > b_bot[0]);
        assert!(relative_luminance(b_top) > relative_luminance(b_bot));
        assert!(relative_luminance(b_top) <= TOP_MAX_REL_LUM + 0.002);

        let warm_px = solid_cover([177, 152, 126], 32, 32);
        let (w_top, w_bot) = extract_soda_cover_palette(32, 32, &warm_px).expect("warm");
        assert!(w_top[0] > w_top[2] && w_bot[0] > w_bot[2]);
        assert!(relative_luminance(w_top) <= TOP_MAX_REL_LUM + 0.002);

        let yellow_px = solid_cover([255, 240, 60], 32, 32);
        let (y_top, y_bot) = extract_soda_cover_palette(32, 32, &yellow_px).expect("yellow");
        assert!(relative_luminance(y_top) <= TOP_MAX_REL_LUM + 0.002);
        assert!(relative_luminance(y_bot) <= BOT_MAX_REL_LUM + 0.002);

        let bw_px = solid_cover([215, 215, 215], 32, 32);
        assert_eq!(extract_soda_cover_palette(32, 32, &bw_px), Some((NEUTRAL_BG_TOP, NEUTRAL_BG_BOTTOM)));
    }

    #[test]
    fn friendly_media_app_name_maps_common_players() {
        assert_eq!(friendly_media_app_name("SodaMusic.exe", UiLocale::ZhCn), "汽水音乐");
        assert_eq!(friendly_media_app_name("SodaMusic.exe", UiLocale::EnUs), "Soda Music");
        assert_eq!(friendly_media_app_name("Spotify.exe", UiLocale::ZhCn), "Spotify");
        assert_eq!(friendly_media_app_name("msedge.exe", UiLocale::ZhCn), "Edge");
    }
}
