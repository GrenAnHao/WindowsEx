//! Apps Launcher tile icon decoding, binary disk caching, mipmap caching, and UWP logo caching.

use std::path::Path;
use std::sync::Arc;

use shell_ui::{MipmapIconPayload, build_straight_rgba_mip_payload};
use shell_win32::{
    IconCacheKey, IconRgba, StraightIconRgba, apply_squircle_tile_bleed, extract_icon_for_shortcut,
};

use super::launch_planner::{resolve_uwp_aumid, should_load_uwp_logo_on_mta};
use super::store::UiIconStore;

/// Target square resolution (px) for normalized Apps Launcher squircle tile icons.
pub const LAUNCHER_ICON_TARGET_PX: u32 = 128;

impl UiIconStore {
    /// Returns `true` if `app_id` already has a decoded icon cached in `launcher_icons` RAM LRU
    /// without cloning its pixel buffer.
    pub fn has_cached_launcher_icon(&self, app_id: &str) -> bool {
        self.launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(app_id)
    }

    /// Returns a cached straight-alpha `(width, height, rgba)` Apps Launcher icon if already decoded.
    #[allow(dead_code)]
    pub fn get_cached_launcher_icon(&self, app_id: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
    }

    /// Returns the cached prebuilt mip chain for an Apps Launcher tile (O(1) `Arc` clone), so the
    /// UI thread only wraps it via `MipmapIconHandle::from_payload` instead of regenerating mips.
    pub fn get_cached_launcher_icon_mips(&self, app_id: &str) -> Option<Arc<MipmapIconPayload>> {
        self.launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mips(app_id)
    }

    fn store_launcher_straight_icon(
        &self,
        app_id: &str,
        width: u32,
        height: u32,
        straight: Vec<u8>,
    ) {
        // Compute linear-premultiplied mip chain outside the LRU mutex so parallel warmers never
        // serialize on CPU mip generation.
        let mips = build_straight_rgba_mip_payload(width, height, straight.clone());
        let mut cache = self
            .launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.insert(app_id.to_string(), width, height, straight, mips);
    }

    fn insert_launcher_straight_icon(
        &self,
        app_id: &str,
        width: u32,
        height: u32,
        straight: Vec<u8>,
    ) -> (u32, u32, Vec<u8>) {
        let ret = straight.clone();
        self.store_launcher_straight_icon(app_id, width, height, straight);
        (width, height, ret)
    }

    /// Attempts to populate `launcher_icons` for `app_id` purely from the binary `DiskIconCache`
    /// without invoking Win32 Shell COM, GDI, or WinRT (safe for parallel multi-core warming).
    pub fn try_load_launcher_icon_from_disk_cache(
        &self,
        app_id: &str,
        icon_path: Option<&Path>,
        launch_path: Option<&Path>,
        aumid: Option<&str>,
    ) -> bool {
        if self.has_cached_launcher_icon(app_id) {
            return true;
        }
        let Some(cache) = self.launcher_disk_cache() else {
            return false;
        };
        let resolved_aumid = resolve_uwp_aumid(aumid, launch_path);
        if should_load_uwp_logo_on_mta(aumid, icon_path, launch_path) {
            if let Some(ref aumid_str) = resolved_aumid {
                let key = IconCacheKey::for_launcher_uwp(aumid_str, LAUNCHER_ICON_TARGET_PX);
                if let Some(loaded) = cache.read_straight(key) {
                    self.store_launcher_straight_icon(
                        app_id,
                        loaded.width,
                        loaded.height,
                        loaded.pixels,
                    );
                    return true;
                }
            }
            return false;
        }
        if icon_path.is_some() || launch_path.is_some() {
            let key = IconCacheKey::for_launcher_shortcut(
                app_id,
                icon_path,
                launch_path,
                LAUNCHER_ICON_TARGET_PX,
            );
            if let Some(loaded) = cache.read_straight(key) {
                self.store_launcher_straight_icon(
                    app_id,
                    loaded.width,
                    loaded.height,
                    loaded.pixels,
                );
                return true;
            }
        }
        if let Some(ref aumid_str) = resolved_aumid {
            let key = IconCacheKey::for_launcher_uwp(aumid_str, LAUNCHER_ICON_TARGET_PX);
            if let Some(loaded) = cache.read_straight(key) {
                self.store_launcher_straight_icon(
                    app_id,
                    loaded.width,
                    loaded.height,
                    loaded.pixels,
                );
                return true;
            }
        }
        false
    }

    /// Decodes a `256x256` source icon on a background STA worker using Explorer's shortcut icon
    /// resolution (`icon_path` + `launch_path` fallback), normalizes it onto a uniform `128x128`
    /// continuous macOS squircle tile (`apply_squircle_tile_bleed`), persists it to the binary
    /// `DiskIconCache`, and caches its mip chain in RAM.
    pub fn extract_and_cache_launcher_icon_for_paths(
        &self,
        app_id: &str,
        icon_path: Option<&Path>,
        launch_path: Option<&Path>,
    ) -> Option<(u32, u32, Vec<u8>)> {
        if let Some(cached) = self.get_cached_launcher_icon(app_id) {
            return Some(cached);
        }
        let disk_cache = self.launcher_disk_cache();
        let disk_key = (icon_path.is_some() || launch_path.is_some()).then(|| {
            IconCacheKey::for_launcher_shortcut(
                app_id,
                icon_path,
                launch_path,
                LAUNCHER_ICON_TARGET_PX,
            )
        });
        if let (Some(cache), Some(key)) = (&disk_cache, disk_key)
            && let Some(loaded) = cache.read_straight(key)
        {
            return Some(self.insert_launcher_straight_icon(
                app_id,
                loaded.width,
                loaded.height,
                loaded.pixels,
            ));
        }
        let raw = extract_icon_for_shortcut(icon_path, launch_path, 256).ok()?;
        let icon = apply_squircle_tile_bleed(&raw, LAUNCHER_ICON_TARGET_PX);
        let straight = icon.to_straight_rgba();
        if let (Some(cache), Some(key)) = (disk_cache, disk_key) {
            let _ = cache.write_straight(
                key,
                &StraightIconRgba {
                    width: icon.width,
                    height: icon.height,
                    pixels: straight.clone(),
                },
            );
        }
        Some(self.insert_launcher_straight_icon(app_id, icon.width, icon.height, straight))
    }

    /// Decodes a `96x96` icon for an Apps Launcher tile from a single path and caches it.
    #[allow(dead_code)]
    pub fn extract_and_cache_launcher_icon(
        &self,
        app_id: &str,
        icon_path: &Path,
    ) -> Option<(u32, u32, Vec<u8>)> {
        self.extract_and_cache_launcher_icon_for_paths(app_id, Some(icon_path), None)
    }

    /// Decodes a high-DPI UWP/MSIX logo (`GetLogo(256)` + `normalize_icon_to_square` +
    /// `apply_squircle_tile_bleed`) strictly on an **MTA** worker thread, persists it to the
    /// binary `DiskIconCache`, converts premultiplied RGBA to straight-alpha RGBA, and stores its
    /// mip chain in `launcher_icons`.
    ///
    /// **NEVER** call on a dedicated STA thread (use `submit_mta` exclusively).
    pub fn cache_launcher_uwp_logo_on_mta(
        &self,
        app_id: &str,
        aumid: &str,
    ) -> Option<(u32, u32, Vec<u8>)> {
        if let Some(cached) = self.get_cached_launcher_icon(app_id) {
            return Some(cached);
        }
        let clean_aumid = aumid.trim();
        if clean_aumid.is_empty() {
            return None;
        }
        let disk_cache = self.launcher_disk_cache();
        let disk_key = IconCacheKey::for_launcher_uwp(clean_aumid, LAUNCHER_ICON_TARGET_PX);
        if let Some(ref cache) = disk_cache
            && let Some(loaded) = cache.read_straight(disk_key)
        {
            return Some(self.insert_launcher_straight_icon(
                app_id,
                loaded.width,
                loaded.height,
                loaded.pixels,
            ));
        }
        let (w, h, premul) =
            crate::os_services::extract_uwp_logo_on_mta(clean_aumid, LAUNCHER_ICON_TARGET_PX)?;
        let straight = IconRgba {
            width: w,
            height: h,
            pixels: premul,
        }
        .to_straight_rgba();
        if let Some(cache) = disk_cache {
            let _ = cache.write_straight(
                disk_key,
                &StraightIconRgba {
                    width: w,
                    height: h,
                    pixels: straight.clone(),
                },
            );
        }
        Some(self.insert_launcher_straight_icon(app_id, w, h, straight))
    }
}
