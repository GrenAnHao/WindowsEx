//! Verified tray callback/version cache, forwarded/rect-query target tables, UIPI message-filter
//! probe, and owner menu-mode / custom-popup activation helpers.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::AtomicU64;
use std::sync::{Mutex, OnceLock, RwLock};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::PROCESS_QUERY_INFORMATION;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GUITHREADINFO, GUI_INMENUMODE, GUI_POPUPMENUMODE,
    GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsWindow, PostMessageW,
    RegisterWindowMessageW, SetForegroundWindow, WM_MOUSEMOVE, WM_USER,
};
use windows::core::w;

use crate::raii::OwnedHandle;

use super::super::types::{
    AWT_TRAY_CALLBACK_MSG, CHROMIUM_TRAY_CALLBACK_MSG, DEFAULT_TRAY_CALLBACK_MSG,
    ELECTRON_TRAY_CALLBACK_MSG, QT_TRAY_CALLBACK_MSG, SCITER_TRAY_CALLBACK_MSG,
    TAO_TRAY_CALLBACK_MSG, TrayIconEntry, WINFORMS_TRAY_CALLBACK_MSG,
};

/// Monotonic counter incremented whenever our `Shell_TrayWnd` proxy observes a `WM_COPYDATA`
/// `COPYDATA_TRAY_NOTIFY` event so click escalation knows whether an app handled `WM_LBUTTONUP`
/// silently by updating its tray icon or tooltip (`NIM_MODIFY`).
pub(in crate::tray) static PROXY_NOTIFY_SEQ: AtomicU64 = AtomicU64::new(0);

type VerifiedTrayCallbackMap = HashMap<String, (u32, u32, bool)>;

/// Authoritative `(callback_message, version, version_verified)` table observed from live
/// `Shell_NotifyIconW` (`WM_COPYDATA` proxy), `ToolbarWindow32` `TRAYDATA`, or proven escalation.
pub(in crate::tray) fn verified_tray_callbacks() -> &'static RwLock<VerifiedTrayCallbackMap> {
    static TABLE: OnceLock<RwLock<VerifiedTrayCallbackMap>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn learned_rect_query_owners() -> &'static RwLock<HashMap<String, (isize, u32)>> {
    static TABLE: OnceLock<RwLock<HashMap<String, (isize, u32)>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(in crate::tray) fn record_learned_rect_query_owner(id: &str, hwnd: isize, uid: u32) {
    if id.is_empty() || hwnd == 0 {
        return;
    }
    if let Ok(mut guard) = learned_rect_query_owners().write() {
        guard.insert(id.to_string(), (hwnd, uid));
    }
}

pub(in crate::tray) fn lookup_learned_rect_query_owner(id: &str) -> Option<(isize, u32)> {
    let pair = learned_rect_query_owners().read().ok()?.get(id).copied()?;
    (pair.0 != 0 && unsafe { IsWindow(Some(HWND(pair.0 as *mut c_void))) }.as_bool())
        .then_some(pair)
}

/// `callback HWND -> tray entry id` for every icon we actually forwarded hover / click messages to,
/// so `Shell_NotifyIconGetRect` queries from that `HWND` resolve to the right MenuBar slot even when
/// the entry was discovered via `NotifyIconSettings` (no live `NIM_ADD` seen by our proxy).
fn forwarded_tray_targets() -> &'static RwLock<HashMap<isize, String>> {
    static TABLE: OnceLock<RwLock<HashMap<isize, String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(super) fn record_forwarded_tray_target(hwnd: isize, id: &str) {
    if hwnd == 0 || id.is_empty() {
        return;
    }
    if let Ok(mut guard) = forwarded_tray_targets().write() {
        if guard.get(&hwnd).is_some_and(|known| known == id) {
            return;
        }
        if guard.len() >= 64 {
            guard.retain(|&h, _| unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool());
        }
        guard.insert(hwnd, id.to_string());
    }
}

pub(in crate::tray) fn lookup_forwarded_tray_target(hwnd: isize) -> Option<String> {
    forwarded_tray_targets().read().ok()?.get(&hwnd).cloned()
}

pub(in crate::tray) fn record_verified_tray_callback(
    id: &str,
    hwnd: isize,
    uid: u32,
    callback_message: u32,
    version: u32,
    version_verified: bool,
) {
    if callback_message == 0 {
        return;
    }
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        let (prev_ver, prev_ver_ok) = guard.get(id).map_or((0, false), |&(_, v, ok)| (v, ok));
        let eff_ver = if version != 0 || version_verified {
            version
        } else {
            prev_ver
        };
        let eff_ok = version_verified || prev_ver_ok;
        guard.insert(id.to_string(), (callback_message, eff_ver, eff_ok));
        if hwnd != 0 {
            let hw_key = format!("hwnd:{hwnd:#x}:uid:{uid}");
            let (prev_hw_ver, prev_hw_ok) =
                guard.get(&hw_key).map_or((0, false), |&(_, v, ok)| (v, ok));
            guard.insert(
                hw_key,
                (
                    callback_message,
                    if version != 0 || version_verified {
                        version
                    } else {
                        prev_hw_ver
                    },
                    version_verified || prev_hw_ok,
                ),
            );
        }
    }
}

/// Binds an authoritatively observed `uVersion` (`NIM_SETVERSION`) to the callback that is
/// ALREADY verified for `entry`. `NIM_SETVERSION` carries no `uCallbackMessage`, so a version may
/// never promote a callback guess into a "verified" entry: when nothing is verified yet this is a
/// no-op and returns `false`.
pub(in crate::tray) fn attach_version_to_verified_callback(
    entry: &TrayIconEntry,
    version: u32,
) -> bool {
    let Some((callback_message, _, _)) = lookup_verified_tray_callback(entry) else {
        return false;
    };
    record_verified_tray_callback(
        &entry.id,
        entry.hwnd,
        entry.uid,
        callback_message,
        version,
        true,
    );
    true
}

pub(in crate::tray) fn lookup_verified_tray_callback(
    item: &TrayIconEntry,
) -> Option<(u32, u32, bool)> {
    let guard = verified_tray_callbacks().read().ok()?;
    if let Some(&triple) = guard.get(&item.id) {
        return Some(triple);
    }
    if item.hwnd != 0 {
        let hw_key = format!("hwnd:{:#x}:uid:{}", item.hwnd, item.uid);
        if let Some(&triple) = guard.get(&hw_key) {
            return Some(triple);
        }
    }
    None
}

fn parse_hwnd_token_prefix(tok: &str) -> Option<isize> {
    let rest = tok.strip_prefix("hwnd:")?;
    let (hex_part, _) = rest.split_once(":uid:")?;
    let hex = hex_part
        .strip_prefix("0x")
        .or_else(|| hex_part.strip_prefix("0X"))
        .unwrap_or(hex_part);
    usize::from_str_radix(hex, 16).ok().map(|v| v as isize)
}

pub(in crate::tray) fn is_hwnd_token_alive(tok: &str) -> bool {
    let Some(hwnd) = parse_hwnd_token_prefix(tok) else {
        return true;
    };
    hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
}

pub(in crate::tray) fn prune_verified_tray_callbacks(live_ids: &HashSet<String>) {
    if let Ok(mut guard) = verified_tray_callbacks().write() {
        let over_cap = guard.len() > 64;
        guard.retain(|k, _| {
            if k.starts_with("hwnd:") {
                is_hwnd_token_alive(k)
            } else if over_cap {
                live_ids.contains(k)
            } else {
                true
            }
        });
    }
    if let Ok(mut learned) = learned_rect_query_owners().write() {
        learned.retain(|id, &mut (raw, _)| {
            live_ids.contains(id)
                && raw != 0
                && unsafe { IsWindow(Some(HWND(raw as *mut c_void))) }.as_bool()
        });
    }
}

/// Activates a custom (non-`#32768`, non-main-window) tray popup so it receives deactivation when
/// the user clicks elsewhere (Qt / Electron / CEF menus close on `WM_ACTIVATE(WA_INACTIVE)`),
/// without `AttachThreadInput`.
pub(in crate::tray) fn activate_custom_tray_popup(hwnd: HWND, pid: u32) {
    unsafe {
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        if GetForegroundWindow() != hwnd {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

/// Returns `true` while the GUI thread owning `owner_hwnd` sits inside a native menu modal loop
/// (`TrackPopupMenu[Ex]`), i.e. a `#32768` context menu for this tray icon is open — a far more
/// reliable signal than window enumeration timing for classic Win32 tray apps.
pub(in crate::tray) fn tray_owner_thread_in_menu_mode(owner_hwnd: isize) -> bool {
    if owner_hwnd == 0 {
        return false;
    }
    let h = HWND(owner_hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(h)) }.as_bool() {
        return false;
    }
    let tid = unsafe { GetWindowThreadProcessId(h, None) };
    if tid == 0 {
        return false;
    }
    let mut gti = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetGUIThreadInfo(tid, &mut gti) }.is_ok()
        && ((gti.flags.0 & (GUI_INMENUMODE.0 | GUI_POPUPMENUMODE.0)) != 0
            || !gti.hwndMenuOwner.0.is_null())
}

/// Returns `true` when `pid` runs at a higher integrity level (e.g. elevated Administrator)
/// where cross-process `PostMessageW(WM_USER + ...)` from a Medium-IL process is blocked by UIPI.
pub(super) fn is_pid_uipi_restricted(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match OwnedHandle::open_process(PROCESS_QUERY_INFORMATION, false, pid) {
        Ok(_guard) => false,
        Err(_) => true,
    }
}

/// For a UIPI-isolated (elevated, High-IL) tray owner window, discovers its real `uCallbackMessage`
/// using the window's message filter as an oracle: `shell32!Shell_NotifyIconW` (running inside the
/// elevated app) whitelists exactly the icon's callback message via `ChangeWindowMessageFilterEx` so
/// Explorer can deliver tray input, while every other `WM_USER`/`WM_APP` message from our Medium-IL
/// process fails with `ERROR_ACCESS_DENIED`. The probe payload is a benign legacy `WM_MOUSEMOVE`
/// notification (`wParam = uID`). Results (including misses) are cached per `HWND`.
pub(super) fn probe_uipi_tray_callback(hwnd: HWND, uid: u32) -> Option<u32> {
    static CACHE: OnceLock<Mutex<HashMap<isize, Option<u32>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = hwnd.0 as isize;
    if let Some(hit) = cache.lock().ok().and_then(|g| g.get(&key).copied()) {
        return hit;
    }
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    // Only scan when the window really is UIPI-isolated: a private registered message the app has
    // never heard of must be rejected; otherwise posting guesses could trigger unrelated app logic.
    let private_probe = unsafe { RegisterWindowMessageW(w!("RuneMacShell.TrayUipiProbe")) };
    if private_probe == 0
        || !matches!(
            unsafe { PostMessageW(Some(hwnd), private_probe, WPARAM(0), LPARAM(0)) },
            Err(ref e) if e.code() == ERROR_ACCESS_DENIED.into()
        )
    {
        return None;
    }
    let known = [
        TAO_TRAY_CALLBACK_MSG,
        DEFAULT_TRAY_CALLBACK_MSG,
        CHROMIUM_TRAY_CALLBACK_MSG,
        QT_TRAY_CALLBACK_MSG,
        ELECTRON_TRAY_CALLBACK_MSG,
        WINFORMS_TRAY_CALLBACK_MSG,
        AWT_TRAY_CALLBACK_MSG,
        SCITER_TRAY_CALLBACK_MSG,
    ];
    let mut found = None;
    'scan: for msg in known.into_iter().chain(WM_USER..0xC000) {
        let posted = unsafe {
            PostMessageW(Some(hwnd), msg, WPARAM(uid as usize), LPARAM(WM_MOUSEMOVE as isize))
        };
        match posted {
            Ok(()) => {
                found = Some(msg);
                break 'scan;
            }
            Err(err) if err.code() == ERROR_ACCESS_DENIED.into() => {}
            Err(_) => break 'scan,
        }
    }
    crate::logger::log_info(format!(
        "tray UIPI callback probe hwnd=0x{key:x} uid={uid} -> {found:?}"
    ));
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 64 {
            guard.retain(|&h, _| unsafe { IsWindow(Some(HWND(h as *mut c_void))) }.as_bool());
        }
        guard.insert(key, found);
    }
    found
}
