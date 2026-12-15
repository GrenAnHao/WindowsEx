//! Windows Shell tray notification protocol packing (`uVersion == 4` vs legacy `0`/`3`),
//! physical screen anchor geometry, cursor pinning, and `Shell_NotifyIconGetRect` mirroring.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock, Weak};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Shell::{NIN_SELECT, NOTIFYICON_VERSION_4};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, SetCursorPos, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use crate::window_tracker::ScreenRectPx;

use super::super::types::{
    DEFAULT_TRAY_CALLBACK_MSG, NOTIFYICON_VERSION_3, TrayClickKind, TrayIconEntry,
    TrayPackedMessage, TrayScreenRectMap,
};

#[inline]
pub(in crate::tray) fn make_dword(low: u16, high: u16) -> u32 {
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
pub(super) fn ensure_cursor_on_tray_icon(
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

pub(in crate::tray) fn register_active_tray_screen_rects(rects: &Arc<RwLock<TrayScreenRectMap>>) {
    if let Ok(mut slot) = active_tray_screen_rects_slot().write() {
        *slot = Arc::downgrade(rects);
    }
}

fn recent_click_anchor_rects() -> &'static RwLock<HashMap<String, ScreenRectPx>> {
    static TABLE: OnceLock<RwLock<HashMap<String, ScreenRectPx>>> = OnceLock::new();
    TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(in crate::tray) fn synthesize_click_anchor_rect(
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
pub(super) fn sync_tray_click_anchor_rect(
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

pub(in crate::tray) fn lookup_recent_click_anchor_rect(item_id: &str) -> Option<ScreenRectPx> {
    recent_click_anchor_rects().read().ok()?.get(item_id).copied()
}

/// Resolves the physical screen center `(x, y)` for `item_id` from either the most recent click
/// anchor or the live MenuBar tray icon screen-rect map, without touching cursor state.
pub(in crate::tray) fn resolve_tray_anchor_center_phys(item_id: &str) -> Option<(i32, i32)> {
    if item_id.is_empty() {
        return None;
    }
    if let Some(pt) = tray_icon_center_pt_phys(lookup_recent_click_anchor_rect(item_id)) {
        return Some(pt);
    }
    let active_rects = active_tray_screen_rects_slot()
        .read()
        .ok()
        .and_then(|weak| weak.upgrade())?;
    let guard = active_rects.read().ok()?;
    let rect = guard.items.get(item_id).copied();
    tray_icon_center_pt_phys(rect)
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
