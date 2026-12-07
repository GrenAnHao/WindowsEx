use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::thread;
use std::thread::JoinHandle;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::window_tracker::ScreenRectPx;
use crate::{Result, ShellWin32Error};

use super::super::click::register_active_tray_screen_rects;
use super::super::proxy::{ACTIVE_PROXY_TRAY_HWND, should_enable_tray_proxy};
use super::super::state::{LocalTrayLayoutEntry, TrayChangeCallback, TrayClearBlinkTarget};
use super::super::tap_client::{TapClientStatus, emergency_stop_tray_tap};
use super::super::types::{
    TrayBalloonCallback, TrayIconEntry, TrayProxyMode, TrayRuntimeKey, TrayScreenRectMap,
    WM_TRAY_APPLY_LOCAL_LAYOUT, WM_TRAY_CHECK_LIVENESS, WM_TRAY_CLEAR_BLINKING,
    WM_TRAY_FORCE_REFRESH, WM_TRAY_SET_PROXY_ACTIVE,
};
use super::worker::run_tray_tracker_thread;

/// Live system tray icon tracker running on a dedicated STA COM + `Shell_TrayWnd` proxy thread.
///
/// Combines Tier 0a (transparent `Shell_TrayWnd` `WM_COPYDATA` proxy), Tier 0 (`ITrayNotify` +
/// `ToolbarWindow32`), and Tier 1 (`NotifyIconSettings` + WIC PNG + `Shell_NotifyIconGetRect`),
/// cleaning up both proxy window and COM registrations on [`Drop`].
pub struct TrayTracker {
    thread_id: Arc<AtomicU32>,
    refresh_pending: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    tap_enabled: bool,
    tap_status: Arc<AtomicU8>,
    snapshot: Arc<RwLock<Vec<TrayIconEntry>>>,
    screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    proxy_hwnd: Arc<AtomicIsize>,
    pending_local_override: Arc<Mutex<Option<Vec<LocalTrayLayoutEntry>>>>,
    pending_blink_clears: Arc<Mutex<Vec<TrayClearBlinkTarget>>>,
    join_handle: Option<JoinHandle<()>>,
}

impl TrayTracker {
    /// Starts the background STA COM tray tracker thread using `Persistent` mode (overridable
    /// via `RUNE_SHELL_TRAY_PROXY_MODE=ondemand`).
    pub fn start<F>(on_change: F) -> Result<Self>
    where
        F: Fn(Vec<TrayIconEntry>) + Send + Sync + 'static,
    {
        let env_ondemand = std::env::var("RUNE_SHELL_TRAY_PROXY_MODE")
            .ok()
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("ondemand"));
        let mode = if env_ondemand {
            TrayProxyMode::OnDemand
        } else {
            TrayProxyMode::Persistent
        };
        Self::start_with_mode(on_change, mode)
    }

    /// Starts the background STA COM tray tracker thread with explicit [`TrayProxyMode`],
    /// read-only `tray_tap.dll` bypass toggle, and optional `NIF_INFO` balloon notification
    /// callback.
    pub fn start_with_options<F>(
        on_change: F,
        mode: TrayProxyMode,
        enable_tray_tap: bool,
        on_tray_balloon: Option<TrayBalloonCallback>,
    ) -> Result<Self>
    where
        F: Fn(Vec<TrayIconEntry>) + Send + Sync + 'static,
    {
        let strict_live_only = !cfg!(test);
        let explorer_tray_present = find_explorer_primary_tray_hwnd().is_some();
        let effective_tap = enable_tray_tap && !cfg!(test);
        let enable_proxy = !cfg!(test)
            && should_enable_tray_proxy(mode, explorer_tray_present, effective_tap);
        if !cfg!(test) && mode == TrayProxyMode::Persistent && !enable_proxy {
            crate::logger::log_info(format!(
                "tray proxy disabled in Overlay/tap mode (explorer_tray_present={explorer_tray_present}, tray_tap={effective_tap})"
            ));
        }
        Self::start_with_proxy_internal(
            on_change,
            enable_proxy,
            strict_live_only,
            enable_proxy,
            true,
            effective_tap,
            on_tray_balloon,
        )
    }

    /// Starts the background STA COM tray tracker thread with explicit [`TrayProxyMode`].
    ///
    /// Non-blocking (`< 1 ms`): returns immediately once the tracker thread's Win32 message queue
    /// is initialized, running COM / Registry / UIA / WIC enumeration and proxy creation strictly
    /// on the background thread (and NEVER hiding `Shell_TrayWnd` before `hide_taskbars_now()`).
    pub fn start_with_mode<F>(on_change: F, mode: TrayProxyMode) -> Result<Self>
    where
        F: Fn(Vec<TrayIconEntry>) + Send + Sync + 'static,
    {
        let strict_live_only = !cfg!(test);
        let explorer_tray_present = find_explorer_primary_tray_hwnd().is_some();
        let enable_proxy =
            !cfg!(test) && should_enable_tray_proxy(mode, explorer_tray_present, false);
        if !cfg!(test) && mode == TrayProxyMode::Persistent && !enable_proxy {
            crate::logger::log_info(
                "tray proxy disabled in Overlay mode (explorer Shell_TrayWnd is alive)",
            );
        }
        Self::start_with_proxy_internal(
            on_change,
            enable_proxy,
            strict_live_only,
            enable_proxy,
            true,
            false,
            None,
        )
    }

    /// Starts the tracker with explicit control over the `Shell_TrayWnd` transparent proxy,
    /// strict live-only filtering, and `TaskbarCreated` broadcast.
    pub fn start_with_proxy<F>(
        on_change: F,
        enable_proxy: bool,
        strict_live_only: bool,
        broadcast_created: bool,
    ) -> Result<Self>
    where
        F: Fn(Vec<TrayIconEntry>) + Send + Sync + 'static,
    {
        Self::start_with_proxy_internal(
            on_change,
            enable_proxy,
            strict_live_only,
            broadcast_created,
            false,
            false,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with_proxy_internal<F>(
        on_change: F,
        enable_proxy: bool,
        strict_live_only: bool,
        broadcast_created: bool,
        defer_initial_scan: bool,
        enable_tray_tap: bool,
        on_tray_balloon: Option<TrayBalloonCallback>,
    ) -> Result<Self>
    where
        F: Fn(Vec<TrayIconEntry>) + Send + Sync + 'static,
    {
        let snapshot = Arc::new(RwLock::new(Vec::new()));
        let snap_clone = Arc::clone(&snapshot);
        let screen_rects = Arc::new(RwLock::new(TrayScreenRectMap::default()));
        register_active_tray_screen_rects(&screen_rects);
        let rects_clone = Arc::clone(&screen_rects);
        let proxy_hwnd = Arc::new(AtomicIsize::new(0));
        let proxy_hwnd_clone = Arc::clone(&proxy_hwnd);
        let thread_id = Arc::new(AtomicU32::new(0));
        let tid_clone = Arc::clone(&thread_id);
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let refresh_clone = Arc::clone(&refresh_pending);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let tap_status = Arc::new(AtomicU8::new(if enable_tray_tap {
            TapClientStatus::Connecting as u8
        } else {
            TapClientStatus::Disabled as u8
        }));
        let tap_status_clone = Arc::clone(&tap_status);
        let pending_local_override = Arc::new(Mutex::new(None));
        let pending_local_clone = Arc::clone(&pending_local_override);
        let pending_blink_clears = Arc::new(Mutex::new(Vec::new()));
        let pending_blink_clone = Arc::clone(&pending_blink_clears);
        let callback: TrayChangeCallback = Arc::new(on_change);
        let (tx, rx) = mpsc::sync_channel::<Result<u32>>(1);

        let join_handle = thread::Builder::new()
            .name("shell-win32-tray-tracker".into())
            .spawn(move || {
                run_tray_tracker_thread(
                    snap_clone,
                    rects_clone,
                    proxy_hwnd_clone,
                    tid_clone,
                    refresh_clone,
                    stop_clone,
                    tap_status_clone,
                    pending_local_clone,
                    pending_blink_clone,
                    callback,
                    on_tray_balloon,
                    enable_proxy,
                    enable_tray_tap,
                    strict_live_only,
                    broadcast_created,
                    defer_initial_scan,
                    tx,
                );
            })
            .map_err(|e| ShellWin32Error::InvalidState(format!("spawn tray thread: {e}")))?;

        match rx.recv() {
            Ok(Ok(_tid)) => Ok(Self {
                thread_id,
                refresh_pending,
                stop_flag,
                tap_enabled: enable_tray_tap,
                tap_status,
                snapshot,
                screen_rects,
                proxy_hwnd,
                pending_local_override,
                pending_blink_clears,
                join_handle: Some(join_handle),
            }),
            Ok(Err(err)) => {
                let _ = join_handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = join_handle.join();
                Err(ShellWin32Error::InvalidState(
                    "tray tracker thread terminated during startup".into(),
                ))
            }
        }
    }

    /// Returns the current lifecycle status of the read-only `tray_tap.dll` client.
    pub fn tap_status(&self) -> TapClientStatus {
        match self.tap_status.load(Ordering::Acquire) {
            1 => TapClientStatus::Connecting,
            2 => TapClientStatus::Active,
            3 => TapClientStatus::Degraded,
            _ => TapClientStatus::Disabled,
        }
    }

    /// Returns `true` while the read-only `tray_tap.dll` bypass is actively streaming events.
    pub fn is_tap_active(&self) -> bool {
        self.tap_status() == TapClientStatus::Active
    }

    /// Returns a cloned snapshot of the current live system tray icons.
    pub fn snapshot(&self) -> Vec<TrayIconEntry> {
        self.snapshot
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns a shared handle to the icon screen-rect table served to `Shell_NotifyIconGetRect`.
    pub fn screen_rects_handle(&self) -> Arc<RwLock<TrayScreenRectMap>> {
        Arc::clone(&self.screen_rects)
    }

    /// Replaces the current screen-space MenuBar tray icon coordinates.
    pub fn update_screen_rects(&self, rects: TrayScreenRectMap) {
        if let Ok(mut guard) = self.screen_rects.write() {
            *guard = rects;
        }
    }

    /// Updates the physical-pixel screen rect for a single MenuBar tray icon (`Shell_NotifyIconGetRect`).
    pub fn update_item_screen_rect(&self, id: &str, rect: ScreenRectPx) {
        if id.is_empty() || rect.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.screen_rects.write() {
            guard.items.insert(id.to_string(), rect);
        }
    }

    /// Returns the HWND of our active `Shell_TrayWnd` proxy if enabled and created.
    pub fn proxy_hwnd(&self) -> Option<isize> {
        let raw = self.proxy_hwnd.load(Ordering::Acquire);
        (raw != 0).then_some(raw)
    }

    /// Enables or tears down the `Shell_TrayWnd` `WM_COPYDATA` proxy window dynamically on the
    /// tracker thread (used for `TrayProxyMode::OnDemand` and WinUI 3 compatibility).
    pub fn set_proxy_active(&self, active: bool) -> bool {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid == 0 {
            return false;
        }
        unsafe {
            PostThreadMessageW(
                tid,
                WM_TRAY_SET_PROXY_ACTIVE,
                WPARAM(usize::from(active)),
                LPARAM(0),
            )
        }
        .is_ok()
    }

    /// Requests an asynchronous refresh of tray icon metadata on the tracker thread (coalesced).
    pub fn refresh_now(&self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0
            && self
                .refresh_pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let posted = unsafe {
                PostThreadMessageW(tid, WM_TRAY_FORCE_REFRESH, WPARAM(0), LPARAM(0))
            };
            if posted.is_err() {
                self.refresh_pending.store(false, Ordering::Release);
            }
        }
    }

    /// Requests a lightweight coalesced liveness check (`force_nis_registry_read = false`) so
    /// `NotifyIconSettings` registry/UIA scans run only if a tray executable's PID set changed.
    pub fn check_liveness_now(&self) {
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0
            && self
                .refresh_pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let posted = unsafe {
                PostThreadMessageW(tid, WM_TRAY_CHECK_LIVENESS, WPARAM(0), LPARAM(0))
            };
            if posted.is_err() {
                self.refresh_pending.store(false, Ordering::Release);
            }
        }
    }

    /// Immediately reflects a user-committed MenuBar drag/reorder inside the tracker's in-memory
    /// state (without blocking the UI thread on tracker scans) so concurrent `NIM_MODIFY` updates
    /// never revert the dragged icon before the async Windows registry write completes.
    pub fn apply_local_layout_sync(&self, ordered_entries: &[TrayIconEntry]) {
        let overrides: Vec<LocalTrayLayoutEntry> = ordered_entries
            .iter()
            .enumerate()
            .map(|(idx, entry)| LocalTrayLayoutEntry {
                entry: entry.clone(),
                ui_order: idx,
            })
            .collect();
        *self
            .pending_local_override
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(overrides);
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_TRAY_APPLY_LOCAL_LAYOUT, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Lock-free notification that the user clicked (left/double/right) the tray slot identified
    /// by `key = (owner_hwnd, uid)`. Immediately clears `is_blinking = false` on the tracker thread
    /// and emits an updated snapshot without blocking the UI thread or holding locks across Win32
    /// message dispatch.
    pub fn notify_slot_clicked(&self, key: TrayRuntimeKey) {
        self.pending_blink_clears
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(TrayClearBlinkTarget::RuntimeKey(key));
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_TRAY_CLEAR_BLINKING, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Lock-free notification that the user clicked the tray icon matching [`TrayIconEntry::id`],
    /// immediately clearing `is_blinking = false` so any collapsed auto-peeking icon retracts.
    pub fn clear_blinking_by_id(&self, id: &str) {
        if id.is_empty() {
            return;
        }
        self.pending_blink_clears
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(TrayClearBlinkTarget::EntryId(id.to_string()));
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_TRAY_CLEAR_BLINKING, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for TrayTracker {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if self.tap_enabled {
            emergency_stop_tray_tap();
        }
        let tid = self.thread_id.load(Ordering::Acquire);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
        let raw = self.proxy_hwnd.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let _ = ACTIVE_PROXY_TRAY_HWND.compare_exchange(
                raw,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }
}
