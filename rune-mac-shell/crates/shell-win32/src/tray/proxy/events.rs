use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

use super::super::core::TrayIconFrame;
use super::super::state::{ProxyRectIdentity, TrayChangeCallback, TrayState, format_guid};
use super::super::types::{TrayIconEntry, TrayScreenRectMap, is_class_identity};
use super::wire::{ParsedShellTrayEvent, is_excluded_proxy_exe, resolve_exe_path_for_hwnd};

pub(in crate::tray) struct TrayProxyWindowData {
    pub(in crate::tray) screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    pub(in crate::tray) proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pub(in crate::tray) icon_target_px: u32,
    /// Hard real-time lock-minimal FIFO queue drained exclusively on the background `TrayTracker`
    /// thread (`WM_TRAY_DRAIN_PROXY`). `tray_proxy_wnd_proc` NEVER locks `TrayState` or runs
    /// `rebuild_and_commit` synchronously inside `WM_COPYDATA`.
    pub(in crate::tray) pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
    /// Tracker thread woken with [`super::super::types::WM_TRAY_DRAIN_PROXY`] after queueing into `pending`.
    pub(in crate::tray) tracker_tid: u32,
    /// Shared active flag for the read-only `tray_tap.dll` channel (`true` -> forward & let tap drive state).
    pub(in crate::tray) tap_active: Arc<AtomicBool>,
}

/// A parsed `Shell_NotifyIconW` call captured by the proxy (icon already decoded via 3-state
/// [`super::super::core::decode_tray_hicon_frame`] while the caller's `HICON` was guaranteed alive), waiting to be
/// resolved and merged into [`TrayState`] asynchronously on the tracker thread.
pub(in crate::tray) struct PendingProxyEvent {
    pub(in crate::tray) ev: ParsedShellTrayEvent,
    pub(in crate::tray) decoded_frame: Option<TrayIconFrame>,
    pub(in crate::tray) explorer_accepted: bool,
}

pub(super) type PendingTrayCommit = Option<(TrayChangeCallback, Vec<TrayIconEntry>)>;

/// Resolves the executable path for a queued proxy event on the background tracker thread,
/// consulting already-known `TrayState` records first so `NIM_DELETE` and chatty `NIM_MODIFY`
/// updates avoid redundant `OpenProcess` / AppModel queries.
fn resolve_queued_proxy_exe_name(
    state: &TrayState,
    ev: &ParsedShellTrayEvent,
    guid_str: Option<&str>,
) -> String {
    let key = state.find_proxy_key(ev.hwnd, ev.uid, guid_str);
    if let Some(rec) = state.proxy_items.get(&key)
        && !rec.entry.exe_name.is_empty()
    {
        return rec.entry.exe_name.clone();
    }
    if ev.dw_message == NIM_DELETE.0 {
        if let Some(meta) = state.cached_nis_items.iter().find(|m| {
            !m.entry.exe_name.is_empty()
                && ((guid_str.is_some() && m.entry.guid.as_deref() == guid_str)
                    || (ev.hwnd != 0 && m.entry.hwnd == ev.hwnd))
        }) {
            return meta.entry.exe_name.clone();
        }
        if let Some(item) = state.com_items.values().find(|item| {
            !item.exe_name.is_empty()
                && ((guid_str.is_some() && item.guid.as_deref() == guid_str)
                    || (ev.hwnd != 0 && item.hwnd == ev.hwnd))
        }) {
            return item.exe_name.clone();
        }
    }
    if ev.hwnd != 0 && unsafe { IsWindow(Some(HWND(ev.hwnd as *mut c_void))) }.as_bool() {
        resolve_exe_path_for_hwnd(ev.hwnd)
    } else {
        String::new()
    }
}

/// Drains and merges every queued proxy event (FIFO) into `state` on the background tracker
/// thread, returning the latest snapshot to publish outside the lock.
pub(super) fn apply_proxy_events(
    state: &mut TrayState,
    pending: &Mutex<Vec<PendingProxyEvent>>,
) -> PendingTrayCommit {
    let queued = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
    let mut commit: PendingTrayCommit = None;
    for item in queued {
        let guid_str = item.ev.guid.as_ref().and_then(format_guid);
        let exe_name = resolve_queued_proxy_exe_name(state, &item.ev, guid_str.as_deref());
        if !exe_name.is_empty() && is_excluded_proxy_exe(&exe_name, guid_str.as_deref()) {
            continue;
        }
        log_proxy_event(state, &item.ev, &exe_name, item.explorer_accepted);
        if let Some(list) = state.upsert_from_proxy(
            &item.ev,
            item.decoded_frame,
            exe_name,
            item.explorer_accepted,
        ) {
            commit = Some((Arc::clone(&state.on_change), list));
        }
    }
    commit
}

/// Compact one-line description of a committed tray list for the diagnostic log:
/// `<exe-stem|class>[<P|C>][:<source>]*`, e.g. `clash-verge[P:proxy]*,HipsTray[C:nis]`.
pub(crate) fn describe_tray_list(list: &[TrayIconEntry]) -> String {
    list.iter()
        .map(|e| {
            let stem = if is_class_identity(&e.exe_name) {
                e.exe_name.clone()
            } else {
                Path::new(&e.exe_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("?")
                    .to_string()
            };
            let source = if e.id.starts_with("nis:") {
                "nis"
            } else if e.id.starts_with("guid:") {
                "guid"
            } else {
                "proxy"
            };
            format!("{stem}[{}:{source}]{}", if e.is_promoted { "P" } else { "C" }, if e.is_promoted { "*" } else { "" })
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// One diagnostic line per `Shell_NotifyIcon` call captured by the `Shell_TrayWnd` proxy
/// (`NIM_MODIFY` only when it carries news: rejected or tombstoned — chatty apps such as
/// `lghub_system_tray` re-announce their icon several times per second).
fn log_proxy_event(state: &TrayState, ev: &ParsedShellTrayEvent, exe_name: &str, accepted: bool) {
    let kind = match ev.dw_message {
        m if m == NIM_ADD.0 => "NIM_ADD",
        m if m == NIM_MODIFY.0 => "NIM_MODIFY",
        m if m == NIM_DELETE.0 => "NIM_DELETE",
        m if m == NIM_SETFOCUS.0 => "NIM_SETFOCUS",
        m if m == NIM_SETVERSION.0 => "NIM_SETVERSION",
        _ => return,
    };
    let tombstoned = state.is_id_tombstoned(
        ev.hwnd,
        ev.uid,
        ev.guid.as_ref().and_then(format_guid).as_deref(),
    );
    if kind == "NIM_MODIFY" && accepted && !tombstoned {
        return;
    }
    crate::logger::log_info(format!(
        "tray proxy event {kind} hwnd=0x{:x} uid={} flags=0x{:x} cb=0x{:x} ver={} exe='{}' accepted={} tombstoned={} proxy_items={} nis_rows={} tombstones={}",
        ev.hwnd,
        ev.uid,
        ev.flags,
        ev.callback_message,
        ev.version.map_or(-1_i64, |v| v as i64),
        exe_name,
        accepted,
        tombstoned,
        state.proxy_items.len(),
        state.cached_nis_items.len(),
        state.deleted_identities.len()
    ));
}

/// Last committed tray list, for cross-thread identity queries (e.g. matching an overflow
/// flyout element against every OTHER known icon before elimination / order matching).
pub(in crate::tray) fn last_committed_tray_entries() -> &'static RwLock<Vec<TrayIconEntry>> {
    static TABLE: OnceLock<RwLock<Vec<TrayIconEntry>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(Vec::new()))
}

pub(super) fn publish_tray_commit(commit: PendingTrayCommit) {
    if let Some((cb, list)) = commit {
        crate::logger::log_info(format!(
            "tray committed {} icons (proxy path): {}",
            list.len(),
            describe_tray_list(&list)
        ));
        if let Ok(mut snapshot) = last_committed_tray_entries().write() {
            *snapshot = list.clone();
        }
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb(list)));
    }
}

/// Drains queued proxy events on the background tracker thread.
pub(in crate::tray) fn drain_pending_proxy_events(
    state: &Arc<Mutex<TrayState>>,
    pending: &Mutex<Vec<PendingProxyEvent>>,
) {
    let commit = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        apply_proxy_events(&mut guard, pending)
    };
    publish_tray_commit(commit);
}
