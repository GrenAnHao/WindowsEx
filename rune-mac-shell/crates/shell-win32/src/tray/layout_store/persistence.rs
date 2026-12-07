use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::HSTRING;

use crate::{Result, ShellWin32Error};

use super::super::types::TrayIconEntry;
use super::codec::{decode_tray_layout_json, default_tray_layout_path, encode_tray_layout_json};
use super::keys::{TrayDragCommitResult, TrayLayoutConfig, TrayLayoutPartition, TrayZone};
use super::partition::{
    apply_tray_drag_reorder, apply_tray_zone_lists, partition_tray_icons,
    sync_tray_layout_with_windows,
};

/// Safely loads [`TrayLayoutConfig`] from `path`, gracefully falling back to
/// [`TrayLayoutConfig::default`] when the file is missing, unreadable, or malformed.
pub fn load_tray_layout_from_path(path: &Path) -> TrayLayoutConfig {
    if !path.exists() {
        return TrayLayoutConfig::default();
    }
    match std::fs::read_to_string(path) {
        Ok(text) => match decode_tray_layout_json(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                crate::logger::log_warn(format!(
                    "tray_layout.json at '{}' is corrupted ({err}); falling back to defaults",
                    path.display()
                ));
                TrayLayoutConfig::default()
            }
        },
        Err(err) => {
            crate::logger::log_warn(format!(
                "failed to read tray_layout.json at '{}' ({err}); falling back to defaults",
                path.display()
            ));
            TrayLayoutConfig::default()
        }
    }
}

/// Safely loads [`TrayLayoutConfig`] from `%APPDATA%\rune-mac-shell\tray_layout.json`.
pub fn load_tray_layout() -> TrayLayoutConfig {
    match default_tray_layout_path() {
        Some(path) => load_tray_layout_from_path(&path),
        None => TrayLayoutConfig::default(),
    }
}

static TRAY_LAYOUT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Atomically writes `config` to `path` via a sibling temporary file +
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
pub fn save_tray_layout_atomic(path: &Path, config: &TrayLayoutConfig) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            ShellWin32Error::InvalidState(format!(
                "create tray_layout dir {}: {e}",
                parent.display()
            ))
        })?;
    }

    let json = encode_tray_layout_json(config);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tray_layout.json");
    let seq = TRAY_LAYOUT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!("{file_name}.tmp.{}.{seq}", std::process::id());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    if let Err(e) = std::fs::write(&tmp_path, json) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::InvalidState(format!(
            "write temp {}: {e}",
            tmp_path.display()
        )));
    }

    let wide_src = HSTRING::from(tmp_path.as_os_str());
    let wide_dst = HSTRING::from(path.as_os_str());
    if let Err(e) = unsafe {
        MoveFileExW(
            &wide_src,
            &wide_dst,
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::win32("MoveFileExW(save_tray_layout_atomic)", e));
    }

    Ok(())
}

struct TrayLayoutAsyncWriter {
    state: Mutex<TrayLayoutWriteQueue>,
    cv: Condvar,
}

#[derive(Default)]
struct TrayLayoutWriteQueue {
    pending: Vec<(PathBuf, TrayLayoutConfig)>,
    in_flight: bool,
}

fn tray_layout_async_writer() -> &'static Arc<TrayLayoutAsyncWriter> {
    static WRITER: OnceLock<Arc<TrayLayoutAsyncWriter>> = OnceLock::new();
    WRITER.get_or_init(|| {
        Arc::new(TrayLayoutAsyncWriter {
            state: Mutex::new(TrayLayoutWriteQueue::default()),
            cv: Condvar::new(),
        })
    })
}

fn drain_tray_layout_writes(writer: Arc<TrayLayoutAsyncWriter>) {
    loop {
        let next = {
            let mut guard = writer.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.pending.is_empty() {
                guard.in_flight = false;
                writer.cv.notify_all();
                break;
            }
            guard.pending.remove(0)
        };
        let (path, config) = next;
        if let Err(err) = save_tray_layout_atomic(&path, &config) {
            crate::logger::log_warn(format!(
                "async tray_layout.json save failed for '{}': {err}",
                path.display()
            ));
        }
    }
}

/// Enqueues an atomic write of `config` to `path` on a serialized Windows threadpool worker
/// (strict FIFO order, latest-wins coalesced per path, never blocking the UI thread).
pub fn save_tray_layout_to_path_async(path: PathBuf, config: TrayLayoutConfig) {
    let writer = tray_layout_async_writer();
    let should_submit = {
        let mut guard = writer.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.pending.iter_mut().find(|(p, _)| p == &path) {
            existing.1 = config;
        } else {
            guard.pending.push((path, config));
        }
        if !guard.in_flight {
            guard.in_flight = true;
            true
        } else {
            false
        }
    };
    if should_submit {
        let worker_ref = Arc::clone(writer);
        windows_threading::submit(move || drain_tray_layout_writes(worker_ref));
    }
}

/// Enqueues an atomic write of `config` to `%APPDATA%\rune-mac-shell\tray_layout.json` on the
/// background I/O thread.
pub fn save_tray_layout_async(config: TrayLayoutConfig) {
    if let Some(path) = default_tray_layout_path() {
        save_tray_layout_to_path_async(path, config);
    } else {
        crate::logger::log_warn("APPDATA unavailable; skipping tray_layout.json save");
    }
}

/// Waits up to `timeout` for all queued asynchronous [`save_tray_layout_async`] writes to finish.
pub fn flush_pending_tray_layout_writes(timeout: Duration) -> bool {
    let writer = tray_layout_async_writer();
    let deadline = Instant::now() + timeout;
    let mut guard = writer.state.lock().unwrap_or_else(|e| e.into_inner());
    while !guard.pending.is_empty() || guard.in_flight {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let (next_guard, _) = writer
            .cv
            .wait_timeout(guard, deadline.saturating_duration_since(now))
            .unwrap_or_else(|e| e.into_inner());
        guard = next_guard;
    }
    true
}

/// Stateful helper owning `%APPDATA%\rune-mac-shell\tray_layout.json` with atomic async saves.
#[derive(Debug, Clone)]
pub struct TrayLayoutStore {
    path: PathBuf,
    config: TrayLayoutConfig,
}

impl TrayLayoutStore {
    /// Loads `%APPDATA%\rune-mac-shell\tray_layout.json` (falling back safely to default state).
    pub fn load_default() -> Self {
        let path = default_tray_layout_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-tray-layout.json"));
        Self::load_at(path)
    }

    /// Loads [`TrayLayoutConfig`] from a custom `path` (falling back safely on missing/corrupt).
    pub fn load_at(path: PathBuf) -> Self {
        let config = load_tray_layout_from_path(&path);
        Self { path, config }
    }

    /// Returns the backing JSON file path.
    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the current in-memory [`TrayLayoutConfig`].
    #[inline]
    pub fn config(&self) -> &TrayLayoutConfig {
        &self.config
    }

    /// Partitions `live_entries` according to the current persisted layout.
    pub fn partition(&self, live_entries: &[TrayIconEntry]) -> TrayLayoutPartition {
        partition_tray_icons(live_entries, &self.config)
    }

    /// Reconciles persisted zones and order against Windows' live `live_entries` (`is_promoted`
    /// and `UIOrderList` ordering), updates in-memory state, and atomically persists
    /// `tray_layout.json` when `persist == true` and the layout changed.
    pub fn sync_with_windows_and_partition(
        &mut self,
        live_entries: &[TrayIconEntry],
        persist: bool,
    ) -> TrayLayoutPartition {
        let (partition, next_config) = sync_tray_layout_with_windows(&self.config, live_entries);
        if let Some(cfg) = next_config {
            self.config = cfg;
            if persist {
                self.save_async();
            }
        }
        partition
    }

    /// Updates `is_expanded` and enqueues an atomic async save when the value changed.
    pub fn set_expanded(&mut self, expanded: bool) -> bool {
        if self.config.is_expanded == expanded {
            return false;
        }
        self.config.is_expanded = expanded;
        self.save_async();
        true
    }

    /// Replaces the in-memory layout config (normalizing keys) and enqueues an atomic async save.
    pub fn set_config(&mut self, config: TrayLayoutConfig) {
        self.config = config.normalized();
        self.save_async();
    }

    /// Applies a drag reorder / cross-divider zone switch, updates in-memory state, and enqueues
    /// an atomic async save when the layout changed.
    pub fn apply_drag_reorder(
        &mut self,
        live_entries: &[TrayIconEntry],
        dragged_id_or_key: &str,
        target_zone: TrayZone,
        target_index: usize,
    ) -> Option<TrayDragCommitResult> {
        let commit = apply_tray_drag_reorder(
            &self.config,
            live_entries,
            dragged_id_or_key,
            target_zone,
            target_index,
        )?;
        if commit.changed {
            self.config = commit.config.clone();
            self.save_async();
        }
        Some(commit)
    }

    /// Updates both zone orders from UI-computed ID lists (preserving offline persisted keys) and
    /// enqueues an atomic async save when the persisted config changed.
    pub fn apply_zone_lists(
        &mut self,
        live_entries: &[TrayIconEntry],
        collapsible_ids: &[String],
        pinned_ids: &[String],
    ) -> bool {
        let next = apply_tray_zone_lists(&self.config, live_entries, collapsible_ids, pinned_ids);
        if next == self.config {
            return false;
        }
        self.config = next;
        self.save_async();
        true
    }

    /// Synchronously writes the current config atomically to disk.
    pub fn save_sync(&self) -> Result<()> {
        save_tray_layout_atomic(&self.path, &self.config)
    }

    /// Asynchronously writes the current config atomically on the background I/O worker.
    pub fn save_async(&self) {
        save_tray_layout_to_path_async(self.path.clone(), self.config.clone());
    }
}
