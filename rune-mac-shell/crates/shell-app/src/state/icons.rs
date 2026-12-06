//! Tiered icon texture cache (`UiIconStore`), LRU caches, and UWP app catalog merging.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rune::Pixels;
use shell_ui::{
    BLANK_FRAME_HASH, DockItemState, DownloadsStackViewState, MipmapIconHandle, MipmapIconPayload,
    RecycleBinViewState, RgbaImage, SPOTLIGHT_MAX_VISIBLE_RESULTS, SpotlightResultItem,
    TrayIconViewItem, TrayPixelCache, TrayRuntimeKey, TraySlotCacheKey, UiLocale,
    build_straight_rgba_mip_payload, is_virtual_apps_launcher_id, load_straight_rgba,
    load_straight_rgba_synced,
};
use shell_win32::{
    AppCategory, AsyncDockIconLoader, DEFAULT_ICON_SIZE, DOCK_ICON_SIZE, DockAppEntry,
    DockIconLookup, DockIconReadyKind, IconOverrideStore, IconRgba, RecycleBinStatus,
    SPOTLIGHT_ICON_SIZE, SpotlightEntry, SpotlightItemKind, TrayIconEntry,
    apply_squircle_tile_bleed, build_apps_launcher_icon_bleed, extract_icon_for_app,
    extract_icon_for_shortcut, extract_icon_from_hwnd, extract_icon_from_path,
    extract_recycle_bin_icon, is_class_identity, load_custom_icon_from_path,
};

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

/// Maximum number of lazy `64x64` Spotlight result icon textures retained in the LRU cache.
pub const SPOTLIGHT_ICON_LRU_CAPACITY: usize = 32;

pub(super) struct SpotlightIconLru {
    pub(super) entries: HashMap<String, (Pixels, bool, u64)>,
    clock: u64,
    capacity: usize,
}

impl SpotlightIconLru {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            capacity: capacity.max(1),
        }
    }

    pub(super) fn get(&mut self, key: &str) -> Option<(Pixels, bool)> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        self.entries.get_mut(key).map(|(px, has, last_used)| {
            *last_used = tick;
            (px.clone(), *has)
        })
    }

    pub(super) fn insert(&mut self, key: String, pixels: Pixels, has_icon: bool) {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if self.entries.len() >= self.capacity
            && !self.entries.contains_key(&key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, last_used))| *last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(key, (pixels, has_icon, tick));
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
    }
}

/// Maximum number of cached straight-alpha `96x96` Apps Launcher tile icons held in memory.
/// Sized comfortably above typical Start Menu catalogs (150–350 shortcuts) so reopening Apps
/// Launcher hits cache with zero re-decoding while staying bounded via LRU eviction.
pub(super) const APPS_LAUNCHER_ICON_CACHE_CAPACITY: usize = 512;

pub(super) struct LauncherIconLru {
    entries: HashMap<String, LauncherIconEntry>,
    clock: u64,
    capacity: usize,
}

/// One cached Apps Launcher tile: straight-alpha `RGBA8` plus its prebuilt linear-premultiplied
/// mip chain (built once on the decoding worker so reopening never re-runs Lanczos on the UI thread).
struct LauncherIconEntry {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    mips: Option<Arc<MipmapIconPayload>>,
    last_used: u64,
}

impl LauncherIconLru {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            capacity: capacity.max(1),
        }
    }

    fn touch(&mut self, key: &str) -> Option<&LauncherIconEntry> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        let entry = self.entries.get_mut(key)?;
        entry.last_used = tick;
        Some(entry)
    }

    pub(super) fn get(&mut self, key: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.touch(key)
            .map(|entry| (entry.width, entry.height, entry.rgba.clone()))
    }

    pub(super) fn get_mips(&mut self, key: &str) -> Option<Arc<MipmapIconPayload>> {
        self.touch(key).and_then(|entry| entry.mips.clone())
    }

    pub(super) fn insert(
        &mut self,
        key: String,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        mips: Option<Arc<MipmapIconPayload>>,
    ) {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if self.entries.len() >= self.capacity
            && !self.entries.contains_key(&key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(
            key,
            LauncherIconEntry {
                width,
                height,
                rgba,
                mips,
                last_used: tick,
            },
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DockIconLoadState {
    Resolved,
    Pending,
    Failed,
}

pub(super) struct CachedDockIcon {
    pixels: Pixels,
    gpu_icon: MipmapIconHandle,
    has_icon: bool,
    load_state: DockIconLoadState,
    style_hash: u64,
    source_hash: u64,
}

struct CachedSpecialIcon {
    pixels: Pixels,
    gpu_icon: MipmapIconHandle,
    has_icon: bool,
    load_state: DockIconLoadState,
    next_retry: Option<Instant>,
    failed_attempts: u32,
}

/// Shared straight-alpha `rune::Pixels` texture cache with tiered icon resolution:
/// - Dock & Recycle Bin: `128x128` RGBA (64 KB/icon, plus lightweight straight fallback for Window Fan)
/// - MenuBar System Tray: `32x32` (<=150% DPI) or `48x48` (>150% DPI) with 64-bit hash dedup
/// - Spotlight Search: lazy `64x64` decode only for visible top-8 matches with 32-entry LRU
///   cleared when Spotlight closes.
/// - Apps Launcher: bounded 512-entry LRU `96x96` straight-alpha RGBA cache.
pub struct UiIconStore {
    async_loader: Mutex<Option<Arc<AsyncDockIconLoader>>>,
    pub(super) dock_pixels: Mutex<HashMap<String, CachedDockIcon>>,
    dock_fallback_rgba: Mutex<HashMap<String, RgbaImage>>,
    /// `app_id -> (next_retry_at, failed_attempts)` for Dock slots whose icon could not be resolved
    /// yet (cold-starting apps, late `WM_SETICON`, slow AppsFolder registration), so a transient
    /// failure never pins a monogram placeholder for the lifetime of the slot.
    dock_icon_retry: Mutex<HashMap<String, (Instant, u32)>>,
    launcher_icons: Mutex<LauncherIconLru>,
    tray_pixels: Mutex<TrayPixelCache>,
    spotlight_lru: Mutex<SpotlightIconLru>,
    recycle_empty: Mutex<Option<CachedSpecialIcon>>,
    recycle_full: Mutex<Option<CachedSpecialIcon>>,
    downloads_folder_icon: Mutex<Option<(String, CachedSpecialIcon)>>,
}

impl Default for UiIconStore {
    fn default() -> Self {
        Self {
            async_loader: Mutex::new(None),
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

fn dock_icon_style_hash(icon_tiles: bool, custom_override: Option<&Path>) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h ^= u64::from(icon_tiles);
    h = h.wrapping_mul(0x0100_0000_01b3);
    if let Some(p) = custom_override {
        h ^= 0xA5;
        h = h.wrapping_mul(0x0100_0000_01b3);
        for b in p.to_string_lossy().as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    if h == 0 { 1 } else { h }
}

fn dock_icon_source_hash(entry: &DockAppEntry) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let hash_path = |h: &mut u64, tag: u8, path_opt: Option<&Path>| {
        *h ^= u64::from(tag);
        *h = h.wrapping_mul(0x0100_0000_01b3);
        if let Some(p) = path_opt {
            for b in p.to_string_lossy().as_bytes() {
                *h ^= u64::from(b.to_ascii_lowercase());
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
    };
    hash_path(&mut h, 0x11, entry.launch_path.as_deref());
    hash_path(&mut h, 0x22, entry.exe_path.as_deref());
    h ^= u64::from(!entry.hwnds.is_empty());
    h = h.wrapping_mul(0x0100_0000_01b3);
    if entry.launch_path.is_none()
        && entry.exe_path.is_none()
        && let Some(&hwnd) = entry.hwnds.first()
    {
        for b in (hwnd as i64).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    if h == 0 { 1 } else { h }
}

/// Enriches a [`DockAppEntry`] purely for icon extraction by matching running windows
/// (`launch_path` absent or pointing only to a bare `.exe`) against AppsLauncher's indexed
/// `.lnk` / `.url` / UWP `256x256` icon catalog (using normalized AUMID first, then normalized
/// `exe_path`). Never mutates the caller's original entry used for window clicking/pinning.
pub(crate) fn enrich_dock_entry_from_catalog(
    entry: &DockAppEntry,
    catalog: &[SpotlightEntry],
) -> DockAppEntry {
    let has_shortcut_source = entry.launch_path.as_deref().is_some_and(|lp| {
        lp.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                e.eq_ignore_ascii_case("lnk")
                    || e.eq_ignore_ascii_case("url")
                    || e.eq_ignore_ascii_case("ico")
                    || e.eq_ignore_ascii_case("png")
            })
            || lp
                .to_string_lossy()
                .trim()
                .to_ascii_lowercase()
                .starts_with("shell:")
    });
    if has_shortcut_source || catalog.is_empty() {
        return entry.clone();
    }

    let entry_id_norm = entry.app_id.trim().to_ascii_lowercase();
    let entry_exe_norm = entry
        .exe_path
        .as_deref()
        .map(|p| p.to_string_lossy().replace('/', "\\").trim().to_ascii_lowercase());
    let entry_exe_stem = entry
        .exe_path
        .as_deref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !matches!(s.as_str(), "update" | "launcher" | "bootstrapper" | "host"));

    let mut matched: Option<&SpotlightEntry> = None;
    if !entry_id_norm.is_empty() && entry_id_norm.contains(['.', '!']) {
        matched = catalog.iter().find(|se| {
            se.aumid
                .as_deref()
                .is_some_and(|a| a.trim().to_ascii_lowercase() == entry_id_norm)
        });
    }
    if matched.is_none()
        && let Some(ref exe_norm) = entry_exe_norm
    {
        let matches_path = |p: &Path| {
            p.to_string_lossy()
                .replace('/', "\\")
                .trim()
                .eq_ignore_ascii_case(exe_norm)
        };
        matched = catalog.iter().find(|se| {
            se.icon_path.as_deref().is_some_and(matches_path)
                || se.launch_path.as_deref().is_some_and(matches_path)
        });
    }
    if matched.is_none()
        && let Some(ref stem) = entry_exe_stem
    {
        matched = catalog.iter().find(|se| {
            let icon_or_launch = se.icon_path.as_deref().or(se.launch_path.as_deref());
            icon_or_launch.is_some_and(|p| {
                let is_shortcut = p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("lnk")
                        || e.eq_ignore_ascii_case("url")
                        || e.eq_ignore_ascii_case("ico")
                });
                is_shortcut
                    && (se
                        .title
                        .trim()
                        .to_ascii_lowercase()
                        .replace(' ', "")
                        == *stem
                        || p.file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| s.to_ascii_lowercase().replace(' ', "") == *stem))
            })
        });
    }

    let Some(hit) = matched else {
        return entry.clone();
    };

    let mut enriched = entry.clone();
    if let Some(best_path) = hit.icon_path.as_ref().or(hit.launch_path.as_ref()) {
        enriched.launch_path = Some(best_path.clone());
    } else if let Some(ref aumid) = hit.aumid
        && !aumid.trim().is_empty()
    {
        enriched.launch_path = Some(PathBuf::from(format!(r"shell:AppsFolder\{}", aumid.trim())));
    }
    enriched
}

fn resolve_dock_entry_icon_rgba(
    entry: &DockAppEntry,
    icon_tiles: bool,
    custom_override: Option<&Path>,
) -> Option<IconRgba> {
    if let Some(custom_path) = custom_override
        && let Ok(custom_icon) = load_custom_icon_from_path(custom_path, DOCK_ICON_SIZE)
    {
        return Some(custom_icon);
    }
    if is_virtual_apps_launcher_id(&entry.app_id) {
        return Some(build_apps_launcher_icon_bleed(DOCK_ICON_SIZE));
    }
    let extract_px = if icon_tiles {
        DEFAULT_ICON_SIZE
    } else {
        DOCK_ICON_SIZE
    };
    let raw = extract_icon_for_app(entry, extract_px).ok()?;
    if icon_tiles {
        Some(apply_squircle_tile_bleed(&raw, DOCK_ICON_SIZE))
    } else {
        Some(raw)
    }
}

/// Backoff schedule between Dock icon re-extraction attempts after a failed resolve.
const DOCK_ICON_RETRY_BACKOFF_MS: [u64; 5] = [1_500, 4_000, 10_000, 30_000, 60_000];

fn dock_icon_retry_due(retry: &HashMap<String, (Instant, u32)>, app_id: &str, now: Instant) -> bool {
    retry.get(app_id).is_none_or(|(due, _)| now >= *due)
}

fn note_dock_icon_result(
    retry: &mut HashMap<String, (Instant, u32)>,
    entry: &DockAppEntry,
    resolved: bool,
    now: Instant,
) {
    if resolved {
        retry.remove(&entry.app_id);
        return;
    }
    let attempts = retry.get(&entry.app_id).map_or(0, |(_, n)| *n);
    if attempts == 0 {
        shell_win32::log_warn(format!(
            "dock icon unresolved title='{}' app_id='{}' exe={:?} launch={:?} hwnds={}",
            entry.title,
            entry.app_id,
            entry.exe_path,
            entry.launch_path,
            entry.hwnds.len()
        ));
    }
    let idx = (attempts as usize).min(DOCK_ICON_RETRY_BACKOFF_MS.len() - 1);
    let next = now + Duration::from_millis(DOCK_ICON_RETRY_BACKOFF_MS[idx]);
    retry.insert(entry.app_id.clone(), (next, attempts.saturating_add(1)));
}

fn note_async_dock_failure(
    retry: &mut HashMap<String, (Instant, u32)>,
    app_id: &str,
    now: Instant,
) {
    let attempts = retry.get(app_id).map_or(0, |(_, n)| *n);
    if attempts == 0 {
        shell_win32::log_warn(format!(
            "dock icon async resolution failed app_id='{app_id}'"
        ));
    }
    let idx = (attempts as usize).min(DOCK_ICON_RETRY_BACKOFF_MS.len() - 1);
    let next = now + Duration::from_millis(DOCK_ICON_RETRY_BACKOFF_MS[idx]);
    retry.insert(app_id.to_string(), (next, attempts.saturating_add(1)));
}

fn record_special_icon_failure(slot: &mut CachedSpecialIcon, label: &str, now: Instant) {
    if slot.load_state == DockIconLoadState::Resolved {
        return;
    }
    slot.load_state = DockIconLoadState::Failed;
    if slot.failed_attempts == 0 {
        shell_win32::log_warn(format!("{label} icon async resolution failed"));
    }
    let idx = (slot.failed_attempts as usize).min(DOCK_ICON_RETRY_BACKOFF_MS.len() - 1);
    slot.next_retry = Some(now + Duration::from_millis(DOCK_ICON_RETRY_BACKOFF_MS[idx]));
    slot.failed_attempts = slot.failed_attempts.saturating_add(1);
}

impl UiIconStore {
    /// Creates a [`UiIconStore`] backed by a live two-tier [`AsyncDockIconLoader`] (binary disk
    /// cache + procedural Frame-0 placeholder + background STA COM hot-swap) so the UI thread
    /// performs zero synchronous `IShellItemImageFactory` / `SHGetFileInfoW` calls.
    pub fn with_async_loader(loader: Arc<AsyncDockIconLoader>) -> Self {
        let store = Self::default();
        *store
            .async_loader
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(loader);
        store
    }

    #[inline]
    fn async_loader(&self) -> Option<Arc<AsyncDockIconLoader>> {
        self.async_loader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Registers a wake hook invoked whenever the STA background icon worker finishes an icon so
    /// Rune's `shell_dock_poll` immediately drains and presents the real icon texture.
    pub fn set_async_loader_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        if let Some(loader) = self.async_loader() {
            loader.set_on_ready_wake(wake);
        }
    }

    /// Drains all completed background icons from [`AsyncDockIconLoader`] and hot-swaps their
    /// shared `rune::Pixels` textures in place (`0` layout churn, `< 1 ms`). Returns `true` if any
    /// texture changed and Dock should redraw.
    #[allow(clippy::too_many_lines)]
    pub fn drain_async_dock_icons(&self) -> bool {
        let Some(loader) = self.async_loader() else {
            return false;
        };
        let ready = loader.drain_ready();
        if ready.is_empty() {
            return false;
        }
        let now = Instant::now();
        let mut updated = false;
        for item in ready {
            match item.kind {
                DockIconReadyKind::App { app_id, style_hash } => {
                    let mut map = self.dock_pixels.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(slot) = map.get_mut(&app_id)
                        && slot.style_hash == style_hash
                    {
                        match item.icon {
                            Some(straight) => {
                                if let Some(img) = RgbaImage::new(
                                    straight.width,
                                    straight.height,
                                    straight.pixels.clone(),
                                ) {
                                    self.dock_fallback_rgba
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner())
                                        .insert(app_id.clone(), img);
                                }
                                if load_straight_rgba_synced(
                                    &slot.pixels,
                                    &slot.gpu_icon,
                                    straight.width,
                                    straight.height,
                                    straight.pixels,
                                ) {
                                    slot.has_icon = true;
                                    slot.load_state = DockIconLoadState::Resolved;
                                    updated = true;
                                    let mut retry = self
                                        .dock_icon_retry
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    retry.remove(&app_id);
                                } else if slot.load_state != DockIconLoadState::Resolved {
                                    slot.load_state = DockIconLoadState::Failed;
                                    let mut retry = self
                                        .dock_icon_retry
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    note_async_dock_failure(&mut retry, &app_id, now);
                                }
                            }
                            None => {
                                if slot.load_state != DockIconLoadState::Resolved {
                                    slot.load_state = DockIconLoadState::Failed;
                                    let mut retry = self
                                        .dock_icon_retry
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    note_async_dock_failure(&mut retry, &app_id, now);
                                }
                            }
                        }
                    }
                }
                DockIconReadyKind::RecycleBin { is_empty } => {
                    let slot_lock = if is_empty {
                        &self.recycle_empty
                    } else {
                        &self.recycle_full
                    };
                    let mut guard = slot_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(slot) = guard.as_mut() {
                        match item.icon {
                            Some(straight) => {
                                if load_straight_rgba_synced(
                                    &slot.pixels,
                                    &slot.gpu_icon,
                                    straight.width,
                                    straight.height,
                                    straight.pixels,
                                ) {
                                    slot.has_icon = true;
                                    slot.load_state = DockIconLoadState::Resolved;
                                    slot.next_retry = None;
                                    slot.failed_attempts = 0;
                                    updated = true;
                                } else {
                                    record_special_icon_failure(
                                        slot,
                                        if is_empty {
                                            "recycle_bin(empty)"
                                        } else {
                                            "recycle_bin(full)"
                                        },
                                        now,
                                    );
                                }
                            }
                            None => {
                                record_special_icon_failure(
                                    slot,
                                    if is_empty {
                                        "recycle_bin(empty)"
                                    } else {
                                        "recycle_bin(full)"
                                    },
                                    now,
                                );
                            }
                        }
                    }
                }
                DockIconReadyKind::Folder { key } => {
                    let mut guard = self
                        .downloads_folder_icon
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some((cached_key, slot)) = guard.as_mut()
                        && cached_key == &key
                    {
                        match item.icon {
                            Some(straight) => {
                                if load_straight_rgba_synced(
                                    &slot.pixels,
                                    &slot.gpu_icon,
                                    straight.width,
                                    straight.height,
                                    straight.pixels,
                                ) {
                                    slot.has_icon = true;
                                    slot.load_state = DockIconLoadState::Resolved;
                                    slot.next_retry = None;
                                    slot.failed_attempts = 0;
                                    updated = true;
                                } else {
                                    record_special_icon_failure(
                                        slot,
                                        &format!("downloads_folder({key})"),
                                        now,
                                    );
                                }
                            }
                            None => {
                                record_special_icon_failure(
                                    slot,
                                    &format!("downloads_folder({key})"),
                                    now,
                                );
                            }
                        }
                    }
                }
            }
        }
        updated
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
    pub(super) fn dock_slot_is_failed(&self, app_id: &str) -> bool {
        self.dock_pixels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(app_id)
            .is_some_and(|slot| slot.load_state == DockIconLoadState::Failed)
    }

    /// Returns `true` if `app_id` currently has a cached Dock slot marked as `Resolved`.
    #[cfg(test)]
    pub(super) fn dock_slot_is_resolved(&self, app_id: &str) -> bool {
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

    /// Builds [`DockItemState`] entries with cached `128x128` straight-alpha RGBA icons,
    /// pruning closed unpinned applications so `dock_pixels` stays strictly bounded to active slots.
    #[allow(dead_code)]
    pub fn build_dock_items(&self, entries: &[DockAppEntry]) -> Vec<DockItemState> {
        self.build_dock_items_with_options(entries, false, None)
    }

    /// Builds [`DockItemState`] entries honoring `icon_tiles`, optional per-app [`IconOverrideStore`],
    /// and an optional AppsLauncher [`SpotlightEntry`] catalog slice so unpinned running windows match
    /// high-res `.lnk` / `.url` / UWP `256x256` icon sources ahead of `.exe` / `WM_GETICON`.
    pub fn build_dock_items_with_options(
        &self,
        entries: &[DockAppEntry],
        icon_tiles: bool,
        overrides: Option<&IconOverrideStore>,
    ) -> Vec<DockItemState> {
        self.build_dock_items_with_options_and_catalog(entries, icon_tiles, overrides, &[])
    }

    /// Catalog-aware variant of [`Self::build_dock_items_with_options`].
    #[allow(clippy::too_many_lines)]
    pub fn build_dock_items_with_options_and_catalog(
        &self,
        entries: &[DockAppEntry],
        icon_tiles: bool,
        overrides: Option<&IconOverrideStore>,
        catalog: &[SpotlightEntry],
    ) -> Vec<DockItemState> {
        let loader_opt = self.async_loader();
        let mut map = self.dock_pixels.lock().unwrap_or_else(|e| e.into_inner());
        let mut fb = self
            .dock_fallback_rgba
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut retry = self
            .dock_icon_retry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let items: Vec<DockItemState> = entries
            .iter()
            .map(|entry| {
                let enriched_entry;
                let effective_entry = if catalog.is_empty() {
                    entry
                } else {
                    enriched_entry = enrich_dock_entry_from_catalog(entry, catalog);
                    &enriched_entry
                };
                let custom_path = overrides.and_then(|s| s.get(&entry.app_id));
                let style_hash = dock_icon_style_hash(icon_tiles, custom_path);
                let source_hash = dock_icon_source_hash(effective_entry);
                let (pixels, gpu_icon, has_icon) = if let Some(ref loader) = loader_opt {
                    match map.get_mut(&entry.app_id) {
                        Some(slot) => {
                            let style_changed = slot.style_hash != style_hash;
                            let source_changed = slot.source_hash != source_hash;
                            let retry_failed = !style_changed
                                && slot.load_state == DockIconLoadState::Failed
                                && (source_changed
                                    || dock_icon_retry_due(&retry, &entry.app_id, now));
                            let re_enrich_pending = !style_changed
                                && slot.load_state == DockIconLoadState::Pending
                                && source_changed;
                            if style_changed || retry_failed || re_enrich_pending {
                                match loader.resolve_or_enqueue_app(
                                    effective_entry,
                                    DOCK_ICON_SIZE,
                                    icon_tiles,
                                    custom_path,
                                    style_hash,
                                ) {
                                    DockIconLookup::Hit(straight) => {
                                        if let Some(img) = RgbaImage::new(
                                            straight.width,
                                            straight.height,
                                            straight.pixels.clone(),
                                        ) {
                                            fb.insert(entry.app_id.clone(), img);
                                        }
                                        let ok = load_straight_rgba_synced(
                                            &slot.pixels,
                                            &slot.gpu_icon,
                                            straight.width,
                                            straight.height,
                                            straight.pixels,
                                        );
                                        slot.has_icon = ok;
                                        slot.load_state = if ok {
                                            DockIconLoadState::Resolved
                                        } else {
                                            DockIconLoadState::Failed
                                        };
                                        note_dock_icon_result(&mut retry, entry, ok, now);
                                    }
                                    DockIconLookup::Pending(placeholder) => {
                                        if style_changed {
                                            fb.remove(&entry.app_id);
                                        }
                                        if style_changed || !slot.has_icon {
                                            slot.has_icon = load_straight_rgba_synced(
                                                &slot.pixels,
                                                &slot.gpu_icon,
                                                placeholder.width,
                                                placeholder.height,
                                                placeholder.pixels,
                                            );
                                        }
                                        slot.load_state = DockIconLoadState::Pending;
                                    }
                                }
                                slot.style_hash = style_hash;
                                slot.source_hash = source_hash;
                            }
                            (slot.pixels.clone(), slot.gpu_icon.clone(), slot.has_icon)
                        }
                        None => {
                            let pixels = Pixels::new();
                            let gpu_icon = MipmapIconHandle::new();
                            let (has, load_state) = match loader.resolve_or_enqueue_app(
                                effective_entry,
                                DOCK_ICON_SIZE,
                                icon_tiles,
                                custom_path,
                                style_hash,
                            ) {
                                DockIconLookup::Hit(straight) => {
                                    if let Some(img) = RgbaImage::new(
                                        straight.width,
                                        straight.height,
                                        straight.pixels.clone(),
                                    ) {
                                        fb.insert(entry.app_id.clone(), img);
                                    }
                                    let ok = load_straight_rgba_synced(
                                        &pixels,
                                        &gpu_icon,
                                        straight.width,
                                        straight.height,
                                        straight.pixels,
                                    );
                                    note_dock_icon_result(&mut retry, entry, ok, now);
                                    (
                                        ok,
                                        if ok {
                                            DockIconLoadState::Resolved
                                        } else {
                                            DockIconLoadState::Failed
                                        },
                                    )
                                }
                                DockIconLookup::Pending(placeholder) => (
                                    load_straight_rgba_synced(
                                        &pixels,
                                        &gpu_icon,
                                        placeholder.width,
                                        placeholder.height,
                                        placeholder.pixels,
                                    ),
                                    DockIconLoadState::Pending,
                                ),
                            };
                            map.insert(
                                entry.app_id.clone(),
                                CachedDockIcon {
                                    pixels: pixels.clone(),
                                    gpu_icon: gpu_icon.clone(),
                                    has_icon: has,
                                    load_state,
                                    style_hash,
                                    source_hash,
                                },
                            );
                            (pixels, gpu_icon, has)
                        }
                    }
                } else {
                    match map.get_mut(&entry.app_id) {
                        Some(slot) => {
                            let style_changed = slot.style_hash != style_hash;
                            let retry_failed = !style_changed
                                && slot.load_state != DockIconLoadState::Resolved
                                && dock_icon_retry_due(&retry, &entry.app_id, now);
                            if style_changed || retry_failed {
                                let ok = if let Some(icon) = resolve_dock_entry_icon_rgba(
                                    effective_entry,
                                    icon_tiles,
                                    custom_path,
                                ) {
                                    let straight = icon.to_straight_rgba();
                                    if let Some(img) =
                                        RgbaImage::new(icon.width, icon.height, straight.clone())
                                    {
                                        fb.insert(entry.app_id.clone(), img);
                                    }
                                    load_straight_rgba_synced(
                                        &slot.pixels,
                                        &slot.gpu_icon,
                                        icon.width,
                                        icon.height,
                                        straight,
                                    )
                                } else {
                                    fb.remove(&entry.app_id);
                                    false
                                };
                                slot.has_icon = ok;
                                slot.load_state = if ok {
                                    DockIconLoadState::Resolved
                                } else {
                                    DockIconLoadState::Failed
                                };
                                slot.style_hash = style_hash;
                                slot.source_hash = source_hash;
                                note_dock_icon_result(&mut retry, entry, ok, now);
                            }
                            (slot.pixels.clone(), slot.gpu_icon.clone(), slot.has_icon)
                        }
                        None => {
                            let pixels = Pixels::new();
                            let gpu_icon = MipmapIconHandle::new();
                            let has = if let Some(icon) = resolve_dock_entry_icon_rgba(
                                effective_entry,
                                icon_tiles,
                                custom_path,
                            ) {
                                let straight = icon.to_straight_rgba();
                                if let Some(img) =
                                    RgbaImage::new(icon.width, icon.height, straight.clone())
                                {
                                    fb.insert(entry.app_id.clone(), img);
                                }
                                load_straight_rgba_synced(
                                    &pixels,
                                    &gpu_icon,
                                    icon.width,
                                    icon.height,
                                    straight,
                                )
                            } else {
                                false
                            };
                            map.insert(
                                entry.app_id.clone(),
                                CachedDockIcon {
                                    pixels: pixels.clone(),
                                    gpu_icon: gpu_icon.clone(),
                                    has_icon: has,
                                    load_state: if has {
                                        DockIconLoadState::Resolved
                                    } else {
                                        DockIconLoadState::Failed
                                    },
                                    style_hash,
                                    source_hash,
                                },
                            );
                            note_dock_icon_result(&mut retry, entry, has, now);
                            (pixels, gpu_icon, has)
                        }
                    }
                };

                let is_virtual_apps = is_virtual_apps_launcher_id(&entry.app_id);
                DockItemState {
                    app_id: entry.app_id.clone(),
                    title: entry.title.clone(),
                    is_pinned: entry.is_pinned,
                    is_running: if is_virtual_apps { false } else { entry.is_running },
                    is_background_tray_resident: false,
                    is_active: if is_virtual_apps { false } else { entry.is_active },
                    is_flashing: if is_virtual_apps { false } else { entry.is_flashing },
                    unread_count: if is_virtual_apps { 0 } else { entry.unread_count },
                    icon: pixels,
                    gpu_icon,
                    has_icon,
                }
            })
            .collect();

        if !map.is_empty() {
            map.retain(|k, _| entries.iter().any(|e| &e.app_id == k));
        }
        if !fb.is_empty() {
            fb.retain(|k, _| entries.iter().any(|e| &e.app_id == k));
        }
        if !retry.is_empty() {
            retry.retain(|k, _| entries.iter().any(|e| &e.app_id == k));
        }
        items
    }

    /// Builds a localized [`DownloadsStackViewState`] caching the native Windows Downloads folder icon.
    pub fn build_downloads_stack_view(
        &self,
        enabled: bool,
        folder_path: Option<&Path>,
        locale: UiLocale,
    ) -> DownloadsStackViewState {
        if !enabled {
            return DownloadsStackViewState {
                enabled: false,
                locale,
                ..DownloadsStackViewState::default()
            };
        }
        let path_str = folder_path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let loader_opt = self.async_loader();
        let now = Instant::now();
        let mut guard = self
            .downloads_folder_icon
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (pixels, gpu_icon, has_icon) = match guard.as_mut() {
            Some((cached_path, slot)) if cached_path == &path_str => {
                if let (Some(loader), Some(fp)) = (&loader_opt, folder_path)
                    && slot.load_state == DockIconLoadState::Failed
                    && slot.next_retry.is_none_or(|due| now >= due)
                {
                    match loader.resolve_or_enqueue_folder(
                        path_str.clone(),
                        fp,
                        DOCK_ICON_SIZE,
                    ) {
                        DockIconLookup::Hit(straight) => {
                            let ok = load_straight_rgba_synced(
                                &slot.pixels,
                                &slot.gpu_icon,
                                straight.width,
                                straight.height,
                                straight.pixels,
                            );
                            slot.has_icon = ok;
                            if ok {
                                slot.load_state = DockIconLoadState::Resolved;
                                slot.next_retry = None;
                                slot.failed_attempts = 0;
                            }
                        }
                        DockIconLookup::Pending(placeholder) => {
                            if !slot.has_icon {
                                slot.has_icon = load_straight_rgba_synced(
                                    &slot.pixels,
                                    &slot.gpu_icon,
                                    placeholder.width,
                                    placeholder.height,
                                    placeholder.pixels,
                                );
                            }
                            slot.load_state = DockIconLoadState::Pending;
                        }
                    }
                }
                (slot.pixels.clone(), slot.gpu_icon.clone(), slot.has_icon)
            }
            _ => {
                let pixels = Pixels::new();
                let gpu_icon = MipmapIconHandle::new();
                let (has, load_state) = if let Some(ref loader) = loader_opt {
                    if let Some(fp) = folder_path {
                        match loader.resolve_or_enqueue_folder(
                            path_str.clone(),
                            fp,
                            DOCK_ICON_SIZE,
                        ) {
                            DockIconLookup::Hit(straight) => {
                                let ok = load_straight_rgba_synced(
                                    &pixels,
                                    &gpu_icon,
                                    straight.width,
                                    straight.height,
                                    straight.pixels,
                                );
                                (
                                    ok,
                                    if ok {
                                        DockIconLoadState::Resolved
                                    } else {
                                        DockIconLoadState::Failed
                                    },
                                )
                            }
                            DockIconLookup::Pending(placeholder) => (
                                load_straight_rgba_synced(
                                    &pixels,
                                    &gpu_icon,
                                    placeholder.width,
                                    placeholder.height,
                                    placeholder.pixels,
                                ),
                                DockIconLoadState::Pending,
                            ),
                        }
                    } else {
                        (false, DockIconLoadState::Failed)
                    }
                } else {
                    let ok = folder_path
                        .filter(|p| p.exists())
                        .and_then(|p| extract_icon_from_path(p, DOCK_ICON_SIZE).ok())
                        .is_some_and(|icon| {
                            load_straight_rgba_synced(
                                &pixels,
                                &gpu_icon,
                                icon.width,
                                icon.height,
                                icon.to_straight_rgba(),
                            )
                        });
                    (
                        ok,
                        if ok {
                            DockIconLoadState::Resolved
                        } else {
                            DockIconLoadState::Failed
                        },
                    )
                };
                *guard = Some((
                    path_str.clone(),
                    CachedSpecialIcon {
                        pixels: pixels.clone(),
                        gpu_icon: gpu_icon.clone(),
                        has_icon: has,
                        load_state,
                        next_retry: None,
                        failed_attempts: 0,
                    },
                ));
                (pixels, gpu_icon, has)
            }
        };
        DownloadsStackViewState {
            enabled: true,
            label: String::new(),
            folder_path: path_str,
            icon: pixels,
            gpu_icon,
            has_icon,
            locale,
        }
    }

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

    /// Builds a localized [`RecycleBinViewState`] using the cached native 256px Windows 11 Recycle Bin icon.
    pub fn build_recycle_bin_view(
        &self,
        status: RecycleBinStatus,
        locale: UiLocale,
    ) -> RecycleBinViewState {
        let loader_opt = self.async_loader();
        let now = Instant::now();
        let slot = if status.is_empty {
            &self.recycle_empty
        } else {
            &self.recycle_full
        };
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let (pixels, gpu_icon, has_icon) = match guard.as_mut() {
            Some(cached) => {
                if let Some(ref loader) = loader_opt
                    && cached.load_state == DockIconLoadState::Failed
                    && cached.next_retry.is_none_or(|due| now >= due)
                {
                    match loader.resolve_or_enqueue_recycle_bin(status.is_empty, DOCK_ICON_SIZE) {
                        DockIconLookup::Hit(straight) => {
                            let ok = load_straight_rgba_synced(
                                &cached.pixels,
                                &cached.gpu_icon,
                                straight.width,
                                straight.height,
                                straight.pixels,
                            );
                            cached.has_icon = ok;
                            if ok {
                                cached.load_state = DockIconLoadState::Resolved;
                                cached.next_retry = None;
                                cached.failed_attempts = 0;
                            }
                        }
                        DockIconLookup::Pending(placeholder) => {
                            if !cached.has_icon {
                                cached.has_icon = load_straight_rgba_synced(
                                    &cached.pixels,
                                    &cached.gpu_icon,
                                    placeholder.width,
                                    placeholder.height,
                                    placeholder.pixels,
                                );
                            }
                            cached.load_state = DockIconLoadState::Pending;
                        }
                    }
                }
                (cached.pixels.clone(), cached.gpu_icon.clone(), cached.has_icon)
            }
            None => {
                let pixels = Pixels::new();
                let gpu_icon = MipmapIconHandle::new();
                let (has, load_state) = if let Some(ref loader) = loader_opt {
                    match loader.resolve_or_enqueue_recycle_bin(status.is_empty, DOCK_ICON_SIZE) {
                        DockIconLookup::Hit(straight) => {
                            let ok = load_straight_rgba_synced(
                                &pixels,
                                &gpu_icon,
                                straight.width,
                                straight.height,
                                straight.pixels,
                            );
                            (
                                ok,
                                if ok {
                                    DockIconLoadState::Resolved
                                } else {
                                    DockIconLoadState::Failed
                                },
                            )
                        }
                        DockIconLookup::Pending(placeholder) => (
                            load_straight_rgba_synced(
                                &pixels,
                                &gpu_icon,
                                placeholder.width,
                                placeholder.height,
                                placeholder.pixels,
                            ),
                            DockIconLoadState::Pending,
                        ),
                    }
                } else if let Some(icon) = extract_recycle_bin_icon(status.is_empty) {
                    let ok = load_straight_rgba_synced(
                        &pixels,
                        &gpu_icon,
                        icon.width,
                        icon.height,
                        icon.to_straight_rgba(),
                    );
                    (
                        ok,
                        if ok {
                            DockIconLoadState::Resolved
                        } else {
                            DockIconLoadState::Failed
                        },
                    )
                } else {
                    (false, DockIconLoadState::Failed)
                };
                *guard = Some(CachedSpecialIcon {
                    pixels: pixels.clone(),
                    gpu_icon: gpu_icon.clone(),
                    has_icon: has,
                    load_state,
                    next_retry: None,
                    failed_attempts: 0,
                });
                (pixels, gpu_icon, has)
            }
        };

        RecycleBinViewState {
            is_empty: status.is_empty,
            item_count: status.item_count,
            icon: pixels,
            gpu_icon,
            has_icon,
            locale,
        }
    }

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

/// Returns `true` when `path` is a virtual `shell:AppsFolder\<AUMID>` launch path.
pub fn is_virtual_uwp_launch_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    let trimmed = s.trim();
    trimmed
        .get(..17)
        .is_some_and(|p| p.eq_ignore_ascii_case("shell:appsfolder\\"))
}

/// Resolves a clean UWP/MSIX Application User Model ID from an explicit `aumid` field or a
/// virtual `shell:AppsFolder\<AUMID>` launch path.
pub fn resolve_uwp_aumid(aumid: Option<&str>, launch_path: Option<&Path>) -> Option<String> {
    if let Some(raw) = aumid
        && let Some(clean) = crate::os_services::strip_aumid_prefix(raw)
    {
        return Some(clean.to_string());
    }
    if let Some(lp) = launch_path
        && is_virtual_uwp_launch_path(lp)
        && let Some(clean) = crate::os_services::strip_aumid_prefix(&lp.to_string_lossy())
    {
        return Some(clean.to_string());
    }
    None
}

/// Returns `true` when a `SpotlightEntry` should decode its icon strictly on the MTA WinRT
/// `GetLogo` pipeline rather than the STA `IShellItemImageFactory` `.lnk` pipeline.
pub fn should_load_uwp_logo_on_mta(
    aumid: Option<&str>,
    icon_path: Option<&Path>,
    launch_path: Option<&Path>,
) -> bool {
    if resolve_uwp_aumid(aumid, launch_path).is_none() {
        return false;
    }
    if icon_path.is_some() {
        return false;
    }
    launch_path.is_none_or(is_virtual_uwp_launch_path)
}

/// Strategy selected for launching an application from Spotlight, Apps Launcher, or Dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppLaunchPlan {
    /// Launch via STA `ShellExecuteExW` first (for real on-disk `.lnk`/`.exe`/`.url`/`.appref-ms`),
    /// optionally falling back to `IApplicationActivationManager::ActivateApplication`.
    ShellPathThenAumid {
        path: PathBuf,
        fallback_aumid: Option<String>,
    },
    /// Launch via `IApplicationActivationManager::ActivateApplication` first (for packaged UWP/MSIX
    /// or off-disk AUMID entries), falling back to an on-disk path or `shell:AppsFolder\<AUMID>`.
    AumidThenShellFolder {
        aumid: String,
        fallback_path: Option<PathBuf>,
    },
    /// Neither a launchable path nor a valid AUMID is present.
    Unlaunchable,
}

/// Pure launch planner prioritizing on-disk shell paths (`.lnk`/`.exe`/`.url`/`.appref-ms`) over
/// Win32 `PKEY_AppUserModel_ID` metadata while routing `shell:AppsFolder\` virtual UWP apps to
/// `IApplicationActivationManager` with Shell fallback.
pub fn decide_app_launch_plan(
    launch_path: Option<&Path>,
    aumid: Option<&str>,
    path_exists_on_disk: bool,
) -> AppLaunchPlan {
    let resolved_aumid = resolve_uwp_aumid(aumid, launch_path);
    let clean_path = launch_path.filter(|p| !p.to_string_lossy().trim().is_empty());

    if let Some(path) = clean_path {
        if is_virtual_uwp_launch_path(path) {
            return match resolved_aumid {
                Some(aumid) => AppLaunchPlan::AumidThenShellFolder {
                    aumid,
                    fallback_path: None,
                },
                None => AppLaunchPlan::ShellPathThenAumid {
                    path: path.to_path_buf(),
                    fallback_aumid: None,
                },
            };
        }
        if path_exists_on_disk {
            return AppLaunchPlan::ShellPathThenAumid {
                path: path.to_path_buf(),
                fallback_aumid: resolved_aumid,
            };
        }
        return match resolved_aumid {
            Some(aumid) => AppLaunchPlan::AumidThenShellFolder {
                aumid,
                fallback_path: Some(path.to_path_buf()),
            },
            None => AppLaunchPlan::ShellPathThenAumid {
                path: path.to_path_buf(),
                fallback_aumid: None,
            },
        };
    }

    match resolved_aumid {
        Some(aumid) => AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path: None,
        },
        None => AppLaunchPlan::Unlaunchable,
    }
}

fn open_shell_path_with_url_fallback(path: &Path) -> Result<(), String> {
    match shell_win32::launch_path_deelevated(path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let is_url = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("url"));
            if is_url
                && let Some(uri) = shell_win32::icons::parse_url_shortcut_fields(path).url
            {
                match shell_win32::open_settings_uri(&uri) {
                    Ok(()) => return Ok(()),
                    Err(uri_err) => {
                        return Err(format!("{err}; .url fallback '{uri}' failed: {uri_err}"));
                    }
                }
            }
            Err(err.to_string())
        }
    }
}

/// Launches an application asynchronously using [`decide_app_launch_plan`] with bidirectional
/// ShellExecute <-> `ActivateApplication` fallback and structured diagnostic logging.
pub fn launch_app_entry_async(
    source: &'static str,
    launch_path: Option<PathBuf>,
    aumid: Option<String>,
) {
    let path_exists = launch_path
        .as_deref()
        .is_some_and(|p| !is_virtual_uwp_launch_path(p) && p.exists());
    match decide_app_launch_plan(launch_path.as_deref(), aumid.as_deref(), path_exists) {
        AppLaunchPlan::ShellPathThenAumid {
            path,
            fallback_aumid,
        } => {
            let spawn_res = std::thread::Builder::new()
                .name("shell-app-launch".into())
                .spawn(move || {
                    if let Err(err) = open_shell_path_with_url_fallback(&path) {
                        let msg =
                            format!("{source} shell launch '{}' failed: {err}", path.display());
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                        if let Some(aumid) = fallback_aumid {
                            let aumid_log = aumid.clone();
                            crate::os_services::activate_application_async(
                                aumid,
                                Some(Box::new(move |res| {
                                    if let Err(act_err) = res {
                                        let fb_msg = format!(
                                            "{source} fallback activate_application('{aumid_log}') failed: {act_err}"
                                        );
                                        shell_win32::log_warn(&fb_msg);
                                        eprintln!("[shell-app] {fb_msg}");
                                    }
                                })),
                            );
                        }
                    }
                });
            if let Err(err) = spawn_res {
                let msg = format!("{source} spawn shell-app-launch failed: {err}");
                shell_win32::log_warn(&msg);
                eprintln!("[shell-app] {msg}");
            }
        }
        AppLaunchPlan::AumidThenShellFolder {
            aumid,
            fallback_path,
        } => {
            let aumid_log = aumid.clone();
            crate::os_services::activate_application_async(
                aumid.clone(),
                Some(Box::new(move |res| {
                    if let Err(err) = res {
                        let msg = format!(
                            "{source} activate_application('{aumid_log}') failed: {err}"
                        );
                        shell_win32::log_warn(&msg);
                        eprintln!("[shell-app] {msg}");
                        let spawn_res = std::thread::Builder::new()
                            .name("shell-app-launch-fallback".into())
                            .spawn(move || {
                                if let Some(ref fb_path) = fallback_path
                                    && !is_virtual_uwp_launch_path(fb_path)
                                    && fb_path.exists()
                                {
                                    match open_shell_path_with_url_fallback(fb_path) {
                                        Ok(()) => return,
                                        Err(fb_err) => {
                                            let fb_msg = format!(
                                                "{source} fallback shell launch '{}' failed: {fb_err}",
                                                fb_path.display()
                                            );
                                            shell_win32::log_warn(&fb_msg);
                                            eprintln!("[shell-app] {fb_msg}");
                                        }
                                    }
                                }
                                let shell_uri = format!(r"shell:AppsFolder\{aumid}");
                                if let Err(shell_err) = shell_win32::open_settings_uri(&shell_uri) {
                                    let uri_msg = format!(
                                        "{source} fallback ShellExecute('{shell_uri}') failed: {shell_err}"
                                    );
                                    shell_win32::log_warn(&uri_msg);
                                    eprintln!("[shell-app] {uri_msg}");
                                }
                            });
                        if let Err(spawn_err) = spawn_res {
                            let s_msg = format!(
                                "{source} spawn shell-app-launch-fallback failed: {spawn_err}"
                            );
                            shell_win32::log_warn(&s_msg);
                            eprintln!("[shell-app] {s_msg}");
                        }
                    }
                })),
            );
        }
        AppLaunchPlan::Unlaunchable => {
            let msg = format!("{source} launch skipped: empty launch_path and aumid");
            shell_win32::log_warn(&msg);
            eprintln!("[shell-app] {msg}");
        }
    }
}

fn infer_uwp_app_category(title: &str, subtitle: &str, aumid: Option<&str>) -> AppCategory {
    let hay = format!(
        "{} {} {}",
        title.to_ascii_lowercase(),
        subtitle.to_ascii_lowercase(),
        aumid.unwrap_or_default().to_ascii_lowercase()
    );
    if hay.contains("terminal")
        || hay.contains("powershell")
        || hay.contains("visual studio")
        || hay.contains("vscode")
        || hay.contains("dev home")
        || hay.contains("wsl")
        || hay.contains("windbg")
    {
        AppCategory::Developer
    } else if hay.contains("xbox")
        || hay.contains("solitaire")
        || hay.contains("minecraft")
        || hay.contains("game")
    {
        AppCategory::Games
    } else if hay.contains("photo")
        || hay.contains("照片")
        || hay.contains("music")
        || hay.contains("video")
        || hay.contains("media")
        || hay.contains("camera")
        || hay.contains("相机")
        || hay.contains("clipchamp")
        || hay.contains("spotify")
        || hay.contains("movies")
    {
        AppCategory::Media
    } else if hay.contains("whatsapp")
        || hay.contains("telegram")
        || hay.contains("teams")
        || hay.contains("mail")
        || hay.contains("邮件")
        || hay.contains("outlook")
        || hay.contains("skype")
        || hay.contains("phone link")
    {
        AppCategory::Social
    } else if hay.contains("settings")
        || hay.contains("设置")
        || hay.contains("store")
        || hay.contains("商店")
        || hay.contains("security")
        || hay.contains("defender")
        || hay.contains("feedback")
        || hay.contains("clock")
        || hay.contains("时钟")
        || hay.contains("calculator")
        || hay.contains("计算器")
    {
        AppCategory::System
    } else if hay.contains("word")
        || hay.contains("excel")
        || hay.contains("powerpoint")
        || hay.contains("onenote")
        || hay.contains("office")
        || hay.contains("notepad")
        || hay.contains("记事本")
        || hay.contains("to do")
        || hay.contains("sticky notes")
        || hay.contains("calendar")
        || hay.contains("日历")
    {
        AppCategory::Productivity
    } else {
        AppCategory::Utilities
    }
}

/// Merges 4-source Win32 shortcut entries (`SpotlightIndexer`) with WinRT `PackageManager`
/// UWP/MSIX entries via the 3-tier `os_services::deduplicate_app_catalog` pipeline
/// (AUMID -> normalized path/install_dir + args -> normalized display name), preserving Desktop
/// title/custom-icon priority and distinct `--app-id` shortcuts.
pub fn merge_shortcut_and_uwp_entries(
    shortcuts: Vec<SpotlightEntry>,
    uwp_apps: Vec<crate::os_services::AppLaunchEntry>,
    is_zh: bool,
) -> Vec<SpotlightEntry> {
    if uwp_apps.is_empty() {
        return shortcuts;
    }

    let mut orig_by_id: HashMap<String, SpotlightEntry> = HashMap::with_capacity(shortcuts.len());
    let mut candidates = Vec::with_capacity(shortcuts.len());
    for entry in shortcuts {
        let is_desktop_source = entry.launch_path.as_deref().is_some_and(|p| {
            p.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).is_some_and(|n| {
                n.eq_ignore_ascii_case("desktop")
            })
        });
        let target_exe = entry
            .launch_path
            .as_ref()
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            })
            .cloned();
        candidates.push(crate::os_services::CatalogCandidate {
            id: entry.id.clone(),
            title: entry.title.clone(),
            subtitle: entry.subtitle.clone(),
            launch_path: entry.launch_path.clone(),
            target_exe,
            arguments: None,
            aumid: entry.aumid.clone(),
            icon_path: entry.icon_path.clone(),
            is_desktop_source,
        });
        orig_by_id.insert(entry.id.clone(), entry);
    }

    let default_subtitle = if is_zh { "应用程序" } else { "Application" };
    let merged = crate::os_services::deduplicate_app_catalog(candidates, uwp_apps);
    merged
        .into_iter()
        .map(|item| {
            let orig = orig_by_id.remove(&item.id);
            let category = orig
                .as_ref()
                .map(|o| o.category)
                .unwrap_or_else(|| infer_uwp_app_category(&item.title, &item.subtitle, item.aumid.as_deref()));
            let subtitle = if !item.subtitle.trim().is_empty() {
                item.subtitle
            } else if let Some(ref o) = orig
                && !o.subtitle.trim().is_empty()
            {
                o.subtitle.clone()
            } else {
                default_subtitle.to_string()
            };
            let launch_path = item.launch_path.or_else(|| {
                item.aumid
                    .as_ref()
                    .map(|a| PathBuf::from(format!(r"shell:AppsFolder\{a}")))
            });
            SpotlightEntry {
                id: item.id,
                title: item.title,
                subtitle,
                kind: SpotlightItemKind::Application,
                category,
                launch_path,
                hwnd: orig.as_ref().and_then(|o| o.hwnd),
                command_id: orig.as_ref().and_then(|o| o.command_id.clone()),
                icon_path: item.icon_path,
                aumid: item.aumid,
            }
        })
        .collect()
}

