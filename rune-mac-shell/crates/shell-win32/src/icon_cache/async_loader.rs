use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use crate::dock_store::{APPS_LAUNCHER_APP_ID, extract_recycle_bin_icon};
use crate::icons::{
    DEFAULT_ICON_SIZE, IconRgba, StraightIconRgba, apply_squircle_tile_bleed,
    build_apps_launcher_icon_bleed, default_placeholder_app_icon_straight,
    default_placeholder_folder_icon_straight, default_placeholder_recycle_bin_icon_straight,
    extract_icon_for_app, extract_icon_from_path, load_custom_icon_from_path,
    normalize_icon_to_square,
};
use crate::window_tracker::DockAppEntry;
use crate::{ComGuard, is_process_shutting_down};

use super::cache_key::{IconCacheKey, dock_entry_is_disk_cacheable};
use super::disk_cache::DiskIconCache;

/// Bounded channel capacities for [`AsyncDockIconLoader`] request & completion queues.
const ICON_LOADER_CHANNEL_CAPACITY: usize = 256;

/// Result of a synchronous non-blocking Tier-1/Tier-2 icon lookup on the UI thread.
#[derive(Debug, Clone)]
pub enum DockIconLookup {
    /// Warm binary disk cache hit: ready for immediate GPU upload (`< 1 ms`, zero COM/GDI).
    Hit(StraightIconRgba),
    /// Disk cache miss: carries an instant procedural placeholder icon for Frame-0 rendering while
    /// the background STA COM worker extracts and persists the real icon asynchronously.
    Pending(StraightIconRgba),
}

/// Identifies which Dock slot a completed asynchronous icon extraction belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DockIconReadyKind {
    App { app_id: String, style_hash: u64 },
    RecycleBin { is_empty: bool },
    Folder { key: String },
}

/// Completed background icon extraction delivered over [`AsyncDockIconLoader`]'s `mpsc` channel.
#[derive(Debug, Clone)]
pub struct DockIconReady {
    pub kind: DockIconReadyKind,
    /// Extracted normalized straight-alpha RGBA8 icon, or `None` if all extraction tiers failed.
    pub icon: Option<StraightIconRgba>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct InFlightKey {
    kind: DockIconReadyKind,
    cache_key: IconCacheKey,
}

enum IconLoaderJob {
    App {
        entry: DockAppEntry,
        target_px: u32,
        icon_tiles: bool,
        custom_override: Option<PathBuf>,
        style_hash: u64,
        cache_key: IconCacheKey,
        persist: bool,
    },
    RecycleBin {
        is_empty: bool,
        target_px: u32,
        cache_key: IconCacheKey,
    },
    Folder {
        key: String,
        path: PathBuf,
        target_px: u32,
        cache_key: IconCacheKey,
    },
    #[cfg(test)]
    TestPanic {
        app_id: String,
        style_hash: u64,
        cache_key: IconCacheKey,
    },
}

type WakeCallback = Arc<dyn Fn() + Send + Sync>;

/// Two-tier non-blocking Dock icon loader combining an ultra-fast binary [`DiskIconCache`] with
/// a dedicated STA COM background worker thread and a bounded `mpsc` completion channel.
pub struct AsyncDockIconLoader {
    cache: DiskIconCache,
    req_tx: Mutex<Option<mpsc::SyncSender<IconLoaderJob>>>,
    res_rx: Mutex<mpsc::Receiver<DockIconReady>>,
    in_flight: Arc<Mutex<HashSet<InFlightKey>>>,
    on_ready_wake: Arc<Mutex<Option<WakeCallback>>>,
    pub(super) ready_count: Arc<AtomicUsize>,
}

impl AsyncDockIconLoader {
    /// Starts an [`AsyncDockIconLoader`] backed by `%LOCALAPPDATA%\rune-mac-shell\icon_cache\`
    /// (falling back to `%TEMP%\rune-mac-shell-icon-cache` if `LOCALAPPDATA` is unavailable).
    pub fn start_default() -> Self {
        let cache = DiskIconCache::open_default().unwrap_or_else(|| {
            DiskIconCache::new(std::env::temp_dir().join("rune-mac-shell-icon-cache"))
        });
        Self::start_with_cache(cache)
    }

    /// Starts an [`AsyncDockIconLoader`] backed by a custom [`DiskIconCache`] directory.
    pub fn start_with_cache(cache: DiskIconCache) -> Self {
        let (req_tx, req_rx) = mpsc::sync_channel::<IconLoaderJob>(ICON_LOADER_CHANNEL_CAPACITY);
        let (res_tx, res_rx) = mpsc::sync_channel::<DockIconReady>(ICON_LOADER_CHANNEL_CAPACITY);
        let in_flight = Arc::new(Mutex::new(HashSet::<InFlightKey>::new()));
        let on_ready_wake: Arc<Mutex<Option<WakeCallback>>> = Arc::new(Mutex::new(None));
        let ready_count = Arc::new(AtomicUsize::new(0));

        let worker_cache = cache.clone();
        let worker_in_flight = Arc::clone(&in_flight);
        let worker_wake = Arc::clone(&on_ready_wake);
        let worker_ready_count = Arc::clone(&ready_count);

        let _ = thread::Builder::new()
            .name("shell-win32-icon-loader".into())
            .spawn(move || {
                let com = ComGuard::init_sta();
                while let Ok(job) = req_rx.recv() {
                    if is_process_shutting_down() {
                        break;
                    }
                    let (ready, flight_key) = execute_icon_job_isolated(&worker_cache, job);
                    {
                        let mut guard = worker_in_flight
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.remove(&flight_key);
                    }
                    match res_tx.try_send(ready) {
                        Ok(()) => {
                            worker_ready_count.fetch_add(1, Ordering::AcqRel);
                        }
                        Err(err) => {
                            crate::log_warn(format!(
                                "async dock icon loader completion send failed: {err}"
                            ));
                        }
                    }
                    let wake = worker_wake
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if let Some(cb) = wake {
                        cb();
                    }
                }
                if is_process_shutting_down() {
                    std::mem::forget(com);
                }
            });

        Self {
            cache,
            req_tx: Mutex::new(Some(req_tx)),
            res_rx: Mutex::new(res_rx),
            in_flight,
            on_ready_wake,
            ready_count,
        }
    }

    /// Registers a wake callback invoked whenever the STA background worker finishes an icon
    /// extraction and pushes a [`DockIconReady`] item onto the completion channel.
    pub fn set_on_ready_wake(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        {
            let mut guard = self
                .on_ready_wake
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(Arc::clone(&cb));
        }
        if self.ready_count.load(Ordering::Acquire) > 0 {
            cb();
        }
    }

    /// Returns a reference to the backing [`DiskIconCache`].
    pub fn disk_cache(&self) -> &DiskIconCache {
        &self.cache
    }

    /// Non-blocking Tier-1/Tier-2 lookup for a Dock application entry:
    /// - Returns [`DockIconLookup::Hit`] immediately (`< 1 ms`) on binary disk cache hit.
    /// - On miss, deduplicates and enqueues STA background extraction, returning
    ///   [`DockIconLookup::Pending`] with the built-in procedural placeholder immediately.
    pub fn resolve_or_enqueue_app(
        &self,
        entry: &DockAppEntry,
        target_px: u32,
        icon_tiles: bool,
        custom_override: Option<&Path>,
        style_hash: u64,
    ) -> DockIconLookup {
        let px = target_px.max(16);
        let cache_key = IconCacheKey::for_dock_entry(entry, px, icon_tiles, custom_override);
        let persist = dock_entry_is_disk_cacheable(entry, custom_override);

        if persist && let Some(hit) = self.cache.read_straight(cache_key) {
            return DockIconLookup::Hit(hit);
        }

        let kind = DockIconReadyKind::App {
            app_id: entry.app_id.clone(),
            style_hash,
        };
        self.enqueue_if_needed(
            InFlightKey { kind, cache_key },
            IconLoaderJob::App {
                entry: entry.clone(),
                target_px: px,
                icon_tiles,
                custom_override: custom_override.map(Path::to_path_buf),
                style_hash,
                cache_key,
                persist,
            },
        );

        DockIconLookup::Pending(default_placeholder_app_icon_straight().clone())
    }

    /// Non-blocking Tier-1/Tier-2 lookup for the Dock Recycle Bin stock icon (`empty` / `full`).
    pub fn resolve_or_enqueue_recycle_bin(&self, is_empty: bool, target_px: u32) -> DockIconLookup {
        let px = target_px.max(16);
        let cache_key = IconCacheKey::for_recycle_bin(is_empty, px);
        if let Some(hit) = self.cache.read_straight(cache_key) {
            return DockIconLookup::Hit(hit);
        }

        let kind = DockIconReadyKind::RecycleBin { is_empty };
        self.enqueue_if_needed(
            InFlightKey { kind, cache_key },
            IconLoaderJob::RecycleBin {
                is_empty,
                target_px: px,
                cache_key,
            },
        );

        DockIconLookup::Pending(default_placeholder_recycle_bin_icon_straight().clone())
    }

    /// Non-blocking Tier-1/Tier-2 lookup for a Dock folder stack icon (e.g. Downloads Stack).
    pub fn resolve_or_enqueue_folder(
        &self,
        key: impl Into<String>,
        path: &Path,
        target_px: u32,
    ) -> DockIconLookup {
        let px = target_px.max(16);
        let key_str = key.into();
        let cache_key = IconCacheKey::for_folder(path, px);
        if let Some(hit) = self.cache.read_straight(cache_key) {
            return DockIconLookup::Hit(hit);
        }

        let kind = DockIconReadyKind::Folder {
            key: key_str.clone(),
        };
        self.enqueue_if_needed(
            InFlightKey { kind, cache_key },
            IconLoaderJob::Folder {
                key: key_str,
                path: path.to_path_buf(),
                target_px: px,
                cache_key,
            },
        );

        DockIconLookup::Pending(default_placeholder_folder_icon_straight().clone())
    }

    fn enqueue_if_needed(&self, flight_key: InFlightKey, job: IconLoaderJob) {
        {
            let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.insert(flight_key.clone()) {
                return;
            }
        }
        let send_err: Option<String> = {
            let guard = self.req_tx.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_ref() {
                Some(tx) => match tx.try_send(job) {
                    Ok(()) => None,
                    Err(err) => Some(err.to_string()),
                },
                None => Some("loader channel closed".to_string()),
            }
        };
        if let Some(err) = send_err {
            crate::log_warn(format!(
                "async dock icon loader enqueue failed for {:?}: {err}",
                flight_key.kind
            ));
            let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&flight_key);
        }
    }

    fn decrement_ready_count(&self, n: usize) {
        if n == 0 {
            return;
        }
        let _ = self.ready_count.try_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |cur| Some(cur.saturating_sub(n)),
        );
    }

    /// Non-blocking poll for a single ready icon from the STA worker channel.
    pub fn try_recv_ready(&self) -> Option<DockIconReady> {
        let item = self
            .res_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_recv()
            .ok();
        if item.is_some() {
            self.decrement_ready_count(1);
        }
        item
    }

    /// Non-blocking drain of all ready icons currently queued in the `mpsc` channel.
    pub fn drain_ready(&self) -> Vec<DockIconReady> {
        let rx = self.res_rx.lock().unwrap_or_else(|e| e.into_inner());
        let mut ready = Vec::new();
        while let Ok(item) = rx.try_recv() {
            ready.push(item);
        }
        self.decrement_ready_count(ready.len());
        ready
    }

    /// Clears the in-flight deduplication set (useful after manual global icon invalidation).
    pub fn clear_in_flight(&self) {
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    #[cfg(test)]
    pub(super) fn enqueue_panic_probe_for_test(&self, app_id: &str, style_hash: u64) {
        let kind = DockIconReadyKind::App {
            app_id: app_id.to_string(),
            style_hash,
        };
        let cache_key = IconCacheKey::from_file_parts(app_id, 0, 0, 64, false);
        self.enqueue_if_needed(
            InFlightKey { kind, cache_key },
            IconLoaderJob::TestPanic {
                app_id: app_id.to_string(),
                style_hash,
                cache_key,
            },
        );
    }
}

impl Drop for AsyncDockIconLoader {
    fn drop(&mut self) {
        *self.req_tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn job_identity(job: &IconLoaderJob) -> (DockIconReadyKind, InFlightKey) {
    match job {
        IconLoaderJob::App {
            entry,
            style_hash,
            cache_key,
            ..
        } => {
            let kind = DockIconReadyKind::App {
                app_id: entry.app_id.clone(),
                style_hash: *style_hash,
            };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key: *cache_key,
            };
            (kind, flight_key)
        }
        IconLoaderJob::RecycleBin {
            is_empty,
            cache_key,
            ..
        } => {
            let kind = DockIconReadyKind::RecycleBin {
                is_empty: *is_empty,
            };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key: *cache_key,
            };
            (kind, flight_key)
        }
        IconLoaderJob::Folder { key, cache_key, .. } => {
            let kind = DockIconReadyKind::Folder { key: key.clone() };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key: *cache_key,
            };
            (kind, flight_key)
        }
        #[cfg(test)]
        IconLoaderJob::TestPanic {
            app_id,
            style_hash,
            cache_key,
        } => {
            let kind = DockIconReadyKind::App {
                app_id: app_id.clone(),
                style_hash: *style_hash,
            };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key: *cache_key,
            };
            (kind, flight_key)
        }
    }
}

fn execute_icon_job_pixels(cache: &DiskIconCache, job: IconLoaderJob) -> Option<StraightIconRgba> {
    match job {
        IconLoaderJob::App {
            entry,
            target_px,
            icon_tiles,
            custom_override,
            cache_key,
            persist,
            ..
        } => {
            let extracted_pm: Option<IconRgba> = if let Some(ref custom_path) = custom_override {
                load_custom_icon_from_path(custom_path, target_px).ok()
            } else if entry
                .app_id
                .trim()
                .eq_ignore_ascii_case(APPS_LAUNCHER_APP_ID)
            {
                Some(build_apps_launcher_icon_bleed(target_px))
            } else {
                let extract_px = if icon_tiles {
                    DEFAULT_ICON_SIZE.max(target_px)
                } else {
                    target_px
                };
                extract_icon_for_app(&entry, extract_px).ok().map(|raw| {
                    if icon_tiles {
                        apply_squircle_tile_bleed(&raw, target_px)
                    } else {
                        raw
                    }
                })
            };

            let straight = extracted_pm.map(|pm| StraightIconRgba::from_premultiplied(&pm));
            if persist && let Some(ref ic) = straight {
                let _ = cache.write_straight(cache_key, ic);
            }
            straight
        }
        IconLoaderJob::RecycleBin {
            is_empty,
            target_px,
            cache_key,
        } => {
            let straight = extract_recycle_bin_icon(is_empty)
                .map(|pm| {
                    if pm.width == target_px && pm.height == target_px {
                        pm
                    } else if target_px == DEFAULT_ICON_SIZE {
                        normalize_icon_to_square(pm.width, pm.height, pm.pixels)
                    } else {
                        crate::icons::downscale_icon_rgba_fast(pm, target_px)
                    }
                })
                .map(|pm| StraightIconRgba::from_premultiplied(&pm));
            if let Some(ref ic) = straight {
                let _ = cache.write_straight(cache_key, ic);
            }
            straight
        }
        IconLoaderJob::Folder {
            path,
            target_px,
            cache_key,
            ..
        } => {
            let straight = if path.exists() {
                extract_icon_from_path(&path, target_px)
                    .ok()
                    .map(|pm| StraightIconRgba::from_premultiplied(&pm))
            } else {
                None
            };
            if let Some(ref ic) = straight {
                let _ = cache.write_straight(cache_key, ic);
            }
            straight
        }
        #[cfg(test)]
        IconLoaderJob::TestPanic { app_id, .. } => {
            panic!("intentional test panic for {app_id}");
        }
    }
}

fn execute_icon_job_isolated(
    cache: &DiskIconCache,
    job: IconLoaderJob,
) -> (DockIconReady, InFlightKey) {
    let (kind, flight_key) = job_identity(&job);
    let icon = match catch_unwind(AssertUnwindSafe(|| execute_icon_job_pixels(cache, job))) {
        Ok(icon) => icon,
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&'static str>() {
                (*s).to_string()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic".to_string()
            };
            crate::log_error(format!(
                "async dock icon loader panicked on {kind:?}: {msg}"
            ));
            None
        }
    };
    (DockIconReady { kind, icon }, flight_key)
}
