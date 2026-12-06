//! Spotlight search icon lazy LRU caching and STA/MTA miss decoding.

use rune::Pixels;
use shell_ui::{SPOTLIGHT_MAX_VISIBLE_RESULTS, SpotlightResultItem, load_straight_rgba};
use shell_win32::{
    IconRgba, SPOTLIGHT_ICON_SIZE, SpotlightEntry, extract_icon_for_shortcut,
    extract_icon_from_hwnd,
};

use super::launch_planner::resolve_uwp_aumid;
use super::store::UiIconStore;

fn spotlight_entry_icon_key(entry: &SpotlightEntry) -> Option<String> {
    entry
        .icon_path
        .as_ref()
        .or(entry.launch_path.as_ref())
        .map(|p| p.to_string_lossy().to_lowercase())
        .or_else(|| {
            entry
                .aumid
                .as_ref()
                .map(|a| format!("aumid:{}", a.trim().to_ascii_lowercase()))
        })
        .or_else(|| entry.hwnd.map(|h| format!("hwnd:{h:#x}")))
}

impl UiIconStore {
    /// Returns cached-only `64x64` icons for the visible top-8 [`SpotlightEntry`] rows so the UI
    /// thread never performs synchronous disk/GDI/HWND icon extraction; returns any cache misses
    /// `(cache_key, entry)` for asynchronous MTA background decoding.
    pub fn build_spotlight_items_cached_only(
        &self,
        entries: &[SpotlightEntry],
    ) -> (Vec<SpotlightResultItem>, Vec<(String, SpotlightEntry)>) {
        let mut lru = self
            .spotlight_lru
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let mut misses = Vec::new();
        let items = entries
            .iter()
            .take(SPOTLIGHT_MAX_VISIBLE_RESULTS)
            .map(|entry| {
                let key = spotlight_entry_icon_key(entry);
                let (pixels, has_icon) = if let Some(cache_key) = key {
                    if let Some((px, has)) = lru.get(&cache_key) {
                        (px, has)
                    } else {
                        misses.push((cache_key, entry.clone()));
                        (Pixels::new(), false)
                    }
                } else {
                    (Pixels::new(), false)
                };

                SpotlightResultItem {
                    id: entry.id.clone(),
                    title: entry.title.clone(),
                    subtitle: entry.subtitle.clone(),
                    icon: pixels,
                    has_icon,
                }
            })
            .collect();

        (items, misses)
    }

    /// Decodes a batch of cache-missed Spotlight icons (`64x64`) on a background MTA worker
    /// thread and inserts them into the bounded 32-entry LRU cache. Returns `true` if any icon
    /// succeeded.
    pub fn extract_spotlight_miss_icons(&self, misses: &[(String, SpotlightEntry)]) -> bool {
        let mut any_extracted = false;
        for (cache_key, entry) in misses {
            let already_cached = {
                let mut lru = self
                    .spotlight_lru
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                lru.get(cache_key).is_some()
            };
            if already_cached {
                any_extracted = true;
                continue;
            }

            let icon = extract_icon_for_shortcut(
                entry.icon_path.as_deref(),
                entry.launch_path.as_deref(),
                SPOTLIGHT_ICON_SIZE,
            )
            .ok()
            .or_else(|| entry.hwnd.and_then(|h| extract_icon_from_hwnd(h).ok()));

            let pixels = Pixels::new();
            let has = if let Some(ic) = icon {
                load_straight_rgba(&pixels, ic.width, ic.height, ic.to_straight_rgba())
            } else {
                false
            };

            let mut lru = self
                .spotlight_lru
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            lru.insert(cache_key.clone(), pixels, has);
            if has {
                any_extracted = true;
            }
        }
        any_extracted
    }

    /// Lazily decodes `64x64` icons for only the visible top-8 [`SpotlightEntry`] rows using a
    /// bounded 32-entry LRU cache. Never called during background Start Menu `.lnk` indexing.
    #[allow(dead_code)]
    pub fn build_spotlight_items(&self, entries: &[SpotlightEntry]) -> Vec<SpotlightResultItem> {
        let (items, misses) = self.build_spotlight_items_cached_only(entries);
        if misses.is_empty() {
            return items;
        }
        if self.extract_spotlight_miss_icons(&misses) {
            self.build_spotlight_items_cached_only(entries).0
        } else {
            items
        }
    }

    /// Decodes a batch of UWP/MSIX Spotlight icon misses (`64x64`) strictly on an **MTA** worker
    /// thread via WinRT `AppDisplayInfo::GetLogo`, inserting straight-alpha textures into the
    /// bounded 32-entry LRU cache. Returns `true` if any icon succeeded.
    pub fn extract_spotlight_uwp_miss_icons_on_mta(
        &self,
        misses: &[(String, SpotlightEntry)],
    ) -> bool {
        let mut any_extracted = false;
        for (cache_key, entry) in misses {
            let already_cached = {
                let mut lru = self
                    .spotlight_lru
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                lru.get(cache_key).is_some()
            };
            if already_cached {
                any_extracted = true;
                continue;
            }
            let Some(aumid) = resolve_uwp_aumid(entry.aumid.as_deref(), entry.launch_path.as_deref())
            else {
                continue;
            };
            let pixels = Pixels::new();
            let has = if let Some((w, h, premul)) =
                crate::os_services::extract_uwp_logo_on_mta(&aumid, SPOTLIGHT_ICON_SIZE)
            {
                let straight = IconRgba {
                    width: w,
                    height: h,
                    pixels: premul,
                }
                .to_straight_rgba();
                load_straight_rgba(&pixels, w, h, straight)
            } else {
                false
            };
            let mut lru = self
                .spotlight_lru
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            lru.insert(cache_key.clone(), pixels, has);
            if has {
                any_extracted = true;
            }
        }
        any_extracted
    }

    /// Releases all temporary `64x64` Spotlight search result textures when Spotlight closes.
    pub fn clear_spotlight_icons(&self) {
        self.spotlight_lru
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}
