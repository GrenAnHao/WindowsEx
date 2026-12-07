use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rune::Pixels;

use super::types::{BenchKind, RefAsset};

#[derive(Clone, Copy, PartialEq, Eq)]
struct RefCacheKey {
    kind: BenchKind,
    dark: bool,
}

static REF_CACHE: Mutex<Vec<(RefCacheKey, RefAsset)>> = Mutex::new(Vec::new());

pub(super) fn set_mipmapped_rgba(pixels: &Pixels, width: u32, height: u32, rgba: Vec<u8>) {
    const MAX_MIP_SIDE: u32 = 8192;
    if width == 0 || height == 0 || width > MAX_MIP_SIDE || height > MAX_MIP_SIDE {
        pixels.set(width, height, rgba);
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let cache = rune::ImageCache::new(Arc::new(move || {
        let _ = tx.send(());
    }));
    cache.rgba_into(pixels, width, height, rgba);
    let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
}

pub(super) fn clear_asset_vec<K, V>(slot: &Mutex<Vec<(K, V)>>, pixels_of: impl Fn(&V) -> &Pixels) {
    if let Ok(mut guard) = slot.lock() {
        for (_, item) in guard.drain(..) {
            pixels_of(&item).set(0, 0, Vec::new());
        }
        guard.shrink_to_fit();
    }
}

pub(super) fn clear_ref_cache() {
    clear_asset_vec(&REF_CACHE, |a| &a.pixels);
}

fn resolve_audit_renders_dir() -> Option<PathBuf> {
    let candidates = [
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/macos27-audit/renders"),
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/macos27-audit/renders"),
        PathBuf::from("docs/macos27-audit/renders"),
        PathBuf::from("../docs/macos27-audit/renders"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}

/// Loads, crops to the exact Figma section rectangle, and 2×2 box-downsamples (`4x -> 2x`)
/// an official `figma-native` Ground Truth PNG.
pub fn load_figma_reference(kind: BenchKind, dark: bool) -> Result<RefAsset, String> {
    let key = RefCacheKey { kind, dark };
    if let Ok(guard) = REF_CACHE.lock()
        && let Some((_, existing)) = guard.iter().find(|(k, _)| *k == key)
    {
        return Ok(existing.clone());
    }

    let renders_dir = resolve_audit_renders_dir()
        .ok_or_else(|| "docs/macos27-audit/renders directory not found".to_owned())?;
    let (rel_path, (cx, cy, cw, ch)) = kind.png_spec(dark);
    let full_path = renders_dir.join(rel_path);
    let file = File::open(&full_path)
        .map_err(|e| format!("failed to open '{}': {e}", full_path.display()))?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("failed to decode PNG header '{}': {e}", full_path.display()))?;
    let mut raw = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut raw)
        .map_err(|e| format!("failed to decode PNG frame '{}': {e}", full_path.display()))?;
    let src_w = info.width;
    let src_h = info.height;
    let bpp = match info.color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3usize,
        other => return Err(format!("unsupported PNG color type {other:?}")),
    };

    // Exact 2x2 box-filter crop from 4x source -> crisp 2x Retina target (`cw/2 × ch/2`).
    let out_w = (cw / 2).max(1);
    let out_h = (ch / 2).max(1);
    let mut out = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    let sample_rgba = |x: u32, y: u32| -> [u32; 4] {
        let sx = x.min(src_w.saturating_sub(1)) as usize;
        let sy = y.min(src_h.saturating_sub(1)) as usize;
        let idx = (sy * (src_w as usize) + sx) * bpp;
        if bpp == 4 {
            [
                u32::from(raw[idx]),
                u32::from(raw[idx + 1]),
                u32::from(raw[idx + 2]),
                u32::from(raw[idx + 3]),
            ]
        } else {
            [
                u32::from(raw[idx]),
                u32::from(raw[idx + 1]),
                u32::from(raw[idx + 2]),
                255,
            ]
        }
    };

    for oy in 0..out_h {
        let sy0 = cy + oy * 2;
        let sy1 = sy0 + 1;
        for ox in 0..out_w {
            let sx0 = cx + ox * 2;
            let sx1 = sx0 + 1;
            let p00 = sample_rgba(sx0, sy0);
            let p10 = sample_rgba(sx1, sy0);
            let p01 = sample_rgba(sx0, sy1);
            let p11 = sample_rgba(sx1, sy1);
            let dst = ((oy as usize) * (out_w as usize) + (ox as usize)) * 4;
            for ch_i in 0..4 {
                out[dst + ch_i] = ((p00[ch_i] + p10[ch_i] + p01[ch_i] + p11[ch_i] + 2) / 4) as u8;
            }
        }
    }

    drop(raw);
    let pixels = Pixels::new();
    set_mipmapped_rgba(&pixels, out_w, out_h, out.clone());
    let asset = RefAsset {
        width: out_w,
        height: out_h,
        rgba: Arc::new(out),
        pixels,
    };

    if let Ok(mut guard) = REF_CACHE.lock() {
        while guard.len() >= 2 {
            guard.remove(0);
        }
        guard.push((key, asset.clone()));
    }
    Ok(asset)
}
