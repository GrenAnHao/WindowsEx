//! Multi-tier straight-alpha `48×48` RGBA icon extraction and cache (`appLogoOverride` ->
//! WinRT `AppDisplayInfo::GetLogo` -> `shell:AppsFolder\<AUMID>` / `.exe`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use shell_win32::{extract_icon_from_path, load_custom_icon_from_path};

use super::super::app_discovery::extract_app_display_logo_straight_rgba_on_mta;
use super::types::NOTIFICATION_ICON_PX;

type CachedNotificationIcon = Option<(u32, u32, Vec<u8>)>;
type NotificationIconCacheMap = HashMap<String, CachedNotificationIcon>;

static ICON_CACHE: OnceLock<Mutex<NotificationIconCacheMap>> = OnceLock::new();

fn icon_cache() -> &'static Mutex<NotificationIconCacheMap> {
    ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_lookup_icon(key: &str) -> Option<Option<(u32, u32, Vec<u8>)>> {
    icon_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .cloned()
}

fn cache_store_icon(key: String, val: Option<(u32, u32, Vec<u8>)>) {
    let mut map = icon_cache().lock().unwrap_or_else(|e| e.into_inner());
    if map.len() >= 128 && !map.contains_key(&key) {
        map.clear();
    }
    map.insert(key, val);
}

fn load_image_file_straight_rgba(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let p = Path::new(path);
    if !p.is_file() {
        return None;
    }
    let icon = load_custom_icon_from_path(p, NOTIFICATION_ICON_PX)
        .or_else(|_| extract_icon_from_path(p, NOTIFICATION_ICON_PX))
        .ok()?;
    let straight = icon.to_straight_rgba();
    Some((icon.width, icon.height, straight))
}

fn extract_shell_aumid_icon_straight_rgba(aumid: &str) -> Option<(u32, u32, Vec<u8>)> {
    let clean = aumid.trim();
    if clean.is_empty() {
        return None;
    }
    // 1. Direct filesystem `.exe` path (if primary_id is a path)
    if (clean.contains('\\') || clean.contains('/'))
        && Path::new(clean).is_file()
        && let Ok(icon) = extract_icon_from_path(Path::new(clean), NOTIFICATION_ICON_PX)
    {
        let straight = icon.to_straight_rgba();
        return Some((icon.width, icon.height, straight));
    }
    // 2. Shell `shell:AppsFolder\<AUMID>` extraction (works for UWP, MSIX, and Electron/Win32 AUMIDs)
    let virtual_path = PathBuf::from(format!(r"shell:AppsFolder\{clean}"));
    if let Ok(icon) = extract_icon_from_path(&virtual_path, NOTIFICATION_ICON_PX) {
        let straight = icon.to_straight_rgba();
        return Some((icon.width, icon.height, straight));
    }
    None
}

pub(super) fn resolve_notification_icon_on_mta(
    icon_key: &str,
    logo_override_path: Option<&str>,
    winrt_display_info: Option<&windows::ApplicationModel::AppDisplayInfo>,
    app_id: &str,
    parent_id: Option<&str>,
) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(cached) = cache_lookup_icon(icon_key) {
        return cached;
    }

    let resolved = logo_override_path
        .and_then(load_image_file_straight_rgba)
        .or_else(|| {
            winrt_display_info
                .and_then(|d| extract_app_display_logo_straight_rgba_on_mta(d, NOTIFICATION_ICON_PX))
        })
        .or_else(|| extract_shell_aumid_icon_straight_rgba(app_id))
        .or_else(|| parent_id.and_then(extract_shell_aumid_icon_straight_rgba));

    // Only cache positive hits (or negative hits after full probe) so newly unpacked icons can appear.
    cache_store_icon(icon_key.to_string(), resolved.clone());
    resolved
}
