use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::thread;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION};
use windows::Win32::UI::WindowsAndMessaging::{ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW, FindWindowW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, GetWindowThreadProcessId, HICON, HWND_MESSAGE, HWND_TOPMOST, IsWindow, KillTimer, MSG, MSGFLT_ALLOW, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassExW, RegisterWindowMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_NORMAL, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW, SendNotifyMessageW, SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WM_CLOSE, WM_COPYDATA, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP};
use windows::core::{BOOL, GUID, PCWSTR, w};
use crate::ComGuard;
use crate::explorer_guard::{find_explorer_primary_tray_hwnd, shell_owner_pid};
use crate::window_tracker::{ScreenRectPx, normalize_path_key};

use super::click::{PROXY_NOTIFY_SEQ, lookup_forwarded_tray_target, lookup_recent_click_anchor_rect, record_learned_rect_query_owner};
use super::core::{TrayIconFrame, decode_tray_hicon_frame};
use super::enumerate::{sanitize_tray_tooltip, snapshot_pid_to_exe_name_lower};
use super::state::{ProxyRectIdentity, TrayChangeCallback, TrayState, format_guid};
use super::types::{COPYDATA_APPBAR, COPYDATA_TRAY_GET_RECT, COPYDATA_TRAY_NOTIFY, NIF_GUID_FLAG, NIF_ICON_FLAG, NIF_TIP_FLAG, SHELL_TRAY_DATA_SIGNATURE, TRAY_PROXY_TOPMOST_INTERVAL_MS, TRAY_PROXY_TOPMOST_TIMER_ID, TrayIconEntry, TrayScreenRectMap, WM_TRAY_DRAIN_PROXY, classify_explorer_allowlisted_guid, is_class_identity, mark_taskbar_created_broadcast_now};

// ---------------------------------------------------------------------------
// Tier 0a: Native `Shell_TrayWnd` Transparent Proxy & Wire Parsers
// ---------------------------------------------------------------------------

pub(super) static ACTIVE_PROXY_TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

/// Re-raises the `Shell_TrayWnd` proxy to the top of the topmost band whenever
/// `FindWindowW(L"Shell_TrayWnd")` no longer resolves to it. Returns `true` when a re-raise was
/// performed.
///
/// Note: in Overlay mode (while `explorer.exe` is alive), winning Z-order / `HWND_TOPMOST` is
/// ineffective for intercepting `Shell_NotifyIconW` (measured 0 hits from new processes, because
/// `shell32` routes only to the shell process's tray window); this proxy only receives live
/// `Shell_NotifyIconW` traffic when no `explorer.exe`-hosted tray is running (see
/// `replace-explorer-shell` Spike findings).
pub(crate) fn reassert_tray_proxy_topmost(proxy_hwnd: HWND) -> bool {
    if proxy_hwnd.0.is_null() || !unsafe { IsWindow(Some(proxy_hwnd)) }.as_bool() {
        return false;
    }
    let resolves_to_proxy = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
        .map(|h| h == proxy_hwnd)
        .unwrap_or(false);
    if resolves_to_proxy {
        return false;
    }
    let raised = unsafe {
        SetWindowPos(
            proxy_hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    crate::logger::log_info(format!(
        "tray proxy re-asserted TOPMOST (FindWindow(Shell_TrayWnd) had resolved to another window) ok={}",
        raised.is_ok()
    ));
    raised.is_ok()
}

/// Immediately tears down any active `Shell_TrayWnd` proxy window registered by this process
/// during emergency restoration or shutdown. Safe from any thread, panic hook, or Ctrl+C handler.
/// `true` while our `Shell_TrayWnd` proxy window exists (i.e. applications register with us).
pub(crate) fn has_active_tray_proxy() -> bool {
    ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire) != 0
}

pub(crate) fn emergency_destroy_tray_proxy() {
    let raw = ACTIVE_PROXY_TRAY_HWND.swap(0, Ordering::AcqRel);
    if raw == 0 {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() {
            let cur_tid = GetCurrentThreadId();
            let win_tid = GetWindowThreadProcessId(hwnd, None);
            if win_tid == cur_tid {
                let _ = DestroyWindow(hwnd);
            } else {
                // Close synchronously with a bounded timeout so `SHAppBarMessage(ABM_REMOVE)` /
                // `ABM_SETSTATE` immediately after this call always reaches Explorer's real
                // `Shell_TrayWnd` instead of our proxy, while still never deadlocking.
                let mut res: usize = 0;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_NORMAL,
                    40,
                    Some(&mut res),
                );
                if sent.0 == 0 {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedShellTrayEvent {
    pub dw_message: u32,
    pub cb_size: u32,
    pub hwnd: isize,
    pub uid: u32,
    pub flags: u32,
    pub callback_message: u32,
    pub hicon: isize,
    pub tooltip: Option<String>,
    pub dw_state: Option<u32>,
    pub dw_state_mask: Option<u32>,
    pub version: Option<u32>,
    pub guid: Option<GUID>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParsedNotifyIconRectQuery {
    pub message: u32,
    pub cb_size: u32,
    pub hwnd: isize,
    pub uid: u32,
    pub guid: Option<GUID>,
}

#[inline]
fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(slice))
}

#[inline]
fn read_le_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(slice))
}

#[inline]
fn read_le_guid(bytes: &[u8], offset: usize) -> Option<GUID> {
    let d1 = read_le_u32(bytes, offset)?;
    let d2 = read_le_u16(bytes, offset + 4)?;
    let d3 = read_le_u16(bytes, offset + 6)?;
    let d4: [u8; 8] = bytes.get(offset + 8..offset + 16)?.try_into().ok()?;
    let g = GUID::from_values(d1, d2, d3, d4);
    (g.to_u128() != 0).then_some(g)
}

fn read_utf16le_nul_slice(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.as_chunks::<2>().0 {
        let code = u16::from_le_bytes([chunk[0], chunk[1]]);
        if code == 0 {
            break;
        }
        units.push(code);
    }
    String::from_utf16_lossy(&units)
}

pub(crate) fn parse_shell_tray_copydata(bytes: &[u8]) -> Option<ParsedShellTrayEvent> {
    if bytes.len() < 32 {
        return None;
    }
    let signature = read_le_u32(bytes, 0)?;
    if signature != SHELL_TRAY_DATA_SIGNATURE {
        return None;
    }
    let dw_message = read_le_u32(bytes, 4)?;
    let cb_size = read_le_u32(bytes, 8)?;
    let hwnd = read_le_u32(bytes, 12)? as usize as isize;
    let uid = read_le_u32(bytes, 16)?;
    let flags = read_le_u32(bytes, 20)?;
    let callback_message = read_le_u32(bytes, 24)?;
    let hicon = read_le_u32(bytes, 28)? as usize as isize;

    let tooltip = if (flags & NIF_TIP_FLAG) != 0 && bytes.len() > 32 {
        let tip_end = if cb_size >= 280 && bytes.len() >= 288 {
            288
        } else if bytes.len() >= 160 {
            160
        } else {
            bytes.len() - ((bytes.len() - 32) % 2)
        };
        Some(sanitize_tray_tooltip(&read_utf16le_nul_slice(
            &bytes[32..tip_end],
        )))
    } else {
        None
    };

    let (dw_state, dw_state_mask) = if cb_size >= 288 && bytes.len() >= 296 {
        (read_le_u32(bytes, 288), read_le_u32(bytes, 292))
    } else {
        (None, None)
    };

    // Offset 808 is the uTimeout / uVersion union: a protocol version ONLY for
    // NIM_SETVERSION; for every other message it is a balloon timeout in milliseconds.
    let version = if dw_message == NIM_SETVERSION.0 && cb_size >= 488 && bytes.len() >= 812 {
        read_le_u32(bytes, 808)
    } else {
        None
    };

    let guid = if (flags & NIF_GUID_FLAG) != 0 && cb_size >= 952 && bytes.len() >= 960 {
        read_le_guid(bytes, 944)
    } else {
        None
    };

    Some(ParsedShellTrayEvent {
        dw_message,
        cb_size,
        hwnd,
        uid,
        flags,
        callback_message,
        hicon,
        tooltip,
        dw_state,
        dw_state_mask,
        version,
        guid,
    })
}

pub(crate) fn parse_notify_icon_rect_query(bytes: &[u8]) -> Option<ParsedNotifyIconRectQuery> {
    if bytes.len() < 36 {
        return None;
    }
    if read_le_u32(bytes, 0)? != SHELL_TRAY_DATA_SIGNATURE {
        return None;
    }
    let message = read_le_u32(bytes, 4)?;
    let cb_size = read_le_u32(bytes, 8)?;
    if bytes.len() >= 40 && cb_size >= 32 {
        Some(ParsedNotifyIconRectQuery {
            message,
            cb_size,
            hwnd: read_le_u32(bytes, 16)? as usize as isize,
            uid: read_le_u32(bytes, 20)?,
            guid: read_le_guid(bytes, 24),
        })
    } else {
        Some(ParsedNotifyIconRectQuery {
            message,
            cb_size,
            hwnd: read_le_u32(bytes, 12)? as usize as isize,
            uid: read_le_u32(bytes, 16)?,
            guid: read_le_guid(bytes, 20),
        })
    }
}

pub(super) fn resolve_exe_path_for_hwnd(hwnd: isize) -> String {
    if hwnd == 0 {
        return String::new();
    }
    let h = HWND(hwnd as *mut c_void);
    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(h, Some(&mut pid));
    }
    if pid == 0 {
        return String::new();
    }
    crate::window_tracker::query_process_exe_and_aumid(pid)
        .0
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[inline]
pub(super) fn is_excluded_proxy_exe(exe_path: &str, guid_opt: Option<&str>) -> bool {
    let fname = Path::new(exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if super::is_self_shell_exe(&fname) {
        return true;
    }
    match fname.as_str() {
        "explorer.exe" => classify_explorer_allowlisted_guid(guid_opt).is_none(),
        _ => false,
    }
}

pub(super) struct TrayProxyWindowData {
    pub(super) state: Arc<Mutex<TrayState>>,
    pub(super) screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    pub(super) proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pub(super) icon_target_px: u32,
    /// Events received while `state` was locked by a tracker refresh, drained in FIFO order.
    pub(super) pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
    /// Tracker thread woken with [`WM_TRAY_DRAIN_PROXY`] after queueing into `pending`.
    pub(super) tracker_tid: u32,
    /// Shared active flag for the read-only `tray_tap.dll` channel (`true` -> forward & let tap drive state).
    pub(super) tap_active: Arc<AtomicBool>,
}

/// A parsed `Shell_NotifyIconW` call captured by the proxy (icon already decoded via 3-state
/// [`decode_tray_hicon_frame`] while the caller's `HICON` was guaranteed alive), waiting to be
/// merged into [`TrayState`].
pub(super) struct PendingProxyEvent {
    pub(super) ev: ParsedShellTrayEvent,
    pub(super) decoded_frame: Option<TrayIconFrame>,
    pub(super) exe_name: String,
    pub(super) explorer_accepted: bool,
}

type PendingTrayCommit = Option<(TrayChangeCallback, Vec<TrayIconEntry>)>;

/// Merges every queued proxy event (FIFO) plus `current` into `state`. Returns whether
/// `current`'s icon is owned by the proxy afterwards and the latest list to publish.
fn apply_proxy_events(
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

/// `true` when `RUNE_SHELL_TRAY_TRACE=1` requests per-message proxy tracing.
fn tray_trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("RUNE_SHELL_TRAY_TRACE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
    })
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
pub(super) fn last_committed_tray_entries() -> &'static RwLock<Vec<TrayIconEntry>> {
    static TABLE: OnceLock<RwLock<Vec<TrayIconEntry>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(Vec::new()))
}

fn publish_tray_commit(commit: PendingTrayCommit) {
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
pub(super) fn drain_pending_proxy_events(state: &Arc<Mutex<TrayState>>, pending: &Mutex<Vec<PendingProxyEvent>>) {
    let commit = {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        apply_proxy_events(&mut guard, pending, None).1
    };
    publish_tray_commit(commit);
}

pub(super) unsafe fn store_tray_proxy_data(hwnd: HWND, data: Arc<TrayProxyWindowData>) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Arc::into_raw(data) as isize);
    }
}

pub(super) unsafe fn borrow_tray_proxy_data(hwnd: HWND) -> Option<Arc<TrayProxyWindowData>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayProxyWindowData };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Arc::increment_strong_count(ptr);
        Some(Arc::from_raw(ptr))
    }
}

unsafe fn take_tray_proxy_data(hwnd: HWND) -> Option<Arc<TrayProxyWindowData>> {
    if hwnd.0.is_null() {
        return None;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayProxyWindowData };
    if ptr.is_null() {
        return None;
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        Some(Arc::from_raw(ptr))
    }
}

thread_local! {
    /// Set on the dedicated [`TrayProxyThread`] so `WM_NCDESTROY` ends exactly that message loop.
    static IS_TRAY_PROXY_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) unsafe fn destroy_tray_proxy_hwnd(hwnd: HWND) {
    let _ = ACTIVE_PROXY_TRAY_HWND.compare_exchange(
        hwnd.0 as isize,
        0,
        Ordering::AcqRel,
        Ordering::Acquire,
    );
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        let reclaimed = unsafe { take_tray_proxy_data(hwnd) };
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        drop(reclaimed);
    }
}

pub(super) fn lookup_proxy_screen_rect(
    proxy_identities: &Arc<RwLock<Vec<ProxyRectIdentity>>>,
    screen_rects: &Arc<RwLock<TrayScreenRectMap>>,
    query: &ParsedNotifyIconRectQuery,
) -> Option<ScreenRectPx> {
    let query_guid = query.guid.as_ref().and_then(format_guid);
    let ids = proxy_identities.read().ok()?;
    let matched_id = ids
        .iter()
        .find(|item| {
            (query_guid.is_some() && item.guid == query_guid)
                || (query.hwnd != 0 && item.hwnd == query.hwnd && item.uid == query.uid)
        })
        .or_else(|| {
            // Fallback when `NotifyIconSettings` omitted `UID` (`uid == 0`) for a single-icon HWND.
            (query_guid.is_none() && query.hwnd != 0)
                .then(|| ids.iter().find(|item| item.hwnd == query.hwnd))
                .flatten()
        })
        .map(|item| item.id.clone())
        .or_else(|| {
            // The app is asking about the exact callback `HWND` we just forwarded hover / click
            // messages to (e.g. Tauri `tray-icon` re-queries `Shell_NotifyIconGetRect` on every
            // `WM_MOUSEMOVE` and from a 15ms leave-detection timer): bind it to that MenuBar slot
            // so its hover window stays open while the cursor is over the icon.
            (query.hwnd != 0)
                .then(|| lookup_forwarded_tray_target(query.hwnd))
                .flatten()
        })
        .or_else(|| {
            // Fallback when `NotifyIconSettings` had `hwnd == 0` (or picked a different candidate
            // window) while the app queries `Shell_NotifyIconGetRect` with its real tray `hWnd`
            // during hover dwell (`PtInRect` check): match by normalized executable path!
            if query.hwnd == 0 {
                return None;
            }
            let raw_exe = resolve_exe_path_for_hwnd(query.hwnd);
            if raw_exe.is_empty() {
                return None;
            }
            let q_exe = normalize_path_key(Path::new(&raw_exe));
            if q_exe.is_empty() {
                return None;
            }
            let matched = ids
                .iter()
                .find(|item| item.hwnd == 0 && !item.exe_key.is_empty() && item.exe_key == q_exe)
                .or_else(|| {
                    ids.iter()
                        .find(|item| !item.exe_key.is_empty() && item.exe_key == q_exe)
                })?;
            if matched.hwnd == 0 {
                record_learned_rect_query_owner(&matched.id, query.hwnd, query.uid);
            }
            Some(matched.id.clone())
        })?;
    drop(ids);
    let rects = screen_rects.read().ok()?;
    rects
        .items
        .get(&matched_id)
        .copied()
        .or_else(|| lookup_recent_click_anchor_rect(&matched_id))
        .or(rects.chevron)
}

#[inline]
pub(super) fn explorer_copydata_timeout_ms(dw_data: usize) -> u32 {
    if dw_data == COPYDATA_APPBAR {
        1000
    } else if dw_data == COPYDATA_TRAY_NOTIFY {
        200
    } else {
        40
    }
}

unsafe fn forward_copydata_to_explorer_detailed(
    wparam: WPARAM,
    cds: &COPYDATASTRUCT,
) -> (LRESULT, bool) {
    let Some(explorer_hwnd) = find_explorer_primary_tray_hwnd() else {
        // Per Win11 `shell32!Shell_NotifyIconGetRect`, `0` denotes `E_FAIL` (not found).
        return (
            LRESULT(if cds.dwData == COPYDATA_TRAY_NOTIFY {
                1
            } else {
                0
            }),
            false,
        );
    };
    // `TABDMC_APPBAR` (`dwData == 0`, i.e. `SHAppBarMessage`) triggers multi-monitor AppBar /
    // XAML taskbar layout inside `explorer.exe` (`1000 ms`); `COPYDATA_TRAY_NOTIFY` (`dwData == 1`,
    // `Shell_NotifyIconW`) uses `200 ms` so busy Explorer XAML islands never drop live tray updates;
    // rect probes (`dwData == 3`) stay snappy at `40 ms`.
    let timeout_ms: u32 = explorer_copydata_timeout_ms(cds.dwData);
    let mut fwd_res: usize = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            explorer_hwnd,
            WM_COPYDATA,
            wparam,
            LPARAM(cds as *const COPYDATASTRUCT as isize),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            timeout_ms,
            Some(&mut fwd_res),
        )
    };
    if sent.0 != 0 {
        (LRESULT(fwd_res as isize), true)
    } else {
        (LRESULT(0), false)
    }
}

unsafe fn forward_copydata_to_explorer(wparam: WPARAM, cds: &COPYDATASTRUCT) -> LRESULT {
    unsafe { forward_copydata_to_explorer_detailed(wparam, cds).0 }
}

/// Applies the standard Explorer reply compatibility fixups (`NIM_MODIFY` unknown-to-Explorer
/// icon adoption and `NIM_ADD` -> `NIM_MODIFY` fallback after `TaskbarCreated`) and returns
/// `(effective_lresult, any_explorer_delivery)`.
unsafe fn fixup_explorer_tray_reply(
    wparam: WPARAM,
    cds: &COPYDATASTRUCT,
    bytes: &[u8],
    ev: &ParsedShellTrayEvent,
    mut explorer_res: LRESULT,
    mut delivered: bool,
) -> (LRESULT, bool) {
    let caller_window_valid =
        ev.hwnd != 0 && unsafe { IsWindow(Some(HWND(ev.hwnd as *mut c_void))) }.as_bool();
    if ev.dw_message == NIM_MODIFY.0
        && explorer_res.0 == 0
        && caller_window_valid
        && (ev.flags & NIF_ICON_FLAG) != 0
        && ev.hicon != 0
    {
        // Unknown to Explorer but a decodable icon from a live caller: report success
        // so the application keeps its registration (we adopt it as the live record).
        explorer_res = LRESULT(1);
    }
    if ev.dw_message == NIM_ADD.0 && explorer_res.0 == 0 && bytes.len() >= 8 {
        let mut mod_bytes = bytes.to_vec();
        mod_bytes[4..8].copy_from_slice(&NIM_MODIFY.0.to_le_bytes());
        let mod_cds = COPYDATASTRUCT {
            dwData: cds.dwData,
            cbData: mod_bytes.len() as u32,
            lpData: mod_bytes.as_mut_ptr() as *mut c_void,
        };
        let (mod_res, mod_delivered) =
            unsafe { forward_copydata_to_explorer_detailed(wparam, &mod_cds) };
        delivered |= mod_delivered;
        let caller_valid = caller_window_valid || ev.guid.is_some();
        if mod_res.0 != 0 || caller_valid {
            explorer_res = LRESULT(1);
        }
    }
    (explorer_res, delivered)
}

pub(super) unsafe extern "system" fn tray_proxy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TRAY_PROXY_TOPMOST_TIMER_ID {
                reassert_tray_proxy_topmost(hwnd);
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            let _ = ACTIVE_PROXY_TRAY_HWND.compare_exchange(
                hwnd.0 as isize,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            unsafe {
                let _ = KillTimer(Some(hwnd), TRAY_PROXY_TOPMOST_TIMER_ID);
            }
            let _ = unsafe { take_tray_proxy_data(hwnd) };
            // The proxy owns a dedicated thread: end its message loop with the window.
            if IS_TRAY_PROXY_THREAD.with(std::cell::Cell::get) {
                unsafe { PostQuitMessage(0) };
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_COPYDATA => {
            if lparam.0 == 0 {
                return LRESULT(0);
            }
            let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            let bytes: &[u8] = if cds.cbData > 0 && !cds.lpData.is_null() {
                unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) }
            } else {
                &[]
            };
            // Clone an owned `Arc<TrayProxyWindowData>` before calling `forward_copydata_to_explorer`
            // (`SendMessageTimeoutW(..., SMTO_NORMAL, ...)`), so even if a re-entrant `WM_CLOSE` or
            // `DestroyWindow` runs `WM_NCDESTROY` mid-IPC, `data` stays valid for the full handler.
            let Some(data) = (unsafe { borrow_tray_proxy_data(hwnd) }) else {
                return unsafe { forward_copydata_to_explorer(wparam, cds) };
            };

            if cds.dwData == COPYDATA_TRAY_GET_RECT
                && let Some(query) = parse_notify_icon_rect_query(bytes)
            {
                if (query.message == 1 || query.message == 2)
                    && let Some(rect) =
                        lookup_proxy_screen_rect(&data.proxy_identities, &data.screen_rects, &query)
                    && !rect.is_empty()
                {
                    let packed: u32 = if query.message == 1 {
                        ((rect.top as i16 as u16 as u32) << 16) | (rect.left as i16 as u16 as u32)
                    } else {
                        let w = (rect.right - rect.left).max(0);
                        let h = (rect.bottom - rect.top).max(0);
                        ((h as i16 as u16 as u32) << 16) | (w as i16 as u16 as u32)
                    };
                    return LRESULT(packed as usize as isize);
                }
                return unsafe { forward_copydata_to_explorer(wparam, cds) };
            }

            if cds.dwData == COPYDATA_TRAY_NOTIFY && tray_trace_enabled() {
                // Opt-in (¤RUNE_SHELL_TRAY_TRACE=1¤) trace of every Shell_NotifyIcon call reaching the
                // proxy (parsed or not), for live diagnosis of bypass / parse failures.
                match parse_shell_tray_copydata(bytes) {
                    Some(ev) => crate::logger::log_info(format!(
                        "tray proxy trace msg={} hwnd=0x{:x} uid={} flags=0x{:x} cb_size={} cbData={} find_tray_is_proxy={}",
                        ev.dw_message,
                        ev.hwnd,
                        ev.uid,
                        ev.flags,
                        ev.cb_size,
                        cds.cbData,
                        unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
                            .map(|h| h == hwnd)
                            .unwrap_or(false)
                    )),
                    None => crate::logger::log_info(format!(
                        "tray proxy trace UNPARSED cbData={} head={:02x?}",
                        cds.cbData,
                        &bytes[..bytes.len().min(48)]
                    )),
                }
            }
            if cds.dwData == COPYDATA_TRAY_NOTIFY
                && let Some(ev) = parse_shell_tray_copydata(bytes)
            {
                PROXY_NOTIFY_SEQ.fetch_add(1, Ordering::AcqRel);

                let mut pre_forwarded_reply: Option<LRESULT> = None;
                if data.tap_active.load(Ordering::Acquire) {
                    let (fwd_res, fwd_delivered) =
                        unsafe { forward_copydata_to_explorer_detailed(wparam, cds) };
                    let (fixed_res, delivered) = unsafe {
                        fixup_explorer_tray_reply(wparam, cds, bytes, &ev, fwd_res, fwd_delivered)
                    };
                    if delivered {
                        // `tray_tap.dll` inside `explorer.exe` observes this exact `WM_COPYDATA`
                        // synchronously, so skip duplicate exe resolution, GDI decode, and
                        // `TrayState` locking on the proxy path.
                        return fixed_res;
                    }
                    pre_forwarded_reply = Some(fixed_res);
                }

                let exe_name = resolve_exe_path_for_hwnd(ev.hwnd);
                let ev_guid_str = ev.guid.as_ref().and_then(format_guid);
                // Decode HICON synchronously via 3-state decoder while caller's `Shell_NotifyIconW`
                // is still in flight, preserving `IntentionalBlank` without Stage C `.exe` fallback.
                let decoded_frame = if (exe_name.is_empty()
                    || !is_excluded_proxy_exe(&exe_name, ev_guid_str.as_deref()))
                    && (ev.flags & NIF_ICON_FLAG) != 0
                {
                    Some(decode_tray_hicon_frame(
                        if ev.hicon != 0 {
                            HICON(ev.hicon as *mut c_void)
                        } else {
                            HICON::default()
                        },
                        data.icon_target_px,
                    ))
                } else {
                    None
                };
                let mut explorer_res = if let Some(prev) = pre_forwarded_reply {
                    prev
                } else {
                    let (fwd_res, fwd_delivered) =
                        unsafe { forward_copydata_to_explorer_detailed(wparam, cds) };
                    unsafe {
                        fixup_explorer_tray_reply(wparam, cds, bytes, &ev, fwd_res, fwd_delivered).0
                    }
                };
                if exe_name.is_empty() || !is_excluded_proxy_exe(&exe_name, ev_guid_str.as_deref()) {
                    let explorer_accepted = explorer_res.0 != 0;
                    let (dw_message, ev_hwnd, ev_uid) = (ev.dw_message, ev.hwnd, ev.uid);
                    let caller_valid = (ev.hwnd != 0
                        && unsafe { IsWindow(Some(HWND(ev.hwnd as *mut c_void))) }.as_bool())
                        || ev.guid.is_some();
                    let event = PendingProxyEvent {
                        ev,
                        decoded_frame,
                        exe_name,
                        explorer_accepted,
                    };
                    // NEVER block here: `Shell_NotifyIconW` callers (every tray app's UI thread)
                    // wait synchronously on this `WM_COPYDATA`. When a tracker refresh holds
                    // `state` (registry / UIA / toolbar scans), queue the event and return.
                    let locked = match data.state.try_lock() {
                        Ok(guard) => Some(guard),
                        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
                        Err(std::sync::TryLockError::WouldBlock) => None,
                    };
                    if let Some(mut guard) = locked {
                        let (known_in_proxy, commit) =
                            apply_proxy_events(&mut guard, &data.pending, Some(event));
                        drop(guard);
                        if (known_in_proxy || commit.is_some()) && explorer_res.0 == 0 {
                            explorer_res = LRESULT(1);
                        }
                        if let Some((_, ref list)) = commit {
                            crate::logger::log_info(format!(
                                "tray proxy WM_COPYDATA msg={} hwnd=0x{:x} uid={} -> committed {} icons",
                                dw_message,
                                ev_hwnd,
                                ev_uid,
                                list.len()
                            ));
                        }
                        publish_tray_commit(commit);
                    } else {
                        data.pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(event);
                        unsafe {
                            let _ = PostThreadMessageW(
                                data.tracker_tid,
                                WM_TRAY_DRAIN_PROXY,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                        if explorer_res.0 == 0 && caller_valid {
                            explorer_res = LRESULT(1);
                        }
                    }
                }
                return explorer_res;
            }

            return unsafe { forward_copydata_to_explorer(wparam, cds) };
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_tray_proxy_window(
    state: Arc<Mutex<TrayState>>,
    screen_rects: Arc<RwLock<TrayScreenRectMap>>,
    proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    icon_target_px: u32,
    pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
    tracker_tid: u32,
    tap_active: Arc<AtomicBool>,
) -> Option<HWND> {
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_proxy_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: w!("Shell_TrayWnd"),
        ..Default::default()
    };
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0
        && std::io::Error::last_os_error().raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS.0 as i32)
    {
        crate::logger::log_info(format!(
            "tray proxy RegisterClassExW(Shell_TrayWnd) failed: {}",
            std::io::Error::last_os_error()
        ));
        return None;
    }

    let created = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            w!("Shell_TrayWnd"),
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    };
    let Ok(hwnd) = created else {
        return None;
    };
    if hwnd.0.is_null() {
        return None;
    }

    let data = Arc::new(TrayProxyWindowData {
        state,
        screen_rects,
        proxy_identities,
        icon_target_px,
        pending,
        tracker_tid,
        tap_active,
    });
    unsafe {
        store_tray_proxy_data(hwnd, data);
    }

    unsafe {
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = SetTimer(Some(hwnd), TRAY_PROXY_TOPMOST_TIMER_ID, TRAY_PROXY_TOPMOST_INTERVAL_MS, None);
    }
    ACTIVE_PROXY_TRAY_HWND.store(hwnd.0 as isize, Ordering::Release);
    crate::logger::log_info(format!("created Shell_TrayWnd proxy hwnd=0x{:x}", hwnd.0 as isize));
    Some(hwnd)
}

/// The `Shell_TrayWnd` proxy window running on its own dedicated message-loop thread.
///
/// Every `Shell_NotifyIconW` / `Shell_NotifyIconGetRect` in the session is a synchronous
/// `WM_COPYDATA` into this window, so it must never share a thread with the tracker's registry /
/// UIAutomation / toolbar scans (which previously stalled tray apps' UI threads and could deadlock
/// on re-entrant `TrayState` locking while `SendMessageTimeoutW(SMTO_NORMAL)` pumped messages).
pub(super) struct TrayProxyThread {
    pub(super) hwnd: isize,
    pub(super) join: Option<JoinHandle<()>>,
}

impl TrayProxyThread {
    pub(super) fn spawn(
        state: Arc<Mutex<TrayState>>,
        screen_rects: Arc<RwLock<TrayScreenRectMap>>,
        proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
        icon_target_px: u32,
        pending: Arc<Mutex<Vec<PendingProxyEvent>>>,
        tap_active: Arc<AtomicBool>,
    ) -> Option<Self> {
        let tracker_tid = unsafe { GetCurrentThreadId() };
        let (tx, rx) = mpsc::sync_channel::<Option<isize>>(1);
        let join = thread::Builder::new()
            .name("shell-win32-tray-proxy".into())
            .spawn(move || {
                IS_TRAY_PROXY_THREAD.with(|f| f.set(true));
                let _com = ComGuard::init_sta();
                let created = create_tray_proxy_window(
                    state,
                    screen_rects,
                    proxy_identities,
                    icon_target_px,
                    pending,
                    tracker_tid,
                    tap_active,
                );
                let _ = tx.send(created.map(|h| h.0 as isize));
                let Some(hwnd) = created else {
                    return;
                };
                let mut msg = MSG::default();
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    if IsWindow(Some(hwnd)).as_bool() {
                        let _ = DestroyWindow(hwnd);
                    }
                }
            })
            .ok()?;
        match rx.recv() {
            Ok(Some(hwnd)) => Some(Self {
                hwnd,
                join: Some(join),
            }),
            _ => {
                let _ = join.join();
                None
            }
        }
    }

    pub(super) fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// Closes the proxy window on its own thread and waits (bounded) for the thread to exit.
    pub(super) fn shutdown(mut self) {
        let hwnd = self.hwnd();
        let _ = ACTIVE_PROXY_TRAY_HWND.compare_exchange(
            self.hwnd,
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        unsafe {
            if IsWindow(Some(hwnd)).as_bool() {
                let mut res: usize = 0;
                let sent = SendMessageTimeoutW(
                    hwnd,
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    40,
                    Some(&mut res),
                );
                if sent.0 == 0 {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        if let Some(join) = self.join.take() {
            let deadline = Instant::now() + Duration::from_millis(1000);
            while !join.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if join.is_finished() {
                let _ = join.join();
            }
        }
    }
}

/// Re-asserts our active `Shell_TrayWnd` proxy at the front of `HWND_TOPMOST` Z-order whenever
/// `ExplorerGuard` hides or observes Explorer's native taskbar moving, ensuring `FindWindowW`
/// (`Shell_NotifyIconW` & `Shell_NotifyIconGetRect`) always hits our proxy first.
pub(crate) fn promote_active_tray_proxy_zorder() {
    let raw = ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire);
    if raw == 0 {
        return;
    }
    let proxy_hwnd = HWND(raw as *mut c_void);
    unsafe {
        if IsWindow(Some(proxy_hwnd)).as_bool()
            && FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() != Some(proxy_hwnd)
        {
            // Use `SWP_ASYNCWINDOWPOS` so calling this from `shell-win32-tray-guard` never blocks
            // on `shell-win32-tray-tracker` while it forwards `WM_COPYDATA` to Explorer.
            let _ = SetWindowPos(
                proxy_hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }
}

pub(super) fn rehide_taskbars_after_proxy_broadcast_with<F>(taskbars_hidden: bool, rehide: F) -> bool
where
    F: FnOnce(),
{
    if taskbars_hidden {
        rehide();
        true
    } else {
        false
    }
}

pub(super) fn broadcast_taskbar_created_and_rehide_shell() {
    broadcast_taskbar_created();
    let _ = rehide_taskbars_after_proxy_broadcast_with(
        crate::explorer_guard::are_shell_taskbars_hidden(),
        crate::explorer_guard::rehide_visible_taskbars,
    );
}

/// Pure target filter for `broadcast_taskbar_created`: skips our own process, `explorer.exe`
/// (so Explorer's native `Shell_TrayWnd` is never woken/restacked on startup), and Lively
/// Wallpaper (`lively*.exe`, which restarts its desktop worker on synthetic `TaskbarCreated`).
#[inline]
pub(super) fn should_skip_taskbar_created_target(
    pid: u32,
    self_pid: u32,
    explorer_pid: u32,
    exe_file_name_lower: &str,
) -> bool {
    if pid == 0 || pid == self_pid || (explorer_pid != 0 && pid == explorer_pid) {
        return true;
    }
    exe_file_name_lower == "explorer.exe"
        || super::is_self_shell_exe(exe_file_name_lower)
        || exe_file_name_lower.starts_with("lively")
}

pub(crate) fn broadcast_taskbar_created() {
    let msg_id = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if msg_id == 0 {
        return;
    }
    // The burst of re-registrations this broadcast triggers must resolve to our proxy: pin it to the
    // top of the Z-order right before broadcasting and stamp the grace window.
    let proxy_raw = ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire);
    if proxy_raw != 0 {
        reassert_tray_proxy_topmost(HWND(proxy_raw as usize as *mut c_void));
    }
    mark_taskbar_created_broadcast_now();
    let self_pid = unsafe { GetCurrentProcessId() };
    let explorer_pid = shell_owner_pid().unwrap_or(0);
    let pid_to_exe = snapshot_pid_to_exe_name_lower();

    struct BroadcastCtx<'a> {
        msg_id: u32,
        self_pid: u32,
        explorer_pid: u32,
        pid_to_exe: &'a HashMap<u32, String>,
    }

    unsafe extern "system" fn enum_top_broadcast_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &*(lparam.0 as *const BroadcastCtx<'_>) };
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let exe_lower = ctx.pid_to_exe.get(&pid).map(String::as_str).unwrap_or("");
        if !should_skip_taskbar_created_target(pid, ctx.self_pid, ctx.explorer_pid, exe_lower) {
            unsafe {
                let _ = SendNotifyMessageW(hwnd, ctx.msg_id, WPARAM(0), LPARAM(0));
            }
        }
        BOOL(1)
    }

    // Use `EnumWindows` instead of `HWND_BROADCAST` so Explorer's `Shell_TrayWnd` is never
    // woken/restacked and `lively*.exe` wallpaper workers are never disrupted.
    let ctx = BroadcastCtx {
        msg_id,
        self_pid,
        explorer_pid,
        pid_to_exe: &pid_to_exe,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_top_broadcast_proc),
            LPARAM(&ctx as *const BroadcastCtx<'_> as isize),
        );
    }

    // `EnumWindows` never visits `HWND_MESSAGE` message-only windows (`tray-icon` / Tauri,
    // `Gemini.AppLauncher.MessageWindow`, `Electron_NotifyIconHostWindow`, `.NET` message sinks).
    // Explicitly notify every eligible `HWND_MESSAGE` child too!
    let mut prev: Option<HWND> = None;
    for _ in 0..4096 {
        let Ok(child) =
            (unsafe { FindWindowExW(Some(HWND_MESSAGE), prev, PCWSTR::null(), PCWSTR::null()) })
        else {
            break;
        };
        if child.0.is_null() {
            break;
        }
        let mut pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(child, Some(&mut pid));
        }
        let exe_lower = pid_to_exe.get(&pid).map(String::as_str).unwrap_or("");
        if !should_skip_taskbar_created_target(pid, self_pid, explorer_pid, exe_lower) {
            unsafe {
                let _ = SendNotifyMessageW(child, msg_id, WPARAM(0), LPARAM(0));
            }
        }
        prev = Some(child);
    }
    crate::logger::log_info(format!(
        "broadcasted TaskbarCreated (msg=0x{msg_id:x}) via targeted EnumWindows + HWND_MESSAGE (skipping explorer/self/lively)"
    ));
}

