//! Event-driven notification directory watcher (`ReadDirectoryChangesW` + 200 ms debounce)
//! serving two roles (Design D2 / Task 2.4):
//! 1. **Fallback event source** when `CoCreateInstance(CLSID_MainController)` or
//!    `RegisterDataSink` fails (zero periodic polling).
//! 2. **Win11 26200 WAL silent-zombie watchdog** running alongside active `DataSink` so if
//!    `WpnUserService` restarts inside a shared `svchost` leaving `NotificationController.dll`
//!    permanently silent while `wpndatabase.db-wal` keeps updating, the service detects missed
//!    rows immediately and promotes directory-driven delivery cleanly.
//!
//! # Zero Idle Overhead
//! Uses overlapped `ReadDirectoryChangesW` + `WaitForMultipleObjects([stop_event, io_event], INFINITE)`.
//! When no files change, the watcher thread sleeps indefinitely inside the kernel with 0 timers
//! and 0 CPU wakeups.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_IO_PENDING, HANDLE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::core::{HSTRING, PCWSTR};

use super::super::raii_handles::OwnedKernelHandle;
use super::wpndb;

/// Default debounce window coalescing bursts of SQLite / WAL writes (Design D2).
pub const DEFAULT_WATCHER_DEBOUNCE: Duration = Duration::from_millis(200);

/// Returns `true` when `filename` refers to `wpndatabase.db` or `wpndatabase.db-wal`
/// (case-insensitive, stripping any leading path components).
pub fn is_wpn_db_filename(filename: &str) -> bool {
    let leaf = filename
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .trim();
    leaf.eq_ignore_ascii_case("wpndatabase.db")
        || leaf.eq_ignore_ascii_case("wpndatabase.db-wal")
}

/// Inspects a raw `ReadDirectoryChangesW` notification buffer and returns `true` if any
/// `FILE_NOTIFY_INFORMATION` entry targets `wpndatabase.db` or `wpndatabase.db-wal`.
///
/// Conservatively returns `true` when `bytes` is empty (which Win32 reports when the kernel change
/// buffer overflows under a heavy burst).
pub fn buffer_contains_wpn_db_change(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let header_min = size_of::<FILE_NOTIFY_INFORMATION>();
    let mut offset = 0usize;
    while offset + header_min <= bytes.len() {
        // SAFETY: `offset + size_of::<FILE_NOTIFY_INFORMATION>() <= bytes.len()`. Using
        // `read_unaligned` handles arbitrary byte offsets safely even in unit tests.
        let info = unsafe {
            std::ptr::read_unaligned(bytes.as_ptr().add(offset).cast::<FILE_NOTIFY_INFORMATION>())
        };
        let name_byte_len = info.FileNameLength as usize;
        let name_offset = offset + std::mem::offset_of!(FILE_NOTIFY_INFORMATION, FileName);
        if name_byte_len >= 2 && name_offset + name_byte_len <= bytes.len() {
            let unit_count = name_byte_len / 2;
            let mut utf16 = Vec::with_capacity(unit_count);
            for i in 0..unit_count {
                let lo = bytes[name_offset + i * 2];
                let hi = bytes[name_offset + i * 2 + 1];
                utf16.push(u16::from_le_bytes([lo, hi]));
            }
            let name = String::from_utf16_lossy(&utf16);
            if is_wpn_db_filename(&name) {
                return true;
            }
        }
        if info.NextEntryOffset == 0 {
            break;
        }
        let next = offset.saturating_add(info.NextEntryOffset as usize);
        if next <= offset {
            break;
        }
        offset = next;
    }
    false
}

/// Thread-safe shared wrapper for a Win32 Event `HANDLE` (`SetEvent` + `WaitForMultipleObjects`
/// are kernel-synchronized across threads).
struct SharedEventHandle(OwnedKernelHandle);

// SAFETY: Win32 Event kernel handles are safe to share across threads for signaling/waiting.
unsafe impl Sync for SharedEventHandle {}

impl SharedEventHandle {
    #[inline]
    fn raw(&self) -> HANDLE {
        self.0.raw()
    }
}

/// RAII handle owning a background overlapped `ReadDirectoryChangesW` watcher thread.
pub struct WpnDirWatcher {
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<SharedEventHandle>,
    join_handle: Option<JoinHandle<()>>,
}

impl WpnDirWatcher {
    /// Starts watching `%LOCALAPPDATA%\Microsoft\Windows\Notifications` with `debounce`.
    pub fn start_default(
        debounce: Duration,
        on_db_written: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let dir = wpndb::default_notifications_dir()
            .ok_or_else(|| "LOCALAPPDATA is unavailable for WPN directory watcher".to_string())?;
        Self::start_in_dir(dir, debounce, on_db_written)
    }

    /// Starts watching `watch_dir` for `wpndatabase.db` / `wpndatabase.db-wal` modifications,
    /// coalescing bursts over `debounce` before invoking `on_db_written`.
    pub fn start_in_dir(
        watch_dir: PathBuf,
        debounce: Duration,
        on_db_written: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        if !watch_dir.is_dir() {
            return Err(format!(
                "WPN watch directory does not exist: {}",
                watch_dir.display()
            ));
        }

        let dir_handle = open_watch_dir_overlapped(&watch_dir)?;
        let io_event_raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|e| format!("CreateEventW(io_event) failed: {e}"))?;
        let io_event = OwnedKernelHandle::from_valid(io_event_raw)
            .ok_or_else(|| "CreateEventW(io_event) returned invalid handle".to_string())?;

        let stop_event_raw = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|e| format!("CreateEventW(stop_event) failed: {e}"))?;
        let stop_event = Arc::new(SharedEventHandle(
            OwnedKernelHandle::from_valid(stop_event_raw)
                .ok_or_else(|| "CreateEventW(stop_event) returned invalid handle".to_string())?,
        ));

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_bg = Arc::clone(&stop_flag);
        let stop_event_bg = Arc::clone(&stop_event);

        let join_handle = thread::Builder::new()
            .name("wpn-dir-watcher".into())
            .spawn(move || {
                run_watcher_loop(
                    dir_handle,
                    io_event,
                    stop_event_bg,
                    stop_flag_bg,
                    debounce,
                    on_db_written,
                );
            })
            .map_err(|e| format!("spawn wpn-dir-watcher failed: {e}"))?;

        Ok(Self {
            stop_flag,
            stop_event,
            join_handle: Some(join_handle),
        })
    }

    /// Explicitly stops and joins the watcher thread.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        unsafe {
            let _ = SetEvent(self.stop_event.raw());
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WpnDirWatcher {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn open_watch_dir_overlapped(dir: &Path) -> Result<OwnedKernelHandle, String> {
    let wide = HSTRING::from(dir.as_os_str());
    let raw = unsafe {
        CreateFileW(
            &wide,
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            None,
        )
    }
    .map_err(|e| format!("CreateFileW({}) failed: {e}", dir.display()))?;
    OwnedKernelHandle::from_valid(raw)
        .ok_or_else(|| format!("CreateFileW({}) returned invalid handle", dir.display()))
}

fn run_watcher_loop(
    dir_handle: OwnedKernelHandle,
    io_event: OwnedKernelHandle,
    stop_event: Arc<SharedEventHandle>,
    stop_flag: Arc<AtomicBool>,
    debounce: Duration,
    on_db_written: impl Fn() + Send + Sync + 'static,
) {
    // 16 KiB u32-aligned buffer for `FILE_NOTIFY_INFORMATION` records.
    let mut buf = vec![0u32; 4096];
    let mut pending_io = false;
    let mut debounce_deadline: Option<Instant> = None;
    let mut overlapped = OVERLAPPED {
        hEvent: io_event.raw(),
        ..OVERLAPPED::default()
    };

    let filter = FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_FILE_NAME;

    loop {
        if stop_flag.load(Ordering::Acquire) {
            break;
        }

        if !pending_io {
            unsafe {
                let _ = ResetEvent(io_event.raw());
            }
            overlapped = OVERLAPPED {
                hEvent: io_event.raw(),
                ..OVERLAPPED::default()
            };
            let res = unsafe {
                ReadDirectoryChangesW(
                    dir_handle.raw(),
                    buf.as_mut_ptr().cast::<c_void>(),
                    (buf.len() * size_of::<u32>()) as u32,
                    false,
                    filter,
                    None,
                    Some(&mut overlapped),
                    None,
                )
            };
            match res {
                Ok(()) => pending_io = true,
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => pending_io = true,
                Err(e) => {
                    shell_win32::log_warn(format!(
                        "wpn::watcher ReadDirectoryChangesW stopped: {e}"
                    ));
                    break;
                }
            }
        }

        let wait_ms = match debounce_deadline {
            Some(dl) => dl
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(u32::MAX as u128) as u32,
            None => INFINITE,
        };

        let handles: [HANDLE; 2] = [stop_event.raw(), io_event.raw()];
        let wait_rc = unsafe { WaitForMultipleObjects(&handles, false, wait_ms) };

        if wait_rc == WAIT_OBJECT_0 {
            break;
        } else if wait_rc == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
            pending_io = false;
            let mut bytes_transferred: u32 = 0;
            let ok = unsafe {
                GetOverlappedResult(dir_handle.raw(), &overlapped, &mut bytes_transferred, false)
            };
            if ok.is_ok() {
                let byte_len = (bytes_transferred as usize).min(buf.len() * size_of::<u32>());
                // SAFETY: `buf` is owned exclusively by this thread and `pending_io` is false.
                let slice = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), byte_len) };
                if buffer_contains_wpn_db_change(slice) {
                    debounce_deadline = Some(Instant::now() + debounce);
                }
            } else if stop_flag.load(Ordering::Acquire) {
                break;
            }
        } else if wait_rc == WAIT_TIMEOUT {
            if let Some(dl) = debounce_deadline
                && Instant::now() >= dl
            {
                debounce_deadline = None;
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&on_db_written));
            }
        } else {
            break;
        }
    }

    // Cancel any outstanding overlapped I/O and wait until the kernel releases `buf`/`overlapped`.
    if pending_io {
        unsafe {
            let _ = CancelIoEx(dir_handle.raw(), Some(&overlapped));
            let mut dummy: u32 = 0;
            let _ = GetOverlappedResult(dir_handle.raw(), &overlapped, &mut dummy, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn filename_filter_matches_only_wpndatabase_and_wal() {
        assert!(is_wpn_db_filename("wpndatabase.db"));
        assert!(is_wpn_db_filename("WPNDATABASE.DB"));
        assert!(is_wpn_db_filename("wpndatabase.db-wal"));
        assert!(is_wpn_db_filename("sub\\WpnDatabase.db-WAL"));

        assert!(!is_wpn_db_filename("wpndatabase.db-shm"));
        assert!(!is_wpn_db_filename("other.db"));
        assert!(!is_wpn_db_filename(""));
    }

    #[test]
    fn dir_watcher_debounces_wal_bursts_ignores_unrelated_files_and_stops_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "rune-wpn-watcher-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create watcher test dir");

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = Arc::clone(&hits);
        let watcher = WpnDirWatcher::start_in_dir(
            dir.clone(),
            Duration::from_millis(120),
            move || {
                hits_cb.fetch_add(1, Ordering::AcqRel);
            },
        )
        .expect("start WpnDirWatcher in temp dir");

        // Unrelated file writes must NOT trigger callback.
        std::fs::write(dir.join("unrelated.txt"), b"hello").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            hits.load(Ordering::Acquire),
            0,
            "unrelated file writes must be ignored"
        );

        // Rapid burst of 5 WAL writes within 50 ms should coalesce into 1 debounced callback.
        let wal = dir.join("wpndatabase.db-wal");
        for i in 0..5 {
            std::fs::write(&wal, format!("frame-{i}")).unwrap();
            std::thread::sleep(Duration::from_millis(10));
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        while hits.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(15));
        }
        std::thread::sleep(Duration::from_millis(200));
        let final_hits = hits.load(Ordering::Acquire);
        assert!(
            (1..=2).contains(&final_hits),
            "burst of 5 rapid WAL writes should coalesce via debounce, got {final_hits} callback(s)"
        );

        let stop_start = Instant::now();
        watcher.stop();
        assert!(
            stop_start.elapsed() < Duration::from_secs(1),
            "WpnDirWatcher::stop must exit promptly without hanging"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
