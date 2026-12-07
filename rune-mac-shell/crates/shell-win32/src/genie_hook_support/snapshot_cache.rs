use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};

use crate::tray::{decode_png_bytes_wic, encode_rgba_png_wic};

use super::snapshot::{WindowBgraSnapshot, bgra_to_rgba_bytes, rgba_to_bgra_opaque};

const DEFAULT_CACHE_MAX_ENTRIES: usize = 8;
const DEFAULT_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_DISK_CACHE_FILES: usize = 32;

/// Bounded LRU snapshot cache with optional WIC PNG disk persistence for minimized windows.
pub struct GenieSnapshotCache {
    entries: HashMap<isize, WindowBgraSnapshot>,
    max_entries: usize,
    max_bytes: usize,
    cache_dir: Option<PathBuf>,
    next_seq: u64,
}

impl Default for GenieSnapshotCache {
    fn default() -> Self {
        let mut cache = Self::new(
            DEFAULT_CACHE_MAX_ENTRIES,
            DEFAULT_CACHE_MAX_BYTES,
            default_genie_cache_dir(),
        );
        let _ = cache.prune_dead_windows();
        cache
    }
}

/// Returns `true` when `hwnd` is a non-null, currently valid Win32 `HWND` (`IsWindow`).
#[inline]
pub fn is_live_window(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
}

fn is_live_window_matching_pid(hwnd: isize, expected_pid: u32) -> bool {
    if !is_live_window(hwnd) {
        return false;
    }
    if expected_pid == 0 {
        return true;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    pid == expected_pid
}

/// Returns `true` when `hwnd` currently belongs to a live OS window owned by a different PID than
/// `expected_pid` (meaning Windows recycled `hwnd` to another process after snapshot capture).
fn is_pid_mismatched_on_live_window(hwnd: isize, expected_pid: u32) -> bool {
    if expected_pid == 0 || !is_live_window(hwnd) {
        return false;
    }
    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(HWND(hwnd as *mut c_void), Some(&mut pid));
    }
    pid != 0 && pid != expected_pid
}

fn default_genie_cache_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("rune-mac-shell").join("genie_cache"))
}

impl GenieSnapshotCache {
    /// Creates a cache bounded by `max_entries` and `max_bytes`, optionally spilling to `cache_dir`.
    pub fn new(max_entries: usize, max_bytes: usize, cache_dir: Option<PathBuf>) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1024),
            cache_dir,
            next_seq: 1,
        }
    }

    /// Stores an in-memory pre-captured snapshot for an open external window WITHOUT flushing PNG
    /// bytes to disk until/unless the window actually minimizes via [`Self::promote_to_minimized`].
    pub fn insert_pre_capture(&mut self, hwnd: isize, mut snapshot: WindowBgraSnapshot) {
        snapshot.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.entries.insert(hwnd, snapshot);
        self.evict_if_needed();
    }

    /// Inserts `snapshot` for `hwnd`, enforces LRU/byte limits, and optionally writes WIC PNG to disk.
    pub fn insert(&mut self, hwnd: isize, mut snapshot: WindowBgraSnapshot) {
        snapshot.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.persist_to_disk(hwnd, &snapshot);
        self.entries.insert(hwnd, snapshot);
        self.evict_if_needed();
    }

    /// Promotes an existing RAM pre-capture for `hwnd` to minimized storage (persisting WIC PNG).
    pub fn promote_to_minimized(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        let mut existing = self.entries.get_key_value(&hwnd)?.1.clone();
        if is_pid_mismatched_on_live_window(hwnd, existing.pid) {
            self.remove(hwnd);
            return None;
        }
        existing.seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        self.persist_to_disk(hwnd, &existing);
        self.entries.insert(hwnd, existing.clone());
        Some(existing)
    }

    /// Read-only in-memory snapshot peek (zero disk I/O, no LRU mutation) validating PID match.
    pub fn peek_ram(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        let (_, existing) = self.entries.get_key_value(&hwnd)?;
        if is_pid_mismatched_on_live_window(hwnd, existing.pid) {
            return None;
        }
        Some(existing.clone())
    }

    /// Read-only preview lookup (RAM first, then WIC PNG disk fallback) without mutating LRU state,
    /// intended for Window Fan background thumbnail workers showing minimized window previews.
    pub fn load_preview(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        if let Some(ram) = self.peek_ram(hwnd) {
            return Some(ram);
        }
        if self.entries.contains_key(&hwnd) {
            return None;
        }
        self.load_from_disk(hwnd)
    }

    /// Retrieves a cached snapshot from RAM first, falling back to the WIC PNG disk cache if present.
    pub fn lookup(&mut self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        if let Some((_, existing)) = self.entries.get_key_value(&hwnd)
            && !is_pid_mismatched_on_live_window(hwnd, existing.pid)
        {
            return Some(existing.clone());
        }
        if self.entries.contains_key(&hwnd) {
            self.remove(hwnd);
            return None;
        }
        let loaded = self.load_from_disk(hwnd)?;
        self.entries.insert(hwnd, loaded.clone());
        self.evict_if_needed();
        Some(loaded)
    }

    /// Removes any in-memory or disk-cached snapshot for `hwnd`.
    pub fn remove(&mut self, hwnd: isize) {
        self.entries.remove(&hwnd);
        if let Some(ref dir) = self.cache_dir {
            Self::remove_disk_files_for_hwnd(dir, hwnd);
        }
    }

    /// Prunes closed `!IsWindow` HWNDs (and PID-reused HWNDs) from in-memory RAM cache ONLY
    /// without touching the filesystem (zero `read_dir` I/O when no minimized disk cache exists).
    pub fn prune_dead_ram_only(&mut self) -> usize {
        let dead_ram: Vec<isize> = self
            .entries
            .iter()
            .filter(|(hwnd, snap)| !is_live_window_matching_pid(**hwnd, snap.pid))
            .map(|(&hwnd, _)| hwnd)
            .collect();
        let removed = dead_ram.len();
        for hwnd in dead_ram {
            self.entries.remove(&hwnd);
        }
        removed
    }

    /// Prunes closed `!IsWindow` HWNDs (and PID-reused HWNDs) from both RAM and the WIC PNG disk
    /// cache directory, and caps total on-disk PNG count to [`MAX_DISK_CACHE_FILES`].
    pub fn prune_dead_windows(&mut self) -> usize {
        let mut removed = self.prune_dead_ram_only();
        let Some(ref dir) = self.cache_dir else {
            return removed;
        };
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return removed;
        };
        let mut live_files: Vec<(PathBuf, SystemTime)> = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".png") {
                continue;
            }
            let stem = name.trim_end_matches(".png");
            let parts: Vec<&str> = stem.split('_').collect();
            let keep = if parts.len() == 6
                && let (Ok(hwnd), Ok(pid)) = (parts[0].parse::<isize>(), parts[1].parse::<u32>())
            {
                is_live_window_matching_pid(hwnd, pid)
            } else {
                false
            };
            if !keep {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            } else {
                let mtime = item
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(UNIX_EPOCH);
                live_files.push((path, mtime));
            }
        }
        if live_files.len() > MAX_DISK_CACHE_FILES {
            live_files.sort_by_key(|(_, mtime)| *mtime);
            let excess = live_files.len() - MAX_DISK_CACHE_FILES;
            for (path, _) in live_files.into_iter().take(excess) {
                if std::fs::remove_file(path).is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }

    fn remove_disk_files_for_hwnd(dir: &Path, hwnd: isize) {
        if let Ok(read_dir) = std::fs::read_dir(dir) {
            let prefix = format!("{hwnd}_");
            for item in read_dir.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if name.starts_with(&prefix) && name.ends_with(".png") {
                    let _ = std::fs::remove_file(item.path());
                }
            }
        }
    }

    /// Returns total in-memory BGRA bytes across currently cached snapshots.
    pub fn total_bytes(&self) -> usize {
        self.entries.values().map(|s| s.bgra.len()).sum()
    }

    /// Returns number of currently held in-memory snapshots.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if no snapshots are held in memory.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn evict_if_needed(&mut self) {
        while self.entries.len() > self.max_entries || (self.entries.len() > 1 && self.total_bytes() > self.max_bytes) {
            let oldest_key = self
                .entries
                .iter()
                .min_by_key(|(_, snap)| snap.seq)
                .map(|(&k, _)| k);
            let Some(victim) = oldest_key else {
                break;
            };
            self.entries.remove(&victim);
        }
    }

    fn persist_to_disk(&self, hwnd: isize, snap: &WindowBgraSnapshot) {
        let Some(ref dir) = self.cache_dir else {
            return;
        };
        if snap.width == 0 || snap.height == 0 {
            return;
        }
        let rgba = bgra_to_rgba_bytes(&snap.bgra);
        let Ok(png_bytes) = encode_rgba_png_wic(snap.width, snap.height, &rgba) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        Self::remove_disk_files_for_hwnd(dir, hwnd);
        let path = Self::disk_path(dir, hwnd, snap);
        let _ = std::fs::write(path, png_bytes);
    }

    fn load_from_disk(&self, hwnd: isize) -> Option<WindowBgraSnapshot> {
        let dir = self.cache_dir.as_ref()?;
        let entries = std::fs::read_dir(dir).ok()?;
        let prefix = format!("{hwnd}_");
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(&prefix) || !name.ends_with(".png") {
                continue;
            }
            let stem = name.trim_end_matches(".png");
            let parts: Vec<&str> = stem.split('_').collect();
            if parts.len() != 6 {
                continue;
            }
            let (Ok(pid), Ok(x_px), Ok(y_px), Ok(w_px), Ok(h_px)) = (
                parts[1].parse::<u32>(),
                parts[2].parse::<i32>(),
                parts[3].parse::<i32>(),
                parts[4].parse::<i32>(),
                parts[5].parse::<i32>(),
            ) else {
                continue;
            };
            if w_px <= 0 || h_px <= 0 {
                continue;
            }
            if is_pid_mismatched_on_live_window(hwnd, pid) {
                let _ = std::fs::remove_file(entry.path());
                continue;
            }
            let _com = crate::ComGuard::init_mta();
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Ok(decoded) = decode_png_bytes_wic(&bytes) else {
                continue;
            };
            let bgra = rgba_to_bgra_opaque(&decoded.pixels);
            return Some(WindowBgraSnapshot {
                bgra,
                width: decoded.width,
                height: decoded.height,
                x_px,
                y_px,
                w_px,
                h_px,
                pid,
                is_maximized: false,
                seq: 0,
                normal_rect_px: None,
            });
        }
        None
    }

    fn disk_path(dir: &Path, hwnd: isize, snap: &WindowBgraSnapshot) -> PathBuf {
        dir.join(format!(
            "{hwnd}_{}_{}_{}_{}_{}.png",
            snap.pid, snap.x_px, snap.y_px, snap.w_px, snap.h_px
        ))
    }
}
