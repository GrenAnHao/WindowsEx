//! Two-tier ultra-fast Dock icon binary disk cache (`%LOCALAPPDATA%\rune-mac-shell\icon_cache\`)
//! and asynchronous STA COM background icon loader (`AsyncDockIconLoader`).
//!
//! ## Architecture
//! - **Tier 1 (Warm Binary Cache, `< 15 ms` total for all Dock icons):**
//!   Stores a 20-byte header (`magic: "RNICON01"`, `version: u32`, `width: u32`, `height: u32`)
//!   followed immediately by already-normalized **straight-alpha RGBA8** pixels keyed by a 128-bit
//!   fast hash of normalized source path(s) + file modified time (`mtime`) + file size + icon
//!   variant flags (`target_px`, `icon_tiles`). Warm reads require **zero** PNG decoding, **zero**
//!   COM, **zero** GDI, and **zero** unpremultiply passes.
//! - **Tier 2 (Cold Miss -> Instant Frame-0 Placeholder + STA Background Extraction):**
//!   On any disk cache miss, `AsyncDockIconLoader` immediately returns a cached built-in procedural
//!   macOS squircle placeholder (`< 0.1 ms`) and enqueues extraction onto a dedicated STA COM
//!   worker thread (`IShellItemImageFactory` / `SHGetFileInfoW` + `normalize_icon_to_square` +
//!   optional `apply_squircle_tile`), atomically persists the normalized straight-alpha RGBA8 into
//!   `icon_cache`, and publishes the ready icon over a bounded `mpsc` channel for live UI hot-swap.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::UNIX_EPOCH;

use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};
use windows::core::HSTRING;

use crate::dock_store::{APPS_LAUNCHER_APP_ID, extract_recycle_bin_icon};
use crate::icons::{
    DEFAULT_ICON_SIZE, IconRgba, StraightIconRgba, apply_squircle_tile, build_apps_launcher_icon,
    default_placeholder_app_icon_straight, default_placeholder_folder_icon_straight,
    default_placeholder_recycle_bin_icon_straight, extract_icon_for_app, extract_icon_from_path,
    load_custom_icon_from_path, looks_like_aumid, normalize_shell_parsing_path,
};
use crate::window_tracker::DockAppEntry;
use crate::{ComGuard, Result, ShellWin32Error, is_process_shutting_down};

/// 8-byte binary header magic identifying a `rune-mac-shell` straight-alpha icon cache file.
pub const ICON_CACHE_MAGIC: [u8; 8] = *b"RNICON01";
/// Binary cache schema version (bump whenever header layout or normalization changes).
pub const ICON_CACHE_VERSION: u32 = 2;
/// Fixed header size in bytes: `magic(8) + version(4) + width(4) + height(4)`.
pub const ICON_CACHE_HEADER_BYTES: usize = 20;
/// Maximum accepted cached icon dimension per side (defensive sanity bound against corrupt files).
const MAX_CACHED_ICON_DIM: u32 = 1024;
/// Bounded channel capacities for [`AsyncDockIconLoader`] request & completion queues.
const ICON_LOADER_CHANNEL_CAPACITY: usize = 256;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// Fast 128-bit Dual-Lane FNV-1a + SplitMix64 Cache Key Hasher
// ---------------------------------------------------------------------------

struct DualLaneHasher {
    lo: u64,
    hi: u64,
}

impl DualLaneHasher {
    #[inline]
    const fn new() -> Self {
        Self {
            lo: 0xcbf2_9ce4_8422_2325,
            hi: 0x8422_2325_cbf2_9ce4,
        }
    }

    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.lo ^= u64::from(b);
            self.lo = self.lo.wrapping_mul(0x0100_0000_01b3);
            self.hi ^= u64::from(b).wrapping_add(0x9e);
            self.hi = self.hi.wrapping_mul(0x0000_0100_0000_01b3);
            self.hi = self.hi.rotate_left(7);
        }
        // Domain delimiter so concatenated slices cannot collide (`"ab"+"c"` != `"a"+"bc"`).
        self.lo ^= 0xff;
        self.lo = self.lo.wrapping_mul(0x0100_0000_01b3);
        self.hi ^= 0x5a;
        self.hi = self.hi.wrapping_mul(0x0000_0100_0000_01b3);
    }

    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn write_u128(&mut self, v: u128) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn write_bool(&mut self, v: bool) {
        self.write_bytes(&[u8::from(v)]);
    }

    #[inline]
    fn write_str_lower(&mut self, s: &str) {
        for b in s.as_bytes() {
            let lb = b.to_ascii_lowercase();
            self.lo ^= u64::from(lb);
            self.lo = self.lo.wrapping_mul(0x0100_0000_01b3);
            self.hi ^= u64::from(lb).wrapping_add(0x9e);
            self.hi = self.hi.wrapping_mul(0x0000_0100_0000_01b3);
            self.hi = self.hi.rotate_left(7);
        }
        self.lo ^= 0xfe;
        self.lo = self.lo.wrapping_mul(0x0100_0000_01b3);
        self.hi ^= 0xa5;
        self.hi = self.hi.wrapping_mul(0x0000_0100_0000_01b3);
    }

    #[inline]
    fn finish(self) -> u128 {
        #[inline]
        const fn mix64(mut x: u64) -> u64 {
            x ^= x >> 30;
            x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
            x ^= x >> 27;
            x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        }
        let a = mix64(self.lo ^ self.hi.rotate_left(29));
        let b = mix64(self.hi ^ self.lo.rotate_right(17));
        ((a as u128) << 64) | (b as u128)
    }
}

/// Reads `(mtime_nanos_since_epoch, file_size_bytes)` for `path`, returning `(0, 0)` cleanly
/// when `path` is missing, virtual (`shell:`), or unreadable.
fn file_mtime_and_size(path: &Path) -> (u128, u64) {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.to_ascii_lowercase().starts_with("shell:") {
        return (0, 0);
    }
    let Ok(meta) = fs::metadata(path) else {
        return (0, 0);
    };
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    (mtime_ns, meta.len())
}

fn imageres_mtime_and_size() -> (u128, u64) {
    static STAMP: OnceLock<(u128, u64)> = OnceLock::new();
    *STAMP.get_or_init(|| file_mtime_and_size(Path::new(r"C:\Windows\System32\imageres.dll")))
}

/// 128-bit content-addressed binary disk cache key for a normalized Dock/Shell icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconCacheKey(pub u128);

impl IconCacheKey {
    /// Formats this 128-bit key as 32 lowercase hexadecimal characters.
    pub fn to_hex_string(&self) -> String {
        format!("{:032x}", self.0)
    }

    /// Computes a deterministic key directly from a normalized source path, file modification time
    /// (nanoseconds since UNIX epoch), file size in bytes, target resolution, and squircle flag.
    pub fn from_file_parts(
        normalized_path: &str,
        mtime_ns: u128,
        file_size: u64,
        target_px: u32,
        icon_tiles: bool,
    ) -> Self {
        let mut h = DualLaneHasher::new();
        h.write_bytes(b"file-v1");
        h.write_str_lower(normalized_path.trim());
        h.write_u128(mtime_ns);
        h.write_u64(file_size);
        h.write_u32(target_px.max(16));
        h.write_bool(icon_tiles);
        Self(h.finish())
    }

    /// Computes a key for a single filesystem path (including its current `mtime` and `size`).
    pub fn for_path(path: &Path, target_px: u32, icon_tiles: bool) -> Self {
        let normalized = normalize_shell_parsing_path(path);
        let (mtime_ns, size) = file_mtime_and_size(Path::new(&normalized));
        Self::from_file_parts(&normalized, mtime_ns, size, target_px, icon_tiles)
    }

    /// Computes a deterministic disk-cache key for a [`DockAppEntry`] + `icon_tiles` + optional
    /// custom icon override path.
    ///
    /// Automatically invalidates whenever the custom icon file, `.lnk` shortcut, or target `.exe`
    /// changes its `mtime` or file size, while remaining stable across live `HWND` changes so
    /// Frame 0 (`PinStore`) and post-Frame-0 (`WindowTracker`) share 100% cache hits.
    pub fn for_dock_entry(
        entry: &DockAppEntry,
        target_px: u32,
        icon_tiles: bool,
        custom_override: Option<&Path>,
    ) -> Self {
        let px = target_px.max(16);
        if let Some(custom_path) = custom_override {
            let norm = normalize_shell_parsing_path(custom_path);
            let (mtime_ns, size) = file_mtime_and_size(Path::new(&norm));
            let mut h = DualLaneHasher::new();
            h.write_bytes(b"dock-custom-v1");
            h.write_str_lower(&norm);
            h.write_u128(mtime_ns);
            h.write_u64(size);
            h.write_u32(px);
            return Self(h.finish());
        }

        let trimmed_id = entry.app_id.trim();
        if trimmed_id.eq_ignore_ascii_case(APPS_LAUNCHER_APP_ID) {
            let mut h = DualLaneHasher::new();
            h.write_bytes(b"dock-virtual-apps-launcher-v1");
            h.write_u32(px);
            return Self(h.finish());
        }

        let mut h = DualLaneHasher::new();
        h.write_bytes(b"dock-app-v1");
        h.write_str_lower(trimmed_id);
        h.write_u32(px);
        h.write_bool(icon_tiles);

        let norm_launch = entry
            .launch_path
            .as_deref()
            .map(normalize_shell_parsing_path);
        let norm_exe = entry.exe_path.as_deref().map(normalize_shell_parsing_path);

        if let Some(ref lp) = norm_launch {
            let (mtime_ns, size) = file_mtime_and_size(Path::new(lp));
            h.write_bytes(b"launch");
            h.write_str_lower(lp);
            h.write_u128(mtime_ns);
            h.write_u64(size);
        }
        if let Some(ref ep) = norm_exe
            && norm_launch
                .as_deref()
                .is_none_or(|lp| !lp.eq_ignore_ascii_case(ep))
        {
            let (mtime_ns, size) = file_mtime_and_size(Path::new(ep));
            h.write_bytes(b"exe");
            h.write_str_lower(ep);
            h.write_u128(mtime_ns);
            h.write_u64(size);
        }

        Self(h.finish())
    }

    /// Computes a deterministic disk-cache key for the Windows Recycle Bin stock icon
    /// (`empty` vs `full`, invalidated automatically if `imageres.dll` is updated).
    pub fn for_recycle_bin(is_empty: bool, target_px: u32) -> Self {
        let (mtime_ns, size) = imageres_mtime_and_size();
        let mut h = DualLaneHasher::new();
        h.write_bytes(b"dock-recycle-bin-v1");
        h.write_bool(is_empty);
        h.write_u32(target_px.max(16));
        h.write_u128(mtime_ns);
        h.write_u64(size);
        Self(h.finish())
    }

    /// Computes a deterministic disk-cache key for a folder stack icon (e.g. `Downloads`).
    ///
    /// Tracks `desktop.ini` `mtime`/`size` (custom folder icon metadata) rather than the folder
    /// directory's own `mtime`, so saving new files into `Downloads` never invalidates the cached
    /// folder icon.
    pub fn for_folder(path: &Path, target_px: u32) -> Self {
        let norm = normalize_shell_parsing_path(path);
        let (ini_mtime_ns, ini_size) = file_mtime_and_size(&Path::new(&norm).join("desktop.ini"));
        let mut h = DualLaneHasher::new();
        h.write_bytes(b"dock-folder-v1");
        h.write_str_lower(&norm);
        h.write_u32(target_px.max(16));
        h.write_u128(ini_mtime_ns);
        h.write_u64(ini_size);
        Self(h.finish())
    }
}

#[inline]
fn dock_entry_is_disk_cacheable(entry: &DockAppEntry, custom_override: Option<&Path>) -> bool {
    custom_override.is_some()
        || entry
            .app_id
            .trim()
            .eq_ignore_ascii_case(APPS_LAUNCHER_APP_ID)
        || entry.launch_path.is_some()
        || entry.exe_path.is_some()
        || looks_like_aumid(&entry.app_id)
}

// ---------------------------------------------------------------------------
// Binary Straight-Alpha RGBA8 Disk Cache (`DiskIconCache`)
// ---------------------------------------------------------------------------

/// Flat binary disk cache storing already-normalized straight-alpha RGBA8 icons under
/// `%LOCALAPPDATA%\rune-mac-shell\icon_cache\`.
#[derive(Debug, Clone)]
pub struct DiskIconCache {
    dir: PathBuf,
}

impl DiskIconCache {
    /// Returns the default cache directory `%LOCALAPPDATA%\rune-mac-shell\icon_cache`.
    pub fn default_dir() -> Option<PathBuf> {
        let local_appdata = std::env::var_os("LOCALAPPDATA")?;
        if local_appdata.is_empty() {
            return None;
        }
        Some(
            PathBuf::from(local_appdata)
                .join("rune-mac-shell")
                .join("icon_cache"),
        )
    }

    /// Opens the default cache directory without touching the filesystem eagerly.
    pub fn open_default() -> Option<Self> {
        Self::default_dir().map(Self::new)
    }

    /// Creates a [`DiskIconCache`] rooted at `dir`.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Returns the root cache directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the binary file path for `key` (`<dir>/<hex32>.rgba`).
    pub fn entry_path(&self, key: IconCacheKey) -> PathBuf {
        self.dir.join(format!("{}.rgba", key.to_hex_string()))
    }

    /// Reads an already-normalized straight-alpha RGBA8 icon directly from disk with zero PNG
    /// decoding, zero COM, and zero extra pixel-buffer copy.
    ///
    /// Returns `None` on cache miss or corrupted/incompatible cache entries.
    pub fn read_straight(&self, key: IconCacheKey) -> Option<StraightIconRgba> {
        let path = self.entry_path(key);
        let mut file = File::open(&path).ok()?;

        let mut header = [0u8; ICON_CACHE_HEADER_BYTES];
        file.read_exact(&mut header).ok()?;
        if header[0..8] != ICON_CACHE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
        if version != ICON_CACHE_VERSION {
            return None;
        }
        let width = u32::from_le_bytes([header[12], header[13], header[14], header[15]]);
        let height = u32::from_le_bytes([header[16], header[17], header[18], header[19]]);
        if width == 0
            || height == 0
            || width > MAX_CACHED_ICON_DIM
            || height > MAX_CACHED_ICON_DIM
        {
            return None;
        }

        let byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let mut pixels = vec![0u8; byte_len];
        file.read_exact(&mut pixels).ok()?;

        // Reject files with unexpected trailing bytes.
        let mut extra = [0u8; 1];
        if file.read(&mut extra).ok()? != 0 {
            return None;
        }

        Some(StraightIconRgba {
            width,
            height,
            pixels,
        })
    }

    /// Atomically persists an already-normalized straight-alpha RGBA8 icon into the binary cache
    /// via a sibling temp file + `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
    pub fn write_straight(&self, key: IconCacheKey, icon: &StraightIconRgba) -> Result<()> {
        let expected = (icon.width as usize)
            .checked_mul(icon.height as usize)
            .and_then(|n| n.checked_mul(4));
        if icon.width == 0
            || icon.height == 0
            || icon.width > MAX_CACHED_ICON_DIM
            || icon.height > MAX_CACHED_ICON_DIM
            || expected != Some(icon.pixels.len())
        {
            return Err(ShellWin32Error::InvalidState(format!(
                "invalid icon dimensions for disk cache: {}x{} ({} bytes)",
                icon.width,
                icon.height,
                icon.pixels.len()
            )));
        }

        fs::create_dir_all(&self.dir).map_err(|e| {
            ShellWin32Error::InvalidState(format!(
                "create icon cache dir {}: {e}",
                self.dir.display()
            ))
        })?;

        let dst_path = self.entry_path(key);
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.dir.join(format!(
            "{}.tmp.{}.{seq}",
            key.to_hex_string(),
            std::process::id()
        ));

        let mut header = [0u8; ICON_CACHE_HEADER_BYTES];
        header[0..8].copy_from_slice(&ICON_CACHE_MAGIC);
        header[8..12].copy_from_slice(&ICON_CACHE_VERSION.to_le_bytes());
        header[12..16].copy_from_slice(&icon.width.to_le_bytes());
        header[16..20].copy_from_slice(&icon.height.to_le_bytes());

        let write_result = (|| -> std::io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&header)?;
            file.write_all(&icon.pixels)?;
            Ok(())
        })();
        if let Err(e) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(ShellWin32Error::InvalidState(format!(
                "write icon cache temp {}: {e}",
                tmp_path.display()
            )));
        }

        let wide_src = HSTRING::from(tmp_path.as_os_str());
        let wide_dst = HSTRING::from(dst_path.as_os_str());
        if let Err(e) = unsafe { MoveFileExW(&wide_src, &wide_dst, MOVEFILE_REPLACE_EXISTING) } {
            let _ = fs::remove_file(&tmp_path);
            return Err(ShellWin32Error::win32("MoveFileExW(icon_cache)", e));
        }

        Ok(())
    }

    /// Converts a premultiplied [`IconRgba`] to straight-alpha RGBA8 and atomically persists it.
    pub fn write_premultiplied(&self, key: IconCacheKey, icon: &IconRgba) -> Result<()> {
        let straight = StraightIconRgba::from_premultiplied(icon);
        self.write_straight(key, &straight)
    }

    /// Deletes a cached icon entry if present.
    pub fn remove(&self, key: IconCacheKey) {
        let _ = fs::remove_file(self.entry_path(key));
    }
}

// ---------------------------------------------------------------------------
// Two-Tier Async STA COM Dock Icon Loader (`AsyncDockIconLoader`)
// ---------------------------------------------------------------------------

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

        let worker_cache = cache.clone();
        let worker_in_flight = Arc::clone(&in_flight);
        let worker_wake = Arc::clone(&on_ready_wake);

        let _ = thread::Builder::new()
            .name("shell-win32-icon-loader".into())
            .spawn(move || {
                let com = ComGuard::init_sta();
                while let Ok(job) = req_rx.recv() {
                    if is_process_shutting_down() {
                        break;
                    }
                    let (ready, flight_key) = execute_icon_job(&worker_cache, job);
                    {
                        let mut guard = worker_in_flight
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.remove(&flight_key);
                    }
                    let _ = res_tx.try_send(ready);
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
        }
    }

    /// Registers a wake callback invoked whenever the STA background worker finishes an icon
    /// extraction and pushes a [`DockIconReady`] item onto the completion channel.
    pub fn set_on_ready_wake(&self, cb: Arc<dyn Fn() + Send + Sync>) {
        *self
            .on_ready_wake
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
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
        let sent = self
            .req_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|tx| tx.try_send(job).is_ok());
        if !sent {
            let mut guard = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(&flight_key);
        }
    }

    /// Non-blocking poll for a single ready icon from the STA worker channel.
    pub fn try_recv_ready(&self) -> Option<DockIconReady> {
        self.res_rx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .try_recv()
            .ok()
    }

    /// Non-blocking drain of all ready icons currently queued in the `mpsc` channel.
    pub fn drain_ready(&self) -> Vec<DockIconReady> {
        let rx = self.res_rx.lock().unwrap_or_else(|e| e.into_inner());
        let mut ready = Vec::new();
        while let Ok(item) = rx.try_recv() {
            ready.push(item);
        }
        ready
    }

    /// Clears the in-flight deduplication set (useful after manual global icon invalidation).
    pub fn clear_in_flight(&self) {
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

impl Drop for AsyncDockIconLoader {
    fn drop(&mut self) {
        *self.req_tx.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn execute_icon_job(cache: &DiskIconCache, job: IconLoaderJob) -> (DockIconReady, InFlightKey) {
    match job {
        IconLoaderJob::App {
            entry,
            target_px,
            icon_tiles,
            custom_override,
            style_hash,
            cache_key,
            persist,
        } => {
            let kind = DockIconReadyKind::App {
                app_id: entry.app_id.clone(),
                style_hash,
            };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key,
            };
            let extracted_pm: Option<IconRgba> = if let Some(ref custom_path) = custom_override {
                load_custom_icon_from_path(custom_path, target_px).ok()
            } else if entry
                .app_id
                .trim()
                .eq_ignore_ascii_case(APPS_LAUNCHER_APP_ID)
            {
                Some(build_apps_launcher_icon(target_px))
            } else {
                let extract_px = if icon_tiles {
                    DEFAULT_ICON_SIZE.max(target_px)
                } else {
                    target_px
                };
                extract_icon_for_app(&entry, extract_px).ok().map(|raw| {
                    if icon_tiles {
                        apply_squircle_tile(&raw, target_px)
                    } else {
                        raw
                    }
                })
            };

            let straight = extracted_pm.map(|pm| StraightIconRgba::from_premultiplied(&pm));
            if persist && let Some(ref ic) = straight {
                let _ = cache.write_straight(cache_key, ic);
            }
            (
                DockIconReady {
                    kind,
                    icon: straight,
                },
                flight_key,
            )
        }
        IconLoaderJob::RecycleBin {
            is_empty,
            target_px,
            cache_key,
        } => {
            let kind = DockIconReadyKind::RecycleBin { is_empty };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key,
            };
            let straight = extract_recycle_bin_icon(is_empty)
                .map(|pm| crate::icons::downscale_icon_rgba_fast(pm, target_px))
                .map(|pm| StraightIconRgba::from_premultiplied(&pm));
            if let Some(ref ic) = straight {
                let _ = cache.write_straight(cache_key, ic);
            }
            (
                DockIconReady {
                    kind,
                    icon: straight,
                },
                flight_key,
            )
        }
        IconLoaderJob::Folder {
            key,
            path,
            target_px,
            cache_key,
        } => {
            let kind = DockIconReadyKind::Folder { key };
            let flight_key = InFlightKey {
                kind: kind.clone(),
                cache_key,
            };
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
            (
                DockIconReady {
                    kind,
                    icon: straight,
                },
                flight_key,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    use crate::icons::DOCK_ICON_SIZE;

    fn unique_test_dir(tag: &str) -> PathBuf {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "rune-icon-cache-{tag}-{}-{seq}",
            std::process::id()
        ))
    }

    #[test]
    fn disk_icon_cache_roundtrip_hit_miss_and_corrupt_rejection() {
        let dir = unique_test_dir("roundtrip");
        let _ = fs::remove_dir_all(&dir);
        let cache = DiskIconCache::new(dir.clone());

        let key = IconCacheKey::from_file_parts(r"c:\apps\demo.exe", 123_456_789, 4096, 64, true);
        assert!(cache.read_straight(key).is_none(), "cold cache must miss");

        let icon = StraightIconRgba {
            width: 64,
            height: 64,
            pixels: vec![0xAA; 64 * 64 * 4],
        };
        cache
            .write_straight(key, &icon)
            .expect("write_straight should succeed");

        let loaded = cache
            .read_straight(key)
            .expect("warm cache must hit immediately");
        assert_eq!(loaded, icon);

        // Corrupt magic header must fail cleanly as cache miss (no panic).
        let entry_path = cache.entry_path(key);
        let mut raw = fs::read(&entry_path).expect("read cached bytes");
        assert_eq!(raw.len(), ICON_CACHE_HEADER_BYTES + 64 * 64 * 4);
        raw[0] = b'X';
        fs::write(&entry_path, &raw).expect("corrupt magic");
        assert!(cache.read_straight(key).is_none());

        // Truncated file must fail cleanly as cache miss.
        raw[0] = ICON_CACHE_MAGIC[0];
        raw.truncate(ICON_CACHE_HEADER_BYTES + 16);
        fs::write(&entry_path, &raw).expect("write truncated");
        assert!(cache.read_straight(key).is_none());

        // Trailing garbage must fail cleanly as cache miss.
        cache.write_straight(key, &icon).unwrap();
        let mut extended = fs::read(&entry_path).unwrap();
        extended.push(0xFF);
        fs::write(&entry_path, &extended).unwrap();
        assert!(cache.read_straight(key).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_icon_cache_version_2_invalidates_stale_v1_files() {
        assert_eq!(ICON_CACHE_VERSION, 2);

        let dir = unique_test_dir("version-mismatch");
        let _ = fs::remove_dir_all(&dir);
        let cache = DiskIconCache::new(dir.clone());

        let key = IconCacheKey::from_file_parts(r"c:\apps\legacy.exe", 999, 1024, 256, true);
        let icon = StraightIconRgba {
            width: 32,
            height: 32,
            pixels: vec![0xCC; 32 * 32 * 4],
        };
        cache
            .write_straight(key, &icon)
            .expect("write v2 icon cache entry");
        assert_eq!(cache.read_straight(key), Some(icon));

        // Rewrite header version field (bytes 8..12) to old v1 -> must miss so stale small stamps
        // are regenerated cleanly.
        let entry_path = cache.entry_path(key);
        let mut raw = fs::read(&entry_path).expect("read cached entry");
        assert_eq!(
            u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]),
            2,
            "header must store ICON_CACHE_VERSION == 2"
        );
        raw[8..12].copy_from_slice(&1u32.to_le_bytes());
        fs::write(&entry_path, &raw).expect("write v1 header");
        assert!(
            cache.read_straight(key).is_none(),
            "stale v1 icon cache entry must automatically miss under v2"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_icon_cache_invalidates_on_mtime_or_size_change() {
        let dir = unique_test_dir("invalidate");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        // Pure key part sensitivity: mtime, size, icon_tiles, target_px, path normalization.
        let k1 = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 500, 256, true);
        let k1_case = IconCacheKey::from_file_parts(r"c:\apps\demo.exe", 1000, 500, 256, true);
        let k_mtime = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1001, 500, 256, true);
        let k_size = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 501, 256, true);
        let k_tiles = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 500, 256, false);
        let k_px = IconCacheKey::from_file_parts(r"C:\Apps\Demo.exe", 1000, 500, 128, true);

        assert_eq!(k1, k1_case, "path hash must be ASCII case-insensitive");
        assert_ne!(k1, k_mtime, "mtime change must invalidate cache key");
        assert_ne!(k1, k_size, "file size change must invalidate cache key");
        assert_ne!(k1, k_tiles, "icon_tiles toggle must invalidate cache key");
        assert_ne!(k1, k_px, "target_px change must invalidate cache key");

        // Live file modification test: writing new size invalidates cache lookup automatically.
        let cache = DiskIconCache::new(dir.join("cache"));
        let exe_stub = dir.join("fake_app.exe");
        fs::write(&exe_stub, b"v1-binary").expect("write v1");
        let key_v1 = IconCacheKey::for_path(&exe_stub, 64, true);
        let icon_v1 = StraightIconRgba {
            width: 64,
            height: 64,
            pixels: vec![42u8; 64 * 64 * 4],
        };
        cache.write_straight(key_v1, &icon_v1).unwrap();
        assert_eq!(cache.read_straight(key_v1), Some(icon_v1));

        fs::write(&exe_stub, b"v2-updated-binary-payload").expect("write v2");
        let key_v2 = IconCacheKey::for_path(&exe_stub, 64, true);
        assert_ne!(key_v1, key_v2, "updated file must produce a new cache key");
        assert!(
            cache.read_straight(key_v2).is_none(),
            "stale v1 icon must NOT match updated v2 file"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_icon_cache_warm_read_16_dock_icons_under_15ms() {
        let dir = unique_test_dir("warm-speed");
        let _ = fs::remove_dir_all(&dir);
        let cache = DiskIconCache::new(dir.clone());

        let mut keys = Vec::with_capacity(16);
        let sample = StraightIconRgba {
            width: DOCK_ICON_SIZE,
            height: DOCK_ICON_SIZE,
            pixels: vec![0x77; (DOCK_ICON_SIZE * DOCK_ICON_SIZE * 4) as usize],
        };
        for i in 0..16u32 {
            let k = IconCacheKey::from_file_parts(
                &format!(r"C:\Apps\DockApp{i}\app{i}.exe"),
                1_700_000_000_000_000_000 + u128::from(i),
                100_000 + u64::from(i),
                DOCK_ICON_SIZE,
                true,
            );
            cache.write_straight(k, &sample).expect("seed icon");
            keys.push(k);
        }

        // Prime OS file cache once, then measure warm read of all 16 x 256x256 Dock icons.
        for &k in &keys {
            assert!(cache.read_straight(k).is_some());
        }
        let start = Instant::now();
        let mut total_bytes = 0usize;
        for &k in &keys {
            let icon = cache.read_straight(k).expect("warm icon hit");
            assert_eq!((icon.width, icon.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));
            total_bytes += icon.pixels.len();
        }
        let elapsed = start.elapsed();
        assert_eq!(total_bytes, 16 * (DOCK_ICON_SIZE * DOCK_ICON_SIZE * 4) as usize);
        assert!(
            elapsed < Duration::from_millis(15),
            "warm read of 16x256px Dock icons took {:?} (budget < 15ms)",
            elapsed
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn async_dock_icon_loader_returns_placeholder_on_miss_persists_and_hits_warm_cache() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let notepad = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        if !notepad.exists() {
            return;
        }

        let dir = unique_test_dir("async-loader");
        let _ = fs::remove_dir_all(&dir);
        let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let woke_flag = Arc::clone(&woke);
        loader.set_on_ready_wake(Arc::new(move || {
            woke_flag.store(true, Ordering::Release);
        }));

        let entry = DockAppEntry {
            app_id: "test.notepad".into(),
            title: "Notepad".into(),
            exe_path: Some(notepad),
            launch_path: None,
            hwnds: vec![],
            windows: vec![],
            is_pinned: true,
            is_running: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        };

        // Cold call must return immediately with built-in placeholder (no blocking COM on caller).
        let t0 = Instant::now();
        let first = loader.resolve_or_enqueue_app(&entry, DOCK_ICON_SIZE, true, None, 1);
        let cold_lookup_elapsed = t0.elapsed();
        match first {
            DockIconLookup::Pending(ph) => {
                assert_eq!(ph.width, crate::icons::DEFAULT_PLACEHOLDER_ICON_SIZE);
                assert_eq!(ph.height, crate::icons::DEFAULT_PLACEHOLDER_ICON_SIZE);
            }
            DockIconLookup::Hit(_) => panic!("cold empty cache must return Pending placeholder"),
        }
        assert!(
            cold_lookup_elapsed < Duration::from_millis(50),
            "cold lookup must be non-blocking, took {:?}",
            cold_lookup_elapsed
        );

        // Wait for background STA COM worker to extract, persist, and publish over mpsc.
        let mut received = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(item) = loader.drain_ready().into_iter().next() {
                received = Some(item);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        let ready = received.expect("STA worker must deliver extracted icon over mpsc");
        assert!(woke.load(Ordering::Acquire), "wake callback must have fired");
        assert_eq!(
            ready.kind,
            DockIconReadyKind::App {
                app_id: "test.notepad".into(),
                style_hash: 1,
            }
        );
        let extracted = ready.icon.expect("notepad icon extraction must succeed");
        assert_eq!((extracted.width, extracted.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));

        // Second lookup must hit the binary disk cache immediately with identical bytes!
        let second = loader.resolve_or_enqueue_app(&entry, DOCK_ICON_SIZE, true, None, 1);
        match second {
            DockIconLookup::Hit(cached) => {
                assert_eq!(cached, extracted);
            }
            DockIconLookup::Pending(_) => panic!("persisted icon must hit warm disk cache"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn async_dock_icon_loader_handles_virtual_apps_launcher_and_recycle_bin() {
        let _gui_serial = crate::raii::PROCESS_GUI_SINGLETON_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = unique_test_dir("async-special");
        let _ = fs::remove_dir_all(&dir);
        let loader = AsyncDockIconLoader::start_with_cache(DiskIconCache::new(dir.clone()));

        let apps_entry = DockAppEntry {
            app_id: APPS_LAUNCHER_APP_ID.into(),
            title: "Apps".into(),
            exe_path: None,
            launch_path: Some(PathBuf::from(APPS_LAUNCHER_APP_ID)),
            hwnds: vec![],
            windows: vec![],
            is_pinned: true,
            is_running: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        };

        assert!(matches!(
            loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 7),
            DockIconLookup::Pending(_)
        ));
        assert!(matches!(
            loader.resolve_or_enqueue_recycle_bin(true, DOCK_ICON_SIZE),
            DockIconLookup::Pending(_)
        ));

        let mut got_apps = false;
        let mut got_trash = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline && !(got_apps && got_trash) {
            for item in loader.drain_ready() {
                match item.kind {
                    DockIconReadyKind::App { ref app_id, .. } if app_id == APPS_LAUNCHER_APP_ID => {
                        let ic = item.icon.expect("apps launcher icon");
                        assert_eq!((ic.width, ic.height), (DOCK_ICON_SIZE, DOCK_ICON_SIZE));
                        got_apps = true;
                    }
                    DockIconReadyKind::RecycleBin { is_empty: true } => {
                        let ic = item.icon.expect("recycle bin icon");
                        assert!(ic.width >= 32 && ic.height >= 32);
                        got_trash = true;
                    }
                    _ => {}
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(got_apps && got_trash, "both virtual & recycle icons must complete");

        // Warm hits after persistence.
        assert!(matches!(
            loader.resolve_or_enqueue_app(&apps_entry, DOCK_ICON_SIZE, true, None, 7),
            DockIconLookup::Hit(_)
        ));
        assert!(matches!(
            loader.resolve_or_enqueue_recycle_bin(true, DOCK_ICON_SIZE),
            DockIconLookup::Hit(_)
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
