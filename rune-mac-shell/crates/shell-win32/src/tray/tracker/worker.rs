use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RegNotifyChangeKeyValue,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_OBJECT_DESTROY, GetMessageW, KillTimer, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW,
    QS_ALLINPUT, SetTimer, TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_QUIT, WM_TIMER,
};
use windows_registry::Key;

use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::process_monitor::ProcessExitMonitor;
use crate::raii::OwnedHandle;
use crate::{ComGuard, Result};

use super::super::core::{TrayScanner, query_default_tray_icon_size_px};
use super::super::proxy::{
    PendingProxyEvent, TrayProxyThread, broadcast_taskbar_created_and_rehide_shell,
    drain_pending_proxy_events, reassert_tray_proxy_topmost,
};
use super::super::state::{
    LocalTrayLayoutEntry, ProxyRectIdentity, TrayChangeCallback, TrayClearBlinkTarget, TrayState,
};
use super::super::tap_client::{TapClientEvent, TapClientStatus, TrayTapClient};
use super::super::types::{
    LAST_SELF_REGISTRY_WRITE_MS, SELF_REGISTRY_WRITE_DEBOUNCE_MS,
    TRAY_HEAVY_LIVENESS_INTERVAL_MS, TRAY_POLL_INTERVAL_MS, TRAY_REFRESH_TIMER_ID,
    TRAY_TAP_ACTIVE_FAST_POLL_MS, TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS, TrayBalloonCallback,
    TrayIconEntry, TrayScreenRectMap, WM_TRAY_APPLY_LOCAL_LAYOUT, WM_TRAY_CHECK_LIVENESS,
    WM_TRAY_CLEAR_BLINKING, WM_TRAY_DRAIN_PROXY, WM_TRAY_DRAIN_TAP, WM_TRAY_FORCE_REFRESH,
    WM_TRAY_OWNER_DESTROYED, WM_TRAY_PROCESS_EXITED, WM_TRAY_SET_PROXY_ACTIVE, monotonic_ms_now,
    remaining_self_write_debounce_ms,
};
use super::super::uia::release_thread_tray_uia;
use super::com_notify::{
    NOTIFICATION_CB_VTBL, NotificationCbObject, TrayNotifyConnection, cb_release,
};
use super::watchers::{
    ActiveTrayDestroyWatch, active_tray_destroy_watch, drain_pending_tap_events,
    open_notify_icon_watch_handles, publish_tracker_snapshot, sync_monitored_tray_pids,
    tray_destroy_win_event_proc, trigger_state_refresh,
};

#[allow(clippy::too_many_arguments)]
fn create_initial_tray_state(
    snapshot: Arc<RwLock<Vec<TrayIconEntry>>>,
    proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pending_local_override: Arc<Mutex<Option<Vec<LocalTrayLayoutEntry>>>>,
    pending_blink_clears: Arc<Mutex<Vec<TrayClearBlinkTarget>>>,
    on_change: TrayChangeCallback,
    icon_target_px: u32,
    strict_live_only: bool,
) -> Arc<Mutex<TrayState>> {
    Arc::new(Mutex::new(TrayState {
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
        nis_pids_by_id: HashMap::new(),
        tracked_pids_by_id: HashMap::new(),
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
        proxy_identities,
        on_change,
    }))
}

fn start_tracker_tap_client(
    tid: u32,
    pending_tap: &Arc<Mutex<Vec<TapClientEvent>>>,
    tap_active_flag: &Arc<AtomicBool>,
    tap_status_out: &Arc<AtomicU8>,
) -> TrayTapClient {
    let pending_tap_cb = Arc::clone(pending_tap);
    let tap_active_cb = Arc::clone(tap_active_flag);
    let tap_status_cb = Arc::clone(tap_status_out);
    TrayTapClient::start(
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
    )
}

fn start_tracker_process_monitor(
    tid: u32,
    pending_exited_pids: &Arc<Mutex<Vec<u32>>>,
) -> Option<ProcessExitMonitor> {
    let exited_cb = Arc::clone(pending_exited_pids);
    match ProcessExitMonitor::start(move |pid| {
        {
            let mut queue = exited_cb.lock().unwrap_or_else(|e| e.into_inner());
            if !queue.contains(&pid) {
                queue.push(pid);
            }
        }
        unsafe {
            let _ = PostThreadMessageW(tid, WM_TRAY_PROCESS_EXITED, WPARAM(0), LPARAM(0));
        }
    }) {
        Ok(mon) => Some(mon),
        Err(err) => {
            crate::logger::log_warn(format!("tray ProcessExitMonitor start failed: {err}"));
            None
        }
    }
}

struct TrackerLoopCtx<'a> {
    state: &'a Arc<Mutex<TrayState>>,
    screen_rects: &'a Arc<RwLock<TrayScreenRectMap>>,
    proxy_identities: &'a Arc<RwLock<Vec<ProxyRectIdentity>>>,
    proxy_hwnd_out: &'a Arc<AtomicIsize>,
    refresh_pending: &'a Arc<AtomicBool>,
    stop_flag: &'a Arc<AtomicBool>,
    pending_proxy: &'a Arc<Mutex<Vec<PendingProxyEvent>>>,
    pending_tap: &'a Arc<Mutex<Vec<TapClientEvent>>>,
    pending_exited_pids: &'a Arc<Mutex<Vec<u32>>>,
    pending_destroyed_hwnds: &'a Arc<Mutex<Vec<isize>>>,
    process_monitor: Option<&'a ProcessExitMonitor>,
    tap_active_flag: &'a Arc<AtomicBool>,
    on_tray_balloon: &'a Option<TrayBalloonCallback>,
    icon_target_px: u32,
    toolbar_only: bool,
    proxy_slot: &'a mut Option<TrayProxyThread>,
    last_fast_poll_tick: Instant,
    last_heavy_liveness_tick: Instant,
}

impl TrackerLoopCtx<'_> {
    fn run_periodic_poll(&mut self) {
        let tap_is_active = self.tap_active_flag.load(Ordering::Acquire);
        let eff_heavy = if tap_is_active {
            Duration::from_millis(TRAY_TAP_ACTIVE_HEAVY_LIVENESS_MS)
        } else {
            Duration::from_millis(TRAY_HEAVY_LIVENESS_INTERVAL_MS)
        };
        let run_heavy = self.last_heavy_liveness_tick.elapsed() >= eff_heavy;
        if run_heavy {
            if !tap_is_active
                && let Some(proxy_hwnd) = self.proxy_slot.as_ref().map(TrayProxyThread::hwnd)
            {
                reassert_tray_proxy_topmost(proxy_hwnd);
            }
            trigger_state_refresh(self.state, self.toolbar_only, false, true);
            sync_monitored_tray_pids(self.state, self.process_monitor);
            self.last_heavy_liveness_tick = Instant::now();
        } else if !tap_is_active {
            trigger_state_refresh(self.state, self.toolbar_only, false, false);
        } else {
            // While `tray_tap.dll` streams real-time updates, only advance Ghost Hold / blink
            // timers without running 8.3 Hz ToolbarWindow32 scans.
            let changed = {
                if let Ok(mut guard) = self.state.lock() {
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
        self.last_fast_poll_tick = Instant::now();
    }

    fn handle_control_msg(&mut self, msg: &MSG) -> bool {
        if msg.message == WM_TRAY_DRAIN_TAP {
            drain_pending_tap_events(
                self.state,
                self.pending_tap,
                self.on_tray_balloon,
                self.toolbar_only,
            );
            if self.tap_active_flag.load(Ordering::Acquire)
                && let Some(ph) = self.proxy_slot.take()
            {
                self.proxy_hwnd_out.store(0, Ordering::Release);
                ph.shutdown();
            }
            sync_monitored_tray_pids(self.state, self.process_monitor);
            return true;
        }
        if msg.message == WM_TRAY_DRAIN_PROXY {
            drain_pending_proxy_events(self.state, self.pending_proxy);
            sync_monitored_tray_pids(self.state, self.process_monitor);
            return true;
        }
        if msg.message == WM_TRAY_PROCESS_EXITED {
            let exited = {
                let mut queue = self
                    .pending_exited_pids
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *queue)
            };
            if !exited.is_empty() {
                let pending = if let Ok(mut guard) = self.state.lock() {
                    guard
                        .evict_exited_pids(&exited)
                        .map(|list| (Arc::clone(&guard.on_change), list))
                } else {
                    None
                };
                if let Some((cb, list)) = pending {
                    publish_tracker_snapshot(cb, list);
                }
                sync_monitored_tray_pids(self.state, self.process_monitor);
            }
            return true;
        }
        if msg.message == WM_TRAY_OWNER_DESTROYED {
            let hwnds = {
                let mut queue = self
                    .pending_destroyed_hwnds
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *queue)
            };
            if !hwnds.is_empty() {
                let pending = if let Ok(mut guard) = self.state.lock() {
                    guard
                        .evict_destroyed_hwnds(&hwnds)
                        .map(|list| (Arc::clone(&guard.on_change), list))
                } else {
                    None
                };
                if let Some((cb, list)) = pending {
                    publish_tracker_snapshot(cb, list);
                }
                sync_monitored_tray_pids(self.state, self.process_monitor);
            }
            return true;
        }
        if msg.message == WM_TRAY_APPLY_LOCAL_LAYOUT {
            if let Ok(mut guard) = self.state.lock() {
                let _ = guard.absorb_pending_local_override();
            }
            return true;
        }
        if msg.message == WM_TRAY_CLEAR_BLINKING {
            trigger_state_refresh(self.state, self.toolbar_only, false, false);
            return true;
        }
        if msg.message == WM_TRAY_FORCE_REFRESH {
            self.refresh_pending.store(false, Ordering::Release);
            trigger_state_refresh(self.state, self.toolbar_only, true, true);
            sync_monitored_tray_pids(self.state, self.process_monitor);
            self.last_fast_poll_tick = Instant::now();
            self.last_heavy_liveness_tick = Instant::now();
            return true;
        }
        if msg.message == WM_TRAY_CHECK_LIVENESS {
            self.refresh_pending.store(false, Ordering::Release);
            // Lightweight in-memory kernel liveness check only — never triggers a full
            // `NotifyIconSettings` / UIA scan storm, Explorer borrow, or 160 ms follow-up timer.
            let pending = if let Ok(mut guard) = self.state.lock() {
                guard
                    .check_known_liveness_fast()
                    .map(|list| (Arc::clone(&guard.on_change), list))
            } else {
                None
            };
            if let Some((cb, list)) = pending {
                publish_tracker_snapshot(cb, list);
            }
            sync_monitored_tray_pids(self.state, self.process_monitor);
            return true;
        }
        if msg.message == WM_TRAY_SET_PROXY_ACTIVE {
            self.handle_set_proxy_active(msg.wParam.0 != 0);
            return true;
        }
        if msg.message == WM_TIMER {
            self.run_periodic_poll();
            return true;
        }
        false
    }

    fn handle_set_proxy_active(&mut self, want_active: bool) {
        if want_active && self.proxy_slot.is_none() {
            if self.tap_active_flag.load(Ordering::Acquire)
                || find_explorer_primary_tray_hwnd().is_some()
            {
                crate::logger::log_info(
                    "tray set_proxy_active(true) ignored in Overlay/tap mode to avoid Shell_TrayWnd conflict",
                );
            } else if let Some(proxy) = TrayProxyThread::spawn(
                Arc::clone(self.screen_rects),
                Arc::clone(self.proxy_identities),
                self.icon_target_px,
                Arc::clone(self.pending_proxy),
                Arc::clone(self.tap_active_flag),
            ) {
                self.proxy_hwnd_out.store(proxy.hwnd, Ordering::Release);
                *self.proxy_slot = Some(proxy);
                broadcast_taskbar_created_and_rehide_shell();
            }
        } else if !want_active
            && let Some(ph) = self.proxy_slot.take()
        {
            self.proxy_hwnd_out.store(0, Ordering::Release);
            ph.shutdown();
            trigger_state_refresh(self.state, self.toolbar_only, true, true);
            sync_monitored_tray_pids(self.state, self.process_monitor);
            self.last_fast_poll_tick = Instant::now();
            self.last_heavy_liveness_tick = Instant::now();
        }
    }
}

fn run_tracker_reg_watch_loop(
    ctx: &mut TrackerLoopCtx<'_>,
    reg_key: Key,
    reg_event: OwnedHandle,
) {
    let fast_poll_interval = Duration::from_millis(TRAY_POLL_INTERVAL_MS as u64);
    let tap_fast_poll_interval = Duration::from_millis(TRAY_TAP_ACTIVE_FAST_POLL_MS as u64);
    let handles = [reg_event.0];
    let mut quit = false;
    let mut deferred_reg_rescan_deadline: Option<Instant> = None;

    while !quit && !ctx.stop_flag.load(Ordering::Acquire) {
        let active_poll_ms = if ctx.tap_active_flag.load(Ordering::Acquire) {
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
        if ctx.stop_flag.load(Ordering::Acquire) {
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
                trigger_state_refresh(ctx.state, ctx.toolbar_only, true, true);
                sync_monitored_tray_pids(ctx.state, ctx.process_monitor);
                ctx.last_fast_poll_tick = Instant::now();
                ctx.last_heavy_liveness_tick = Instant::now();
            }
        }

        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    quit = true;
                    break;
                }
                if ctx.handle_control_msg(&msg) {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if !quit
            && !ctx.stop_flag.load(Ordering::Acquire)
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
                trigger_state_refresh(ctx.state, ctx.toolbar_only, true, true);
                sync_monitored_tray_pids(ctx.state, ctx.process_monitor);
                ctx.last_fast_poll_tick = Instant::now();
                ctx.last_heavy_liveness_tick = Instant::now();
            }
        }

        let eff_fast_interval = if ctx.tap_active_flag.load(Ordering::Acquire) {
            tap_fast_poll_interval
        } else {
            fast_poll_interval
        };
        if !quit
            && !ctx.stop_flag.load(Ordering::Acquire)
            && ((wait_res == WAIT_TIMEOUT && deferred_reg_rescan_deadline.is_none())
                || ctx.last_fast_poll_tick.elapsed() >= eff_fast_interval)
        {
            ctx.run_periodic_poll();
        }
    }
}

fn run_tracker_msg_fallback_loop(ctx: &mut TrackerLoopCtx<'_>) {
    let mut msg = MSG::default();
    unsafe {
        while !ctx.stop_flag.load(Ordering::Acquire) && GetMessageW(&mut msg, None, 0, 0).as_bool()
        {
            if ctx.handle_control_msg(&msg) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn arm_tracker_watchers(
    stop_flag: &AtomicBool,
    tid: u32,
    proxy_identities: &Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pending_destroyed_hwnds: &Arc<Mutex<Vec<isize>>>,
) -> (HWINEVENTHOOK, Option<(Key, OwnedHandle)>, usize) {
    if !stop_flag.load(Ordering::Acquire)
        && let Ok(mut watch_guard) = active_tray_destroy_watch().write()
    {
        *watch_guard = Some(ActiveTrayDestroyWatch {
            tid,
            identities: Arc::downgrade(proxy_identities),
            pending_destroyed_hwnds: Arc::downgrade(pending_destroyed_hwnds),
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
    (destroy_hook, reg_watch, timer_id)
}

fn teardown_tracker_watchers(destroy_hook: HWINEVENTHOOK, tid: u32, timer_id: usize) {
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
    if timer_id != 0 {
        unsafe {
            let _ = KillTimer(None, timer_id);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_tray_tracker_thread(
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
    let state = create_initial_tray_state(
        snapshot,
        Arc::clone(&proxy_identities),
        pending_local_override,
        pending_blink_clears,
        on_change,
        icon_target_px,
        strict_live_only,
    );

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

    let pending_exited_pids: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    let process_monitor_opt = if !stop_flag.load(Ordering::Acquire) {
        start_tracker_process_monitor(tid, &pending_exited_pids)
    } else {
        None
    };

    // Perform initial multi-tier enumeration BEFORE registering the `Shell_TrayWnd` proxy
    // so synchronous `WM_COPYDATA` callers never stall waiting for startup scans.
    if !stop_flag.load(Ordering::Acquire) {
        trigger_state_refresh(&state, toolbar_only, true, true);
        sync_monitored_tray_pids(&state, process_monitor_opt.as_ref());
    }

    let pending_proxy: Arc<Mutex<Vec<PendingProxyEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let tap_active_flag = Arc::new(AtomicBool::new(false));
    let mut proxy_hwnd_opt: Option<TrayProxyThread> =
        if enable_proxy && !stop_flag.load(Ordering::Acquire) {
            let p = TrayProxyThread::spawn(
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
            Some(start_tracker_tap_client(
                tid,
                &pending_tap,
                &tap_active_flag,
                &tap_status_out,
            ))
        } else {
            None
        };

    let pending_destroyed_hwnds: Arc<Mutex<Vec<isize>>> = Arc::new(Mutex::new(Vec::new()));
    let (destroy_hook, reg_watch, timer_id) =
        arm_tracker_watchers(&stop_flag, tid, &proxy_identities, &pending_destroyed_hwnds);
    if !defer_initial_scan {
        let _ = tx.send(Ok(tid));
    }

    if !stop_flag.load(Ordering::Acquire) && proxy_hwnd_opt.is_some() && broadcast_created {
        broadcast_taskbar_created_and_rehide_shell();
    }

    {
        let mut loop_ctx = TrackerLoopCtx {
            state: &state,
            screen_rects: &screen_rects,
            proxy_identities: &proxy_identities,
            proxy_hwnd_out: &proxy_hwnd_out,
            refresh_pending: &refresh_pending,
            stop_flag: &stop_flag,
            pending_proxy: &pending_proxy,
            pending_tap: &pending_tap,
            pending_exited_pids: &pending_exited_pids,
            pending_destroyed_hwnds: &pending_destroyed_hwnds,
            process_monitor: process_monitor_opt.as_ref(),
            tap_active_flag: &tap_active_flag,
            on_tray_balloon: &on_tray_balloon,
            icon_target_px,
            toolbar_only,
            proxy_slot: &mut proxy_hwnd_opt,
            last_fast_poll_tick: Instant::now(),
            last_heavy_liveness_tick: Instant::now(),
        };
        if let Some((reg_key, reg_event)) = reg_watch {
            run_tracker_reg_watch_loop(&mut loop_ctx, reg_key, reg_event);
        } else {
            run_tracker_msg_fallback_loop(&mut loop_ctx);
        }
    }

    teardown_tracker_watchers(destroy_hook, tid, timer_id);

    // Stop kernel process exit monitor and read-only tap client BEFORE tearing down tracker state.
    drop(process_monitor_opt);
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
