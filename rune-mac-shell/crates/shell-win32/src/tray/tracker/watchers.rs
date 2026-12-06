use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RegNotifyChangeKeyValue,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_DESTROY, GetWindowThreadProcessId, OBJID_WINDOW, PostThreadMessageW,
};
use windows_registry::{CURRENT_USER, Key};

use crate::raii::OwnedHandle;

use super::super::proxy::resolve_exe_path_for_hwnd;
use super::super::state::{ProxyRectIdentity, TrayChangeCallback, TrayState};
use super::super::tap_client::{TapClientEvent, TapClientStatus};
use super::super::types::{
    ShellTrayBalloonEvent, TrayBalloonCallback, TrayIconEntry, WM_TRAY_CHECK_LIVENESS,
    WM_TRAY_FORCE_REFRESH,
};

pub(super) fn trigger_state_refresh(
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

pub(super) fn open_notify_icon_watch_handles() -> Option<(Key, OwnedHandle)> {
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

pub(super) struct ActiveTrayDestroyWatch {
    pub(super) tid: u32,
    pub(super) identities: Weak<RwLock<Vec<ProxyRectIdentity>>>,
    pub(super) refresh_pending: Weak<AtomicBool>,
}

static ACTIVE_TRAY_DESTROY_WATCH: OnceLock<RwLock<Option<ActiveTrayDestroyWatch>>> = OnceLock::new();

pub(super) fn active_tray_destroy_watch() -> &'static RwLock<Option<ActiveTrayDestroyWatch>> {
    ACTIVE_TRAY_DESTROY_WATCH.get_or_init(|| RwLock::new(None))
}

pub(super) unsafe extern "system" fn tray_destroy_win_event_proc(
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

pub(super) fn drain_pending_tap_events(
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
