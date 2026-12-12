use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Shell::NIM_DELETE;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, FindWindowW, HICON, IsWindow, KillTimer, PostQuitMessage,
    PostThreadMessageW, SMTO_ABORTIFHUNG, SMTO_NORMAL, SendMessageTimeoutW, WM_CLOSE, WM_COPYDATA,
    WM_NCDESTROY, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::click::PROXY_NOTIFY_SEQ;
use super::super::core::decode_tray_hicon_frame;
use super::super::types::{
    COPYDATA_TRAY_GET_RECT, COPYDATA_TRAY_NOTIFY, NIF_ICON_FLAG, TRAY_PROXY_TOPMOST_TIMER_ID,
    WM_TRAY_DRAIN_PROXY, explorer_tray_is_rendering,
};
use super::events::{PendingProxyEvent, TrayProxyWindowData};
use super::window::{
    ACTIVE_PROXY_TRAY_HWND, IS_TRAY_PROXY_THREAD, borrow_tray_proxy_data,
    reassert_tray_proxy_topmost, take_tray_proxy_data,
};
use super::wire::{
    ParsedShellTrayEvent, explorer_copydata_timeout_ms, explorer_tray_notify_timeout_ms,
    lookup_proxy_screen_rect, parse_notify_icon_rect_query, parse_shell_tray_copydata,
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

unsafe fn forward_copydata_to_explorer_with_timeout(
    wparam: WPARAM,
    cds: &COPYDATASTRUCT,
    timeout_ms: u32,
) -> (LRESULT, bool) {
    if timeout_ms == 0 {
        return (
            LRESULT(if cds.dwData == COPYDATA_TRAY_NOTIFY {
                1
            } else {
                0
            }),
            false,
        );
    }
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
    let timeout_ms = explorer_copydata_timeout_ms(cds.dwData);
    unsafe { forward_copydata_to_explorer_with_timeout(wparam, cds, timeout_ms).0 }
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
    ev: ParsedShellTrayEvent,
) -> LRESULT {
    PROXY_NOTIFY_SEQ.fetch_add(1, Ordering::AcqRel);
    let is_delete = ev.dw_message == NIM_DELETE.0;
    let fwd_timeout_ms =
        explorer_tray_notify_timeout_ms(ev.dw_message, explorer_tray_is_rendering());

    if data.tap_active.load(Ordering::Acquire) {
        let (fwd_res, delivered) = unsafe {
            forward_copydata_to_explorer_with_timeout(wparam, cds, fwd_timeout_ms)
        };
        if delivered {
            return if fwd_res.0 != 0 { fwd_res } else { LRESULT(1) };
        }
    }

    // Decode HICON only for non-delete messages that carry `NIF_ICON`, while the
    // caller's `Shell_NotifyIconW` is still in flight and its `HICON` is alive.
    // NEVER call `resolve_exe_path_for_hwnd`, NEVER lock `TrayState`, and NEVER run
    // `rebuild_and_commit` on this synchronous `WM_COPYDATA` hot path.
    let decoded_frame = if !is_delete && (ev.flags & NIF_ICON_FLAG) != 0 {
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

    let (mut explorer_res, _) = unsafe {
        forward_copydata_to_explorer_with_timeout(wparam, cds, fwd_timeout_ms)
    };
    let caller_valid = is_delete
        || (ev.hwnd != 0
            && unsafe { IsWindow(Some(HWND(ev.hwnd as *mut c_void))) }.as_bool())
        || ev.guid.is_some();
    if explorer_res.0 == 0 && caller_valid {
        explorer_res = LRESULT(1);
    }
    let explorer_accepted = explorer_res.0 != 0;

    // Hard real-time bounded enqueue + async wakeup of the background `TrayTracker` thread.
    const MAX_PENDING_PROXY_EVENTS: usize = 512;
    {
        let mut queue = data.pending.lock().unwrap_or_else(|e| e.into_inner());
        if queue.len() >= MAX_PENDING_PROXY_EVENTS {
            if let Some(idx) = queue
                .iter()
                .position(|p| p.ev.dw_message != NIM_DELETE.0)
            {
                queue.remove(idx);
            } else {
                queue.remove(0);
            }
        }
        queue.push(PendingProxyEvent {
            ev,
            decoded_frame,
            explorer_accepted,
        });
    }
    if data.tracker_tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(
                data.tracker_tid,
                WM_TRAY_DRAIN_PROXY,
                WPARAM(0),
                LPARAM(0),
            );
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
        return unsafe { handle_proxy_tray_notify_copydata(&data, wparam, cds, ev) };
    }

    unsafe { forward_copydata_to_explorer(wparam, cds) }
}

pub(in crate::tray) unsafe extern "system" fn tray_proxy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(LRESULT(0))
}
