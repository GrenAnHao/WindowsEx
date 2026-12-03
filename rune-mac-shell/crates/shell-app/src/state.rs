//! Shared runtime state, icon texture cache (`UiIconStore`), persistent `ShellSettingsStore`,
//! and cross-window coordination for `shell-app`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use rune::{AppHandle, Pixels, Tx};
use shell_compositor::{DockDragCaptureHandle, InteractiveHitRegions};
use shell_ui::{
    AppsLauncherState, BLANK_FRAME_HASH, DOCK_BOTTOM_MARGIN_DIP, DOCK_PILL_HEIGHT_DIP,
    DockBoundsDip, DockItemState, DockLayoutConfig, DockState, DownloadsStackViewState,
    MENUBAR_INACTIVE_FOREGROUND_ALPHA, MenuBarState, MotionConfig, PopoverContent, PopoverState,
    RecycleBinViewState, RgbaImage, SPOTLIGHT_MAX_VISIBLE_RESULTS, SpotlightResultItem,
    SpotlightState, TrayIconViewItem, TrayPixelCache, TrayReorderCommit, TrayRuntimeKey,
    TraySlotCacheKey, TrayZone, UiLocale, compute_dock_pill_bounds_for_layout_with_metrics,
    is_virtual_apps_launcher_id, load_straight_rgba, next_dark_running_dots_for_luma,
    next_light_wallpaper_top_for_luma,
};
use shell_win32::tray::{TrayLayoutStore, sync_notify_icon_layout_async};
use shell_win32::{
    APPS_LAUNCHER_APP_ID, AboutPcInfo, ActionCenterToast, AppCategory, AppsRecentRecord,
    AppsRecentStore, AsyncDockIconLoader, BadgeSeenStore, DEFAULT_ICON_SIZE, DOCK_ICON_SIZE,
    DirChangeWatcher,
    DisplayDescriptor, DockAppEntry, DockClickInput, DockEdge, DockIconLookup, DockIconReadyKind,
    DockModifiers, DockSnapshot, DockWindowInfo, DragTarget, IconOverrideStore, IconRgba,
    MAX_DOCK_ICON_SIZE_DIP, MAX_DOCK_MAGNIFY_PERCENT, MAX_RECENT_APPS, MIN_DOCK_ICON_SIZE_DIP,
    MIN_DOCK_MAGNIFY_PERCENT, MediaStatus, MenuSessionAction, MenuSessionEvent, MenuSessionFsm,
    MenuSessionState, MenuSessionTrigger, MonitorMetrics, MonitorTopology, MonitorWindowMode,
    OtherAppWindows,
    PinStore, PinnedShortcut, RecentAppRecord, RecentAppStore, RecycleBinStatus,
    SPOTLIGHT_ICON_SIZE, ScreenRectPx, ShellSettings, ShellSettingsStore, SpotlightEntry,
    SpotlightIndexer, SpotlightItemKind, SystemStatus, TrayClickKind, TrayIconEntry, TrayProxyMode,
    TrayScreenRectMap, WifiStatus,
    WindowFlashEvent, apply_squircle_tile, are_desktop_icons_visible, build_apps_launcher_icon,
    capture_desktop_wallpaper_bgra, compute_bgra_mean_luma, compute_unread_badge_count,
    current_windows_filetime, decode_settings_json, extract_icon_for_app,
    extract_icon_for_shortcut, extract_icon_from_hwnd, extract_icon_from_path,
    extract_recycle_bin_icon, focus_specific_hwnd, format_macos_datetime_localized,
    forward_tray_click, get_about_pc_summary, get_foreground_info, initial_recycle_bin_status,
    is_class_identity, is_hwnd_app_hidden, is_manageable_foreground_window,
    load_custom_icon_from_path, open_settings_uri, query_action_center_toasts, query_recycle_bin,
    query_system_min_animate, query_system_reduce_motion, query_system_reduce_transparency,
    request_master_volume_with_mute_async, request_mute_async, resolve_downloads_folder,
    restore_or_reopen_hwnd, usable_desktop_rect as win32_usable_desktop_rect,
    usable_desktop_rect_for_monitor as win32_usable_desktop_rect_for_monitor,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsWindow};

use crate::layout::{
    ShellWindowLayout, dock_resting_reserve_px_for_pill_height, dock_scale_metrics_for_layout,
    menubar_height_px_for_scale,
};
use crate::multi_monitor::MultiMonitorSurfaceCounts;
use crate::watchdog::monotonic_now_ms;

pub use shell_win32::{
    DOCK_FISHEYE_HEADROOM_DIP, DockAutoHideInput, DockAutoHideMachine,
    is_cursor_at_bottom_wake_edge,
};

/// Global lock-free mirror of whether a Dock-anchored popover (context menu, Window Fan,
/// Downloads Stack) is currently open so `shell_dock_poll` immediately clamps upward Dock hit
/// headroom without taking any runtime lock.
static DOCK_POPOVER_OPEN_GLOBAL: AtomicBool = AtomicBool::new(false);

/// Returns `true` when any Dock-anchored popover is currently open in live mode.
#[allow(dead_code)]
#[inline]
pub fn is_dock_popover_open_global() -> bool {
    DOCK_POPOVER_OPEN_GLOBAL.load(Ordering::Acquire)
}

/// Computes the physical screen-space expanded interactive bounding box for keeping a peeked Dock
/// open using [`DockBoundsDip`] coordinates.
#[inline]
pub fn compute_expanded_dock_keep_open_rect_px(
    dock_window_origin_px: (i32, i32),
    monitor_bottom_px: i32,
    resting_pill_dip: DockBoundsDip,
    animated_x_span_dip: (f32, f32),
    scale: f32,
) -> ScreenRectPx {
    shell_win32::compute_expanded_dock_keep_open_rect_px(
        dock_window_origin_px,
        monitor_bottom_px,
        (
            resting_pill_dip.x,
            resting_pill_dip.y,
            resting_pill_dip.width,
            resting_pill_dip.height,
        ),
        animated_x_span_dip,
        scale,
    )
}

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

struct SpotlightIconLru {
    entries: HashMap<String, (Pixels, bool, u64)>,
    clock: u64,
    capacity: usize,
}

impl SpotlightIconLru {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            capacity: capacity.max(1),
        }
    }

    fn get(&mut self, key: &str) -> Option<(Pixels, bool)> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        self.entries.get_mut(key).map(|(px, has, last_used)| {
            *last_used = tick;
            (px.clone(), *has)
        })
    }

    fn insert(&mut self, key: String, pixels: Pixels, has_icon: bool) {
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

    fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
    }
}

/// Maximum number of cached straight-alpha `96x96` Apps Launcher tile icons held in memory.
/// Sized comfortably above typical Start Menu catalogs (150–350 shortcuts) so reopening Apps
/// Launcher hits cache with zero re-decoding while staying bounded via LRU eviction.
const APPS_LAUNCHER_ICON_CACHE_CAPACITY: usize = 512;

struct LauncherIconLru {
    entries: HashMap<String, (u32, u32, Vec<u8>, u64)>,
    clock: u64,
    capacity: usize,
}

impl LauncherIconLru {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            clock: 0,
            capacity: capacity.max(1),
        }
    }

    fn get(&mut self, key: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        self.entries.get_mut(key).map(|(w, h, rgba, last_used)| {
            *last_used = tick;
            (*w, *h, rgba.clone())
        })
    }

    fn insert(&mut self, key: String, width: u32, height: u32, rgba: Vec<u8>) {
        self.clock = self.clock.wrapping_add(1);
        let tick = self.clock;
        if self.entries.len() >= self.capacity
            && !self.entries.contains_key(&key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, _, last_used))| *last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(key, (width, height, rgba, tick));
    }
}

/// Shared straight-alpha `rune::Pixels` texture cache with tiered icon resolution:
/// - Dock & Recycle Bin: `128x128` RGBA (64 KB/icon, plus lightweight straight fallback for Window Fan)
/// - MenuBar System Tray: `32x32` (<=150% DPI) or `48x48` (>150% DPI) with 64-bit hash dedup
/// - Spotlight Search: lazy `64x64` decode only for visible top-8 matches with 32-entry LRU
///   cleared when Spotlight closes.
/// - Apps Launcher: bounded 512-entry LRU `96x96` straight-alpha RGBA cache.
pub struct UiIconStore {
    async_loader: Mutex<Option<Arc<AsyncDockIconLoader>>>,
    dock_pixels: Mutex<HashMap<String, (Pixels, bool, u64)>>,
    dock_fallback_rgba: Mutex<HashMap<String, RgbaImage>>,
    /// `app_id -> (next_retry_at, failed_attempts)` for Dock slots whose icon could not be resolved
    /// yet (cold-starting apps, late `WM_SETICON`, slow AppsFolder registration), so a transient
    /// failure never pins a monogram placeholder for the lifetime of the slot.
    dock_icon_retry: Mutex<HashMap<String, (Instant, u32)>>,
    launcher_icons: Mutex<LauncherIconLru>,
    tray_pixels: Mutex<TrayPixelCache>,
    spotlight_lru: Mutex<SpotlightIconLru>,
    recycle_empty: Mutex<Option<(Pixels, bool)>>,
    recycle_full: Mutex<Option<(Pixels, bool)>>,
    downloads_folder_icon: Mutex<Option<(String, Pixels, bool)>>,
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
        return Some(build_apps_launcher_icon(DOCK_ICON_SIZE));
    }
    let extract_px = if icon_tiles {
        DEFAULT_ICON_SIZE
    } else {
        DOCK_ICON_SIZE
    };
    let raw = extract_icon_for_app(entry, extract_px).ok()?;
    if icon_tiles {
        Some(apply_squircle_tile(&raw, DOCK_ICON_SIZE))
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
    pub fn drain_async_dock_icons(&self) -> bool {
        let Some(loader) = self.async_loader() else {
            return false;
        };
        let ready = loader.drain_ready();
        if ready.is_empty() {
            return false;
        }
        let mut updated = false;
        for item in ready {
            let Some(straight) = item.icon else {
                continue;
            };
            match item.kind {
                DockIconReadyKind::App { app_id, style_hash } => {
                    let mut map = self.dock_pixels.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some((px, has, cur_hash)) = map.get_mut(&app_id)
                        && *cur_hash == style_hash
                    {
                        if let Some(img) =
                            RgbaImage::new(straight.width, straight.height, straight.pixels.clone())
                        {
                            self.dock_fallback_rgba
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(app_id, img);
                        }
                        if load_straight_rgba(px, straight.width, straight.height, straight.pixels)
                        {
                            *has = true;
                            updated = true;
                        }
                    }
                }
                DockIconReadyKind::RecycleBin { is_empty } => {
                    let slot = if is_empty {
                        &self.recycle_empty
                    } else {
                        &self.recycle_full
                    };
                    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some((px, has)) = guard.as_mut()
                        && load_straight_rgba(px, straight.width, straight.height, straight.pixels)
                    {
                        *has = true;
                        updated = true;
                    }
                }
                DockIconReadyKind::Folder { key } => {
                    let mut guard = self
                        .downloads_folder_icon
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some((cached_key, px, has)) = guard.as_mut()
                        && cached_key == &key
                        && load_straight_rgba(px, straight.width, straight.height, straight.pixels)
                    {
                        *has = true;
                        updated = true;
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
        let icon = apply_squircle_tile(&raw, 128);
        let straight = icon.to_straight_rgba();
        let entry = (icon.width, icon.height, straight);
        let mut cache = self
            .launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.insert(app_id.to_string(), entry.0, entry.1, entry.2.clone());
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
        let mut cache = self
            .launcher_icons
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.insert(app_id.to_string(), entry.0, entry.1, entry.2.clone());
        Some(entry)
    }

    /// Builds [`DockItemState`] entries with cached `128x128` straight-alpha RGBA icons,
    /// pruning closed unpinned applications so `dock_pixels` stays strictly bounded to active slots.
    #[allow(dead_code)]
    pub fn build_dock_items(&self, entries: &[DockAppEntry]) -> Vec<DockItemState> {
        self.build_dock_items_with_options(entries, false, None)
    }

    /// Builds [`DockItemState`] entries honoring `icon_tiles` (`n = 4.0` offline squircle tile
    /// normalization) and optional per-app [`IconOverrideStore`] custom icon overrides (unmasked
    /// `fit_custom_icon` for images, icon extraction for executables).
    pub fn build_dock_items_with_options(
        &self,
        entries: &[DockAppEntry],
        icon_tiles: bool,
        overrides: Option<&IconOverrideStore>,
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
                let custom_path = overrides.and_then(|s| s.get(&entry.app_id));
                let style_hash = dock_icon_style_hash(icon_tiles, custom_path);
                let (pixels, has_icon) = if let Some(ref loader) = loader_opt {
                    match map.get_mut(&entry.app_id) {
                        Some((existing_px, prev_has, prev_hash)) => {
                            let style_changed = *prev_hash != style_hash;
                            let retry_failed = !style_changed
                                && !*prev_has
                                && dock_icon_retry_due(&retry, &entry.app_id, now);
                            if style_changed || retry_failed {
                                match loader.resolve_or_enqueue_app(
                                    entry,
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
                                        *prev_has = load_straight_rgba(
                                            existing_px,
                                            straight.width,
                                            straight.height,
                                            straight.pixels,
                                        );
                                        note_dock_icon_result(&mut retry, entry, *prev_has, now);
                                    }
                                    DockIconLookup::Pending(placeholder) => {
                                        fb.remove(&entry.app_id);
                                        *prev_has = load_straight_rgba(
                                            existing_px,
                                            placeholder.width,
                                            placeholder.height,
                                            placeholder.pixels,
                                        );
                                    }
                                }
                                *prev_hash = style_hash;
                            }
                            (existing_px.clone(), *prev_has)
                        }
                        None => {
                            let pixels = Pixels::new();
                            let has = match loader.resolve_or_enqueue_app(
                                entry,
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
                                    let ok = load_straight_rgba(
                                        &pixels,
                                        straight.width,
                                        straight.height,
                                        straight.pixels,
                                    );
                                    note_dock_icon_result(&mut retry, entry, ok, now);
                                    ok
                                }
                                DockIconLookup::Pending(placeholder) => load_straight_rgba(
                                    &pixels,
                                    placeholder.width,
                                    placeholder.height,
                                    placeholder.pixels,
                                ),
                            };
                            map.insert(entry.app_id.clone(), (pixels.clone(), has, style_hash));
                            (pixels, has)
                        }
                    }
                } else {
                    match map.get_mut(&entry.app_id) {
                        Some((existing_px, prev_has, prev_hash)) => {
                            let style_changed = *prev_hash != style_hash;
                            let retry_failed = !style_changed
                                && !*prev_has
                                && dock_icon_retry_due(&retry, &entry.app_id, now);
                            if style_changed || retry_failed {
                                *prev_has = if let Some(icon) =
                                    resolve_dock_entry_icon_rgba(entry, icon_tiles, custom_path)
                                {
                                    let straight = icon.to_straight_rgba();
                                    if let Some(img) =
                                        RgbaImage::new(icon.width, icon.height, straight.clone())
                                    {
                                        fb.insert(entry.app_id.clone(), img);
                                    }
                                    load_straight_rgba(
                                        existing_px,
                                        icon.width,
                                        icon.height,
                                        straight,
                                    )
                                } else {
                                    fb.remove(&entry.app_id);
                                    false
                                };
                                *prev_hash = style_hash;
                                note_dock_icon_result(&mut retry, entry, *prev_has, now);
                            }
                            (existing_px.clone(), *prev_has)
                        }
                        None => {
                            let pixels = Pixels::new();
                            let has = if let Some(icon) =
                                resolve_dock_entry_icon_rgba(entry, icon_tiles, custom_path)
                            {
                                let straight = icon.to_straight_rgba();
                                if let Some(img) =
                                    RgbaImage::new(icon.width, icon.height, straight.clone())
                                {
                                    fb.insert(entry.app_id.clone(), img);
                                }
                                load_straight_rgba(&pixels, icon.width, icon.height, straight)
                            } else {
                                false
                            };
                            map.insert(entry.app_id.clone(), (pixels.clone(), has, style_hash));
                            note_dock_icon_result(&mut retry, entry, has, now);
                            (pixels, has)
                        }
                    }
                };

                let is_virtual_apps = is_virtual_apps_launcher_id(&entry.app_id);
                DockItemState {
                    app_id: entry.app_id.clone(),
                    title: entry.title.clone(),
                    is_pinned: entry.is_pinned,
                    is_running: if is_virtual_apps { false } else { entry.is_running },
                    is_active: if is_virtual_apps { false } else { entry.is_active },
                    is_flashing: if is_virtual_apps { false } else { entry.is_flashing },
                    unread_count: if is_virtual_apps { 0 } else { entry.unread_count },
                    icon: pixels,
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
        let mut guard = self
            .downloads_folder_icon
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (pixels, has_icon) = match guard.as_ref() {
            Some((cached_path, px, has)) if cached_path == &path_str => (px.clone(), *has),
            _ => {
                let pixels = Pixels::new();
                let has = if let Some(ref loader) = loader_opt {
                    folder_path.is_some_and(|fp| {
                        let straight = match loader.resolve_or_enqueue_folder(
                            path_str.clone(),
                            fp,
                            DOCK_ICON_SIZE,
                        ) {
                            DockIconLookup::Hit(ic) | DockIconLookup::Pending(ic) => ic,
                        };
                        load_straight_rgba(&pixels, straight.width, straight.height, straight.pixels)
                    })
                } else {
                    folder_path
                        .filter(|p| p.exists())
                        .and_then(|p| extract_icon_from_path(p, DOCK_ICON_SIZE).ok())
                        .is_some_and(|icon| {
                            load_straight_rgba(
                                &pixels,
                                icon.width,
                                icon.height,
                                icon.to_straight_rgba(),
                            )
                        })
                };
                *guard = Some((path_str.clone(), pixels.clone(), has));
                (pixels, has)
            }
        };
        DownloadsStackViewState {
            enabled: true,
            label: String::new(),
            folder_path: path_str,
            icon: pixels,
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
        let slot = if status.is_empty {
            &self.recycle_empty
        } else {
            &self.recycle_full
        };
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        let (pixels, has_icon) = match guard.as_ref() {
            Some((px, has)) => (px.clone(), *has),
            None => {
                let pixels = Pixels::new();
                let has = if let Some(ref loader) = loader_opt {
                    let straight = match loader
                        .resolve_or_enqueue_recycle_bin(status.is_empty, DOCK_ICON_SIZE)
                    {
                        DockIconLookup::Hit(ic) | DockIconLookup::Pending(ic) => ic,
                    };
                    load_straight_rgba(&pixels, straight.width, straight.height, straight.pixels)
                } else if let Some(icon) = extract_recycle_bin_icon(status.is_empty) {
                    load_straight_rgba(&pixels, icon.width, icon.height, icon.to_straight_rgba())
                } else {
                    false
                };
                *guard = Some((pixels.clone(), has));
                (pixels, has)
            }
        };

        RecycleBinViewState {
            is_empty: status.is_empty,
            item_count: status.item_count,
            icon: pixels,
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

/// Callback hook invoked to ask `WindowTracker` to reload pins & refresh the Dock immediately.
pub type RefreshTrackerFn = Arc<dyn Fn(bool) + Send + Sync>;
type WorkAreaTopologySig = Vec<(isize, (i32, i32, i32, i32), u32, isize)>;

/// Zero-arg callback hook used to wake sleeping `0 FPS` Win32 surfaces or trigger immediate tray rescans.
pub type SurfaceWakeFn = Arc<dyn Fn() + Send + Sync>;
pub type TrayLocalLayoutSyncFn = Arc<dyn Fn(&[TrayIconEntry]) + Send + Sync>;
/// Lock-free callback notifying `TrayTracker` that the user clicked (left/double/right) a tray
/// icon so its `is_blinking` state clears immediately without holding locks across Win32 calls.
pub type TrayClickNotifyFn = Arc<dyn Fn(TrayRuntimeKey, &str) + Send + Sync>;

/// Visual & interaction fingerprint of one MenuBar tray slot used to gate multi-monitor redraws
/// (`0 fps` idle when unchanged; immediate all-`N` MenuBar wake on any revision/blink/blank/slot change).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayUiSlotSig {
    pub id: String,
    pub runtime_id: TrayRuntimeKey,
    pub is_promoted: bool,
    pub frame_revision: u64,
    pub frame_hash: u64,
    pub is_blank_frame: bool,
    pub is_blinking: bool,
    pub tooltip: String,
}

/// Computes the visual/interaction diff fingerprint for a MenuBar tray item slice.
pub fn build_tray_ui_sigs(items: &[TrayIconViewItem]) -> Vec<TrayUiSlotSig> {
    items
        .iter()
        .map(|item| TrayUiSlotSig {
            id: item.id.clone(),
            runtime_id: item.runtime_id,
            is_promoted: item.is_promoted,
            frame_revision: item.frame_revision,
            frame_hash: item.frame_hash,
            is_blank_frame: item.is_blank_frame,
            is_blinking: item.is_blinking,
            tooltip: item.tooltip.clone(),
        })
        .collect()
}

/// Callback synchronizing `DockCompositorState::set_auto_hidden` when Auto-Hide is toggled at runtime.
pub type DockAutoHideSyncFn = Arc<dyn Fn(bool) + Send + Sync>;

/// Returns the default persistent path `%APPDATA%\rune-mac-shell\motion_config.json`.
pub fn default_motion_config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(|appdata| PathBuf::from(appdata).join("rune-mac-shell").join("motion_config.json"))
}

/// Loads [`MotionConfig`] from `path` if it exists; when absent and `write_if_missing` is `true`,
/// creates parent directories and writes default JSON cleanly.
pub fn load_or_init_motion_config_at(
    path: Option<&Path>,
    write_if_missing: bool,
) -> (MotionConfig, Option<SystemTime>) {
    let Some(p) = path else {
        return (MotionConfig::default(), None);
    };
    match fs::read_to_string(p) {
        Ok(raw) => {
            let mtime = fs::metadata(p).ok().and_then(|m| m.modified().ok());
            match MotionConfig::load_from_json_str(&raw) {
                Ok(cfg) => (cfg, mtime),
                Err(err) => {
                    eprintln!(
                        "[shell-app] invalid motion_config.json ({}): {err}; using defaults",
                        p.display()
                    );
                    (MotionConfig::default(), mtime)
                }
            }
        }
        Err(_) => {
            let cfg = MotionConfig::default();
            if write_if_missing {
                let mtime = persist_motion_config_at(Some(p), &cfg);
                return (cfg, mtime);
            }
            (cfg, None)
        }
    }
}

/// Writes `cfg` to `path` cleanly and returns the resulting file mtime (if readable).
pub fn persist_motion_config_at(path: Option<&Path>, cfg: &MotionConfig) -> Option<SystemTime> {
    let p = path?;
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match cfg.to_json_string_pretty() {
        Ok(json) => {
            if let Err(err) = fs::write(p, json) {
                eprintln!("[shell-app] write motion_config.json failed ({}): {err}", p.display());
            }
        }
        Err(err) => eprintln!("[shell-app] serialize MotionConfig failed: {err}"),
    }
    fs::metadata(p).ok().and_then(|m| m.modified().ok())
}

/// Per-application debounce interval (`5.0 s`) for incoming `HSHELL_FLASH` attention bounces.
pub const FLASH_ATTENTION_DEBOUNCE_MS: u64 = 5_000;
/// Temporary auto-hide peek duration (`5500 ms`) when a background app flashes on an auto-hidden Dock.
#[allow(dead_code)]
pub const FLASH_ATTENTION_PEEK_MS: u64 = 5_500;

/// Computes mean BT.709 luminance `[0.0, 1.0]` over the bottom 15% strip of a top-down 32bpp
/// `BGRA` wallpaper buffer (`width x height`), matching the region directly behind the Dock.
pub fn compute_wallpaper_bottom_strip_luma(bgra: &[u8], width: u32, height: u32) -> Option<f32> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let total_bytes = row_bytes.checked_mul(height as usize)?;
    if bgra.len() < total_bytes {
        return None;
    }
    let strip_rows = ((height as f32 * 0.15).ceil() as usize).clamp(1, height as usize);
    let start_row = (height as usize).saturating_sub(strip_rows);
    let start_byte = start_row.checked_mul(row_bytes)?;
    Some(compute_bgra_mean_luma(&bgra[start_byte..total_bytes]))
}

/// Computes mean BT.709 luminance `[0.0, 1.0]` over the top 12% strip of a top-down 32bpp
/// `BGRA` wallpaper buffer (`width x height`), matching the region directly behind the MenuBar.
pub fn compute_wallpaper_top_strip_luma(bgra: &[u8], width: u32, height: u32) -> Option<f32> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let total_bytes = row_bytes.checked_mul(height as usize)?;
    if bgra.len() < total_bytes {
        return None;
    }
    let strip_rows = ((height as f32 * 0.12).ceil() as usize).clamp(1, height as usize);
    let end_byte = strip_rows.checked_mul(row_bytes)?;
    Some(compute_bgra_mean_luma(&bgra[..end_byte]))
}

/// Callback invoked when live Dock preference changes (`dock_icon_size_dip`, `dock_magnify_percent`,
/// `downloads_stack`, `show_recents`) require reconfiguring the Dock Win32 HWND / `HostBackdrop`.
pub type DockLayoutReconfigureFn = Arc<dyn Fn(ShellWindowLayout) + Send + Sync>;

/// Returns `true` when dropping files onto a Dock app icon should trigger a cold-launch bounce
/// (strictly when the target app is not yet running and `Reduce Motion` is disabled).
#[inline]
pub const fn should_trigger_drop_launch_bounce(is_running: bool, reduce_motion: bool) -> bool {
    !is_running && !reduce_motion
}

/// Slot resolved from a Dock-local DIP coordinate (`WM_LBUTTONDOWN` hold / `WM_DROPFILES` / OLE drop).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum DockSlotHit {
    App {
        index: usize,
        entry: DockAppEntry,
        anchor_x_dip: f32,
    },
    DownloadsStack {
        anchor_x_dip: f32,
    },
    RecycleBin {
        anchor_x_dip: f32,
    },
}

/// Synchronized live (non-leaving) Dock slot geometry snapshot mirrored from `DockState` so
/// synchronous hit-testing (such as COM `IDropTarget::DragOver` / `Drop`) obeys auto-shrink metrics
/// and skips departing `leaving == true` tombstones without shifting target indices.
#[derive(Debug, Clone)]
struct DockLiveHitSnapshot {
    resting_pill: DockBoundsDip,
    effective_icon_dip: f32,
    /// `(visual_slot_index, center_x_dip_in_window, app_id)` for live non-leaving app slots.
    live_apps: Vec<(usize, f32, String)>,
    /// Optional Downloads Stack `(visual_slot_index, center_x_dip_in_window)` when enabled.
    downloads_stack: Option<(usize, f32)>,
    /// `(visual_slot_index, center_x_dip_in_window)` for the trailing Recycle Bin slot.
    recycle_bin: (usize, f32),
}

fn write_dock_live_hit_snapshot(
    live_hit: &RwLock<Option<DockLiveHitSnapshot>>,
    pill_height_bits: &AtomicU32,
    state: &DockState,
) {
    let rest = state.current_resting_bounds();
    let pill_h = state.current_pill_height_dip();
    if pill_h.is_finite() && pill_h > 0.0 {
        pill_height_bits.store(pill_h.to_bits(), Ordering::Release);
    }
    let mut live_apps = Vec::with_capacity(state.items.len());
    for (idx, item) in state.items.iter().enumerate() {
        if !state.is_slot_leaving(idx) {
            live_apps.push((idx, state.slot_anchor_x_dip(idx), item.app_id.clone()));
        }
    }
    let downloads_stack = state
        .downloads_stack_slot_index()
        .map(|dl_idx| (dl_idx, state.slot_anchor_x_dip(dl_idx)));
    let trash_idx = state.recycle_bin_slot_index();
    let recycle_bin = (trash_idx, state.slot_anchor_x_dip(trash_idx));
    *live_hit.write().unwrap_or_else(|e| e.into_inner()) = Some(DockLiveHitSnapshot {
        resting_pill: rest,
        effective_icon_dip: state.effective_icon_dip(),
        live_apps,
        downloads_stack,
        recycle_bin,
    });
}

/// Tracks monotonic activation & minimization sequence numbers across `WindowTracker` snapshots
/// so Dock click branches B1 / C / `Alt+Click` pick the exact MRU windows deterministically.
#[derive(Debug, Default)]
pub struct DockWindowSeqTracker {
    seq: u64,
    active_seq: HashMap<isize, u64>,
    minimized_seq: HashMap<isize, u64>,
    last_minimized_state: HashMap<isize, bool>,
    last_fg_hwnd: isize,
    current_fg_app_id: Option<String>,
    prev_fg_app_id: Option<String>,
}

impl DockWindowSeqTracker {
    pub fn observe_snapshot(&mut self, snap: &DockSnapshot) {
        let mut live_hwnds = HashSet::new();
        let fg_hwnd = snap.foreground.hwnd;
        let mut fg_app_id: Option<String> = None;

        for app in &snap.apps {
            let app_owns_fg = fg_hwnd != 0
                && (app.hwnds.contains(&fg_hwnd) || app.windows.iter().any(|w| w.hwnd == fg_hwnd));
            if app_owns_fg {
                fg_app_id = Some(app.app_id.clone());
            }
            for w in &app.windows {
                live_hwnds.insert(w.hwnd);
                let prev_min = self
                    .last_minimized_state
                    .get_key_value(&w.hwnd)
                    .map(|(_, &v)| v)
                    .unwrap_or(false);
                if w.is_minimized && !prev_min {
                    self.seq = self.seq.saturating_add(1);
                    self.minimized_seq.insert(w.hwnd, self.seq);
                } else if !w.is_minimized && !self.active_seq.contains_key(&w.hwnd) {
                    self.seq = self.seq.saturating_add(1);
                    self.active_seq.insert(w.hwnd, self.seq);
                }
                self.last_minimized_state.insert(w.hwnd, w.is_minimized);
            }
        }

        if fg_hwnd != 0 && fg_hwnd != self.last_fg_hwnd {
            self.seq = self.seq.saturating_add(1);
            self.active_seq.insert(fg_hwnd, self.seq);
            self.last_fg_hwnd = fg_hwnd;
            if fg_app_id.is_some() && fg_app_id != self.current_fg_app_id {
                self.prev_fg_app_id = self.current_fg_app_id.take();
                self.current_fg_app_id = fg_app_id;
            }
        } else if fg_app_id.is_some() && self.current_fg_app_id.is_none() {
            self.current_fg_app_id = fg_app_id;
        }

        self.active_seq.retain(|h, _| live_hwnds.contains(h));
        self.minimized_seq.retain(|h, _| live_hwnds.contains(h));
        self.last_minimized_state
            .retain(|h, _| live_hwnds.contains(h));
    }

    pub fn active_seq_for(&self, hwnd: isize) -> u64 {
        self.active_seq
            .get_key_value(&hwnd)
            .map(|(_, &v)| v)
            .unwrap_or(0)
    }

    pub fn minimized_seq_for(&self, hwnd: isize) -> u64 {
        self.minimized_seq
            .get_key_value(&hwnd)
            .map(|(_, &v)| v)
            .unwrap_or(0)
    }
}

/// Post-release Core Audio poll suppression duration (`300ms`) so stale COM volume readbacks
/// never overwrite an interactive Control Center slider drag or keyboard/wheel step.
pub const VOLUME_USER_OVERRIDE_MS: u64 = 300;

/// Tracks optimistic user audio edits (`volume_percent`, `is_muted`) and a `300ms` suppression
/// deadline for stale polled COM audio updates.
#[derive(Debug, Default, Clone)]
pub struct VolumeOverrideTracker {
    pub optimistic_volume: Option<(u8, bool)>,
    pub volume_user_override_until: Option<Instant>,
}

impl VolumeOverrideTracker {
    pub fn record_user_override(&mut self, pct: u8, muted: bool, now: Instant) {
        self.optimistic_volume = Some((pct.min(100), muted));
        self.volume_user_override_until =
            Some(now + Duration::from_millis(VOLUME_USER_OVERRIDE_MS));
    }

    pub fn should_accept_polled(&mut self, active_drag: Option<DragTarget>, now: Instant) -> bool {
        if active_drag == Some(DragTarget::VolumeSlider) {
            return false;
        }
        if let Some(until) = self.volume_user_override_until {
            if now < until {
                return false;
            }
            self.volume_user_override_until = None;
            self.optimistic_volume = None;
        }
        true
    }
}

/// Seam-crossing grace duration (ms) keeping an open Window Fan alive while the pointer travels
/// vertically across the gap between the Dock icon and the Window Fan card.
pub const WINDOW_FAN_SEAM_GRACE_MS: u64 = 150;

/// Snapshot of a Dock slot currently under the pointer for Window Fan hover-dwell tracking.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFanHoveredSlot {
    pub monitor_hmonitor: isize,
    pub app_id: String,
    pub window_count: usize,
    pub anchor_x_dip: f32,
}

/// Pure tick input for [`WindowFanHoverMachine`].
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFanTickInput {
    pub now_ms: u64,
    pub dwell_ms: u64,
    pub hovered_slot: Option<WindowFanHoveredSlot>,
    pub cursor_in_fan_card: bool,
    pub suppressed_by_ui: bool,
}

/// Output action produced by [`WindowFanHoverMachine::tick`].
#[derive(Debug, Clone, PartialEq)]
pub enum WindowFanAction {
    None,
    Open {
        monitor_hmonitor: isize,
        app_id: String,
        anchor_x_dip: f32,
    },
    Close,
}

/// Deterministic hover-dwell & seam-crossing state machine for the multi-window Dock Window Fan:
/// - Triggers at most once per hover visit after `dwell_ms` (default `400 ms`) when `window_count >= 2`.
/// - Never triggers for single-window (`<= 1`) or non-running icons.
/// - Enforces `150 ms` seam-crossing grace between the Dock slot and the open Window Fan card.
/// - Immediately suppresses & closes on drag start, context menu open, Dock click, or `Escape`,
///   and never reopens until the pointer leaves that icon slot and re-enters.
#[derive(Debug, Default)]
pub struct WindowFanHoverMachine {
    hovered_key: Option<(isize, String)>,
    dwell_started_ms: Option<u64>,
    shown_for_visit: bool,
    suppressed_for_visit: bool,
    active_fan: Option<(isize, String)>,
    seam_left_ms: Option<u64>,
}

impl WindowFanHoverMachine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks the Window Fan as currently open for `(monitor_hmonitor, app_id)`.
    pub fn mark_opened(&mut self, monitor_hmonitor: isize, app_id: String) {
        self.active_fan = Some((monitor_hmonitor, app_id.clone()));
        self.hovered_key = Some((monitor_hmonitor, app_id));
        self.shown_for_visit = true;
        self.seam_left_ms = None;
    }

    /// Dismisses any active Window Fan and suppresses reopening for the remainder of the current
    /// hover visit until the pointer leaves the hovered slot and re-enters.
    pub fn dismiss_and_suppress_visit(&mut self) {
        self.active_fan = None;
        self.seam_left_ms = None;
        self.dwell_started_ms = None;
        self.suppressed_for_visit = true;
    }

    /// Returns `(monitor_hmonitor, app_id)` while a Window Fan is currently open.
    pub fn active_fan(&self) -> Option<(isize, &str)> {
        self.active_fan
            .as_ref()
            .map(|(hmon, id)| (*hmon, id.as_str()))
    }

    /// Advances the hover-dwell & seam-crossing state machine for `input`.
    pub fn tick(&mut self, input: WindowFanTickInput) -> WindowFanAction {
        let multi_hover = input
            .hovered_slot
            .as_ref()
            .filter(|slot| slot.window_count >= 2);
        let hovered_pair = multi_hover.map(|slot| (slot.monitor_hmonitor, slot.app_id.clone()));

        if input.suppressed_by_ui {
            let was_open = self.active_fan.is_some();
            self.active_fan = None;
            self.seam_left_ms = None;
            self.dwell_started_ms = None;
            if hovered_pair.is_some() {
                self.hovered_key = hovered_pair;
                self.suppressed_for_visit = true;
            } else {
                self.hovered_key = None;
                self.shown_for_visit = false;
                self.suppressed_for_visit = false;
            }
            return if was_open {
                WindowFanAction::Close
            } else {
                WindowFanAction::None
            };
        }

        if let Some(ref active) = self.active_fan {
            let on_active_slot = hovered_pair.as_ref() == Some(active);
            if input.cursor_in_fan_card || on_active_slot {
                self.seam_left_ms = None;
                return WindowFanAction::None;
            }

            // Switching directly onto a *different* multi-window Dock slot closes the old fan
            // immediately and starts dwelling on the newly hovered app.
            if let Some(slot) = multi_hover {
                let next_key = (slot.monitor_hmonitor, slot.app_id.clone());
                if next_key != *active {
                    self.active_fan = None;
                    self.seam_left_ms = None;
                    self.hovered_key = Some(next_key);
                    self.dwell_started_ms = Some(input.now_ms);
                    self.shown_for_visit = false;
                    self.suppressed_for_visit = false;
                    return WindowFanAction::Close;
                }
            }

            let left_at = *self.seam_left_ms.get_or_insert(input.now_ms);
            if input.now_ms.saturating_sub(left_at) >= WINDOW_FAN_SEAM_GRACE_MS {
                self.active_fan = None;
                self.seam_left_ms = None;
                if hovered_pair.is_none() {
                    self.hovered_key = None;
                    self.dwell_started_ms = None;
                    self.shown_for_visit = false;
                    self.suppressed_for_visit = false;
                }
                return WindowFanAction::Close;
            }
            return WindowFanAction::None;
        }

        // No active Window Fan: evaluate hover dwell on multi-window Dock icons.
        let Some(slot) = multi_hover else {
            self.hovered_key = None;
            self.dwell_started_ms = None;
            self.shown_for_visit = false;
            self.suppressed_for_visit = false;
            return WindowFanAction::None;
        };

        let key = (slot.monitor_hmonitor, slot.app_id.clone());
        if self.hovered_key.as_ref() != Some(&key) {
            self.hovered_key = Some(key);
            self.dwell_started_ms = Some(input.now_ms);
            self.shown_for_visit = false;
            self.suppressed_for_visit = false;
            return WindowFanAction::None;
        }

        if self.shown_for_visit || self.suppressed_for_visit {
            return WindowFanAction::None;
        }

        let started = *self.dwell_started_ms.get_or_insert(input.now_ms);
        if input.now_ms.saturating_sub(started) >= input.dwell_ms {
            self.shown_for_visit = true;
            self.active_fan = Some((slot.monitor_hmonitor, slot.app_id.clone()));
            self.seam_left_ms = None;
            return WindowFanAction::Open {
                monitor_hmonitor: slot.monitor_hmonitor,
                app_id: slot.app_id.clone(),
                anchor_x_dip: slot.anchor_x_dip,
            };
        }

        WindowFanAction::None
    }
}

/// Constructs the virtual pinned [`PinnedShortcut`] representing the Dock Apps Launcher (`rune:apps`).
pub fn make_apps_launcher_pin(locale: UiLocale) -> PinnedShortcut {
    PinnedShortcut {
        app_id: APPS_LAUNCHER_APP_ID.to_string(),
        title: locale.strings().dock_apps_label.to_string(),
        exe_path: None,
        launch_path: PathBuf::from(APPS_LAUNCHER_APP_ID),
        profile_directory: None,
    }
}

/// Synchronizes the virtual `rune:apps` pinned slot in `pin_store` with `show_apps_launcher`:
/// - When `true` and absent, inserts `rune:apps` at index `0` (preserving user-chosen index if
///   already present).
/// - When `false` and present, removes `rune:apps` from `pin_store`.
pub fn sync_apps_launcher_pin(
    pin_store: &mut PinStore,
    show_apps_launcher: bool,
    locale: UiLocale,
) -> bool {
    let existing_idx = pin_store
        .pins()
        .iter()
        .position(|p| is_virtual_apps_launcher_id(&p.app_id));
    if show_apps_launcher {
        if existing_idx.is_none() {
            let added = pin_store
                .pin_app(make_apps_launcher_pin(locale))
                .unwrap_or(false);
            if added {
                let last_idx = pin_store.pins().len().saturating_sub(1);
                if last_idx > 0 {
                    let _ = pin_store.move_pin(last_idx, 0);
                }
                return true;
            }
        }
        false
    } else if existing_idx.is_some() {
        pin_store.unpin_app(APPS_LAUNCHER_APP_ID).unwrap_or(false)
    } else {
        false
    }
}

/// Pure predicate determining whether window minimize/restore animations are disabled.
///
/// Returns `true` whenever **any** of the following conditions holds:
/// 1. Shell-side configuration disabled window animations (`!genie_enabled`,
///    `reduce_motion_override == Some(true)`, or `effective_reduce_motion`),
/// 2. Windows `SPI_GETCLIENTAREAANIMATION` is `false` (`!os_client_area_animation`),
/// 3. Windows `SPI_GETANIMATION` has `ANIMATIONINFO.iMinAnimate == 0` (`!os_min_animate`).
#[inline]
pub const fn compute_window_animations_disabled(
    genie_enabled: bool,
    reduce_motion_override: Option<bool>,
    effective_reduce_motion: bool,
    os_client_area_animation: bool,
    os_min_animate: bool,
) -> bool {
    !genie_enabled
        || matches!(reduce_motion_override, Some(true))
        || effective_reduce_motion
        || !os_client_area_animation
        || !os_min_animate
}

/// Maximum lifetime of a captured [`DockPressSnapshot`] before expiry.
pub const DOCK_PRESS_SNAPSHOT_MAX_AGE: Duration = Duration::from_secs(15);

/// Grace interval after `WM_LBUTTONUP` (`PointerUp`) during which Rune's synchronous click
/// dispatch consumes the [`DockPressSnapshot`] captured at `WM_LBUTTONDOWN` (`PointerDown`).
pub const DOCK_PRESS_RELEASE_GRACE: Duration = Duration::from_millis(250);

/// Foreground window/app ownership captured synchronously at `WM_LBUTTONDOWN` (`PointerDown`)
/// on the Dock surface so `WM_LBUTTONUP` click execution decides minimize vs. activate strictly
/// from press-time ownership (immune to mid-click focus drift).
#[derive(Clone, Debug)]
pub struct DockPressSnapshot {
    pub fg_hwnd: isize,
    pub fg_app_id: Option<String>,
    #[allow(dead_code)]
    pub pressed_app_id: Option<String>,
    pub active_app_ids: HashSet<String>,
    pub remembered_dock_fg: Option<String>,
    pub captured_at: Instant,
    pub released_at: Option<Instant>,
}

impl DockPressSnapshot {
    /// Returns `true` if this press-time snapshot is still valid at `now`.
    #[inline]
    pub fn is_valid_at(&self, now: Instant) -> bool {
        if now.saturating_duration_since(self.captured_at) > DOCK_PRESS_SNAPSHOT_MAX_AGE {
            return false;
        }
        self.released_at
            .is_none_or(|rel| now.saturating_duration_since(rel) <= DOCK_PRESS_RELEASE_GRACE)
    }
}

/// Same-frame coalescing window (`16 ms`) for `EVENT_SYSTEM_FOREGROUND` /
/// `EVENT_SYSTEM_MINIMIZESTART` / `EVENT_SYSTEM_MINIMIZEEND` topmost re-assertion bursts.
pub const TOPMOST_REASSERT_COALESCE_MS: u64 = 16;

/// Coalesces rapid bursts of WinEvent Z-order notifications arriving within `< 16 ms` into a
/// single topmost evaluation without dropping the final trailing event.
#[derive(Debug, Clone, Default)]
pub struct TopmostReassertCoalescer {
    pending: bool,
    last_evaluated_ms: Option<u64>,
}

impl TopmostReassertCoalescer {
    /// Creates an idle coalescer with no pending events.
    pub const fn new() -> Self {
        Self {
            pending: false,
            last_evaluated_ms: None,
        }
    }

    /// Records an incoming WinEvent (`FOREGROUND` / `MINIMIZESTART` / `MINIMIZEEND`) at `now_ms`.
    #[inline]
    pub fn note_event(&mut self, _now_ms: u64) {
        self.pending = true;
    }

    /// Consumes pending WinEvents when at least [`TOPMOST_REASSERT_COALESCE_MS`] (`16 ms`) has
    /// elapsed since the previous evaluation (leading edge runs immediately; bursts arriving
    /// within `< 16 ms` coalesce into a single trailing evaluation once the frame window ends).
    #[inline]
    pub fn take_due(&mut self, now_ms: u64) -> bool {
        if !self.pending {
            return false;
        }
        if let Some(last_ms) = self.last_evaluated_ms
            && now_ms.saturating_sub(last_ms) < TOPMOST_REASSERT_COALESCE_MS
        {
            return false;
        }
        self.pending = false;
        self.last_evaluated_ms = Some(now_ms);
        true
    }

    /// Returns `true` when one or more coalesced WinEvents are waiting for the next frame slot.
    #[inline]
    pub const fn has_pending(&self) -> bool {
        self.pending
    }
}

/// Evaluates a coalesced WinEvent Z-order burst against `shell_hwnds`, routing each handle through
/// [`shell_compositor::ensure_shell_overlay_topmost_with`] (`needs_topmost_raise` guard).
///
/// Returns the number of handles that actually required a `SetWindowPos(HWND_TOPMOST)` raise
/// (`0` when coalesced away or when every shell overlay is already above all non-Topmost external
/// windows).
#[allow(dead_code)]
pub fn evaluate_coalesced_topmost_with<O: shell_compositor::TopmostZOrderOps + ?Sized>(
    coalescer: &mut TopmostReassertCoalescer,
    now_ms: u64,
    shell_hwnds: &[isize],
    ops: &O,
) -> usize {
    if !coalescer.take_due(now_ms) {
        return 0;
    }
    let mut raised = 0usize;
    for &hwnd in shell_hwnds {
        if hwnd != 0
            && matches!(
                shell_compositor::ensure_shell_overlay_topmost_with(hwnd, ops),
                Ok(true)
            )
        {
            raised += 1;
        }
    }
    raised
}

type PendingDockUiItems = (Option<ShellWindowLayout>, Vec<DockItemState>, Vec<String>);
type AppsLauncherToggleFn = Arc<dyn Fn(Option<MonitorMetrics>) + Send + Sync>;
type SecondaryMenuBarHandleEntry = (AppHandle<MenuBarState>, SurfaceWakeFn, isize);

/// Shared runtime hub connecting all Rune shell windows (`menubar` + per-monitor secondary
/// MenuBars, singleton migrating `dock`, `popover`, `spotlight`, `apps_launcher`, `volume_hud`)
/// and Win32 backend services.
pub struct ShellRuntime {
    layout: RwLock<ShellWindowLayout>,
    monitor_topology: RwLock<MonitorTopology>,
    primary_monitor_id: AtomicIsize,
    active_dock_monitor: AtomicIsize,
    active_focus_monitor: AtomicIsize,
    active_dock_layout: RwLock<ShellWindowLayout>,
    fullscreen_monitors: RwLock<Vec<isize>>,
    monitor_window_modes: RwLock<HashMap<isize, MonitorWindowMode>>,
    post_frame0_handoff_done: AtomicBool,
    enforce_menubar_workarea: AtomicBool,
    hide_native_taskbars: AtomicBool,
    workarea_topology_epoch: AtomicU64,
    last_applied_workarea_sig: Mutex<Option<WorkAreaTopologySig>>,
    pub(crate) workarea_setup_in_flight: AtomicBool,
    pub(crate) workarea_setup_dirty: AtomicBool,
    workarea_stop_flag: Mutex<Option<Arc<AtomicBool>>>,
    workarea_setup_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    shell_quitting: Arc<AtomicBool>,
    pub is_headless: bool,
    pub icon_store: Arc<UiIconStore>,

    pub menubar_handle: AppHandle<MenuBarState>,
    pub dock_handle: AppHandle<DockState>,
    pub popover_handle: AppHandle<PopoverState>,
    pub spotlight_handle: AppHandle<SpotlightState>,

    pub dock_entries: RwLock<Vec<DockAppEntry>>,
    pub tray_entries: RwLock<Vec<TrayIconEntry>>,
    pub tray_screen_rects: RwLock<TrayScreenRectMap>,
    tray_tracker_rects: Mutex<Option<Arc<RwLock<TrayScreenRectMap>>>>,
    pub tray_layout_store: Mutex<TrayLayoutStore>,
    pub pin_store: Mutex<PinStore>,
    pub recent_store: Mutex<RecentAppStore>,
    pub icon_override_store: Mutex<IconOverrideStore>,
    pub apps_recent_store: Mutex<AppsRecentStore>,
    pub settings_store: Mutex<ShellSettingsStore>,
    pub spotlight_indexer: Option<SpotlightIndexer>,
    apps_launcher_handle: Mutex<Option<AppHandle<AppsLauncherState>>>,
    apps_launcher_toggle_cb: Mutex<Option<AppsLauncherToggleFn>>,
    secondary_menubar_handles: RwLock<HashMap<isize, SecondaryMenuBarHandleEntry>>,
    multi_monitor_reconcile_due_ms: AtomicU64,
    raw_mouse_dy_handle: Mutex<Option<Arc<AtomicI32>>>,
    raw_mouse_abs_handle: Mutex<Option<Arc<AtomicBool>>>,
    window_fan_machine: Mutex<WindowFanHoverMachine>,
    fan_request_id: AtomicU64,
    raw_tracker_apps: RwLock<Vec<DockAppEntry>>,
    prev_unpinned_running: Mutex<HashMap<String, DockAppEntry>>,

    pub last_system_status: RwLock<SystemStatus>,
    pub last_media_status: RwLock<MediaStatus>,
    pub last_recycle_status: RwLock<RecycleBinStatus>,
    pub last_wifi_status: RwLock<WifiStatus>,
    pub last_network_status: RwLock<crate::os_services::NetworkStatusSnapshot>,
    pub last_ethernet_status: RwLock<crate::os_services::EthernetStatusSnapshot>,
    pub last_wifi_networks: RwLock<Vec<crate::os_services::WifiNetworkEntry>>,
    pub last_wifi_radio_on: AtomicBool,
    pub last_bluetooth_status: RwLock<crate::os_services::BluetoothStatusSnapshot>,
    pub last_bluetooth_devices: RwLock<crate::os_services::BluetoothDevicesSnapshot>,
    pub last_bluetooth_nearby: RwLock<Vec<crate::os_services::BluetoothDeviceEntry>>,
    pub cc_wifi_scanning: AtomicBool,
    pub cc_bt_scanning_nearby: AtomicBool,
    pub cc_wifi_connecting_ssid: RwLock<Option<String>>,
    pub cc_wifi_status_error: RwLock<Option<String>>,
    pub cc_wired_permission_hint: RwLock<Option<String>>,
    pub cc_bt_status_hint: RwLock<Option<String>>,
    pub cc_bt_connecting_ids: RwLock<HashSet<String>>,
    pub last_audio_outputs: RwLock<Vec<crate::os_services::AudioOutputDevice>>,
    pub last_night_light: RwLock<Option<bool>>,
    pub last_energy_saver: RwLock<Option<bool>>,
    pub last_hotspot: RwLock<crate::os_services::HotspotStatusSnapshot>,
    pub last_notifications: RwLock<crate::os_services::SystemNotificationsSnapshot>,
    pub nc_expanded_groups: RwLock<Vec<String>>,
    nc_icon_warm_busy: AtomicBool,
    pub last_media_playback: RwLock<crate::os_services::MediaPlaybackSnapshot>,
    pub last_personalize: RwLock<crate::os_services::PersonalizeSnapshot>,
    pub discovered_uwp_apps: RwLock<Vec<crate::os_services::AppLaunchEntry>>,
    uwp_discovery_started: AtomicBool,
    os_services_hub: Mutex<Option<Arc<crate::os_services::OsServicesHub>>>,
    pub last_brightness: AtomicU8,
    pub cc_sound_outputs_expanded: AtomicBool,
    pub cc_active_hmonitor: AtomicIsize,

    /// Currently focused real external (non-shell) foreground HWND (`0` when Desktop/taskbar focused).
    pub active_foreground_hwnd: AtomicIsize,
    /// Last known real external (non-shell) foreground HWND (kept separately from Desktop focus).
    pub last_target_hwnd: AtomicIsize,
    /// Live top MenuBar window `HWND` (registered on window creation).
    pub menubar_hwnd: AtomicIsize,
    /// Live bottom Dock window `HWND` (registered on window creation).
    pub dock_hwnd: AtomicIsize,
    /// Set of our own 4 shell window HWNDs so we never treat our own overlays as target windows.
    own_hwnds: Mutex<HashSet<isize>>,

    /// Active UI locale (`true` = `ZhCn`, `false` = `EnUs`).
    locale_is_zh: AtomicBool,
    /// Always Auto-Hide preference (persisted in `ShellSettingsStore`) and live Dock dodge/peek state.
    pub dock_auto_hide_enabled: AtomicBool,
    pub dock_currently_hidden: AtomicBool,
    /// Live read-only Smart Dodge state (`true` when a primary-monitor window is maximized,
    /// fullscreen, or overlaps the resting bottom Dock safe zone).
    pub dock_dodge_active: AtomicBool,
    /// Live Bottom-Edge Peek state (`true` while cursor dwell or open Dock popover holds Dock up).
    pub dock_peek_active: AtomicBool,
    /// Lock-free popover open indicators synced by `PopoverController`.
    #[allow(dead_code)]
    pub popover_open: AtomicBool,
    pub dock_popover_open: AtomicBool,
    pub is_control_center_open: Arc<AtomicBool>,
    pub is_network_menu_open: AtomicBool,
    pub is_notification_center_open: AtomicBool,
    /// Monotonic deadline (ms) for debounced tray-tooltip GPU release (`0` = none scheduled).
    pub tooltip_release_deadline_ms: AtomicU64,
    /// Shared lock-free Dock hit regions read directly by `WM_NCHITTEST` and the autohide poller.
    pub dock_hit_regions: InteractiveHitRegions,
    dock_window_pos_x_px: AtomicI32,
    dock_window_pos_y_px: AtomicI32,
    dock_anim_x_min_bits: AtomicU32,
    dock_anim_x_max_bits: AtomicU32,
    dock_anim_valid: AtomicBool,
    dock_click_through_applied: AtomicBool,
    /// Coalescing flags preventing background threads from flooding Rune's `WakeEvent::App`.
    pub status_ui_pending: AtomicBool,
    pub cc_ui_pending: AtomicBool,
    pub dock_ui_pending: AtomicBool,
    pub tooltip_release_ui_pending: AtomicBool,
    media_refresh_requested: AtomicBool,
    status_wake: Arc<(Mutex<bool>, Condvar)>,
    pending_ui_dock_items: Mutex<Option<PendingDockUiItems>>,
    last_tray_ui_sig: Mutex<Option<Vec<TrayUiSlotSig>>>,
    about_pc_cache: OnceLock<AboutPcInfo>,
    /// Live fullscreen suspension state (`true` while MenuBar + Dock are hidden for fullscreen).
    pub fullscreen_active: AtomicBool,
    /// Live desktop icon visibility state.
    pub desktop_icons_visible: AtomicBool,
    /// Signaled by `WindowTracker` on foreground/window transitions to wake an immediate read-only
    /// Smart Dodge re-evaluation on the next 20ms poller tick.
    window_event_dirty: AtomicBool,
    /// Signaled on `WM_DPICHANGED`/`WM_DISPLAYCHANGE` so the poller wakes an immediate display
    /// relayout and runs a short burst check to catch late per-window DPI arrivals.
    display_dirty: AtomicBool,

    tracker_refresh_cb: Mutex<Option<RefreshTrackerFn>>,
    tray_refresh_cb: Mutex<Option<SurfaceWakeFn>>,
    tray_local_layout_sync_cb: Mutex<Option<TrayLocalLayoutSyncFn>>,
    tray_click_notify_cb: Mutex<Option<TrayClickNotifyFn>>,
    dock_wake_cb: Mutex<Option<SurfaceWakeFn>>,
    menubar_wake_cb: Mutex<Option<SurfaceWakeFn>>,
    recycle_bin_change_cb: Mutex<Option<SurfaceWakeFn>>,
    dock_autohide_cb: Mutex<Option<DockAutoHideSyncFn>>,
    dock_layout_reconfigure_cb: Mutex<Option<DockLayoutReconfigureFn>>,

    /// 3-tier `MotionConfig` (`%APPDATA%\rune-mac-shell\motion_config.json`) + event-driven
    /// directory change watcher (zero `fs::metadata` I/O while idle), shared with `settings.json`.
    motion_config: RwLock<MotionConfig>,
    motion_config_mtime: Mutex<Option<SystemTime>>,
    settings_file_mtime: Mutex<Option<SystemTime>>,
    motion_config_watcher: Mutex<Option<DirChangeWatcher>>,
    motion_config_watcher_inited: AtomicBool,
    show_recents: AtomicBool,
    downloads_stack: AtomicBool,
    downloads_folder: RwLock<Option<String>>,
    icon_tiles: AtomicBool,
    show_apps_launcher: AtomicBool,
    separate_spaces: AtomicBool,
    dock_position: RwLock<DockEdge>,
    dock_icon_size_dip: AtomicU32,
    dock_magnify_percent: AtomicU32,
    use_dark_running_dots: AtomicBool,
    menubar_light_wallpaper: AtomicBool,
    flash_debounce_ms: Mutex<HashMap<String, u64>>,
    dock_attention_peek_until_ms: AtomicU64,
    os_reduce_motion: AtomicBool,
    os_min_animate: AtomicBool,
    effective_reduce_motion: AtomicBool,
    window_animations_disabled: Arc<AtomicBool>,
    os_reduce_transparency: AtomicBool,
    pub do_not_disturb: AtomicBool,
    pub dodge_maximized_enabled: AtomicBool,
    pub option_alt_held: AtomicBool,
    pub popover_hwnd: AtomicIsize,
    pub volume_hud_hwnd: AtomicIsize,
    pub menubar_popover_open: AtomicBool,
    dock_long_press_consumed: AtomicBool,
    dock_drag_capture_handle: Mutex<Option<DockDragCaptureHandle>>,
    dock_drag_active: AtomicBool,
    dock_drag_click_suppressed: AtomicBool,
    dock_pill_height_dip_bits: Arc<AtomicU32>,
    dock_live_hit: Arc<RwLock<Option<DockLiveHitSnapshot>>>,
    pending_bounce_apps: Mutex<HashSet<String>>,
    window_seq_tracker: Mutex<DockWindowSeqTracker>,
    menu_session: Mutex<MenuSessionFsm>,
    volume_override: Mutex<VolumeOverrideTracker>,
    badge_seen: Mutex<BadgeSeenStore>,
    latest_toasts: RwLock<Vec<ActionCenterToast>>,
    dock_badges_enabled: AtomicBool,
    tray_proxy_on_demand: AtomicBool,
    genie_enabled: AtomicBool,
    genie_client_slot: Mutex<Option<crate::genie_actor::GenieActorClient>>,
    last_dock_activated_app: Mutex<Option<String>>,
    pending_dock_press: Mutex<Option<DockPressSnapshot>>,
}

impl ShellRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        layout: ShellWindowLayout,
        is_headless: bool,
        icon_store: Arc<UiIconStore>,
        menubar_handle: AppHandle<MenuBarState>,
        dock_handle: AppHandle<DockState>,
        popover_handle: AppHandle<PopoverState>,
        spotlight_handle: AppHandle<SpotlightState>,
        initial_entries: Vec<DockAppEntry>,
        pin_store: PinStore,
        settings_store: ShellSettingsStore,
        initial_locale: UiLocale,
        initial_dock_auto_hide: bool,
        spotlight_indexer: Option<SpotlightIndexer>,
    ) -> Self {
        let is_zh = initial_locale == UiLocale::ZhCn;
        // Zero synchronous Win32/COM/Wlan/LCD/SHQueryRecycleBinW calls during `ShellRuntime::new`
        // so MenuBar & Dock Frame 0 render immediately (`< 500ms` cold-start budget). Live values
        // are populated asynchronously by background services right after Dock Frame 0 presents.
        let initial_fg = 0isize;
        let initial_status = SystemStatus {
            battery_percent: None,
            is_charging: false,
            has_battery: false,
            volume_percent: None,
            is_muted: false,
            memory_load_percent: 0,
            memory_used_mb: 0,
            memory_total_mb: 0,
            cpu_usage_percent: None,
            formatted_datetime: format_macos_datetime_localized(is_zh),
        };
        let initial_recycle = initial_recycle_bin_status();
        let desktop_visible = true;
        let normalized_settings = settings_store.settings().clone().normalized();
        let dodge_maximized = normalized_settings.dodge_maximized;
        let tray_proxy_on_demand = normalized_settings.tray_proxy_on_demand;
        let dock_badges_enabled = normalized_settings.dock_badges_enabled;
        let genie_enabled = normalized_settings.genie_enabled;
        let show_recents = normalized_settings.show_recents;
        let downloads_stack = normalized_settings.downloads_stack;
        let downloads_folder = normalized_settings.downloads_folder.clone();
        let icon_tiles = normalized_settings.icon_tiles;
        let show_apps_launcher = normalized_settings.show_apps_launcher;
        let separate_spaces = normalized_settings.separate_spaces;
        let dock_position = normalized_settings.dock_position;
        let dock_icon_size_dip = normalized_settings.dock_icon_size_dip;
        let dock_magnify_percent = normalized_settings.dock_magnify_percent;
        let init_mon_metrics = MonitorMetrics::from_raw(
            layout.monitor_origin.0,
            layout.monitor_origin.1,
            layout.monitor_origin.0 + layout.monitor_size_px.0 as i32,
            layout.monitor_origin.1 + layout.monitor_size_px.1 as i32,
            (layout.scale * 96.0).round() as u32,
        );
        let initial_topology = MonitorTopology::from_descriptors(vec![DisplayDescriptor {
            hmonitor: 0,
            is_primary: true,
            metrics: init_mon_metrics,
        }]);
        let settings_mtime = if is_headless {
            None
        } else {
            fs::metadata(settings_store.path())
                .ok()
                .and_then(|m| m.modified().ok())
        };
        let recent_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_recents_{}.json",
                std::process::id()
            ));
            RecentAppStore::load_or_empty_at(p)
        } else {
            RecentAppStore::load_or_empty()
        };
        let icon_override_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_icon_overrides_{}.json",
                std::process::id()
            ));
            IconOverrideStore::load_or_empty_at(p)
        } else {
            IconOverrideStore::load_or_empty()
        };
        let tray_layout_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_tray_layout_{}.json",
                std::process::id()
            ));
            TrayLayoutStore::load_at(p)
        } else {
            TrayLayoutStore::load_default()
        };
        let apps_recent_store = if is_headless {
            let p = std::env::temp_dir().join(format!(
                "rune_shell_headless_apps_recent_{}.json",
                std::process::id()
            ));
            AppsRecentStore::load_or_empty_at(p)
        } else {
            AppsRecentStore::load_or_empty()
        };
        let initial_raw_apps: Vec<DockAppEntry> = initial_entries
            .iter()
            .filter(|e| e.is_pinned || e.is_running)
            .cloned()
            .collect();
        let initial_unpinned_running: HashMap<String, DockAppEntry> = initial_entries
            .iter()
            .filter(|e| !e.is_pinned && e.is_running)
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();
        let badge_seen = if is_headless {
            BadgeSeenStore::default()
        } else {
            BadgeSeenStore::load_or_init()
        };
        let (motion_cfg, motion_mtime) =
            load_or_init_motion_config_at(default_motion_config_path().as_deref(), !is_headless);
        let os_reduce_motion = query_system_reduce_motion();
        let os_min_animate = query_system_min_animate();
        let effective_reduce_motion = motion_cfg.resolve_effective_reduce_motion(os_reduce_motion);
        let window_animations_disabled = compute_window_animations_disabled(
            genie_enabled,
            motion_cfg.reduce_motion_override,
            effective_reduce_motion,
            !os_reduce_motion,
            os_min_animate,
        );
        let initial_personalize = if is_headless {
            crate::os_services::PersonalizeSnapshot::default()
        } else {
            crate::os_services::registry::read_personalize_snapshot()
        };
        let os_reduce_transparency = if is_headless {
            false
        } else {
            !initial_personalize.enable_transparency || query_system_reduce_transparency()
        };

        if let Some(ref idx) = spotlight_indexer {
            idx.set_locale_is_zh(is_zh);
        }

        // Populated asynchronously after Dock Frame 0 (`WlanOpenHandle` & `\\.\LCD` must never run
        // synchronously on the Frame-0 critical path).
        let initial_wifi = WifiStatus::default();
        let initial_brightness = u8::MAX;

        let dock_pos_x = layout.dock_pos_px.0;
        let dock_pos_y = layout.dock_pos_px.1;
        let initial_dock_pill_h_bits = layout.current_dock_pill_height_dip().to_bits();

        Self {
            layout: RwLock::new(layout),
            monitor_topology: RwLock::new(initial_topology),
            primary_monitor_id: AtomicIsize::new(0),
            active_dock_monitor: AtomicIsize::new(0),
            active_focus_monitor: AtomicIsize::new(0),
            active_dock_layout: RwLock::new(layout),
            fullscreen_monitors: RwLock::new(Vec::new()),
            monitor_window_modes: RwLock::new(HashMap::new()),
            post_frame0_handoff_done: AtomicBool::new(false),
            enforce_menubar_workarea: AtomicBool::new(false),
            hide_native_taskbars: AtomicBool::new(false),
            workarea_topology_epoch: AtomicU64::new(0),
            last_applied_workarea_sig: Mutex::new(None),
            workarea_setup_in_flight: AtomicBool::new(false),
            workarea_setup_dirty: AtomicBool::new(false),
            workarea_stop_flag: Mutex::new(None),
            workarea_setup_thread: Mutex::new(None),
            shell_quitting: Arc::new(AtomicBool::new(false)),
            is_headless,
            icon_store,
            menubar_handle,
            dock_handle,
            popover_handle,
            spotlight_handle,
            dock_entries: RwLock::new(initial_entries),
            tray_entries: RwLock::new(Vec::new()),
            tray_screen_rects: RwLock::new(TrayScreenRectMap::default()),
            tray_tracker_rects: Mutex::new(None),
            tray_layout_store: Mutex::new(tray_layout_store),
            pin_store: Mutex::new(pin_store),
            recent_store: Mutex::new(recent_store),
            icon_override_store: Mutex::new(icon_override_store),
            apps_recent_store: Mutex::new(apps_recent_store),
            settings_store: Mutex::new(settings_store),
            spotlight_indexer,
            apps_launcher_handle: Mutex::new(None),
            apps_launcher_toggle_cb: Mutex::new(None),
            secondary_menubar_handles: RwLock::new(HashMap::new()),
            multi_monitor_reconcile_due_ms: AtomicU64::new(0),
            raw_mouse_dy_handle: Mutex::new(None),
            raw_mouse_abs_handle: Mutex::new(None),
            window_fan_machine: Mutex::new(WindowFanHoverMachine::new()),
            fan_request_id: AtomicU64::new(0),
            raw_tracker_apps: RwLock::new(initial_raw_apps),
            prev_unpinned_running: Mutex::new(initial_unpinned_running),
            last_system_status: RwLock::new(initial_status),
            last_media_status: RwLock::new(MediaStatus::default()),
            last_recycle_status: RwLock::new(initial_recycle),
            last_wifi_status: RwLock::new(initial_wifi),
            last_network_status: RwLock::new(crate::os_services::NetworkStatusSnapshot::default()),
            last_ethernet_status: RwLock::new(
                crate::os_services::EthernetStatusSnapshot::default(),
            ),
            last_wifi_networks: RwLock::new(Vec::new()),
            last_wifi_radio_on: AtomicBool::new(false),
            last_bluetooth_status: RwLock::new(
                crate::os_services::BluetoothStatusSnapshot::default(),
            ),
            last_bluetooth_devices: RwLock::new(
                crate::os_services::BluetoothDevicesSnapshot::default(),
            ),
            last_bluetooth_nearby: RwLock::new(Vec::new()),
            cc_wifi_scanning: AtomicBool::new(false),
            cc_bt_scanning_nearby: AtomicBool::new(false),
            cc_wifi_connecting_ssid: RwLock::new(None),
            cc_wifi_status_error: RwLock::new(None),
            cc_wired_permission_hint: RwLock::new(None),
            cc_bt_status_hint: RwLock::new(None),
            cc_bt_connecting_ids: RwLock::new(HashSet::new()),
            last_audio_outputs: RwLock::new(Vec::new()),
            last_night_light: RwLock::new(None),
            last_energy_saver: RwLock::new(None),
            last_hotspot: RwLock::new(crate::os_services::HotspotStatusSnapshot::default()),
            last_notifications: RwLock::new(
                crate::os_services::SystemNotificationsSnapshot::default(),
            ),
            nc_expanded_groups: RwLock::new(Vec::new()),
            nc_icon_warm_busy: AtomicBool::new(false),
            last_media_playback: RwLock::new(crate::os_services::MediaPlaybackSnapshot::default()),
            last_personalize: RwLock::new(initial_personalize),
            discovered_uwp_apps: RwLock::new(Vec::new()),
            uwp_discovery_started: AtomicBool::new(false),
            os_services_hub: Mutex::new(None),
            last_brightness: AtomicU8::new(initial_brightness),
            cc_sound_outputs_expanded: AtomicBool::new(false),
            cc_active_hmonitor: AtomicIsize::new(0),
            active_foreground_hwnd: AtomicIsize::new(initial_fg),
            last_target_hwnd: AtomicIsize::new(initial_fg),
            menubar_hwnd: AtomicIsize::new(0),
            dock_hwnd: AtomicIsize::new(0),
            own_hwnds: Mutex::new(HashSet::new()),
            locale_is_zh: AtomicBool::new(is_zh),
            dock_auto_hide_enabled: AtomicBool::new(initial_dock_auto_hide),
            dock_currently_hidden: AtomicBool::new(false),
            dock_dodge_active: AtomicBool::new(false),
            dock_peek_active: AtomicBool::new(false),
            popover_open: AtomicBool::new(false),
            dock_popover_open: AtomicBool::new(false),
            is_control_center_open: Arc::new(AtomicBool::new(false)),
            is_network_menu_open: AtomicBool::new(false),
            is_notification_center_open: AtomicBool::new(false),
            tooltip_release_deadline_ms: AtomicU64::new(0),
            dock_hit_regions: InteractiveHitRegions::new(),
            dock_window_pos_x_px: AtomicI32::new(dock_pos_x),
            dock_window_pos_y_px: AtomicI32::new(dock_pos_y),
            dock_anim_x_min_bits: AtomicU32::new(0),
            dock_anim_x_max_bits: AtomicU32::new(0),
            dock_anim_valid: AtomicBool::new(false),
            dock_click_through_applied: AtomicBool::new(false),
            status_ui_pending: AtomicBool::new(false),
            cc_ui_pending: AtomicBool::new(false),
            dock_ui_pending: AtomicBool::new(false),
            tooltip_release_ui_pending: AtomicBool::new(false),
            media_refresh_requested: AtomicBool::new(false),
            status_wake: Arc::new((Mutex::new(false), Condvar::new())),
            pending_ui_dock_items: Mutex::new(None),
            last_tray_ui_sig: Mutex::new(None),
            about_pc_cache: OnceLock::new(),
            fullscreen_active: AtomicBool::new(false),
            desktop_icons_visible: AtomicBool::new(desktop_visible),
            window_event_dirty: AtomicBool::new(true),
            display_dirty: AtomicBool::new(false),
            tracker_refresh_cb: Mutex::new(None),
            tray_refresh_cb: Mutex::new(None),
            tray_local_layout_sync_cb: Mutex::new(None),
            tray_click_notify_cb: Mutex::new(None),
            dock_wake_cb: Mutex::new(None),
            menubar_wake_cb: Mutex::new(None),
            recycle_bin_change_cb: Mutex::new(None),
            dock_autohide_cb: Mutex::new(None),
            dock_layout_reconfigure_cb: Mutex::new(None),
            motion_config: RwLock::new(motion_cfg),
            motion_config_mtime: Mutex::new(motion_mtime),
            settings_file_mtime: Mutex::new(settings_mtime),
            motion_config_watcher: Mutex::new(None),
            motion_config_watcher_inited: AtomicBool::new(false),
            show_recents: AtomicBool::new(show_recents),
            downloads_stack: AtomicBool::new(downloads_stack),
            downloads_folder: RwLock::new(downloads_folder),
            icon_tiles: AtomicBool::new(icon_tiles),
            show_apps_launcher: AtomicBool::new(show_apps_launcher),
            separate_spaces: AtomicBool::new(separate_spaces),
            dock_position: RwLock::new(dock_position),
            dock_icon_size_dip: AtomicU32::new(dock_icon_size_dip),
            dock_magnify_percent: AtomicU32::new(dock_magnify_percent),
            use_dark_running_dots: AtomicBool::new(false),
            menubar_light_wallpaper: AtomicBool::new(false),
            flash_debounce_ms: Mutex::new(HashMap::new()),
            dock_attention_peek_until_ms: AtomicU64::new(0),
            os_reduce_motion: AtomicBool::new(os_reduce_motion),
            os_min_animate: AtomicBool::new(os_min_animate),
            effective_reduce_motion: AtomicBool::new(effective_reduce_motion),
            window_animations_disabled: Arc::new(AtomicBool::new(window_animations_disabled)),
            os_reduce_transparency: AtomicBool::new(os_reduce_transparency),
            do_not_disturb: AtomicBool::new(false),
            dodge_maximized_enabled: AtomicBool::new(dodge_maximized),
            option_alt_held: AtomicBool::new(false),
            popover_hwnd: AtomicIsize::new(0),
            volume_hud_hwnd: AtomicIsize::new(0),
            menubar_popover_open: AtomicBool::new(false),
            dock_long_press_consumed: AtomicBool::new(false),
            dock_drag_capture_handle: Mutex::new(None),
            dock_drag_active: AtomicBool::new(false),
            dock_drag_click_suppressed: AtomicBool::new(false),
            dock_pill_height_dip_bits: Arc::new(AtomicU32::new(initial_dock_pill_h_bits)),
            dock_live_hit: Arc::new(RwLock::new(None)),
            pending_bounce_apps: Mutex::new(HashSet::new()),
            window_seq_tracker: Mutex::new(DockWindowSeqTracker::default()),
            menu_session: Mutex::new(MenuSessionFsm::new()),
            volume_override: Mutex::new(VolumeOverrideTracker::default()),
            badge_seen: Mutex::new(badge_seen),
            latest_toasts: RwLock::new(Vec::new()),
            dock_badges_enabled: AtomicBool::new(dock_badges_enabled),
            tray_proxy_on_demand: AtomicBool::new(tray_proxy_on_demand),
            genie_enabled: AtomicBool::new(genie_enabled),
            genie_client_slot: Mutex::new(None),
            last_dock_activated_app: Mutex::new(None),
            pending_dock_press: Mutex::new(None),
        }
    }

    /// Returns the configured [`TrayProxyMode`] (honoring `RUNE_SHELL_TRAY_PROXY_MODE=ondemand`).
    pub fn tray_proxy_mode(&self) -> TrayProxyMode {
        let env_ondemand = std::env::var("RUNE_SHELL_TRAY_PROXY_MODE")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("ondemand"));
        if env_ondemand || self.tray_proxy_on_demand.load(Ordering::Acquire) {
            TrayProxyMode::OnDemand
        } else {
            TrayProxyMode::Persistent
        }
    }

    /// Returns `true` when Dock unread red notification badges are enabled.
    #[inline]
    pub fn dock_badges_enabled(&self) -> bool {
        self.dock_badges_enabled.load(Ordering::Acquire)
    }

    /// Returns `true` when GPU VSync Genie minimize/restore transitions are enabled.
    #[inline]
    pub fn genie_enabled(&self) -> bool {
        self.genie_enabled.load(Ordering::Acquire)
    }

    /// Updates Shell's `genie_enabled` switch and refreshes [`Self::are_window_animations_disabled`].
    #[allow(dead_code)]
    pub fn set_genie_enabled(&self, enabled: bool) {
        self.genie_enabled.store(enabled, Ordering::Release);
        self.recompute_window_animations_disabled();
    }

    /// Returns `true` when window minimize/restore animations are disabled by ANY of:
    /// 1. Shell configuration (`!genie_enabled`, `reduce_motion_override == Some(true)`, or
    ///    `effective_reduce_motion()`),
    /// 2. Windows `SPI_GETCLIENTAREAANIMATION == false`,
    /// 3. Windows `SPI_GETANIMATION` `ANIMATIONINFO.iMinAnimate == 0`.
    ///
    /// Synchronized dynamically via `WM_SETTINGCHANGE` and config reloads (zero polling).
    #[inline]
    pub fn are_window_animations_disabled(&self) -> bool {
        self.window_animations_disabled.load(Ordering::Acquire)
    }

    /// Returns the shared lock-free [`Arc<AtomicBool>`] mirrored to `GenieMinimizeHook` and
    /// `GenieActorGuard` so capture/overlay bypass reacts instantaneously without polling.
    #[inline]
    pub fn window_animations_disabled_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.window_animations_disabled)
    }

    /// Returns the cached OS `SPI_GETANIMATION` `ANIMATIONINFO.iMinAnimate != 0` state.
    #[allow(dead_code)]
    #[inline]
    pub fn os_min_animate_enabled(&self) -> bool {
        self.os_min_animate.load(Ordering::Acquire)
    }

    fn recompute_window_animations_disabled(&self) -> bool {
        let cfg = self.current_motion_config();
        let disabled = compute_window_animations_disabled(
            self.genie_enabled.load(Ordering::Acquire),
            cfg.reduce_motion_override,
            self.effective_reduce_motion.load(Ordering::Acquire),
            !self.os_reduce_motion.load(Ordering::Acquire),
            self.os_min_animate.load(Ordering::Acquire),
        );
        self.window_animations_disabled
            .store(disabled, Ordering::Release);
        disabled
    }

    /// Registers or clears the shared live GPU [`crate::genie_actor::GenieActorClient`].
    pub fn set_genie_client(&self, client: Option<crate::genie_actor::GenieActorClient>) {
        if let Ok(mut guard) = self.genie_client_slot.lock() {
            *guard = client;
        }
    }

    /// Returns a cloned handle to the live GPU [`crate::genie_actor::GenieActorClient`], if active.
    pub fn genie_client(&self) -> Option<crate::genie_actor::GenieActorClient> {
        self.genie_client_slot
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Computes the screen-pixel resting rectangle `(x, y, w, h)` of the Dock slot matching
    /// `app_id` or `hwnd_fallback`, defaulting to the centered Dock slot when unmatched.
    /// HWNDs of `app_id`'s tracked windows (visible windows first, then app-hidden HWNDs),
    /// used to consult the Genie FSM before any Win32 probe on a Dock icon click.
    pub fn dock_app_hwnds(&self, app_id: &str) -> Vec<isize> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.iter().find(|e| e.app_id == app_id) else {
            return Vec::new();
        };
        let mut out: Vec<isize> = entry
            .windows
            .iter()
            .map(|w| w.hwnd)
            .filter(|&h| h != 0)
            .collect();
        for raw in shell_win32::hidden_app_hwnds(&entry.app_id) {
            if raw != 0 && !out.contains(&raw) {
                out.push(raw);
            }
        }
        out
    }

    pub fn dock_slot_screen_rect_px(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> (f64, f64, f64, f64) {
        let layout = self.current_dock_layout();
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let app_count = entries.len();
        let slot_idx = entries
            .iter()
            .position(|e| {
                let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
                let hwnd_match = hwnd_fallback != 0
                    && (e.hwnds.contains(&hwnd_fallback)
                        || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
                id_match || hwnd_match
            })
            .unwrap_or(app_count / 2);

        let cfg = self.current_dock_layout_config(&entries);
        let metrics = dock_scale_metrics_for_layout(app_count, &cfg, layout.monitor_width_dip());
        let rest = compute_dock_pill_bounds_for_layout_with_metrics(
            layout.dock_size_dip.0,
            layout.dock_size_dip.1,
            app_count,
            &cfg,
            &metrics,
        );
        let center_x_dip = f64::from(
            rest.x + metrics.slot_center_x_for_layout(slot_idx, app_count, cfg.pinned_count),
        );
        let top_y_dip = f64::from(rest.y + metrics.pad_top_dip);
        let size_dip = f64::from(metrics.effective_icon_dip);
        let scale = layout.scale.max(0.5);
        let win_x = f64::from(self.dock_window_pos_x_px.load(Ordering::Acquire));
        let win_y = f64::from(self.dock_window_pos_y_px.load(Ordering::Acquire));
        // When the Dock is hidden (AutoHide / SmartDodge), Genie funnels directly toward
        // `(slot_x, monitor_bottom)` off-screen without popping the Dock pill into view.
        let slot_y_px = if self.dock_currently_hidden.load(Ordering::Acquire) {
            f64::from(layout.monitor_bounds_px().bottom)
        } else {
            win_y + top_y_dip * scale
        };

        (
            win_x + (center_x_dip - size_dip * 0.5) * scale,
            slot_y_px,
            size_dip * scale,
            size_dip * scale,
        )
    }

    /// Resolves the best existing launch target (`launch_path` or `exe_path`) for `app_id` or `hwnd_fallback`.
    pub fn relaunch_path_for_app(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> Option<PathBuf> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let entry = entries.iter().find(|e| {
            let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
            let hwnd_match = hwnd_fallback != 0
                && (e.hwnds.contains(&hwnd_fallback)
                    || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
            id_match || hwnd_match
        })?;
        if let Some(ref lp) = entry.launch_path {
            let s = lp.to_string_lossy();
            if (s.contains(':') && !lp.is_absolute()) || lp.exists() {
                return Some(lp.clone());
            }
        }
        if let Some(ref ep) = entry.exe_path {
            let s = ep.to_string_lossy();
            if (s.contains(':') && !ep.is_absolute()) || ep.exists() {
                return Some(ep.clone());
            }
        }
        entry.launch_path.clone().or_else(|| entry.exe_path.clone())
    }

    /// Extracts a straight-alpha RGBA app icon (`w`, `h`, bytes) matching `app_id` or `hwnd_fallback`.
    #[allow(dead_code)]
    pub fn icon_straight_rgba_for_app(
        &self,
        app_id: Option<&str>,
        hwnd_fallback: isize,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let entry_opt = {
            let entries = self
                .dock_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            entries
                .iter()
                .find(|e| {
                    let id_match = app_id.is_some_and(|id| e.app_id.eq_ignore_ascii_case(id));
                    let hwnd_match = hwnd_fallback != 0
                        && (e.hwnds.contains(&hwnd_fallback)
                            || e.windows.iter().any(|w| w.hwnd == hwnd_fallback));
                    id_match || hwnd_match
                })
                .cloned()
        };
        if let Some(ref entry) = entry_opt
            && let Ok(icon) = extract_icon_for_app(entry, DOCK_ICON_SIZE)
        {
            return Some((icon.width, icon.height, icon.to_straight_rgba()));
        }
        if hwnd_fallback != 0
            && let Ok(icon) = extract_icon_from_hwnd(hwnd_fallback)
        {
            return Some((icon.width, icon.height, icon.to_straight_rgba()));
        }
        None
    }

    /// Computes live `unread_count` values (window titles + unseen Action Center toasts) on
    /// `entries` and advances the seen watermark for the foreground app owning `foreground_hwnd`.
    pub fn annotate_dock_unread_counts(
        &self,
        entries: &mut [DockAppEntry],
        foreground_hwnd: isize,
    ) -> bool {
        if !self.dock_badges_enabled() {
            let mut changed = false;
            for entry in entries.iter_mut() {
                if entry.unread_count != 0 {
                    entry.unread_count = 0;
                    changed = true;
                }
            }
            return changed;
        }

        let mut seen = self.badge_seen.lock().unwrap_or_else(|e| e.into_inner());
        let toasts = self
            .latest_toasts
            .read()
            .unwrap_or_else(|e| e.into_inner());

        if foreground_hwnd != 0 && !self.is_own_hwnd(foreground_hwnd) {
            for entry in entries.iter() {
                let owns_fg = entry.is_active
                    || entry.hwnds.contains(&foreground_hwnd)
                    || entry.windows.iter().any(|w| w.hwnd == foreground_hwnd);
                if owns_fg {
                    let stem = entry
                        .exe_path
                        .as_deref()
                        .and_then(|p| p.file_stem())
                        .and_then(|s| s.to_str());
                    // Only advance and persist `badge_seen.json` when the foreground app actually
                    // has unseen Action Center toasts to acknowledge — never rewrite disk every 3s
                    // at idle!
                    if seen.count_unseen_for_app(&entry.app_id, stem, &toasts) > 0 {
                        let now_ft = current_windows_filetime();
                        seen.mark_seen(&entry.app_id, now_ft);
                        if let Some(stem) = stem {
                            seen.mark_seen(stem, now_ft);
                        }
                    }
                    break;
                }
            }
        }

        let mut changed = false;
        for entry in entries.iter_mut() {
            let titles: Vec<&str> = entry.windows.iter().map(|w| w.title.as_str()).collect();
            let exe_stem = entry
                .exe_path
                .as_deref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str());
            let next = compute_unread_badge_count(
                &titles,
                &entry.app_id,
                exe_stem,
                &toasts,
                &seen,
            );
            if entry.unread_count != next {
                entry.unread_count = next;
                changed = true;
            }
        }
        changed
    }

    /// Refreshes Action Center toasts (`wpndatabase.db`) off the UI thread and updates Dock badge
    /// counts in place when changed.
    pub fn refresh_action_center_badges(&self) {
        if !self.dock_badges_enabled() {
            return;
        }
        let next_toasts = query_action_center_toasts();
        {
            let mut guard = self
                .latest_toasts
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = next_toasts;
        }
        let fg = self.active_foreground_hwnd.load(Ordering::Acquire);
        let updated_counts: Option<Vec<u32>> = {
            let mut entries = self
                .dock_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if self.annotate_dock_unread_counts(&mut entries, fg) {
                Some(entries.iter().map(|e| e.unread_count).collect())
            } else {
                None
            }
        };
        if let Some(counts) = updated_counts {
            self.dock_handle.update_if(move |state, _| {
                state.sync_unread_counts(&counts)
            });
            self.wake_dock_surface();
        }
    }

    /// Returns the active [`UiLocale`].
    #[inline]
    pub fn locale(&self) -> UiLocale {
        if self.is_zh() {
            UiLocale::ZhCn
        } else {
            UiLocale::EnUs
        }
    }

    /// Returns the primary display's live display/compositor layout snapshot.
    pub fn current_layout(&self) -> ShellWindowLayout {
        *self.layout.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the live layout snapshot for the monitor currently hosting the singleton Dock.
    pub fn current_dock_layout(&self) -> ShellWindowLayout {
        *self
            .active_dock_layout
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Returns monitor metrics for the display currently hosting the singleton Dock.
    pub fn current_dock_monitor_metrics(&self) -> MonitorMetrics {
        let lay = self.current_dock_layout();
        MonitorMetrics {
            origin_phys: lay.monitor_origin,
            size_phys: (lay.monitor_size_px.0 as i32, lay.monitor_size_px.1 as i32),
            work_rect_px: (
                lay.monitor_origin.0,
                lay.monitor_origin.1,
                lay.monitor_origin.0 + lay.monitor_size_px.0 as i32,
                lay.monitor_origin.1 + lay.monitor_size_px.1 as i32,
            ),
            dpi: (lay.scale * 96.0).round() as u32,
            scale: lay.scale as f32,
            size_dip: (lay.monitor_width_dip(), lay.monitor_height_dip()),
        }
    }

    /// Returns the primary monitor's Win32 `HMONITOR` handle (`0` when running headless/uninitialized).
    #[inline]
    pub fn primary_monitor_id(&self) -> isize {
        self.primary_monitor_id.load(Ordering::Acquire)
    }

    /// Returns the Win32 `HMONITOR` handle currently hosting the singleton Dock (`0` before topology sync).
    #[inline]
    pub fn active_dock_monitor(&self) -> isize {
        self.active_dock_monitor.load(Ordering::Acquire)
    }

    /// Returns the Win32 `HMONITOR` handle currently owning active foreground focus (`0` if unknown).
    #[allow(dead_code)]
    #[inline]
    pub fn active_focus_monitor(&self) -> isize {
        self.active_focus_monitor.load(Ordering::Acquire)
    }

    /// Refreshes cached multi-monitor topology and promotes `0` sentinel handles to `primary_hmon`.
    pub fn refresh_monitor_topology(&self, displays: Vec<DisplayDescriptor>) -> MonitorTopology {
        let topo = MonitorTopology::from_descriptors(displays);
        let primary_hmon = topo.primary().map(|m| m.hmonitor).unwrap_or(0);
        self.primary_monitor_id
            .store(primary_hmon, Ordering::Release);
        if primary_hmon != 0 {
            let _ = self.active_dock_monitor.compare_exchange(
                0,
                primary_hmon,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            let _ = self.active_focus_monitor.compare_exchange(
                0,
                primary_hmon,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        *self
            .monitor_topology
            .write()
            .unwrap_or_else(|e| e.into_inner()) = topo.clone();
        topo
    }

    /// Returns a cloned snapshot of the current [`MonitorTopology`].
    pub fn current_monitor_topology(&self) -> MonitorTopology {
        self.monitor_topology
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Configures whether multi-monitor top MenuBar WorkArea enforcement & Explorer reset guarding
    /// are enabled in this session (`false` in headless or `--keep-workarea` safe soak modes).
    #[allow(dead_code)]
    #[inline]
    pub fn set_enforce_menubar_workarea(&self, enabled: bool) {
        self.enforce_menubar_workarea
            .store(enabled, Ordering::Release);
    }

    /// Returns `true` when multi-monitor top MenuBar WorkArea enforcement is active.
    #[allow(dead_code)]
    #[inline]
    pub fn should_enforce_menubar_workarea(&self) -> bool {
        !self.is_headless
            && self.enforce_menubar_workarea.load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire)
    }

    /// Mirrors the latest set of `HMONITOR` handles currently hosting TrueFullscreen windows so
    /// asynchronous WorkArea reset guards skip fullscreen displays cleanly.
    #[allow(dead_code)]
    pub fn set_fullscreen_monitors(&self, monitors: Vec<isize>) {
        if !self.is_headless {
            shell_win32::set_appbar_fullscreen_monitors(&monitors);
        }
        *self
            .fullscreen_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner()) = monitors;
    }

    /// Returns the latest known fullscreen `HMONITOR` list.
    #[allow(dead_code)]
    pub fn current_fullscreen_monitors(&self) -> Vec<isize> {
        self.fullscreen_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns `true` if `hmonitor` is currently recorded as hosting a TrueFullscreen window.
    #[allow(dead_code)]
    pub fn is_monitor_fullscreen(&self, hmonitor: isize) -> bool {
        if hmonitor == 0 {
            return false;
        }
        self.fullscreen_monitors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hmonitor)
    }

    /// Publishes the latest per-`HMONITOR` Gate 6 window ecology snapshot so newly created
    /// secondary MenuBars and background keep-alive paths observe consistent modes with zero
    /// synchronous Win32 window scans on the UI thread.
    #[allow(dead_code)]
    pub fn set_monitor_window_modes(&self, modes: &BTreeMap<isize, MonitorWindowMode>) {
        let mut guard = self
            .monitor_window_modes
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.clear();
        for (&hmon, &mode) in modes {
            guard.insert(hmon, mode);
        }
    }

    /// Returns the latest known [`MonitorWindowMode`] for `hmonitor` (defaults to `NormalFloating`).
    #[allow(dead_code)]
    pub fn monitor_window_mode(&self, hmonitor: isize) -> MonitorWindowMode {
        self.monitor_window_modes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&hmonitor)
            .copied()
            .unwrap_or(MonitorWindowMode::NormalFloating)
    }

    /// Updates a single monitor's [`MonitorWindowMode`] and syncs `fullscreen_monitors` (used by
    /// the `>= 120 ms` coalesced single-window foreground `F11` probe without `EnumWindows`).
    #[allow(dead_code)]
    pub fn update_single_monitor_window_mode(&self, hmonitor: isize, mode: MonitorWindowMode) {
        if hmonitor == 0 {
            return;
        }
        {
            let mut guard = self
                .monitor_window_modes
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.insert(hmonitor, mode);
        }
        let mut fs = self
            .fullscreen_monitors
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if mode.is_fullscreen() {
            if !fs.contains(&hmonitor) {
                fs.push(hmonitor);
            }
        } else {
            fs.retain(|&m| m != hmonitor);
        }
        if !self.is_headless {
            shell_win32::set_appbar_fullscreen_monitors(&fs);
        }
    }

    /// Configures whether native Windows taskbars (`Shell_TrayWnd` + `Shell_SecondaryTrayWnd`)
    /// should be hidden during one-shot static WorkArea setup.
    #[allow(dead_code)]
    #[inline]
    pub fn set_hide_native_taskbars(&self, enabled: bool) {
        self.hide_native_taskbars.store(enabled, Ordering::Release);
    }

    /// Records that Dock Frame 0 has presented and native Windows taskbars have been hidden.
    #[allow(dead_code)]
    #[inline]
    pub fn mark_post_frame0_handoff_done(&self) {
        self.post_frame0_handoff_done.store(true, Ordering::Release);
    }

    /// Returns `true` after Dock Frame 0 handoff has hidden native taskbars.
    #[allow(dead_code)]
    #[inline]
    pub fn is_post_frame0_handoff_done(&self) -> bool {
        self.post_frame0_handoff_done.load(Ordering::Acquire)
    }

    /// Builds `(topology_signature, menubar_hwnds_by_monitor)` once every monitor in the active
    /// [`MonitorTopology`] has a live non-zero `MenuBar` `HWND`, or `None` while secondary
    /// `MenuBar` windows are still finishing `on_created`.
    #[allow(dead_code)]
    pub fn complete_workarea_topology_snapshot(
        &self,
    ) -> Option<(WorkAreaTopologySig, Vec<(isize, isize)>)> {
        let topo = self.current_monitor_topology();
        let monitors = topo.monitors();
        if monitors.is_empty() {
            return None;
        }
        let mb_list = self.all_menubar_hwnds_with_monitors();
        let primary_mb = self.menubar_hwnd.load(Ordering::Acquire);
        let mut sig = Vec::with_capacity(monitors.len());
        let mut hwnds = Vec::with_capacity(monitors.len());

        for mon in monitors {
            if mon.hmonitor == 0 {
                if primary_mb == 0 {
                    return None;
                }
                sig.push((0, mon.metrics.monitor_rect_px(), mon.metrics.dpi, primary_mb));
                hwnds.push((0, primary_mb));
                continue;
            }
            let found_hwnd = mb_list
                .iter()
                .find_map(|&(hm, h)| (hm == mon.hmonitor && h != 0).then_some(h))
                .or_else(|| (mon.is_primary && primary_mb != 0).then_some(primary_mb))?;
            sig.push((
                mon.hmonitor,
                mon.metrics.monitor_rect_px(),
                mon.metrics.dpi,
                found_hwnd,
            ));
            hwnds.push((mon.hmonitor, found_hwnd));
        }
        sig.sort_by_key(|entry| entry.0);
        Some((sig, hwnds))
    }

    /// Registers the session-wide shutdown `stop_flag` observed by all background one-shot
    /// WorkArea initialization runs (including secondary `MenuBar` `on_created` and `WM_DISPLAYCHANGE`).
    #[allow(dead_code)]
    pub fn set_workarea_stop_flag(&self, flag: Arc<AtomicBool>) {
        *self
            .workarea_stop_flag
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(flag);
    }

    /// Returns the registered session-wide WorkArea `stop_flag`, if any.
    #[allow(dead_code)]
    pub fn workarea_stop_flag(&self) -> Option<Arc<AtomicBool>> {
        self.workarea_stop_flag
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Signals shutdown to any active `shell-app-workarea-setup-once` thread, disables further
    /// WorkArea setup scheduling, and joins the worker before Explorer restoration runs.
    #[allow(dead_code)]
    pub fn stop_and_join_workarea_setup(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        self.enforce_menubar_workarea.store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() {
            flag.store(true, Ordering::SeqCst);
        }
        let handle_opt = self
            .workarea_setup_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(handle) = handle_opt
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }

    /// Runs [`shell_win32::setup_monitor_workareas_once`] asynchronously **at most once** per
    /// distinct display topology `(hmonitor, rc_monitor, dpi, menubar_hwnd)` signature (startup
    /// init, `WM_DISPLAYCHANGE`, `WM_DPICHANGED`). No-ops with 0 syscalls when topology is unchanged.
    #[allow(dead_code)]
    pub fn request_workarea_setup_for_topology_if_changed(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
    ) {
        self.request_workarea_setup_with_runner(
            stop_flag,
            false,
            shell_win32::setup_monitor_workareas_once,
        );
    }

    #[allow(dead_code)]
    pub(crate) fn request_workarea_setup_with_runner<R>(
        self: &Arc<Self>,
        stop_flag: Option<Arc<AtomicBool>>,
        allow_headless_for_test: bool,
        runner: R,
    ) where
        R: Fn(
                u64,
                &[(isize, isize)],
                u32,
                bool,
                Option<&AtomicBool>,
            ) -> shell_win32::SetupMonitorWorkAreasReport
            + Send
            + Sync
            + 'static,
    {
        let enforce_ok = (allow_headless_for_test || !self.is_headless)
            && self.enforce_menubar_workarea.load(Ordering::Acquire)
            && !self.shell_quitting.load(Ordering::Acquire);
        if !enforce_ok || !self.is_post_frame0_handoff_done() {
            return;
        }
        if let Some(ref caller_flag) = stop_flag {
            if caller_flag.load(Ordering::Acquire) {
                return;
            }
            let mut slot = self
                .workarea_stop_flag
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if slot.is_none() {
                *slot = Some(Arc::clone(caller_flag));
            }
        }
        let Some((sig, _)) = self.complete_workarea_topology_snapshot() else {
            return;
        };
        {
            let prev = self
                .last_applied_workarea_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if prev.as_ref() == Some(&sig) {
                return;
            }
        }

        self.workarea_setup_dirty.store(true, Ordering::SeqCst);
        if self
            .workarea_setup_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let mut thread_slot = self
            .workarea_setup_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.shell_quitting.load(Ordering::SeqCst)
            || !self.enforce_menubar_workarea.load(Ordering::SeqCst)
        {
            self.workarea_setup_in_flight.store(false, Ordering::SeqCst);
            return;
        }
        if let Some(prev_handle) = thread_slot.take()
            && prev_handle.is_finished()
            && prev_handle.thread().id() != std::thread::current().id()
        {
            let _ = prev_handle.join();
        }

        let rt = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("shell-app-workarea-setup-once".into())
            .spawn(move || {
                struct InFlightReset<'a>(&'a ShellRuntime);
                impl Drop for InFlightReset<'_> {
                    fn drop(&mut self) {
                        self.0
                            .workarea_setup_in_flight
                            .store(false, Ordering::SeqCst);
                    }
                }
                let in_flight_guard = InFlightReset(&rt);

                loop {
                    while rt.workarea_setup_dirty.swap(false, Ordering::SeqCst) {
                        let eff_stop = stop_flag
                            .clone()
                            .or_else(|| rt.workarea_stop_flag())
                            .unwrap_or_else(|| Arc::clone(&rt.shell_quitting));
                        if rt.shell_quitting.load(Ordering::Acquire)
                            || eff_stop.load(Ordering::Acquire)
                        {
                            return;
                        }
                        let Some((cur_sig, mb_hwnds)) = rt.complete_workarea_topology_snapshot()
                        else {
                            break;
                        };
                        let prev_sig_opt = {
                            let mut guard = rt
                                .last_applied_workarea_sig
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if guard.as_ref() == Some(&cur_sig) {
                                continue;
                            }
                            guard.replace(cur_sig.clone())
                        };
                        let epoch = rt.workarea_topology_epoch.fetch_add(1, Ordering::AcqRel) + 1;
                        let hide_trays = rt.hide_native_taskbars.load(Ordering::Acquire);
                        let rep = runner(
                            epoch,
                            &mb_hwnds,
                            shell_win32::DEFAULT_MENUBAR_HEIGHT_DIP,
                            hide_trays,
                            Some(eff_stop.as_ref()),
                        );
                        if rep.aborted {
                            let mut guard = rt
                                .last_applied_workarea_sig
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if guard.as_ref() == Some(&cur_sig) {
                                *guard = prev_sig_opt;
                            }
                        }
                        shell_win32::log_info(format!(
                            "setup_monitor_workareas_once epoch={} aborted={} appbars={} fallback_spi={} zoomed_aligned={} floating_aligned={}",
                            rep.topology_epoch,
                            rep.aborted,
                            rep.registered_appbars,
                            rep.fallback_spi_monitors,
                            rep.realigned_zoomed_windows,
                            rep.realigned_floating_windows
                        ));
                        if !rep.aborted {
                            // Trigger a single clean read-only window-mode refresh so any monitor
                            // temporarily misclassified during Frame-0 boot before Step 4 realigned
                            // pre-existing maximized windows immediately returns to normal mode.
                            rt.mark_window_event_dirty();
                        }
                    }

                    // Release `workarea_setup_in_flight`, then re-check `workarea_setup_dirty`
                    // under `SeqCst` so a concurrent `WM_DISPLAYCHANGE` arriving between `swap(false)`
                    // and `store(false)` can NEVER lose its wakeup!
                    rt.workarea_setup_in_flight.store(false, Ordering::SeqCst);
                    if !rt.workarea_setup_dirty.load(Ordering::SeqCst)
                        || rt.shell_quitting.load(Ordering::SeqCst)
                    {
                        std::mem::forget(in_flight_guard);
                        break;
                    }
                    if rt
                        .workarea_setup_in_flight
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        std::mem::forget(in_flight_guard);
                        break;
                    }
                }
            });

        match spawned {
            Ok(handle) => {
                *thread_slot = Some(handle);
            }
            Err(_) => {
                self.workarea_setup_in_flight.store(false, Ordering::SeqCst);
            }
        }
    }

    /// Records the primary MenuBar's raw mouse `ΣΔy` atomic accumulator handle.
    #[allow(dead_code)]
    pub fn set_raw_mouse_dy_handle(&self, handle: Option<Arc<AtomicI32>>) {
        *self
            .raw_mouse_dy_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Atomically drains accumulated downward/upward raw mouse delta (pixels) since the previous tick.
    pub fn take_raw_mouse_dy_px(&self) -> i32 {
        let guard = self
            .raw_mouse_dy_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map_or(0, |counter| counter.swap(0, Ordering::AcqRel))
    }

    /// Records the primary MenuBar's `MOUSE_MOVE_ABSOLUTE` flag handle from `WM_INPUT`.
    #[allow(dead_code)]
    pub fn set_raw_mouse_abs_handle(&self, handle: Option<Arc<AtomicBool>>) {
        *self
            .raw_mouse_abs_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Returns `true` when the latest `WM_INPUT` pointer packet reported `MOUSE_MOVE_ABSOLUTE`.
    pub fn raw_mouse_is_absolute(&self) -> bool {
        let guard = self
            .raw_mouse_abs_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    /// Atomically replaces the primary display's live layout on `WM_DPICHANGED` / `WM_DISPLAYCHANGE`.
    /// When the singleton Dock is currently hosted on the primary monitor, also updates `active_dock_layout`.
    pub fn update_layout(&self, layout: ShellWindowLayout) {
        let active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        if active_dock == 0 || active_dock == primary_id {
            self.publish_dock_pill_height_dip(layout.current_dock_pill_height_dip());
            *self
                .active_dock_layout
                .write()
                .unwrap_or_else(|e| e.into_inner()) = layout;
        }
        *self.layout.write().unwrap_or_else(|e| e.into_inner()) = layout;
    }

    /// Updates `active_dock_monitor` and its layout after cross-monitor migration or DPI resize.
    /// Keeps primary `layout` synchronized when `target_hmonitor` is the primary display so
    /// single-monitor callers stay consistent.
    pub fn update_active_dock_layout(
        &self,
        target_hmonitor: isize,
        next_layout: ShellWindowLayout,
    ) {
        self.active_dock_monitor
            .store(target_hmonitor, Ordering::Release);
        self.publish_dock_pill_height_dip(next_layout.current_dock_pill_height_dip());
        self.publish_dock_window_pos(next_layout.dock_pos_px);
        *self
            .active_dock_layout
            .write()
            .unwrap_or_else(|e| e.into_inner()) = next_layout;
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        if target_hmonitor == 0 || target_hmonitor == primary_id {
            *self.layout.write().unwrap_or_else(|e| e.into_inner()) = next_layout;
        }
    }

    /// Publishes the active resting Dock pill height in DIPs (`64.0` when `effective_icon_dip == 44.0`).
    #[inline]
    pub fn publish_dock_pill_height_dip(&self, pill_height_dip: f32) {
        if pill_height_dip.is_finite() && pill_height_dip > 0.0 {
            self.dock_pill_height_dip_bits
                .store(pill_height_dip.to_bits(), Ordering::Release);
        }
    }

    /// Returns the active resting Dock pill height in DIPs (`64.0` when unshrunk at `44.0 DIP`,
    /// shrinking dynamically under auto-shrink).
    #[inline]
    pub fn current_dock_pill_height_dip(&self) -> f32 {
        let published = f32::from_bits(self.dock_pill_height_dip_bits.load(Ordering::Acquire));
        if published.is_finite() && published > 0.0 {
            published
        } else {
            let layout_h = self.current_dock_layout().current_dock_pill_height_dip();
            if layout_h.is_finite() && layout_h > 0.0 {
                layout_h
            } else {
                DOCK_PILL_HEIGHT_DIP
            }
        }
    }

    /// Returns the top Y coordinate (monitor-relative DIPs) of the active resting Dock pill,
    /// used as `dock_top_y_dip` for `PopoverAnchor::AboveDock`.
    #[inline]
    pub fn current_dock_top_y_dip(&self) -> f32 {
        let layout = self.current_dock_layout();
        (layout.monitor_height_dip() - self.current_dock_pill_height_dip() - DOCK_BOTTOM_MARGIN_DIP)
            .max(0.0)
    }

    /// Computes dynamic usable desktop rect for the primary monitor layout using the live
    /// (possibly auto-shrunk) [`Self::current_dock_pill_height_dip`] and `dock_auto_hide_enabled`.
    /// Deducts Dock reserve ONLY when the singleton Dock currently resides on the primary monitor.
    #[allow(dead_code)]
    pub fn usable_desktop_rect(&self) -> RECT {
        let layout = self.current_layout();
        let mon = layout.monitor_bounds_px();
        let active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        let dock_on_primary = active_dock == 0 || active_dock == primary_id;
        let dock_reserve_px =
            dock_resting_reserve_px_for_pill_height(self.current_dock_pill_height_dip(), layout.scale);
        win32_usable_desktop_rect(
            RECT {
                left: mon.left,
                top: mon.top,
                right: mon.right,
                bottom: mon.bottom,
            },
            layout.menubar_height_px(),
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire) || !dock_on_primary,
        )
    }

    /// Computes dynamic usable desktop rect for `desc`, deducting MenuBar on every monitor and
    /// resting Dock reserve ONLY when `desc.hmonitor == active_dock_monitor`.
    #[allow(dead_code)]
    pub fn usable_desktop_rect_for_monitor(&self, desc: &DisplayDescriptor) -> ScreenRectPx {
        let scale = f64::from(desc.metrics.scale).max(0.5);
        let menubar_h = menubar_height_px_for_scale(scale);
        let dock_reserve_px =
            dock_resting_reserve_px_for_pill_height(self.current_dock_pill_height_dip(), scale);
        let raw_active_dock = self.active_dock_monitor.load(Ordering::Acquire);
        let effective_active_dock = if raw_active_dock == 0 && desc.is_primary {
            desc.hmonitor
        } else {
            raw_active_dock
        };
        let mon_rc = RECT {
            left: desc.metrics.origin_phys.0,
            top: desc.metrics.origin_phys.1,
            right: desc.metrics.origin_phys.0 + desc.metrics.size_phys.0,
            bottom: desc.metrics.origin_phys.1 + desc.metrics.size_phys.1,
        };
        let usable = win32_usable_desktop_rect_for_monitor(
            desc.hmonitor,
            mon_rc,
            effective_active_dock,
            menubar_h,
            dock_reserve_px,
            self.dock_auto_hide_enabled.load(Ordering::Acquire),
        );
        ScreenRectPx::new(usable.left, usable.top, usable.right, usable.bottom)
    }

    /// Attaches `TrayTracker`'s live screen-rect handle and syncs any already-measured rects.
    pub fn attach_tray_tracker_rects(&self, handle: Arc<RwLock<TrayScreenRectMap>>) {
        let snapshot = self
            .tray_screen_rects
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Ok(mut tracker_guard) = handle.write() {
            *tracker_guard = snapshot;
        }
        if let Ok(mut slot) = self.tray_tracker_rects.lock() {
            *slot = Some(handle);
        }
    }

    /// Updates a MenuBar tray item or overflow chevron screen-space rect and mirrors it to `TrayTracker`.
    pub fn update_tray_screen_rect(&self, id: Option<&str>, rect_px: ScreenRectPx) {
        let clear_item = rect_px.is_empty();
        {
            let mut guard = self
                .tray_screen_rects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            match id {
                Some(tray_id) if clear_item => {
                    guard.items.remove(tray_id);
                }
                Some(tray_id) => {
                    guard.items.insert(tray_id.to_string(), rect_px);
                }
                None if clear_item => {
                    guard.chevron = None;
                }
                None => {
                    guard.chevron = Some(rect_px);
                }
            }
        }
        let handle_opt = self
            .tray_tracker_rects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(handle) = handle_opt
            && let Ok(mut tracker_guard) = handle.write()
        {
            match id {
                Some(tray_id) if clear_item => {
                    tracker_guard.items.remove(tray_id);
                }
                Some(tray_id) => {
                    tracker_guard.items.insert(tray_id.to_string(), rect_px);
                }
                None if clear_item => {
                    tracker_guard.chevron = None;
                }
                None => {
                    tracker_guard.chevron = Some(rect_px);
                }
            }
        }
    }

    /// Retains only live tray IDs in both runtime and `TrayTracker` screen-rect maps.
    pub fn prune_tray_screen_rects(&self, live_ids: &HashSet<String>) {
        {
            let mut guard = self
                .tray_screen_rects
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.items.retain(|k, _| live_ids.contains(k));
        }
        let handle_opt = self
            .tray_tracker_rects
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(handle) = handle_opt
            && let Ok(mut tracker_guard) = handle.write()
        {
            tracker_guard.items.retain(|k, _| live_ids.contains(k));
        }
    }

    /// Returns the persisted dual-zone tray strip expand state from `tray_layout.json`.
    pub fn tray_is_expanded(&self) -> bool {
        self.tray_layout_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config()
            .is_expanded
    }

    /// Filters visible live tray entries, synchronizes persisted `TrayLayoutStore` partitioning &
    /// ordering against Windows' authoritative `is_promoted` & `UIOrderList` order (`collapsible`
    /// first with `is_promoted = false`, `pinned` last with `is_promoted = true`), updates
    /// `tray_entries`, prunes dead screen rects, and returns `(ordered_entries, ui_items,
    /// persisted_is_expanded)`.
    pub fn apply_live_tray_entries(
        &self,
        raw_items: Vec<TrayIconEntry>,
    ) -> (Vec<TrayIconEntry>, Vec<TrayIconViewItem>, bool) {
        let visible: Vec<TrayIconEntry> = raw_items.into_iter().filter(|i| i.is_visible).collect();
        let partition = self
            .tray_layout_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sync_with_windows_and_partition(&visible, !self.is_headless);
        let is_expanded = partition.is_expanded;
        let ordered = partition.into_ordered_entries();

        let live_ids: HashSet<String> = ordered.iter().map(|i| i.id.clone()).collect();
        self.prune_tray_screen_rects(&live_ids);
        {
            let mut guard = self
                .tray_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = ordered.clone();
        }
        let ui_items = self.icon_store.build_tray_items(&ordered);
        (ordered, ui_items, is_expanded)
    }

    /// Applies a live tray snapshot from the `120 ms` `TrayTracker`/`TrayScanner` loop, checks
    /// whether any slot's `(id, runtime_id, is_promoted, frame_revision, frame_hash,
    /// is_blank_frame, is_blinking, tooltip)` actually changed, and:
    /// - When unchanged: performs **zero** MenuBar state updates and **zero** wakeups (`0 fps` idle).
    /// - When changed: updates the primary `MenuBar` AND every secondary monitor's `MenuBar` and
    ///   wakes each monitor's surface **once** (`tx.wake_after(Duration::ZERO)` only when tray
    ///   expand/Auto-Peek springs are active).
    ///
    /// Returns `true` when MenuBars were updated & woken, `false` on an idle no-op snapshot.
    #[allow(dead_code)]
    pub fn dispatch_live_tray_snapshot(&self, raw_items: Vec<TrayIconEntry>) -> bool {
        self.dispatch_live_tray_snapshot_with_hook(raw_items, || ())
    }

    /// Like [`Self::dispatch_live_tray_snapshot`], running `on_ui_apply` inside each MenuBar UI
    /// update closure (e.g. startup/stage telemetry probes in `main.rs`).
    pub fn dispatch_live_tray_snapshot_with_hook<F, G>(
        &self,
        raw_items: Vec<TrayIconEntry>,
        on_ui_apply: F,
    ) -> bool
    where
        F: Fn() -> G + Send + Sync + Clone + 'static,
    {
        let (_ordered, ui_items, persisted_expanded) = self.apply_live_tray_entries(raw_items);
        let next_sig = build_tray_ui_sigs(&ui_items);
        {
            let mut sig_guard = self
                .last_tray_ui_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if sig_guard.as_ref() == Some(&next_sig) {
                return false;
            }
            *sig_guard = Some(next_sig);
        }

        let primary_items = ui_items.clone();
        let hook_primary = on_ui_apply.clone();
        self.menubar_handle.update_if(move |state, tx| {
            let _guard = hook_primary();
            if state.tray_items.is_empty()
                && !state.is_tray_dragging()
                && !state.tray_animating()
            {
                state.tray_expanded = persisted_expanded;
            }
            state.set_tray_items_explicit(primary_items);
            if state.tray_animating() || state.tray_peek_animating() {
                tx.wake_after(Duration::ZERO);
            }
            true
        });
        self.wake_menubar_surface();

        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let sec_items = ui_items.clone();
            let hook_sec = on_ui_apply.clone();
            handle.update_if(move |state, tx| {
                let _guard = hook_sec();
                if state.tray_items.is_empty()
                    && !state.is_tray_dragging()
                    && !state.tray_animating()
                {
                    state.tray_expanded = persisted_expanded;
                }
                state.set_tray_items_explicit(sec_items);
                if state.tray_animating() || state.tray_peek_animating() {
                    tx.wake_after(Duration::ZERO);
                }
                true
            });
            wake();
        }
        true
    }

    /// Lock-free notification that the user clicked (left/double/right) a tray icon:
    /// 1. Invokes the installed `TrayTracker` click-clear hook outside any lock so `TrayScanner`
    ///    immediately clears `is_blinking = false` without holding locks across Win32 calls.
    /// 2. Immediately clears `is_blinking = false` in `tray_entries`, updates `last_tray_ui_sig`,
    ///    and wakes all `N` monitors' `MenuBar` instances so any collapsed auto-peeking icon
    ///    retracts smoothly across every display without waiting for the next `120 ms` poll tick.
    pub fn notify_tray_slot_clicked(&self, runtime_id: TrayRuntimeKey, tray_id: &str) -> bool {
        let cb_opt = self
            .tray_click_notify_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cb) = cb_opt {
            cb(runtime_id, tray_id);
        }

        let mut cleared_ids: Vec<String> = Vec::new();
        {
            let mut entries = self
                .tray_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for entry in entries.iter_mut() {
                let matched = (runtime_id.0 != 0 && entry.runtime_key() == runtime_id)
                    || (!tray_id.is_empty() && entry.id == tray_id);
                if matched && entry.is_blinking {
                    entry.is_blinking = false;
                    cleared_ids.push(entry.id.clone());
                }
            }
        }
        if cleared_ids.is_empty() {
            return false;
        }

        {
            let mut sig_guard = self
                .last_tray_ui_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut sigs) = *sig_guard {
                for sig in sigs.iter_mut() {
                    if cleared_ids.iter().any(|id| id == &sig.id) {
                        sig.is_blinking = false;
                    }
                }
            }
        }

        let ids_primary = cleared_ids.clone();
        self.menubar_handle.update_if(move |state, tx| {
            let mut any = false;
            for id in &ids_primary {
                any |= state.clear_tray_item_blinking(id);
            }
            if any && (state.tray_animating() || state.tray_peek_animating()) {
                tx.wake_after(Duration::ZERO);
            }
            any
        });
        self.wake_menubar_surface();

        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let ids_sec = cleared_ids.clone();
            handle.update_if(move |state, tx| {
                let mut any = false;
                for id in &ids_sec {
                    any |= state.clear_tray_item_blinking(id);
                }
                if any && (state.tray_animating() || state.tray_peek_animating()) {
                    tx.wake_after(Duration::ZERO);
                }
                any
            });
            wake();
        }
        true
    }

    /// Commits a completed MenuBar tray drag reorder or cross-divider transfer (`Pinned <->
    /// Collapsible`): atomically persists `%APPDATA%\rune-mac-shell\tray_layout.json` via
    /// `TrayLayoutStore`, updates `TrayTracker`'s in-memory state immediately, asynchronously
    /// syncs Windows registry `IsPromoted` & `UIOrderList`, and mirrors all monitors' MenuBars.
    pub fn commit_tray_reorder(&self, commit: &TrayReorderCommit, source_monitor_id: isize) {
        let live_entries = self
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (collapsible_entries, pinned_entries, ordered) = {
            let mut store = self
                .tray_layout_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.apply_zone_lists(
                &live_entries,
                &commit.collapsible_ids,
                &commit.pinned_ids,
            );
            let partition = store.partition(&live_entries);
            let collapsible = partition.collapsible.clone();
            let pinned = partition.pinned.clone();
            let ordered = partition.into_ordered_entries();
            (collapsible, pinned, ordered)
        };

        if let Some(cb) = self
            .tray_local_layout_sync_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb(&ordered);
        }

        if !self.is_headless {
            let moved_opt = commit
                .crossed_divider
                .then(|| ordered.iter().find(|e| e.id == commit.moved_id))
                .flatten()
                .map(|entry| (entry, commit.to_zone == TrayZone::Pinned));
            sync_notify_icon_layout_async(moved_opt, collapsible_entries, pinned_entries);
        }

        {
            let mut guard = self
                .tray_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = ordered.clone();
        }
        let ui_items = self.icon_store.build_tray_items(&ordered);
        {
            let mut sig_guard = self
                .last_tray_ui_sig
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *sig_guard = Some(build_tray_ui_sigs(&ui_items));
        }
        let primary_id = self.primary_monitor_id();
        self.broadcast_to_all_menubars_if(move |state| {
            let state_eff_mon = if state.monitor_id == 0 {
                primary_id
            } else {
                state.monitor_id
            };
            if source_monitor_id != 0 && state_eff_mon == source_monitor_id {
                return false;
            }
            if state.is_tray_dragging() {
                return false;
            }
            state.set_tray_items_explicit(ui_items.clone());
            true
        });
        self.wake_all_menubar_surfaces();
    }

    /// Persists an explicit `[ ‹ ] / [ › ]` expand/collapse toggle into `tray_layout.json` and
    /// mirrors the expanded state smoothly to all other monitors' MenuBars.
    pub fn set_tray_expanded_from_ui(&self, expanded: bool, source_monitor_id: isize) {
        {
            let mut store = self
                .tray_layout_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.set_expanded(expanded);
        }
        let primary_id = self.primary_monitor_id();
        self.broadcast_to_all_menubars_if_tx(move |state, tx| {
            let state_eff_mon = if state.monitor_id == 0 {
                primary_id
            } else {
                state.monitor_id
            };
            if source_monitor_id != 0 && state_eff_mon == source_monitor_id {
                return false;
            }
            if state.tray_expanded == expanded || state.is_tray_dragging() {
                return false;
            }
            let _ = state.set_tray_expanded_animated(expanded, tx.clock(), false);
            tx.wake_after(Duration::ZERO);
            true
        });
        self.wake_all_menubar_surfaces();
    }

    /// Returns `true` when the active [`UiLocale`] is Simplified Chinese (`ZhCn`).
    #[inline]
    pub fn is_zh(&self) -> bool {
        self.locale_is_zh.load(Ordering::Acquire)
    }

    /// Atomically updates the active [`UiLocale`], persists to `settings.json` (in live mode),
    /// updates `SpotlightIndexer`, and pushes the new locale to `MenuBar`, `Dock`, and `Popover`.
    pub fn set_locale(&self, locale: UiLocale) {
        let is_zh = locale == UiLocale::ZhCn;
        self.locale_is_zh.store(is_zh, Ordering::Release);

        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_language(locale.code())
        {
            eprintln!("[shell-app] ShellSettingsStore::set_language failed: {err}");
        }

        if let Some(ref idx) = self.spotlight_indexer {
            idx.set_locale_is_zh(is_zh);
        }

        let clock_text = format_macos_datetime_localized(is_zh);
        {
            let mut sys = self
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            sys.formatted_datetime = clock_text.clone();
        }

        let clock_sec = clock_text.clone();
        self.broadcast_to_all_menubars(move |state| {
            state.locale = locale;
            state.clock_text = clock_sec.clone();
        });
        self.dock_handle.update(move |state, _| {
            state.set_locale(locale);
        });
        self.popover_handle.update(move |state, _| {
            state.set_locale(locale);
        });
        self.update_apps_launcher(move |state| {
            state.set_locale(locale);
        });
        self.sync_menubar_network_icon();
        self.wake_all_menubar_surfaces();
        self.wake_dock_surface();
    }

    /// Registers one of our 4 own shell window HWNDs so `Window` menu actions never target it.
    pub fn register_own_hwnd(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hwnd);
    }

    /// Removes a released/destroyed shell window HWND from `own_hwnds`.
    pub fn unregister_own_hwnd(&self, hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hwnd);
    }

    /// Records the live top MenuBar window `HWND` and registers it in `own_hwnds`.
    pub fn set_menubar_hwnd(&self, hwnd: isize) {
        self.menubar_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    /// Returns the live top MenuBar window `HWND` (`0` if not yet created / headless).
    #[allow(dead_code)]
    #[inline]
    pub fn menubar_hwnd(&self) -> isize {
        self.menubar_hwnd.load(Ordering::Acquire)
    }

    /// Records the live bottom Dock window `HWND` and registers it in `own_hwnds`.
    pub fn set_dock_hwnd(&self, hwnd: isize) {
        self.dock_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    /// Returns the live bottom Dock window `HWND` (`0` if not yet created / headless).
    #[allow(dead_code)]
    #[inline]
    pub fn dock_hwnd(&self) -> isize {
        self.dock_hwnd.load(Ordering::Acquire)
    }

    /// Atomically publishes whether any `PopoverWindow` (and specifically a Dock-anchored popover)
    /// is currently open so the Dock Peek hysteresis loop never hides an active Dock context menu.
    #[allow(dead_code)]
    #[inline]
    pub fn set_popover_open(&self, open: bool, is_dock_popover: bool) {
        let dock_open = open && is_dock_popover;
        self.popover_open.store(open, Ordering::Release);
        self.dock_popover_open.store(dock_open, Ordering::Release);
        if !self.is_headless {
            DOCK_POPOVER_OPEN_GLOBAL.store(dock_open, Ordering::Release);
        }
    }

    /// Publishes whether the Control Center popover is currently open (read lock-free by the
    /// background MTA media & Volume HUD workers).
    #[inline]
    pub fn set_control_center_open(&self, open: bool) {
        self.is_control_center_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_control_center_open(&self) -> bool {
        self.is_control_center_open.load(Ordering::Acquire)
    }

    /// Publishes whether the standalone MenuBar Network Switcher popover is currently open.
    #[inline]
    pub fn set_network_menu_open(&self, open: bool) {
        self.is_network_menu_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_network_menu_open(&self) -> bool {
        self.is_network_menu_open.load(Ordering::Acquire)
    }

    /// Publishes whether the MenuBar Clock Notification Center popover is currently open.
    #[inline]
    pub fn set_notification_center_open(&self, open: bool) {
        self.is_notification_center_open
            .store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_notification_center_open(&self) -> bool {
        self.is_notification_center_open.load(Ordering::Acquire)
    }

    /// Returns a snapshot of currently expanded Notification Center application group keys.
    pub fn nc_expanded_groups_snapshot(&self) -> Vec<String> {
        self.nc_expanded_groups
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Toggles inline expansion of one Notification Center application group (`+N 个通知` <-> `收起`).
    pub fn toggle_notification_group_expanded(&self, group_key: &str) {
        let trimmed = group_key.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut guard = self
            .nc_expanded_groups
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|k| k == trimmed) {
            guard.remove(pos);
        } else {
            guard.push(trimmed.to_string());
        }
    }

    /// Collapses all expanded Notification Center groups (called when opening fresh or clearing all).
    pub fn clear_notification_expanded_groups(&self) {
        self.nc_expanded_groups
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    fn mark_notification_apps_seen(&self, app_keys: &[String], max_filetime: i64) {
        if self.is_headless || app_keys.is_empty() {
            return;
        }
        let now_ft = current_windows_filetime().max(max_filetime);
        let mut seen = self.badge_seen.lock().unwrap_or_else(|e| e.into_inner());
        for key in app_keys {
            if !key.trim().is_empty() {
                seen.mark_seen(key, now_ft);
            }
        }
    }

    /// Zero-I/O memory fallback resolving an app icon for `item` from already-cached Dock icons
    /// (`dock_fallback_rgba`) or Apps Launcher shortcut icons (`launcher_icons`).
    pub fn resolve_notification_fallback_icon(
        &self,
        item: &crate::os_services::SystemNotificationItem,
    ) -> Option<RgbaImage> {
        if !item.app_id.is_empty()
            && let Some(img) = self.icon_store.dock_fallback_rgba(&item.app_id)
        {
            return Some(img);
        }
        if let Some(ref parent) = item.parent_id
            && !parent.is_empty()
            && let Some(img) = self.icon_store.dock_fallback_rgba(parent)
        {
            return Some(img);
        }

        let dock_entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(matched) = match_dock_entry_for_notification(item, &dock_entries)
            && let Some(img) = self.icon_store.dock_fallback_rgba(&matched.app_id)
        {
            return Some(img);
        }

        if let Some(ref idx) = self.spotlight_indexer {
            let catalog = idx.list_launcher_apps_snapshot();
            if let Some(entry) = match_catalog_entry_for_notification(item, &catalog)
                && let Some((w, h, px)) = self.icon_store.get_cached_launcher_icon(&entry.id)
                && let Some(img) = RgbaImage::new(w, h, px)
            {
                return Some(img);
            }
        }
        None
    }

    /// Single-flight background icon warm-up for notifications whose source app exists in the
    /// Start Menu / Desktop catalog (`spotlight_indexer`) but was not yet decoded into RAM.
    /// Runs strictly off the UI thread and invokes `on_ready()` only when at least one new icon
    /// became available.
    pub fn warm_missing_notification_icons_async(
        self: &Arc<Self>,
        on_ready: impl FnOnce() + Send + 'static,
    ) {
        if self.is_headless {
            return;
        }
        if self
            .nc_icon_warm_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let Some(ref idx) = self.spotlight_indexer else {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        };
        let items = self
            .last_notifications
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .items
            .clone();
        if items.is_empty() {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        }
        let catalog = idx.list_launcher_apps_snapshot();
        if catalog.is_empty() {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        }

        let mut seen_ids = HashSet::new();
        let mut jobs: Vec<(String, Option<PathBuf>, Option<PathBuf>)> = Vec::new();
        for item in &items {
            if item.icon_rgba.is_some() || self.resolve_notification_fallback_icon(item).is_some() {
                continue;
            }
            if let Some(entry) = match_catalog_entry_for_notification(item, &catalog)
                && seen_ids.insert(entry.id.clone())
            {
                jobs.push((
                    entry.id.clone(),
                    entry.icon_path.clone(),
                    entry.launch_path.clone(),
                ));
                if jobs.len() >= 16 {
                    break;
                }
            }
        }
        if jobs.is_empty() {
            self.nc_icon_warm_busy.store(false, Ordering::Release);
            return;
        }

        let rt = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("nc-icon-warm".to_string())
            .spawn(move || {
                struct BusyReset<'a>(&'a AtomicBool);
                impl Drop for BusyReset<'_> {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _reset = BusyReset(&rt.nc_icon_warm_busy);

                let mut decoded_any = false;
                for (entry_id, icon_path, launch_path) in jobs {
                    if rt
                        .icon_store
                        .extract_and_cache_launcher_icon_for_paths(
                            &entry_id,
                            icon_path.as_deref(),
                            launch_path.as_deref(),
                        )
                        .is_some()
                    {
                        decoded_any = true;
                    }
                }
                if decoded_any {
                    on_ready();
                }
            });
    }

    /// Optimistically (`0ms`) removes one notification from `last_notifications` and dispatches
    /// asynchronous MTA removal (`UserNotificationListener::RemoveNotification` + persistent
    /// `NotificationDismissStore`).
    pub fn dismiss_notification(&self, id: u32) {
        let mut seen_keys = Vec::new();
        let mut removed_ft = 0_i64;
        {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for n in &guard.items {
                if n.id == id {
                    removed_ft = removed_ft.max(n.creation_filetime);
                    if !n.app_id.is_empty() {
                        seen_keys.push(n.app_id.clone());
                    }
                    if let Some(ref p) = n.parent_id {
                        seen_keys.push(p.clone());
                    }
                }
            }
            guard.items.retain(|n| n.id != id);
        }
        self.mark_notification_apps_seen(&seen_keys, removed_ft);
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.dismiss_notification_async(id);
        } else {
            crate::os_services::dismiss_system_notification_async(id, |_| {});
        }
    }

    /// Optimistically (`0ms`) clears all notifications belonging to one application `group_key`
    /// and persists group dismissal to `NotificationDismissStore` + WinRT `RemoveNotification`.
    pub fn dismiss_notification_group(&self, group_key: &str) {
        let norm_key = group_key.trim().to_ascii_lowercase();
        if norm_key.is_empty() {
            return;
        }
        let mut ids = Vec::new();
        let mut max_filetime = 0_i64;
        let mut seen_keys = Vec::new();
        {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.items.retain(|n| {
                let item_key = if !n.group_key.trim().is_empty() {
                    n.group_key.trim().to_ascii_lowercase()
                } else {
                    n.app_name.trim().to_ascii_lowercase()
                };
                if item_key == norm_key {
                    ids.push(n.id);
                    max_filetime = max_filetime.max(n.creation_filetime);
                    if !n.app_id.is_empty() {
                        seen_keys.push(n.app_id.clone());
                    }
                    if let Some(ref p) = n.parent_id {
                        seen_keys.push(p.clone());
                    }
                    false
                } else {
                    true
                }
            });
        }
        {
            let mut expanded = self
                .nc_expanded_groups
                .write()
                .unwrap_or_else(|e| e.into_inner());
            expanded.retain(|k| !k.eq_ignore_ascii_case(&norm_key));
        }
        self.mark_notification_apps_seen(&seen_keys, max_filetime);
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.dismiss_notification_group_async(norm_key, ids, max_filetime);
        } else {
            crate::os_services::dismiss_system_notification_group_async(
                norm_key,
                ids,
                max_filetime,
                |_| {},
            );
        }
    }

    /// Optimistically (`0ms`) clears all notifications in `last_notifications` and dispatches
    /// asynchronous MTA clear-all (`RemoveNotification` + `ClearNotifications` + persistent
    /// `NotificationDismissStore` watermark).
    pub fn clear_all_notifications(&self) {
        let (current_ids, max_filetime, seen_keys) = {
            let mut guard = self
                .last_notifications
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let ids: Vec<u32> = guard.items.iter().map(|n| n.id).collect();
            let max_ft = guard
                .items
                .iter()
                .map(|n| n.creation_filetime)
                .max()
                .unwrap_or(0);
            let mut keys = Vec::new();
            for n in &guard.items {
                if !n.app_id.is_empty() {
                    keys.push(n.app_id.clone());
                }
                if let Some(ref p) = n.parent_id {
                    keys.push(p.clone());
                }
            }
            guard.items.clear();
            (ids, max_ft, keys)
        };
        self.clear_notification_expanded_groups();
        self.mark_notification_apps_seen(&seen_keys, max_filetime);
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.clear_all_notifications_async(current_ids, max_filetime);
        } else {
            crate::os_services::clear_all_system_notifications_async(
                current_ids,
                max_filetime,
                |_| {},
            );
        }
    }

    /// Activates the **already-running** source application of notification `id` off the UI thread
    /// and dismisses the clicked notification cleanly — strictly NEVER cold-spawning a new process
    /// when the source program is not currently running (matching native Windows 11 Action Center
    /// behavior for retained historical toasts):
    /// 1. Running app with an open/minimized window (`dock_entries` with live `hwnds`) ->
    ///    for packaged browser/UWP apps with a Toast `launch_arg` / protocol URI, routes the
    ///    payload to the running instance and falls back to focusing `hwnd`; for desktop apps,
    ///    directly restores/focuses `hwnd` (`relaunch_path = None`).
    /// 2. Running app minimized to the System Tray (`tray_entries` with live `hwnd`) ->
    ///    forwards a native tray left-click (`forward_tray_click`) to wake its existing window
    ///    without spawning a duplicate process.
    /// 3. Explicit Windows OS `ms-settings:...` system URI -> opens Settings.
    /// 4. Non-running program (`DismissOnlyNotRunning`) -> dismisses the retained notification
    ///    without launching any new process.
    pub fn activate_notification(&self, id: u32) {
        let item = {
            let guard = self
                .last_notifications
                .read()
                .unwrap_or_else(|e| e.into_inner());
            guard.items.iter().find(|n| n.id == id).cloned()
        };
        let Some(item) = item else {
            return;
        };

        let dock_entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let tray_entries = self
            .tray_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        if let Some(matched_dock) = match_dock_entry_for_notification(&item, &dock_entries) {
            self.mark_notification_apps_seen(
                std::slice::from_ref(&matched_dock.app_id),
                item.creation_filetime,
            );
        }
        let plan = plan_notification_activation(&item, &dock_entries, &tray_entries);
        self.dismiss_notification(id);

        if self.is_headless {
            return;
        }

        match plan {
            NotificationActivatePlan::DismissOnlyNotRunning => {}
            NotificationActivatePlan::OpenSystemSettingsUri(uri) => {
                crate::os_services::thread_pool::submit_mta(move || {
                    let _ = open_settings_uri(&uri);
                });
            }
            NotificationActivatePlan::FocusRunningWindow {
                hwnd,
                deep_link_packaged,
            } => {
                crate::os_services::thread_pool::submit_mta(move || {
                    let raw_hwnd = HWND(hwnd as *mut _);
                    // Guard against the app closing between snapshot and click: never relaunch!
                    if !unsafe { IsWindow(Some(raw_hwnd)) }.as_bool() {
                        return;
                    }
                    if deep_link_packaged
                        && crate::os_services::activate_system_notification_on_mta(&item)
                    {
                        return;
                    }
                    let is_min = unsafe { IsIconic(raw_hwnd) }.as_bool();
                    if is_min {
                        // Pass `None` as relaunch path so a just-exited HWND can never cold-spawn.
                        let _ = restore_or_reopen_hwnd(hwnd, None);
                    } else {
                        let _ = focus_specific_hwnd(hwnd);
                    }
                });
            }
            NotificationActivatePlan::WakeRunningTray(tray) => {
                crate::os_services::thread_pool::submit_mta(move || {
                    let raw_hwnd = HWND(tray.hwnd as *mut _);
                    if !unsafe { IsWindow(Some(raw_hwnd)) }.as_bool() {
                        return;
                    }
                    let _ = forward_tray_click(&tray, TrayClickKind::LeftClick);
                });
            }
        }
    }

    /// Requests the background MTA status worker to refresh WinRT GSMTC media state immediately
    /// without ever blocking the STA UI thread.
    pub fn request_media_refresh(&self) {
        self.media_refresh_requested.store(true, Ordering::Release);
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    #[inline]
    pub fn take_media_refresh_requested(&self) -> bool {
        self.media_refresh_requested.swap(false, Ordering::AcqRel)
    }

    /// Wakes the status worker early (e.g. during shutdown).
    pub fn notify_status_worker(&self) {
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            *woken = true;
            cv.notify_all();
        }
    }

    /// Sleeps up to `timeout` on the status worker `Condvar` until woken by
    /// `request_media_refresh` or `notify_status_worker`.
    pub fn wait_status_tick(&self, timeout: Duration) {
        let (lock, cv) = &*self.status_wake;
        if let Ok(mut woken) = lock.lock() {
            if !*woken {
                let (guard, _) = cv
                    .wait_timeout(woken, timeout)
                    .unwrap_or_else(|e| e.into_inner());
                woken = guard;
            }
            *woken = false;
        }
    }

    /// Schedules or clears the deferred tray-tooltip GPU SwapChain release deadline.
    #[inline]
    pub fn set_tooltip_release_delay(&self, delay_ms: Option<u64>) {
        let deadline = delay_ms
            .map(|d| monotonic_now_ms().saturating_add(d).max(1))
            .unwrap_or(0);
        self.tooltip_release_deadline_ms
            .store(deadline, Ordering::Release);
    }

    /// Returns `true` once when a scheduled deferred tooltip GPU release deadline has elapsed.
    #[inline]
    pub fn take_due_tooltip_release(&self) -> bool {
        let deadline = self.tooltip_release_deadline_ms.load(Ordering::Acquire);
        if deadline == 0 || monotonic_now_ms() < deadline {
            return false;
        }
        self.tooltip_release_deadline_ms
            .compare_exchange(deadline, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Lock-free Dock compositor position & animated horizontal span updates for the autohide poller.
    #[inline]
    pub fn publish_dock_window_pos(&self, pos_px: (i32, i32)) {
        self.dock_window_pos_x_px.store(pos_px.0, Ordering::Relaxed);
        self.dock_window_pos_y_px.store(pos_px.1, Ordering::Relaxed);
    }

    #[inline]
    pub fn dock_window_pos_px(&self) -> (i32, i32) {
        (
            self.dock_window_pos_x_px.load(Ordering::Relaxed),
            self.dock_window_pos_y_px.load(Ordering::Relaxed),
        )
    }

    #[inline]
    pub fn publish_dock_anim_x_span(&self, min_x: f32, max_x: f32) {
        self.dock_anim_x_min_bits
            .store(min_x.to_bits(), Ordering::Relaxed);
        self.dock_anim_x_max_bits
            .store(max_x.to_bits(), Ordering::Relaxed);
        self.dock_anim_valid.store(true, Ordering::Release);
    }

    #[inline]
    pub fn dock_anim_x_span_dip(&self, fallback: DockBoundsDip) -> (f32, f32) {
        if !self.dock_anim_valid.load(Ordering::Acquire) {
            return (fallback.x, fallback.x + fallback.width);
        }
        let min_x = f32::from_bits(self.dock_anim_x_min_bits.load(Ordering::Relaxed));
        let max_x = f32::from_bits(self.dock_anim_x_max_bits.load(Ordering::Relaxed));
        if min_x.is_finite() && max_x.is_finite() && max_x >= min_x {
            (min_x, max_x)
        } else {
            (fallback.x, fallback.x + fallback.width)
        }
    }

    #[inline]
    pub fn dock_hit_contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        let (wx, wy) = self.dock_window_pos_px();
        self.dock_hit_regions
            .contains_point(screen_x - wx, screen_y - wy)
    }

    /// Returns `true` if `desired_click_through` differs from the last applied `WS_EX_TRANSPARENT`
    /// state and records the new state.
    #[inline]
    pub fn should_apply_dock_click_through(&self, desired_click_through: bool) -> bool {
        self.dock_click_through_applied
            .swap(desired_click_through, Ordering::AcqRel)
            != desired_click_through
    }

    /// Stores the latest Dock UI items, non-running recent app IDs, and optional resize layout
    /// for coalesced UI-thread drain.
    pub fn store_pending_dock_items(
        &self,
        resized_layout: Option<ShellWindowLayout>,
        items: Vec<DockItemState>,
        recent_ids: Vec<String>,
    ) {
        let mut guard = self
            .pending_ui_dock_items
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let merged_layout = match guard.take() {
            Some((prev_layout, _, _)) => resized_layout.or(prev_layout),
            None => resized_layout,
        };
        *guard = Some((merged_layout, items, recent_ids));
    }

    pub fn take_pending_dock_items(&self) -> Option<PendingDockUiItems> {
        self.pending_ui_dock_items
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Pre-warms static OS/CPU/RAM/DXGI GPU telemetry off the UI thread.
    pub fn warm_about_pc_cache(&self) {
        let _ = self.about_pc_cache.get_or_init(get_about_pc_summary);
    }

    /// Returns cached About This PC hardware info without blocking the UI thread on DXGI.
    pub fn cached_about_pc_info(&self) -> AboutPcInfo {
        self.about_pc_cache
            .get_or_init(get_about_pc_summary)
            .clone()
    }

    /// Returns `true` if any `PopoverWindow` is currently open.
    #[allow(dead_code)]
    #[inline]
    pub fn is_popover_open(&self) -> bool {
        self.popover_open.load(Ordering::Acquire)
    }

    /// Returns `true` if a Dock-anchored `PopoverWindow` (app or Recycle Bin context menu) is open.
    #[inline]
    pub fn is_dock_popover_open(&self) -> bool {
        self.dock_popover_open.load(Ordering::Acquire)
    }

    /// Marks window state dirty so the read-only Smart Dodge poller refreshes immediately.
    #[inline]
    pub fn mark_window_event_dirty(&self) {
        self.window_event_dirty.store(true, Ordering::Release);
    }

    /// Atomically consumes the window-event dirty flag.
    #[inline]
    pub fn take_window_event_dirty(&self) -> bool {
        self.window_event_dirty.swap(false, Ordering::AcqRel)
    }

    /// Marks display/DPI state dirty so the poller wakes an immediate display check and burst.
    #[inline]
    pub fn mark_display_dirty(&self) {
        self.display_dirty.store(true, Ordering::Release);
    }

    /// Atomically consumes the display-dirty flag.
    #[inline]
    pub fn take_display_dirty(&self) -> bool {
        self.display_dirty.swap(false, Ordering::AcqRel)
    }

    /// Returns a snapshot of all registered own shell window HWNDs.
    pub fn own_hwnds_vec(&self) -> Vec<isize> {
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect()
    }

    /// Returns `true` if `hwnd` belongs to one of our 4 own Rune shell windows.
    pub fn is_own_hwnd(&self, hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        self.own_hwnds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&hwnd)
    }

    /// Updates `active_foreground_hwnd` and `last_target_hwnd` from a [`DockSnapshot`].
    ///
    /// - When a non-shell external manageable window is focused, updates BOTH
    ///   `active_foreground_hwnd = Some(hwnd)` and `last_target_hwnd = Some(hwnd)`.
    /// - When Desktop / taskbar / `0` / ineligible background tool (e.g. `Snow_shot` 0x0 client
    ///   rect or minimized Terminal) is foreground, clears `active_foreground_hwnd = None` while
    ///   preserving `last_target_hwnd` separately.
    /// - When our own shell overlay (`Popover`, `MenuBar`, `Dock`, `Spotlight`, `VolumeHud`) is
    ///   foreground, preserves the tracked target untouched.
    pub fn update_from_snapshot(&self, snap: &DockSnapshot) {
        self.update_foreground_with(snap, is_manageable_foreground_window);
    }

    /// Testable core for [`Self::update_from_snapshot`] allowing deterministic foreground HWND
    /// injection without needing live Win32 `IsWindow` handles.
    pub fn update_foreground_with<F>(&self, snap: &DockSnapshot, is_manageable: F)
    where
        F: Fn(isize) -> bool,
    {
        let fg = snap.foreground.hwnd;
        if fg != 0 && self.is_own_hwnd(fg) {
            return;
        }
        if fg != 0 && is_manageable(fg) {
            self.active_foreground_hwnd.store(fg, Ordering::Release);
            self.last_target_hwnd.store(fg, Ordering::Release);
        } else {
            self.active_foreground_hwnd.store(0, Ordering::Release);
        }
    }

    /// Resolves the MenuBar `(active_app_name, active_window_title)` pair for an incoming
    /// [`shell_win32::ForegroundInfo`]:
    /// - Returns `None` when `snap_fg.hwnd` belongs to one of our own shell overlays (preserving
    ///   the current MenuBar app label while interacting with menus/popovers).
    /// - Returns `Some(("", ""))` when foreground is Desktop (`hwnd == 0`), an ineligible window
    ///   (minimized Terminal, `Snow_shot` 0x0 helper, cloaked/toolwindow/noactivate), or has an
    ///   empty app name — causing MenuBar to cleanly render localized `"桌面"` / `"Desktop"`.
    /// - Returns `Some((app_name, window_title))` for a valid external application window.
    pub fn resolve_menubar_foreground_labels(
        snap_fg: &shell_win32::ForegroundInfo,
        is_own_hwnd: bool,
        is_manageable: bool,
    ) -> Option<(String, String)> {
        if snap_fg.hwnd != 0 && is_own_hwnd {
            return None;
        }
        if snap_fg.hwnd == 0 || !is_manageable || snap_fg.app_name.trim().is_empty() {
            return Some((String::new(), String::new()));
        }
        Some((snap_fg.app_name.clone(), snap_fg.window_title.clone()))
    }

    /// Returns the currently focused external non-shell window HWND (`None` when Desktop,
    /// native taskbar, or no user window is foreground).
    pub fn active_foreground_target_hwnd(&self) -> Option<isize> {
        let active = self.active_foreground_hwnd.load(Ordering::Acquire);
        if active == 0 || self.is_own_hwnd(active) {
            if active != 0 {
                self.active_foreground_hwnd.store(0, Ordering::Release);
            }
            return None;
        }
        if !self.is_headless && !is_manageable_foreground_window(active) {
            self.active_foreground_hwnd.store(0, Ordering::Release);
            return None;
        }
        Some(active)
    }

    /// Updates `active_foreground_hwnd` & `last_target_hwnd` if `hwnd` is a valid, manageable
    /// non-shell application window.
    #[allow(dead_code)]
    pub fn record_external_foreground(&self, hwnd: isize) {
        if hwnd != 0 && !self.is_own_hwnd(hwnd) && is_manageable_foreground_window(hwnd) {
            self.active_foreground_hwnd.store(hwnd, Ordering::Release);
            self.last_target_hwnd.store(hwnd, Ordering::Release);
        }
    }

    /// Returns the best external target HWND for MenuBar `Window` actions (re-validating liveness
    /// and rejecting `Progman` / `WorkerW` / shell surfaces).
    #[allow(dead_code)]
    pub fn target_window_hwnd(&self) -> isize {
        if let Some(active) = self.active_foreground_target_hwnd() {
            return active;
        }
        let recorded = self.last_target_hwnd.load(Ordering::Acquire);
        if recorded != 0 && !self.is_own_hwnd(recorded) && is_manageable_foreground_window(recorded)
        {
            return recorded;
        }
        if recorded != 0 {
            self.last_target_hwnd.store(0, Ordering::Release);
        }
        let fg = get_foreground_info().hwnd;
        if fg != 0 && !self.is_own_hwnd(fg) && is_manageable_foreground_window(fg) {
            self.active_foreground_hwnd.store(fg, Ordering::Release);
            self.last_target_hwnd.store(fg, Ordering::Release);
            return fg;
        }
        0
    }

    /// Installs the `DockCompositorState::set_auto_hidden` synchronization hook.
    pub fn set_dock_autohide_sync(&self, cb: DockAutoHideSyncFn) {
        *self
            .dock_autohide_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `DockCompositorState::reconfigure_layout` synchronization hook so live Dock
    /// sizing / magnification / utility slot changes resize the HWND & `HostBackdrop` immediately.
    pub fn set_dock_layout_reconfigure(&self, cb: DockLayoutReconfigureFn) {
        *self
            .dock_layout_reconfigure_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `WindowTracker::refresh_now` callback once the live tracker starts.
    pub fn set_tracker_refresh(&self, cb: RefreshTrackerFn) {
        *self
            .tracker_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Requests `WindowTracker` to refresh immediately (optionally reloading `PinStore`).
    pub fn request_tracker_refresh(&self, reload_pinned: bool) {
        if let Some(cb) = self
            .tracker_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb(reload_pinned);
        }
    }

    /// Installs the `TrayTracker::refresh_now` callback once the live tray tracker starts.
    pub fn set_tray_refresh(&self, cb: SurfaceWakeFn) {
        *self
            .tray_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the `TrayTracker::apply_local_layout_sync` callback once the live tray tracker starts.
    pub fn set_tray_local_layout_sync(&self, cb: TrayLocalLayoutSyncFn) {
        *self
            .tray_local_layout_sync_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Installs the lock-free `TrayTracker` click-clear hook once the live tray tracker starts.
    pub fn set_tray_click_notify(&self, cb: TrayClickNotifyFn) {
        *self
            .tray_click_notify_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Requests `TrayTracker` to rescan process liveness and tray icons immediately.
    pub fn request_tray_refresh(&self) {
        if let Some(cb) = self
            .tray_refresh_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs the `DockCompositorState::post_state_updated` wakeup hook.
    pub fn set_dock_wake(&self, cb: SurfaceWakeFn) {
        *self
            .dock_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Wakes an idle `0 FPS` Dock window so queued `dock_handle.update(...)` mutations present immediately.
    pub fn wake_dock_surface(&self) {
        if let Some(cb) = self
            .dock_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs the `MenuBarCompositorState::post_state_updated` wakeup hook.
    pub fn set_menubar_wake(&self, cb: SurfaceWakeFn) {
        *self
            .menubar_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Wakes an idle `0 FPS` MenuBar window so queued `menubar_handle.update(...)` mutations present immediately.
    pub fn wake_menubar_surface(&self) {
        if let Some(cb) = self
            .menubar_wake_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Installs a hook notified whenever [`Self::refresh_recycle_bin`] commits a status change
    /// (e.g. refreshing an open `DockRecycleBin` context menu in place).
    pub fn set_recycle_bin_change(&self, cb: SurfaceWakeFn) {
        *self
            .recycle_bin_change_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Applies an already-queried [`RecycleBinStatus`] (from async background `SHQueryRecycleBinW`)
    /// to `last_recycle_status` and updates the Dock Recycle Bin view only when changed, waking
    /// the `0 FPS` Dock window immediately on change.
    pub fn apply_recycle_bin_status(&self, status: RecycleBinStatus) {
        let changed = {
            let mut guard = self
                .last_recycle_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == status {
                false
            } else {
                *guard = status;
                true
            }
        };
        if !changed {
            return;
        }
        let view = self
            .icon_store
            .build_recycle_bin_view(status, self.locale());
        self.dock_handle.update(move |state, _| {
            state.set_recycle_bin(view);
        });
        self.wake_dock_surface();
        if let Some(cb) = self
            .recycle_bin_change_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            cb();
        }
    }

    /// Refreshes `desktop_icons_visible` off the UI startup critical path.
    pub fn sync_desktop_icons_visible_from_os(&self) {
        self.desktop_icons_visible
            .store(are_desktop_icons_visible(), Ordering::Release);
    }

    /// Queries the live Recycle Bin status & updates the Dock Recycle Bin view only when changed,
    /// waking the `0 FPS` Dock window immediately on change.
    pub fn refresh_recycle_bin(&self) {
        self.apply_recycle_bin_status(query_recycle_bin());
    }

    /// Refreshes the Recycle Bin immediately and schedules multi-step follow-up checks (`60ms`,
    /// `180ms`, `450ms`, `900ms`) to catch asynchronous `$Recycle.Bin\$I*` metadata flushes after
    /// `SHFileOperationW` or `SHEmptyRecycleBinW`.
    pub fn refresh_recycle_bin_with_followup(&self) {
        self.refresh_recycle_bin();
        for delay_ms in [60u64, 120, 270, 450] {
            std::thread::sleep(Duration::from_millis(delay_ms));
            self.refresh_recycle_bin();
        }
    }

    /// Toggles Smart Auto-Hide mode on/off, persists to `ShellSettingsStore`, and returns the new state.
    pub fn toggle_dock_auto_hide(&self) -> bool {
        let next = !self.dock_auto_hide_enabled.load(Ordering::Acquire);
        self.dock_auto_hide_enabled.store(next, Ordering::Release);

        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_auto_hide(next)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_auto_hide failed: {err}");
        }

        if !next && !self.dock_dodge_active.load(Ordering::Acquire) {
            self.dock_currently_hidden.store(false, Ordering::Release);
            let sync_cb = self
                .dock_autohide_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            self.dock_handle.update(move |state, _| {
                state.set_auto_hidden(false);
                if let Some(ref cb) = sync_cb {
                    cb(false);
                }
            });
        }
        next
    }

    /// Cleanly restores Explorer & quits the entire multi-window Rune shell.
    pub fn quit_shell(&self) {
        self.shell_quitting.store(true, Ordering::SeqCst);
        self.enforce_menubar_workarea.store(false, Ordering::SeqCst);
        if let Some(flag) = self.workarea_stop_flag() {
            flag.store(true, Ordering::SeqCst);
        }
        if !self.is_headless {
            shell_win32::emergency_restore_all();
        }
        self.menubar_handle.quit();
        self.wake_menubar_surface();
    }

    /// Returns a cloned snapshot of the active 3-tier [`MotionConfig`].
    pub fn current_motion_config(&self) -> MotionConfig {
        self.motion_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns the live effective `Reduce Motion` state (`reduce_motion_override` merged over OS).
    #[inline]
    pub fn effective_reduce_motion(&self) -> bool {
        self.effective_reduce_motion.load(Ordering::Acquire)
    }

    /// Returns the live OS `Reduce Transparency` state (Windows Transparency Effects Off or High Contrast).
    #[inline]
    pub fn effective_reduce_transparency(&self) -> bool {
        self.os_reduce_transparency.load(Ordering::Acquire)
    }

    /// Returns the live `Do Not Disturb` toggle state.
    #[inline]
    pub fn is_do_not_disturb(&self) -> bool {
        self.do_not_disturb.load(Ordering::Acquire)
    }

    /// Sets `Do Not Disturb` and synchronizes `MenuBarState` (all displays) + Control Center if open.
    pub fn set_do_not_disturb(&self, enabled: bool) {
        self.do_not_disturb.store(enabled, Ordering::Release);
        self.broadcast_to_all_menubars_if(move |state| {
            if state.do_not_disturb != enabled {
                state.do_not_disturb = enabled;
                true
            } else {
                false
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content
                && cc.do_not_disturb != enabled
            {
                cc.do_not_disturb = enabled;
                return true;
            }
            false
        });
    }

    /// Flips `Do Not Disturb` and returns the new value.
    pub fn toggle_do_not_disturb(&self) -> bool {
        let next = !self.is_do_not_disturb();
        self.set_do_not_disturb(next);
        next
    }

    /// Synchronizes live `Option/Alt` modifier state into `MenuBarState` (all displays),
    /// `DockState`, and `PopoverState`.
    pub fn set_option_alt_held(&self, held: bool) {
        let prev = self.option_alt_held.swap(held, Ordering::AcqRel);
        if prev == held {
            return;
        }
        self.broadcast_to_all_menubars_if(move |state| {
            if state.option_alt_held != held {
                state.option_alt_held = held;
                true
            } else {
                false
            }
        });
        self.dock_handle.update_if(move |state, _| {
            if state.option_alt_held != held {
                state.option_alt_held = held;
                true
            } else {
                false
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if state.option_alt_held != held {
                state.set_option_alt_held(held);
                true
            } else {
                false
            }
        });
    }

    #[inline]
    pub fn is_option_alt_held(&self) -> bool {
        self.option_alt_held.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_popover_hwnd(&self, hwnd: isize) {
        self.popover_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    #[inline]
    pub fn popover_hwnd(&self) -> isize {
        self.popover_hwnd.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_volume_hud_hwnd(&self, hwnd: isize) {
        self.volume_hud_hwnd.store(hwnd, Ordering::Release);
        self.register_own_hwnd(hwnd);
    }

    #[inline]
    pub fn set_menubar_popover_open(&self, open: bool) {
        self.menubar_popover_open.store(open, Ordering::Release);
    }

    #[inline]
    pub fn is_menubar_popover_open(&self) -> bool {
        self.menubar_popover_open.load(Ordering::Acquire)
    }

    /// Pushes a new [`MotionConfig`] to `ShellRuntime`, `DockState`, `MenuBarState`, and `PopoverState`.
    pub fn apply_motion_config(&self, cfg: MotionConfig) {
        let os_rm = self.os_reduce_motion.load(Ordering::Acquire);
        let effective_rm = cfg.resolve_effective_reduce_motion(os_rm);
        {
            let mut guard = self
                .motion_config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = cfg.clone();
        }
        self.effective_reduce_motion
            .store(effective_rm, Ordering::Release);
        self.recompute_window_animations_disabled();
        self.push_motion_into_windows(cfg, effective_rm);
    }

    /// Updates cached OS `SPI_GETCLIENTAREAANIMATION` (`os_reduce_motion = !enabled`) and
    /// `SPI_GETANIMATION` (`os_min_animate = iMinAnimate != 0`) preferences (`WM_SETTINGCHANGE`,
    /// zero polling), refreshing `are_window_animations_disabled()` and propagating effective
    /// `Reduce Motion` when not overridden.
    pub fn sync_os_animation_settings(&self, os_reduce_motion: bool, os_min_animate: bool) {
        self.os_reduce_motion
            .store(os_reduce_motion, Ordering::Release);
        self.os_min_animate.store(os_min_animate, Ordering::Release);
        let cfg = self.current_motion_config();
        let effective_rm = cfg.resolve_effective_reduce_motion(os_reduce_motion);
        let prev = self
            .effective_reduce_motion
            .swap(effective_rm, Ordering::AcqRel);
        self.recompute_window_animations_disabled();
        if prev != effective_rm {
            self.push_motion_into_windows(cfg, effective_rm);
        }
    }

    /// Updates the cached OS `SPI_GETCLIENTAREAANIMATION` preference (`WM_SETTINGCHANGE`) and
    /// propagates effective `Reduce Motion` when not overridden.
    #[allow(dead_code)]
    pub fn sync_os_reduce_motion(&self, os_reduce_motion: bool) {
        let os_min_animate = self.os_min_animate.load(Ordering::Acquire);
        self.sync_os_animation_settings(os_reduce_motion, os_min_animate);
    }

    /// Updates cached OS `Reduce Transparency` state (`WM_SETTINGCHANGE`) and propagates to all
    /// live shell surfaces (singleton Dock, primary & secondary MenuBars, Popover, Spotlight, Apps Launcher).
    pub fn sync_os_reduce_transparency(&self, reduce_transparency: bool) {
        let prev = self
            .os_reduce_transparency
            .swap(reduce_transparency, Ordering::AcqRel);
        if prev == reduce_transparency {
            return;
        }
        self.dock_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.update_apps_launcher(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.broadcast_to_all_menubars(move |state| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.popover_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.spotlight_handle.update(move |state, _| {
            state.set_reduce_transparency(reduce_transparency);
        });
        self.wake_dock_surface();
    }

    /// Toggles `Reduce Motion` via Control Center Bento tile (`reduce_motion_override = Some(next)`),
    /// persists to `motion_config.json` (in live mode), and returns the new effective state.
    pub fn toggle_reduce_motion_override(&self) -> bool {
        let next = !self.effective_reduce_motion();
        let mut cfg = self.current_motion_config();
        cfg.reduce_motion_override = Some(next);
        if !self.is_headless {
            let path = default_motion_config_path();
            let mtime = persist_motion_config_at(path.as_deref(), &cfg);
            if let Ok(mut guard) = self.motion_config_mtime.lock() {
                *guard = mtime;
            }
            // Drain self-write notification so the next idle check stays zero-I/O.
            if let Ok(mut wguard) = self.motion_config_watcher.lock()
                && let Some(ref mut watcher) = *wguard
            {
                let _ = watcher.take_changed();
            }
        }
        self.apply_motion_config(cfg);
        next
    }

    /// Checks `%APPDATA%\rune-mac-shell\{motion_config.json, settings.json}` via a single zero-I/O
    /// Win32 directory notification handle (`FindFirstChangeNotificationW`) and hot-reloads any
    /// externally edited motion or Dock settings without idle filesystem polling.
    pub fn poll_motion_config_reload(&self) -> bool {
        if self.is_headless {
            return false;
        }
        let Some(motion_path) = default_motion_config_path() else {
            return false;
        };
        if !self.motion_config_watcher_inited.swap(true, Ordering::AcqRel)
            && let Some(dir) = motion_path.parent()
            && let Some(watcher) = DirChangeWatcher::new(dir)
            && let Ok(mut guard) = self.motion_config_watcher.lock()
        {
            *guard = Some(watcher);
        }
        if let Ok(mut guard) = self.motion_config_watcher.lock()
            && let Some(ref mut watcher) = *guard
            && !watcher.take_changed()
        {
            return false;
        }
        let motion_reloaded = self.poll_motion_config_reload_from(&motion_path);
        let settings_path = self
            .settings_store
            .lock()
            .ok()
            .map(|s| s.path().to_path_buf());
        let settings_reloaded = settings_path
            .as_deref()
            .is_some_and(|p| self.poll_settings_reload_from(p));
        motion_reloaded || settings_reloaded
    }

    /// Hot-reloads `settings.json` from `path` when its mtime changes, applying updated v4 Dock
    /// preferences (`show_recents`, `downloads_stack`, `downloads_folder`, `icon_tiles`,
    /// `dock_icon_size_dip`, `dock_magnify_percent`, `dock_auto_hide`) immediately.
    pub fn poll_settings_reload_from(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let changed = {
            let guard = self
                .settings_file_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_none_or(|prev| prev != mtime)
        };
        if !changed {
            return false;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(decoded) = decode_settings_json(&raw) else {
            return false;
        };
        let normalized = decoded.normalized();
        {
            let mut guard = self
                .settings_file_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(mtime);
        }
        if let Ok(mut store) = self.settings_store.lock() {
            *store.settings_mut() = normalized.clone();
        }
        self.apply_live_dock_settings_from_struct(&normalized);
        true
    }

    fn record_self_settings_write(&self) {
        if self.is_headless {
            return;
        }
        if let Ok(store) = self.settings_store.lock()
            && let Ok(meta) = fs::metadata(store.path())
            && let Ok(mtime) = meta.modified()
            && let Ok(mut guard) = self.settings_file_mtime.lock()
        {
            *guard = Some(mtime);
        }
        if let Ok(mut wguard) = self.motion_config_watcher.lock()
            && let Some(ref mut watcher) = *wguard
        {
            let _ = watcher.take_changed();
        }
    }

    pub fn poll_motion_config_reload_from(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let changed = {
            let guard = self
                .motion_config_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_none_or(|prev| prev != mtime)
        };
        if !changed {
            return false;
        }
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(cfg) = MotionConfig::load_from_json_str(&raw) else {
            return false;
        };
        {
            let mut guard = self
                .motion_config_mtime
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(mtime);
        }
        self.apply_motion_config(cfg);
        true
    }

    fn push_motion_into_windows(&self, cfg: MotionConfig, effective_rm: bool) {
        let cfg_dock = cfg.clone();
        self.dock_handle.update(move |state, _| {
            state.set_motion_config(cfg_dock);
            state.set_reduce_motion(effective_rm);
        });
        let cfg_apps = cfg.clone();
        self.update_apps_launcher(move |state| {
            state.set_motion_config(cfg_apps);
            state.set_reduce_motion(effective_rm);
        });
        let cfg_menu = cfg.clone();
        self.broadcast_to_all_menubars(move |state| {
            state.motion_config = cfg_menu.clone();
            state.reduce_motion = effective_rm;
        });
        self.popover_handle.update(move |state, _| {
            state.set_motion_config(cfg);
            state.set_reduce_motion(effective_rm);
            if let shell_ui::PopoverContent::ControlCenter(ref mut cc) = state.content {
                cc.reduce_motion = effective_rm;
            }
        });
    }

    #[inline]
    pub fn set_dock_long_press_consumed(&self, consumed: bool) {
        self.dock_long_press_consumed
            .store(consumed, Ordering::Release);
    }

    #[inline]
    pub fn take_dock_long_press_consumed(&self) -> bool {
        self.dock_long_press_consumed.swap(false, Ordering::AcqRel)
    }

    /// Registers or clears the lock-free [`DockDragCaptureHandle`] obtained from the Dock window's
    /// [`shell_compositor::ClickThroughSubclass`].
    pub fn set_dock_drag_capture_handle(&self, handle: Option<DockDragCaptureHandle>) {
        *self
            .dock_drag_capture_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = handle;
    }

    /// Returns a cloned [`DockDragCaptureHandle`] for controlling Win32 `SetCapture` /
    /// `ReleaseCapture` and cancelling pending `450ms` long-press timers during Dock drags.
    pub fn dock_drag_capture_handle(&self) -> Option<DockDragCaptureHandle> {
        self.dock_drag_capture_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub fn set_dock_drag_active(&self, active: bool) {
        self.dock_drag_active.store(active, Ordering::Release);
    }

    #[inline]
    pub fn is_dock_drag_active(&self) -> bool {
        self.dock_drag_active.load(Ordering::Acquire)
    }

    #[inline]
    pub fn set_dock_drag_click_suppressed(&self, suppressed: bool) {
        self.dock_drag_click_suppressed
            .store(suppressed, Ordering::Release);
    }

    #[inline]
    pub fn take_dock_drag_click_suppressed(&self) -> bool {
        self.dock_drag_click_suppressed
            .swap(false, Ordering::AcqRel)
    }

    /// Looks up a live [`DockAppEntry`] by stable `app_id` (exact match first, then case-insensitive)
    /// so click, context menu, and OLE drop targeting never rely on raw visual slot indices that
    /// shift while `leaving` tombstone slots animate out.
    pub fn find_dock_entry_by_app_id(&self, app_id: &str) -> Option<DockAppEntry> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .find(|e| e.app_id == app_id)
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.app_id.eq_ignore_ascii_case(app_id))
            })
            .cloned()
    }

    /// Commits a pinned Dock drag-reorder (`from_idx -> to_idx`) atomically via [`PinStore::move_pin`],
    /// updates in-memory `dock_entries` immediately, and triggers a `WindowTracker` reload.
    ///
    /// Returns `true` when the pin order changed and persisted to disk.
    pub fn reorder_pinned_dock_app(&self, from_idx: usize, to_idx: usize, _app_id: &str) -> bool {
        let result = {
            let mut store = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.move_pin(from_idx, to_idx)
        };
        match result {
            Ok(true) => {
                let mut entries = self
                    .dock_entries
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                let pinned_len = entries.iter().take_while(|e| e.is_pinned).count();
                if from_idx < pinned_len && to_idx < pinned_len && from_idx != to_idx {
                    let moved = entries.remove(from_idx);
                    entries.insert(to_idx, moved);
                }
                drop(entries);
                self.sync_raw_apps_from_pins();
                self.request_tracker_refresh(true);
                true
            }
            Ok(false) => false,
            Err(err) => {
                eprintln!(
                    "[shell-app] PinStore::move_pin({from_idx}, {to_idx}) failed: {err}"
                );
                self.request_tracker_refresh(true);
                false
            }
        }
    }

    /// Commits a drag-out-above-Dock unpin atomically via [`PinStore::unpin_app`], updates
    /// in-memory `dock_entries` (removing non-running entries or transitioning running entries into
    /// the unpinned zone), pushes the updated live list to `DockState` for smooth `presence -> 0`
    /// collapse, and triggers a `WindowTracker` reload.
    ///
    /// Returns `true` when an entry was removed from persistent pinned storage.
    pub fn unpin_dock_app_from_drag(&self, app_id: &str) -> bool {
        let result = {
            let mut store = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.unpin_app(app_id)
        };
        match result {
            Ok(true) => {
                if is_virtual_apps_launcher_id(app_id) {
                    self.show_apps_launcher.store(false, Ordering::Release);
                    if !self.is_headless
                        && let Ok(mut store) = self.settings_store.lock()
                        && let Err(err) = store.set_show_apps_launcher(false)
                    {
                        eprintln!(
                            "[shell-app] ShellSettingsStore::set_show_apps_launcher(false) failed: {err}"
                        );
                    }
                    self.record_self_settings_write();
                }
                let updated_entries = {
                    let mut entries = self
                        .dock_entries
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(pos) = entries
                        .iter()
                        .position(|e| e.app_id == app_id)
                        .or_else(|| {
                            entries
                                .iter()
                                .position(|e| e.app_id.eq_ignore_ascii_case(app_id))
                        })
                    {
                        let mut entry = entries.remove(pos);
                        if entry.is_running {
                            entry.is_pinned = false;
                            entries.push(entry);
                        }
                    }
                    entries.clone()
                };
                self.sync_raw_apps_from_pins();
                let cur_layout = self.current_dock_layout();
                let cfg = self.current_dock_layout_config(&updated_entries);
                let next_metrics_layout =
                    cur_layout.with_dock_scale_metrics_for_layout(updated_entries.len(), cfg);
                if next_metrics_layout.dock_scale_metrics != cur_layout.dock_scale_metrics
                    || next_metrics_layout.dock_layout_config != cur_layout.dock_layout_config
                {
                    self.update_active_dock_layout(
                        self.active_dock_monitor(),
                        next_metrics_layout,
                    );
                }
                let ui_items = self.build_dock_items_for_entries(&updated_entries);
                let live_hit = Arc::clone(&self.dock_live_hit);
                let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
                self.dock_handle.update(move |state, _| {
                    state.set_items(ui_items);
                    write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
                });
                self.wake_dock_surface();
                self.request_tracker_refresh(true);
                true
            }
            Ok(false) => false,
            Err(err) => {
                eprintln!("[shell-app] PinStore::unpin_app({app_id}) failed: {err}");
                self.request_tracker_refresh(true);
                false
            }
        }
    }

    /// Replaces the backing [`RecentAppStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_recent_store(&self, store: RecentAppStore) {
        *self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Replaces the backing [`IconOverrideStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_icon_override_store(&self, store: IconOverrideStore) {
        *self
            .icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Replaces the backing [`AppsRecentStore`] (useful for temp-dir isolation in unit/integration tests).
    #[allow(dead_code)]
    pub fn set_apps_recent_store(&self, store: AppsRecentStore) {
        *self
            .apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = store;
    }

    /// Binds the dedicated `"apps_launcher"` Rune `AppHandle<AppsLauncherState>` once constructed.
    #[allow(dead_code)]
    pub fn set_apps_launcher_handle(&self, handle: AppHandle<AppsLauncherState>) {
        *self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    /// Installs the UI-thread callback invoked when the `rune:apps` Dock icon is clicked or
    /// right-click `"apps:open"` is dispatched.
    #[allow(dead_code)]
    pub fn set_apps_launcher_toggle(&self, cb: AppsLauncherToggleFn) {
        *self
            .apps_launcher_toggle_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Toggles the floating frosted-glass Apps Launcher centered above the triggering display.
    pub fn toggle_apps_launcher(&self, monitor: Option<MonitorMetrics>) {
        let cb = self
            .apps_launcher_toggle_cb
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(cb) = cb {
            cb(monitor);
        }
    }

    /// Queues a state update onto the `"apps_launcher"` Rune window handle if bound.
    #[allow(dead_code)]
    pub fn update_apps_launcher<F>(&self, f: F)
    where
        F: FnOnce(&mut AppsLauncherState) + Send + 'static,
    {
        let handle = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(h) = handle {
            h.update(move |state, _| f(state));
        }
    }

    #[allow(dead_code)]
    pub fn open_apps_launcher_window(&self) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn open_apps_launcher_window_at(&self, pos_px: (i32, i32)) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.set_position(pos_px);
            h.open();
        }
    }

    #[allow(dead_code)]
    pub fn hide_apps_launcher_window(&self) {
        if let Some(h) = self
            .apps_launcher_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            h.hide();
        }
    }

    /// Returns a cloned snapshot of recently launched Apps Launcher records (MRU, max 6).
    #[allow(dead_code)]
    pub fn apps_recent_records(&self) -> Vec<AppsRecentRecord> {
        self.apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .items()
            .to_vec()
    }

    /// Records a newly launched application in `apps_recent.json` (atomic write strictly on launch).
    #[allow(dead_code)]
    pub fn record_apps_launcher_launch(&self, record: AppsRecentRecord) {
        let mut store = self
            .apps_recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(err) = store.record_launch(record) {
            eprintln!("[shell-app] AppsRecentStore::record_launch failed: {err}");
        }
    }

    /// Returns the normalized lowercase set of currently pinned app IDs and launch paths so Apps
    /// Launcher tile badges stay synchronized with `PinStore`.
    #[allow(dead_code)]
    pub fn pinned_app_id_set(&self) -> HashSet<String> {
        let store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
        let mut set = HashSet::new();
        for p in store.pins() {
            let id_key = p.app_id.trim().to_ascii_lowercase();
            if !id_key.is_empty() {
                set.insert(id_key);
            }
            let lp_key = p.launch_path.to_string_lossy().trim().to_ascii_lowercase();
            if !lp_key.is_empty() {
                set.insert(lp_key);
            }
        }
        set
    }

    /// Rebuilds the pinned prefix of `raw_tracker_apps` from `PinStore` so immediate pin/unpin
    /// edits reflect in `rebuild_and_push_dock_items` even before `WindowTracker` rescans.
    pub fn sync_raw_apps_from_pins(&self) {
        let pins = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins()
            .to_vec();
        let mut raw = self
            .raw_tracker_apps
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let old_by_id: HashMap<String, DockAppEntry> = raw
            .iter()
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();
        let mut pinned_keys = HashSet::new();
        let mut next: Vec<DockAppEntry> = Vec::with_capacity(pins.len() + raw.len());
        for p in &pins {
            let key = p.app_id.trim().to_ascii_lowercase();
            pinned_keys.insert(key.clone());
            if let Some(mut existing) = old_by_id.get(&key).cloned() {
                existing.is_pinned = true;
                next.push(existing);
            } else {
                next.push(DockAppEntry {
                    app_id: p.app_id.clone(),
                    title: p.title.clone(),
                    exe_path: p.exe_path.clone(),
                    launch_path: Some(p.launch_path.clone()),
                    hwnds: Vec::new(),
                    windows: Vec::new(),
                    is_pinned: true,
                    is_running: false,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                });
            }
        }
        for e in raw.iter() {
            let key = e.app_id.trim().to_ascii_lowercase();
            if !pinned_keys.contains(&key) && e.is_running {
                let mut unpinned = e.clone();
                unpinned.is_pinned = false;
                next.push(unpinned);
            }
        }
        *raw = next;
    }

    /// Pins an application from the Apps Launcher context menu atomically into `PinStore`,
    /// prunes matching Recents, refreshes primary + secondary Docks, and leaves Apps Launcher open.
    #[allow(dead_code)]
    pub fn pin_app_from_apps_launcher(&self, pin: PinnedShortcut) -> bool {
        let changed = {
            let mut store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            store.pin_app(pin).unwrap_or(false)
        };
        if changed {
            self.prune_recents_matching_pins();
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
        changed
    }

    /// Unpins an application from the Apps Launcher context menu atomically from `PinStore` and
    /// refreshes primary + secondary Docks live without closing Apps Launcher.
    #[allow(dead_code)]
    pub fn unpin_app_from_apps_launcher(
        &self,
        app_id: &str,
        launch_path: Option<&Path>,
    ) -> bool {
        let removed = {
            let mut store = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            let mut did = store.unpin_app(app_id).unwrap_or(false);
            if !did
                && let Some(lp) = launch_path
                && let Some(matched_id) = store
                    .pins()
                    .iter()
                    .find(|p| p.launch_path.to_string_lossy().eq_ignore_ascii_case(&lp.to_string_lossy()))
                    .map(|p| p.app_id.clone())
            {
                did = store.unpin_app(&matched_id).unwrap_or(false);
            }
            did
        };
        if removed {
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
        removed
    }

    #[inline]
    pub fn show_apps_launcher_enabled(&self) -> bool {
        self.show_apps_launcher.load(Ordering::Acquire)
    }

    /// Toggles the virtual `rune:apps` pinned Dock icon, updates `PinStore` & `settings.json`,
    /// and refreshes primary + secondary Docks immediately.
    pub fn set_show_apps_launcher(&self, enabled: bool) {
        self.show_apps_launcher.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_show_apps_launcher(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_show_apps_launcher failed: {err}");
        }
        self.record_self_settings_write();
        let locale = self.locale();
        let pin_changed = {
            let mut pins = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
            sync_apps_launcher_pin(&mut pins, enabled, locale)
        };
        if pin_changed {
            self.sync_raw_apps_from_pins();
            self.rebuild_and_push_dock_items();
            self.request_tracker_refresh(true);
        }
    }

    #[inline]
    pub fn separate_spaces_enabled(&self) -> bool {
        self.separate_spaces.load(Ordering::Acquire)
    }

    /// Toggles macOS "Displays have separate Spaces" cross-monitor bottom-edge Dock migration,
    /// persists to `settings.json`, and schedules multi-monitor reconciliation.
    pub fn set_separate_spaces_enabled(&self, enabled: bool) {
        self.separate_spaces.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_separate_spaces(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_separate_spaces failed: {err}");
        }
        self.record_self_settings_write();
        self.mark_display_dirty();
        self.schedule_multi_monitor_reconcile_immediate();
    }

    /// Returns the configured [`DockEdge`] screen anchor (`Bottom`, `Left`, or `Right`).
    pub fn dock_position(&self) -> DockEdge {
        *self
            .dock_position
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Updates [`DockEdge`], persists to `settings.json`, and triggers display reconciliation.
    #[allow(dead_code)]
    pub fn set_dock_position(&self, edge: DockEdge) {
        *self
            .dock_position
            .write()
            .unwrap_or_else(|e| e.into_inner()) = edge;
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_position(edge)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_position failed: {err}");
        }
        self.record_self_settings_write();
        self.mark_display_dirty();
        self.schedule_multi_monitor_reconcile_immediate();
    }

    /// Schedules a `400 ms` debounced multi-monitor MenuBar / topology reconciliation on the STA UI thread.
    #[allow(dead_code)]
    pub fn schedule_multi_monitor_reconcile(&self) {
        self.schedule_multi_monitor_reconcile_at(monotonic_now_ms());
    }

    /// Deterministic timestamped variant of [`Self::schedule_multi_monitor_reconcile`].
    pub fn schedule_multi_monitor_reconcile_at(&self, now_ms: u64) {
        let due = now_ms
            .saturating_add(crate::multi_monitor::MULTI_MONITOR_RECONCILE_DEBOUNCE_MS)
            .max(1);
        self.multi_monitor_reconcile_due_ms
            .store(due, Ordering::Release);
        self.dock_handle.wake();
        self.wake_dock_surface();
    }

    /// Schedules an immediate multi-monitor reconciliation on the STA UI thread.
    pub fn schedule_multi_monitor_reconcile_immediate(&self) {
        self.multi_monitor_reconcile_due_ms
            .store(1, Ordering::Release);
        self.dock_handle.wake();
        self.wake_dock_surface();
    }

    /// Returns `true` when multi-monitor reconciliation is pending or due.
    #[allow(dead_code)]
    #[inline]
    pub fn has_pending_multi_monitor_reconcile(&self) -> bool {
        self.multi_monitor_reconcile_due_ms.load(Ordering::Acquire) != 0
    }

    /// Non-consuming check returning `true` once a scheduled multi-monitor reconciliation deadline
    /// has elapsed at `now_ms`.
    #[allow(dead_code)]
    #[inline]
    pub fn has_due_multi_monitor_reconcile(&self, now_ms: u64) -> bool {
        let due = self.multi_monitor_reconcile_due_ms.load(Ordering::Acquire);
        due != 0 && now_ms >= due
    }

    /// Atomically consumes a due multi-monitor reconciliation deadline at `now_ms`.
    #[allow(dead_code)]
    pub fn take_due_multi_monitor_reconcile(&self, now_ms: u64) -> bool {
        let due = self.multi_monitor_reconcile_due_ms.load(Ordering::Acquire);
        if due == 0 || now_ms < due {
            return false;
        }
        self.multi_monitor_reconcile_due_ms
            .compare_exchange(due, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Registers a non-primary `MenuBar`'s `AppHandle<MenuBarState>`, wakeup hook, and HWND.
    #[allow(dead_code)]
    pub fn register_secondary_menubar_handle(
        &self,
        hmonitor: isize,
        handle: AppHandle<MenuBarState>,
        wake: SurfaceWakeFn,
        hwnd: isize,
    ) {
        self.secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(hmonitor, (handle, wake, hwnd));
    }

    /// Updates the live HWND associated with an already-registered secondary `MenuBar`.
    #[allow(dead_code)]
    pub fn set_secondary_menubar_hwnd(&self, hmonitor: isize, hwnd: isize) {
        if let Some(entry) = self
            .secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&hmonitor)
        {
            entry.2 = hwnd;
        }
    }

    /// Unregisters a torn-down non-primary `MenuBar` handle.
    #[allow(dead_code)]
    pub fn unregister_secondary_menubar_handle(&self, hmonitor: isize) {
        self.secondary_menubar_handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hmonitor);
    }

    /// Returns the number of registered non-primary `MenuBar` instances.
    #[inline]
    pub fn secondary_menubar_count(&self) -> usize {
        self.secondary_menubar_handles
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Resolves the live `MenuBar` HWND owning `monitor_id`, defaulting to primary [`Self::menubar_hwnd`].
    pub fn menubar_hwnd_for_monitor(&self, monitor_id: isize) -> isize {
        if monitor_id != 0 && monitor_id != self.primary_monitor_id.load(Ordering::Acquire) {
            let guard = self
                .secondary_menubar_handles
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((_, _, hwnd)) = guard.get(&monitor_id)
                && *hwnd != 0
            {
                return *hwnd;
            }
        }
        self.menubar_hwnd()
    }

    /// Returns `(hmonitor, menubar_hwnd)` for the primary `MenuBar` and every registered
    /// non-primary `MenuBar` whose HWND is live (`!= 0`), used by multi-monitor `HWND_TOPMOST`
    /// keep-alive sweeps so all `N` displays stay above maximized windows.
    pub fn all_menubar_hwnds_with_monitors(&self) -> Vec<(isize, isize)> {
        let mut out = Vec::new();
        let primary_hwnd = self.menubar_hwnd();
        if primary_hwnd != 0 {
            out.push((self.primary_monitor_id(), primary_hwnd));
        }
        let guard = self
            .secondary_menubar_handles
            .read()
            .unwrap_or_else(|e| e.into_inner());
        for (&hmon, (_, _, hwnd)) in guard.iter() {
            if *hwnd != 0 {
                out.push((hmon, *hwnd));
            }
        }
        out
    }

    /// Returns current runtime surface cardinality (`dock_surfaces == 1`, `menubar_surfaces == N`).
    #[allow(dead_code)]
    pub fn surface_counts(&self) -> MultiMonitorSurfaceCounts {
        MultiMonitorSurfaceCounts {
            dock_surfaces: 1,
            menubar_surfaces: 1 + self.secondary_menubar_count(),
        }
    }

    fn snapshot_secondary_menubar_handles(
        &self,
    ) -> Vec<(isize, AppHandle<MenuBarState>, SurfaceWakeFn, isize)> {
        self.secondary_menubar_handles
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(&hmon, (handle, wake, hwnd))| (hmon, handle.clone(), Arc::clone(wake), *hwnd))
            .collect()
    }

    /// Wakes the primary and all non-primary `MenuBar` surfaces.
    pub fn wake_all_menubar_surfaces(&self) {
        self.wake_menubar_surface();
        for (_, _, wake, _) in self.snapshot_secondary_menubar_handles() {
            wake();
        }
    }

    /// Updates `active_focus_monitor` and smoothly sets active (`1.0`) vs inactive (`0.55`)
    /// foreground legibility across all primary and non-primary `MenuBar`s.
    pub fn set_active_focus_monitor(&self, hmonitor: isize) {
        if hmonitor == 0 {
            return;
        }
        let prev = self.active_focus_monitor.swap(hmonitor, Ordering::AcqRel);
        if prev == hmonitor {
            return;
        }
        let primary_id = self.primary_monitor_id.load(Ordering::Acquire);
        let primary_active = primary_id == 0 || hmonitor == primary_id;
        self.menubar_handle.update_if(move |state, tx| {
            let mut dirty = false;
            if state.monitor_id != primary_id {
                state.monitor_id = primary_id;
                dirty = true;
            }
            if state.is_active_monitor != primary_active {
                state.set_active_monitor(primary_active);
                if state.focus_alpha_animating() {
                    tx.wake_after(Duration::ZERO);
                }
                dirty = true;
            }
            dirty
        });
        self.wake_menubar_surface();
        for (sec_hmon, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let sec_active = sec_hmon == hmonitor;
            handle.update_if(move |state, tx| {
                let mut dirty = false;
                if state.monitor_id != sec_hmon {
                    state.monitor_id = sec_hmon;
                    dirty = true;
                }
                if state.is_active_monitor != sec_active {
                    state.set_active_monitor(sec_active);
                    if state.focus_alpha_animating() {
                        tx.wake_after(Duration::ZERO);
                    }
                    dirty = true;
                }
                dirty
            });
            wake();
        }
    }

    /// Applies `f` across the primary `MenuBar` and all secondary `MenuBar`s.
    pub fn broadcast_to_all_menubars<F>(&self, f: F)
    where
        F: FnMut(&mut MenuBarState) + Send + Sync + Clone + 'static,
    {
        let mut f_primary = f.clone();
        self.menubar_handle.update(move |state, _| {
            f_primary(state);
        });
        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let mut f_sec = f.clone();
            handle.update(move |state, _| {
                f_sec(state);
            });
            wake();
        }
        self.wake_menubar_surface();
    }

    /// Conditionally applies `f` across the primary `MenuBar` and all secondary `MenuBar`s.
    pub fn broadcast_to_all_menubars_if<F>(&self, f: F)
    where
        F: FnMut(&mut MenuBarState) -> bool + Send + Sync + Clone + 'static,
    {
        let mut f_primary = f.clone();
        self.menubar_handle
            .update_if(move |state, _| f_primary(state));
        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let mut f_sec = f.clone();
            handle.update_if(move |state, _| f_sec(state));
            wake();
        }
    }

    /// Conditionally applies `f(state, tx)` across the primary `MenuBar` and all secondary `MenuBar`s.
    pub fn broadcast_to_all_menubars_if_tx<F>(&self, f: F)
    where
        F: FnMut(&mut MenuBarState, &mut Tx) -> bool + Send + Sync + Clone + 'static,
    {
        let mut f_primary = f.clone();
        self.menubar_handle
            .update_if(move |state, tx| f_primary(state, tx));
        for (_, handle, wake, _) in self.snapshot_secondary_menubar_handles() {
            let mut f_sec = f.clone();
            handle.update_if(move |state, tx| f_sec(state, tx));
            wake();
        }
    }

    /// Ensures the inactive dimming constant stays aligned with `shell-ui`.
    #[allow(dead_code)]
    #[inline]
    pub const fn menubar_inactive_alpha() -> f32 {
        MENUBAR_INACTIVE_FOREGROUND_ALPHA
    }

    /// Allocates a new monotonically increasing Window Fan thumbnail request ID.
    pub fn next_fan_request_id(&self) -> u64 {
        self.fan_request_id
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    /// Invalidates all in-flight Window Fan thumbnail requests by advancing the monotonic ID.
    pub fn invalidate_fan_requests(&self) -> u64 {
        self.next_fan_request_id()
    }

    /// Returns the latest active Window Fan thumbnail request ID.
    #[inline]
    pub fn current_fan_request_id(&self) -> u64 {
        self.fan_request_id.load(Ordering::Acquire)
    }

    /// Advances the Window Fan hover-dwell & seam-crossing state machine.
    #[allow(dead_code)]
    pub fn tick_window_fan(&self, input: WindowFanTickInput) -> WindowFanAction {
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tick(input)
    }

    /// Records that a Window Fan has opened for `(monitor_hmonitor, app_id)`.
    pub fn mark_window_fan_opened(&self, monitor_hmonitor: isize, app_id: String) {
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mark_opened(monitor_hmonitor, app_id);
    }

    /// Dismisses any active Window Fan visit, advances `fan_request_id` to cancel stale background
    /// thumbnail jobs, and suppresses reopening while the pointer stays stationary on that icon.
    pub fn dismiss_window_fan_visit(&self) {
        let _ = self.invalidate_fan_requests();
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dismiss_and_suppress_visit();
    }

    /// Returns `(monitor_hmonitor, app_id)` if a Window Fan is currently active.
    #[allow(dead_code)]
    pub fn active_window_fan_target(&self) -> Option<(isize, String)> {
        self.window_fan_machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_fan()
            .map(|(h, id)| (h, id.to_string()))
    }

    #[inline]
    pub fn show_recents_enabled(&self) -> bool {
        self.show_recents.load(Ordering::Acquire)
    }

    #[inline]
    pub fn downloads_stack_enabled(&self) -> bool {
        self.downloads_stack.load(Ordering::Acquire)
    }

    pub fn downloads_folder_override(&self) -> Option<String> {
        self.downloads_folder
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[inline]
    pub fn icon_tiles_enabled(&self) -> bool {
        self.icon_tiles.load(Ordering::Acquire)
    }

    #[inline]
    pub fn dock_icon_size_dip(&self) -> u32 {
        self.dock_icon_size_dip
            .load(Ordering::Acquire)
            .clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP)
    }

    #[inline]
    pub fn dock_magnify_percent(&self) -> u32 {
        self.dock_magnify_percent
            .load(Ordering::Acquire)
            .clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT)
    }

    #[allow(dead_code)]
    #[inline]
    pub fn use_dark_running_dots(&self) -> bool {
        self.use_dark_running_dots.load(Ordering::Acquire)
    }

    /// Builds the active three-zone [`DockLayoutConfig`] for `entries` and current Dock preferences.
    pub fn current_dock_layout_config(&self, entries: &[DockAppEntry]) -> DockLayoutConfig {
        let pinned_count = entries.iter().filter(|e| e.is_pinned).count();
        let trailing_utility_count = if self.downloads_stack_enabled() { 2 } else { 1 };
        DockLayoutConfig {
            base_icon_dip: self.dock_icon_size_dip() as f32,
            max_scale: (self.dock_magnify_percent() as f32) / 100.0,
            pinned_count,
            trailing_utility_count,
        }
        .normalized()
    }

    /// Builds [`DockItemState`] items honoring the live `icon_tiles` flag and [`IconOverrideStore`].
    pub fn build_dock_items_for_entries(&self, entries: &[DockAppEntry]) -> Vec<DockItemState> {
        let icon_tiles = self.icon_tiles_enabled();
        let overrides = self
            .icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.icon_store
            .build_dock_items_with_options(entries, icon_tiles, Some(&overrides))
    }

    /// Builds the live [`DownloadsStackViewState`] matching `downloads_stack` / `downloads_folder`
    /// and the current UI locale.
    pub fn build_current_downloads_stack_view(&self) -> DownloadsStackViewState {
        let enabled = self.downloads_stack_enabled();
        let folder = if enabled {
            let override_path = self.downloads_folder_override();
            resolve_downloads_folder(override_path.as_deref())
        } else {
            None
        };
        self.icon_store
            .build_downloads_stack_view(enabled, folder.as_deref(), self.locale())
    }

    /// Processes a raw `WindowTracker` app list (`[Pinned..., UnpinnedRunning...]`), records any
    /// newly quit unpinned apps into [`RecentAppStore`] when `show_recents` is enabled, and
    /// composes the three-zone Dock list (`Pinned` | `Recent (in-place promoted) + Running`) plus
    /// the list of non-running recent `app_id`s for `DockState::set_recent_app_ids`.
    pub fn process_tracker_apps_with_recents(
        &self,
        raw_apps: &[DockAppEntry],
    ) -> (Vec<DockAppEntry>, Vec<String>) {
        let current_unpinned_running: HashMap<String, DockAppEntry> = raw_apps
            .iter()
            .filter(|e| !e.is_pinned && e.is_running)
            .map(|e| (e.app_id.trim().to_ascii_lowercase(), e.clone()))
            .collect();

        let newly_quit: Vec<DockAppEntry> = {
            let mut prev = self
                .prev_unpinned_running
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let quit: Vec<DockAppEntry> = prev
                .iter()
                .filter(|(key, _)| !current_unpinned_running.contains_key(*key))
                .map(|(_, entry)| entry.clone())
                .collect();
            *prev = current_unpinned_running;
            quit
        };

        if !newly_quit.is_empty() && self.show_recents_enabled() {
            let pins_snapshot = self
                .pin_store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pins()
                .to_vec();
            let mut rstore = self
                .recent_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for entry in newly_quit {
                if entry.launch_path.is_none() && entry.exe_path.is_none() {
                    continue;
                }
                let record = RecentAppRecord {
                    app_id: entry.app_id,
                    title: entry.title,
                    exe_path: entry.exe_path,
                    launch_path: entry.launch_path,
                };
                if let Err(err) = rstore.record_quit(record, &pins_snapshot) {
                    eprintln!("[shell-app] RecentAppStore::record_quit failed: {err}");
                }
            }
        }

        {
            let mut raw_guard = self
                .raw_tracker_apps
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *raw_guard = raw_apps.to_vec();
        }

        self.compose_dock_entries_with_recents(raw_apps)
    }

    /// Composes effective Dock app entries from raw `WindowTracker` entries and persisted
    /// [`RecentAppStore`] entries:
    /// - Pinned slots stay invariant at `0..pinned_count`.
    /// - When `show_recents` is enabled, up to 3 non-pinned recent apps sit immediately after
    ///   pinned slots; if a recent app is currently running, its live [`DockAppEntry`] occupies
    ///   that exact recent slot in place (zero slot jump, zero duplicate).
    /// - Remaining unpinned running apps follow in their exact monotonic `first_seen_seq` order.
    pub fn compose_dock_entries_with_recents(
        &self,
        raw_apps: &[DockAppEntry],
    ) -> (Vec<DockAppEntry>, Vec<String>) {
        if !self.show_recents_enabled() {
            return (raw_apps.to_vec(), Vec::new());
        }
        let recents: Vec<RecentAppRecord> = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recents()
            .iter()
            .take(MAX_RECENT_APPS)
            .cloned()
            .collect();
        if recents.is_empty() {
            return (raw_apps.to_vec(), Vec::new());
        }

        let norm_id = |s: &str| s.trim().to_ascii_lowercase();
        let norm_exe = |p: Option<&Path>| {
            p.map(|path| path.to_string_lossy().trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
        };

        let mut pinned_entries: Vec<DockAppEntry> = Vec::new();
        let mut unpinned_running: Vec<DockAppEntry> = Vec::new();
        for app in raw_apps {
            if app.is_pinned {
                pinned_entries.push(app.clone());
            } else {
                unpinned_running.push(app.clone());
            }
        }

        let mut consumed = vec![false; unpinned_running.len()];
        let mut zone2: Vec<DockAppEntry> = Vec::with_capacity(recents.len() + unpinned_running.len());
        let mut non_running_recent_ids: Vec<String> = Vec::new();

        for rec in recents {
            let rec_id = norm_id(&rec.app_id);
            if rec_id.is_empty() {
                continue;
            }
            let rec_exe = norm_exe(rec.exe_path.as_deref());
            let already_pinned = pinned_entries.iter().any(|pe| {
                norm_id(&pe.app_id) == rec_id
                    || (!rec_id.contains("::profile=")
                        && rec_exe.is_some()
                        && norm_exe(pe.exe_path.as_deref()) == rec_exe)
            });
            if already_pinned {
                continue;
            }

            if let Some(pos) = unpinned_running.iter().enumerate().find_map(|(i, running)| {
                if consumed[i] {
                    return None;
                }
                let id_hit = norm_id(&running.app_id) == rec_id;
                let exe_hit = !rec_id.contains("::profile=")
                    && rec_exe.is_some()
                    && norm_exe(running.exe_path.as_deref()) == rec_exe;
                (id_hit || exe_hit).then_some(i)
            }) {
                consumed[pos] = true;
                zone2.push(unpinned_running[pos].clone());
            } else {
                non_running_recent_ids.push(rec.app_id.clone());
                zone2.push(DockAppEntry {
                    app_id: rec.app_id,
                    title: rec.title,
                    exe_path: rec.exe_path,
                    launch_path: rec.launch_path,
                    hwnds: Vec::new(),
                    windows: Vec::new(),
                    is_pinned: false,
                    is_running: false,
                    is_active: false,
                    is_flashing: false,
                    unread_count: 0,
                    first_seen_seq: 0,
                });
            }
        }

        for (i, app) in unpinned_running.into_iter().enumerate() {
            if !consumed[i] {
                zone2.push(app);
            }
        }

        pinned_entries.extend(zone2);
        (pinned_entries, non_running_recent_ids)
    }

    /// Returns `true` if `app_id` is currently displayed as a non-running Recent App slot.
    pub fn is_recent_non_running_app(&self, app_id: &str) -> bool {
        if !self.show_recents_enabled() {
            return false;
        }
        let target = app_id.trim().to_ascii_lowercase();
        if target.is_empty() {
            return false;
        }
        let in_recents = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .recents()
            .iter()
            .any(|r| r.app_id.trim().to_ascii_lowercase() == target);
        if !in_recents {
            return false;
        }
        self.find_dock_entry_by_app_id(app_id)
            .is_some_and(|e| !e.is_pinned && !e.is_running)
    }

    /// Removes `app_id` from [`RecentAppStore`] atomically and refreshes the Dock immediately.
    pub fn remove_recent_app(&self, app_id: &str) -> bool {
        let removed = {
            let mut store = self
                .recent_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.remove(app_id) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[shell-app] RecentAppStore::remove({app_id}) failed: {err}");
                    false
                }
            }
        };
        if removed {
            self.rebuild_and_push_dock_items();
        }
        removed
    }

    /// Removes any recent entries matching currently pinned apps (called after `PinStore::pin_app`).
    pub fn prune_recents_matching_pins(&self) {
        let pins = self
            .pin_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pins()
            .to_vec();
        let mut store = self
            .recent_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Err(err) = store.prune_pinned(&pins) {
            eprintln!("[shell-app] RecentAppStore::prune_pinned failed: {err}");
        }
    }

    /// Returns `true` if `app_id` has an active custom icon override in [`IconOverrideStore`].
    pub fn has_custom_icon_override(&self, app_id: &str) -> bool {
        self.icon_override_store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(app_id)
    }

    /// Persists a user-selected custom icon override for `app_id`, invalidates the cached Dock
    /// texture, and hot-reloads the Dock icon immediately.
    pub fn apply_custom_icon_override(&self, app_id: &str, icon_path: PathBuf) -> bool {
        let changed = {
            let mut store = self
                .icon_override_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.set_override(app_id, icon_path) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("[shell-app] IconOverrideStore::set_override({app_id}) failed: {err}");
                    return false;
                }
            }
        };
        self.icon_store.invalidate_dock_icon(app_id);
        self.rebuild_and_push_dock_items();
        changed || self.has_custom_icon_override(app_id)
    }

    /// Removes any persisted custom icon override for `app_id`, invalidates the cached texture,
    /// and restores the default extracted Dock icon immediately.
    pub fn reset_custom_icon_override(&self, app_id: &str) -> bool {
        let removed = {
            let mut store = self
                .icon_override_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match store.remove_override(app_id) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!(
                        "[shell-app] IconOverrideStore::remove_override({app_id}) failed: {err}"
                    );
                    false
                }
            }
        };
        if removed {
            self.icon_store.invalidate_dock_icon(app_id);
            self.rebuild_and_push_dock_items();
        }
        removed
    }

    /// Toggles Recent Apps display, persists to `settings.json`, and updates the Dock immediately.
    pub fn set_show_recents(&self, enabled: bool) {
        self.show_recents.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_show_recents(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_show_recents failed: {err}");
        }
        self.record_self_settings_write();
        self.rebuild_and_push_dock_items();
    }

    /// Toggles Downloads Stack visibility left of Recycle Bin, persists to `settings.json`, and
    /// updates layout / `DockState` immediately.
    pub fn set_downloads_stack_enabled(&self, enabled: bool) {
        self.downloads_stack.store(enabled, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_downloads_stack(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_downloads_stack failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Toggles offline `n = 4.0` squircle icon tile normalization, persists to `settings.json`,
    /// invalidates all cached Dock icon textures, and hot-reloads them immediately.
    pub fn set_icon_tiles_enabled(&self, enabled: bool) {
        let prev = self.icon_tiles.swap(enabled, Ordering::AcqRel);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_icon_tiles(enabled)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_icon_tiles failed: {err}");
        }
        self.record_self_settings_write();
        if prev != enabled {
            self.icon_store.invalidate_all_dock_icons();
            self.rebuild_and_push_dock_items();
        }
    }

    /// Updates configured resting Dock icon size (`32..=72 DIP`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout`, `DockState`, `HostBackdropController`, and hit regions live.
    pub fn set_dock_icon_size_dip(&self, size_dip: u32) {
        let clamped = size_dip.clamp(MIN_DOCK_ICON_SIZE_DIP, MAX_DOCK_ICON_SIZE_DIP);
        self.dock_icon_size_dip.store(clamped, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_icon_size_dip(clamped)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_icon_size_dip failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Updates configured Dock hover magnification (`100..=200%`), persists to `settings.json`, and
    /// reconfigures `ShellWindowLayout` and `DockState` live.
    pub fn set_dock_magnify_percent(&self, percent: u32) {
        let clamped = percent.clamp(MIN_DOCK_MAGNIFY_PERCENT, MAX_DOCK_MAGNIFY_PERCENT);
        self.dock_magnify_percent.store(clamped, Ordering::Release);
        if !self.is_headless
            && let Ok(mut store) = self.settings_store.lock()
            && let Err(err) = store.set_dock_magnify_percent(clamped)
        {
            eprintln!("[shell-app] ShellSettingsStore::set_dock_magnify_percent failed: {err}");
        }
        self.record_self_settings_write();
        self.apply_dock_layout_preferences_now();
    }

    /// Applies an externally hot-reloaded [`ShellSettings`] v4 snapshot immediately across
    /// `ShellRuntime`, `ShellWindowLayout`, `UiIconStore`, and `DockState`.
    pub fn apply_live_dock_settings_from_struct(&self, settings: &ShellSettings) {
        let norm = settings.clone().normalized();
        let prev_tiles = self.icon_tiles.swap(norm.icon_tiles, Ordering::AcqRel);
        let prev_recents = self.show_recents.swap(norm.show_recents, Ordering::AcqRel);
        let prev_dl = self
            .downloads_stack
            .swap(norm.downloads_stack, Ordering::AcqRel);
        let prev_folder = {
            let mut guard = self
                .downloads_folder
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = guard.clone();
            *guard = norm.downloads_folder.clone();
            prev
        };
        let prev_size = self
            .dock_icon_size_dip
            .swap(norm.dock_icon_size_dip, Ordering::AcqRel);
        let prev_mag = self
            .dock_magnify_percent
            .swap(norm.dock_magnify_percent, Ordering::AcqRel);
        let prev_apps_pin = self
            .show_apps_launcher
            .swap(norm.show_apps_launcher, Ordering::AcqRel);
        let prev_separate_spaces = self
            .separate_spaces
            .swap(norm.separate_spaces, Ordering::AcqRel);
        let prev_dock_pos = {
            let mut guard = self
                .dock_position
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let prev = *guard;
            *guard = norm.dock_position;
            prev
        };
        self.dock_auto_hide_enabled
            .store(norm.dock_auto_hide, Ordering::Release);
        self.dodge_maximized_enabled
            .store(norm.dodge_maximized, Ordering::Release);
        self.genie_enabled
            .store(norm.genie_enabled, Ordering::Release);
        self.recompute_window_animations_disabled();

        if prev_apps_pin != norm.show_apps_launcher {
            let locale = self.locale();
            let pin_changed = {
                let mut pins = self.pin_store.lock().unwrap_or_else(|e| e.into_inner());
                sync_apps_launcher_pin(&mut pins, norm.show_apps_launcher, locale)
            };
            if pin_changed {
                self.sync_raw_apps_from_pins();
                self.request_tracker_refresh(true);
            }
        }
        if prev_tiles != norm.icon_tiles {
            self.icon_store.invalidate_all_dock_icons();
        }
        if prev_tiles != norm.icon_tiles
            || prev_recents != norm.show_recents
            || prev_apps_pin != norm.show_apps_launcher
        {
            self.rebuild_and_push_dock_items();
        }
        if prev_dl != norm.downloads_stack
            || prev_folder != norm.downloads_folder
            || prev_size != norm.dock_icon_size_dip
            || prev_mag != norm.dock_magnify_percent
        {
            self.apply_dock_layout_preferences_now();
        }
        if prev_separate_spaces != norm.separate_spaces || prev_dock_pos != norm.dock_position {
            self.mark_display_dirty();
            self.schedule_multi_monitor_reconcile_immediate();
        }
    }

    /// Recomputes `ShellWindowLayout` for the current `DockLayoutConfig` (size, magnification,
    /// Downloads Stack, pinned divider), reconfigures the Dock HWND & `HostBackdrop` on the UI
    /// thread if size changed (synchronously in headless unit tests), and pushes updated
    /// sizing/Downloads Stack state into `DockState`.
    pub fn apply_dock_layout_preferences_now(&self) {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let cfg = self.current_dock_layout_config(&entries);
        let cur_layout = self.current_dock_layout();
        let next_layout = cur_layout.with_dock_layout_config(entries.len(), cfg);
        let window_changed = next_layout.dock_size_px != cur_layout.dock_size_px
            || next_layout.dock_pos_px != cur_layout.dock_pos_px;
        self.update_active_dock_layout(self.active_dock_monitor(), next_layout);
        let reconfigure_cb = if window_changed {
            self.dock_layout_reconfigure_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned()
        } else {
            None
        };
        if self.is_headless
            && let Some(ref cb) = reconfigure_cb
        {
            cb(next_layout);
        }
        let ui_reconfigure_cb = if self.is_headless {
            None
        } else {
            reconfigure_cb
        };

        let dl_view = self.build_current_downloads_stack_view();
        let base_icon_dip = cfg.base_icon_dip;
        let max_scale = cfg.max_scale;
        let mw = next_layout.monitor_width_dip();
        let (dw, dh) = next_layout.dock_size_dip;
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.set_monitor_width_dip(mw);
            state.set_base_icon_size_dip(base_icon_dip);
            state.set_max_scale(max_scale);
            state.set_downloads_stack(dl_view);
            state.set_window_size(dw, dh);
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        if let Some(cb) = ui_reconfigure_cb {
            cb(next_layout);
        }
        self.wake_dock_surface();
    }

    /// Recomposes Dock entries from cached `raw_tracker_apps` + `RecentAppStore`, rebuilds icons
    /// honoring `icon_tiles` and `IconOverrideStore`, updates layout metrics, and pushes to `DockState`
    /// (executing any HWND / `HostBackdrop` resize on the UI thread in live mode to avoid cross-thread
    /// `SetWindowPos` AB-BA deadlocks and MTA DirectComposition calls).
    pub fn rebuild_and_push_dock_items(&self) {
        let raw_apps = self
            .raw_tracker_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (composed, recent_ids) = self.compose_dock_entries_with_recents(&raw_apps);
        let fg = self.active_foreground_hwnd.load(Ordering::Acquire);
        let mut annotated = composed;
        self.annotate_dock_unread_counts(&mut annotated, fg);
        {
            let mut guard = self
                .dock_entries
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = annotated.clone();
        }

        let cfg = self.current_dock_layout_config(&annotated);
        let cur_layout = self.current_dock_layout();
        let resized = cur_layout.resize_dock_for_layout_if_needed(annotated.len(), cfg);
        let (active_layout, ui_reconfigure_cb) = if let Some(next_layout) = resized {
            self.update_active_dock_layout(self.active_dock_monitor(), next_layout);
            let cb = self
                .dock_layout_reconfigure_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned();
            if self.is_headless
                && let Some(ref cb) = cb
            {
                cb(next_layout);
            }
            (next_layout, if self.is_headless { None } else { cb })
        } else {
            let next_metrics = cur_layout.with_dock_scale_metrics_for_layout(annotated.len(), cfg);
            if next_metrics.dock_scale_metrics != cur_layout.dock_scale_metrics
                || next_metrics.dock_layout_config != cur_layout.dock_layout_config
            {
                self.update_active_dock_layout(self.active_dock_monitor(), next_metrics);
            }
            (next_metrics, None)
        };

        let ui_items = self.build_dock_items_for_entries(&annotated);
        let mw = active_layout.monitor_width_dip();
        let (dw, dh) = active_layout.dock_size_dip;
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.set_monitor_width_dip(mw);
            state.set_window_size(dw, dh);
            state.set_recent_app_ids(recent_ids);
            state.set_items(ui_items);
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        if let Some(cb) = ui_reconfigure_cb {
            cb(active_layout);
        }
        self.wake_dock_surface();
    }

    /// Applies wallpaper bottom-strip luminance `mean_luma` via `> 0.53` / `<= 0.45` hysteresis,
    /// updates `use_dark_running_dots`, and pushes into the singleton `DockState`.
    pub fn update_running_dot_contrast_for_luma(&self, mean_luma: f32) -> bool {
        let prev = self.use_dark_running_dots.load(Ordering::Acquire);
        let next = next_dark_running_dots_for_luma(prev, mean_luma);
        self.use_dark_running_dots.store(next, Ordering::Release);
        self.dock_handle.update_if(move |state, _| {
            let before = state.use_dark_running_dots;
            let after = state.update_running_dot_contrast_for_luma(mean_luma);
            before != after
        });
        if prev != next {
            self.wake_dock_surface();
        }
        next
    }

    #[inline]
    pub fn is_menubar_light_wallpaper(&self) -> bool {
        self.menubar_light_wallpaper.load(Ordering::Acquire)
    }

    /// Applies wallpaper top-strip luminance `mean_luma` via `> 0.56` / `<= 0.48` hysteresis,
    /// updating `MenuBarState::light_wallpaper_top` across all MenuBars so `TahoeTransparent` ink
    /// adapts cleanly.
    pub fn update_menubar_wallpaper_contrast_for_luma(&self, mean_luma: f32) -> bool {
        let prev = self.menubar_light_wallpaper.load(Ordering::Acquire);
        let next = next_light_wallpaper_top_for_luma(prev, mean_luma);
        self.menubar_light_wallpaper.store(next, Ordering::Release);
        self.broadcast_to_all_menubars_if_tx(move |state, tx| {
            let before = state.light_wallpaper_top;
            let after = state.update_wallpaper_top_contrast_for_luma(mean_luma);
            if before != after && state.polarity_animating() {
                tx.wake_after(std::time::Duration::ZERO);
            }
            before != after
        });
        if prev != next {
            self.wake_all_menubar_surfaces();
        }
        next
    }

    /// Samples the live desktop wallpaper once (`capture_desktop_wallpaper_bgra` +
    /// `compute_bgra_mean_luma`) and updates both top-strip MenuBar adaptive ink and bottom-strip
    /// contrast-adaptive Dock running dots with zero polling.
    pub fn sample_wallpaper_dot_contrast(&self) -> Option<bool> {
        const SAMPLE_W: u32 = 160;
        const SAMPLE_H: u32 = 90;
        let bgra = capture_desktop_wallpaper_bgra(SAMPLE_W, SAMPLE_H)?;
        if let Some(top_luma) = compute_wallpaper_top_strip_luma(&bgra, SAMPLE_W, SAMPLE_H) {
            let _ = self.update_menubar_wallpaper_contrast_for_luma(top_luma);
        }
        let luma = compute_wallpaper_bottom_strip_luma(&bgra, SAMPLE_W, SAMPLE_H)?;
        Some(self.update_running_dot_contrast_for_luma(luma))
    }

    /// Temporarily peeks an auto-hidden Dock for `duration_ms` (e.g. `5500 ms` on `HSHELL_FLASH`).
    #[allow(dead_code)]
    pub fn peek_dock_for_ms(&self, duration_ms: u64) {
        self.peek_dock_for_ms_at(monotonic_now_ms(), duration_ms);
    }

    /// Deterministic timestamped variant of [`Self::peek_dock_for_ms`] for unit tests.
    pub fn peek_dock_for_ms_at(&self, now_ms: u64, duration_ms: u64) {
        let deadline = now_ms.saturating_add(duration_ms).max(1);
        let mut prev = self.dock_attention_peek_until_ms.load(Ordering::Acquire);
        while deadline > prev {
            match self.dock_attention_peek_until_ms.compare_exchange_weak(
                prev,
                deadline,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => prev = actual,
            }
        }
    }

    /// Returns `true` while a temporary attention-bounce peek window is still active at `now_ms`.
    #[inline]
    #[allow(dead_code)]
    pub fn is_dock_attention_peek_active(&self, now_ms: u64) -> bool {
        let until = self.dock_attention_peek_until_ms.load(Ordering::Acquire);
        until != 0 && now_ms < until
    }

    /// Handles an incoming exact `HSHELL_FLASH` (`0x8006`) event with `5.0 s` per-app debounce,
    /// fullscreen / foreground / `Reduce Motion` suppression, and single-icon `580 ms` attention
    /// bounce (when hidden, only the flashing icon hops above the bottom edge without popping the Dock pill).
    pub fn handle_window_flash_event(&self, ev: &WindowFlashEvent) -> bool {
        self.handle_window_flash_event_at(ev, monotonic_now_ms())
    }

    /// Deterministic timestamped variant of [`Self::handle_window_flash_event`] for unit tests.
    pub fn handle_window_flash_event_at(&self, ev: &WindowFlashEvent, now_ms: u64) -> bool {
        if self.effective_reduce_motion() || self.fullscreen_active.load(Ordering::Acquire) {
            return false;
        }
        let target_entry = {
            let entries = self
                .dock_entries
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(ref id) = ev.app_id {
                entries
                    .iter()
                    .find(|e| e.app_id == *id || e.app_id.eq_ignore_ascii_case(id))
                    .cloned()
            } else if ev.hwnd != 0 {
                entries
                    .iter()
                    .find(|e| {
                        e.hwnds.contains(&ev.hwnd) || e.windows.iter().any(|w| w.hwnd == ev.hwnd)
                    })
                    .cloned()
            } else {
                None
            }
        };
        let Some(entry) = target_entry else {
            return false;
        };
        if entry.is_active
            || (ev.hwnd != 0 && self.active_foreground_hwnd.load(Ordering::Acquire) == ev.hwnd)
        {
            return false;
        }

        let key = entry.app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return false;
        }
        {
            let mut debounce = self
                .flash_debounce_ms
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(&last_ms) = debounce.get(&key)
                && now_ms.saturating_sub(last_ms) < FLASH_ATTENTION_DEBOUNCE_MS
            {
                return false;
            }
            debounce.insert(key, now_ms);
        }

        let app_id_ui = entry.app_id.clone();
        self.dock_handle.update(move |state, _| {
            let _ = state.start_attention_bounce_for_app(&app_id_ui);
        });
        self.wake_dock_surface();
        true
    }

    /// Cancels any active/pending Dock drag cleanly (e.g. on `Escape` or fullscreen hide),
    /// releasing pointer capture and restoring pre-drag order with zero `dock_pins.json` writes.
    pub fn cancel_active_dock_drag(&self) {
        self.clear_dock_press_snapshot();
        self.set_dock_drag_active(false);
        self.set_dock_drag_click_suppressed(false);
        if let Some(handle) = self.dock_drag_capture_handle() {
            let _ = handle.set_pointer_drag_capture(false);
        }
        let live_hit = Arc::clone(&self.dock_live_hit);
        let pill_h_bits = Arc::clone(&self.dock_pill_height_dip_bits);
        self.dock_handle.update(move |state, _| {
            state.cancel_drag();
            write_dock_live_hit_snapshot(&live_hit, &pill_h_bits, state);
        });
        self.wake_dock_surface();
    }

    /// Mirrors live (non-leaving) slot anchors and resting pill height from `DockState` so
    /// synchronous hit-testing (COM `IDropTarget::DragOver` / `Drop`) stays immune to `leaving`
    /// tombstones and auto-shrink geometry.
    pub fn sync_dock_live_hit_snapshot(&self, state: &DockState) {
        write_dock_live_hit_snapshot(&self.dock_live_hit, &self.dock_pill_height_dip_bits, state);
    }

    /// Marks `app_id` as waiting for its first visible window so `WindowTracker` stops its Dock
    /// launch bounce immediately once a window appears.
    pub fn mark_app_launch_bouncing(&self, app_id: &str, bouncing: bool) {
        let key = app_id.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        let mut guard = self
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if bouncing {
            guard.insert(key);
        } else {
            guard.remove(&key);
        }
    }

    /// Updates MRU window tracking from `snap` and returns any bouncing Dock indices whose app now
    /// has a visible window so `DockState::stop_bounce(idx)` can complete smoothly.
    #[allow(dead_code)]
    pub fn reconcile_dock_snapshot(&self, snap: &DockSnapshot) -> Vec<usize> {
        if let Ok(mut tracker) = self.window_seq_tracker.lock() {
            tracker.observe_snapshot(snap);
        }
        let mut stop_indices = Vec::new();
        let mut guard = self
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return stop_indices;
        }
        for (idx, app) in snap.apps.iter().enumerate() {
            let key = app.app_id.trim().to_ascii_lowercase();
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if has_visible && guard.remove(&key) {
                stop_indices.push(idx);
            }
        }
        stop_indices
    }

    /// Tombstone-safe variant of [`Self::reconcile_dock_snapshot`] returning stable `app_id`s so
    /// callers resolve live visual indices via `DockState::find_live_app_index(&app_id)`.
    pub fn reconcile_dock_snapshot_app_ids(&self, snap: &DockSnapshot) -> Vec<String> {
        if let Ok(mut tracker) = self.window_seq_tracker.lock() {
            tracker.observe_snapshot(snap);
        }
        let mut stop_app_ids = Vec::new();
        let mut guard = self
            .pending_bounce_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return stop_app_ids;
        }
        for app in &snap.apps {
            let key = app.app_id.trim().to_ascii_lowercase();
            let has_visible = app.is_running
                && (!app.windows.is_empty() || !app.hwnds.is_empty())
                && (app.windows.is_empty() || app.windows.iter().any(|w| !w.is_minimized));
            if has_visible && guard.remove(&key) {
                stop_app_ids.push(app.app_id.clone());
            }
        }
        stop_app_ids
    }

    /// Captures foreground window/app ownership synchronously at `WM_LBUTTONDOWN` (`PointerDown`)
    /// on the Dock surface so `WM_LBUTTONUP` click execution never re-queries a drifted
    /// `GetForegroundWindow()`.
    pub fn capture_dock_press_snapshot(&self, client_x_dip: f32, client_y_dip: f32) {
        let fg_hwnd = get_foreground_info().hwnd;
        let pressed_app_id = match self.hit_test_dock_slot_dip(client_x_dip, client_y_dip) {
            Some(DockSlotHit::App { entry, .. }) => Some(entry.app_id),
            _ => None,
        };
        let _ = self.capture_dock_press_snapshot_with_fg(fg_hwnd, pressed_app_id, Instant::now());
    }

    /// Deterministic testable variant of [`Self::capture_dock_press_snapshot`] accepting an explicit
    /// foreground `HWND`, optional pressed `app_id`, and timestamp.
    pub fn capture_dock_press_snapshot_with_fg(
        &self,
        fg_hwnd: isize,
        pressed_app_id: Option<String>,
        now: Instant,
    ) -> DockPressSnapshot {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let fg_app_id = if fg_hwnd != 0 {
            entries
                .iter()
                .find(|e| e.hwnds.contains(&fg_hwnd) || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                .map(|e| e.app_id.clone())
        } else {
            None
        };
        let active_app_ids: HashSet<String> = entries
            .iter()
            .filter(|e| e.is_active)
            .map(|e| e.app_id.clone())
            .collect();
        let remembered_dock_fg = self
            .last_dock_activated_app
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let snap = DockPressSnapshot {
            fg_hwnd,
            fg_app_id,
            pressed_app_id,
            active_app_ids,
            remembered_dock_fg,
            captured_at: now,
            released_at: None,
        };
        *self
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(snap.clone());
        snap
    }

    /// Stamps `WM_LBUTTONUP` (`PointerUp`) release time on any pending [`DockPressSnapshot`] so
    /// Rune's synchronous `on_press_tx` can consume it within [`DOCK_PRESS_RELEASE_GRACE`] while
    /// orphaned releases (pointer released off-icon) expire automatically.
    pub fn mark_dock_press_released(&self) {
        self.mark_dock_press_released_at(Instant::now());
    }

    /// Deterministic testable variant of [`Self::mark_dock_press_released`].
    pub fn mark_dock_press_released_at(&self, now: Instant) {
        if let Some(ref mut snap) = *self
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner())
        {
            snap.released_at = Some(now);
        }
    }

    /// Discards any pending [`DockPressSnapshot`] (called on drag-reorder, drag-cancel,
    /// long-press context menu, or right-click).
    pub fn clear_dock_press_snapshot(&self) {
        *self
            .pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Atomically consumes any non-expired [`DockPressSnapshot`] captured at `PointerDown`.
    pub fn take_dock_press_snapshot(&self) -> Option<DockPressSnapshot> {
        self.take_dock_press_snapshot_at(Instant::now())
    }

    /// Deterministic testable variant of [`Self::take_dock_press_snapshot`].
    pub fn take_dock_press_snapshot_at(&self, now: Instant) -> Option<DockPressSnapshot> {
        self.pending_dock_press
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .filter(|snap| snap.is_valid_at(now))
    }

    /// Builds a complete [`DockClickInput`] for `app_id` with live MRU sequences, hidden HWNDs,
    /// `previous_app_windows`, `other_apps_windows`, and `modifiers`.
    pub fn build_dock_click_input(
        &self,
        app_id: &str,
        modifiers: DockModifiers,
    ) -> Option<(usize, DockClickInput)> {
        self.build_dock_click_input_with_press_snapshot(app_id, modifiers, None)
    }

    /// Builds a complete [`DockClickInput`] for `app_id`, honoring `press_snapshot` captured at
    /// `PointerDown` (`WM_LBUTTONDOWN`) so mid-click focus drift before `WM_LBUTTONUP` never
    /// flips foreground minimize vs. background activate decisions.
    pub fn build_dock_click_input_with_press_snapshot(
        &self,
        app_id: &str,
        modifiers: DockModifiers,
        press_snapshot: Option<&DockPressSnapshot>,
    ) -> Option<(usize, DockClickInput)> {
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (slot_idx, entry) = entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.app_id == app_id)?;

        let tracker = self
            .window_seq_tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        let build_infos = |app: &DockAppEntry| -> Vec<DockWindowInfo> {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for w in &app.windows {
                seen.insert(w.hwnd);
                let live_min = if self.is_headless {
                    w.is_minimized
                } else {
                    shell_win32::is_window_minimized(w.hwnd)
                };
                out.push(DockWindowInfo {
                    hwnd: w.hwnd,
                    is_minimized: live_min,
                    is_hidden: is_hwnd_app_hidden(w.hwnd),
                    last_active_seq: tracker.active_seq_for(w.hwnd),
                    last_minimized_seq: tracker.minimized_seq_for(w.hwnd),
                });
            }
            for raw in shell_win32::hidden_app_hwnds(&app.app_id) {
                if seen.insert(raw) {
                    out.push(DockWindowInfo {
                        hwnd: raw,
                        is_minimized: false,
                        is_hidden: true,
                        last_active_seq: tracker.active_seq_for(raw),
                        last_minimized_seq: tracker.minimized_seq_for(raw),
                    });
                }
            }
            out
        };

        let windows = build_infos(entry);
        let (fg_owned_by_entry, fg_owned_by_other, entry_was_active, remembered_dock_fg) =
            if let Some(snap) = press_snapshot {
                let fg_hwnd = snap.fg_hwnd;
                let owned_by_entry = snap.fg_app_id.as_deref() == Some(entry.app_id.as_str())
                    || (fg_hwnd != 0
                        && (entry.hwnds.contains(&fg_hwnd)
                            || entry.windows.iter().any(|w| w.hwnd == fg_hwnd)));
                let owned_by_other = snap
                    .fg_app_id
                    .as_deref()
                    .is_some_and(|id| id != entry.app_id)
                    || (fg_hwnd != 0
                        && !owned_by_entry
                        && entries.iter().any(|e| {
                            e.app_id != entry.app_id
                                && (e.hwnds.contains(&fg_hwnd)
                                    || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                        }));
                let was_active = snap.active_app_ids.contains(&entry.app_id);
                let remembered = snap.remembered_dock_fg.as_deref() == Some(entry.app_id.as_str());
                (owned_by_entry, owned_by_other, was_active, remembered)
            } else {
                let fg_hwnd = get_foreground_info().hwnd;
                let owned_by_entry = fg_hwnd != 0
                    && (entry.hwnds.contains(&fg_hwnd)
                        || entry.windows.iter().any(|w| w.hwnd == fg_hwnd));
                let owned_by_other = fg_hwnd != 0
                    && !owned_by_entry
                    && entries.iter().any(|e| {
                        e.app_id != entry.app_id
                            && (e.hwnds.contains(&fg_hwnd)
                                || e.windows.iter().any(|w| w.hwnd == fg_hwnd))
                    });
                let remembered = self
                    .last_dock_activated_app
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_deref()
                    .is_some_and(|id| id == entry.app_id);
                (owned_by_entry, owned_by_other, entry.is_active, remembered)
            };
        let is_foreground_app =
            fg_owned_by_entry || (!fg_owned_by_other && (entry_was_active || remembered_dock_fg));

        let prev_app_id = tracker
            .prev_fg_app_id
            .as_ref()
            .filter(|id| id.as_str() != entry.app_id)
            .cloned();
        let previous_app_windows = prev_app_id
            .as_deref()
            .and_then(|pid| entries.iter().find(|e| e.app_id == pid))
            .map(build_infos)
            .unwrap_or_default();

        let other_apps_windows = entries
            .iter()
            .filter(|e| e.app_id != entry.app_id && e.is_running)
            .map(|e| OtherAppWindows {
                app_id: e.app_id.clone(),
                windows: build_infos(e),
            })
            .filter(|o| !o.windows.is_empty())
            .collect();

        Some((
            slot_idx,
            DockClickInput {
                app_id: entry.app_id.clone(),
                exe_path: entry.exe_path.clone(),
                launch_path: entry.launch_path.clone(),
                is_running: entry.is_running,
                is_foreground_app,
                windows,
                previous_app_windows,
                other_apps_windows,
                modifiers,
                launch_anim_enabled: !self.effective_reduce_motion(),
            },
        ))
    }

    /// Records or clears the most recently Dock-activated app so rapid toggle clicks collapse
    /// reliably even before `WindowTracker`'s next asynchronous foreground scan.
    pub fn set_last_dock_activated_app(&self, app_id: Option<&str>) {
        let mut guard = self
            .last_dock_activated_app
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = app_id.map(str::to_owned);
    }

    /// Clears `is_active` on `app_id` immediately in `dock_entries` when minimized via Dock click.
    pub fn mark_dock_app_inactive(&self, app_id: &str) {
        let mut entries = self
            .dock_entries
            .write()
            .unwrap_or_else(|e| e.into_inner());
        for entry in entries.iter_mut() {
            if entry.app_id == app_id {
                entry.is_active = false;
            }
        }
    }

    /// Resolves a Dock-window-local DIP coordinate to the clicked/hovered Dock app or Recycle Bin,
    /// using the live synced non-leaving slot snapshot from `DockState` (when available) or
    /// auto-shrunk [`DockScaleMetrics`] fallback so leaving tombstones and auto-shrink never shift
    /// target indices.
    pub fn hit_test_dock_slot_dip(&self, client_x_dip: f32, client_y_dip: f32) -> Option<DockSlotHit> {
        let live_snap = self
            .dock_live_hit
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(snap) = live_snap {
            let rest = snap.resting_pill;
            let (anim_min_x, anim_max_x) = self.dock_anim_x_span_dip(rest);
            let eff = snap.effective_icon_dip.max(1.0);
            let headroom = (eff * 0.6).max(DOCK_FISHEYE_HEADROOM_DIP * (eff / 44.0));
            if client_y_dip < (rest.y - headroom).max(0.0) || client_y_dip > rest.y + rest.height {
                return None;
            }
            let min_x = rest.x.min(anim_min_x) - 16.0;
            let max_x = (rest.x + rest.width).max(anim_max_x) + 16.0;
            if client_x_dip < min_x || client_x_dip > max_x {
                return None;
            }
            let max_dist = eff * 0.75;
            enum BestCandidate {
                App(usize, f32, String),
                Downloads(f32),
                Trash(f32),
            }
            let mut best: Option<(BestCandidate, f32)> = None;
            for (visual_idx, cx, app_id) in snap.live_apps {
                let d = (cx - client_x_dip).abs();
                if d <= max_dist && best.as_ref().is_none_or(|(_, bd)| d < *bd) {
                    best = Some((BestCandidate::App(visual_idx, cx, app_id), d));
                }
            }
            if let Some((_, dl_cx)) = snap.downloads_stack {
                let dl_d = (dl_cx - client_x_dip).abs();
                if dl_d <= max_dist && best.as_ref().is_none_or(|(_, bd)| dl_d < *bd) {
                    best = Some((BestCandidate::Downloads(dl_cx), dl_d));
                }
            }
            let trash_d = (snap.recycle_bin.1 - client_x_dip).abs();
            if trash_d <= max_dist && best.as_ref().is_none_or(|(_, bd)| trash_d < *bd) {
                best = Some((BestCandidate::Trash(snap.recycle_bin.1), trash_d));
            }
            return match best {
                Some((BestCandidate::App(visual_idx, anchor_x_dip, app_id), _)) => {
                    let entry = self.find_dock_entry_by_app_id(&app_id)?;
                    Some(DockSlotHit::App {
                        index: visual_idx,
                        entry,
                        anchor_x_dip,
                    })
                }
                Some((BestCandidate::Downloads(anchor_x_dip), _)) => {
                    Some(DockSlotHit::DownloadsStack { anchor_x_dip })
                }
                Some((BestCandidate::Trash(anchor_x_dip), _)) => {
                    Some(DockSlotHit::RecycleBin { anchor_x_dip })
                }
                None => None,
            };
        }

        let layout = self.current_dock_layout();
        let entries = self
            .dock_entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let app_count = entries.len();
        let cfg = self.current_dock_layout_config(&entries);
        let metrics = dock_scale_metrics_for_layout(app_count, &cfg, layout.monitor_width_dip());
        let rest = compute_dock_pill_bounds_for_layout_with_metrics(
            layout.dock_size_dip.0,
            layout.dock_size_dip.1,
            app_count,
            &cfg,
            &metrics,
        );
        let eff = metrics.effective_icon_dip;
        let headroom = (eff * 0.6).max(DOCK_FISHEYE_HEADROOM_DIP * (eff / 44.0));
        if client_y_dip < (rest.y - headroom).max(0.0) || client_y_dip > rest.y + rest.height {
            return None;
        }
        if client_x_dip < rest.x - 16.0 || client_x_dip > rest.x + rest.width + 16.0 {
            return None;
        }
        let local_x = client_x_dip - rest.x;
        let total = cfg.total_slots(app_count);
        let mut best_idx = 0usize;
        let mut best_dist = f32::MAX;
        for i in 0..total {
            let cx = metrics.slot_center_x_for_layout(i, app_count, cfg.pinned_count);
            let d = (cx - local_x).abs();
            if d < best_dist {
                best_dist = d;
                best_idx = i;
            }
        }
        if best_dist > eff * 0.75 {
            return None;
        }
        let anchor_x_dip =
            rest.x + metrics.slot_center_x_for_layout(best_idx, app_count, cfg.pinned_count);
        if best_idx < app_count {
            Some(DockSlotHit::App {
                index: best_idx,
                entry: entries[best_idx].clone(),
                anchor_x_dip,
            })
        } else if cfg.trailing_utility_count == 2 && best_idx == app_count {
            Some(DockSlotHit::DownloadsStack { anchor_x_dip })
        } else {
            Some(DockSlotHit::RecycleBin { anchor_x_dip })
        }
    }

    /// Drives the zero-millisecond MenuBar/Popover [`MenuSessionFsm`] under lock.
    pub fn handle_menu_session(&self, event: MenuSessionEvent) -> MenuSessionAction {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .handle(event)
    }

    /// Returns the current [`MenuSessionState`] snapshot.
    pub fn menu_session_state(&self) -> MenuSessionState {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .state()
    }

    /// Returns `true` when external outside clicks / Escape may dismiss an active menu
    /// (`MenuSessionFsm::is_outside_dismiss_allowed`). Returns `false` during `OpeningPress`
    /// or active `DragTarget::VolumeSlider` capture.
    pub fn is_outside_dismiss_allowed(&self) -> bool {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_outside_dismiss_allowed()
    }

    /// Returns the active [`DragTarget`] held inside [`MenuSessionFsm`], if any.
    pub fn menu_session_active_drag(&self) -> Option<DragTarget> {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_drag()
    }

    /// Returns the active [`MenuSessionTrigger`] when `MenuSessionFsm` has an open menu.
    pub fn active_menu_session_trigger(&self) -> Option<MenuSessionTrigger> {
        self.menu_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_trigger()
    }

    /// Forces `MenuSessionFsm` back to [`MenuSessionState::Idle`] and clears any active drag target.
    pub fn force_close_menu_session(&self) {
        if let Ok(mut fsm) = self.menu_session.lock() {
            fsm.force_close();
        }
    }

    fn sync_audio_into_ui(&self, vol: u8, muted: bool) {
        self.broadcast_to_all_menubars_if(move |state| {
            if state.volume_percent == vol && state.is_muted == muted {
                false
            } else {
                state.volume_percent = vol;
                state.is_muted = muted;
                true
            }
        });
        self.popover_handle.update_if(move |state, _| {
            if let PopoverContent::ControlCenter(ref mut cc) = state.content
                && (cc.volume_percent != vol || cc.is_muted != muted)
            {
                cc.volume_percent = vol;
                cc.is_muted = muted;
                return true;
            }
            false
        });
    }

    /// Applies user-initiated volume input (`scalar` in `0.0..=1.0`), immediately updates MenuBar
    /// & Control Center UI, refreshes the `300ms` stale-poll suppression deadline, and dispatches a
    /// non-blocking `AUDIO_ACTOR` update via [`request_master_volume_with_mute_async`].
    pub fn apply_user_volume_input(&self, scalar: f32, unmute_if_positive: bool) {
        let clamped = if scalar.is_finite() {
            scalar.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pct = (clamped * 100.0).round().clamp(0.0, 100.0) as u8;
        let cur_muted = self
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_muted;
        let (ui_muted, mute_cmd) = if pct == 0 {
            (true, Some(true))
        } else if unmute_if_positive {
            (false, Some(false))
        } else {
            (cur_muted, None)
        };
        {
            let mut ov = self
                .volume_override
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ov.record_user_override(pct, ui_muted, Instant::now());
        }
        {
            let mut guard = self
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.volume_percent = Some(pct);
            guard.is_muted = ui_muted;
        }
        self.sync_audio_into_ui(pct, ui_muted);
        if !self.is_headless {
            if let Some(hub) = self.os_services_hub() {
                if pct == 0 {
                    hub.set_volume_scalar(0.0);
                    hub.set_muted(true);
                } else {
                    // `set_volume_scalar` self-heals cached `IAudioEndpointVolume` and calls
                    // `SetMute(false, null())` automatically when scalar > 0.
                    hub.set_volume_scalar(clamped);
                    if let Some(true) = mute_cmd {
                        hub.set_muted(true);
                    }
                }
            } else {
                request_master_volume_with_mute_async(clamped, mute_cmd);
            }
        }
    }

    /// Applies a relative percentage delta (e.g. MenuBar volume scroll) through the optimistic
    /// override & non-blocking `AUDIO_ACTOR` pipeline, returning `(pct, muted)`.
    pub fn apply_user_volume_delta(&self, delta_percent: i8) -> (u8, bool) {
        let cur = self
            .last_system_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .volume_percent
            .unwrap_or(50);
        let next_pct = (i32::from(cur) + i32::from(delta_percent)).clamp(0, 100) as u8;
        let scalar = f32::from(next_pct) / 100.0;
        self.apply_user_volume_input(scalar, next_pct > 0);
        (next_pct, next_pct == 0)
    }

    /// Flips mute optimistically with a `300ms` poll-suppression window and sends
    /// [`request_mute_async`] without blocking the UI thread.
    pub fn apply_user_mute_toggle(&self) -> (u8, bool) {
        let (pct, next_muted) = {
            let guard = self
                .last_system_status
                .read()
                .unwrap_or_else(|e| e.into_inner());
            (guard.volume_percent.unwrap_or(0), !guard.is_muted)
        };
        {
            let mut ov = self
                .volume_override
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ov.record_user_override(pct, next_muted, Instant::now());
        }
        {
            let mut guard = self
                .last_system_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.is_muted = next_muted;
        }
        self.sync_audio_into_ui(pct, next_muted);
        if !self.is_headless {
            if let Some(hub) = self.os_services_hub() {
                hub.set_muted(next_muted);
            } else {
                request_mute_async(next_muted);
            }
        }
        (pct, next_muted)
    }

    /// Returns `false` (ignoring stale polled COM volume/mute readbacks) whenever
    /// `active_drag == Some(DragTarget::VolumeSlider)` OR `Instant::now() < volume_user_override_until`.
    /// When allowed, clears any expired override, records `(pct, muted)` into
    /// `last_system_status`, and returns `true`.
    pub fn accept_polled_system_volume(&self, pct: u8, muted: bool) -> bool {
        let active_drag = self.menu_session_active_drag();
        let accepted = {
            let mut ov = self
                .volume_override
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ov.should_accept_polled(active_drag, Instant::now())
        };
        if !accepted {
            return false;
        }
        let clamped = pct.min(100);
        let mut guard = self
            .last_system_status
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.volume_percent = Some(clamped);
        guard.is_muted = muted;
        true
    }

    /// Records the `HMONITOR` handle of the display on which Control Center was triggered so
    /// desktop DDC/CI brightness reads & writes target that exact physical monitor.
    pub fn set_control_center_active_hmonitor(&self, hmonitor: isize) {
        self.cc_active_hmonitor.store(hmonitor, Ordering::Release);
    }

    /// Returns the active Control Center `HMONITOR`, falling back to the primary monitor handle.
    pub fn control_center_active_hmonitor(&self) -> isize {
        let hmon = self.cc_active_hmonitor.load(Ordering::Acquire);
        if hmon != 0 {
            hmon
        } else {
            self.primary_monitor_id()
        }
    }

    /// Sets whether the Control Center secondary audio output switcher is expanded.
    pub fn set_sound_outputs_expanded(&self, expanded: bool) {
        self.cc_sound_outputs_expanded
            .store(expanded, Ordering::Release);
    }

    /// Toggles the Control Center secondary audio output switcher and returns the new state.
    #[allow(dead_code)]
    pub fn toggle_sound_outputs_expanded(&self) -> bool {
        let prev = self
            .cc_sound_outputs_expanded
            .fetch_xor(true, Ordering::AcqRel);
        !prev
    }

    /// Synchronizes the top MenuBar dual-stack network icon and live localized hover tooltip
    /// across all displays (`Wi-Fi connected` -> signal arcs > `Ethernet connected` -> RJ45 > `Disconnected`).
    pub fn sync_menubar_network_icon(&self) {
        let net = self
            .last_network_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let eth = self
            .last_ethernet_status
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let next_icon = shell_ui::resolve_menubar_network_icon(
            net.wifi_connected,
            net.signal_bars,
            eth.any_connected,
        );
        let next_tooltip = format_menubar_network_tooltip(self.locale(), &net, &eth);
        self.broadcast_to_all_menubars_if(move |state| {
            let mut changed = false;
            if state.network_icon != next_icon {
                state.network_icon = next_icon;
                changed = true;
            }
            if state.network_tooltip != next_tooltip {
                state.network_tooltip = next_tooltip.clone();
                changed = true;
            }
            changed
        });
    }

    /// Clears transient Control Center floating sheet scanning/hint states when Control Center closes.
    pub fn clear_cc_transient_sheet_state(&self) {
        self.cc_wifi_scanning.store(false, Ordering::Release);
        self.cc_bt_scanning_nearby.store(false, Ordering::Release);
        *self
            .cc_wired_permission_hint
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .cc_wifi_status_error
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .cc_bt_status_hint
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.cc_bt_connecting_ids
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Optimistically (`0ms`) switches the active audio output device in UI state, then invokes
    /// `IPolicyConfig::SetDefaultEndpoint` across all 3 Windows audio roles (`eConsole`,
    /// `eMultimedia`, `eCommunications`) on MTA and reconciles the real endpoint list afterwards.
    pub fn select_audio_output_device(&self, device_id: String) {
        if device_id.is_empty() {
            return;
        }
        let optimistic_ui_devices: Vec<shell_ui::AudioOutputDeviceItem> = {
            let mut guard = self
                .last_audio_outputs
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for dev in guard.iter_mut() {
                dev.is_default = dev.id == device_id;
            }
            guard
                .iter()
                .map(|d| shell_ui::AudioOutputDeviceItem {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    is_default: d.is_default,
                })
                .collect()
        };
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.audio_output_devices != optimistic_ui_devices
                {
                    cc.audio_output_devices = optimistic_ui_devices;
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_default_audio_output(device_id);
        } else {
            crate::os_services::set_default_output_device_async(device_id, |_, _, _| {});
        }
    }

    /// Optimistically (`0ms`) toggles Windows Night Light in UI state, then patches CloudStore
    /// `Data` on MTA (falling back to `ms-settings:nightlight` if unrecognized) and reconciles.
    pub fn toggle_night_light(&self) {
        let next = {
            let mut guard = self
                .last_night_light
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let target = !guard.unwrap_or(false);
            *guard = Some(target);
            target
        };
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.night_light_enabled != Some(next)
                {
                    cc.night_light_enabled = Some(next);
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_night_light_enabled(next);
        } else {
            crate::os_services::set_night_light_enabled_async(next, |_| {});
        }
    }

    /// Optimistically (`0ms`) toggles Windows Energy Saver in UI state, then switches the active
    /// `powrprof.dll` power overlay scheme on MTA and reconciles.
    pub fn toggle_energy_saver(&self) {
        let next = {
            let mut guard = self
                .last_energy_saver
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let target = !guard.unwrap_or(false);
            *guard = Some(target);
            target
        };
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.energy_saver_enabled != Some(next)
                {
                    cc.energy_saver_enabled = Some(next);
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_energy_saver_enabled(next);
        } else {
            crate::os_services::set_energy_saver_enabled_async(next, |_| {});
        }
    }

    /// Applies user-initiated display brightness (`0..=100`), updates `last_brightness` & open
    /// Control Center UI immediately (`0ms`), and schedules throttled 3-tier output (`\\.\LCD`
    /// IOCTL -> WMI -> `dxva2.dll` DDC/CI targeting `cc_active_hmonitor`).
    pub fn apply_user_brightness_input(&self, percent: u8) {
        let clamped = percent.min(100);
        self.last_brightness.store(clamped, Ordering::Release);
        if self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.brightness_percent != Some(clamped)
                {
                    cc.brightness_percent = Some(clamped);
                    return true;
                }
                false
            });
        }
        if !self.is_headless {
            let hmon = self.control_center_active_hmonitor();
            crate::os_services::display_brightness::set_display_brightness_async(hmon, clamped);
        }
    }

    /// Refreshes cached Wi-Fi state via the unified Win11 24H2-safe `os_services::wifi` core and
    /// display brightness via the 3-tier `os_services::display_brightness` probe.
    #[allow(dead_code)]
    pub fn refresh_wifi_and_brightness(&self) {
        if self.is_headless {
            return;
        }
        let net = crate::os_services::read_network_status();
        let wifi_radio_on = net.wifi_radio_on || (net.is_wifi && net.connected);
        self.last_wifi_radio_on.store(wifi_radio_on, Ordering::Release);
        {
            let mut guard = self
                .last_network_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = net.clone();
        }
        {
            let mut legacy = self
                .last_wifi_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            legacy.connected = net.connected;
            legacy.has_adapter = net.has_wifi_adapter || net.is_wifi || net.is_ethernet;
            legacy.radio_on = wifi_radio_on;
            legacy.ssid = net.ssid.unwrap_or_default();
            legacy.signal_percent = net
                .signal_quality
                .unwrap_or_else(|| net.signal_bars.map(|b| b.saturating_mul(33).min(100)).unwrap_or(0));
        }
        self.refresh_brightness_only();
    }

    /// Refreshes display brightness for the active Control Center `HMONITOR` using the 3-tier
    /// `\\.\LCD` IOCTL -> WMI -> `dxva2.dll` DDC/CI probe (`u8::MAX` when unsupported).
    pub fn refresh_brightness_only(&self) {
        if self.is_headless {
            return;
        }
        let hmon = self.control_center_active_hmonitor();
        let encoded = crate::os_services::display_brightness::probe_display_brightness_for_monitor(hmon)
            .map(|snap| snap.percent.min(100))
            .unwrap_or(u8::MAX);
        self.last_brightness.store(encoded, Ordering::Release);
    }

    /// Registers or clears the live event-driven [`crate::os_services::OsServicesHub`] handle.
    pub fn set_os_services_hub(&self, hub: Option<Arc<crate::os_services::OsServicesHub>>) {
        *self
            .os_services_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = hub;
    }

    /// Clones the live [`crate::os_services::OsServicesHub`] handle if started.
    pub fn os_services_hub(&self) -> Option<Arc<crate::os_services::OsServicesHub>> {
        self.os_services_hub
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Stores the latest Windows Personalization snapshot and synchronizes `Reduce Transparency`
    /// while preserving the shell's default dark visual baseline.
    pub fn apply_personalize_snapshot(&self, snap: crate::os_services::PersonalizeSnapshot) {
        {
            let mut guard = self
                .last_personalize
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *guard = snap;
        }
        let reduce_tp = if self.is_headless {
            !snap.enable_transparency
        } else {
            !snap.enable_transparency || query_system_reduce_transparency()
        };
        self.sync_os_reduce_transparency(reduce_tp);
    }

    /// Re-reads `HKCU\...\Themes\Personalize` (e.g., on `WM_SETTINGCHANGE`) and applies updates.
    pub fn refresh_personalize_from_os(&self) -> crate::os_services::PersonalizeSnapshot {
        if self.is_headless {
            return *self
                .last_personalize
                .read()
                .unwrap_or_else(|e| e.into_inner());
        }
        if let Some(hub) = self.os_services_hub() {
            hub.refresh_personalize()
        } else {
            let fresh = crate::os_services::registry::read_personalize_snapshot();
            self.apply_personalize_snapshot(fresh);
            fresh
        }
    }

    /// Returns the latest cached [`crate::os_services::PersonalizeSnapshot`].
    #[allow(dead_code)]
    pub fn personalize_snapshot(&self) -> crate::os_services::PersonalizeSnapshot {
        *self
            .last_personalize
            .read()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Optimistically (`0ms`) updates Wi-Fi radio UI state, then toggles the hardware radio via
    /// the two-step WinRT `Radio` -> `WlanSetInterface` fallback on MTA and reconciles afterwards.
    pub fn set_wifi_radio_enabled(&self, enabled: bool) {
        self.last_wifi_radio_on.store(enabled, Ordering::Release);
        {
            let mut net = self
                .last_network_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            net.wifi_radio_on = enabled;
            if !enabled {
                net.wifi_connected = false;
                if net.is_wifi {
                    net.connected = false;
                    net.signal_bars = None;
                    net.signal_quality = None;
                    net.link_state = crate::os_services::NetworkLinkState::Offline;
                }
            }
        }
        self.sync_menubar_network_icon();
        if self.is_control_center_open() || self.is_network_menu_open() {
            self.popover_handle.update_if(move |state, _| {
                let cc_opt = match &mut state.content {
                    PopoverContent::ControlCenter(cc) => Some(cc),
                    PopoverContent::NetworkMenu(net) => Some(&mut net.cc),
                    _ => None,
                };
                if let Some(cc) = cc_opt {
                    cc.wifi_radio_on = enabled;
                    if !enabled {
                        cc.wifi_connected = false;
                        cc.wifi_signal_bars = None;
                        if !cc.ethernet_connected {
                            cc.network_kind = shell_ui::ControlCenterNetworkKind::Offline;
                        }
                    }
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_wifi_enabled(enabled);
        } else {
            crate::os_services::set_wifi_radio_enabled_async(enabled, None);
        }
    }

    /// Optimistically (`0ms`) updates Bluetooth radio UI state, then toggles the hardware radio
    /// via WinRT `Radio` on MTA and reconciles afterwards.
    pub fn set_bluetooth_radio_enabled(&self, enabled: bool) {
        let available = {
            let mut bt = self
                .last_bluetooth_status
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if bt.available {
                bt.enabled = enabled;
            }
            bt.available
        };
        if available && self.is_control_center_open() {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.bluetooth_enabled != enabled
                {
                    cc.bluetooth_enabled = enabled;
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.set_bluetooth_enabled(enabled);
        } else {
            crate::os_services::set_radio_enabled(
                crate::os_services::SystemRadioKind::Bluetooth,
                enabled,
            );
        }
    }

    /// Optimistically (`0ms`) flips Play/Pause state in UI and dispatches to GSMTC (with `300ms`
    /// delayed hardware recalibration inside `OsServicesHub`).
    pub fn media_toggle_play_pause(&self) {
        let optimistic_playing = {
            let mut media = self
                .last_media_playback
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if media.active {
                media.is_playing = !media.is_playing;
                Some(media.is_playing)
            } else {
                None
            }
        };
        if let Some(is_playing) = optimistic_playing
            && self.is_control_center_open()
        {
            self.popover_handle.update_if(move |state, _| {
                if let PopoverContent::ControlCenter(cc) = &mut state.content
                    && cc.media_is_playing != is_playing
                {
                    cc.media_is_playing = is_playing;
                    return true;
                }
                false
            });
        }
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.media_toggle_play_pause();
        } else {
            crate::os_services::toggle_play_pause();
        }
    }

    /// Asynchronously skips to the next track on the active GSMTC session via `OsServicesHub`.
    pub fn media_skip_next(&self) {
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.media_skip_next();
        } else {
            crate::os_services::skip_next();
        }
    }

    /// Asynchronously skips to the previous track on the active GSMTC session via `OsServicesHub`.
    pub fn media_skip_previous(&self) {
        if self.is_headless {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.media_skip_previous();
        } else {
            crate::os_services::skip_previous();
        }
    }

    /// Stores the latest WinRT `PackageManager` UWP/MSIX app catalog discovered on MTA.
    pub fn set_discovered_uwp_apps(&self, apps: Vec<crate::os_services::AppLaunchEntry>) {
        self.uwp_discovery_started.store(true, Ordering::Release);
        *self
            .discovered_uwp_apps
            .write()
            .unwrap_or_else(|e| e.into_inner()) = apps;
    }

    /// Ensures asynchronous MTA UWP/MSIX discovery has been kicked off at least once without
    /// blocking the UI thread or cold startup.
    pub fn ensure_uwp_discovery_started(self: &Arc<Self>) {
        if self.is_headless {
            return;
        }
        if self
            .uwp_discovery_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        if let Some(hub) = self.os_services_hub() {
            hub.refresh_uwp_apps_async();
        } else {
            let rt = Arc::clone(self);
            crate::os_services::discover_uwp_apps_async(move |apps| {
                rt.set_discovered_uwp_apps(apps);
            });
        }
    }

    /// Returns a cloned snapshot of discovered UWP/MSIX applications.
    pub fn discovered_uwp_apps_snapshot(&self) -> Vec<crate::os_services::AppLaunchEntry> {
        self.discovered_uwp_apps
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Merges the 4-source shortcut catalog with discovered UWP/MSIX packages via 3-tier
    /// deduplication (zero disk/WinRT I/O on the UI thread).
    pub fn merged_launcher_catalog(&self, shortcuts: Vec<SpotlightEntry>) -> Vec<SpotlightEntry> {
        let uwp = self.discovered_uwp_apps_snapshot();
        merge_shortcut_and_uwp_entries(shortcuts, uwp, self.is_zh())
    }

    /// Snapshot of `(optimistic_volume, volume_user_override_until)` for diagnostics & tests.
    #[allow(dead_code)]
    pub fn volume_override_snapshot(&self) -> VolumeOverrideTracker {
        self.volume_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// Formats the concise localized hover focus-tooltip summary shown beneath the top MenuBar
/// network icon (`menubar-network`), reflecting independent Wired (Ethernet) & Wireless (WLAN)
/// link states with human-readable copy.
pub fn format_menubar_network_tooltip(
    locale: UiLocale,
    net: &crate::os_services::NetworkStatusSnapshot,
    eth: &crate::os_services::EthernetStatusSnapshot,
) -> String {
    let wifi_ssid = net
        .ssid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let eth_speed = eth
        .primary_speed_bps
        .and_then(crate::os_services::format_link_speed_compact)
        .or_else(|| {
            eth.adapters
                .iter()
                .find(|a| a.connected)
                .and_then(|a| a.format_compact_speed())
        });
    let no_internet = matches!(
        net.link_state,
        crate::os_services::NetworkLinkState::NoInternet(_)
    );

    match locale {
        UiLocale::ZhCn => match (net.wifi_connected, eth.any_connected) {
            (true, true) => {
                let ssid = wifi_ssid.unwrap_or("已连接");
                if let Some(sp) = eth_speed {
                    format!("无线：{ssid} · 有线 {sp}")
                } else {
                    format!("无线：{ssid} · 有线已连接")
                }
            }
            (true, false) => {
                let ssid = wifi_ssid.unwrap_or("已连接");
                if no_internet {
                    format!("无线网络：{ssid}（无互联网）")
                } else {
                    format!("无线网络：{ssid}")
                }
            }
            (false, true) => {
                if let Some(sp) = eth_speed {
                    format!("有线网络：已连接 · {sp}")
                } else {
                    "有线网络：已连接".to_string()
                }
            }
            (false, false) => {
                if net.has_wifi_adapter && !net.wifi_radio_on {
                    "网络：未连接（无线已关闭）".to_string()
                } else {
                    "网络：未连接".to_string()
                }
            }
        },
        UiLocale::EnUs => match (net.wifi_connected, eth.any_connected) {
            (true, true) => {
                let ssid = wifi_ssid.unwrap_or("Connected");
                if let Some(sp) = eth_speed {
                    format!("Wi-Fi: {ssid} · Wired {sp}")
                } else {
                    format!("Wi-Fi: {ssid} · Wired")
                }
            }
            (true, false) => {
                let ssid = wifi_ssid.unwrap_or("Connected");
                if no_internet {
                    format!("Wi-Fi: {ssid} (No Internet)")
                } else {
                    format!("Wi-Fi: {ssid}")
                }
            }
            (false, true) => {
                if let Some(sp) = eth_speed {
                    format!("Wired: Connected · {sp}")
                } else {
                    "Wired: Connected".to_string()
                }
            }
            (false, false) => {
                if net.has_wifi_adapter && !net.wifi_radio_on {
                    "Network: Not Connected (Wi-Fi Off)".to_string()
                } else {
                    "Network: Not Connected".to_string()
                }
            }
        },
    }
}

fn strip_attribution_prefix(attribution: &str) -> &str {
    let trimmed = attribution.trim();
    for prefix in ["通过 ", "通过", "来自 ", "来自", "via ", "from ", "by "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
        if trimmed.len() >= prefix.len()
            && trimmed
                .get(..prefix.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
        {
            return trimmed[prefix.len()..].trim();
        }
    }
    trimmed
}

fn extract_aumid_tail_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip path prefix if `raw` is a file path (`C:\...\Antigravity.exe`)
    if let Some(stem) = Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|_| trimmed.contains('\\') || trimmed.contains('/'))
    {
        return Some(stem.to_ascii_lowercase());
    }
    // For `PackageFamilyName!App` or `com.squirrel.App.App`, extract the most descriptive token.
    let before_bang = trimmed.split('!').next().unwrap_or(trimmed);
    let before_pkg = before_bang.split('_').next().unwrap_or(before_bang);
    let last_seg = before_pkg
        .rsplit('.')
        .find(|seg| {
            let l = seg.to_ascii_lowercase();
            !l.is_empty() && l != "app" && l != "stable" && l != "exe"
        })
        .unwrap_or(before_pkg);
    let clean = last_seg.trim().to_ascii_lowercase();
    (clean.len() >= 2).then_some(clean)
}

fn score_notification_app_match(
    item: &crate::os_services::SystemNotificationItem,
    candidate_id: &str,
    candidate_aumid: Option<&str>,
    candidate_title: &str,
    candidate_exe_stem: Option<&str>,
) -> u8 {
    let app_id = item.app_id.trim();
    let parent_id = item.parent_id.as_deref().map(str::trim).unwrap_or("");
    let app_name = item.app_name.trim();
    let attr_app = strip_attribution_prefix(&item.attribution);

    if !app_id.is_empty()
        && (candidate_id.eq_ignore_ascii_case(app_id)
            || candidate_aumid.is_some_and(|a| a.eq_ignore_ascii_case(app_id)))
    {
        return 100;
    }
    if !parent_id.is_empty()
        && (candidate_id.eq_ignore_ascii_case(parent_id)
            || candidate_aumid.is_some_and(|a| a.eq_ignore_ascii_case(parent_id)))
    {
        return 95;
    }

    let cand_title_low = candidate_title.trim().to_ascii_lowercase();
    let cand_stem_low = candidate_exe_stem
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let compact = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_whitespace() && *c != '-' && *c != '_')
            .collect()
    };
    let cand_stem_compact = compact(&cand_stem_low);

    if !app_name.is_empty() {
        let name_low = app_name.to_ascii_lowercase();
        let name_compact = compact(&name_low);
        if cand_title_low == name_low
            || (!cand_stem_low.is_empty()
                && (cand_stem_low == name_low || cand_stem_compact == name_compact))
        {
            return 90;
        }
    }

    if let Some(tail) = extract_aumid_tail_token(app_id) {
        let tail_compact = compact(&tail);
        if cand_title_low == tail
            || (!cand_stem_low.is_empty()
                && (cand_stem_low == tail || cand_stem_compact == tail_compact))
        {
            return 85;
        }
    }

    if !attr_app.is_empty() {
        let attr_low = attr_app.to_ascii_lowercase();
        if cand_title_low == attr_low
            || (attr_low.contains("edge") && cand_stem_low == "msedge")
            || (attr_low.contains("chrome") && cand_stem_low == "chrome")
            || (attr_low.contains("firefox") && cand_stem_low == "firefox")
        {
            return 80;
        }
    }

    if let Some(tail) = extract_aumid_tail_token(parent_id)
        && ((tail.contains("edge") && cand_stem_low == "msedge")
            || (!cand_stem_low.is_empty() && cand_stem_low == tail)
            || cand_title_low == tail)
    {
        return 75;
    }

    // Soft containment for names like `Qoder CN` vs `Qoder` (only when >= 4 chars).
    if !app_name.is_empty() && !cand_title_low.is_empty() {
        let name_low = app_name.to_ascii_lowercase();
        if (name_low.len() >= 4 && cand_title_low.contains(&name_low))
            || (cand_title_low.len() >= 4 && name_low.contains(&cand_title_low))
        {
            return 60;
        }
    }
    0
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NotificationActivatePlan {
    FocusRunningWindow {
        hwnd: isize,
        deep_link_packaged: bool,
    },
    WakeRunningTray(TrayIconEntry),
    OpenSystemSettingsUri(String),
    DismissOnlyNotRunning,
}

fn match_running_dock_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &'a [DockAppEntry],
) -> Option<&'a DockAppEntry> {
    let mut best: Option<(u8, &'a DockAppEntry)> = None;
    for entry in dock_entries {
        if is_virtual_apps_launcher_id(&entry.app_id)
            || !entry.is_running
            || !entry.hwnds.iter().any(|&h| h != 0)
        {
            continue;
        }
        let stem = entry
            .exe_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(item, &entry.app_id, None, &entry.title, stem);
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

fn match_running_tray_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    tray_entries: &'a [TrayIconEntry],
) -> Option<&'a TrayIconEntry> {
    let mut best: Option<(u8, &'a TrayIconEntry)> = None;
    for entry in tray_entries {
        if entry.hwnd == 0 {
            continue;
        }
        let stem = Path::new(&entry.exe_name)
            .file_stem()
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(item, &entry.id, None, &entry.tooltip, stem);
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

/// Computes the exact activation plan for clicking a notification card without ever cold-spawning
/// a brand-new process for an application that is not currently running.
fn plan_notification_activation(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &[DockAppEntry],
    tray_entries: &[TrayIconEntry],
) -> NotificationActivatePlan {
    let launch = item.launch_arg.trim();
    let is_ms_settings = launch.len() > "ms-settings:".len()
        && launch
            .get(.."ms-settings:".len())
            .is_some_and(|p| p.eq_ignore_ascii_case("ms-settings:"));

    if let Some(running_dock) = match_running_dock_entry_for_notification(item, dock_entries)
        && let Some(hwnd) = running_dock
            .hwnds
            .iter()
            .copied()
            .find(|&h| h != 0 && !unsafe { IsIconic(HWND(h as *mut _)) }.as_bool())
            .or_else(|| running_dock.hwnds.iter().copied().find(|&h| h != 0))
    {
        let is_packaged_immersive = item.app_id.contains('!')
            || item.parent_id.as_deref().is_some_and(|p| p.contains('!'));
        let has_protocol_or_payload = !launch.is_empty()
            && (item.activation_type.eq_ignore_ascii_case("protocol")
                || crate::os_services::looks_like_activation_uri(launch)
                || is_packaged_immersive);
        return NotificationActivatePlan::FocusRunningWindow {
            hwnd,
            deep_link_packaged: is_packaged_immersive && has_protocol_or_payload,
        };
    }

    if let Some(running_tray) = match_running_tray_entry_for_notification(item, tray_entries) {
        return NotificationActivatePlan::WakeRunningTray(running_tray.clone());
    }

    if is_ms_settings {
        return NotificationActivatePlan::OpenSystemSettingsUri(launch.to_string());
    }

    NotificationActivatePlan::DismissOnlyNotRunning
}

fn match_dock_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    dock_entries: &'a [DockAppEntry],
) -> Option<&'a DockAppEntry> {
    let mut best: Option<(u8, &'a DockAppEntry)> = None;
    for entry in dock_entries {
        if is_virtual_apps_launcher_id(&entry.app_id) {
            continue;
        }
        let stem = entry
            .exe_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let mut score = score_notification_app_match(item, &entry.app_id, None, &entry.title, stem);
        if score == 0 {
            continue;
        }
        // Prefer running entries with live windows on ties.
        if !entry.hwnds.is_empty() {
            score = score.saturating_add(2);
        }
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

fn match_catalog_entry_for_notification<'a>(
    item: &crate::os_services::SystemNotificationItem,
    catalog: &'a [SpotlightEntry],
) -> Option<&'a SpotlightEntry> {
    let mut best: Option<(u8, &'a SpotlightEntry)> = None;
    for entry in catalog {
        let stem = entry
            .launch_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str());
        let score = score_notification_app_match(
            item,
            &entry.id,
            entry.aumid.as_deref(),
            &entry.title,
            stem,
        );
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, entry));
        }
    }
    best.map(|(_, e)| e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bottom_wake_edge_scales_with_dpi_and_checks_monitor_bounds() {
        // 1.0x: 4px bottom strip => y in [1076, 1080]
        assert!(is_cursor_at_bottom_wake_edge((960, 1079), 0, 1920, 1080, 1.0));
        assert!(is_cursor_at_bottom_wake_edge((0, 1076), 0, 1920, 1080, 1.0));
        assert!(!is_cursor_at_bottom_wake_edge((960, 1075), 0, 1920, 1080, 1.0));
        assert!(!is_cursor_at_bottom_wake_edge((-1, 1079), 0, 1920, 1080, 1.0));
        assert!(!is_cursor_at_bottom_wake_edge((1920, 1079), 0, 1920, 1080, 1.0));

        // 1.5x: 6px bottom strip => y in [1434, 1440]
        assert!(is_cursor_at_bottom_wake_edge((1280, 1434), 0, 2560, 1440, 1.5));
        assert!(!is_cursor_at_bottom_wake_edge((1280, 1433), 0, 2560, 1440, 1.5));

        // 2.0x: 8px bottom strip => y in [2152, 2160]
        assert!(is_cursor_at_bottom_wake_edge((1920, 2152), 0, 3840, 2160, 2.0));
        assert!(!is_cursor_at_bottom_wake_edge((1920, 2151), 0, 3840, 2160, 2.0));
    }

    #[test]
    fn notification_app_matcher_resolves_edge_attribution_and_electron_apps() {
        let dock = vec![
            DockAppEntry {
                app_id: "msedge".to_string(),
                title: "Microsoft Edge".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
                )),
                launch_path: None,
                is_pinned: true,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 1,
                hwnds: vec![101],
                windows: Vec::new(),
            },
            DockAppEntry {
                app_id: "antigravity".to_string(),
                title: "Antigravity".to_string(),
                exe_path: Some(PathBuf::from(
                    r"C:\Users\dev\AppData\Local\Programs\Antigravity\Antigravity.exe",
                )),
                launch_path: None,
                is_pinned: false,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 2,
                hwnds: vec![202],
                windows: Vec::new(),
            },
        ];

        let web_notif = crate::os_services::SystemNotificationItem {
            id: 1,
            group_key: "edge-127".to_string(),
            app_id: "MSEdge._crx_127001".to_string(),
            parent_id: Some("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App".to_string()),
            app_name: "127.0.0.1".to_string(),
            attribution: "通过 Microsoft Edge".to_string(),
            title: "cef-rs-component".to_string(),
            body: "Deleted 1".to_string(),
            launch_arg: String::new(),
            activation_type: String::new(),
            logo_override_path: None,
            icon_key: "app:edge-127".to_string(),
            icon_rgba: None,
            creation_filetime: 100,
            timestamp_unix_secs: 100,
        };
        let matched_edge = match_dock_entry_for_notification(&web_notif, &dock);
        assert_eq!(matched_edge.map(|e| e.app_id.as_str()), Some("msedge"));

        let electron_notif = crate::os_services::SystemNotificationItem {
            id: 2,
            group_key: "electron.app.antigravity".to_string(),
            app_id: "electron.app.Antigravity".to_string(),
            parent_id: None,
            app_name: "Antigravity".to_string(),
            attribution: String::new(),
            title: "Antigravity".to_string(),
            body: "Agent finished".to_string(),
            launch_arg: String::new(),
            activation_type: String::new(),
            logo_override_path: None,
            icon_key: "app:electron.app.antigravity".to_string(),
            icon_rgba: None,
            creation_filetime: 200,
            timestamp_unix_secs: 200,
        };
        let matched_ag = match_dock_entry_for_notification(&electron_notif, &dock);
        assert_eq!(matched_ag.map(|e| e.app_id.as_str()), Some("antigravity"));
    }

    #[test]
    fn notification_activation_plan_never_cold_spawns_closed_apps_and_wakes_running_window_or_tray()
    {
        let dock = vec![
            // Pinned on Dock but NOT running!
            DockAppEntry {
                app_id: "qoder".to_string(),
                title: "Qoder CN".to_string(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Qoder\Qoder.exe")),
                launch_path: Some(PathBuf::from(r"C:\Apps\Qoder\Qoder.lnk")),
                is_pinned: true,
                is_running: false,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 1,
                hwnds: Vec::new(),
                windows: Vec::new(),
            },
            // Running desktop app with window.
            DockAppEntry {
                app_id: "antigravity".to_string(),
                title: "Antigravity".to_string(),
                exe_path: Some(PathBuf::from(r"C:\Apps\Antigravity\Antigravity.exe")),
                launch_path: None,
                is_pinned: false,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 2,
                hwnds: vec![202],
                windows: Vec::new(),
            },
            // Running Microsoft Edge browser.
            DockAppEntry {
                app_id: "msedge".to_string(),
                title: "Microsoft Edge".to_string(),
                exe_path: Some(PathBuf::from(r"C:\Edge\msedge.exe")),
                launch_path: None,
                is_pinned: true,
                is_running: true,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 3,
                hwnds: vec![101],
                windows: Vec::new(),
            },
        ];
        // App minimized to System Tray (NOT in `dock_entries` visible windows).
        let tray = vec![TrayIconEntry {
            id: "tray-grok".to_string(),
            hwnd: 909,
            uid: 1,
            callback_message: 0x8000,
            version: 4,
            exe_name: "GrokBot.exe".to_string(),
            tooltip: "Grok Bot".to_string(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: true,
            frame_hash: 1,
            frame_revision: 1,
            is_blank_frame: false,
            is_blinking: false,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        }];

        let mk = |app_id: &str,
                  parent_id: Option<&str>,
                  app_name: &str,
                  attribution: &str,
                  launch_arg: &str| crate::os_services::SystemNotificationItem {
            id: 1,
            group_key: app_name.to_ascii_lowercase(),
            app_id: app_id.to_string(),
            parent_id: parent_id.map(str::to_string),
            app_name: app_name.to_string(),
            attribution: attribution.to_string(),
            title: "t".to_string(),
            body: "b".to_string(),
            launch_arg: launch_arg.to_string(),
            activation_type: String::new(),
            logo_override_path: None,
            icon_key: String::new(),
            icon_rgba: None,
            creation_filetime: 100,
            timestamp_unix_secs: 100,
        };

        // 1. Pinned-but-closed app -> MUST NOT cold-spawn!
        let closed_qoder = mk("electron.app.Qoder", None, "Qoder CN", "", "--open-chat=1");
        assert_eq!(
            plan_notification_activation(&closed_qoder, &dock, &tray),
            NotificationActivatePlan::DismissOnlyNotRunning
        );

        // 2. Completely absent closed app (even with https/launch args) -> MUST NOT cold-spawn!
        let closed_other = mk(
            "OtherClosedApp",
            None,
            "省心掌柜",
            "",
            "https://example.com/order/1",
        );
        assert_eq!(
            plan_notification_activation(&closed_other, &dock, &tray),
            NotificationActivatePlan::DismissOnlyNotRunning
        );

        // 3. Running desktop app -> directly focus existing window (no AUMID/exe relaunch).
        let running_ag = mk("electron.app.Antigravity", None, "Antigravity", "", "payload");
        assert_eq!(
            plan_notification_activation(&running_ag, &dock, &tray),
            NotificationActivatePlan::FocusRunningWindow {
                hwnd: 202,
                deep_link_packaged: false,
            }
        );

        // 4. Running packaged Edge web notification with payload -> deep-link into running Edge.
        let running_edge = mk(
            "MSEdge._crx_127001",
            Some("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App"),
            "127.0.0.1",
            "通过 Microsoft Edge",
            "edge-toast-payload",
        );
        assert_eq!(
            plan_notification_activation(&running_edge, &dock, &tray),
            NotificationActivatePlan::FocusRunningWindow {
                hwnd: 101,
                deep_link_packaged: true,
            }
        );

        // 5. Minimized-to-tray running app -> wake existing tray instance (no second process!).
        let tray_grok = mk("electron.app.Grok Bot", None, "Grok Bot", "", "");
        assert_eq!(
            plan_notification_activation(&tray_grok, &dock, &tray),
            NotificationActivatePlan::WakeRunningTray(tray[0].clone())
        );

        // 6. Pure Windows Settings system URI -> allowed to open Settings.
        let win_settings = mk(
            "Windows.SystemToast.Update",
            None,
            "Windows 更新",
            "",
            "ms-settings:windowsupdate",
        );
        assert_eq!(
            plan_notification_activation(&win_settings, &dock, &tray),
            NotificationActivatePlan::OpenSystemSettingsUri(
                "ms-settings:windowsupdate".to_string()
            )
        );
    }

    #[test]
    fn expanded_dock_keep_open_rect_includes_fisheye_headroom_and_12dip_buffer() {
        let rest = DockBoundsDip {
            x: 660.0,
            y: 62.0,
            width: 600.0,
            height: 64.0,
            radius: 16.0,
        };
        // Live fisheye expanded wider by 30 DIP on each side
        let expanded = compute_expanded_dock_keep_open_rect_px(
            (0, 1080 - 132),
            1080,
            rest,
            (630.0, 1290.0),
            1.0,
        );
        // Horizontal: [630 - 12, 1290 + 12] = [618, 1302]
        assert_eq!(expanded.left, 618);
        assert_eq!(expanded.right, 1302);
        // Vertical top: (1080 - 132) + (62 - 26 - 12) = 948 + 24 = 972; bottom = 1080
        assert_eq!(expanded.top, 972);
        assert_eq!(expanded.bottom, 1080);
        assert!(expanded.contains_point(960, 975)); // inside fisheye + 12 DIP buffer
        assert!(!expanded.contains_point(960, 971)); // strictly above expanded box
    }

    #[test]
    fn hysteresis_requires_60ms_dwell_to_wake_and_resets_on_brief_touch() {
        let mut sm = DockAutoHideMachine::new();
        let base = DockAutoHideInput {
            now_ms: 0,
            user_auto_hide: false,
            should_dodge_windows: true,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        };

        // Starts hidden when a maximized/overlapping window is active.
        let d0 = sm.update(base);
        assert!(d0.dodge_mode);
        assert!(!d0.dock_peek_active);
        assert!(d0.should_hide);

        // Touch bottom edge for 59ms -> MUST NOT wake yet.
        assert!(sm.update(DockAutoHideInput { now_ms: 100, cursor_at_bottom_edge: true, ..base }).should_hide);
        assert!(sm.update(DockAutoHideInput { now_ms: 159, cursor_at_bottom_edge: true, ..base }).should_hide);

        // Leave bottom edge briefly at 160ms -> resets dwell timer.
        assert!(sm.update(DockAutoHideInput { now_ms: 160, cursor_at_bottom_edge: false, ..base }).should_hide);

        // Re-touch at 200ms -> still hidden at 240ms (40ms elapsed), wakes at 260ms (60ms elapsed)!
        assert!(sm.update(DockAutoHideInput { now_ms: 200, cursor_at_bottom_edge: true, ..base }).should_hide);
        assert!(sm.update(DockAutoHideInput { now_ms: 240, cursor_at_bottom_edge: true, ..base }).should_hide);
        let wake = sm.update(DockAutoHideInput { now_ms: 260, cursor_at_bottom_edge: true, ..base });
        assert!(wake.dock_peek_active);
        assert!(!wake.should_hide);
    }

    #[test]
    fn hysteresis_keeps_open_in_expanded_box_and_waits_over_180ms_after_leave() {
        let mut sm = DockAutoHideMachine::new();
        let base = DockAutoHideInput {
            now_ms: 0,
            user_auto_hide: true,
            should_dodge_windows: false,
            cursor_at_bottom_edge: true,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        };
        let _ = sm.update(base);
        let wake = sm.update(DockAutoHideInput { now_ms: 60, ..base });
        assert!(wake.dock_peek_active && !wake.should_hide);

        // Move upward into expanded Dock capsule (off bottom 4px strip) -> stays open indefinitely.
        let in_box = sm.update(DockAutoHideInput {
            now_ms: 500,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: true,
            ..base
        });
        assert!(in_box.dock_peek_active && !in_box.should_hide);

        // Leave expanded box at t=1000ms -> still open at t=1180ms (exact 180ms), re-entering at 1150ms cancels timer!
        assert!(!sm.update(DockAutoHideInput { now_ms: 1000, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
        assert!(!sm.update(DockAutoHideInput { now_ms: 1120, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
        assert!(!sm.update(DockAutoHideInput { now_ms: 1150, cursor_at_bottom_edge: false, cursor_in_expanded_dock: true, ..base }).should_hide);

        // Leave again at t=2000ms -> stays open at 2180ms (180ms), hides at 2181ms (> 180ms)!
        assert!(!sm.update(DockAutoHideInput { now_ms: 2000, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
        assert!(!sm.update(DockAutoHideInput { now_ms: 2180, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base }).should_hide);
        let hidden = sm.update(DockAutoHideInput { now_ms: 2181, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, ..base });
        assert!(!hidden.dock_peek_active);
        assert!(hidden.should_hide);
    }

    #[test]
    fn dock_popover_open_holds_peek_visible_even_outside_capsule() {
        let mut sm = DockAutoHideMachine::new();
        let base = DockAutoHideInput {
            now_ms: 0,
            user_auto_hide: false,
            should_dodge_windows: true,
            cursor_at_bottom_edge: true,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        };
        let _ = sm.update(base);
        assert!(!sm.update(DockAutoHideInput { now_ms: 60, ..base }).should_hide);

        // User right-clicks icon and moves pointer up into PopoverWindow (outside Dock capsule) for 5 seconds.
        for t in [200, 1000, 5000] {
            let d = sm.update(DockAutoHideInput {
                now_ms: t,
                cursor_at_bottom_edge: false,
                cursor_in_expanded_dock: false,
                dock_popover_open: true,
                ..base
            });
            assert!(d.dock_peek_active && !d.should_hide);
        }

        // Popover closes at t=5100ms while cursor is outside -> waits > 180ms before hiding.
        assert!(!sm.update(DockAutoHideInput { now_ms: 5100, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false, ..base }).should_hide);
        assert!(!sm.update(DockAutoHideInput { now_ms: 5280, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false, ..base }).should_hide);
        let hid = sm.update(DockAutoHideInput { now_ms: 5281, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false, ..base });
        assert!(!hid.dock_peek_active && hid.should_hide);
    }

    #[test]
    fn exiting_dodge_mode_restores_dock_immediately_and_clicking_visible_dock_stays_smooth() {
        let mut sm = DockAutoHideMachine::new();
        // Tick 0: unobstructed desktop, Dock visible, cursor hovers a Dock icon.
        let desktop = sm.update(DockAutoHideInput {
            now_ms: 0,
            user_auto_hide: false,
            should_dodge_windows: false,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: true,
            dock_popover_open: false,
        });
        assert!(!desktop.dodge_mode && !desktop.should_hide);

        // User clicks icon -> maximized window opens (`should_dodge_windows = true`) while cursor is still in Dock.
        let smooth = sm.update(DockAutoHideInput {
            now_ms: 40,
            user_auto_hide: false,
            should_dodge_windows: true,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: true,
            dock_popover_open: false,
        });
        assert!(smooth.dodge_mode && smooth.dock_peek_active && !smooth.should_hide);

        // Cursor moves into maximized app -> hides after > 180ms.
        assert!(!sm.update(DockAutoHideInput { now_ms: 100, user_auto_hide: false, should_dodge_windows: true, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false }).should_hide);
        assert!(sm.update(DockAutoHideInput { now_ms: 281, user_auto_hide: false, should_dodge_windows: true, cursor_at_bottom_edge: false, cursor_in_expanded_dock: false, dock_popover_open: false }).should_hide);

        // Maximized window is unmaximized/minimized -> Dock immediately reappears.
        let back = sm.update(DockAutoHideInput {
            now_ms: 350,
            user_auto_hide: false,
            should_dodge_windows: false,
            cursor_at_bottom_edge: false,
            cursor_in_expanded_dock: false,
            dock_popover_open: false,
        });
        assert!(!back.dodge_mode && !back.dock_peek_active && !back.should_hide);
    }

    #[test]
    fn spotlight_icon_lru_evicts_oldest_beyond_capacity_and_clears() {
        let mut lru = SpotlightIconLru::new(SPOTLIGHT_ICON_LRU_CAPACITY);
        assert_eq!(SPOTLIGHT_ICON_LRU_CAPACITY, 32);
        for i in 0..SPOTLIGHT_ICON_LRU_CAPACITY {
            lru.insert(format!("app-{i}"), Pixels::new(), true);
        }
        assert_eq!(lru.entries.len(), 32);

        // Touch `app-0` so `app-1` becomes the least recently used entry.
        assert!(lru.get("app-0").is_some());
        lru.insert("app-32".into(), Pixels::new(), true);
        assert_eq!(lru.entries.len(), 32);
        assert!(lru.get("app-0").is_some(), "recently touched key must stay");
        assert!(lru.get("app-1").is_none(), "oldest unaccessed key must evict");
        assert!(lru.get("app-32").is_some());

        lru.clear();
        assert!(lru.entries.is_empty());
    }

    #[test]
    fn motion_config_load_persist_and_seq_tracker_behave_cleanly() {
        let tmp = std::env::temp_dir().join("rune_mac_shell_motion_cfg_test.json");
        let _ = fs::remove_file(&tmp);

        let (def, _) = load_or_init_motion_config_at(Some(&tmp), true);
        assert_eq!(def, MotionConfig::default());
        assert!(tmp.exists());

        let mut custom = def;
        custom.measured.dock_autohide_delay_ms = 0;
        custom.reduce_motion_override = Some(true);
        let mtime = persist_motion_config_at(Some(&tmp), &custom);
        assert!(mtime.is_some());

        let (reloaded, _) = load_or_init_motion_config_at(Some(&tmp), false);
        assert_eq!(reloaded.measured.dock_autohide_delay_ms, 0);
        assert!(reloaded.resolve_effective_reduce_motion(false));
        let _ = fs::remove_file(&tmp);

        let mut tracker = DockWindowSeqTracker::default();
        let make_snap = |fg_hwnd: isize, min2: bool| DockSnapshot {
            apps: vec![DockAppEntry {
                app_id: "code".into(),
                title: "Code".into(),
                exe_path: None,
                launch_path: None,
                is_pinned: true,
                is_running: true,
                is_active: fg_hwnd != 0,
                hwnds: vec![101, 102],
                windows: vec![
                    shell_win32::DockWindowItem {
                        hwnd: 101,
                        title: "W1".into(),
                        is_active: fg_hwnd == 101,
                        is_minimized: false,
                    },
                    shell_win32::DockWindowItem {
                        hwnd: 102,
                        title: "W2".into(),
                        is_active: fg_hwnd == 102,
                        is_minimized: min2,
                    },
                ],
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 0,
            }],
            foreground: shell_win32::ForegroundInfo {
                hwnd: fg_hwnd,
                process_name: "Code.exe".into(),
                app_name: "Code".into(),
                window_title: "W1".into(),
            },
            revision: 1,
        };
        tracker.observe_snapshot(&make_snap(101, false));
        tracker.observe_snapshot(&make_snap(102, false));
        assert!(tracker.active_seq_for(102) > tracker.active_seq_for(101));
        tracker.observe_snapshot(&make_snap(101, true));
        assert!(tracker.minimized_seq_for(102) > 0);
    }

    #[test]
    fn ui_icon_store_prunes_dead_dock_and_tray_pixels_on_one_for_one_replacement() {
        let store = UiIconStore::default();
        let mk_dock = |id: &str| DockAppEntry {
            app_id: id.into(),
            title: id.into(),
            exe_path: None,
            launch_path: None,
            hwnds: Vec::new(),
            windows: Vec::new(),
            is_pinned: false,
            is_running: true,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 1,
        };
        let mk_tray = |id: &str| TrayIconEntry {
            id: id.into(),
            hwnd: 0,
            uid: 1,
            callback_message: 0,
            version: 0,
            exe_name: String::new(),
            tooltip: id.into(),
            icon: None,
            guid: None,
            is_visible: true,
            is_promoted: true,
            frame_hash: 0,
            frame_revision: 0,
            is_blank_frame: false,
            is_blinking: false,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        let _ = store.build_dock_items(&[mk_dock("a"), mk_dock("b"), mk_dock("c")]);
        assert_eq!(store.dock_pixels.lock().unwrap().len(), 3);
        // 1-for-1 swap (`len == 3`) and expansion (`len == 4`) must immediately evict `"c"` and `"d"`.
        let _ = store.build_dock_items(&[mk_dock("a"), mk_dock("b"), mk_dock("d")]);
        {
            let guard = store.dock_pixels.lock().unwrap();
            assert_eq!(guard.len(), 3);
            assert!(!guard.contains_key("c"));
            assert!(guard.contains_key("d"));
        }
        let _ = store.build_dock_items(&[mk_dock("a"), mk_dock("b"), mk_dock("e"), mk_dock("f")]);
        {
            let guard = store.dock_pixels.lock().unwrap();
            assert_eq!(guard.len(), 4);
            assert!(!guard.contains_key("d"));
        }

        let _ = store.build_tray_items(&[mk_tray("t1"), mk_tray("t2"), mk_tray("t3")]);
        assert_eq!(store.tray_pixel_cache_len(), 3);
        let _ = store.build_tray_items(&[mk_tray("t1"), mk_tray("t2"), mk_tray("t4")]);
        assert_eq!(store.tray_pixel_cache_len(), 3);
        assert!(store.tray_pixel_signature((0, 1), "t3").is_none());
        assert!(store.tray_pixel_signature((0, 1), "t4").is_some());
    }

    #[test]
    fn launcher_icon_lru_retains_large_catalog_and_evicts_least_recently_used() {
        const { assert!(APPS_LAUNCHER_ICON_CACHE_CAPACITY >= 256) };
        let mut lru = LauncherIconLru::new(3);
        lru.insert("a".into(), 2, 2, vec![1; 16]);
        lru.insert("b".into(), 2, 2, vec![2; 16]);
        lru.insert("c".into(), 2, 2, vec![3; 16]);
        // Touch "a" so "b" becomes least-recently-used.
        assert!(lru.get("a").is_some());
        lru.insert("d".into(), 2, 2, vec![4; 16]);
        assert!(lru.get("a").is_some());
        assert!(lru.get("b").is_none());
        assert!(lru.get("c").is_some());
        assert!(lru.get("d").is_some());
    }

    #[test]
    fn wallpaper_top_strip_luma_and_hysteresis_adapt_menubar_polarity() {
        // 10x10 top-down BGRA image: bright white top 2 rows, dark bottom 8 rows.
        let mut bgra = vec![0u8; 10 * 10 * 4];
        for row in 0..2 {
            for col in 0..10 {
                let off = (row * 10 + col) * 4;
                bgra[off] = 240;
                bgra[off + 1] = 240;
                bgra[off + 2] = 240;
                bgra[off + 3] = 255;
            }
        }
        let top_luma = compute_wallpaper_top_strip_luma(&bgra, 10, 10).expect("top strip luma");
        let bot_luma =
            compute_wallpaper_bottom_strip_luma(&bgra, 10, 10).expect("bottom strip luma");
        assert!(top_luma > 0.90);
        assert!(bot_luma < 0.05);

        // Hysteresis (`> 0.56` turns light on, `<= 0.48` turns off, deadband preserves prior).
        let mut mb = MenuBarState::default();
        assert!(!mb.light_wallpaper_top);
        assert!(!mb.update_wallpaper_top_contrast_for_luma(0.52));
        assert!(mb.update_wallpaper_top_contrast_for_luma(top_luma));
        assert!(mb.update_wallpaper_top_contrast_for_luma(0.52));
        assert!(!mb.update_wallpaper_top_contrast_for_luma(0.45));
    }

    fn make_solid_tray_icon(w: u32, h: u32, rgba: [u8; 4]) -> IconRgba {
        let mut pixels = Vec::with_capacity((w as usize) * (h as usize) * 4);
        for _ in 0..(w as usize * h as usize) {
            pixels.extend_from_slice(&rgba);
        }
        IconRgba {
            width: w,
            height: h,
            pixels,
        }
    }

    fn make_test_headless_runtime(
        tag: &str,
    ) -> (
        ShellRuntime,
        Arc<std::sync::atomic::AtomicUsize>,
        Arc<std::sync::atomic::AtomicUsize>,
        Arc<std::sync::atomic::AtomicUsize>,
        Vec<PathBuf>,
    ) {
        use std::sync::atomic::AtomicUsize;

        let pid = std::process::id();
        let base = std::env::temp_dir().join(format!("rune_shell_tray_test_{tag}_{pid}"));
        let pin_path = base.with_extension("pins.json");
        let settings_path = base.with_extension("settings.json");
        let _ = fs::remove_file(&pin_path);
        let _ = fs::remove_file(&settings_path);

        let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
            0, 0, 2560, 1440, 144,
        ));
        let icon_store = Arc::new(UiIconStore::default());
        let mb_app = rune::App::new(rune::AppSpec::new(
            "Test Primary MenuBar",
            layout.menubar_size_dip,
            MenuBarState::default,
            shell_ui::menubar_view,
        ));
        let dock_app = rune::App::new(rune::AppSpec::new(
            "Test Dock",
            layout.dock_size_dip,
            DockState::default,
            shell_ui::dock_view,
        ));
        let pop_app = rune::App::new(rune::AppSpec::new(
            "Test Popover",
            (320.0, 240.0),
            PopoverState::default,
            shell_ui::popover_view,
        ));
        let sp_app = rune::App::new(rune::AppSpec::new(
            "Test Spotlight",
            (640.0, 64.0),
            SpotlightState::default,
            shell_ui::spotlight_view,
        ));

        let pin_store = PinStore::load_or_seed_at(pin_path.clone(), Vec::new);
        let settings_store = ShellSettingsStore::load_or_default_at(settings_path.clone());
        let runtime = ShellRuntime::new(
            layout,
            true,
            icon_store,
            mb_app.handle(),
            dock_app.handle(),
            pop_app.handle(),
            sp_app.handle(),
            Vec::new(),
            pin_store,
            settings_store,
            UiLocale::EnUs,
            false,
            None,
        );

        let primary_wakes = Arc::new(AtomicUsize::new(0));
        let pw = Arc::clone(&primary_wakes);
        runtime.set_menubar_wake(Arc::new(move || {
            pw.fetch_add(1, Ordering::AcqRel);
        }));

        let sec1_wakes = Arc::new(AtomicUsize::new(0));
        let s1w = Arc::clone(&sec1_wakes);
        let sec1_app = rune::App::new(rune::AppSpec::new(
            "Test Secondary MenuBar 1",
            (1920.0, shell_ui::MENUBAR_HEIGHT_DIP),
            MenuBarState::default,
            shell_ui::menubar_view,
        ));
        runtime.register_secondary_menubar_handle(
            0x2001,
            sec1_app.handle(),
            Arc::new(move || {
                s1w.fetch_add(1, Ordering::AcqRel);
            }),
            0x9001,
        );

        let sec2_wakes = Arc::new(AtomicUsize::new(0));
        let s2w = Arc::clone(&sec2_wakes);
        let sec2_app = rune::App::new(rune::AppSpec::new(
            "Test Secondary MenuBar 2",
            (1920.0, shell_ui::MENUBAR_HEIGHT_DIP),
            MenuBarState::default,
            shell_ui::menubar_view,
        ));
        runtime.register_secondary_menubar_handle(
            0x2002,
            sec2_app.handle(),
            Arc::new(move || {
                s2w.fetch_add(1, Ordering::AcqRel);
            }),
            0x9002,
        );

        (
            runtime,
            primary_wakes,
            sec1_wakes,
            sec2_wakes,
            vec![pin_path, settings_path],
        )
    }

    #[test]
    fn tray_app_scenario1_intentional_blank_forbids_stage_c_and_preserves_slot_width() {
        use shell_win32::{
            RawToolbarSlotSample, TRAY_POLL_INTERVAL_MS, TrayIconFrame, TrayScanner,
            TrayToolbarContainer,
        };

        assert_eq!(TRAY_POLL_INTERVAL_MS, 120);
        let store = UiIconStore::default();
        let mut scanner = TrayScanner::new(32);
        let green = make_solid_tray_icon(32, 32, [7, 193, 96, 255]);
        let blue = make_solid_tray_icon(32, 32, [0, 122, 255, 255]);

        let mk_sample = |hwnd: isize, uid: u32, hicon: isize, tip: &str, exe: &str| {
            RawToolbarSlotSample {
                container: TrayToolbarContainer::SysPagerPromoted,
                owner_hwnd: hwnd,
                uid,
                raw_hicon: hicon,
                tooltip: tip.into(),
                exe_path: exe.into(),
                hwnd_valid: true,
                is_promoted: true,
                ..Default::default()
            }
        };

        let sample_clash = mk_sample(0x4101, 1, 0xA001, "Clash", r"C:\Apps\clash.exe");
        let sample_wechat_on = mk_sample(0x4102, 2, 0xB001, "WeChat", r"C:\Apps\WeChat.exe");
        let sample_wechat_blank = mk_sample(0x4102, 2, 0xB002, "WeChat", r"C:\Apps\WeChat.exe");

        // 1. Visible frame (`green`).
        let r1 = scanner.poll_with_snapshot(
            1_000,
            &[sample_clash.clone(), sample_wechat_on.clone()],
            |s| match s.raw_hicon {
                0xA001 => TrayIconFrame::Visible(blue.clone()),
                0xB001 => TrayIconFrame::Visible(green.clone()),
                _ => TrayIconFrame::InvalidOrMissing,
            },
            |_| panic!("Stage C must NOT run when HICON decoded cleanly"),
        );
        assert_eq!(r1.stage_c_fallback_count, 0);
        let ui1 = store.build_tray_items(&r1.entries);
        assert_eq!(ui1.len(), 2);
        assert_eq!(store.tray_pixel_cache_len(), 2);
        let wechat_px_id = store
            .tray_pixel_signature((0x4102, 2), &ui1[1].id)
            .expect("wechat cached")
            .0;
        assert!(!ui1[1].is_blank_frame);
        assert!(ui1[1].has_icon);

        let mut rt = rune::Runtime::new(
            MenuBarState {
                active_app_name: "Finder".into(),
                clock_text: "10:00".into(),
                ..Default::default()
            },
            shell_ui::menubar_view,
            (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
            rune::Env::new(true, 1.5),
        );
        rt.poll = Some(shell_ui::menubar_poll);
        rt.update(|s, _| s.set_tray_items_explicit(ui1.clone()));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let key_clash = format!("menubar-tray-item-{}", ui1[0].id);
        let key_wechat = format!("menubar-tray-item-{}", ui1[1].id);
        let clash_rect_1 = rt.presented(&key_clash).expect("clash 1").0;
        let wechat_rect_1 = rt.presented(&key_wechat).expect("wechat 1").0;

        // 2. Intentional transparent blink-off frame (`raw_hicon = 0xB002`):
        //    Stage C fallback MUST NOT fire; slot stays in-place with blank transparent frame.
        let r2 = scanner.poll_with_snapshot(
            1_450,
            &[sample_clash.clone(), sample_wechat_blank],
            |s| match s.raw_hicon {
                0xA001 => TrayIconFrame::Visible(blue.clone()),
                0xB002 => TrayIconFrame::IntentionalBlank,
                _ => TrayIconFrame::InvalidOrMissing,
            },
            |_| panic!("Stage C MUST NOT be invoked on IntentionalBlank blink frame"),
        );
        assert_eq!(r2.stage_c_fallback_count, 0);
        assert_eq!(r2.entries.len(), 2);
        assert!(r2.entries[1].is_visible);
        assert!(r2.entries[1].is_blank_frame);
        assert_eq!(r2.entries[1].frame_hash, BLANK_FRAME_HASH);
        assert_eq!(r2.entries[1].frame_revision, r1.entries[1].frame_revision + 1);

        let ui2 = store.build_tray_items(&r2.entries);
        assert_eq!(store.tray_pixel_cache_len(), 2);
        assert_eq!(
            store
                .tray_pixel_signature((0x4102, 2), &ui2[1].id)
                .expect("wechat stays warm")
                .0,
            wechat_px_id,
            "IntentionalBlank must preserve the Pixels slot handle without reallocation"
        );
        assert!(ui2[1].is_blank_frame);
        assert!(ui2[1].is_effectively_blank());
        assert!(!ui2[1].has_icon);
        assert_eq!(ui2[1].frame_hash, BLANK_FRAME_HASH);

        rt.update(|s, _| s.set_tray_items_explicit(ui2.clone()));
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.presented(&key_clash).expect("clash 2").0,
            clash_rect_1,
            "adjacent slot must have 0.0 px horizontal jitter during IntentionalBlank"
        );
        assert_eq!(
            rt.presented(&key_wechat).expect("wechat 2").0,
            wechat_rect_1,
            "blank tray slot must preserve exact fixed 22x22 DIP bounds"
        );

        // 3. Recovery back to Visible (`green`) reuses the exact same Pixels handle.
        let r3 = scanner.poll_with_snapshot(
            1_900,
            &[sample_clash, sample_wechat_on],
            |s| match s.raw_hicon {
                0xA001 => TrayIconFrame::Visible(blue.clone()),
                0xB001 => TrayIconFrame::Visible(green.clone()),
                _ => TrayIconFrame::InvalidOrMissing,
            },
            |_| panic!("Stage C must not fire on blink recovery"),
        );
        let ui3 = store.build_tray_items(&r3.entries);
        assert!(!ui3[1].is_blank_frame);
        assert!(ui3[1].has_icon);
        assert_eq!(ui3[1].frame_revision, r2.entries[1].frame_revision + 1);
        assert_eq!(
            store
                .tray_pixel_signature((0x4102, 2), &ui3[1].id)
                .expect("wechat recovered")
                .0,
            wechat_px_id
        );
    }

    #[test]
    fn tray_app_scenario2_nis_hidden_450ms_ghost_hold_and_post_1200ms_eviction() {
        use shell_win32::{
            NIS_HIDDEN_FLAG, RawToolbarSlotSample, TRAY_GHOST_HOLD_MS, TrayIconFrame, TrayScanner,
            TrayToolbarContainer,
        };

        assert_eq!(TRAY_GHOST_HOLD_MS, 1_200);
        let (runtime, pw, s1w, s2w, cleanup_paths) = make_test_headless_runtime("nis_ghost");
        let mut scanner = TrayScanner::new(32);
        let green = make_solid_tray_icon(32, 32, [16, 200, 120, 255]);

        let mk = |dw_state: u32| {
            vec![RawToolbarSlotSample {
                container: TrayToolbarContainer::SysPagerPromoted,
                owner_hwnd: 0x5201,
                uid: 9,
                raw_hicon: 0xC001,
                dw_state,
                tooltip: "Feishu".into(),
                exe_path: r"C:\Apps\Feishu.exe".into(),
                hwnd_valid: true,
                is_promoted: true,
                ..Default::default()
            }]
        };

        // Initial visible frame at t=0.
        let p0 = scanner.poll_with_snapshot(
            0,
            &mk(0),
            |_| TrayIconFrame::Visible(green.clone()),
            |_| None,
        );
        assert!(runtime.dispatch_live_tray_snapshot(p0.entries));
        assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);
        let slot_id = runtime.tray_entries.read().unwrap()[0].id.clone();
        let base_px_id = runtime
            .icon_store
            .tray_pixel_signature((0x5201, 9), &slot_id)
            .expect("cached")
            .0;

        // Toggle `NIS_HIDDEN_FLAG` every 450 ms (strictly within 1200 ms Ghost Hold).
        for &(now_ms, hidden) in &[
            (450u64, true),
            (900, false),
            (1_350, true),
            (1_800, false),
        ] {
            let res = scanner.poll_with_snapshot(
                now_ms,
                &mk(if hidden { NIS_HIDDEN_FLAG } else { 0 }),
                |_| TrayIconFrame::Visible(green.clone()),
                |_| panic!("Stage C must NOT fire during Ghost Hold"),
            );
            assert_eq!(res.entries.len(), 1, "slot must stay in-place at t={now_ms}");
            assert_eq!(res.entries[0].is_blank_frame, hidden);
            assert!(runtime.dispatch_live_tray_snapshot(res.entries));
            assert_eq!(runtime.tray_entries.read().unwrap().len(), 1);
            assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);
            assert_eq!(
                runtime
                    .icon_store
                    .tray_pixel_signature((0x5201, 9), &slot_id)
                    .expect("same handle during ghost hold")
                    .0,
                base_px_id
            );
        }
        assert_eq!(pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire));
        assert_eq!(pw.load(Ordering::Acquire), s2w.load(Ordering::Acquire));

        // Now keep `NIS_HIDDEN_FLAG` continuously for > 1200 ms (`2000 -> 3300 ms`).
        let p_hide = scanner.poll_with_snapshot(
            2_000,
            &mk(NIS_HIDDEN_FLAG),
            |_| TrayIconFrame::Visible(green.clone()),
            |_| None,
        );
        assert_eq!(p_hide.entries.len(), 1);
        assert!(p_hide.entries[0].is_blank_frame);
        assert!(runtime.dispatch_live_tray_snapshot(p_hide.entries));
        assert_eq!(runtime.icon_store.tray_pixel_cache_len(), 1);

        let p_expired = scanner.poll_with_snapshot(
            3_300,
            &mk(NIS_HIDDEN_FLAG),
            |_| TrayIconFrame::Visible(green.clone()),
            |_| None,
        );
        assert!(p_expired.entries.is_empty(), "must remove after > 1200 ms continuous hide");
        assert!(runtime.dispatch_live_tray_snapshot(p_expired.entries));
        assert!(runtime.tray_entries.read().unwrap().is_empty());
        assert_eq!(
            runtime.icon_store.tray_pixel_cache_len(),
            0,
            "evicted slot must drop Pixels handle immediately to prevent VRAM leak"
        );

        for p in cleanup_paths {
            let _ = fs::remove_file(p);
        }
    }

    #[test]
    fn tray_app_scenario3_2000_frame_revisions_reuse_single_slot_zero_leak_across_all_monitors() {
        let store = UiIconStore::default();
        let runtime_id = (0x7001_isize, 7_u32);
        let mk_entry = |rev: u64, rgba: [u8; 4], is_blank: bool| TrayIconEntry {
            id: "wechat-runtime".into(),
            hwnd: runtime_id.0,
            uid: runtime_id.1,
            tooltip: "WeChat".into(),
            icon: (!is_blank).then(|| make_solid_tray_icon(32, 32, rgba)),
            is_visible: true,
            is_promoted: true,
            frame_hash: if is_blank {
                BLANK_FRAME_HASH
            } else {
                0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(rev) | 1
            },
            frame_revision: rev,
            is_blank_frame: is_blank,
            is_blinking: true,
            ..Default::default()
        };

        // 3 independent MenuBar runtimes (primary @ 150% DPI + 2 secondaries @ 100% & 125% DPI).
        let mut monitor_rts: Vec<rune::Runtime<MenuBarState>> = [1.5_f32, 1.0_f32, 1.25_f32]
            .into_iter()
            .map(|scale| {
                let mut rt = rune::Runtime::new(
                    MenuBarState {
                        active_app_name: "Finder".into(),
                        clock_text: "10:31".into(),
                        ..Default::default()
                    },
                    shell_ui::menubar_view,
                    (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
                    rune::Env::new(true, scale),
                );
                rt.poll = Some(shell_ui::menubar_poll);
                rt
            })
            .collect();

        let first_items = store.build_tray_items(&[mk_entry(1, [7, 193, 96, 255], false)]);
        assert_eq!(store.tray_pixel_cache_len(), 1);
        let initial_px_id = store
            .tray_pixel_signature(runtime_id, "wechat-runtime")
            .expect("cached")
            .0;
        let initial_px_handle = first_items[0].icon.clone();
        for rt in &mut monitor_rts {
            let items = first_items.clone();
            rt.update(move |s, _| s.set_tray_items_explicit(items));
            rt.frame(0.0);
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.images.pages.len(), 1);
        }
        let baseline_page_bytes: Vec<usize> = monitor_rts
            .iter()
            .map(|rt| rt.images.pages[0].pixel_bytes())
            .collect();

        // 2,000 consecutive frame_revision updates (visible + blank blink cycles).
        let mut expected_uploads: u64 = 1;
        for rev in 2..=2_000_u64 {
            let is_blank = rev % 4 == 0;
            let rgba = [
                ((rev * 29) % 250 + 1) as u8,
                ((rev * 53) % 250 + 1) as u8,
                ((rev * 97) % 250 + 1) as u8,
                255,
            ];
            let items = store.build_tray_items(&[mk_entry(rev, rgba, is_blank)]);
            if !is_blank {
                expected_uploads += 1;
            }

            assert_eq!(
                store.tray_pixel_cache_len(),
                1,
                "cache size must stay strictly constant at rev={rev}"
            );
            assert_eq!(
                store
                    .tray_pixel_signature(runtime_id, "wechat-runtime")
                    .expect("still cached")
                    .0,
                initial_px_id,
                "Pixels handle ID must stay identical (in-place overwrite) at rev={rev}"
            );
            assert_eq!(store.tray_pixel_revision(runtime_id, "wechat-runtime"), Some(rev));

            // Periodically drive all 3 monitors' Rune renderers to prove every monitor's
            // ImageAtlas reuses the exact same slot with 0 page/byte growth.
            if rev <= 10 || rev % 100 == 0 || rev == 2_000 {
                for (m_idx, rt) in monitor_rts.iter_mut().enumerate() {
                    let cloned = items.clone();
                    rt.update(move |s, _| s.set_tray_items_explicit(cloned));
                    rt.frame(1.0 / 60.0);
                    assert_eq!(
                        rt.images.pages.len(),
                        1,
                        "monitor #{m_idx} atlas page count must not grow at rev={rev}"
                    );
                    assert_eq!(
                        rt.images.pages[0].pixel_bytes(),
                        baseline_page_bytes[m_idx],
                        "monitor #{m_idx} atlas bytes must remain constant at rev={rev}"
                    );
                }
            }
        }
        assert_eq!(store.tray_pixel_upload_count(), expected_uploads);

        // Permanently removing the slot drops its Pixels handle everywhere (across ALL N monitors)
        // and reclaims atlas slots on every monitor.
        let empty = store.build_tray_items(&[]);
        assert!(empty.is_empty());
        assert_eq!(store.tray_pixel_cache_len(), 0);
        drop(first_items);
        drop(initial_px_handle);

        // Pass 1: broadcast the removal to ALL 3 monitors first so every monitor drops its
        // `TrayIconViewItem` clone of `Pixels` (`Arc<FrameInner>` strong_count -> 0).
        for rt in &mut monitor_rts {
            rt.update(|s, _| s.set_tray_items_explicit(Vec::new()));
            rt.frame(1.0 / 60.0);
        }
        // Pass 2: next frame / `end_frame` reclaims the freed atlas slots on all 3 monitors.
        for (m_idx, rt) in monitor_rts.iter_mut().enumerate() {
            rt.frame(1.0 / 60.0);
            rt.images.end_frame();
            assert!(
                rt.images.pages.is_empty(),
                "monitor #{m_idx} atlas must reclaim removed tray slot pages completely"
            );
        }
    }

    #[test]
    fn tray_app_scenario4_collapsed_auto_peek_multimon_wakeup_click_clear_and_0fps_idle() {
        use shell_win32::{
            RawToolbarSlotSample, TRAY_BLINK_IDLE_CLEAR_MS, TrayIconFrame, TrayScanner,
            TrayToolbarContainer,
        };

        assert_eq!(TRAY_BLINK_IDLE_CLEAR_MS, 2_200);
        let (runtime, pw, s1w, s2w, cleanup_paths) =
            make_test_headless_runtime("auto_peek_multimon");
        let click_log: Arc<Mutex<Vec<(TrayRuntimeKey, String)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let click_log_cb = Arc::clone(&click_log);
        runtime.set_tray_click_notify(Arc::new(move |key, id| {
            click_log_cb.lock().unwrap().push((key, id.to_string()));
        }));

        let mut scanner = TrayScanner::new(32);
        let pinned_icon = make_solid_tray_icon(32, 32, [0, 122, 255, 255]);
        let wx_icon = make_solid_tray_icon(32, 32, [7, 193, 96, 255]);

        let pinned_sample = RawToolbarSlotSample {
            container: TrayToolbarContainer::SysPagerPromoted,
            owner_hwnd: 0x6001,
            uid: 1,
            raw_hicon: 0xD001,
            tooltip: "Clash".into(),
            exe_path: r"C:\Apps\clash.exe".into(),
            hwnd_valid: true,
            is_promoted: true,
            ..Default::default()
        };
        let mk_wx_collapsible = |hicon: isize| RawToolbarSlotSample {
            container: TrayToolbarContainer::OverflowWindow,
            owner_hwnd: 0x6002,
            uid: 2,
            raw_hicon: hicon,
            tooltip: "WeChat".into(),
            exe_path: r"C:\Apps\WeChat.exe".into(),
            hwnd_valid: true,
            is_promoted: false,
            ..Default::default()
        };

        let decode = |s: &RawToolbarSlotSample| match s.raw_hicon {
            0xD001 => TrayIconFrame::Visible(pinned_icon.clone()),
            0xE001 => TrayIconFrame::Visible(wx_icon.clone()),
            0xE002 => TrayIconFrame::IntentionalBlank,
            _ => TrayIconFrame::InvalidOrMissing,
        };

        let mut mb_rt = rune::Runtime::new(
            MenuBarState {
                active_app_name: "Finder".into(),
                clock_text: "10:31".into(),
                tray_expanded: false,
                tray_zones_explicit: true,
                reduce_motion: true,
                ..Default::default()
            },
            shell_ui::menubar_view,
            (1440.0, shell_ui::MENUBAR_HEIGHT_DIP),
            rune::Env::new(true, 1.0),
        );
        mb_rt.poll = Some(shell_ui::menubar_poll);

        // 1. Initial steady poll at t=0 -> wakes all 3 monitors exactly once.
        let r0 = scanner.poll_with_snapshot(
            0,
            &[mk_wx_collapsible(0xE001), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert!(runtime.dispatch_live_tray_snapshot(r0.entries));
        assert_eq!((pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)), (1, 1, 1));

        // 2. Unchanged polls at t=120, 240 -> 0 wakeups across ALL 3 monitors (`0 fps` idle!).
        for now_ms in [120u64, 240] {
            let r_idle = scanner.poll_with_snapshot(
                now_ms,
                &[mk_wx_collapsible(0xE001), pinned_sample.clone()],
                decode,
                |_| None,
            );
            assert_eq!(r_idle.gdi_decode_count, 0, "idle 120ms tick must do 0 GDI decodes");
            assert!(!runtime.dispatch_live_tray_snapshot(r_idle.entries));
            assert_eq!(
                (pw.load(Ordering::Acquire), s1w.load(Ordering::Acquire), s2w.load(Ordering::Acquire)),
                (1, 1, 1),
                "unchanged snapshot at t={now_ms} must emit 0 MenuBar wakeups"
            );
        }

        // 3. 3 switches within 1.0 s (`400ms blank -> 700ms visible -> 1000ms blank`) ->
        //    `is_blinking == true`, wakes all 3 monitors, and auto-peeks in collapsed strip
        //    WITHOUT mutating persistent `is_promoted == false`.
        let mut last_ui_items = Vec::new();
        for &(now_ms, hicon) in &[(400u64, 0xE002_isize), (700, 0xE001), (1_000, 0xE002)] {
            let r = scanner.poll_with_snapshot(
                now_ms,
                &[mk_wx_collapsible(hicon), pinned_sample.clone()],
                decode,
                |_| None,
            );
            assert!(runtime.dispatch_live_tray_snapshot(r.entries));
            let entries = runtime.tray_entries.read().unwrap().clone();
            last_ui_items = runtime.icon_store.build_tray_items(&entries);
        }
        let wakes_after_blink = pw.load(Ordering::Acquire);
        assert_eq!(wakes_after_blink, 4);
        assert_eq!(s1w.load(Ordering::Acquire), wakes_after_blink);
        assert_eq!(s2w.load(Ordering::Acquire), wakes_after_blink);

        let wx_entry = runtime
            .tray_entries
            .read()
            .unwrap()
            .iter()
            .find(|e| e.hwnd == 0x6002)
            .cloned()
            .expect("wechat entry");
        assert!(wx_entry.is_blinking, "3 switches in 1.0 s must activate is_blinking");
        assert!(!wx_entry.is_promoted, "auto-peek must NOT mutate persistent Collapsible zone");

        mb_rt.update(|s, _| s.set_tray_items_explicit(last_ui_items.clone()));
        mb_rt.frame(0.0);
        mb_rt.frame(1.0 / 60.0);
        assert!(mb_rt.state.tray_has_auto_peek(), "collapsed MenuBar must auto-peek blinking icon");
        let wx_key = format!("menubar-tray-item-{}", wx_entry.id);
        assert!(
            mb_rt.presented(&wx_key).is_some(),
            "auto-peeking Collapsible icon must be rendered in collapsed strip"
        );

        // 4. 2.5 s idle (`t = 1000 -> 3500`, > 2200 ms) -> `is_blinking` clears, wakes all 3
        //    monitors once to retract, then subsequent ticks wake 0 monitors (`0 fps` idle).
        let r_clear = scanner.poll_with_snapshot(
            3_500,
            &[mk_wx_collapsible(0xE002), pinned_sample.clone()],
            decode,
            |_| None,
        );
        assert!(runtime.dispatch_live_tray_snapshot(r_clear.entries));
        let wakes_after_clear = pw.load(Ordering::Acquire);
        assert_eq!(wakes_after_clear, wakes_after_blink + 1);
        assert_eq!(s1w.load(Ordering::Acquire), wakes_after_clear);
        assert_eq!(s2w.load(Ordering::Acquire), wakes_after_clear);

        let retracted_items = runtime
            .icon_store
            .build_tray_items(&runtime.tray_entries.read().unwrap());
        assert!(!retracted_items.iter().find(|i| i.id == wx_entry.id).unwrap().is_blinking);
        mb_rt.update(|s, _| s.set_tray_items_explicit(retracted_items));
        mb_rt.frame(1.0 / 60.0);
        assert!(!mb_rt.state.tray_has_auto_peek(), "auto-peek must retract after 2.5 s idle");
        assert!(mb_rt.presented(&wx_key).is_none());

        // Subsequent unchanged polls after retraction emit ZERO wakeups across all 3 monitors.
        for now_ms in [3_620u64, 3_740] {
            let r_quiet = scanner.poll_with_snapshot(
                now_ms,
                &[mk_wx_collapsible(0xE002), pinned_sample.clone()],
                decode,
                |_| None,
            );
            assert!(!runtime.dispatch_live_tray_snapshot(r_quiet.entries));
            assert_eq!(pw.load(Ordering::Acquire), wakes_after_clear);
            assert_eq!(s1w.load(Ordering::Acquire), wakes_after_clear);
            assert_eq!(s2w.load(Ordering::Acquire), wakes_after_clear);
        }

        // 5. Re-trigger blinking and verify lock-free click-to-clear immediately notifies
        //    `TrayTracker` hook, clears `tray_entries.is_blinking`, and wakes all 3 monitors.
        for &(now_ms, hicon) in &[(4_000u64, 0xE001_isize), (4_300, 0xE002), (4_600, 0xE001)] {
            let r = scanner.poll_with_snapshot(
                now_ms,
                &[mk_wx_collapsible(hicon), pinned_sample.clone()],
                decode,
                |_| None,
            );
            let _ = runtime.dispatch_live_tray_snapshot(r.entries);
        }
        assert!(
            runtime
                .tray_entries
                .read()
                .unwrap()
                .iter()
                .find(|e| e.hwnd == 0x6002)
                .unwrap()
                .is_blinking
        );
        let wakes_before_click = pw.load(Ordering::Acquire);
        assert!(runtime.notify_tray_slot_clicked((0x6002, 2), &wx_entry.id));
        assert_eq!(
            *click_log.lock().unwrap(),
            vec![((0x6002, 2), wx_entry.id.clone())]
        );
        assert!(
            !runtime
                .tray_entries
                .read()
                .unwrap()
                .iter()
                .find(|e| e.hwnd == 0x6002)
                .unwrap()
                .is_blinking
        );
        assert_eq!(pw.load(Ordering::Acquire), wakes_before_click + 1);
        assert_eq!(s1w.load(Ordering::Acquire), wakes_before_click + 1);
        assert_eq!(s2w.load(Ordering::Acquire), wakes_before_click + 1);

        for p in cleanup_paths {
            let _ = fs::remove_file(p);
        }
    }

    #[test]
    fn format_menubar_network_tooltip_covers_dual_stack_zh_and_en_states() {
        let mut net = crate::os_services::NetworkStatusSnapshot {
            has_wifi_adapter: true,
            wifi_radio_on: true,
            wifi_connected: true,
            ssid: Some("Studio-5G".into()),
            ..Default::default()
        };
        let mut eth = crate::os_services::EthernetStatusSnapshot {
            any_connected: true,
            primary_speed_bps: Some(2_500_000_000),
            ..Default::default()
        };

        assert_eq!(
            format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
            "无线：Studio-5G · 有线 2.5 Gbps"
        );
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
            "Wi-Fi: Studio-5G · Wired 2.5 Gbps"
        );

        // Wired only
        net.wifi_connected = false;
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
            "有线网络：已连接 · 2.5 Gbps"
        );
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
            "Wired: Connected · 2.5 Gbps"
        );

        // Wi-Fi only (no internet)
        eth.any_connected = false;
        net.wifi_connected = true;
        net.link_state = crate::os_services::NetworkLinkState::NoInternet(80);
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
            "无线网络：Studio-5G（无互联网）"
        );
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
            "Wi-Fi: Studio-5G (No Internet)"
        );

        // Disconnected with Wi-Fi radio off
        net.wifi_connected = false;
        net.wifi_radio_on = false;
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::ZhCn, &net, &eth),
            "网络：未连接（无线已关闭）"
        );
        assert_eq!(
            format_menubar_network_tooltip(UiLocale::EnUs, &net, &eth),
            "Network: Not Connected (Wi-Fi Off)"
        );
    }
}
