//! System tray icon pixel cache synchronization and diagnostics.

use std::collections::HashSet;
use std::path::Path;

use shell_ui::{BLANK_FRAME_HASH, TrayIconViewItem, TrayRuntimeKey, TraySlotCacheKey};
use shell_win32::{IconRgba, TrayIconEntry, is_class_identity};

use super::store::UiIconStore;

fn hash_icon_rgba(icon: Option<&IconRgba>) -> u64 {
    let Some(ic) = icon else {
        return 0;
    };
    let mut h: u64 = 0xcbf29ce484222325;
    for b in ic
        .width
        .to_le_bytes()
        .into_iter()
        .chain(ic.height.to_le_bytes())
        .chain(ic.pixels.iter().copied())
    {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    if h == 0 { 1 } else { h }
}

impl UiIconStore {
    /// Builds [`TrayIconViewItem`] entries for the right-side MenuBar system tray strip across all
    /// `N` monitors using the bounded in-place [`TrayPixelCache`]:
    /// - Keys strictly by runtime identity `(owner_hwnd, uid)` (falling back to `entry.id` only for
    ///   synthetic/registry-only items where `hwnd == 0`), never permanently caching by static
    ///   `stable_key` alone.
    /// - Reuses one persistent [`rune::Pixels`] handle per active slot and overwrites texels
    ///   in-place only when `(frame_revision, frame_hash, is_blank_frame)` changes, so all `N`
    ///   monitors' `ImageAtlas`es overwrite the exact same `(pixels.id, level)` slot via
    ///   `write_texture_rect` with zero VRAM growth.
    /// - Preserves intentional blank / `1200 ms` Ghost-Hold frames (`is_blank_frame == true`,
    ///   `frame_hash == BLANK_FRAME_HASH`) without uploading pixels or triggering fallbacks.
    /// - Immediately evicts removed slots on `retain_active`, dropping their `Pixels` handles so
    ///   Rune reclaims GPU atlas slots on the next `ImageAtlas::end_frame`.
    pub fn build_tray_items(&self, entries: &[TrayIconEntry]) -> Vec<TrayIconViewItem> {
        let mut cache = self.tray_pixels.lock().unwrap_or_else(|e| e.into_inner());
        let mut active_keys = HashSet::with_capacity(entries.len());
        let items: Vec<TrayIconViewItem> = entries
            .iter()
            .map(|entry| {
                let runtime_id = entry.runtime_key();
                let cache_key = TraySlotCacheKey::from_runtime_or_id(runtime_id, &entry.id);
                active_keys.insert(cache_key.clone());

                let is_blank_frame = entry.is_blank_frame;
                let frame_hash = if is_blank_frame {
                    BLANK_FRAME_HASH
                } else if entry.frame_hash != BLANK_FRAME_HASH {
                    entry.frame_hash
                } else {
                    hash_icon_rgba(entry.icon.as_ref())
                };
                let (pixels, cached_has_icon) = cache.sync_slot_lazy(
                    cache_key,
                    entry.frame_revision,
                    frame_hash,
                    is_blank_frame,
                    || {
                        entry
                            .icon
                            .as_ref()
                            .map(|ic| (ic.width, ic.height, ic.to_straight_rgba()))
                    },
                );
                let has_icon = !is_blank_frame && cached_has_icon;

                // Human copy only: a "class:<WindowClass>" stable identity (PPL / driver-protected owner
                // whose image path is unreadable) must never leak into the tooltip as technical text.
                let tooltip = if !entry.tooltip.trim().is_empty() {
                    entry.tooltip.clone()
                } else if is_class_identity(&entry.exe_name) {
                    "Tray App".to_string()
                } else if !entry.exe_name.is_empty() {
                    Path::new(&entry.exe_name)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&entry.exe_name)
                        .to_string()
                } else {
                    "Tray App".to_string()
                };

                TrayIconViewItem {
                    id: entry.id.clone(),
                    tooltip,
                    icon: pixels,
                    has_icon,
                    is_promoted: entry.is_promoted,
                    runtime_id,
                    frame_revision: entry.frame_revision,
                    frame_hash,
                    is_blank_frame,
                    is_blinking: entry.is_blinking,
                }
            })
            .collect();

        cache.retain_active(&active_keys);
        items
    }

    /// Number of currently cached active tray slots in `tray_pixels` (`<= active_slots`).
    #[allow(dead_code)]
    pub fn tray_pixel_cache_len(&self) -> usize {
        self.tray_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Total number of non-blank in-place tray pixel uploads performed across this store's lifetime.
    #[allow(dead_code)]
    pub fn tray_pixel_upload_count(&self) -> u64 {
        self.tray_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .upload_count()
    }

    /// Returns `(pixels_id, generation)` for the cached tray slot `(runtime_id, id)`, if present.
    #[allow(dead_code)]
    pub fn tray_pixel_signature(
        &self,
        runtime_id: TrayRuntimeKey,
        id: &str,
    ) -> Option<(u64, u64)> {
        let key = TraySlotCacheKey::from_runtime_or_id(runtime_id, id);
        self.tray_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slot_pixels_signature(&key)
    }

    /// Returns the latest cached `frame_revision` for `(runtime_id, id)`, if present.
    #[allow(dead_code)]
    pub fn tray_pixel_revision(&self, runtime_id: TrayRuntimeKey, id: &str) -> Option<u64> {
        let key = TraySlotCacheKey::from_runtime_or_id(runtime_id, id);
        self.tray_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .slot_revision(&key)
    }
}
