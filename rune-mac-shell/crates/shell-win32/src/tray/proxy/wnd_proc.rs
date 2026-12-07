use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Shell::{NIM_ADD, NIM_MODIFY};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, FindWindowW, HICON, IsWindow, KillTimer, PostQuitMessage,
    PostThreadMessageW, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, WM_CLOSE, WM_COPYDATA,
    WM_NCDESTROY, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::click::PROXY_NOTIFY_SEQ;
use super::super::core::decode_tray_hicon_frame;
use super::super::state::format_guid;
use super::super::types::{
    COPYDATA_TRAY_GET_RECT, COPYDATA_TRAY_NOTIFY, NIF_ICON_FLAG, TRAY_PROXY_TOPMOST_TIMER_ID,
    WM_TRAY_DRAIN_PROXY,
};
use super::events::{
    PendingProxyEvent, TrayProxyWindowData, apply_proxy_events, publish_tray_commit,
};
use super::window::{
    ACTIVE_PROXY_TRAY_HWND, IS_TRAY_PROXY_THREAD, borrow_tray_proxy_data,
    reassert_tray_proxy_topmost, take_tray_proxy_data,
};
use super::wire::{
    ParsedShellTrayEvent, explorer_copydata_timeout_ms, is_excluded_proxy_exe,
    lookup_proxy_screen_rect, parse_notify_icon_rect_query, parse_shell_tray_copydata,
    resolve_exe_path_for_hwnd,
};

/// `true` when `RUNE_SHELL_TRAY_TRACE=1` requests per-message proxy tracing.
fn tray_trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("RUNE_SHELL_TRAY_TRACE")
            .ok()
            .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
    })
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

fn log_proxy_notify_trace(hwnd: HWND, bytes: &[u8], cb_data: u32) {
    // Opt-in (`RUNE_SHELL_TRAY_TRACE=1`) trace of every Shell_NotifyIcon call reaching the
    // proxy (parsed or not), for live diagnosis of bypass / parse failures.
    match parse_shell_tray_copydata(bytes) {
        Some(ev) => crate::logger::log_info(format!(
            "tray proxy trace msg={} hwnd=0x{:x} uid={} flags=0x{:x} cb_size={} cbData={} find_tray_is_proxy={}",
            ev.dw_message,
            ev.hwnd,
            ev.uid,
            ev.flags,
            ev.cb_size,
            cb_data,
            unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
                .map(|h| h == hwnd)
                .unwrap_or(false)
        )),
        None => crate::logger::log_info(format!(
            "tray proxy trace UNPARSED cbData={} head={:02x?}",
            cb_data,
            &bytes[..bytes.len().min(48)]
        )),
    }
}

unsafe fn handle_proxy_tray_notify_copydata(
    data: &TrayProxyWindowData,
    wparam: WPARAM,
    cds: &COPYDATASTRUCT,
    bytes: &[u8],
    ev: ParsedShellTrayEvent,
) -> LRESULT {
    PROXY_NOTIFY_SEQ.fetch_add(1, Ordering::AcqRel);

    let mut pre_forwarded_reply: Option<LRESULT> = None;
    if data.tap_active.load(Ordering::Acquire) {
        let (fwd_res, fwd_delivered) =
            unsafe { forward_copydata_to_explorer_detailed(wparam, cds) };
        let (fixed_res, delivered) =
            unsafe { fixup_explorer_tray_reply(wparam, cds, bytes, &ev, fwd_res, fwd_delivered) };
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
        unsafe { fixup_explorer_tray_reply(wparam, cds, bytes, &ev, fwd_res, fwd_delivered).0 }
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
    explorer_res
}

unsafe fn handle_proxy_wm_copydata(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
        log_proxy_notify_trace(hwnd, bytes, cds.cbData);
    }
    if cds.dwData == COPYDATA_TRAY_NOTIFY
        && let Some(ev) = parse_shell_tray_copydata(bytes)
    {
        return unsafe { handle_proxy_tray_notify_copydata(&data, wparam, cds, bytes, ev) };
    }

    unsafe { forward_copydata_to_explorer(wparam, cds) }
}

pub(in crate::tray) unsafe extern "system" fn tray_proxy_wnd_proc(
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
        WM_COPYDATA => return unsafe { handle_proxy_wm_copydata(hwnd, wparam, lparam) },
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
