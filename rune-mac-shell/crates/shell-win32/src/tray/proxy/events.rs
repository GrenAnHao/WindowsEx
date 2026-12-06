use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION};

use super::super::core::TrayIconFrame;
use super::super::state::{ProxyRectIdentity, TrayChangeCallback, TrayState, format_guid};
use super::super::types::{TrayIconEntry, TrayScreenRectMap, is_class_identity};
use super::wire::ParsedShellTrayEvent;

pub(in crate::tray) struct TrayProxyWindowData {
    pub(in crate::tray) state: Arc<Mutex<TrayState>>,
    pub(in crate::tray) screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    pub(in crate::tray) proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pub(in crate::tray) icon_target_px: u32,
    /// Events received while `state` was locked by a tracker refresh, drained in FIFO order.
    pub(in crate::tray) pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
    /// Tracker thread woken with [`super::super::types::WM_TRAY_DRAIN_PROXY`] after queueing into `pending`.
    pub(in crate::tray) tracker_tid: u32,
    /// Shared active flag for the read-only `tray_tap.dll` channel (`true` -> forward & let tap drive state).
    pub(in crate::tray) tap_active: Arc<AtomicBool>,
}

/// A parsed `Shell_NotifyIconW` call captured by the proxy (icon already decoded via 3-state
/// [`super::super::core::decode_tray_hicon_frame`] while the caller's `HICON` was guaranteed alive), waiting to be
/// merged into [`TrayState`].
pub(in crate::tray) struct PendingProxyEvent {
    pub(in crate::tray) ev: ParsedShellTrayEvent,
    pub(in crate::tray) decoded_frame: Option<TrayIconFrame>,
    pub(in crate::tray) exe_name: String,
    pub(in crate::tray) explorer_accepted: bool,
}

pub(super) type PendingTrayCommit = Option<(TrayChangeCallback, Vec<TrayIconEntry>)>;

/// Merges every queued proxy event (FIFO) plus `current` into `state`. Returns whether
/// `current`'s icon is owned by the proxy afterwards and the latest list to publish.
pub(super) fn apply_proxy_events(
    state: &mut TrayState,
    pending: &Mutex<Vec<PendingProxyEvent>>,
    current: Option<PendingProxyEvent>,
) -> (bool, PendingTrayCommit) {
    let queued = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
    let mut commit: PendingTrayCommit = None;
    for item in queued {
        log_proxy_event(state, &item.ev, &item.exe_name, item.explorer_accepted);
        if let Some(list) =
            state.upsert_from_proxy(&item.ev, item.decoded_frame, item.exe_name, item.explorer_accepted)
        {
            commit = Some((Arc::clone(&state.on_change), list));
        }
    }
    let mut owned = false;
    if let Some(item) = current {
        let guid_str = item.ev.guid.as_ref().and_then(format_guid);
        log_proxy_event(state, &item.ev, &item.exe_name, item.explorer_accepted);
        let key = state.find_proxy_key(item.ev.hwnd, item.ev.uid, guid_str.as_deref());
        let existed_before = state.proxy_items.contains_key(&key);
        let is_delete = item.ev.dw_message == NIM_DELETE.0;
        if let Some(list) =
            state.upsert_from_proxy(&item.ev, item.decoded_frame, item.exe_name, item.explorer_accepted)
        {
            commit = Some((Arc::clone(&state.on_change), list));
        }
        owned = if is_delete {
            existed_before
        } else {
            state.proxy_items.contains_key(&key)
        };
    }
    (owned, commit)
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

/// Drains queued proxy events on the tracker thread (after a refresh released `state`).
pub(in crate::tray) fn drain_pending_proxy_events(
    state: &Arc<Mutex<TrayState>>,
    pending: &Mutex<Vec<PendingProxyEvent>>,
) {
    let commit = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        apply_proxy_events(&mut guard, pending, None).1
    };
    publish_tray_commit(commit);
}
