use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak, mpsc};
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_SUCCESS, E_NOINTERFACE, E_POINTER, HWND, LPARAM, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::{HKEY, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RegNotifyChangeKeyValue};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_DESTROY, GetMessageW, GetWindowThreadProcessId, HICON, KillTimer, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, OBJID_WINDOW, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, SetTimer, TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT, WM_TIMER};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface};
use windows_registry::{CURRENT_USER, Key};
use crate::raii::OwnedHandle;
use crate::window_tracker::ScreenRectPx;
use crate::{ComGuard, Result, ShellWin32Error};

use super::click::register_active_tray_screen_rects;
use super::core::{TrayScanner, query_default_tray_icon_size_px};
use super::proxy::{ACTIVE_PROXY_TRAY_HWND, PendingProxyEvent, TrayProxyThread, broadcast_taskbar_created_and_rehide_shell, drain_pending_proxy_events, reassert_tray_proxy_topmost, resolve_exe_path_for_hwnd};
use super::state::{LocalTrayLayoutEntry, ProxyRectIdentity, TrayChangeCallback, TrayClearBlinkTarget, TrayState};
use super::tap_client::{TapClientEvent, TapClientStatus, TrayTapClient, emergency_stop_tray_tap};
use super::types::{CLSID_TRAY_NOTIFY, IID_INOTIFICATION_CB, IID_ITRAY_NOTIFY_LEGACY, IID_ITRAY_NOTIFY_WIN8PLUS, IID_IUNKNOWN, LAST_SELF_REGISTRY_WRITE_MS, SELF_REGISTRY_WRITE_DEBOUNCE_MS, ShellTrayBalloonEvent, TRAY_HEAVY_LIVENESS_INTERVAL_MS, TRAY_LIVENESS_SETTLE_MS, TRAY_LIVENESS_SETTLE_TIMER_ID, TRAY_POLL_INTERVAL_MS, TRAY_REFRESH_TIMER_ID, TRAY_TAP_ACTIVE_FAST_POLL_MS, TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS, TrayBalloonCallback, TrayIconEntry, TrayProxyMode, TrayRuntimeKey, TrayScreenRectMap, WM_TRAY_APPLY_LOCAL_LAYOUT, WM_TRAY_CHECK_LIVENESS, WM_TRAY_CLEAR_BLINKING, WM_TRAY_DRAIN_PROXY, WM_TRAY_DRAIN_TAP, WM_TRAY_FORCE_REFRESH, WM_TRAY_SET_PROXY_ACTIVE, monotonic_ms_now, remaining_self_write_debounce_ms};
use super::uia::release_thread_tray_uia;

/// Binary layout of Explorer's `NOTIFYITEM` passed to `INotificationCb::Notify`.
#[repr(C)]
pub struct NotifyItem {
    pub psz_exe_name: *mut u16,
    pub psz_tip: *mut u16,
    pub h_icon: HICON,
    pub h_wnd: HWND,
    pub dw_preference: u32,
    pub u_id: u32,
    pub guid_item: GUID,
}

#[repr(C)]
struct IUnknownVtbl {
    query_interface:
        unsafe extern "system" fn(this: *mut c_void, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(this: *mut c_void) -> u32,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
}

#[repr(C)]
struct ITrayNotifyWin8Vtbl {
    base: IUnknownVtbl,
    register_callback: unsafe extern "system" fn(
        this: *mut c_void,
        callback: *mut c_void,
        cookie: *mut u32,
    ) -> HRESULT,
    unregister_callback: unsafe extern "system" fn(this: *mut c_void, cookie: *const u32) -> HRESULT,
    set_preference: unsafe extern "system" fn(this: *mut c_void, item: *const NotifyItem) -> HRESULT,
    enable_auto_tray: unsafe extern "system" fn(this: *mut c_void, enabled: BOOL) -> HRESULT,
    do_action: unsafe extern "system" fn(this: *mut c_void, enabled: BOOL) -> HRESULT,
}

#[repr(C)]
struct ITrayNotifyLegacyVtbl {
    base: IUnknownVtbl,
    register_callback:
        unsafe extern "system" fn(this: *mut c_void, callback: *mut c_void) -> HRESULT,
    set_preference: unsafe extern "system" fn(this: *mut c_void, item: *const NotifyItem) -> HRESULT,
    enable_auto_tray: unsafe extern "system" fn(this: *mut c_void, enabled: BOOL) -> HRESULT,
}

#[repr(C)]
pub(super) struct INotificationCbVtbl {
    base: IUnknownVtbl,
    notify: unsafe extern "system" fn(
        this: *mut c_void,
        dw_message: u32,
        notify_item: *mut NotifyItem,
    ) -> HRESULT,
}

#[repr(C)]
pub(super) struct NotificationCbObject {
    pub(super) vtable: &'static INotificationCbVtbl,
    pub(super) ref_count: AtomicU32,
    pub(super) state: Arc<Mutex<TrayState>>,
}

pub(super) static NOTIFICATION_CB_VTBL: INotificationCbVtbl = INotificationCbVtbl {
    base: IUnknownVtbl {
        query_interface: cb_query_interface,
        add_ref: cb_add_ref,
        release: cb_release,
    },
    notify: cb_notify,
};

unsafe extern "system" fn cb_query_interface(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    if riid.is_null() {
        return E_NOINTERFACE;
    }
    let guid = unsafe { *riid };
    if guid == IID_IUNKNOWN || guid == IID_INOTIFICATION_CB {
        unsafe {
            *ppv = this;
            cb_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const NotificationCbObject) };
    obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
    let obj = unsafe { &*(this as *const NotificationCbObject) };
    let prev = obj.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut NotificationCbObject));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn cb_notify(
    this: *mut c_void,
    dw_message: u32,
    notify_item: *mut NotifyItem,
) -> HRESULT {
    if this.is_null() || notify_item.is_null() {
        return S_OK;
    }
    let obj = unsafe { &*(this as *const NotificationCbObject) };
    let item = unsafe { &*notify_item };
    let pending = {
        if let Ok(mut guard) = obj.state.lock() {
            guard
                .upsert_from_notify(dw_message, item)
                .map(|list| (Arc::clone(&guard.on_change), list))
        } else {
            None
        }
    };
    if let Some((cb, list)) = pending {
        for entry in &list {
            crate::logger::log_info(format!(
                "tray icon discovered: exe='{}' tooltip='{}' hwnd=0x{:x} uid={} cb=0x{:x} ver={} visible={} promoted={}",
                entry.exe_name,
                entry.tooltip,
                entry.hwnd,
                entry.uid,
                entry.callback_message,
                entry.version,
                entry.is_visible,
                entry.is_promoted
            ));
        }
        crate::logger::log_info(format!("tray refresh committed {} icons", list.len()));
        cb(list);
    }
    S_OK
}

pub(super) enum TrayNotifyConnection {
    Win8Plus { ptr: *mut c_void, cookie: u32 },
    Legacy { ptr: *mut c_void },
}

impl TrayNotifyConnection {
    pub(super) unsafe fn try_connect(cb_ptr: *mut c_void) -> Option<Self> {
        let unknown: IUnknown =
            unsafe { CoCreateInstance(&CLSID_TRAY_NOTIFY, None, CLSCTX_LOCAL_SERVER) }.ok()?;

        let mut raw: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { unknown.query(&IID_ITRAY_NOTIFY_WIN8PLUS, &mut raw) };
        if hr.is_ok() && !raw.is_null() {
            let vtbl = unsafe { *(raw as *const *const ITrayNotifyWin8Vtbl) };
            let mut cookie: u32 = 0;
            let reg_hr = unsafe { ((*vtbl).register_callback)(raw, cb_ptr, &mut cookie) };
            if reg_hr.is_ok() && cookie != 0 {
                return Some(Self::Win8Plus { ptr: raw, cookie });
            }
            let stub_cookie_zero = reg_hr.is_ok() && cookie == 0;
            unsafe {
                ((*vtbl).base.release)(raw);
            }
            if stub_cookie_zero {
                crate::logger::log_info(
                    "ITrayNotifyWin8 RegisterCallback returned stub cookie=0; disabling COM mode",
                );
                return None;
            }
        }

        let mut raw_legacy: *mut c_void = std::ptr::null_mut();
        let hr_legacy = unsafe { unknown.query(&IID_ITRAY_NOTIFY_LEGACY, &mut raw_legacy) };
        if hr_legacy.is_ok() && !raw_legacy.is_null() {
            let vtbl = unsafe { *(raw_legacy as *const *const ITrayNotifyLegacyVtbl) };
            let reg_hr = unsafe { ((*vtbl).register_callback)(raw_legacy, cb_ptr) };
            if reg_hr.is_ok() {
                return Some(Self::Legacy { ptr: raw_legacy });
            }
            unsafe {
                ((*vtbl).base.release)(raw_legacy);
            }
        }

        None
    }

    pub(super) unsafe fn disconnect(self) {
        match self {
            Self::Win8Plus { ptr, cookie } => unsafe {
                let vtbl = *(ptr as *const *const ITrayNotifyWin8Vtbl);
                let _ = ((*vtbl).unregister_callback)(ptr, &cookie);
                ((*vtbl).base.release)(ptr);
            },
            Self::Legacy { ptr } => unsafe {
                let vtbl = *(ptr as *const *const ITrayNotifyLegacyVtbl);
                let _ = ((*vtbl).register_callback)(ptr, std::ptr::null_mut());
                ((*vtbl).base.release)(ptr);
            },
        }
    }
}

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
        let enable_proxy = !cfg!(test) && mode == TrayProxyMode::Persistent;
        Self::start_with_proxy_internal(
            on_change,
            enable_proxy,
            strict_live_only,
            enable_proxy,
            true,
            enable_tray_tap && !cfg!(test),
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
        let enable_proxy = !cfg!(test) && mode == TrayProxyMode::Persistent;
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

fn trigger_state_refresh(
    state: &Arc<Mutex<TrayState>>,
    toolbar_only: bool,
    force_nis_registry_read: bool,
    allow_nis_rescan: bool,
) {
    let pending = {
        if let Ok(mut guard) = state.lock() {
            let prev_ids: Vec<String> = guard
                .shared_snapshot
                .read()
                .ok()
                .map(|s| s.iter().map(|e| e.id.clone()).collect())
                .unwrap_or_default();
            guard
                .rebuild_and_commit(toolbar_only, force_nis_registry_read, allow_nis_rescan)
                .map(|list| {
                    let next_ids: Vec<String> = list.iter().map(|e| e.id.clone()).collect();
                    let membership_changed = next_ids != prev_ids;
                    (Arc::clone(&guard.on_change), list, membership_changed)
                })
        } else {
            None
        }
    };
    if let Some((cb, list, membership_changed)) = pending {
        // Avoid spamming `log_info` at 120 ms cadence during unread message blink frames;
        // emit per-icon discovery logs only when slot membership changes.
        if membership_changed {
            for entry in &list {
                crate::logger::log_info(format!(
                    "tray icon discovered: exe='{}' tooltip='{}' hwnd=0x{:x} uid={} cb=0x{:x} ver={} visible={} promoted={}",
                    entry.exe_name,
                    entry.tooltip,
                    entry.hwnd,
                    entry.uid,
                    entry.callback_message,
                    entry.version,
                    entry.is_visible,
                    entry.is_promoted
                ));
            }
            crate::logger::log_info(format!("tray refresh committed {} icons", list.len()));
        }
        cb(list);
    }
}

fn open_notify_icon_watch_handles() -> Option<(Key, OwnedHandle)> {
    let key = CURRENT_USER
        .options()
        .read()
        .access(KEY_NOTIFY.0)
        .open(r"Control Panel\NotifyIconSettings")
        .ok()?;

    let event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
    let ev_guard = OwnedHandle::from_raw(event)?;

    let arm = unsafe {
        RegNotifyChangeKeyValue(
            HKEY(key.as_raw()),
            true,
            REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET,
            Some(ev_guard.0),
            true,
        )
    };
    if arm != ERROR_SUCCESS {
        return None;
    }

    Some((key, ev_guard))
}

struct ActiveTrayDestroyWatch {
    tid: u32,
    identities: Weak<RwLock<Vec<ProxyRectIdentity>>>,
    refresh_pending: Weak<AtomicBool>,
}

static ACTIVE_TRAY_DESTROY_WATCH: OnceLock<RwLock<Option<ActiveTrayDestroyWatch>>> = OnceLock::new();

fn active_tray_destroy_watch() -> &'static RwLock<Option<ActiveTrayDestroyWatch>> {
    ACTIVE_TRAY_DESTROY_WATCH.get_or_init(|| RwLock::new(None))
}

unsafe extern "system" fn tray_destroy_win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.is_invalid() {
        return;
    }
    if event != EVENT_OBJECT_DESTROY {
        return;
    }
    let raw = hwnd.0 as isize;
    let mut destroyed_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut destroyed_pid));
    }
    if destroyed_pid == 0 && event_thread != 0 {
        destroyed_pid = OwnedHandle::query_pid_from_tid(event_thread);
    }
    if destroyed_pid != 0 && destroyed_pid == crate::window_tracker::current_process_id_cached() {
        return;
    }
    let Ok(guard) = active_tray_destroy_watch().read() else {
        return;
    };
    let Some(ref watch) = *guard else {
        return;
    };
    let Some(ids_arc) = watch.identities.upgrade() else {
        return;
    };
    let (direct_hwnd_match, liveness_candidate) = ids_arc
        .read()
        .ok()
        .map(|ids| {
            let direct = ids.iter().any(|item| item.hwnd == raw);
            let candidate = direct
                || ids.iter().any(|item| {
                    item.hwnd == 0
                        || (event_thread != 0 && item.tid == event_thread)
                        || (destroyed_pid != 0 && item.pid == destroyed_pid)
                });
            (direct, candidate)
        })
        .unwrap_or((false, false));
    if !liveness_candidate {
        return;
    }
    let msg_id = if direct_hwnd_match {
        WM_TRAY_FORCE_REFRESH
    } else {
        WM_TRAY_CHECK_LIVENESS
    };
    let tid = watch.tid;
    let Some(pending_arc) = watch.refresh_pending.upgrade() else {
        return;
    };
    drop(guard);
    if tid != 0
        && pending_arc
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        && unsafe { PostThreadMessageW(tid, msg_id, WPARAM(0), LPARAM(0)) }.is_err()
    {
        pending_arc.store(false, Ordering::Release);
    }
}

fn drain_pending_tap_events(
    state: &Arc<Mutex<TrayState>>,
    pending_tap: &Arc<Mutex<Vec<TapClientEvent>>>,
    on_tray_balloon: &Option<TrayBalloonCallback>,
    toolbar_only: bool,
) {
    let events = {
        let mut guard = pending_tap.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return;
        }
        std::mem::take(&mut *guard)
    };

    let mut latest_list: Option<(TrayChangeCallback, Vec<TrayIconEntry>)> = None;
    let mut pending_balloons: Vec<ShellTrayBalloonEvent> = Vec::new();
    let mut needs_fallback_refresh = false;

    for event in events {
        match event {
            TapClientEvent::Connected(_) => {
                if let Ok(mut guard) = state.lock() {
                    guard.set_tap_active(true);
                }
            }
            TapClientEvent::Detached(_) => {
                if let Ok(mut guard) = state.lock() {
                    guard.set_tap_active(false);
                }
                needs_fallback_refresh = true;
            }
            TapClientEvent::StatusChanged(status) => {
                let active = status == TapClientStatus::Active;
                if let Ok(mut guard) = state.lock() {
                    guard.set_tap_active(active);
                }
                if status == TapClientStatus::Degraded {
                    needs_fallback_refresh = true;
                }
            }
            TapClientEvent::NotifyIcon(ev) => {
                let exe_name = resolve_exe_path_for_hwnd(ev.owner_hwnd as isize);
                if let Ok(mut guard) = state.lock() {
                    let (list_opt, balloon_opt) = guard.apply_tap_event(&ev, exe_name);
                    if let Some(list) = list_opt {
                        latest_list = Some((Arc::clone(&guard.on_change), list));
                    }
                    if let Some(balloon) = balloon_opt {
                        pending_balloons.push(balloon);
                    }
                }
            }
            TapClientEvent::OwnerProcessExited { owner_hwnd, .. } => {
                if let Ok(mut guard) = state.lock()
                    && let Some(list) = guard.remove_tap_owner(owner_hwnd)
                {
                    latest_list = Some((Arc::clone(&guard.on_change), list));
                }
            }
        }
    }

    if let Some((cb, list)) = latest_list {
        cb(list);
    }
    if let Some(balloon_cb) = on_tray_balloon {
        for balloon in pending_balloons {
            balloon_cb(balloon);
        }
    }
    if needs_fallback_refresh {
        trigger_state_refresh(state, toolbar_only, false, true);
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_lines)]
fn run_tray_tracker_thread(
    snapshot: Arc<RwLock<Vec<TrayIconEntry>>>,
    screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    proxy_hwnd_out: Arc<AtomicIsize>,
    thread_id: Arc<AtomicU32>,
    refresh_pending: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    tap_status_out: Arc<AtomicU8>,
    pending_local_override: Arc<Mutex<Option<Vec<LocalTrayLayoutEntry>>>>,
    pending_blink_clears: Arc<Mutex<Vec<TrayClearBlinkTarget>>>,
    on_change: TrayChangeCallback,
    on_tray_balloon: Option<TrayBalloonCallback>,
    enable_proxy: bool,
    enable_tray_tap: bool,
    strict_live_only: bool,
    broadcast_created: bool,
    defer_initial_scan: bool,
    tx: mpsc::SyncSender<Result<u32>>,
) {
    let _com = ComGuard::init_sta();
    struct TrayTrackerTlsCleanup;
    impl Drop for TrayTrackerTlsCleanup {
        fn drop(&mut self) {
            release_thread_tray_uia();
        }
    }
    let _uia_tls_cleanup = TrayTrackerTlsCleanup;
    let tid = unsafe { GetCurrentThreadId() };
    // Force Win32 message queue creation BEFORE publishing `tid` so `PostThreadMessageW` works
    // immediately if `TrayTracker` returns asynchronously (`defer_initial_scan == true`).
    let mut init_msg = MSG::default();
    unsafe {
        let _ = PeekMessageW(&mut init_msg, None, 0, 0, PM_NOREMOVE);
    }
    thread_id.store(tid, Ordering::Release);
    if defer_initial_scan {
        let _ = tx.send(Ok(tid));
        if stop_flag.load(Ordering::Acquire) {
            return;
        }
    }

    let icon_target_px = query_default_tray_icon_size_px();
    let proxy_identities = Arc::new(RwLock::new(Vec::new()));
    let state = Arc::new(Mutex::new(TrayState {
        tap_items: HashMap::new(),
        tap_order: Vec::new(),
        tap_visuals: HashMap::new(),
        tap_active: false,
        proxy_items: HashMap::new(),
        proxy_order: Vec::new(),
        proxy_visuals: HashMap::new(),
        com_items: HashMap::new(),
        com_order: Vec::new(),
        deleted_identities: HashSet::new(),
        toolbar_scanner: TrayScanner::new(icon_target_px),
        png_cache: HashMap::new(),
        path_icon_cache: HashMap::new(),
        cached_nis_items: Vec::new(),
        cached_ui_order_by_identity: HashMap::new(),
        cached_promoted_by_identity: HashMap::new(),
        cached_uia_hints: Vec::new(),
        cached_show_all_tray_icons: false,
        local_order_hints: HashMap::new(),
        pending_local_override,
        pending_blink_clears,
        known_nis_exes: HashSet::new(),
        last_live_nis_exes: HashSet::new(),
        last_live_nis_pids: HashSet::new(),
        nis_initialized: false,
        nis_explorer_reachable: false,
        liveness_tick_counter: 0,
        strict_live_only,
        initial_summary_logged: false,
        last_logged_membership: Vec::new(),
        icon_target_px,
        nis_explorer_verified_ids: HashSet::new(),
        hermetic_nis_cache: false,
        shared_snapshot: snapshot,
        proxy_identities: Arc::clone(&proxy_identities),
        on_change,
    }));

    let cb_obj = Box::into_raw(Box::new(NotificationCbObject {
        vtable: &NOTIFICATION_CB_VTBL,
        ref_count: AtomicU32::new(1),
        state: Arc::clone(&state),
    }));

    let connection = if !stop_flag.load(Ordering::Acquire) {
        unsafe { TrayNotifyConnection::try_connect(cb_obj as *mut c_void) }
    } else {
        None
    };
    let toolbar_only = connection.is_none();

    // Perform initial multi-tier enumeration BEFORE registering the `Shell_TrayWnd` proxy
    // so synchronous `WM_COPYDATA` callers never stall waiting for startup scans.
    if !stop_flag.load(Ordering::Acquire) {
        trigger_state_refresh(&state, toolbar_only, true, true);
    }

    let pending_proxy: Arc<Mutex<Vec<PendingProxyEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let tap_active_flag = Arc::new(AtomicBool::new(false));
    let mut proxy_hwnd_opt: Option<TrayProxyThread> =
        if enable_proxy && !stop_flag.load(Ordering::Acquire) {
            let p = TrayProxyThread::spawn(
                Arc::clone(&state),
                Arc::clone(&screen_rects),
                Arc::clone(&proxy_identities),
                icon_target_px,
                Arc::clone(&pending_proxy),
                Arc::clone(&tap_active_flag),
            );
            if let Some(ref p) = p {
                proxy_hwnd_out.store(p.hwnd, Ordering::Release);
            }
            p
        } else {
            None
        };

    let pending_tap: Arc<Mutex<Vec<TapClientEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let tap_client_opt: Option<TrayTapClient> =
        if enable_tray_tap && !stop_flag.load(Ordering::Acquire) {
            let pending_tap_cb = Arc::clone(&pending_tap);
            let tap_active_cb = Arc::clone(&tap_active_flag);
            let tap_status_cb = Arc::clone(&tap_status_out);
            Some(TrayTapClient::start(
                true,
                Arc::new(move |event| {
                    if let TapClientEvent::StatusChanged(st) = event {
                        tap_status_cb.store(st as u8, Ordering::Release);
                        tap_active_cb.store(st == TapClientStatus::Active, Ordering::Release);
                    }
                    pending_tap_cb
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(event);
                    unsafe {
                        let _ = PostThreadMessageW(tid, WM_TRAY_DRAIN_TAP, WPARAM(0), LPARAM(0));
                    }
                }),
            ))
        } else {
            None
        };

    let mut settle_timer_id: usize = 0;
    if !stop_flag.load(Ordering::Acquire)
        && let Ok(mut watch_guard) = active_tray_destroy_watch().write()
    {
        *watch_guard = Some(ActiveTrayDestroyWatch {
            tid,
            identities: Arc::downgrade(&proxy_identities),
            refresh_pending: Arc::downgrade(&refresh_pending),
        });
    }
    let destroy_hook = if !stop_flag.load(Ordering::Acquire) {
        unsafe {
            SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_DESTROY,
                None,
                Some(tray_destroy_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        }
    } else {
        HWINEVENTHOOK::default()
    };
    let reg_watch = if !stop_flag.load(Ordering::Acquire) {
        open_notify_icon_watch_handles()
    } else {
        None
    };
    // Only arm a standalone `WM_TIMER` when falling back to `GetMessageW` without `reg_watch`;
    // when `reg_watch` is active, `MsgWaitForMultipleObjectsEx` already paces the `120 ms`
    // incremental poll timeout cleanly without firing a duplicate timer wakeup.
    let timer_id = if !stop_flag.load(Ordering::Acquire) && reg_watch.is_none() {
        unsafe { SetTimer(None, TRAY_REFRESH_TIMER_ID, TRAY_POLL_INTERVAL_MS, None) }
    } else {
        0
    };
    if !defer_initial_scan {
        let _ = tx.send(Ok(tid));
    }

    if !stop_flag.load(Ordering::Acquire) && proxy_hwnd_opt.is_some() && broadcast_created {
        broadcast_taskbar_created_and_rehide_shell();
    }

    let fast_poll_interval = Duration::from_millis(TRAY_POLL_INTERVAL_MS as u64);
    let tap_fast_poll_interval = Duration::from_millis(TRAY_TAP_ACTIVE_FAST_POLL_MS as u64);
    let heavy_liveness_interval = Duration::from_millis(TRAY_HEAVY_LIVENESS_INTERVAL_MS);
    let tap_heavy_liveness_interval = Duration::from_millis(TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS);
    let mut last_fast_poll_tick = Instant::now();
    let mut last_heavy_liveness_tick = Instant::now();
    let run_periodic_poll = |proxy_slot: &Option<TrayProxyThread>,
                             fast_tick: &mut Instant,
                             heavy_tick: &mut Instant| {
        let tap_is_active = tap_active_flag.load(Ordering::Acquire);
        let eff_heavy = if tap_is_active {
            tap_heavy_liveness_interval
        } else {
            heavy_liveness_interval
        };
        let run_heavy = heavy_tick.elapsed() >= eff_heavy;
        if run_heavy {
            if !tap_is_active
                && let Some(proxy_hwnd) = proxy_slot.as_ref().map(TrayProxyThread::hwnd)
            {
                reassert_tray_proxy_topmost(proxy_hwnd);
            }
            trigger_state_refresh(&state, toolbar_only, false, true);
            *heavy_tick = Instant::now();
        } else if !tap_is_active {
            trigger_state_refresh(&state, toolbar_only, false, false);
        } else {
            // While `tray_tap.dll` streams real-time updates, only advance Ghost Hold / blink
            // timers without running 8.3 Hz ToolbarWindow32 scans.
            let changed = {
                if let Ok(mut guard) = state.lock() {
                    guard.advance_proxy_visual_timers(monotonic_ms_now());
                    guard
                        .rebuild_and_commit(false, false, false)
                        .map(|list| (Arc::clone(&guard.on_change), list))
                } else {
                    None
                }
            };
            if let Some((cb, list)) = changed {
                cb(list);
            }
        }
        *fast_tick = Instant::now();
    };

    let mut handle_control_msg = |msg: &MSG,
                                  proxy_slot: &mut Option<TrayProxyThread>,
                                  fast_tick: &mut Instant,
                                  heavy_tick: &mut Instant|
     -> bool {
        if msg.message == WM_TRAY_DRAIN_TAP {
            drain_pending_tap_events(&state, &pending_tap, &on_tray_balloon, toolbar_only);
            return true;
        }
        if msg.message == WM_TRAY_DRAIN_PROXY {
            drain_pending_proxy_events(&state, &pending_proxy);
            return true;
        }
        if msg.message == WM_TRAY_APPLY_LOCAL_LAYOUT {
            if let Ok(mut guard) = state.lock() {
                let _ = guard.absorb_pending_local_override();
            }
            return true;
        }
        if msg.message == WM_TRAY_CLEAR_BLINKING {
            trigger_state_refresh(&state, toolbar_only, false, false);
            return true;
        }
        if msg.message == WM_TRAY_FORCE_REFRESH {
            refresh_pending.store(false, Ordering::Release);
            trigger_state_refresh(&state, toolbar_only, true, true);
            *fast_tick = Instant::now();
            *heavy_tick = Instant::now();
            settle_timer_id = unsafe {
                SetTimer(
                    None,
                    if settle_timer_id != 0 {
                        settle_timer_id
                    } else {
                        TRAY_LIVENESS_SETTLE_TIMER_ID
                    },
                    TRAY_LIVENESS_SETTLE_MS,
                    None,
                )
            };
            return true;
        }
        if msg.message == WM_TRAY_CHECK_LIVENESS {
            refresh_pending.store(false, Ordering::Release);
            trigger_state_refresh(&state, toolbar_only, false, true);
            *fast_tick = Instant::now();
            *heavy_tick = Instant::now();
            settle_timer_id = unsafe {
                SetTimer(
                    None,
                    if settle_timer_id != 0 {
                        settle_timer_id
                    } else {
                        TRAY_LIVENESS_SETTLE_TIMER_ID
                    },
                    TRAY_LIVENESS_SETTLE_MS,
                    None,
                )
            };
            return true;
        }
        if msg.message == WM_TRAY_SET_PROXY_ACTIVE {
            let want_active = msg.wParam.0 != 0;
            if want_active && proxy_slot.is_none() {
                if let Some(proxy) = TrayProxyThread::spawn(
                    Arc::clone(&state),
                    Arc::clone(&screen_rects),
                    Arc::clone(&proxy_identities),
                    icon_target_px,
                    Arc::clone(&pending_proxy),
                    Arc::clone(&tap_active_flag),
                ) {
                    proxy_hwnd_out.store(proxy.hwnd, Ordering::Release);
                    *proxy_slot = Some(proxy);
                    broadcast_taskbar_created_and_rehide_shell();
                }
            } else if !want_active
                && let Some(ph) = proxy_slot.take()
            {
                proxy_hwnd_out.store(0, Ordering::Release);
                ph.shutdown();
                trigger_state_refresh(&state, toolbar_only, true, true);
                *fast_tick = Instant::now();
                *heavy_tick = Instant::now();
            }
            return true;
        }
        if msg.message == WM_TIMER {
            if settle_timer_id != 0 && msg.wParam.0 == settle_timer_id {
                unsafe {
                    let _ = KillTimer(None, settle_timer_id);
                }
                settle_timer_id = 0;
                trigger_state_refresh(&state, toolbar_only, false, true);
                *fast_tick = Instant::now();
                *heavy_tick = Instant::now();
                return true;
            }
            run_periodic_poll(proxy_slot, fast_tick, heavy_tick);
            return true;
        }
        false
    };

    if let Some((reg_key, reg_event)) = reg_watch {
        let handles = [reg_event.0];
        let mut quit = false;
        let mut deferred_reg_rescan_deadline: Option<Instant> = None;
        while !quit && !stop_flag.load(Ordering::Acquire) {
            let active_poll_ms = if tap_active_flag.load(Ordering::Acquire) {
                TRAY_TAP_ACTIVE_FAST_POLL_MS
            } else {
                TRAY_POLL_INTERVAL_MS
            };
            let wait_timeout_ms = if let Some(deadline) = deferred_reg_rescan_deadline {
                let rem = deadline.saturating_duration_since(Instant::now());
                (rem.as_millis().min(active_poll_ms as u128) as u32).max(1)
            } else {
                active_poll_ms
            };
            let wait_res = unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    wait_timeout_ms,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if stop_flag.load(Ordering::Acquire) {
                break;
            }
            if wait_res == WAIT_OBJECT_0 {
                // Re-arm registry watcher BEFORE reading so no concurrent write is missed.
                let _ = unsafe {
                    RegNotifyChangeKeyValue(
                        HKEY(reg_key.as_raw()),
                        true,
                        REG_NOTIFY_CHANGE_NAME | REG_NOTIFY_CHANGE_LAST_SET,
                        Some(reg_event.0),
                        true,
                    )
                };
                // Coalesce our own sequential `IsPromoted` + `UIOrderList` registry writes into a
                // single post-write rescan so mid-write notifications never clear `local_order_hints`
                // and bounce tray order before `UIOrderList` finishes writing.
                let debounce_rem_ms = remaining_self_write_debounce_ms(
                    LAST_SELF_REGISTRY_WRITE_MS.load(Ordering::Acquire),
                    monotonic_ms_now(),
                    SELF_REGISTRY_WRITE_DEBOUNCE_MS,
                );
                if debounce_rem_ms > 0 {
                    deferred_reg_rescan_deadline =
                        Some(Instant::now() + Duration::from_millis(debounce_rem_ms));
                } else {
                    deferred_reg_rescan_deadline = None;
                    trigger_state_refresh(&state, toolbar_only, true, true);
                    last_fast_poll_tick = Instant::now();
                    last_heavy_liveness_tick = Instant::now();
                }
            }

            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        quit = true;
                        break;
                    }
                    if handle_control_msg(
                        &msg,
                        &mut proxy_hwnd_opt,
                        &mut last_fast_poll_tick,
                        &mut last_heavy_liveness_tick,
                    ) {
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            if !quit
                && !stop_flag.load(Ordering::Acquire)
                && let Some(deadline) = deferred_reg_rescan_deadline
                && Instant::now() >= deadline
            {
                let debounce_rem_ms = remaining_self_write_debounce_ms(
                    LAST_SELF_REGISTRY_WRITE_MS.load(Ordering::Acquire),
                    monotonic_ms_now(),
                    SELF_REGISTRY_WRITE_DEBOUNCE_MS,
                );
                if debounce_rem_ms > 0 {
                    deferred_reg_rescan_deadline =
                        Some(Instant::now() + Duration::from_millis(debounce_rem_ms));
                } else {
                    deferred_reg_rescan_deadline = None;
                    trigger_state_refresh(&state, toolbar_only, true, true);
                    last_fast_poll_tick = Instant::now();
                    last_heavy_liveness_tick = Instant::now();
                }
            }

            let eff_fast_interval = if tap_active_flag.load(Ordering::Acquire) {
                tap_fast_poll_interval
            } else {
                fast_poll_interval
            };
            if !quit
                && !stop_flag.load(Ordering::Acquire)
                && ((wait_res == WAIT_TIMEOUT && deferred_reg_rescan_deadline.is_none())
                    || last_fast_poll_tick.elapsed() >= eff_fast_interval)
            {
                run_periodic_poll(
                    &proxy_hwnd_opt,
                    &mut last_fast_poll_tick,
                    &mut last_heavy_liveness_tick,
                );
            }
        }
    } else {
        let mut msg = MSG::default();
        unsafe {
            while !stop_flag.load(Ordering::Acquire)
                && GetMessageW(&mut msg, None, 0, 0).as_bool()
            {
                if handle_control_msg(
                    &msg,
                    &mut proxy_hwnd_opt,
                    &mut last_fast_poll_tick,
                    &mut last_heavy_liveness_tick,
                ) {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    if !destroy_hook.is_invalid() {
        unsafe {
            let _ = UnhookWinEvent(destroy_hook);
        }
    }
    if let Ok(mut watch_guard) = active_tray_destroy_watch().write()
        && watch_guard.as_ref().is_some_and(|w| w.tid == tid)
    {
        *watch_guard = None;
    }
    if settle_timer_id != 0 {
        unsafe {
            let _ = KillTimer(None, settle_timer_id);
        }
    }
    if timer_id != 0 {
        unsafe {
            let _ = KillTimer(None, timer_id);
        }
    }

    // Shut down read-only tap client cleanly BEFORE tearing down the tracker thread.
    drop(tap_client_opt);

    if let Some(proxy) = proxy_hwnd_opt {
        proxy_hwnd_out.store(0, Ordering::Release);
        proxy.shutdown();
    }
    // Merge anything the proxy queued before it shut down.
    drain_pending_proxy_events(&state, &pending_proxy);

    // Unregister COM callback and release COM interfaces BEFORE ComGuard drops.
    if let Some(conn) = connection {
        unsafe { conn.disconnect() };
    }
    unsafe {
        cb_release(cb_obj as *mut c_void);
    }
    release_thread_tray_uia();
}

