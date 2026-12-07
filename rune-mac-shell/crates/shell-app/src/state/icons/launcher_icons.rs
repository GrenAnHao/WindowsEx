//! Apps Launcher tile icon decoding, mipmap caching, and UWP logo caching.

use std::path::Path;
use std::sync::Arc;

use shell_ui::{MipmapIconPayload, build_straight_rgba_mip_payload};
use shell_win32::{IconRgba, apply_squircle_tile_bleed, extract_icon_for_shortcut};

use super::store::UiIconStore;

impl UiIconStore {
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

    /// Decodes a `256x256` source icon on a background STA worker using Explorer's shortcut icon
    /// resolution (`icon_path` + `launch_path` fallback), normalizes it onto a uniform `128x128`
    /// continuous macOS squircle tile (`apply_squircle_tile`, stripping oversized transparent
    /// margins from legacy icons and framing sharp/irregular icons identically), and caches it.
    pub fn extract_and_cache_launcher_icon_for_paths(
        &self,
        app_id: &str,
        icon_path: Option<&Path>,
        launch_path: Option<&Path>,
    ) -> Option<(u32, u32, Vec<u8>)> {
        if let Some(cached) = self.get_cached_launcher_icon(app_id) {
            return Some(cached);
        }
        let raw = extract_icon_for_shortcut(icon_path, launch_path, 256).ok()?;
        let icon = apply_squircle_tile_bleed(&raw, 128);
        let straight = icon.to_straight_rgba();
        let entry = (icon.width, icon.height, straight);
        let mips = build_straight_rgba_mip_payload(entry.0, entry.1, entry.2.clone());
        let mut cache = self
            .launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.insert(app_id.to_string(), entry.0, entry.1, entry.2.clone(), mips);
        Some(entry)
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
    /// `apply_squircle_tile`) strictly on an **MTA** worker thread, converts premultiplied RGBA
    /// to straight-alpha RGBA, and stores it in `launcher_icons`.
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
        let (w, h, premul) = crate::os_services::extract_uwp_logo_on_mta(aumid, 128)?;
        let straight = IconRgba {
            width: w,
            height: h,
            pixels: premul,
        }
        .to_straight_rgba();
        let entry = (w, h, straight);
        let mips = build_straight_rgba_mip_payload(entry.0, entry.1, entry.2.clone());
        let mut cache = self
            .launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.insert(app_id.to_string(), entry.0, entry.1, entry.2.clone(), mips);
        Some(entry)
    }
}
