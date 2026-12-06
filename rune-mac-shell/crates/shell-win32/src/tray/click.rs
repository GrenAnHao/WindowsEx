use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Threading::{GetCurrentProcessId, PROCESS_QUERY_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
use windows::Win32::UI::Shell::{NIN_SELECT, NOTIFYICON_VERSION_4};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, GUITHREADINFO, GUI_INMENUMODE, GUI_POPUPMENUMODE, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW, RegisterWindowMessageW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetCursorPos, SetForegroundWindow, SetWindowPos, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER, WS_EX_TOPMOST};
use windows::core::w;
use crate::raii::OwnedHandle;
use crate::window_tracker::{ScreenRectPx, WindowFilterInput, focus_window_hwnd, is_taskbar_eligible_window};
use crate::{Result, ShellWin32Error};

use super::core::{probe_toolbar_metadata, relay_tray_click_via_explorer_toolbar};
use super::enumerate::{classify_tray_helper_window_meta, collect_process_windows, is_plumbing_window_class, probe_notify_icon_hwnd_rect, read_hwnd_class, resolve_owner_from_candidates, snapshot_running_processes};
use super::popup_guard::{arm_tray_menu_menubar_align, cancel_active_tray_popup_guard, cancel_previous_tray_menu_owner, collect_tray_entry_tree_pids, enumerate_live_tray_popups_filtered, force_grant_tray_foreground, post_click_popup_stabilizer_burst, probe_unknown_tray_version_with_v4_packing, query_monitor_bounds_near, record_tray_menu_owner, restore_foreground_after_silent_tray_handoff, set_window_pos_topmost_with_foreground_rights, snapshot_tray_visible_hwnds_with_pids, stabilize_tray_popups_with_pids};
use super::proxy::{ACTIVE_PROXY_TRAY_HWND, broadcast_taskbar_created};
use super::types::{AWT_TRAY_CALLBACK_MSG, CHROMIUM_TRAY_CALLBACK_MSG, DEFAULT_TRAY_CALLBACK_MSG, ELECTRON_TRAY_CALLBACK_MSG, ExplorerAllowlistedTrayGuid, NIN_POPUPCLOSE, NIN_POPUPOPEN, NOTIFYICON_VERSION_3, QT_TRAY_CALLBACK_MSG, SCITER_TRAY_CALLBACK_MSG, TAO_TRAY_CALLBACK_MSG, TRAY_HOVER_THROTTLE_MS, TrayClickKind, TrayClickOutcome, TrayIconEntry, TrayPackedMessage, TrayScreenRectMap, WINFORMS_TRAY_CALLBACK_MSG, classify_explorer_allowlisted_guid, find_bluetooth_notification_area_hwnd, monotonic_ms_now, open_explorer_allowlisted_fallback, parse_guid_str, resolve_notify_icon_exe_path};
use super::uia::{normalized_exe_label_key, should_fallback_explorer_bluetooth_after_post, try_invoke_tray_icon_uia};
#[cfg(test)]
use super::uia::{TRAY_LABELS_LOADED, learned_overflow_tray_labels, learned_tray_labels_by_exe};

// ---------------------------------------------------------------------------
// Tray Message Packing & Click Forwarding
// ---------------------------------------------------------------------------

#[inline]
pub(super) fn make_dword(low: u16, high: u16) -> u32 {
    ((high as u32) << 16) | (low as u32)
}

/// Packs `(wParam, lParam)` for a single Windows Shell tray callback message according to the
/// dual protocol:
/// - **Version 4 protocol (exactly `item.version == NOTIFYICON_VERSION_4`)**:
///   `wParam = MAKEWPARAM(screen_pt_phys.0, screen_pt_phys.1)`
///   `lParam = MAKELPARAM(msg, item.uid)`
/// - **Legacy / v0–v3 protocol (every other value)**:
///   `wParam = item.uid as usize`
///   `lParam = msg as isize`
///
/// The equality test is deliberately exact: `NOTIFYICONDATAW` stores `uVersion` in a union with
/// the balloon `uTimeout`, so a value such as `5000` / `10000` can leak into the field. Any value
/// other than `4` MUST fall back to the legacy layout (never a `>= 4` range test).
#[inline]
pub fn pack_tray_params(
    item: &TrayIconEntry,
    msg: u32,
    screen_pt_phys: (i32, i32),
) -> (usize, isize) {
    if item.version == NOTIFYICON_VERSION_4 {
        let x16 = (screen_pt_phys.0 as i16) as u16;
        let y16 = (screen_pt_phys.1 as i16) as u16;
        let wparam = make_dword(x16, y16) as usize;
        let uid16 = (item.uid & 0xFFFF) as u16;
        let lparam = make_dword((msg & 0xFFFF) as u16, uid16) as usize as isize;
        (wparam, lparam)
    } else {
        (item.uid as usize, msg as isize)
    }
}

/// Monotonic counter incremented whenever our `Shell_TrayWnd` proxy observes a `WM_COPYDATA`
/// `COPYDATA_TRAY_NOTIFY` event so click escalation knows whether an app handled `WM_LBUTTONUP`
/// silently by updating its tray icon or tooltip (`NIM_MODIFY`).
pub(super) static PROXY_NOTIFY_SEQ: AtomicU64 = AtomicU64::new(0);

type VerifiedTrayCallbackMap = HashMap<String, (u32, u32, bool)>;

/// Authoritative `(callback_message, version, version_verified)` table observed from live
/// `Shell_NotifyIconW` (`WM_COPYDATA` proxy), `ToolbarWindow32` `TRAYDATA`, or proven escalation.
pub(super) fn verified_tray_callbacks() -> &'static RwLock<VerifiedTrayCallbackMap> {
    static TABLE: OnceLock<RwLock<VerifiedTrayCallbackMap>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn learned_rect_query_owners() -> &'static RwLock<HashMap<String, (isize, u32)>> {
    static TABLE: OnceLock<RwLock<HashMap<String, (isize, u32)>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(super) fn record_learned_rect_query_owner(id: &str, hwnd: isize, uid: u32) {
    if id.is_empty() || hwnd == 0 {
        return;
    }
    if let Ok(mut guard) = learned_rect_query_owners().write() {
        guard.insert(id.to_string(), (hwnd, uid));
    }
}

pub(super) fn lookup_learned_rect_query_owner(id: &str) -> Option<(isize, u32)> {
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

fn record_forwarded_tray_target(hwnd: isize, id: &str) {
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

pub(super) fn lookup_forwarded_tray_target(hwnd: isize) -> Option<String> {
    forwarded_tray_targets().read().ok()?.get(&hwnd).cloned()
}

pub(super) fn record_verified_tray_callback(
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
pub(super) fn attach_version_to_verified_callback(entry: &TrayIconEntry, version: u32) -> bool {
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

pub(super) fn lookup_verified_tray_callback(item: &TrayIconEntry) -> Option<(u32, u32, bool)> {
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

pub(super) fn is_hwnd_token_alive(tok: &str) -> bool {
    let Some(hwnd) = parse_hwnd_token_prefix(tok) else {
        return true;
    };
    hwnd != 0 && unsafe { IsWindow(Some(HWND(hwnd as *mut c_void))) }.as_bool()
}

pub(super) fn prune_verified_tray_callbacks(live_ids: &HashSet<String>) {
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

/// Effective `uCallbackMessage` every tray event is delivered through (never `0`).
#[inline]
pub fn tray_effective_callback_message(item: &TrayIconEntry) -> u32 {
    if item.callback_message != 0 {
        item.callback_message
    } else {
        DEFAULT_TRAY_CALLBACK_MSG
    }
}

/// `true` only for the exact `NOTIFYICON_VERSION_4` (`4`) protocol. `uVersion` shares a union
/// with the balloon `uTimeout` in `NOTIFYICONDATAW`, so polluted values such as `5000` or
/// `10000` must be treated as legacy — hence an exact equality test, never `>= 4`.
#[inline]
pub const fn tray_uses_v4_protocol(u_version: u32) -> bool {
    u_version == NOTIFYICON_VERSION_4
}

/// Collapses any `uVersion` reading onto the strict protocol set `{0, 3, 4}`: `3` and `4` are
/// kept, every other value (including `uTimeout` pollution such as `5000` / `10000`) becomes `0`.
#[inline]
pub const fn normalize_tray_protocol_version(u_version: u32) -> u32 {
    match u_version {
        NOTIFYICON_VERSION_3 | NOTIFYICON_VERSION_4 => u_version,
        _ => 0,
    }
}

/// `true` only for the exact `NOTIFYICON_VERSION` (`3`) protocol, which adds `NIN_SELECT` /
/// `WM_CONTEXTMENU` notifications on top of the legacy button events.
#[inline]
pub const fn tray_uses_v3_protocol(u_version: u32) -> bool {
    u_version == NOTIFYICON_VERSION_3
}

/// Event ids (carried in `lParam`, or in `LOWORD(lParam)` for `NOTIFYICON_VERSION_4`) of the
/// exact Windows Shell tray notification sequence for `kind`.
///
/// * `LeftClick`: `WM_LBUTTONDOWN -> WM_LBUTTONUP`, plus `NIN_SELECT` for `uVersion == 3 | 4`.
/// * `DoubleClick`: `WM_LBUTTONDBLCLK -> WM_LBUTTONUP`.
/// * `RightClick`: `WM_RBUTTONDOWN -> WM_RBUTTONUP`, plus `WM_CONTEXTMENU` for `uVersion == 3 | 4`.
///
/// There is deliberately **no** `WM_MOUSEMOVE` (hover is forwarded separately by
/// `forward_tray_hover_move`) and **no** genuine `WM_CONTEXTMENU (0x007B)` window message: every
/// event — including `WM_CONTEXTMENU` and `NIN_SELECT` — is delivered **through
/// `item.u_callback_message`** exactly like `explorer.exe` does.
pub fn tray_click_event_sequence(item: &TrayIconEntry, kind: TrayClickKind) -> Vec<u32> {
    let v3 = tray_uses_v3_protocol(item.version);
    let v4 = tray_uses_v4_protocol(item.version);
    match kind {
        TrayClickKind::LeftClick => {
            let mut seq = vec![WM_LBUTTONDOWN, WM_LBUTTONUP];
            if v3 || v4 {
                seq.push(NIN_SELECT);
            }
            seq
        }
        TrayClickKind::DoubleClick => vec![WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        TrayClickKind::RightClick => {
            let mut seq = vec![WM_RBUTTONDOWN, WM_RBUTTONUP];
            if v3 || v4 {
                seq.push(WM_CONTEXTMENU);
            }
            seq
        }
    }
}

/// Packs the exact Windows Shell tray notification message sequence for `kind`.
///
/// **Every** packed message has `message == item.u_callback_message` (the `Msg` argument of
/// `PostMessageW(owner_hwnd, Msg, wParam, lParam)`). The mouse event id travels inside
/// `lParam`; `anchor_pt_phys` (the physical-pixel click anchor from
/// [`compute_tray_click_anchor_pt_phys`]) is only packed for `NOTIFYICON_VERSION_4`:
/// - `uVersion == 4`: `wParam = MAKEWPARAM(anchor_x, anchor_y)`, `lParam = MAKELPARAM(event, uid)`.
/// - any other value (`0`, `3`, or a `uTimeout`-polluted number): `wParam = uid`, `lParam = event`.
///
/// `cursor_pt_phys` is accepted for API compatibility and is not packed (clicks carry button
/// events only; hover `WM_MOUSEMOVE` is a separate stream).
pub fn pack_tray_click_messages_with_anchor(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
) -> Vec<TrayPackedMessage> {
    let _ = cursor_pt_phys;
    let cb_msg = tray_effective_callback_message(item);
    tray_click_event_sequence(item, kind)
        .into_iter()
        .map(|ev| {
            let (wparam, lparam) = pack_tray_params(item, ev, anchor_pt_phys);
            TrayPackedMessage {
                message: cb_msg,
                wparam,
                lparam,
            }
        })
        .collect()
}

/// Computes the canonical physical-pixel popup anchor `(center_x, bottom_y)` directly beneath a
/// MenuBar tray icon rect (clamping `bottom_y` to `menubar_rect_px.bottom` when provided). Used
/// for hover flyout anchors (`NIN_POPUPOPEN`).
#[inline]
pub fn compute_tray_anchor_pt_phys(
    icon_rect_px: ScreenRectPx,
    menubar_rect_px: Option<ScreenRectPx>,
) -> (i32, i32) {
    let center_x = (icon_rect_px.left + icon_rect_px.right) / 2;
    let bottom_y = menubar_rect_px
        .filter(|r| !r.is_empty())
        .map(|r| r.bottom)
        .unwrap_or(icon_rect_px.bottom);
    (center_x, bottom_y)
}

/// Computes the physical-pixel **click** anchor for the tray callback protocol:
/// `anchor_x = (icon_phys_rect.left + icon_phys_rect.right) / 2`,
/// `anchor_y = menubar_phys_rect.bottom` — aligned to the exact bottom edge of the MenuBar so
/// every native `#32768` menu / flyout opens flush beneath the bar (falling back to the icon's own
/// bottom edge when no MenuBar rect is known). All values are physical screen pixels — never DIP.
#[inline]
pub fn compute_tray_click_anchor_pt_phys(
    icon_rect_px: ScreenRectPx,
    menubar_rect_px: Option<ScreenRectPx>,
) -> (i32, i32) {
    compute_tray_anchor_pt_phys(icon_rect_px, menubar_rect_px)
}

/// Exact physical-pixel center of a non-empty MenuBar tray icon rect (the point the physical
/// cursor is pinned to before forwarding a click).
#[inline]
pub fn tray_icon_center_pt_phys(icon_rect_px: Option<ScreenRectPx>) -> Option<(i32, i32)> {
    let r = icon_rect_px.filter(|r| !r.is_empty())?;
    Some(((r.left + r.right) / 2, (r.top + r.bottom) / 2))
}

/// Pure decision: returns the physical position the cursor must be pinned to when it currently
/// sits **outside** the clicked icon rect (fast swipe-through, keyboard / programmatic trigger),
/// so legacy apps reading `GetCursorPos()` on `WM_RBUTTONUP` still land on the icon. `None` when
/// the cursor is already on the icon or no usable rect exists.
#[inline]
pub fn pinned_cursor_pos_for_tray_click(
    icon_rect_px: Option<ScreenRectPx>,
    cursor_pt_phys: (i32, i32),
    click_pt_phys: (i32, i32),
) -> Option<(i32, i32)> {
    let rect = icon_rect_px.filter(|r| !r.is_empty())?;
    if rect.contains_point(cursor_pt_phys.0, cursor_pt_phys.1) {
        None
    } else {
        Some(click_pt_phys)
    }
}

/// Synchronously ensures the physical cursor rests on the clicked tray icon (center) before any
/// click message leaves this process; no-op when it already does.
fn ensure_cursor_on_tray_icon(
    icon_rect_px: Option<ScreenRectPx>,
    click_pt_phys: (i32, i32),
) -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    let cursor = unsafe {
        let _ = GetCursorPos(&mut pt);
        (pt.x, pt.y)
    };
    let target = pinned_cursor_pos_for_tray_click(icon_rect_px, cursor, click_pt_phys)?;
    unsafe {
        let _ = SetCursorPos(target.0, target.1);
    }
    Some(target)
}

fn active_tray_screen_rects_slot() -> &'static RwLock<Weak<RwLock<TrayScreenRectMap>>> {
    static SLOT: OnceLock<RwLock<Weak<RwLock<TrayScreenRectMap>>>> = OnceLock::new();
    SLOT.get_or_init(|| RwLock::new(Weak::new()))
}

pub(super) fn register_active_tray_screen_rects(rects: &Arc<RwLock<TrayScreenRectMap>>) {
    if let Ok(mut slot) = active_tray_screen_rects_slot().write() {
        *slot = Arc::downgrade(rects);
    }
}

fn recent_click_anchor_rects() -> &'static RwLock<HashMap<String, ScreenRectPx>> {
    static TABLE: OnceLock<RwLock<HashMap<String, ScreenRectPx>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn synthesize_click_anchor_rect(
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) -> ScreenRectPx {
    if let Some(rect) = icon_rect_px
        && !rect.is_empty()
    {
        return rect;
    }
    if let Some(bar) = menubar_rect_px
        && !bar.is_empty()
    {
        return ScreenRectPx::new(anchor_pt_phys.0 - 12, bar.top, anchor_pt_phys.0 + 12, bar.bottom);
    }
    ScreenRectPx::new(
        anchor_pt_phys.0 - 12,
        (anchor_pt_phys.1 - 24).max(0),
        anchor_pt_phys.0 + 12,
        anchor_pt_phys.1.max(1),
    )
}

/// Mirrors the live MenuBar icon rect (or synthesized anchor rect) into the active
/// `Shell_NotifyIconGetRect` rect map BEFORE dispatching `PostMessageW`, releasing all locks
/// immediately so no mutex is ever held across cross-process Win32 IPC.
fn sync_tray_click_anchor_rect(
    item_id: &str,
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) {
    if item_id.is_empty() {
        return;
    }
    let rect = synthesize_click_anchor_rect(anchor_pt_phys, menubar_rect_px, icon_rect_px);
    if rect.is_empty() {
        return;
    }
    if let Ok(mut fallback) = recent_click_anchor_rects().write() {
        if fallback.len() >= 64 && !fallback.contains_key(item_id) {
            fallback.clear();
        }
        fallback.insert(item_id.to_string(), rect);
    }
    let active_rects = active_tray_screen_rects_slot()
        .read()
        .ok()
        .and_then(|weak| weak.upgrade());
    if let Some(rects_arc) = active_rects
        && let Ok(mut guard) = rects_arc.write()
    {
        guard.items.insert(item_id.to_string(), rect);
    }
}

pub(super) fn lookup_recent_click_anchor_rect(item_id: &str) -> Option<ScreenRectPx> {
    recent_click_anchor_rects().read().ok()?.get(item_id).copied()
}

/// Packs the exact Windows Shell tray notification message sequence for `kind` anchored at
/// physical screen coordinates `(cursor_x, cursor_y)` (used as both cursor and anchor).
///
/// Protocol rules (see [`tray_click_event_sequence`]):
/// - `LeftClick`: `WM_LBUTTONDOWN -> WM_LBUTTONUP`, plus `NIN_SELECT` when `item.version == 3 | 4`.
/// - `DoubleClick`: `WM_LBUTTONDBLCLK -> WM_LBUTTONUP`.
/// - `RightClick`: `WM_RBUTTONDOWN -> WM_RBUTTONUP`, plus `WM_CONTEXTMENU` (through the callback
///   message) when `item.version == 3 | 4`.
pub fn pack_tray_click_messages(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_x: i32,
    cursor_y: i32,
) -> Vec<TrayPackedMessage> {
    pack_tray_click_messages_with_anchor(item, kind, (cursor_x, cursor_y), (cursor_x, cursor_y))
}

static LAST_TRAY_HOVER: Mutex<Option<(String, Instant)>> = Mutex::new(None);
static LAST_TRAY_POPUP_OPENED: Mutex<Option<String>> = Mutex::new(None);

/// Resolves and validates a live non-self Win32 tray callback `HWND`, enriched [`TrayIconEntry`],
/// and whether `uVersion` was authoritatively verified from `WM_COPYDATA` or `ToolbarWindow32`.
fn resolve_tray_hover_target_entry(item: &TrayIconEntry) -> Option<(HWND, TrayIconEntry, bool)> {
    let mut effective = item.clone();
    if (effective.hwnd == 0
        || !unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool())
        && let Some((learned_hwnd, learned_uid)) = lookup_learned_rect_query_owner(&effective.id)
    {
        effective.hwnd = learned_hwnd;
        if effective.uid == 0 {
            effective.uid = learned_uid;
        }
    }

    let mut callback_verified = false;
    let mut version_verified = effective.version != 0;
    if let Some((v_cb, v_ver, v_ver_ok)) = lookup_verified_tray_callback(&effective) {
        effective.callback_message = v_cb;
        callback_verified = true;
        if v_ver != 0 || v_ver_ok {
            effective.version = v_ver;
        }
        version_verified |= v_ver_ok;
    }

    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if !hwnd_alive {
        let resolved_exe = resolve_notify_icon_exe_path(&effective.exe_name);
        if !resolved_exe.as_os_str().is_empty() {
            let pids = snapshot_running_processes().find_pids(&resolved_exe);
            if !pids.is_empty() {
                let pid_set: HashSet<u32> = pids.iter().copied().collect();
                let win_map = collect_process_windows(&pid_set);
                let parsed_guid = effective.guid.as_deref().and_then(parse_guid_str);
                let uid_probe = (effective.uid != 0).then_some(effective.uid);
                if let Some(found) =
                    resolve_owner_from_candidates(&pids, uid_probe, parsed_guid, &win_map)
                {
                    effective.hwnd = found.hwnd;
                    effective.uid = found.uid;
                    if effective.callback_message == 0 {
                        effective.callback_message = found.callback_message;
                    }
                    if effective.version == 0 && found.version != 0 {
                        effective.version = found.version;
                    }
                }
            }
        }
    }

    if effective.hwnd == 0 {
        return None;
    }
    let hwnd = HWND(effective.hwnd as *mut c_void);
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    if !callback_verified {
        if effective.uid == 0
            && let Some(verified_uid) = probe_notify_icon_hwnd_rect(hwnd, None)
        {
            effective.uid = verified_uid;
        }
        if let Some(meta) = probe_toolbar_metadata(effective.hwnd, effective.uid) {
            if meta.callback_message != 0 {
                effective.callback_message = meta.callback_message;
                callback_verified = true;
            }
            effective.version = meta.version;
            version_verified = true;
            if callback_verified {
                record_verified_tray_callback(
                    &effective.id,
                    effective.hwnd,
                    effective.uid,
                    effective.callback_message,
                    effective.version,
                    true,
                );
            }
        }
    }
    if effective.callback_message == 0 || effective.version == 0 {
        let cls = read_hwnd_class(hwnd);
        if let Some((_, cb_msg, def_ver, _)) =
            classify_tray_helper_window_meta(&cls, false, false, 0, 0)
        {
            if effective.callback_message == 0 {
                effective.callback_message = cb_msg;
            }
            if effective.version == 0 && def_ver != 0 {
                effective.version = def_ver;
            }
        }
    }
    let mut target_pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
    }
    if target_pid == 0 || target_pid == unsafe { GetCurrentProcessId() } {
        return None;
    }
    if !callback_verified
        && is_pid_uipi_restricted(target_pid)
        && let Some(cb) = probe_uipi_tray_callback(hwnd, effective.uid)
    {
        effective.callback_message = cb;
        record_verified_tray_callback(
            &effective.id,
            effective.hwnd,
            effective.uid,
            cb,
            effective.version,
            false,
        );
    }
    if effective.callback_message == 0 {
        return None;
    }
    record_forwarded_tray_target(effective.hwnd, &item.id);
    Some((hwnd, effective, version_verified))
}

/// Returns `true` when `item` resolves to a live cross-process tray callback `HWND` capable of
/// receiving `WM_MOUSEMOVE` / `NIN_POPUPOPEN` hover notifications.
pub fn can_receive_tray_hover(item: &TrayIconEntry) -> bool {
    resolve_tray_hover_target_entry(item).is_some()
}

/// Resolved Win32 process & owner-window identity for a hovered system tray icon, used to seed
/// [`crate::tray_popup_detector::ExternalTrayPopupDetector`] and
/// [`crate::window_tracker::set_tray_hover_winevent_watch`].
#[derive(Debug, Clone)]
pub struct TrayHoverOwnerContext {
    pub owner_pid: u32,
    pub owner_hwnd: isize,
    pub tree_pids: HashSet<u32>,
    pub effective_version: u32,
    pub version_verified: bool,
}

/// Resolves the live Win32 owner `HWND`, owning PID, expanded process-tree PIDs, and effective
/// `uVersion` for a [`TrayIconEntry`].
pub fn resolve_tray_hover_owner_context(item: &TrayIconEntry) -> Option<TrayHoverOwnerContext> {
    let (owner_hwnd, effective_entry, version_verified) =
        if let Some((hwnd, effective, verified)) = resolve_tray_hover_target_entry(item) {
            (hwnd.0 as isize, effective, verified)
        } else {
            (item.hwnd, item.clone(), item.version != 0)
        };

    let self_pid = unsafe { GetCurrentProcessId() };
    let mut owner_pid: u32 = 0;
    if owner_hwnd != 0 {
        let h = HWND(owner_hwnd as *mut c_void);
        if unsafe { IsWindow(Some(h)) }.as_bool() {
            unsafe {
                let _ = GetWindowThreadProcessId(h, Some(&mut owner_pid));
            }
        }
    }
    if owner_pid == self_pid {
        owner_pid = 0;
    }

    let mut tree_pids = collect_tray_entry_tree_pids(&effective_entry);
    if owner_pid != 0 {
        tree_pids.insert(owner_pid);
    } else if let Some(&first_pid) = tree_pids.iter().next() {
        owner_pid = first_pid;
    }

    if owner_pid == 0 && owner_hwnd == 0 && tree_pids.is_empty() {
        return None;
    }

    Some(TrayHoverOwnerContext {
        owner_pid,
        owner_hwnd,
        tree_pids,
        effective_version: effective_entry.version,
        version_verified,
    })
}

/// Unthrottled `t = 0 ms` forwarding of initial `WM_MOUSEMOVE` to a system tray icon owner `HWND`
/// upon entering the icon slot, guaranteeing the entry frame is never dropped by a previous icon's
/// `35 ms` micro-move throttle and resetting stale `LAST_TRAY_POPUP_OPENED` state for the upcoming
/// `t = 200 ms` `NIN_POPUPOPEN`.
pub fn forward_tray_hover_move_immediate(
    item: &TrayIconEntry,
    screen_pt_phys: (i32, i32),
) -> bool {
    let Some((hwnd, effective, _)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };

    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        *guard = Some((effective.id.clone(), Instant::now()));
    }
    if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock()
        && open_guard.as_deref() == Some(effective.id.as_str())
    {
        *open_guard = None;
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok()
}

/// Throttled forwarding of live `WM_MOUSEMOVE` to a system tray icon owner `HWND` as the pointer
/// enters and moves across a MenuBar tray slot (waking custom app hover flyout timers immediately
/// without prematurely firing `NIN_POPUPOPEN` during fast cursor sweeps).
pub fn forward_tray_hover_move(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    let Some((hwnd, effective, _)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };

    let now = Instant::now();
    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        if let Some((ref last_id, last_at)) = *guard
            && last_id == &effective.id
            && now.duration_since(last_at) < Duration::from_millis(TRAY_HOVER_THROTTLE_MS)
        {
            return true;
        }
        *guard = Some((effective.id.clone(), now));
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok()
}

/// Sends a fresh `WM_MOUSEMOVE` at `cursor_pt_phys` plus `NIN_POPUPOPEN` (`0x0406`) anchored at
/// `anchor_pt_phys` (for `NOTIFYICON_VERSION_4` icons AND already-running icons whose `uVersion`
/// was not observed via `WM_COPYDATA` / `ToolbarWindow32`) once hover dwell establishes.
pub fn forward_tray_hover_open(
    item: &TrayIconEntry,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
) -> bool {
    let Some((hwnd, effective, version_verified)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };

    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        *guard = Some((effective.id.clone(), Instant::now()));
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, cursor_pt_phys);
    let posted_move = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok();

    let try_popup_open = tray_uses_v4_protocol(effective.version)
        || (effective.version == 0 && !version_verified);
    if try_popup_open {
        let should_open = if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock() {
            if open_guard.as_deref() == Some(effective.id.as_str()) {
                false
            } else {
                *open_guard = Some(effective.id.clone());
                true
            }
        } else {
            true
        };
        if should_open {
            let mut v4_view = effective.clone();
            v4_view.version = NOTIFYICON_VERSION_4;
            let (wp_open, lp_open) = pack_tray_params(&v4_view, NIN_POPUPOPEN, anchor_pt_phys);
            let _ = unsafe {
                PostMessageW(
                    Some(hwnd),
                    effective.callback_message,
                    WPARAM(wp_open),
                    LPARAM(lp_open),
                )
            };
            if effective.version == 0 && effective.uid != 0 {
                let _ = unsafe {
                    PostMessageW(
                        Some(hwnd),
                        effective.callback_message,
                        WPARAM(effective.uid as usize),
                        LPARAM(NIN_POPUPOPEN as isize),
                    )
                };
            }
        }
    }
    posted_move
}

/// Throttled forwarding of `WM_MOUSEMOVE` (and `NIN_POPUPOPEN` for `NOTIFYICON_VERSION_4`) to a
/// system tray icon owner `HWND` via `PostMessageW` when the cursor hovers in the MenuBar.
pub fn forward_tray_hover(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    let Some((hwnd, effective, version_verified)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };

    let now = Instant::now();
    let mut entered_new_item = true;
    if let Ok(mut guard) = LAST_TRAY_HOVER.lock() {
        if let Some((ref last_id, last_at)) = *guard
            && last_id == &effective.id
        {
            entered_new_item = false;
            if now.duration_since(last_at) < Duration::from_millis(TRAY_HOVER_THROTTLE_MS) {
                return true;
            }
        }
        *guard = Some((effective.id.clone(), now));
    }

    let (wparam, lparam) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    let posted_move = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wparam),
            LPARAM(lparam),
        )
    }
    .is_ok();
    if entered_new_item
        && (tray_uses_v4_protocol(effective.version)
            || (effective.version == 0 && !version_verified))
    {
        if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock() {
            *open_guard = Some(effective.id.clone());
        }
        let mut v4_view = effective.clone();
        v4_view.version = NOTIFYICON_VERSION_4;
        let (wp_open, lp_open) = pack_tray_params(&v4_view, NIN_POPUPOPEN, screen_pt_phys);
        let _ = unsafe {
            PostMessageW(
                Some(hwnd),
                effective.callback_message,
                WPARAM(wp_open),
                LPARAM(lp_open),
            )
        };
    }
    posted_move
}

/// Sends outside-icon `WM_MOUSEMOVE` and `NIN_POPUPCLOSE` (`0x0407`) to a `NOTIFYICON_VERSION_4`
/// (or unverified-version) tray icon owner when the cursor leaves the hovered tray slot cleanly.
pub fn forward_tray_hover_leave(item: &TrayIconEntry, screen_pt_phys: (i32, i32)) -> bool {
    if let Ok(mut guard) = LAST_TRAY_HOVER.lock()
        && guard
            .as_ref()
            .is_some_and(|(last_id, _)| last_id == &item.id)
    {
        *guard = None;
    }
    if let Ok(mut open_guard) = LAST_TRAY_POPUP_OPENED.lock()
        && open_guard.as_deref() == Some(item.id.as_str())
    {
        *open_guard = None;
    }
    if item.version > 0 && item.version < NOTIFYICON_VERSION_4 {
        return false;
    }
    let Some((hwnd, effective, version_verified)) = resolve_tray_hover_target_entry(item) else {
        return false;
    };
    if effective.version > 0 && effective.version < NOTIFYICON_VERSION_4 {
        return false;
    }
    if effective.version == 0 && version_verified {
        return false;
    }
    let (wp_move, lp_move) = pack_tray_params(&effective, WM_MOUSEMOVE, screen_pt_phys);
    let _ = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wp_move),
            LPARAM(lp_move),
        )
    };
    let mut v4_view = effective.clone();
    v4_view.version = NOTIFYICON_VERSION_4;
    let (wp_close, lp_close) = pack_tray_params(&v4_view, NIN_POPUPCLOSE, screen_pt_phys);
    let ok = unsafe {
        PostMessageW(
            Some(hwnd),
            effective.callback_message,
            WPARAM(wp_close),
            LPARAM(lp_close),
        )
    }
    .is_ok();
    if effective.version == 0 && effective.uid != 0 {
        let _ = unsafe {
            PostMessageW(
                Some(hwnd),
                effective.callback_message,
                WPARAM(effective.uid as usize),
                LPARAM(NIN_POPUPCLOSE as isize),
            )
        };
    }
    ok
}

/// Minimum spacing between two on-demand `TaskbarCreated` re-registration broadcasts.
pub const TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS: u64 = 3_000;
/// How long a click waits for the application to re-register through the proxy after the broadcast.
pub const TRAY_ONDEMAND_REREGISTER_WAIT_MS: u64 = 800;

static LAST_ONDEMAND_REREGISTER_MS: AtomicU64 = AtomicU64::new(0);

/// On-demand version of WinRust's `announce()`: an application may have registered its icon with
/// Explorer's REAL `Shell_TrayWnd` (started while Explorer's tray was momentarily above our proxy,
/// or it never re-registered after the shell launched), so we never saw its `NIM_ADD` and know
/// neither its `uCallbackMessage` nor its `uVersion`. Re-broadcasting `TaskbarCreated` (which
/// pins the proxy to the top first, exactly like startup) makes every cooperating application
/// re-register through us, so the next lookup learns the exact protocol. Rate-limited, and only
/// while our proxy is live. Returns `true` when a broadcast was actually sent.
pub fn request_tray_apps_reregister_via_proxy(now_ms: u64) -> bool {
    if ACTIVE_PROXY_TRAY_HWND.load(Ordering::Acquire) == 0 {
        return false;
    }
    let last = LAST_ONDEMAND_REREGISTER_MS.load(Ordering::Acquire);
    if last != 0 && now_ms.saturating_sub(last) < TRAY_ONDEMAND_REREGISTER_MIN_INTERVAL_MS {
        return false;
    }
    if LAST_ONDEMAND_REREGISTER_MS
        .compare_exchange(last, now_ms, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    crate::logger::log_info(
        "tray click: callback unknown, re-broadcasting TaskbarCreated so apps re-register via the proxy",
    );
    broadcast_taskbar_created();
    true
}

/// Executables that ignored an on-demand `TaskbarCreated` broadcast (the application does not
/// re-register its icon when the taskbar restarts, e.g. Delphi / VCL tray agents such as
/// `xgTrayIcon.exe`). Persisted PER EXECUTABLE so the broadcast — and the tray reshuffle that
/// every re-registration causes — happens at most once in the history of an application; ever
/// after, such icons go straight to the Explorer-delivered path (~50 ms). A later proxy
/// registration that carries a callback removes the executable again (self-healing).
fn tray_reregister_useless_exes() -> &'static RwLock<HashSet<String>> {
    static TABLE: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashSet::new()))
}

static TRAY_REREGISTER_USELESS_LOADED: AtomicBool = AtomicBool::new(false);

fn tray_reregister_useless_file() -> Option<PathBuf> {
    tray_app_data_dir().map(|dir| dir.join("tray_reregister_useless.txt"))
}

fn load_persisted_tray_reregister_useless_once() {
    if TRAY_REREGISTER_USELESS_LOADED.swap(true, Ordering::AcqRel) {
        return;
    }
    let Some(path) = tray_reregister_useless_file() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    if let Ok(mut set) = tray_reregister_useless_exes().write() {
        for line in text.lines().map(str::trim) {
            if !line.is_empty() {
                set.insert(line.to_string());
            }
        }
    }
}

/// `true` when `exe` is known to ignore the on-demand `TaskbarCreated` broadcast.
pub(super) fn tray_reregister_known_useless(exe: &str) -> bool {
    load_persisted_tray_reregister_useless_once();
    let key = normalized_exe_label_key(exe);
    !key.is_empty()
        && tray_reregister_useless_exes()
            .read()
            .ok()
            .is_some_and(|set| set.contains(&key))
}

/// Remembers that `exe` ignored the last on-demand broadcast, and persists it.
pub(super) fn mark_tray_reregister_useless(exe: &str) {
    load_persisted_tray_reregister_useless_once();
    let key = normalized_exe_label_key(exe);
    if key.is_empty() {
        return;
    }
    let snapshot: Vec<String> = {
        let Ok(mut set) = tray_reregister_useless_exes().write() else {
            return;
        };
        if !set.insert(key.clone()) {
            return; // already remembered
        }
        if set.len() > 256 {
            set.clear();
            set.insert(key);
        }
        set.iter().cloned().collect()
    };
    crate::logger::log_info(format!(
        "tray re-registration useless for exe='{exe}' (ignores TaskbarCreated): persisted"
    ));
    write_tray_app_data_file_atomic(
        "tray_reregister_useless.txt",
        format_one_key_per_line(&snapshot),
    );
}

/// `exe` registered through our proxy with a real callback: it does cooperate — forget the memory.
pub(super) fn forget_tray_reregister_useless(exe: &str) {
    load_persisted_tray_reregister_useless_once();
    let key = normalized_exe_label_key(exe);
    if key.is_empty() {
        return;
    }
    let snapshot: Vec<String> = {
        let Ok(mut set) = tray_reregister_useless_exes().write() else {
            return;
        };
        if !set.remove(&key) {
            return;
        }
        set.iter().cloned().collect()
    };
    crate::logger::log_info(format!(
        "tray re-registration useful again for exe='{exe}': persisted memory dropped"
    ));
    write_tray_app_data_file_atomic(
        "tray_reregister_useless.txt",
        format_one_key_per_line(&snapshot),
    );
}

fn format_one_key_per_line(keys: &[String]) -> String {
    let mut out = String::new();
    for key in keys {
        out.push_str(key);
        out.push('\n');
    }
    out
}

/// `%APPDATA%\rune-mac-shell` — the shell's per-user data directory (overridable in tests).
pub(super) fn tray_app_data_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_APP_DATA_DIR.lock().ok().and_then(|guard| guard.clone()) {
        return Some(dir);
    }
    std::env::var_os("APPDATA").map(|appdata| PathBuf::from(appdata).join("rune-mac-shell"))
}

/// Replaces `%APPDATA%\rune-mac-shell\<name>` atomically (temp file + rename) off the caller's
/// thread, so a crash mid-write can never leave a half-written file behind.
pub(super) fn write_tray_app_data_file_atomic(name: &str, contents: String) {
    let Some(path) = tray_app_data_dir().map(|dir| dir.join(name)) else {
        return;
    };
    let _ = thread::Builder::new()
        .name("shell-win32-tray-appdata".into())
        .spawn(move || {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        });
}

#[cfg(test)]
pub(super) static TEST_APP_DATA_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Test-only: forget every persisted tray cache so the next access re-reads the files.
#[cfg(test)]
pub(super) fn reset_persisted_tray_caches_for_test() {
    TRAY_REREGISTER_USELESS_LOADED.store(false, Ordering::Release);
    TRAY_LABELS_LOADED.store(false, Ordering::Release);
    let _ = tray_reregister_useless_exes().write().map(|mut set| set.clear());
    let _ = learned_tray_labels_by_exe().write().map(|mut map| map.clear());
    let _ = learned_overflow_tray_labels().write().map(|mut map| map.clear());
}

/// Waits (bounded) for the proxy to learn `(callback, version)` for `item` after an on-demand
/// re-registration broadcast. Returns the authoritative triple once recorded.
fn wait_for_tray_callback_via_proxy(
    item: &TrayIconEntry,
    now_ms: u64,
    deadline_ms: u64,
) -> Option<(u32, u32, bool)> {
    let mut waited = 0u64;
    loop {
        if let Some(triple) = lookup_verified_tray_callback(item) {
            return Some(triple);
        }
        if waited >= deadline_ms {
            return None;
        }
        thread::sleep(Duration::from_millis(20));
        waited += 20;
        let _ = now_ms;
    }
}

/// Activates a custom (non-`#32768`, non-main-window) tray popup so it receives deactivation when
/// the user clicks elsewhere (Qt / Electron / CEF menus close on `WM_ACTIVATE(WA_INACTIVE)`),
/// without `AttachThreadInput`.
pub(super) fn activate_custom_tray_popup(hwnd: HWND, pid: u32) {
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
pub(super) fn tray_owner_thread_in_menu_mode(owner_hwnd: isize) -> bool {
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
fn is_pid_uipi_restricted(pid: u32) -> bool {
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
fn probe_uipi_tray_callback(hwnd: HWND, uid: u32) -> Option<u32> {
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

/// Focuses an already-live main window belonging to `pids` without launching a new process.
fn focus_existing_tray_window(pids: &[u32]) -> bool {
    let pid_set: HashSet<u32> = pids.iter().copied().filter(|&p| p != 0).collect();
    if pid_set.is_empty() {
        return false;
    }
    let win_map = collect_process_windows(&pid_set);
    let current_pid = unsafe { GetCurrentProcessId() };
    let mut best_main: Option<(u8, HWND, u32, bool)> = None;

    for &pid in &pid_set {
        if pid == current_pid {
            continue;
        }
        if let Some(cands) = win_map.get(&pid) {
            for c in cands {
                if c.is_message_only || !c.is_visible {
                    continue;
                }
                let filter = WindowFilterInput {
                    is_visible: c.is_visible,
                    has_owner: c.has_owner,
                    ex_style: c.ex_style,
                    cloaked: 0,
                    is_own_process: false,
                    class_name: &c.class_name,
                };
                let hwnd = HWND(c.hwnd as *mut c_void);
                if is_taskbar_eligible_window(&filter) {
                    let prio = if c.has_title { 2 } else { 1 };
                    if best_main.is_none_or(|(p, _, _, _)| prio > p) {
                        best_main = Some((prio, hwnd, pid, c.is_iconic));
                    }
                } else if c.has_title
                    && (c.is_iconic || (c.width >= 160 && c.height >= 100))
                    && best_main.is_none()
                {
                    best_main = Some((0, hwnd, pid, c.is_iconic));
                }
            }
        }
    }

    if let Some((_, target_hwnd, target_pid, was_iconic)) = best_main {
        focus_window_hwnd(target_hwnd);
        let still_iconic = unsafe { IsIconic(target_hwnd) }.as_bool();
        let uipi_blocked = is_pid_uipi_restricted(target_pid)
            && (was_iconic || still_iconic || unsafe { GetForegroundWindow() } != target_hwnd);
        return !still_iconic && !uipi_blocked;
    }

    false
}

/// Restores/focuses any live visible or minimized main window belonging to `pids`.
///
/// **Never launches `resolved_exe`**: a tray icon click / double-click must only ever talk to
/// the already-running owner process. Spawning a second instance of a single-instance app (or a
/// stale `exe_path` from `NotifyIconSettings`) is a fake "reaction" the user never asked for.
fn wake_tray_application(item: &TrayIconEntry, resolved_exe: &Path, pids: &[u32]) -> Result<()> {
    if let Some(kind) = classify_explorer_allowlisted_guid(item.guid.as_deref()) {
        return open_explorer_allowlisted_fallback(kind);
    }
    if focus_existing_tray_window(pids) {
        return Ok(());
    }
    Err(ShellWin32Error::NotFound(format!(
        "no live main window to focus for tray item '{}'",
        item.tooltip_or_exe_label(resolved_exe)
    )))
}

impl TrayIconEntry {
    fn tooltip_or_exe_label(&self, resolved_exe: &Path) -> String {
        if !self.tooltip.trim().is_empty() {
            self.tooltip.clone()
        } else if !resolved_exe.as_os_str().is_empty() {
            resolved_exe.display().to_string()
        } else {
            self.id.clone()
        }
    }
}

/// If a popup was invoked via Explorer's hidden bottom-taskbar `NotifyIconView` UIA element and
/// therefore spawned down in the lower region of the monitor (`top > menubar.bottom + 120`),
/// relocate it cleanly beneath `(anchor_x, menubar.bottom)`.
fn relocate_bottom_uia_popups_to_menubar(
    tree_pids: &HashSet<u32>,
    menubar_rect_px: Option<ScreenRectPx>,
    anchor_pt_phys: (i32, i32),
    include_win32_menu: bool,
    baseline_visible: &HashSet<isize>,
) {
    let Some(bar_rc) = menubar_rect_px else {
        return;
    };
    let popups =
        enumerate_live_tray_popups_filtered(tree_pids, include_win32_menu, Some(baseline_visible));
    for p in popups {
        if p.rect.top > bar_rc.bottom + 120 {
            let w = (p.rect.right - p.rect.left).max(1);
            let h = (p.rect.bottom - p.rect.top).max(1);
            let mon = query_monitor_bounds_near(anchor_pt_phys);
            let min_x = mon.left + 4;
            let max_x = (mon.right - 4 - w).max(min_x);
            let target_x = (anchor_pt_phys.0 - w / 2).clamp(min_x, max_x);
            let target_y = bar_rc.bottom.min((mon.bottom - 4 - h).max(bar_rc.bottom));
            let win = HWND(p.hwnd as *mut c_void);
            let needs_topmost = (p.ex_style & WS_EX_TOPMOST.0) == 0;
            if needs_topmost {
                let _ = set_window_pos_topmost_with_foreground_rights(
                    win,
                    target_x,
                    target_y,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                unsafe {
                    let _ = SetWindowPos(
                        win,
                        None,
                        target_x,
                        target_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
}

fn has_observable_tray_click_reaction(
    owner_hwnd: HWND,
    initial_fg: HWND,
    tree_pids: &HashSet<u32>,
    baseline_visible: &HashSet<isize>,
    include_win32_menu: bool,
) -> bool {
    if !enumerate_live_tray_popups_filtered(tree_pids, include_win32_menu, Some(baseline_visible))
        .is_empty()
    {
        return true;
    }
    let fg = unsafe { GetForegroundWindow() };
    if !fg.0.is_null() && fg != owner_hwnd && unsafe { IsWindowVisible(fg) }.as_bool() {
        let fg_cls = read_hwnd_class(fg).to_ascii_lowercase();
        if !is_plumbing_window_class(&fg_cls) {
            let mut fg_pid: u32 = 0;
            unsafe {
                let _ = GetWindowThreadProcessId(fg, Some(&mut fg_pid));
            }
            if tree_pids.contains(&fg_pid)
                && (fg != initial_fg || !unsafe { IsIconic(fg) }.as_bool())
            {
                return true;
            }
        }
    }
    snapshot_tray_visible_hwnds_with_pids(tree_pids) != *baseline_visible
}

/// Forwards a left-click, double-click, or right-click at `cursor_pt_phys` with MenuBar popup
/// anchor `anchor_pt_phys`, clamping any resulting tray menu/popup below `menubar_rect_px` and
/// arming automatic outside-click dismissal.
///
/// Protocol invariants (see [`pack_tray_click_messages_with_anchor`]):
/// - every message posted to the owner has `Msg == u_callback_message` — `WM_CONTEXTMENU` /
///   `NIN_SELECT` travel inside `lParam`, never as the window message id;
/// - `NOTIFYICON_VERSION_4` packing is selected by exact `== 4` equality only (`uVersion` shares
///   a union with the balloon `uTimeout`); every other value uses the legacy layout;
/// - a real cross-thread foreground handoff ([`force_grant_tray_foreground`]) precedes the first
///   message so `TrackPopupMenu` owns a genuine foreground context (menus dismiss on outside
///   clicks and never flash away);
/// - on `ERROR_ACCESS_DENIED` (UIPI-elevated owner) the click is relayed through explorer's own
///   `ToolbarWindow32` button ([`relay_tray_click_via_explorer_toolbar`]);
/// - the native app owns 100% of its menu / flyout lifetime: nothing is ever launched and no
///   shell-drawn substitute menu exists.
#[allow(clippy::too_many_lines)]
pub fn forward_tray_click_with_anchor(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
    anchor_pt_phys: (i32, i32),
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) -> Result<TrayClickOutcome> {
    let session_gen = cancel_active_tray_popup_guard();
    // Close whatever menu the PREVIOUS tray owner is still showing (Steam / CEF custom menus do
    // not observe `WM_ACTIVATE`): `WM_CANCELMODE` is what the system posts when a modal loop
    // loses its foreground context.
    cancel_previous_tray_menu_owner();
    sync_tray_click_anchor_rect(&item.id, anchor_pt_phys, menubar_rect_px, icon_rect_px);
    unsafe {
        if !GetCapture().0.is_null() {
            let _ = ReleaseCapture();
        }
    }

    let resolved_exe = resolve_notify_icon_exe_path(&item.exe_name);
    let parsed_guid = item.guid.as_deref().and_then(parse_guid_str);
    let explorer_allowlisted = classify_explorer_allowlisted_guid(item.guid.as_deref());

    // Re-discover live owner HWND if `item.hwnd` was 0 or closed since the last snapshot.
    let mut effective = item.clone();
    if (effective.hwnd == 0
        || !unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool())
        && let Some((learned_hwnd, learned_uid)) = lookup_learned_rect_query_owner(&effective.id)
    {
        effective.hwnd = learned_hwnd;
        if effective.uid == 0 {
            effective.uid = learned_uid;
        }
    }

    let mut callback_verified = false;
    let mut version_verified_by_table = false;
    if let Some((v_cb, v_ver, v_ver_ok)) = lookup_verified_tray_callback(&effective) {
        effective.callback_message = v_cb;
        if v_ver != 0 || v_ver_ok {
            effective.version = v_ver;
        }
        callback_verified = true;
        version_verified_by_table = v_ver_ok;
    }
    // `uVersion` shares a union with the balloon `uTimeout`: only 0 / 3 / 4 are protocol values,
    // anything else (e.g. 5000 / 10000) is pollution and MUST select the legacy layout.
    effective.version = normalize_tray_protocol_version(effective.version);
    let mut version_verified = version_verified_by_table || effective.version != 0;

    // The callback was never learned (icon registered with Explorer's real tray, or only known
    // from the registry / COM notification): ask every app to re-register through our proxy once
    // (rate-limited) and pick up the exact `uCallbackMessage` / `uVersion` before clicking.
    if !callback_verified && !tray_reregister_known_useless(&effective.exe_name) {
        let now_ms = monotonic_ms_now();
        if request_tray_apps_reregister_via_proxy(now_ms) {
            if let Some((v_cb, v_ver, v_ver_ok)) = wait_for_tray_callback_via_proxy(
                &effective,
                now_ms,
                TRAY_ONDEMAND_REREGISTER_WAIT_MS,
            ) {
                effective.callback_message = v_cb;
                if v_ver != 0 || v_ver_ok {
                    effective.version = normalize_tray_protocol_version(v_ver);
                }
                callback_verified = true;
                version_verified = v_ver_ok || effective.version != 0;
                forget_tray_reregister_useless(&effective.exe_name);
                crate::logger::log_info(format!(
                    "tray click id={} learned callback via proxy re-registration cb=0x{:x} ver={} verified={}",
                    effective.id, v_cb, effective.version, version_verified
                ));
            } else {
                // The broadcast went out and this owner did not re-register within the wait: it
                // ignores `TaskbarCreated`. Remember that per executable for good, so no later
                // click (in this or any future session) pays the wait — or reshuffles the tray
                // with a broadcast that cannot help — and goes straight to the Explorer-delivered
                // path instead.
                mark_tray_reregister_useless(&effective.exe_name);
                crate::logger::log_info(format!(
                    "tray click id={} owner did not re-register after TaskbarCreated ({} ms); falling through",
                    effective.id, TRAY_ONDEMAND_REREGISTER_WAIT_MS
                ));
            }
        }
    }

    let mut pids = Vec::new();
    if !resolved_exe.as_os_str().is_empty() {
        let proc_map = snapshot_running_processes();
        pids = proc_map.find_pids(&resolved_exe);
    }

    let mut authoritative_class = callback_verified;
    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if !hwnd_alive && !pids.is_empty() {
        if let Some(allowlisted_kind) = explorer_allowlisted {
            if allowlisted_kind == ExplorerAllowlistedTrayGuid::Bluetooth
                && let Some(bt_hwnd) = find_bluetooth_notification_area_hwnd(&pids)
            {
                effective.hwnd = bt_hwnd.0 as isize;
                if effective.callback_message == 0 {
                    effective.callback_message = DEFAULT_TRAY_CALLBACK_MSG;
                }
            }
        } else {
            let pid_set: HashSet<u32> = pids.iter().copied().collect();
            let win_map = collect_process_windows(&pid_set);
            let uid_probe = (effective.uid != 0).then_some(effective.uid);
            if let Some(found) =
                resolve_owner_from_candidates(&pids, uid_probe, parsed_guid, &win_map)
            {
                effective.hwnd = found.hwnd;
                effective.uid = found.uid;
                if effective.callback_message == 0 {
                    effective.callback_message = found.callback_message;
                }
                if effective.version == 0 && found.version != 0 {
                    effective.version = found.version;
                }
                authoritative_class |= found.authoritative_class;
            }
        }
    }

    let initial_fg = unsafe { GetForegroundWindow() };
    let pre_notify_seq = PROXY_NOTIFY_SEQ.load(Ordering::Acquire);
    let mut baseline_visible: HashSet<isize>;
    let mut posted_cleanly = false;
    let mut relayed_via_explorer = false;
    let mut uipi_denied = false;
    let mut target_pid: u32 = 0;
    let mut fg_handoff_applied = false;

    if effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool()
    {
        let hwnd = HWND(effective.hwnd as *mut c_void);

        // Supplement uid / callback_message from the Explorer rect probe + ToolbarWindow32, and
        // take the authoritative `uVersion` (0 / 3 / 4) from ToolbarWindow32 `TRAYDATA` whenever
        // it has not been proven yet — even when the callback message was already verified via
        // `WM_COPYDATA` (`NIM_ADD` / `NIM_MODIFY` never carry a trustworthy `uVersion`). The
        // explorer toolbar anchor for the UIPI relay bridge is learned in the same single probe.
        let needs_toolbar_probe =
            !callback_verified || !version_verified || effective.source_toolbar_hwnd == 0;
        let toolbar_meta = if needs_toolbar_probe {
            if effective.uid == 0
                && let Some(verified_uid) = probe_notify_icon_hwnd_rect(hwnd, None)
            {
                effective.uid = verified_uid;
            }
            probe_toolbar_metadata(effective.hwnd, effective.uid)
        } else {
            None
        };
        if let Some(meta) = toolbar_meta {
            if meta.callback_message != 0 && !callback_verified {
                effective.callback_message = meta.callback_message;
                callback_verified = true;
                authoritative_class = true;
            }
            if !version_verified {
                effective.version = normalize_tray_protocol_version(meta.version);
                version_verified = true;
            }
            if meta.source_toolbar_hwnd != 0 && meta.toolbar_command_id != 0 {
                effective.source_toolbar_hwnd = meta.source_toolbar_hwnd;
                effective.toolbar_command_id = meta.toolbar_command_id;
            }
            if callback_verified {
                record_verified_tray_callback(
                    &effective.id,
                    effective.hwnd,
                    effective.uid,
                    effective.callback_message,
                    effective.version,
                    true,
                );
            }
        } else if !callback_verified {
            let cls = read_hwnd_class(hwnd);
            if let Some((_, cb_msg, def_ver, is_auth)) =
                classify_tray_helper_window_meta(&cls, false, false, 0, 0)
            {
                if effective.callback_message == 0
                    || (!is_auth && effective.callback_message == DEFAULT_TRAY_CALLBACK_MSG)
                {
                    effective.callback_message = cb_msg;
                }
                if effective.version == 0 && def_ver != 0 {
                    effective.version = normalize_tray_protocol_version(def_ver);
                }
                authoritative_class |= is_auth;
            }
        }

        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
        }
        if target_pid != 0 && !pids.contains(&target_pid) {
            pids.push(target_pid);
        }

        let mut pre_click_pids = collect_tray_entry_tree_pids(&effective);
        for &p in &pids {
            if p != 0 {
                pre_click_pids.insert(p);
            }
        }
        baseline_visible = snapshot_tray_visible_hwnds_with_pids(&pre_click_pids);

        let target_uipi = is_pid_uipi_restricted(target_pid);
        if target_uipi
            && !callback_verified
            && let Some(cb) = probe_uipi_tray_callback(hwnd, effective.uid)
        {
            effective.callback_message = cb;
            callback_verified = true;
            authoritative_class = true;
            record_verified_tray_callback(
                &effective.id,
                effective.hwnd,
                effective.uid,
                cb,
                effective.version,
                false,
            );
        }

        // When UIPI blocks direct `PostMessageW` (elevated High-IL process) and the callback could
        // not be proven, OR the callback message was only a generic fallback guess
        // (`!callback_verified && !authoritative_class`), try
        // Explorer's live XAML `NotifyIconView` via UIAutomation FIRST because Explorer knows the
        // exact registered `uCallbackMessage` & `uVersion` and holds shell UIPI privileges.
        if !callback_verified
            && (target_uipi || !authoritative_class)
            && matches!(kind, TrayClickKind::LeftClick | TrayClickKind::RightClick)
            && try_invoke_tray_icon_uia(&effective, kind)
        {
            let tree_pids = collect_tray_entry_tree_pids(&effective);
            if menubar_rect_px.is_some() || kind == TrayClickKind::RightClick {
                let _ = post_click_popup_stabilizer_burst(
                    session_gen,
                    effective.clone(),
                    kind,
                    menubar_rect_px,
                    icon_rect_px,
                    baseline_visible.clone(),
                    true,
                );
                relocate_bottom_uia_popups_to_menubar(
                    &tree_pids,
                    menubar_rect_px,
                    anchor_pt_phys,
                    true,
                    &baseline_visible,
                );
            }
            return Ok(TrayClickOutcome::Delivered);
        }

        if effective.callback_message != 0 {
            let tree_pids = collect_tray_entry_tree_pids(&effective);
            // Real cross-thread foreground handoff MUST precede every click message so the owner
            // thread owns a genuine foreground context when its TrackPopupMenuEx computes the
            // anchor (WS_EX_NOACTIVATE MenuBar -> bare SetForegroundWindow would be rejected).
            fg_handoff_applied = force_grant_tray_foreground(hwnd, target_pid, &tree_pids);
            record_forwarded_tray_target(effective.hwnd, &item.id);

            crate::logger::log_info(format!(
                "tray click id={} kind={:?} hwnd=0x{:x} uid={} cb=0x{:x} ver={} verified={} auth={} exe='{}' pt=({}, {}) anchor=({}, {})",
                item.id,
                kind,
                effective.hwnd,
                effective.uid,
                effective.callback_message,
                effective.version,
                callback_verified,
                authoritative_class,
                item.exe_name,
                cursor_pt_phys.0,
                cursor_pt_phys.1,
                anchor_pt_phys.0,
                anchor_pt_phys.1,
            ));

            let messages = pack_tray_click_messages_with_anchor(
                &effective,
                kind,
                cursor_pt_phys,
                anchor_pt_phys,
            );
            let mut all_ok = true;
            let mut access_denied = false;
            for msg in messages {
                if let Err(err) = unsafe {
                    PostMessageW(
                        Some(hwnd),
                        msg.message,
                        WPARAM(msg.wparam),
                        LPARAM(msg.lparam),
                    )
                } {
                    all_ok = false;
                    if err.code() == ERROR_ACCESS_DENIED.into() || target_uipi {
                        uipi_denied = true;
                    }
                    access_denied = err.code() == ERROR_ACCESS_DENIED.into();
                    crate::logger::log_warn(format!(
                        "tray PostMessageW failed id={} hwnd=0x{:x} err={} uipi_denied={}",
                        item.id, effective.hwnd, err, uipi_denied
                    ));
                    break;
                }
            }
            if all_ok {
                // Per MSDN Q135788, post `WM_NULL` to force a task switch so `TrackPopupMenu`
                // dismisses cleanly when the user subsequently clicks outside the menu.
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                }
                posted_cleanly = true;
            } else if access_denied {
                // UIPI: the owner is elevated (High IL) and blocks cross-IL `PostMessageW`.
                // Try explorer.exe's Medium-IL `ToolbarWindow32` relay first; on Win11 XAML-only
                // trays (`Ok(false)`), fall through below to Tier A UIAutomation invocation.
                match relay_tray_click_via_explorer_toolbar(&effective, kind) {
                    Ok(true) => relayed_via_explorer = true,
                    Ok(false) => crate::logger::log_warn(format!(
                        "tray UIPI blocked PostMessageW id={} hwnd=0x{:x} (no ToolbarWindow32 button); falling back to Tier A UIA",
                        item.id, effective.hwnd
                    )),
                    Err(err) => crate::logger::log_warn(format!(
                        "tray UIPI relay failed id={} hwnd=0x{:x} err={err}; falling back to Tier A UIA",
                        item.id, effective.hwnd
                    )),
                }
            }
        }
    } else {
        let mut pre_click_pids = collect_tray_entry_tree_pids(&effective);
        for &p in &pids {
            if p != 0 {
                pre_click_pids.insert(p);
            }
        }
        baseline_visible = snapshot_tray_visible_hwnds_with_pids(&pre_click_pids);
    }
    let _ = &mut baseline_visible;

    let expanded_pids: Vec<u32> = {
        let mut set = collect_tray_entry_tree_pids(&effective);
        for &p in &pids {
            if p != 0 {
                set.insert(p);
            }
        }
        set.into_iter().collect()
    };

    if posted_cleanly || relayed_via_explorer {
        record_tray_menu_owner(effective.hwnd, target_pid);
        // 350 ms window in which any menu / popup the owner shows is nudged below the MenuBar.
        let align_pids: HashSet<u32> = expanded_pids.iter().copied().collect();
        arm_tray_menu_menubar_align(&align_pids, menubar_rect_px);
    }

    if relayed_via_explorer {
        // explorer.exe drove the physical click into its own `ToolbarWindow32`; the elevated
        // owner's window procedure runs with its own foreground rights. Keep the popup guard
        // armed so the resulting menu is clamped / dismissed like any other.
        post_click_popup_stabilizer_burst(
            session_gen,
            effective.clone(),
            kind,
            menubar_rect_px,
            icon_rect_px,
            baseline_visible.clone(),
            true,
        );
        let tree_pids: HashSet<u32> = expanded_pids.iter().copied().collect();
        relocate_bottom_uia_popups_to_menubar(
            &tree_pids,
            menubar_rect_px,
            anchor_pt_phys,
            true,
            &baseline_visible,
        );
        return Ok(TrayClickOutcome::Delivered);
    }

    if posted_cleanly {
        // Distinguish `callback_verified` (from `NIM_ADD` / `NIM_MODIFY`, which do NOT carry
        // `uVersion`) from `version_verified` (from `NIM_SETVERSION` or `ToolbarWindow32`), and
        // also check reaction on cross-process `version == 0` callbacks so already-running `v4`
        // apps (`HIWORD(lParam) == uid`) and double-click-only `v0` apps escalate reliably!
        let cross_process = target_pid != 0 && target_pid != unsafe { GetCurrentProcessId() };
        let should_escalate = !callback_verified
            || (cross_process && (!version_verified || effective.version == 0));
        let any_popup_seen = if menubar_rect_px.is_some()
            || matches!(kind, TrayClickKind::LeftClick | TrayClickKind::RightClick)
            || explorer_allowlisted == Some(ExplorerAllowlistedTrayGuid::Bluetooth)
        {
            let effective_clone = effective.clone();
            post_click_popup_stabilizer_burst(
                session_gen,
                effective_clone,
                kind,
                menubar_rect_px,
                icon_rect_px,
                baseline_visible.clone(),
                should_escalate,
            )
        } else {
            false
        };
        if should_escalate {
            let tree_pids: HashSet<u32> = expanded_pids.iter().copied().collect();
            let owner_hwnd = HWND(effective.hwnd as *mut c_void);
            let check_click_reacted = || -> bool {
                if explorer_allowlisted.is_some() {
                    // For allowlisted `explorer.exe` icons (Bluetooth / Safely Remove
                    // Hardware), require a genuinely new menu/popup/window rather than a
                    // pre-existing foreground Desktop or File Explorer window.
                    tray_owner_thread_in_menu_mode(effective.hwnd)
                        || !enumerate_live_tray_popups_filtered(
                            &tree_pids,
                            true,
                            Some(&baseline_visible),
                        )
                        .is_empty()
                        || snapshot_tray_visible_hwnds_with_pids(&tree_pids) != baseline_visible
                } else {
                    has_observable_tray_click_reaction(
                        owner_hwnd,
                        initial_fg,
                        &tree_pids,
                        &baseline_visible,
                        true,
                    )
                }
            };
            match kind {
                TrayClickKind::LeftClick => {
                    let mut reacted = any_popup_seen
                        || tray_owner_thread_in_menu_mode(effective.hwnd)
                        || PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != pre_notify_seq
                        || check_click_reacted();
                    // 1. `uVersion` UNKNOWN (`!version_verified && version == 0`, e.g. an elevated
                    //    or non-re-registered Electron / Qt / .NET app): the legacy layout above was
                    //    ignored, so replay once in v4 packing (still through the callback message) and
                    //    remember the answer. Authoritatively-legacy owners are never probed.
                    if !reacted && !version_verified && effective.version == 0 {
                        let v4_reacted = probe_unknown_tray_version_with_v4_packing(
                            &effective,
                            kind,
                            cursor_pt_phys,
                            anchor_pt_phys,
                            &tree_pids,
                            menubar_rect_px,
                            icon_rect_px,
                            &baseline_visible,
                            session_gen,
                            &|| {
                                PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != pre_notify_seq
                                    || check_click_reacted()
                            },
                        );
                        reacted = v4_reacted;
                    }
                    // 2. Classic Win32 tray utilities (`version == 0` or unverified) that ignore
                    //    single `WM_LBUTTONUP` / `NIN_SELECT` and restore their hidden main window
                    //    strictly on `WM_LBUTTONDBLCLK`.
                    if !reacted
                        && (!callback_verified || effective.version == 0)
                        && effective.callback_message != 0
                        && unsafe { IsWindow(Some(owner_hwnd)) }.as_bool()
                    {
                        let dbl_msgs = pack_tray_click_messages_with_anchor(
                            &effective,
                            TrayClickKind::DoubleClick,
                            cursor_pt_phys,
                            anchor_pt_phys,
                        );
                        for m in dbl_msgs {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(owner_hwnd),
                                    m.message,
                                    WPARAM(m.wparam),
                                    LPARAM(m.lparam),
                                );
                            }
                        }
                        unsafe {
                            let _ = PostMessageW(Some(owner_hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                        }
                        for step_ms in [25u64, 45] {
                            thread::sleep(Duration::from_millis(step_ms));
                            let _ = stabilize_tray_popups_with_pids(
                                &tree_pids,
                                menubar_rect_px,
                                true,
                                true,
                                Some(&baseline_visible),
                            );
                            if PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != pre_notify_seq
                                || check_click_reacted()
                            {
                                reacted = true;
                                break;
                            }
                        }
                    }
                    // 3. Explorer XAML `NotifyIconView` UIA invocation (knows exact `uCallbackMessage`).
                    if !reacted
                        && !callback_verified
                        && try_invoke_tray_icon_uia(&effective, TrayClickKind::LeftClick)
                    {
                        let _ = post_click_popup_stabilizer_burst(
                            session_gen,
                            effective.clone(),
                            kind,
                            menubar_rect_px,
                            icon_rect_px,
                            baseline_visible.clone(),
                            true,
                        );
                        relocate_bottom_uia_popups_to_menubar(
                            &tree_pids,
                            menubar_rect_px,
                            anchor_pt_phys,
                            true,
                            &baseline_visible,
                        );
                        reacted = check_click_reacted();
                    }
                    // 4. Focus/restore any live main window of the process family (never spawning exe),
                    //    or for allowlisted `explorer.exe` Bluetooth icon open `ms-settings:bluetooth`
                    //    (never focusing or launching a File Explorer folder window).
                    if !reacted {
                        if should_fallback_explorer_bluetooth_after_post(
                            explorer_allowlisted,
                            kind,
                            reacted,
                        ) {
                            let _ = open_explorer_allowlisted_fallback(
                                ExplorerAllowlistedTrayGuid::Bluetooth,
                            );
                        } else if explorer_allowlisted.is_none() {
                            let _ = focus_existing_tray_window(&expanded_pids);
                        }
                    }
                }
                TrayClickKind::RightClick => {
                    let mut popup_opened = any_popup_seen
                        || tray_owner_thread_in_menu_mode(effective.hwnd)
                        || !enumerate_live_tray_popups_filtered(
                            &tree_pids,
                            true,
                            Some(&baseline_visible),
                        )
                        .is_empty();
                    // 1. `uVersion` UNKNOWN: legacy packing produced no menu — replay once in v4
                    //    packing (`WM_RBUTTONDOWN -> WM_RBUTTONUP -> WM_CONTEXTMENU`, all through the
                    //    callback message) and remember v4 for this owner if the menu appears.
                    if !popup_opened && !version_verified && effective.version == 0 {
                        popup_opened = probe_unknown_tray_version_with_v4_packing(
                            &effective,
                            kind,
                            cursor_pt_phys,
                            anchor_pt_phys,
                            &tree_pids,
                            menubar_rect_px,
                            icon_rect_px,
                            &baseline_visible,
                            session_gen,
                            &|| false,
                        );
                    }
                    // 2. Try Explorer XAML `NotifyIconView` UIA context-menu invocation.
                    if !popup_opened
                        && try_invoke_tray_icon_uia(&effective, TrayClickKind::RightClick)
                    {
                        popup_opened = post_click_popup_stabilizer_burst(
                            session_gen,
                            effective.clone(),
                            kind,
                            menubar_rect_px,
                            icon_rect_px,
                            baseline_visible.clone(),
                            true,
                        );
                        relocate_bottom_uia_popups_to_menubar(
                            &tree_pids,
                            menubar_rect_px,
                            anchor_pt_phys,
                            true,
                            &baseline_visible,
                        );
                    }
                    // 3. Still no native menu/popup: the app owns its menu lifetime — NEVER present a
                    //    shell-drawn substitute menu. Report `NotFound` for diagnostics only.
                    //    Deliberately do NOT hand the foreground back here: the click WAS delivered
                    //    and self-drawn menus (Steam / Clash Verge / CEF) routinely need 100–300 ms to
                    //    materialise; pulling the foreground out from under the owner at this point
                    //    makes such a menu lose activation the moment it appears and vanish instantly.
                    if !popup_opened {
                        return Ok(TrayClickOutcome::NotFound);
                    }
                }
                TrayClickKind::DoubleClick => {
                    if explorer_allowlisted == Some(ExplorerAllowlistedTrayGuid::Bluetooth) {
                        let mut reacted = any_popup_seen
                            || tray_owner_thread_in_menu_mode(effective.hwnd)
                            || PROXY_NOTIFY_SEQ.load(Ordering::Acquire) != pre_notify_seq
                            || check_click_reacted();
                        if !reacted
                            && !callback_verified
                            && try_invoke_tray_icon_uia(&effective, TrayClickKind::LeftClick)
                        {
                            let _ = post_click_popup_stabilizer_burst(
                                session_gen,
                                effective.clone(),
                                TrayClickKind::LeftClick,
                                menubar_rect_px,
                                icon_rect_px,
                                baseline_visible.clone(),
                                true,
                            );
                            relocate_bottom_uia_popups_to_menubar(
                                &tree_pids,
                                menubar_rect_px,
                                anchor_pt_phys,
                                true,
                                &baseline_visible,
                            );
                            reacted = check_click_reacted();
                        }
                        if should_fallback_explorer_bluetooth_after_post(
                            explorer_allowlisted,
                            kind,
                            reacted,
                        ) {
                            let _ = open_explorer_allowlisted_fallback(
                                ExplorerAllowlistedTrayGuid::Bluetooth,
                            );
                        }
                    }
                }
            }
        }
        return Ok(TrayClickOutcome::Delivered);
    }

    let tree_pids_set: HashSet<u32> = expanded_pids.iter().copied().collect();
    let silent_handoff_owner = HWND(effective.hwnd as *mut c_void);
    let silent_exit = |outcome: TrayClickOutcome| {
        if fg_handoff_applied {
            restore_foreground_after_silent_tray_handoff(silent_handoff_owner, initial_fg);
        }
        outcome
    };
    match kind {
        TrayClickKind::RightClick => {
            if try_invoke_tray_icon_uia(&effective, TrayClickKind::RightClick) {
                let opened = post_click_popup_stabilizer_burst(
                    session_gen,
                    effective,
                    kind,
                    menubar_rect_px,
                    icon_rect_px,
                    baseline_visible.clone(),
                    true,
                );
                relocate_bottom_uia_popups_to_menubar(
                    &tree_pids_set,
                    menubar_rect_px,
                    anchor_pt_phys,
                    true,
                    &baseline_visible,
                );
                if opened
                    || !enumerate_live_tray_popups_filtered(
                        &tree_pids_set,
                        true,
                        Some(&baseline_visible),
                    )
                    .is_empty()
                {
                    return Ok(TrayClickOutcome::Delivered);
                }
            }
            if uipi_denied || expanded_pids.iter().any(|&p| is_pid_uipi_restricted(p)) {
                Ok(silent_exit(TrayClickOutcome::UipiBlocked))
            } else {
                Ok(silent_exit(TrayClickOutcome::NotFound))
            }
        }
        TrayClickKind::LeftClick => {
            if try_invoke_tray_icon_uia(&effective, TrayClickKind::LeftClick) {
                if menubar_rect_px.is_some() {
                    let _ = post_click_popup_stabilizer_burst(
                        session_gen,
                        effective,
                        kind,
                        menubar_rect_px,
                        icon_rect_px,
                        baseline_visible.clone(),
                        true,
                    );
                    relocate_bottom_uia_popups_to_menubar(
                        &tree_pids_set,
                        menubar_rect_px,
                        anchor_pt_phys,
                        true,
                        &baseline_visible,
                    );
                }
                return Ok(TrayClickOutcome::Delivered);
            }
            if let Some(kind) = explorer_allowlisted {
                if kind == ExplorerAllowlistedTrayGuid::Bluetooth
                    && open_explorer_allowlisted_fallback(kind).is_ok()
                {
                    return Ok(TrayClickOutcome::Delivered);
                }
                return Ok(silent_exit(TrayClickOutcome::NotFound));
            }
            if focus_existing_tray_window(&expanded_pids) {
                return Ok(TrayClickOutcome::Delivered);
            }
            let pid_uipi = uipi_denied || expanded_pids.iter().any(|&p| is_pid_uipi_restricted(p));
            if pid_uipi {
                Ok(silent_exit(TrayClickOutcome::UipiBlocked))
            } else {
                Ok(silent_exit(TrayClickOutcome::NotFound))
            }
        }
        TrayClickKind::DoubleClick => {
            if wake_tray_application(&effective, &resolved_exe, &expanded_pids).is_ok() {
                Ok(TrayClickOutcome::Delivered)
            } else if uipi_denied || expanded_pids.iter().any(|&p| is_pid_uipi_restricted(p)) {
                Ok(TrayClickOutcome::UipiBlocked)
            } else {
                Ok(TrayClickOutcome::NotFound)
            }
        }
    }
}

/// Forwards a click to a MenuBar tray icon using its physical screen click anchor
/// `(anchor_x_px, anchor_y_px)` from [`compute_tray_click_anchor_pt_phys`] and the icon's
/// physical screen rect. Steps, in order:
/// 1. pins the physical cursor to the icon center when it is not already on the icon
///    ([`ensure_cursor_on_tray_icon`]) so `GetCursorPos()`-based legacy apps anchor correctly;
/// 2. mirrors the icon rect into `Shell_NotifyIconGetRect`;
/// 3. performs the Explorer-style foreground handoff (`AllowSetForegroundWindow` +
///    `SetForegroundWindow(owner)`, never `ShowWindow`);
/// 4. posts the complete click message sequence in **physical screen pixels**.
pub fn forward_tray_click_at_anchor(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    anchor_x_px: i32,
    anchor_y_px: i32,
    menubar_rect_px: Option<ScreenRectPx>,
    icon_rect_px: Option<ScreenRectPx>,
) -> Result<TrayClickOutcome> {
    let anchor = (anchor_x_px, anchor_y_px);
    let click_pt_phys = tray_icon_center_pt_phys(icon_rect_px).unwrap_or(anchor);
    if let Some(pinned) = ensure_cursor_on_tray_icon(icon_rect_px, click_pt_phys) {
        crate::logger::log_info(format!(
            "tray click cursor pinned to icon center ({}, {}) id={}",
            pinned.0, pinned.1, item.id
        ));
    }
    forward_tray_click_with_anchor(
        item,
        kind,
        click_pt_phys,
        anchor,
        menubar_rect_px,
        icon_rect_px,
    )
}

/// Forwards a left-click, double-click, or right-click at `cursor_pt_phys` to a live system tray
/// icon via FIFO `PostMessageW` (never `SendNotifyMessageW`), falling back to UIAutomation /
/// safe window focus without spuriously launching executables on `RightClick`.
pub fn forward_tray_click_at(
    item: &TrayIconEntry,
    kind: TrayClickKind,
    cursor_pt_phys: (i32, i32),
) -> Result<TrayClickOutcome> {
    forward_tray_click_with_anchor(item, kind, cursor_pt_phys, cursor_pt_phys, None, None)
}

/// Forwards a left-click, double-click, or right-click to a live system tray icon using the
/// current OS cursor position.
pub fn forward_tray_click(item: &TrayIconEntry, kind: TrayClickKind) -> Result<()> {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    match forward_tray_click_at(item, kind, (pt.x, pt.y))? {
        TrayClickOutcome::Delivered => Ok(()),
        TrayClickOutcome::UipiBlocked => Err(ShellWin32Error::InvalidState(format!(
            "tray icon '{}' is elevated (UIPI blocked)",
            item.tooltip_or_exe_label(Path::new(&item.exe_name))
        ))),
        TrayClickOutcome::NotFound => Err(ShellWin32Error::NotFound(format!(
            "tray icon '{}' has no reachable callback HWND",
            item.tooltip_or_exe_label(Path::new(&item.exe_name))
        ))),
    }
}

/// Resolves live tray callback metadata (`hwnd`, `uid`, `callback_message`, `version`, and
/// `ToolbarWindow32` coordinates) without running a desktop-wide `TaskbarCreated` broadcast.
fn resolve_live_tray_wake_target(item: &TrayIconEntry) -> (TrayIconEntry, bool, Vec<u32>, u32, bool) {
    let resolved_exe = resolve_notify_icon_exe_path(&item.exe_name);
    let parsed_guid = item.guid.as_deref().and_then(parse_guid_str);
    let mut effective = item.clone();
    if (effective.hwnd == 0
        || !unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool())
        && let Some((learned_hwnd, learned_uid)) = lookup_learned_rect_query_owner(&effective.id)
    {
        effective.hwnd = learned_hwnd;
        if effective.uid == 0 {
            effective.uid = learned_uid;
        }
    }

    let mut callback_verified = false;
    let mut version_verified = false;
    if let Some((v_cb, v_ver, v_ver_ok)) = lookup_verified_tray_callback(&effective) {
        effective.callback_message = v_cb;
        if v_ver != 0 || v_ver_ok {
            effective.version = v_ver;
        }
        callback_verified = true;
        version_verified = v_ver_ok;
    }
    effective.version = normalize_tray_protocol_version(effective.version);
    version_verified |= effective.version != 0;

    let mut pids = Vec::new();
    if !resolved_exe.as_os_str().is_empty() {
        let proc_map = snapshot_running_processes();
        pids = proc_map.find_pids(&resolved_exe);
    }

    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if !hwnd_alive && !pids.is_empty() && classify_explorer_allowlisted_guid(item.guid.as_deref()).is_none() {
        let pid_set: HashSet<u32> = pids.iter().copied().collect();
        let win_map = collect_process_windows(&pid_set);
        let uid_probe = (effective.uid != 0).then_some(effective.uid);
        if let Some(found) = resolve_owner_from_candidates(&pids, uid_probe, parsed_guid, &win_map) {
            effective.hwnd = found.hwnd;
            effective.uid = found.uid;
            if effective.callback_message == 0 {
                effective.callback_message = found.callback_message;
            }
            if effective.version == 0 && found.version != 0 {
                effective.version = found.version;
            }
        }
    }

    let mut target_pid: u32 = 0;
    let mut target_uipi = false;
    if effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool()
    {
        let hwnd = HWND(effective.hwnd as *mut c_void);
        if !callback_verified || !version_verified || effective.source_toolbar_hwnd == 0 {
            if effective.uid == 0
                && let Some(verified_uid) = probe_notify_icon_hwnd_rect(hwnd, None)
            {
                effective.uid = verified_uid;
            }
            if let Some(meta) = probe_toolbar_metadata(effective.hwnd, effective.uid) {
                if meta.callback_message != 0 && !callback_verified {
                    effective.callback_message = meta.callback_message;
                    callback_verified = true;
                }
                if !version_verified {
                    effective.version = normalize_tray_protocol_version(meta.version);
                }
                if meta.source_toolbar_hwnd != 0 && meta.toolbar_command_id != 0 {
                    effective.source_toolbar_hwnd = meta.source_toolbar_hwnd;
                    effective.toolbar_command_id = meta.toolbar_command_id;
                }
                if callback_verified {
                    record_verified_tray_callback(
                        &effective.id,
                        effective.hwnd,
                        effective.uid,
                        effective.callback_message,
                        effective.version,
                        true,
                    );
                }
            } else if !callback_verified {
                let cls = read_hwnd_class(hwnd);
                if let Some((_, cb_msg, def_ver, is_auth)) =
                    classify_tray_helper_window_meta(&cls, false, false, 0, 0)
                {
                    if effective.callback_message == 0
                        || (!is_auth && effective.callback_message == DEFAULT_TRAY_CALLBACK_MSG)
                    {
                        effective.callback_message = cb_msg;
                    }
                    if effective.version == 0 && def_ver != 0 {
                        effective.version = normalize_tray_protocol_version(def_ver);
                    }
                }
            }
        }

        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
        }
        if target_pid != 0 && !pids.contains(&target_pid) {
            pids.push(target_pid);
        }
        target_uipi = is_pid_uipi_restricted(target_pid);
        if target_uipi
            && !callback_verified
            && let Some(cb) = probe_uipi_tray_callback(hwnd, effective.uid)
        {
            effective.callback_message = cb;
            callback_verified = true;
            record_verified_tray_callback(
                &effective.id,
                effective.hwnd,
                effective.uid,
                cb,
                effective.version,
                false,
            );
        }
    }

    (effective, callback_verified, pids, target_pid, target_uipi)
}

/// Sends a silent wake click (`LeftClick` or `DoubleClick`) to a running app's system tray icon
/// without warping the physical mouse cursor (`SetCursorPos`) or spawning any new process.
///
/// Honors `force_grant_tray_foreground`, V3/V4 `NIN_SELECT` packing, and automatic UIPI
/// `ERROR_ACCESS_DENIED` relay via `explorer.exe`'s `ToolbarWindow32` (falling back to UIA on
/// `LeftClick` when no `ToolbarWindow32` button exists). Returns `Ok(true)` when the wake signal
/// was delivered.
pub fn send_tray_wake_click(item: &TrayIconEntry, kind: TrayClickKind) -> Result<bool> {
    if !matches!(kind, TrayClickKind::LeftClick | TrayClickKind::DoubleClick) {
        return Err(ShellWin32Error::InvalidState(
            "send_tray_wake_click only supports LeftClick or DoubleClick".into(),
        ));
    }
    let (effective, callback_verified, pids, target_pid, target_uipi) =
        resolve_live_tray_wake_target(item);

    let hwnd_alive = effective.hwnd != 0
        && unsafe { IsWindow(Some(HWND(effective.hwnd as *mut c_void))) }.as_bool();
    if hwnd_alive && effective.callback_message != 0 {
        let hwnd = HWND(effective.hwnd as *mut c_void);
        let mut tree_pids = collect_tray_entry_tree_pids(&effective);
        for &p in &pids {
            if p != 0 {
                tree_pids.insert(p);
            }
        }
        let _ = force_grant_tray_foreground(hwnd, target_pid, &tree_pids);
        record_forwarded_tray_target(effective.hwnd, &effective.id);

        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let cur_pt = (pt.x, pt.y);
        let messages = pack_tray_click_messages_with_anchor(&effective, kind, cur_pt, cur_pt);
        let mut all_ok = true;
        let mut access_denied = false;
        for msg in messages {
            if let Err(err) = unsafe {
                PostMessageW(
                    Some(hwnd),
                    msg.message,
                    WPARAM(msg.wparam),
                    LPARAM(msg.lparam),
                )
            } {
                all_ok = false;
                access_denied = err.code() == ERROR_ACCESS_DENIED.into();
                break;
            }
        }
        if all_ok {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            }
            return Ok(true);
        }
        if access_denied || target_uipi {
            match relay_tray_click_via_explorer_toolbar(&effective, kind) {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(err) => {
                    crate::logger::log_warn(format!(
                        "tray wake UIPI relay failed id={} err={err}",
                        effective.id
                    ));
                }
            }
        }
    }

    if (kind == TrayClickKind::LeftClick || !callback_verified)
        && try_invoke_tray_icon_uia(&effective, TrayClickKind::LeftClick)
    {
        return Ok(true);
    }

    if let Ok(true) = relay_tray_click_via_explorer_toolbar(&effective, kind) {
        return Ok(true);
    }

    Ok(false)
}

