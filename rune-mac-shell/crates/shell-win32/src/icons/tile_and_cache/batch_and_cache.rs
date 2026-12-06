use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use super::super::extract::extract_icon_for_app;
use super::super::normalize::{
    DEFAULT_ICON_SIZE, IconRgba, downscale_2x2_box_rgba, downscale_icon_rgba_fast,
    normalize_icon_to_square,
};
use super::squircle_tile::apply_squircle_tile;
use crate::DockAppEntry;

/// Input item for [`normalize_icons_batch_parallel`] (pure-CPU RGBA normalization pipeline).
#[derive(Debug, Clone)]
pub struct RawIconBatchItem {
    /// Raw premultiplied RGBA8 icon bitmap.
    pub icon: IconRgba,
    /// Target square side length in physical pixels (e.g. `256` for Dock, `64` for Spotlight).
    pub target_px: u32,
    /// Composite onto a continuous `n = 4.0` macOS squircle tile ([`apply_squircle_tile`]).
    pub apply_squircle: bool,
    /// Build full `2×2` box-filtered premultiplied mipmap chain (`N -> N/2 -> ... -> 1`).
    pub build_mipmaps: bool,
}

/// Output item produced by [`normalize_icons_batch_parallel`] in exact input order.
#[derive(Debug, Clone)]
pub struct NormalizedIconBatchOutput {
    /// Base normalized (and optionally squircle-tiled) premultiplied RGBA8 icon at `target_px`.
    pub icon: IconRgba,
    /// Full `2×2` box-filtered mipmap chain starting with `icon` (`[icon]` when `build_mipmaps` is `false`).
    pub mipmaps: Vec<IconRgba>,
}

/// Pure-CPU helper building the `2×2` box-filtered premultiplied RGBA mipmap chain down to `1×1`.
pub fn build_icon_mipmap_chain(base: IconRgba) -> Vec<IconRgba> {
    let mut chain = Vec::new();
    let mut cur = base;
    loop {
        let w = cur.width;
        let h = cur.height;
        let next = if w > 1 || h > 1 {
            Some(downscale_2x2_box_rgba(w, h, &cur.pixels))
        } else {
            None
        };
        chain.push(cur);
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    chain
}

/// Normalizes a batch of decoded RGBA icons in parallel via `windows_threading::for_each`,
/// executing pure-CPU bounding-box crop + [`normalize_icon_to_square`], optional
/// [`apply_squircle_tile`], fast downscaling, and optional `2×2` box mipmap generation while
/// preserving exact input ordering.
///
/// **MTA/STA safety:** Strictly pure CPU pixel math — never touches COM, WinRT, or GDI.
pub fn normalize_icons_batch_parallel(
    items: Vec<RawIconBatchItem>,
) -> Vec<NormalizedIconBatchOutput> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut outputs: Vec<Option<NormalizedIconBatchOutput>> =
        (0..items.len()).map(|_| None).collect();

    windows_threading::for_each(outputs.iter_mut().zip(items), |(slot, item)| {
        let target_px = item.target_px.max(16);
        let squared = normalize_icon_to_square(item.icon.width, item.icon.height, item.icon.pixels);
        let final_icon = if item.apply_squircle {
            apply_squircle_tile(&squared, target_px)
        } else if squared.width != target_px || squared.height != target_px {
            downscale_icon_rgba_fast(squared, target_px)
        } else {
            squared
        };
        let (icon, mipmaps) = if item.build_mipmaps {
            let chain = build_icon_mipmap_chain(final_icon);
            let base = chain[0].clone();
            (base, chain)
        } else {
            let base = final_icon.clone();
            (base, vec![final_icon])
        };
        *slot = Some(NormalizedIconBatchOutput { icon, mipmaps });
    });

    outputs
        .into_iter()
        .map(|slot| slot.expect("every batch slot populated by windows_threading::for_each"))
        .collect()
}

/// Thread-safe cache of premultiplied RGBA8 icons keyed by `app_id`.
#[derive(Clone)]
pub struct IconCache {
    icon_size: u32,
    entries: Arc<RwLock<HashMap<String, Arc<IconRgba>>>>,
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new(DEFAULT_ICON_SIZE)
    }
}

impl IconCache {
    /// Creates an empty icon cache targeting `icon_size x icon_size` (default `256`).
    pub fn new(icon_size: u32) -> Self {
        Self {
            icon_size: icon_size.max(16),
            entries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Returns the configured icon extraction resolution in pixels.
    pub fn icon_size(&self) -> u32 {
        self.icon_size
    }

    /// Looks up a cached icon by `app_id`.
    pub fn get(&self, app_id: &str) -> Option<Arc<IconRgba>> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
            .cloned()
    }

    /// Returns the cached icon for `entry.app_id`, or extracts and caches it on miss.
    pub fn get_or_extract(&self, entry: &DockAppEntry) -> Option<Arc<IconRgba>> {
        if let Some(cached) = self.get(&entry.app_id) {
            return Some(cached);
        }
        let extracted = extract_icon_for_app(entry, self.icon_size).ok()?;
        Some(self.insert(entry.app_id.clone(), extracted))
    }

    /// Inserts or replaces an icon in the cache.
    pub fn insert(&self, app_id: impl Into<String>, icon: IconRgba) -> Arc<IconRgba> {
        let arc = Arc::new(icon);
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(app_id.into(), Arc::clone(&arc));
        arc
    }

    /// Removes a single entry from the cache.
    pub fn invalidate(&self, app_id: &str) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(app_id);
    }

    /// Clears all cached icons.
    pub fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Returns the number of cached icons.
    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Returns `true` if the cache contains no icons.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
