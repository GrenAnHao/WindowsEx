use std::ffi::c_void;
use std::path::Path;
use std::sync::{Arc, RwLock};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{NIM_DELETE, NIM_SETVERSION};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::GUID;

use crate::window_tracker::{ScreenRectPx, normalize_path_key};

use super::super::click::{
    lookup_forwarded_tray_target, lookup_recent_click_anchor_rect, record_learned_rect_query_owner,
};
use super::super::enumerate::sanitize_tray_tooltip;
use super::super::state::{ProxyRectIdentity, format_guid};
use super::super::types::{
    COPYDATA_APPBAR, NIF_GUID_FLAG, NIF_TIP_FLAG, SHELL_TRAY_DATA_SIGNATURE,
    TrayScreenRectMap, classify_explorer_allowlisted_guid,
};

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

pub(in crate::tray) fn resolve_exe_path_for_hwnd(hwnd: isize) -> String {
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
pub(in crate::tray) fn is_excluded_proxy_exe(exe_path: &str, guid_opt: Option<&str>) -> bool {
    let fname = Path::new(exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if crate::tray::is_self_shell_exe(&fname) {
        return true;
    }
    match fname.as_str() {
        "explorer.exe" => classify_explorer_allowlisted_guid(guid_opt).is_none(),
        _ => false,
    }
}

pub(in crate::tray) fn lookup_proxy_screen_rect(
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
            // Fast zero-`OpenProcess` fallback by owning PID first, falling back to normalized
            // executable path only for `COPYDATA_TRAY_GET_RECT` when an unbound NIS row has `pid == 0`.
            if query.hwnd == 0 {
                return None;
            }
            let mut query_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(
                    HWND(query.hwnd as *mut c_void),
                    Some(&mut query_pid),
                );
            }
            if query_pid != 0
                && let Some(matched) = ids
                    .iter()
                    .find(|item| item.hwnd == 0 && item.pid == query_pid)
                    .or_else(|| ids.iter().find(|item| item.pid == query_pid))
            {
                if matched.hwnd == 0 {
                    record_learned_rect_query_owner(&matched.id, query.hwnd, query.uid);
                }
                return Some(matched.id.clone());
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

/// Bounded Explorer forwarding timeout for generic `WM_COPYDATA` messages.
#[inline]
pub(in crate::tray) fn explorer_copydata_timeout_ms(dw_data: usize) -> u32 {
    if dw_data == COPYDATA_APPBAR {
        100
    } else {
        40
    }
}

/// Hard real-time timeout policy for forwarding `COPYDATA_TRAY_NOTIFY` to Explorer.
///
/// - When Explorer's native tray is hidden or absent (`!explorer_rendering`), returns `0` so the
///   proxy NEVER stalls exiting or busy UI threads waiting on a hidden/non-rendering Explorer.
/// - Even while Explorer's tray is visible (e.g. explicit tests), `NIM_DELETE` is capped at
///   `15 ms` (never `200 ms` / `1000 ms`) and other notify messages at `40 ms`.
#[inline]
pub(in crate::tray) fn explorer_tray_notify_timeout_ms(
    dw_message: u32,
    explorer_rendering: bool,
) -> u32 {
    if !explorer_rendering {
        return 0;
    }
    if dw_message == NIM_DELETE.0 {
        15
    } else {
        40
    }
}
