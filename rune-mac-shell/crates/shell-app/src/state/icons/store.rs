//! `UiIconStore` struct definition, constructors, invalidation, and fallback accessors.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::Pixels;
use shell_ui::{MipmapIconHandle, RgbaImage, TrayPixelCache};
use shell_win32::{AsyncDockIconLoader, DiskIconCache};

use super::lru::{
    APPS_LAUNCHER_ICON_CACHE_CAPACITY, LauncherIconLru, SPOTLIGHT_ICON_LRU_CAPACITY,
    SpotlightIconLru,
};

/// Backoff schedule between Dock icon re-extraction attempts after a failed resolve.
pub(super) const DOCK_ICON_RETRY_BACKOFF_MS: [u64; 5] = [1_500, 4_000, 10_000, 30_000, 60_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DockIconLoadState {
    Resolved,
    Pending,
    Failed,
}

pub(in crate::state) struct CachedDockIcon {
    pub(super) pixels: Pixels,
    pub(super) gpu_icon: MipmapIconHandle,
    pub(super) has_icon: bool,
    pub(super) load_state: DockIconLoadState,
    pub(super) style_hash: u64,
    pub(super) source_hash: u64,
}

pub(super) struct CachedSpecialIcon {
    pub(super) pixels: Pixels,
    pub(super) gpu_icon: MipmapIconHandle,
    pub(super) has_icon: bool,
    pub(super) load_state: DockIconLoadState,
    pub(super) next_retry: Option<Instant>,
    pub(super) failed_attempts: u32,
}

/// Owned RAII token marking an active interactive Apps Launcher hydration pass so low-priority
/// background pre-warming yields until foreground icon loading settles.
pub struct LauncherHydrationToken {
    active: Arc<AtomicUsize>,
}

impl Drop for LauncherHydrationToken {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Shared straight-alpha `rune::Pixels` texture cache with tiered icon resolution:
/// - Dock & Recycle Bin: `128x128` RGBA (64 KB/icon, plus lightweight straight fallback for Window Fan)
/// - MenuBar System Tray: `32x32` (<=150% DPI) or `48x48` (>150% DPI) with 64-bit hash dedup
/// - Spotlight Search: lazy `64x64` decode only for visible top-8 matches with 32-entry LRU
///   cleared when Spotlight closes.
/// - Apps Launcher: bounded 512-entry LRU `128x128` straight-alpha RGBA + mipmap cache backed by
///   persistent binary [`DiskIconCache`].
pub struct UiIconStore {
    async_loader: Mutex<Option<Arc<AsyncDockIconLoader>>>,
    launcher_disk_cache: Mutex<Option<DiskIconCache>>,
    active_launcher_hydrators: Arc<AtomicUsize>,
    pub(in crate::state) dock_pixels: Mutex<HashMap<String, CachedDockIcon>>,
    pub(super) dock_fallback_rgba: Mutex<HashMap<String, RgbaImage>>,
    /// `app_id -> (next_retry_at, failed_attempts)` for Dock slots whose icon could not be resolved
    /// yet (cold-starting apps, late `WM_SETICON`, slow AppsFolder registration), so a transient
    /// failure never pins a monogram placeholder for the lifetime of the slot.
    pub(super) dock_icon_retry: Mutex<HashMap<String, (Instant, u32)>>,
    pub(super) launcher_icons: Mutex<LauncherIconLru>,
    pub(super) tray_pixels: Mutex<TrayPixelCache>,
    pub(super) spotlight_lru: Mutex<SpotlightIconLru>,
    pub(super) recycle_empty: Mutex<Option<CachedSpecialIcon>>,
    pub(super) recycle_full: Mutex<Option<CachedSpecialIcon>>,
    pub(super) downloads_folder_icon: Mutex<Option<(String, CachedSpecialIcon)>>,
}

impl Default for UiIconStore {
    fn default() -> Self {
        Self {
            async_loader: Mutex::new(None),
            launcher_disk_cache: Mutex::new(None),
            active_launcher_hydrators: Arc::new(AtomicUsize::new(0)),
            dock_pixels: Mutex::new(HashMap::new()),
            dock_fallback_rgba: Mutex::new(HashMap::new()),
            dock_icon_retry: Mutex::new(HashMap::new()),
            launcher_icons: Mutex::new(LauncherIconLru::new(APPS_LAUNCHER_ICON_CACHE_CAPACITY)),
            tray_pixels: Mutex::new(TrayPixelCache::new()),
            spotlight_lru: Mutex::new(SpotlightIconLru::new(SPOTLIGHT_ICON_LRU_CAPACITY)),
            recycle_empty: Mutex::new(None),
            recycle_full: Mutex::new(None),
            downloads_folder_icon: Mutex::new(None),
        }
    }
}

impl UiIconStore {
    /// Creates a [`UiIconStore`] backed by a live two-tier [`AsyncDockIconLoader`] (binary disk
    /// cache + procedural Frame-0 placeholder + background STA COM hot-swap) so the UI thread
    /// performs zero synchronous `IShellItemImageFactory` / `SHGetFileInfoW` calls.
    pub fn with_async_loader(loader: Arc<AsyncDockIconLoader>) -> Self {
        let store = Self::default();
        let disk_cache = loader.disk_cache().clone();
        *store
            .async_loader
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(loader);
        *store
            .launcher_disk_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(disk_cache);
        store
    }

    /// Creates a [`UiIconStore`] wired with a dedicated [`DiskIconCache`] for Apps Launcher tile
    /// icons (without starting a Dock async worker thread; useful for tests).
    #[allow(dead_code)]
    pub fn with_launcher_disk_cache(cache: DiskIconCache) -> Self {
        Self::with_launcher_disk_cache_and_capacity(cache, APPS_LAUNCHER_ICON_CACHE_CAPACITY)
    }

    /// Creates a [`UiIconStore`] with a custom [`DiskIconCache`] and bounded Apps Launcher RAM
    /// LRU capacity (useful for testing eviction and capacity-capped pre-warming).
    #[allow(dead_code)]
    pub fn with_launcher_disk_cache_and_capacity(cache: DiskIconCache, capacity: usize) -> Self {
        let store = Self {
            launcher_icons: Mutex::new(LauncherIconLru::new(capacity)),
            ..Self::default()
        };
        *store
            .launcher_disk_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cache);
        store
    }

    /// Returns the maximum number of Apps Launcher icons retained simultaneously in RAM LRU.
    #[inline]
    pub fn launcher_icon_cache_capacity(&self) -> usize {
        self.launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .capacity()
    }

    /// Promotes cached Apps Launcher entries in priority order (`ids[0]` becomes freshest) so
    /// recents and initial pages resist eviction when later entries are warmed into RAM LRU.
    pub fn promote_launcher_icons_priority(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        self.launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .promote_priority_order(ids);
    }

    #[inline]
    pub(super) fn async_loader(&self) -> Option<Arc<AsyncDockIconLoader>> {
        self.async_loader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub(super) fn launcher_disk_cache(&self) -> Option<DiskIconCache> {
        self.launcher_disk_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns `true` when persistent binary [`DiskIconCache`] is configured for launcher icons.
    #[inline]
    pub fn has_launcher_disk_cache(&self) -> bool {
        self.launcher_disk_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Marks an interactive Apps Launcher hydration pass as active until the returned RAII token
    /// drops, allowing background startup pre-warming to yield cleanly to visible tiles.
    #[inline]
    pub fn enter_launcher_hydration(&self) -> LauncherHydrationToken {
        self.active_launcher_hydrators
            .fetch_add(1, Ordering::AcqRel);
        LauncherHydrationToken {
            active: Arc::clone(&self.active_launcher_hydrators),
        }
    }

    /// Returns `true` while any interactive Apps Launcher hydration pass is running.
    #[inline]
    pub fn has_active_launcher_hydration(&self) -> bool {
        self.active_launcher_hydrators.load(Ordering::Acquire) > 0
    }

    /// Registers a wake hook invoked whenever the STA background icon worker finishes an icon so
    /// Rune's `shell_dock_poll` immediately drains and presents the real icon texture.
    pub fn set_async_loader_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Some(loader) = self.async_loader() {
            loader.set_on_ready_wake(wake);
        }
    }

    /// Invalidates the cached Dock icon texture for `app_id` (case-insensitive) so the next
    /// `build_dock_items*` call reloads it immediately (e.g. after Change Icon / Reset Icon).
    pub fn invalidate_dock_icon(&self, app_id: &str) {
        let target = app_id.trim();
        if target.is_empty() {
            return;
        }
        let mut map = self.dock_pixels.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|k, _| !k.eq_ignore_ascii_case(target));
        let mut fb = self
            .dock_fallback_rgba
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        fb.retain(|k, _| !k.eq_ignore_ascii_case(target));
        if let Some(loader) = self.async_loader() {
            loader.clear_in_flight();
        }
    }

    /// Invalidates all cached Dock icon textures so toggling `icon_tiles` hot-reloads every slot.
    pub fn invalidate_all_dock_icons(&self) {
        self.dock_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.dock_fallback_rgba
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if let Some(loader) = self.async_loader() {
            loader.clear_in_flight();
        }
    }

    /// Returns `true` if `app_id` currently has a cached Dock slot marked as `Failed`.
    #[cfg(test)]
    pub(in crate::state) fn dock_slot_is_failed(&self, app_id: &str) -> bool {
        self.dock_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
            .is_some_and(|slot| slot.load_state == DockIconLoadState::Failed)
    }

    /// Returns `true` if `app_id` currently has a cached Dock slot marked as `Resolved`.
    #[cfg(test)]
    pub(in crate::state) fn dock_slot_is_resolved(&self, app_id: &str) -> bool {
        self.dock_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
            .is_some_and(|slot| slot.load_state == DockIconLoadState::Resolved)
    }

    /// Returns a cached straight-alpha [`RgbaImage`] for `app_id` with zero disk/GDI I/O so
    /// Window Fan frame-0 placeholder/fallback cards render crisply without blocking the UI thread.
    pub fn dock_fallback_rgba(&self, app_id: &str) -> Option<RgbaImage> {
        let fb = self
            .dock_fallback_rgba
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        fb.get(app_id).cloned().or_else(|| {
            fb.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(app_id))
                .map(|(_, v)| v.clone())
        })
    }
}
