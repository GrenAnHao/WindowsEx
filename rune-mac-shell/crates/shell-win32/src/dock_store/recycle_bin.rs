use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use windows::Win32::Foundation::E_UNEXPECTED;
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SEE_MASK_DEFAULT, SHGSI_ICONLOCATION, SHGSI_SYSICONINDEX, SHIL_JUMBO, SHQUERYRBINFO,
    SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL, SHERB_NOCONFIRMATION, SHELLEXECUTEINFOW,
    SHEmptyRecycleBinW, SHGetImageList, SHGetStockIconInfo, SHQueryRecycleBinW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{HICON, PrivateExtractIconsW, SW_SHOWNORMAL};
use windows::core::{PCWSTR, w};

use crate::icons::{IconRgba, hicon_to_rgba, normalize_icon_to_square};
use crate::raii::OwnedHIcon;
use crate::{ComGuard, Result, ShellWin32Error, is_process_shutting_down};

/// Live state of the Windows Recycle Bin across all drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecycleBinStatus {
    pub item_count: u64,
    pub size_bytes: u64,
    pub is_empty: bool,
}

impl Default for RecycleBinStatus {
    fn default() -> Self {
        Self::initial_fast()
    }
}

impl RecycleBinStatus {
    /// Returns a zero-I/O initial empty Recycle Bin status (`0 ms`) so Dock Frame 0 renders
    /// immediately without calling `SHQueryRecycleBinW` synchronously on the main thread.
    #[inline]
    pub const fn initial_fast() -> Self {
        Self {
            item_count: 0,
            size_bytes: 0,
            is_empty: true,
        }
    }
}

/// Returns a zero-I/O initial Recycle Bin status (`0 ms`) for Frame-0 startup rendering.
#[inline]
pub const fn initial_recycle_bin_status() -> RecycleBinStatus {
    RecycleBinStatus::initial_fast()
}

/// Queries the Windows Recycle Bin total item count and size (`SHQueryRecycleBinW`).
///
/// **Startup note:** Never call this synchronously on the main thread during startup; use
/// [`initial_recycle_bin_status`] + [`query_recycle_bin_async`] / [`AsyncRecycleBinWatcher`].
pub fn query_recycle_bin() -> RecycleBinStatus {
    let _com = crate::ComGuard::init_sta_or_retain();
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() {
        let item_count = info.i64NumItems.max(0) as u64;
        let size_bytes = info.i64Size.max(0) as u64;
        RecycleBinStatus {
            item_count,
            size_bytes,
            is_empty: item_count == 0,
        }
    } else {
        RecycleBinStatus::initial_fast()
    }
}

/// Executes [`query_recycle_bin`] (`SHQueryRecycleBinW`) on the Windows threadpool
/// (`windows_threading::submit`) and delivers the resulting [`RecycleBinStatus`] to `on_ready`.
/// Returns immediately with zero synchronous disk/Shell I/O on the calling thread.
pub fn query_recycle_bin_async<F>(on_ready: F)
where
    F: FnOnce(RecycleBinStatus) + Send + 'static,
{
    windows_threading::submit(move || {
        let status = query_recycle_bin();
        on_ready(status);
    });
}

/// Launches a background [`query_recycle_bin`] call on the Windows threadpool and immediately
/// returns a one-shot [`mpsc::Receiver`] delivering the live [`RecycleBinStatus`].
pub fn query_recycle_bin_channel() -> mpsc::Receiver<RecycleBinStatus> {
    let (tx, rx) = mpsc::sync_channel(1);
    query_recycle_bin_async(move |status| {
        let _ = tx.try_send(status);
    });
    rx
}

type RecycleBinUpdateCallback = Arc<dyn Fn(RecycleBinStatus) + Send + Sync>;

struct RecycleBinWatcherShared {
    status: Mutex<RecycleBinStatus>,
    updated_dirty: AtomicBool,
    on_update: Mutex<Option<RecycleBinUpdateCallback>>,
    refresh_pending: AtomicBool,
    in_flight: AtomicBool,
    shutdown: AtomicBool,
}

/// Reusable non-blocking background Recycle Bin watcher backed by `windows_threading::submit`.
///
/// - [`Self::new`] performs **zero** disk/Shell I/O and spawns **zero** threads, returning
///   [`RecycleBinStatus::initial_fast()`] immediately for Dock Frame 0.
/// - [`Self::request_refresh`] atomically coalesces bursts and dispatches at most one in-flight
///   `SHQueryRecycleBinW` work item onto the Windows threadpool with zero permanent idle threads.
pub struct AsyncRecycleBinWatcher {
    shared: Arc<RecycleBinWatcherShared>,
}

impl Default for AsyncRecycleBinWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl AsyncRecycleBinWatcher {
    /// Creates a new watcher initialized to [`RecycleBinStatus::initial_fast()`] with `0 ms` I/O.
    pub fn new() -> Self {
        Self {
            shared: Arc::new(RecycleBinWatcherShared {
                status: Mutex::new(RecycleBinStatus::initial_fast()),
                updated_dirty: AtomicBool::new(false),
                on_update: Mutex::new(None),
                refresh_pending: AtomicBool::new(false),
                in_flight: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
            }),
        }
    }

    /// Registers a callback invoked on the background threadpool whenever a refresh
    /// completes with an updated [`RecycleBinStatus`].
    pub fn set_on_update(&self, cb: RecycleBinUpdateCallback) {
        *self
            .shared
            .on_update
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    /// Returns the most recently observed [`RecycleBinStatus`] without performing any I/O.
    pub fn cached_status(&self) -> RecycleBinStatus {
        *self.shared.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Non-blocking pull: returns `Some(status)` once when a background query has produced a fresh
    /// status since the previous call, or `None` if no new update is pending.
    pub fn try_take_updated(&self) -> Option<RecycleBinStatus> {
        if self.shared.updated_dirty.swap(false, Ordering::AcqRel) {
            Some(self.cached_status())
        } else {
            None
        }
    }

    /// Schedules a coalesced background `SHQueryRecycleBinW` refresh via `windows_threading::submit`.
    /// Returns immediately with zero blocking I/O on the calling thread.
    pub fn request_refresh(&self) {
        if self.shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        self.shared.refresh_pending.store(true, Ordering::Release);
        if !self.shared.in_flight.swap(true, Ordering::AcqRel) {
            let shared = Arc::clone(&self.shared);
            windows_threading::submit(move || {
                loop {
                    if shared.shutdown.load(Ordering::Acquire) || is_process_shutting_down() {
                        shared.in_flight.store(false, Ordering::Release);
                        break;
                    }
                    if !shared.refresh_pending.swap(false, Ordering::AcqRel) {
                        shared.in_flight.store(false, Ordering::Release);
                        // Re-check after clearing `in_flight` to eliminate the lost-wakeup race.
                        if !shared.refresh_pending.load(Ordering::Acquire)
                            || shared.in_flight.swap(true, Ordering::AcqRel)
                        {
                            break;
                        }
                        continue;
                    }

                    let next = query_recycle_bin();
                    let prev = {
                        let mut guard = shared.status.lock().unwrap_or_else(|e| e.into_inner());
                        let old = *guard;
                        *guard = next;
                        old
                    };
                    shared.updated_dirty.store(true, Ordering::Release);
                    let cb = shared
                        .on_update
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if let Some(cb) = cb
                        && next != prev
                    {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            cb(next);
                        }));
                    }
                }
            });
        }
    }
}

impl Drop for AsyncRecycleBinWatcher {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
    }
}

fn extract_icon_from_resource_dll(path_wide: &[u16], icon_index: i32, size: i32) -> Option<IconRgba> {
    let mut fixed = [0u16; 260];
    let copy_len = path_wide.len().min(259);
    fixed[..copy_len].copy_from_slice(&path_wide[..copy_len]);
    let mut icons = [HICON::default(); 1];
    let mut icon_id: u32 = 0;
    let extracted = unsafe {
        PrivateExtractIconsW(
            &fixed,
            icon_index,
            size,
            size,
            Some(&mut icons),
            Some(&mut icon_id),
            0,
        )
    };
    if extracted == 0 || icons[0].0.is_null() {
        return None;
    }
    let _guard = OwnedHIcon(icons[0]);
    hicon_to_rgba(icons[0]).ok()
}

/// Extracts the crisp Windows 11 Dock-tier (`256x256`) Recycle Bin stock icon
/// (`SIID_RECYCLER` when empty, `SIID_RECYCLERFULL` when non-empty) strictly via
/// `SHGetStockIconInfo(..., SHGSI_SYSICONINDEX)` + `SHGetImageList(SHIL_JUMBO)` (or native
/// `256x256` resource fallback) normalized with high-quality Lanczos3 resampling (never `SHGSI_LARGEICON`).
pub fn extract_recycle_bin_icon(is_empty: bool) -> Option<IconRgba> {
    let _com = ComGuard::init_sta();
    let target_px = crate::icons::DOCK_ICON_SIZE;
    let siid = if is_empty {
        SIID_RECYCLER
    } else {
        SIID_RECYCLERFULL
    };

    let opaque_span = |ic: &IconRgba| -> u32 {
        crate::icons::opaque_max_dim_for_icon(ic)
    };

    // 1. Primary: SHGetStockIconInfo(SHGSI_SYSICONINDEX) -> SHGetImageList(SHIL_JUMBO) 256x256.
    let mut best: Option<IconRgba> = None;
    let mut sii_idx = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    if unsafe { SHGetStockIconInfo(siid, SHGSI_SYSICONINDEX, &mut sii_idx) }.is_ok()
        && let Ok(image_list) = unsafe { SHGetImageList::<IImageList>(SHIL_JUMBO as i32) }
        && let Ok(hicon) = unsafe { image_list.GetIcon(sii_idx.iSysImageIndex, ILD_TRANSPARENT.0) }
        && !hicon.0.is_null()
    {
        let _guard = OwnedHIcon(hicon);
        if let Ok(rgba) = hicon_to_rgba(hicon)
            && opaque_span(&rgba) > 0
        {
            best = Some(rgba);
        }
    }

    // 2. If Jumbo returned a small/stamped asset (< 128px), also try SHGSI_ICONLOCATION -> PrivateExtractIconsW(256).
    if best.as_ref().is_none_or(|ic| opaque_span(ic) < 128) {
        let mut sii_loc = SHSTOCKICONINFO {
            cbSize: size_of::<SHSTOCKICONINFO>() as u32,
            ..Default::default()
        };
        if unsafe { SHGetStockIconInfo(siid, SHGSI_ICONLOCATION, &mut sii_loc) }.is_ok() {
            let nul = sii_loc
                .szPath
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(sii_loc.szPath.len());
            if nul > 0
                && let Some(rgba) = extract_icon_from_resource_dll(
                    &sii_loc.szPath[..=nul.min(259)],
                    sii_loc.iIcon,
                    target_px as i32,
                )
                && opaque_span(&rgba) > best.as_ref().map_or(0, opaque_span)
            {
                best = Some(rgba);
            }
        }
    }

    // 3. Final fallback: direct Windows 10/11 imageres.dll stock Recycle Bin resource IDs (-55 empty / -54 full).
    if best.as_ref().is_none_or(|ic| opaque_span(ic) < 128) {
        let imageres_w = w!(r"C:\Windows\System32\imageres.dll");
        let imageres = unsafe { imageres_w.as_wide() };
        let res_id = if is_empty { -55 } else { -54 };
        if let Some(rgba) = extract_icon_from_resource_dll(imageres, res_id, target_px as i32)
            && opaque_span(&rgba) > best.as_ref().map_or(0, opaque_span)
        {
            best = Some(rgba);
        }
    }

    best.map(|ic| normalize_icon_to_square(ic.width, ic.height, ic.pixels))
}

/// Opens the Recycle Bin folder (`shell:RecycleBinFolder`) in File Explorer.
pub fn open_recycle_bin() -> Result<()> {
    let _com = ComGuard::init_sta();
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_DEFAULT,
        lpVerb: w!("open"),
        lpFile: w!("shell:RecycleBinFolder"),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| ShellWin32Error::win32("ShellExecuteExW(RecycleBin)", e))
}

/// Empties the Windows Recycle Bin (`SHEmptyRecycleBinW`).
/// Returns `Ok(())` cleanly if the Recycle Bin is already empty.
pub fn empty_recycle_bin() -> Result<()> {
    if query_recycle_bin().is_empty {
        return Ok(());
    }
    let _com = ComGuard::init_sta();
    match unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == E_UNEXPECTED => Ok(()),
        Err(e) => Err(ShellWin32Error::win32("SHEmptyRecycleBinW", e)),
    }
}
