use std::sync::Mutex;

use macos_kit::controls::SegmentedStyle;
use macos_kit::tokens::typography::{MACOS_KIT_FONT_MONO, MACOS_KIT_FONT_SANS};
use macos_kit::{MacAccent, MacTheme};
use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
use rune::{Cx, El, Env, Pixels, Runtime};

use super::reference::{clear_asset_vec, clear_ref_cache, load_figma_reference, set_mipmapped_rgba};
use super::specimens::build_specimen;
use super::types::{BenchKind, DiffAsset, DiffStats};

#[derive(Clone, Copy, PartialEq, Eq)]
struct DiffCacheKey {
    kind: BenchKind,
    dark: bool,
    high_contrast: bool,
    reduce_transparency: bool,
    accent: MacAccent,
    segmented_style: SegmentedStyle,
}

static DIFF_CACHE: Mutex<Vec<(DiffCacheKey, DiffAsset)>> = Mutex::new(Vec::new());

#[derive(Clone, Copy)]
struct OffscreenSpecimenState {
    kind: BenchKind,
    theme: MacTheme,
    seg_style: SegmentedStyle,
}

fn offscreen_specimen_view(s: &OffscreenSpecimenState, _: &mut Cx<OffscreenSpecimenState>) -> El {
    build_specimen(s.kind, &s.theme, s.seg_style)
}

fn compute_heatmap_and_stats(
    figma_rgba: &[u8],
    rune_rgba: &[u8],
    pixel_count: usize,
) -> (Vec<u8>, DiffStats) {
    let mut diff_rgba = vec![0u8; pixel_count * 4];
    let mut sum_err: u64 = 0;
    let mut sum_sq_err: u64 = 0;
    let mut over_2: u64 = 0;
    let mut within_8: u64 = 0;
    let mut hot_24: u64 = 0;
    let mut max_diff: u8 = 0;

    for i in 0..pixel_count {
        let base = i * 4;
        let dr = figma_rgba[base].abs_diff(rune_rgba[base]);
        let dg = figma_rgba[base + 1].abs_diff(rune_rgba[base + 1]);
        let db = figma_rgba[base + 2].abs_diff(rune_rgba[base + 2]);
        let peak = dr.max(dg).max(db);
        sum_err += u64::from(dr) + u64::from(dg) + u64::from(db);
        sum_sq_err += u64::from(dr) * u64::from(dr)
            + u64::from(dg) * u64::from(dg)
            + u64::from(db) * u64::from(db);
        if peak > 2 {
            over_2 += 1;
        }
        if peak <= 8 {
            within_8 += 1;
        }
        if peak > 24 {
            hot_24 += 1;
        }
        if peak > max_diff {
            max_diff = peak;
        }

        // Exact `|Figma - Rune| * 5.0` amplified error + thermal color ramp so >2px geometric
        // drift pops unmistakably in blazing amber/red against dark match areas.
        let amp_r = (u16::from(dr) * 5).min(255) as u8;
        let amp_g = (u16::from(dg) * 5).min(255) as u8;
        let amp_b = (u16::from(db) * 5).min(255) as u8;
        let amp_peak = (u16::from(peak) * 5).min(255) as u8;

        let (hr, hg, hb) = if peak <= 2 {
            (8, 11, 18)
        } else if peak <= 12 {
            // Cool cyan-blue subtle anti-aliasing delta blended with amplified RGB
            (amp_r / 2, (amp_peak / 2).max(amp_g), amp_peak.max(amp_b))
        } else if peak <= 32 {
            // Vivid amber-gold noticeable delta
            (amp_peak, (amp_peak as u16 * 3 / 4) as u8, amp_b / 3)
        } else {
            // Blazing red -> white-hot geometric / color mismatch!
            let hot = (u16::from(peak.saturating_sub(32)) * 3).min(255) as u8;
            (255, hot / 2, hot / 3)
        };
        diff_rgba[base] = hr;
        diff_rgba[base + 1] = hg;
        diff_rgba[base + 2] = hb;
        diff_rgba[base + 3] = 255;
    }

    let denom = (pixel_count.max(1) * 3) as f32;
    let stats = DiffStats {
        mae_lsb: sum_err as f32 / denom,
        rmse_lsb: (sum_sq_err as f32 / denom).sqrt(),
        over_2_lsb_pct: (over_2 as f32 / pixel_count.max(1) as f32) * 100.0,
        within_8_pct: (within_8 as f32 / pixel_count.max(1) as f32) * 100.0,
        hot_over_24_pct: (hot_24 as f32 / pixel_count.max(1) as f32) * 100.0,
        max_diff,
    };
    (diff_rgba, stats)
}

/// Renders the live Rune specimen offscreen at exact 2x Retina pixel dimensions matching the
/// cropped Figma Ground Truth PNG, and computes `|Figma_RGB - Rune_RGB| * 5.0` heatmap + stats.
pub fn compute_pixel_diff(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
) -> Result<DiffAsset, String> {
    let key = DiffCacheKey {
        kind,
        dark: theme.dark,
        high_contrast: theme.high_contrast,
        reduce_transparency: theme.reduce_transparency,
        accent: theme.accent,
        segmented_style: seg_style,
    };
    if let Ok(guard) = DIFF_CACHE.lock()
        && let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key)
    {
        return Ok(existing.clone());
    }

    let figma = load_figma_reference(kind, theme.dark)?;
    let (w_dip, h_dip) = kind.logical_size();
    let scale = 2.0_f32;
    let pw = (w_dip * scale).round() as u32;
    let ph = (h_dip * scale).round() as u32;
    if figma.width != pw || figma.height != ph {
        return Err(format!(
            "dimension mismatch: Figma {}x{} vs Rune {}x{}",
            figma.width, figma.height, pw, ph
        ));
    }

    let gpu = Gpu::test_headless()
        .ok_or_else(|| "Gpu::test_headless() unavailable for Pixel Diff".to_owned())?;
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let init = OffscreenSpecimenState {
        kind,
        theme: theme.with_dpi_scale(scale),
        seg_style,
    };
    let mut rt = Runtime::new(
        init,
        offscreen_specimen_view,
        (w_dip, h_dip),
        Env::new(theme.dark, scale),
    );
    rt.set_font_families(MACOS_KIT_FONT_SANS, MACOS_KIT_FONT_MONO);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);

    let target = Offscreen::new(&gpu.device, pw, ph);
    macos_optical::render_runtime_to_offscreen(
        &mut renderer,
        &gpu.device,
        &gpu.queue,
        &target,
        &mut rt,
    );
    let rune_rgba = target.read(&gpu.device);

    let pixel_count = (pw as usize) * (ph as usize);
    let (diff_rgba, stats) = compute_heatmap_and_stats(&figma.rgba, &rune_rgba, pixel_count);
    let pixels = Pixels::new();
    set_mipmapped_rgba(&pixels, pw, ph, diff_rgba);
    let asset = DiffAsset { pixels, stats };

    if let Ok(mut guard) = DIFF_CACHE.lock() {
        while guard.len() >= 4 {
            guard.remove(0);
        }
        guard.push((key, asset.clone()));
    }
    Ok(asset)
}

pub(super) fn lookup_cached_pixel_diff(
    kind: BenchKind,
    theme: &MacTheme,
    seg_style: SegmentedStyle,
) -> Option<DiffAsset> {
    let key = DiffCacheKey {
        kind,
        dark: theme.dark,
        high_contrast: theme.high_contrast,
        reduce_transparency: theme.reduce_transparency,
        accent: theme.accent,
        segmented_style: seg_style,
    };
    let guard = DIFF_CACHE.lock().ok()?;
    guard.iter().find(|(k, _)| *k == key).map(|(_, a)| a.clone())
}

/// Clears cached Figma reference PNGs and pixel-diff heatmaps when leaving Overview.
pub fn clear_bench_caches() {
    clear_ref_cache();
    clear_asset_vec(&DIFF_CACHE, |a| &a.pixels);
}
