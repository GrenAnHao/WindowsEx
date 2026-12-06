//! Dedicated MTA COM real-time WPN event source (`INotificationController::RegisterDataSink`)
//! with WNF auto-reconnect, Win11 26200 WAL silent-zombie watchdog, fallback directory watcher,
//! and `self_removed_ids` loopback filtering (Design D2 & D5 / Task 2.2).
//!
//! # Architecture Highlights
//! - Declares `INotificationController` and `INotificationControllerDataSink` with `windows-core`
//!   `#[windows::core::interface]` and implements the sink with `#[windows::core::implement]`
//!   (zero hand-written COM vtables).
//! - Runs COM registration on a **dedicated MTA thread** (`CoInitializeEx(COINIT_MULTITHREADED)`),
//!   never inside `thread_pool::submit_mta`.
//! - DataSink callbacks only extract the optional `+0` hint ID (strictly when `count == 1`),
//!   forward a `RawEvent` on an unbounded channel, and return `S_OK` immediately. Batch deletes
//!   (`count > 1`) emit `WpnEvent::Deleted(None)`.
//! - Maintains `SelfRemovedTracker` so `UserNotificationListener::RemoveNotification(id)` loopback
//!   `Deleted(Some(id))` events are filtered out and never delete freshly captured notifications.
//! - Runs a lightweight overlapped `WpnDirWatcher` concurrently: if `CoCreateInstance` /
//!   `RegisterDataSink` fails OR if Win11 26200's shared `svchost` leaves `DataSink` silently
//!   zombied while `wpndatabase.db-wal` continues updating, missed rows are automatically caught
//!   up and delivery seamlessly switches to `WpnSourceMode::DirectoryFallback`.

use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shell_win32::{
    filetime_to_unix_secs, friendly_app_name_from_primary_id, resolve_toast_icon_uri,
};
use windows::UI::Notifications::Management::UserNotificationListener;
use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_OK};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{GUID, HRESULT, Interface, implement};
use windows_registry::CURRENT_USER;

use super::super::raii_handles::is_process_shutting_down;
use super::super::thread_pool::MtaComGuard;
use super::toast_xml::parse_toast_xml;
use super::watcher::{DEFAULT_WATCHER_DEBOUNCE, WpnDirWatcher};
use super::wnf::WnfSubscription;
use super::wpndb::{self, ToastRow};
use super::{WpnEvent, WpnNotification, WpnSourceMode};

/// `CLSID_MainController` (`{1FFE4FFD-25B1-40B1-A1EA-EF633353BB4E}`) hosted by `WpnUserService`.
pub const CLSID_MAIN_CONTROLLER: GUID =
    GUID::from_u128(0x1FFE_4FFD_25B1_40B1_A1EA_EF63_3353_BB4E);

/// `0x02 Added | 0x04 Deleted | 0x08 Updated` (omits `0x01` initial replay).
const DATA_SINK_FLAGS_LIVE: u32 = 0x0E;

/// Bounded exponential backoff schedule for WNF platform-ready reconnect attempts.
const RECONNECT_BACKOFF_MS: [u64; 5] = [300, 600, 1200, 2400, 4800];

/// Retention TTL for `self_removed_ids` loopback filtering.
const SELF_REMOVED_TTL: Duration = Duration::from_secs(15);
const SELF_REMOVED_MAX_ENTRIES: usize = 512;

/// Grace window given to in-flight COM LRPC `DataSink` callbacks when `RawEvent::WalActivity`
/// arrives while in `WpnSourceMode::DataSink`. Normal LRPC latency is 7–30 ms, so 180 ms
/// eliminates burst-toast races while keeping Win11 26200 silent-zombie detection under ~400 ms.
const WAL_WATCHDOG_DATASINK_GRACE: Duration = Duration::from_millis(180);

const MODE_DATASINK: u8 = 0;
const MODE_DIRECTORY_FALLBACK: u8 = 1;

#[allow(non_snake_case, dead_code)]
mod wpn_com_iface {
    use std::ffi::c_void;
    use windows::core::HRESULT;

    /// Undocumented `INotificationController` (`{2537D644-8C2F-4449-B8B6-10928822630C}`) matching
    /// `NotificationControllerPS.dll` vtable layout (3 `IUnknown` + 6 slots through `UnregisterSink`).
    #[windows::core::interface("2537d644-8c2f-4449-b8b6-10928822630c")]
    pub unsafe trait INotificationController: windows::core::IUnknown {
        fn SaveNotificationDraft(&self) -> HRESULT;
        fn RegisterDataSink(&self, sink: *mut c_void, cookie: *mut u32, flags: u32) -> HRESULT;
        fn RegisterToastSink(&self) -> HRESULT;
        fn RegisterToastFilterSink(&self) -> HRESULT;
        fn RegisterBadgeSink(&self) -> HRESULT;
        fn UnregisterSink(&self, cookie: u32) -> HRESULT;
    }

    /// Undocumented `INotificationControllerDataSink` (`{13C6456C-C8EB-4F83-91B8-9D425F546210}`).
    #[windows::core::interface("13c6456c-c8eb-4f83-91b8-9d425f546210")]
    pub unsafe trait INotificationControllerDataSink: windows::core::IUnknown {
        fn NotificationsAdded(&self, cookie: u32, items: *const c_void, count: u32) -> HRESULT;
        fn NotificationsUpdated(&self, cookie: u32, items: *const c_void, count: u32) -> HRESULT;
        fn NotificationsDeleted(&self, cookie: u32, items: *const c_void, count: u32) -> HRESULT;
    }

    #[inline]
    pub unsafe fn call_register_data_sink(
        ctrl: &INotificationController,
        sink: *mut c_void,
        cookie: *mut u32,
        flags: u32,
    ) -> HRESULT {
        unsafe { ctrl.RegisterDataSink(sink, cookie, flags) }
    }

    #[inline]
    pub unsafe fn call_unregister_sink(ctrl: &INotificationController, cookie: u32) -> HRESULT {
        unsafe { ctrl.UnregisterSink(cookie) }
    }

    #[cfg(test)]
    #[inline]
    pub unsafe fn call_notifications_added(
        sink: &INotificationControllerDataSink,
        cookie: u32,
        items: *const c_void,
        count: u32,
    ) -> HRESULT {
        unsafe { sink.NotificationsAdded(cookie, items, count) }
    }

    #[cfg(test)]
    #[inline]
    pub unsafe fn call_notifications_updated(
        sink: &INotificationControllerDataSink,
        cookie: u32,
        items: *const c_void,
        count: u32,
    ) -> HRESULT {
        unsafe { sink.NotificationsUpdated(cookie, items, count) }
    }

    #[cfg(test)]
    #[inline]
    pub unsafe fn call_notifications_deleted(
        sink: &INotificationControllerDataSink,
        cookie: u32,
        items: *const c_void,
        count: u32,
    ) -> HRESULT {
        unsafe { sink.NotificationsDeleted(cookie, items, count) }
    }
}

use wpn_com_iface::{
    INotificationController, INotificationControllerDataSink, INotificationControllerDataSink_Impl,
    call_register_data_sink, call_unregister_sink,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RawEvent {
    Added(Option<u32>),
    Updated(Option<u32>),
    Deleted(Option<u32>),
    WalActivity,
    ReconnectCatchUp,
    Shutdown,
}

enum CtrlCmd {
    Reconnect,
    Stop(mpsc::SyncSender<()>),
}

/// Safely attempts to parse the `+0` `LPCWSTR` numeric notification ID from a single
/// `NOC_REFINED_NOTIFICATION` entry strictly when `count == 1`. Never reads beyond offset `+0`.
unsafe fn parse_hint_id(items: *const c_void, count: u32) -> Option<u32> {
    if count != 1 || items.is_null() {
        return None;
    }
    let wstr = unsafe { *(items as *const *const u16) };
    if (wstr as usize) < 0x10000 {
        return None;
    }
    let mut val = 0u32;
    let mut digits = 0usize;
    for i in 0..16 {
        let ch = unsafe { *wstr.add(i) };
        if ch == 0 {
            break;
        }
        if (b'0' as u16..=b'9' as u16).contains(&ch) {
            val = val.checked_mul(10)?.checked_add((ch - b'0' as u16) as u32)?;
            digits += 1;
        } else {
            return None;
        }
    }
    (digits > 0).then_some(val)
}

#[implement(INotificationControllerDataSink)]
struct DataSinkCallback {
    tx: Mutex<mpsc::Sender<RawEvent>>,
}

impl INotificationControllerDataSink_Impl for DataSinkCallback_Impl {
    unsafe fn NotificationsAdded(
        &self,
        _cookie: u32,
        items: *const c_void,
        count: u32,
    ) -> HRESULT {
        if count > 0 {
            let hint = unsafe { parse_hint_id(items, count) };
            if let Ok(tx) = self.tx.lock() {
                let _ = tx.send(RawEvent::Added(hint));
            }
        }
        S_OK
    }

    unsafe fn NotificationsUpdated(
        &self,
        _cookie: u32,
        items: *const c_void,
        count: u32,
    ) -> HRESULT {
        if count > 0 {
            let hint = unsafe { parse_hint_id(items, count) };
            if let Ok(tx) = self.tx.lock() {
                let _ = tx.send(RawEvent::Updated(hint));
            }
        }
        S_OK
    }

    unsafe fn NotificationsDeleted(
        &self,
        _cookie: u32,
        items: *const c_void,
        count: u32,
    ) -> HRESULT {
        if count > 0 {
            // Batch clear (`count > 1`) explicitly yields `None` so downstream reconciles via diff.
            let hint = if count == 1 {
                unsafe { parse_hint_id(items, count) }
            } else {
                None
            };
            if let Ok(tx) = self.tx.lock() {
                let _ = tx.send(RawEvent::Deleted(hint));
            }
        }
        S_OK
    }
}

/// Bounded TTL tracker filtering out `Deleted(Some(id))` callbacks caused by our own
/// `UserNotificationListener::RemoveNotification(id)` call (Design D5).
#[derive(Debug)]
pub(crate) struct SelfRemovedTracker {
    ids: HashSet<u32>,
    order: VecDeque<(u32, Instant)>,
    ttl: Duration,
    max_entries: usize,
}

impl SelfRemovedTracker {
    pub(crate) fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ids: HashSet::new(),
            order: VecDeque::new(),
            ttl,
            max_entries: max_entries.max(1),
        }
    }

    fn prune(&mut self, now: Instant) {
        while let Some(&(id, ts)) = self.order.front() {
            if now.saturating_duration_since(ts) >= self.ttl || self.order.len() > self.max_entries
            {
                self.order.pop_front();
                // Only remove from `ids` if no newer entry for the same `id` remains.
                if !self.order.iter().any(|&(other_id, _)| other_id == id) {
                    self.ids.remove(&id);
                }
            } else {
                break;
            }
        }
    }

    /// Marks `id` as about to be removed by us BEFORE invoking `RemoveNotification(id)`.
    pub(crate) fn mark_pending_at(&mut self, id: u32, now: Instant) {
        self.prune(now);
        self.ids.insert(id);
        self.order.push_back((id, now));
        self.prune(now);
    }

    /// Rolls back `id` when `RemoveNotification(id)` fails so real user deletions still pass.
    pub(crate) fn unmark(&mut self, id: u32) {
        self.ids.remove(&id);
        self.order.retain(|&(queued_id, _)| queued_id != id);
    }

    /// Returns `true` and consumes the marker if `id` matches a recent self-removal loopback.
    pub(crate) fn consume_if_self_removed_at(&mut self, id: u32, now: Instant) -> bool {
        self.prune(now);
        if self.ids.remove(&id) {
            self.order.retain(|&(queued_id, _)| queued_id != id);
            true
        } else {
            false
        }
    }
}

unsafe fn connect_controller(
    sink: &INotificationControllerDataSink,
) -> Result<(INotificationController, u32), HRESULT> {
    let ctrl: INotificationController =
        unsafe { CoCreateInstance(&CLSID_MAIN_CONTROLLER, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| e.code())?;
    let mut cookie = 0u32;
    let hr = unsafe { call_register_data_sink(&ctrl, sink.as_raw(), &mut cookie, DATA_SINK_FLAGS_LIVE) };
    if hr.is_err() {
        return Err(hr);
    }
    Ok((ctrl, cookie))
}

unsafe fn disconnect_controller(ctrl: &mut Option<INotificationController>, cookie: &mut u32) {
    let saved_cookie = std::mem::replace(cookie, 0);
    if let Some(c) = ctrl.take() {
        if saved_cookie != 0 && !is_process_shutting_down() {
            let _ = unsafe { call_unregister_sink(&c, saved_cookie) };
        }
        if !is_process_shutting_down() {
            drop(c);
        } else {
            std::mem::forget(c);
        }
    }
}

fn read_hkcu_aumid_string(aumid: &str, value_name: &str) -> Option<String> {
    let clean = aumid.trim();
    if clean.is_empty() {
        return None;
    }
    let subkey = format!(r"Software\Classes\AppUserModelId\{clean}");
    CURRENT_USER
        .open(&subkey)
        .ok()?
        .get_string(value_name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn resolve_app_display_name(row: &ToastRow) -> String {
    if let Some(name) = row
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    if let Some(reg_name) = read_hkcu_aumid_string(&row.aumid, "DisplayName") {
        return reg_name;
    }
    friendly_app_name_from_primary_id(&row.aumid)
}

pub(crate) fn resolve_toast_row(row: &ToastRow) -> WpnNotification {
    let app_name = resolve_app_display_name(row);
    let parsed = parse_toast_xml(&row.payload);
    let title = if parsed.title.is_empty() {
        app_name.clone()
    } else {
        parsed.title
    };
    let owner_hint = row.parent_id.as_deref().or(Some(row.aumid.as_str()));
    let app_logo = parsed
        .app_logo
        .as_deref()
        .and_then(|u| resolve_toast_icon_uri(u, owner_hint));
    let icon_uri = read_hkcu_aumid_string(&row.aumid, "IconUri")
        .or_else(|| row.handler_icon_uri.clone())
        .and_then(|u| resolve_toast_icon_uri(&u, owner_hint).or(Some(u)));
    let launch = if !parsed.launch.is_empty() {
        parsed.launch
    } else {
        row.handler_launch_args.clone().unwrap_or_default()
    };
    let group = if !row.group.is_empty() {
        row.group.clone()
    } else {
        parsed.header_group
    };

    WpnNotification {
        id: row.id,
        aumid: row.aumid.clone(),
        parent_id: row.parent_id.clone(),
        app_name,
        title,
        body: parsed.body,
        attribution: parsed.attribution,
        launch,
        activation_type: parsed.activation_type,
        scenario: parsed.scenario,
        tag: row.tag.clone(),
        group,
        arrival_time: row.arrival_time,
        arrival_unix_secs: filetime_to_unix_secs(row.arrival_time),
        app_logo,
        icon_uri,
        tray_balloon: None,
    }
}

fn try_remove_native_notification(id: u32, self_removed: &mut SelfRemovedTracker) {
    self_removed.mark_pending_at(id, Instant::now());
    let res = UserNotificationListener::Current().and_then(|l| l.RemoveNotification(id));
    if let Err(err) = res {
        self_removed.unmark(id);
        shell_win32::log_warn(format!(
            "wpn::datasink RemoveNotification({id}) failed (display unaffected): {err}"
        ));
    }
}

fn dispatch_rows_with(
    rows: Vec<ToastRow>,
    last_id: &mut u32,
    seen: &mut HashSet<u32>,
    remove_native_after_read: bool,
    self_removed: &mut SelfRemovedTracker,
    remove_native: &mut impl FnMut(u32, &mut SelfRemovedTracker),
    on_event: &mut impl FnMut(WpnEvent),
) -> usize {
    if seen.len() > 512 {
        seen.clear();
    }
    let mut emitted = 0usize;
    for row in rows {
        if row.id > *last_id {
            *last_id = row.id;
        }
        if seen.insert(row.id) {
            let notif = resolve_toast_row(&row);
            if remove_native_after_read {
                remove_native(row.id, self_removed);
            }
            on_event(WpnEvent::Added(notif));
            emitted += 1;
        }
    }
    emitted
}

struct DispatchRunner<'a, FSince, FSinceRetry, FById, FRemove, FEvent> {
    mode: &'a AtomicU8,
    last_id: u32,
    seen: HashSet<u32>,
    remove_native_after_read: bool,
    self_removed: SelfRemovedTracker,
    wal_grace: Duration,
    toasts_since: FSince,
    toasts_since_retry: FSinceRetry,
    toast_by_id: FById,
    remove_native: FRemove,
    on_event: FEvent,
}

impl<FSince, FSinceRetry, FById, FRemove, FEvent>
    DispatchRunner<'_, FSince, FSinceRetry, FById, FRemove, FEvent>
where
    FSince: FnMut(u32, usize) -> Vec<ToastRow>,
    FSinceRetry: FnMut(u32, usize) -> Vec<ToastRow>,
    FById: FnMut(u32) -> Option<ToastRow>,
    FRemove: FnMut(u32, &mut SelfRemovedTracker),
    FEvent: FnMut(WpnEvent),
{
    fn dispatch_rows(&mut self, rows: Vec<ToastRow>) -> usize {
        dispatch_rows_with(
            rows,
            &mut self.last_id,
            &mut self.seen,
            self.remove_native_after_read,
            &mut self.self_removed,
            &mut self.remove_native,
            &mut self.on_event,
        )
    }

    fn handle_added(&mut self, hint: Option<u32>) {
        let mut rows = (self.toasts_since_retry)(self.last_id, 32);
        if rows.is_empty()
            && let Some(hid) = hint
            && !self.seen.contains(&hid)
            && let Some(row) = (self.toast_by_id)(hid)
        {
            rows.push(row);
        }
        self.dispatch_rows(rows);
    }

    fn handle_updated(&mut self, hint: Option<u32>) {
        if let Some(hid) = hint
            && self.seen.contains(&hid)
            && let Some(row) = (self.toast_by_id)(hid)
        {
            let notif = resolve_toast_row(&row);
            if self.remove_native_after_read {
                (self.remove_native)(row.id, &mut self.self_removed);
            }
            (self.on_event)(WpnEvent::Updated(notif));
        }
        let rows = (self.toasts_since)(self.last_id, 16);
        self.dispatch_rows(rows);
    }

    fn handle_deleted(&mut self, id_opt: Option<u32>) {
        match id_opt {
            Some(id) => {
                if !self.self_removed.consume_if_self_removed_at(id, Instant::now()) {
                    (self.on_event)(WpnEvent::Deleted(Some(id)));
                }
            }
            None => (self.on_event)(WpnEvent::Deleted(None)),
        }
    }

    fn handle_reconnect_catch_up(&mut self) {
        let rows = (self.toasts_since)(self.last_id, 32);
        self.dispatch_rows(rows);
    }

    /// Handles `RawEvent::WalActivity`. Returns `false` if `RawEvent::Shutdown` or channel
    /// disconnect was observed during the grace window.
    fn handle_wal_activity(&mut self, raw_rx: &mpsc::Receiver<RawEvent>) -> bool {
        if load_mode(self.mode) != WpnSourceMode::DataSink {
            let rows = (self.toasts_since)(self.last_id, 32);
            if !rows.is_empty() {
                self.dispatch_rows(rows);
            }
            return true;
        }

        // Fast path: ignore benign WAL writes (e.g. our own `RemoveNotification` or SQLite
        // checkpoints) when no unconsumed toast rows exist yet, avoiding unnecessary waits or
        // accidental collisions with brand-new toasts arriving near the end of a grace window.
        let initial_rows = (self.toasts_since)(self.last_id, 32);
        if initial_rows.is_empty() {
            return true;
        }
        let initial_ids: HashSet<u32> = initial_rows.iter().map(|r| r.id).collect();

        // Give in-flight COM LRPC DataSink callbacks (typically 7–30 ms) a bounded grace window
        // so burst toasts coinciding with the 200 ms WAL watcher debounce never falsely downgrade
        // a healthy DataSink into `DirectoryFallback`.
        let deadline = Instant::now() + self.wal_grace;
        let mut saw_datasink_delivery = false;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match raw_rx.recv_timeout(remaining) {
                Ok(RawEvent::Shutdown) => return false,
                Ok(RawEvent::Added(hint)) => {
                    saw_datasink_delivery = true;
                    self.handle_added(hint);
                    break;
                }
                Ok(RawEvent::Updated(hint)) => {
                    saw_datasink_delivery = true;
                    self.handle_updated(hint);
                    break;
                }
                Ok(RawEvent::Deleted(id_opt)) => {
                    self.handle_deleted(id_opt);
                }
                Ok(RawEvent::ReconnectCatchUp) => {
                    self.handle_reconnect_catch_up();
                }
                Ok(RawEvent::WalActivity) => {
                    // Coalesce burst WAL signals within the active grace window.
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            }
        }

        if saw_datasink_delivery {
            return true;
        }

        let rows = (self.toasts_since)(self.last_id, 32);
        if rows.iter().any(|r| initial_ids.contains(&r.id)) {
            if load_mode(self.mode) == WpnSourceMode::DataSink {
                store_mode(self.mode, WpnSourceMode::DirectoryFallback);
                shell_win32::log_warn(format!(
                    "wpn::datasink WAL watchdog caught {} missed toast(s) after {}ms DataSink grace window (Win11 26200 shared-svchost zombie); switching to DirectoryFallback",
                    rows.len(),
                    self.wal_grace.as_millis()
                ));
            }
            self.dispatch_rows(rows);
        }
        true
    }

    fn run(mut self, raw_rx: &mpsc::Receiver<RawEvent>) {
        while let Ok(raw) = raw_rx.recv() {
            match raw {
                RawEvent::Shutdown => break,
                RawEvent::Added(hint) => self.handle_added(hint),
                RawEvent::Updated(hint) => self.handle_updated(hint),
                RawEvent::Deleted(id_opt) => self.handle_deleted(id_opt),
                RawEvent::WalActivity => {
                    if !self.handle_wal_activity(raw_rx) {
                        break;
                    }
                }
                RawEvent::ReconnectCatchUp => self.handle_reconnect_catch_up(),
            }
        }
    }
}

fn store_mode(mode: &AtomicU8, next: WpnSourceMode) {
    let val = match next {
        WpnSourceMode::DataSink => MODE_DATASINK,
        WpnSourceMode::DirectoryFallback => MODE_DIRECTORY_FALLBACK,
    };
    mode.store(val, Ordering::Release);
}

fn load_mode(mode: &AtomicU8) -> WpnSourceMode {
    match mode.load(Ordering::Acquire) {
        MODE_DATASINK => WpnSourceMode::DataSink,
        _ => WpnSourceMode::DirectoryFallback,
    }
}

/// Active WPN DataSink + WNF + WAL watchdog runtime guard.
///
/// Dropping this handle cleanly unsubscribes WNF (`RtlUnsubscribeWnfNotificationWaitForCompletion`),
/// calls `UnregisterSink`, releases COM objects on the dedicated MTA thread, and stops the
/// directory watcher and dispatch thread.
pub struct DataSinkGuard {
    mode: Arc<AtomicU8>,
    ctrl_tx: Option<mpsc::Sender<CtrlCmd>>,
    raw_tx: Option<mpsc::Sender<RawEvent>>,
    watcher: Option<WpnDirWatcher>,
    com_join: Option<JoinHandle<()>>,
    dispatch_join: Option<JoinHandle<()>>,
}

impl DataSinkGuard {
    /// Starts the WPN event pipeline:
    /// 1. Captures baseline `wpndb::max_toast_id()` prior to registration.
    /// 2. Spawns the dedicated MTA COM thread (`CoInitializeEx(COINIT_MULTITHREADED)`), connects
    ///    `CLSID_MainController` / `RegisterDataSink(0x0E)`, and subscribes to
    ///    `WNF_WPN_USER_PLATFORM_READY`.
    /// 3. Spawns the lightweight overlapped `WpnDirWatcher` (`ReadDirectoryChangesW` + 200 ms
    ///    debounce) as both COM-failure fallback and Win11 26200 WAL silent-zombie watchdog.
    #[allow(clippy::too_many_lines)]
    pub fn start(
        remove_native_after_read: bool,
        on_event: impl Fn(WpnEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let baseline_id = wpndb::max_toast_id();
        let mode = Arc::new(AtomicU8::new(MODE_DIRECTORY_FALLBACK));

        let (raw_tx, raw_rx) = mpsc::channel::<RawEvent>();
        let (ctrl_tx, ctrl_rx) = mpsc::channel::<CtrlCmd>();
        let (init_tx, init_rx) = mpsc::sync_channel::<WpnSourceMode>(1);

        let raw_tx_com = raw_tx.clone();
        let ctrl_tx_wnf = ctrl_tx.clone();
        let mode_com = Arc::clone(&mode);

        let com_join = thread::Builder::new()
            .name("wpn-datasink-mta".into())
            .spawn(move || unsafe {
                let co_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let need_uninit = co_hr.is_ok() && co_hr != RPC_E_CHANGED_MODE;

                let sink: INotificationControllerDataSink = DataSinkCallback {
                    tx: Mutex::new(raw_tx_com.clone()),
                }
                .into();

                let (mut ctrl, mut cookie) = match connect_controller(&sink) {
                    Ok((c, ck)) => {
                        store_mode(&mode_com, WpnSourceMode::DataSink);
                        shell_win32::log_info(format!(
                            "wpn::datasink RegisterDataSink succeeded (cookie={ck})"
                        ));
                        let _ = init_tx.send(WpnSourceMode::DataSink);
                        (Some(c), ck)
                    }
                    Err(hr) => {
                        store_mode(&mode_com, WpnSourceMode::DirectoryFallback);
                        shell_win32::log_warn(format!(
                            "wpn::datasink COM RegisterDataSink failed (hr=0x{:08x}); falling back to ReadDirectoryChangesW + 200ms debounce",
                            hr.0 as u32
                        ));
                        let _ = init_tx.send(WpnSourceMode::DirectoryFallback);
                        (None, 0)
                    }
                };

                let wnf_sub = match WnfSubscription::subscribe_platform_ready(move || {
                    let _ = ctrl_tx_wnf.send(CtrlCmd::Reconnect);
                }) {
                    Ok(sub) => Some(sub),
                    Err(status) => {
                        shell_win32::log_warn(format!(
                            "wpn::datasink WNF_WPN_USER_PLATFORM_READY subscription failed (status=0x{:08x})",
                            status as u32
                        ));
                        None
                    }
                };

                let mut pending_stop: Option<mpsc::SyncSender<()>> = None;
                while let Ok(cmd) = ctrl_rx.recv() {
                    match cmd {
                        CtrlCmd::Reconnect => {
                            // Coalesce burst platform-ready signals.
                            let mut stop_during_drain = None;
                            while let Ok(next_cmd) = ctrl_rx.try_recv() {
                                if let CtrlCmd::Stop(ack) = next_cmd {
                                    stop_during_drain = Some(ack);
                                    break;
                                }
                            }
                            if let Some(ack) = stop_during_drain {
                                pending_stop = Some(ack);
                                break;
                            }

                            disconnect_controller(&mut ctrl, &mut cookie);
                            let mut reconnected = false;
                            for (attempt, &delay_ms) in RECONNECT_BACKOFF_MS.iter().enumerate() {
                                match ctrl_rx.recv_timeout(Duration::from_millis(delay_ms)) {
                                    Ok(CtrlCmd::Stop(ack)) => {
                                        pending_stop = Some(ack);
                                        break;
                                    }
                                    Ok(CtrlCmd::Reconnect) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                                }
                                match connect_controller(&sink) {
                                    Ok((new_ctrl, new_cookie)) => {
                                        ctrl = Some(new_ctrl);
                                        cookie = new_cookie;
                                        store_mode(&mode_com, WpnSourceMode::DataSink);
                                        shell_win32::log_info(format!(
                                            "wpn::datasink WNF reconnect succeeded on attempt {} (cookie={new_cookie})",
                                            attempt + 1
                                        ));
                                        let _ = raw_tx_com.send(RawEvent::ReconnectCatchUp);
                                        reconnected = true;
                                        break;
                                    }
                                    Err(hr) => {
                                        shell_win32::log_warn(format!(
                                            "wpn::datasink WNF reconnect attempt {}/{} failed (hr=0x{:08x})",
                                            attempt + 1,
                                            RECONNECT_BACKOFF_MS.len(),
                                            hr.0 as u32
                                        ));
                                    }
                                }
                            }
                            if pending_stop.is_some() {
                                break;
                            }
                            if !reconnected {
                                store_mode(&mode_com, WpnSourceMode::DirectoryFallback);
                                shell_win32::log_warn(
                                    "wpn::datasink WNF reconnect exhausted retries; staying in DirectoryFallback mode",
                                );
                            }
                        }
                        CtrlCmd::Stop(ack) => {
                            pending_stop = Some(ack);
                            break;
                        }
                    }
                }

                // Strict Design D2 teardown order:
                // 1. Unsubscribe WNF (waits for in-flight WNF callbacks),
                // 2. UnregisterSink + release controller,
                // 3. Release sink,
                // 4. CoUninitialize.
                drop(wnf_sub);
                disconnect_controller(&mut ctrl, &mut cookie);
                if !is_process_shutting_down() {
                    drop(sink);
                    if need_uninit {
                        CoUninitialize();
                    }
                } else {
                    std::mem::forget(sink);
                }

                if let Some(ack) = pending_stop {
                    let _ = ack.send(());
                }
            })
            .map_err(|e| format!("spawn wpn-datasink-mta thread failed: {e}"))?;

        let _initial_mode = init_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "wpn-datasink-mta thread failed to initialize".to_string())?;

        // Always start the lightweight overlapped WAL/directory watcher (fallback + 26200 watchdog).
        let raw_tx_wal = raw_tx.clone();
        let watcher = match WpnDirWatcher::start_default(DEFAULT_WATCHER_DEBOUNCE, move || {
            let _ = raw_tx_wal.send(RawEvent::WalActivity);
        }) {
            Ok(w) => Some(w),
            Err(err) => {
                shell_win32::log_warn(format!(
                    "wpn::datasink directory/WAL watcher could not start: {err}"
                ));
                None
            }
        };

        let mode_dispatch = Arc::clone(&mode);
        let dispatch_join = thread::Builder::new()
            .name("wpn-event-dispatch".into())
            .spawn(move || {
                let _com = MtaComGuard::enter();
                unsafe {
                    let _ = RoInitialize(RO_INIT_MULTITHREADED);
                }

                let runner = DispatchRunner {
                    mode: &mode_dispatch,
                    last_id: baseline_id,
                    seen: HashSet::new(),
                    remove_native_after_read,
                    self_removed: SelfRemovedTracker::new(
                        SELF_REMOVED_TTL,
                        SELF_REMOVED_MAX_ENTRIES,
                    ),
                    wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
                    toasts_since: wpndb::toasts_since,
                    toasts_since_retry: wpndb::toasts_since_with_retry,
                    toast_by_id: wpndb::toast_by_id,
                    remove_native: try_remove_native_notification,
                    on_event,
                };
                runner.run(&raw_rx);
            })
            .map_err(|e| format!("spawn wpn-event-dispatch thread failed: {e}"))?;

        Ok(Self {
            mode,
            ctrl_tx: Some(ctrl_tx),
            raw_tx: Some(raw_tx),
            watcher,
            com_join: Some(com_join),
            dispatch_join: Some(dispatch_join),
        })
    }

    /// Returns the currently active delivery mode (`DataSink` or `DirectoryFallback`).
    #[inline]
    pub fn mode(&self) -> WpnSourceMode {
        load_mode(&self.mode)
    }

    /// Gracefully stops the WNF subscription, COM DataSink, WAL watcher, and dispatch thread.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if let Some(w) = self.watcher.take() {
            w.stop();
        }
        if let Some(tx) = self.ctrl_tx.take() {
            let (ack_tx, ack_rx) = mpsc::sync_channel(1);
            if tx.send(CtrlCmd::Stop(ack_tx)).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_millis(1200));
            }
        }
        if let Some(tx) = self.raw_tx.take() {
            let _ = tx.send(RawEvent::Shutdown);
        }
        if let Some(h) = self.com_join.take() {
            let _ = h.join();
        }
        if let Some(h) = self.dispatch_join.take() {
            let _ = h.join();
        }
    }
}

impl Drop for DataSinkGuard {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use std::mem::size_of;

    use super::wpn_com_iface::{
        INotificationControllerDataSink_Vtbl, INotificationController_Vtbl,
    };
    use super::*;

    #[test]
    fn com_interface_iids_and_vtable_slot_counts_match_win11_26200() {
        assert_eq!(
            INotificationController::IID,
            GUID::from_u128(0x2537_D644_8C2F_4449_B8B6_1092_8822_630C)
        );
        assert_eq!(
            INotificationControllerDataSink::IID,
            GUID::from_u128(0x13C6_456C_C8EB_4F83_91B8_9D42_5F54_6210)
        );
        // 3 IUnknown + 6 business slots = 9 pointers through UnregisterSink.
        assert_eq!(
            size_of::<INotificationController_Vtbl>(),
            9 * size_of::<usize>()
        );
        // 3 IUnknown + 3 callback slots = 6 pointers.
        assert_eq!(
            size_of::<INotificationControllerDataSink_Vtbl>(),
            6 * size_of::<usize>()
        );
    }

    #[test]
    fn data_sink_callback_emits_hint_for_single_and_none_for_batch_delete() {
        let (tx, rx) = mpsc::channel();
        let sink: INotificationControllerDataSink = DataSinkCallback {
            tx: Mutex::new(tx),
        }
        .into();

        let id_w: Vec<u16> = "564\0".encode_utf16().collect();
        let entry_ptr: *const u16 = id_w.as_ptr();
        let items_ptr = (&entry_ptr as *const *const u16).cast::<c_void>();

        unsafe {
            assert_eq!(
                wpn_com_iface::call_notifications_added(&sink, 1, items_ptr, 1),
                S_OK
            );
            assert_eq!(
                wpn_com_iface::call_notifications_updated(&sink, 1, items_ptr, 1),
                S_OK
            );
            assert_eq!(
                wpn_com_iface::call_notifications_deleted(&sink, 1, items_ptr, 1),
                S_OK
            );
            // Batch clear (count > 1) MUST emit Deleted(None) without reading items.
            assert_eq!(
                wpn_com_iface::call_notifications_deleted(&sink, 1, std::ptr::null(), 3),
                S_OK
            );
        }

        assert_eq!(rx.try_recv().unwrap(), RawEvent::Added(Some(564)));
        assert_eq!(rx.try_recv().unwrap(), RawEvent::Updated(Some(564)));
        assert_eq!(rx.try_recv().unwrap(), RawEvent::Deleted(Some(564)));
        assert_eq!(rx.try_recv().unwrap(), RawEvent::Deleted(None));
    }

    #[test]
    fn self_removed_tracker_filters_loopback_expires_and_rolls_back_on_error() {
        let mut tracker = SelfRemovedTracker::new(Duration::from_secs(10), 4);
        let t0 = Instant::now();

        tracker.mark_pending_at(100, t0);
        assert!(tracker.consume_if_self_removed_at(100, t0 + Duration::from_secs(1)));
        // Second deletion of the same id is NOT swallowed once consumed.
        assert!(!tracker.consume_if_self_removed_at(100, t0 + Duration::from_secs(2)));
        // Unrelated deletion passes through.
        assert!(!tracker.consume_if_self_removed_at(200, t0 + Duration::from_secs(2)));

        // Unmark on RemoveNotification failure allows real deletions through.
        tracker.mark_pending_at(300, t0);
        tracker.unmark(300);
        assert!(!tracker.consume_if_self_removed_at(300, t0 + Duration::from_secs(1)));

        // Expired entries are pruned cleanly.
        tracker.mark_pending_at(400, t0);
        assert!(!tracker.consume_if_self_removed_at(400, t0 + Duration::from_secs(11)));
    }

    fn make_test_toast_row(id: u32, title: &str, body: &str) -> ToastRow {
        ToastRow {
            id,
            handler_id: 1,
            aumid: "com.test.wpn".into(),
            parent_id: None,
            payload: format!(
                "<toast><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{body}</text></binding></visual></toast>"
            ),
            tag: format!("tag-{id}"),
            group: String::new(),
            arrival_time: 0,
            display_name: Some("TestApp".into()),
            handler_icon_uri: None,
            handler_launch_args: None,
        }
    }

    #[test]
    fn wal_watchdog_grace_window_preserves_datasink_when_added_arrives_within_30ms() {
        let mode = Arc::new(AtomicU8::new(MODE_DATASINK));
        let (raw_tx, raw_rx) = mpsc::channel();
        let db_rows = Arc::new(Mutex::new(vec![make_test_toast_row(101, "live-2", "Burst body")]));
        let emitted = Arc::new(Mutex::new(Vec::<WpnEvent>::new()));

        let mode_worker = Arc::clone(&mode);
        let db_since = Arc::clone(&db_rows);
        let db_retry = Arc::clone(&db_rows);
        let db_by_id = Arc::clone(&db_rows);
        let emitted_worker = Arc::clone(&emitted);

        let started = Instant::now();
        let worker = thread::spawn(move || {
            let runner = DispatchRunner {
                mode: &mode_worker,
                last_id: 100,
                seen: HashSet::new(),
                remove_native_after_read: false,
                self_removed: SelfRemovedTracker::new(SELF_REMOVED_TTL, SELF_REMOVED_MAX_ENTRIES),
                wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
                toasts_since: move |since: u32, _: usize| {
                    db_since
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.id > since)
                        .cloned()
                        .collect()
                },
                toasts_since_retry: move |since: u32, _: usize| {
                    db_retry
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.id > since)
                        .cloned()
                        .collect()
                },
                toast_by_id: move |id: u32| {
                    db_by_id
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|r| r.id == id)
                        .cloned()
                },
                remove_native: |_: u32, _: &mut SelfRemovedTracker| {},
                on_event: move |ev: WpnEvent| {
                    emitted_worker.lock().unwrap().push(ev);
                },
            };
            runner.run(&raw_rx);
        });

        // WAL debounce expires right before DataSink's in-flight LRPC Added arrives 30 ms later.
        raw_tx.send(RawEvent::WalActivity).unwrap();
        thread::sleep(Duration::from_millis(30));
        raw_tx.send(RawEvent::Added(Some(101))).unwrap();
        raw_tx.send(RawEvent::Shutdown).unwrap();
        worker.join().unwrap();

        let elapsed = started.elapsed();
        assert_eq!(
            load_mode(&mode),
            WpnSourceMode::DataSink,
            "in-flight DataSink Added within grace window must NOT downgrade to DirectoryFallback"
        );
        assert!(
            elapsed < Duration::from_millis(160),
            "receiving Added should exit the 180ms grace window immediately (elapsed={elapsed:?})"
        );
        let events = emitted.lock().unwrap();
        assert_eq!(events.len(), 1);
        match &events[0] {
            WpnEvent::Added(n) => {
                assert_eq!(n.id, 101);
                assert_eq!(n.title, "live-2");
                assert_eq!(n.body, "Burst body");
            }
            other => panic!("expected WpnEvent::Added(101), got {other:?}"),
        }
    }

    #[test]
    fn wal_watchdog_switches_to_directory_fallback_after_silent_grace_timeout() {
        let mode = Arc::new(AtomicU8::new(MODE_DATASINK));
        let (raw_tx, raw_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::sync_channel::<WpnEvent>(4);
        let db_rows = Arc::new(Mutex::new(vec![make_test_toast_row(102, "zombie", "Missed by DataSink")]));

        let mode_worker = Arc::clone(&mode);
        let db_since = Arc::clone(&db_rows);
        let db_retry = Arc::clone(&db_rows);
        let db_by_id = Arc::clone(&db_rows);

        let started = Instant::now();
        let worker = thread::spawn(move || {
            let mut self_removed =
                SelfRemovedTracker::new(SELF_REMOVED_TTL, SELF_REMOVED_MAX_ENTRIES);
            // Simulate a pending self-removed loopback Deleted for prior notification 100.
            self_removed.mark_pending_at(100, Instant::now());
            let runner = DispatchRunner {
                mode: &mode_worker,
                last_id: 100,
                seen: HashSet::new(),
                remove_native_after_read: false,
                self_removed,
                wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
                toasts_since: move |since: u32, _: usize| {
                    db_since
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.id > since)
                        .cloned()
                        .collect()
                },
                toasts_since_retry: move |since: u32, _: usize| {
                    db_retry
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.id > since)
                        .cloned()
                        .collect()
                },
                toast_by_id: move |id: u32| {
                    db_by_id
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|r| r.id == id)
                        .cloned()
                },
                remove_native: |_: u32, _: &mut SelfRemovedTracker| {},
                on_event: move |ev: WpnEvent| {
                    let _ = ev_tx.send(ev);
                },
            };
            runner.run(&raw_rx);
        });

        // WAL fires and only a loopback Deleted(100) arrives; DataSink never delivers Added(102).
        raw_tx.send(RawEvent::WalActivity).unwrap();
        thread::sleep(Duration::from_millis(20));
        raw_tx.send(RawEvent::Deleted(Some(100))).unwrap();

        let caught = ev_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("watchdog must catch missed toast after 180ms grace window");
        let elapsed = started.elapsed();

        assert!(
            elapsed >= Duration::from_millis(150),
            "watchdog must wait the grace window before downgrading (elapsed={elapsed:?})"
        );
        assert_eq!(
            load_mode(&mode),
            WpnSourceMode::DirectoryFallback,
            "silent DataSink past grace timeout must switch to DirectoryFallback"
        );
        match caught {
            WpnEvent::Added(n) => {
                assert_eq!(n.id, 102);
                assert_eq!(n.title, "zombie");
            }
            other => panic!("expected WpnEvent::Added(102), got {other:?}"),
        }

        raw_tx.send(RawEvent::Shutdown).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn wal_watchdog_ignores_benign_wal_activity_without_waiting_or_downgrading() {
        let mode = Arc::new(AtomicU8::new(MODE_DATASINK));
        let (raw_tx, raw_rx) = mpsc::channel();
        let emitted = Arc::new(Mutex::new(Vec::<WpnEvent>::new()));

        let mode_worker = Arc::clone(&mode);
        let emitted_worker = Arc::clone(&emitted);

        let started = Instant::now();
        let worker = thread::spawn(move || {
            let runner = DispatchRunner {
                mode: &mode_worker,
                last_id: 100,
                seen: HashSet::new(),
                remove_native_after_read: false,
                self_removed: SelfRemovedTracker::new(SELF_REMOVED_TTL, SELF_REMOVED_MAX_ENTRIES),
                wal_grace: WAL_WATCHDOG_DATASINK_GRACE,
                toasts_since: |_: u32, _: usize| Vec::new(),
                toasts_since_retry: |_: u32, _: usize| Vec::new(),
                toast_by_id: |_: u32| None,
                remove_native: |_: u32, _: &mut SelfRemovedTracker| {},
                on_event: move |ev: WpnEvent| {
                    emitted_worker.lock().unwrap().push(ev);
                },
            };
            runner.run(&raw_rx);
        });

        raw_tx.send(RawEvent::WalActivity).unwrap();
        raw_tx.send(RawEvent::Shutdown).unwrap();
        worker.join().unwrap();

        assert_eq!(load_mode(&mode), WpnSourceMode::DataSink);
        assert!(emitted.lock().unwrap().is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "benign WAL activity with 0 pending rows should skip the 180ms grace wait"
        );
    }
}
