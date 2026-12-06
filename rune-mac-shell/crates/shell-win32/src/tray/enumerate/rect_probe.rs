use std::collections::HashMap;
use std::ffi::c_void;
use windows::Win32::Foundation::{HWND, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, IsWindowVisible};
use windows::core::{GUID, PCWSTR, w};

use crate::explorer_guard::find_explorer_primary_tray_hwnd;

use super::super::types::{
    DEFAULT_TRAY_CALLBACK_MSG, SHELL_TRAY_DATA_SIGNATURE, TrayIconEntry, parse_guid_str,
};
use super::super::uia::send_explorer_rect_probe;
use super::windows::{
    CandidateWindow, classify_tray_helper_window_meta, is_plumbing_window_class,
};

#[derive(Debug, Clone, Copy)]
pub(in crate::tray) struct ResolvedTrayOwner {
    pub(in crate::tray) hwnd: isize,
    pub(in crate::tray) uid: u32,
    pub(in crate::tray) callback_message: u32,
    pub(in crate::tray) version: u32,
    pub(in crate::tray) rect_probe: ExplorerRectProbeResult,
    pub(in crate::tray) authoritative_class: bool,
    pub(in crate::tray) priority: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tray) enum ExplorerRectSizeProbe {
    NotRegistered,
    CollapsedInOverflow,
    VisibleSize { width: i16, height: i16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tray) enum ExplorerRectProbeResult {
    NotRegistered,
    RegisteredInOverflow,
    VisibleOnPrimaryTaskbar {
        x: i32,
        y: i32,
        width: i16,
        height: i16,
    },
}

impl ExplorerRectProbeResult {
    #[inline]
    pub(in crate::tray) fn is_registered(self) -> bool {
        !matches!(self, Self::NotRegistered)
    }

    #[inline]
    pub(in crate::tray) fn is_visible_on_primary_taskbar(self) -> bool {
        matches!(self, Self::VisibleOnPrimaryTaskbar { .. })
    }
}

pub(in crate::tray) fn classify_explorer_rect_size_lresult(
    sent_ok: bool,
    res: usize,
) -> ExplorerRectSizeProbe {
    if !sent_ok || res == 0 || (res as isize) == -1 {
        return ExplorerRectSizeProbe::NotRegistered;
    }
    if res == (u32::MAX as usize) {
        return ExplorerRectSizeProbe::CollapsedInOverflow;
    }
    let width = (res & 0xFFFF) as u16 as i16;
    let height = ((res >> 16) & 0xFFFF) as u16 as i16;
    if width > 0 && height > 0 {
        ExplorerRectSizeProbe::VisibleSize { width, height }
    } else {
        ExplorerRectSizeProbe::NotRegistered
    }
}

pub(in crate::tray) fn classify_explorer_rect_probe(
    size_probe: ExplorerRectSizeProbe,
    pos_ok: bool,
    pos_res: usize,
    primary_tray_rect: Option<RECT>,
    visible_overflow_rect: Option<RECT>,
) -> ExplorerRectProbeResult {
    match size_probe {
        ExplorerRectSizeProbe::NotRegistered => ExplorerRectProbeResult::NotRegistered,
        ExplorerRectSizeProbe::CollapsedInOverflow => ExplorerRectProbeResult::RegisteredInOverflow,
        ExplorerRectSizeProbe::VisibleSize { width, height } => {
            if !pos_ok || pos_res == 0 || (pos_res as isize) == -1 {
                return ExplorerRectProbeResult::NotRegistered;
            }
            if !(8..=96).contains(&width) || !(8..=96).contains(&height) {
                return ExplorerRectProbeResult::RegisteredInOverflow;
            }
            let x = (pos_res & 0xFFFF) as u16 as i16 as i32;
            let y = ((pos_res >> 16) & 0xFFFF) as u16 as i16 as i32;
            if let Some(ov) = visible_overflow_rect
                && ov.right > ov.left
                && ov.bottom > ov.top
                && x >= ov.left - 2
                && x < ov.right + 2
                && y >= ov.top - 2
                && y < ov.bottom + 2
            {
                return ExplorerRectProbeResult::RegisteredInOverflow;
            }
            if let Some(tr) = primary_tray_rect
                && tr.right > tr.left
                && tr.bottom > tr.top
                && x >= tr.left - 4
                && x < tr.right + 4
                && y >= tr.top - 4
                && y < tr.bottom + 4
            {
                ExplorerRectProbeResult::VisibleOnPrimaryTaskbar {
                    x,
                    y,
                    width,
                    height,
                }
            } else {
                ExplorerRectProbeResult::RegisteredInOverflow
            }
        }
    }
}

/// Guards against Windows builds where `Shell_NotifyIconGetRect` returns the overflow chevron's
/// screen coordinates for every collapsed icon: whenever two or more distinct icons report the
/// exact same `(x, y)` coordinate, downgrade all of them to `RegisteredInOverflow`.
pub(in crate::tray) fn deduplicate_shared_chevron_rect_coords(
    probes: &mut [ExplorerRectProbeResult],
) {
    let mut coord_counts: HashMap<(i32, i32), usize> = HashMap::new();
    for probe in probes.iter() {
        if let ExplorerRectProbeResult::VisibleOnPrimaryTaskbar { x, y, .. } = *probe {
            *coord_counts.entry((x, y)).or_insert(0) += 1;
        }
    }
    for probe in probes.iter_mut() {
        if let ExplorerRectProbeResult::VisibleOnPrimaryTaskbar { x, y, .. } = *probe
            && coord_counts.get(&(x, y)).copied().unwrap_or(0) >= 2
        {
            *probe = ExplorerRectProbeResult::RegisteredInOverflow;
        }
    }
}

pub(in crate::tray) fn query_explorer_rect_probe_context(
    explorer_hwnd: HWND,
) -> (Option<RECT>, Option<RECT>) {
    let mut tray_rc = RECT::default();
    let primary_tray_rect = if unsafe { GetWindowRect(explorer_hwnd, &mut tray_rc) }.is_ok()
        && tray_rc.right > tray_rc.left
        && tray_rc.bottom > tray_rc.top
    {
        Some(tray_rc)
    } else {
        None
    };

    let visible_overflow_rect = unsafe {
        FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), PCWSTR::null())
            .ok()
            .filter(|h| !h.0.is_null() && IsWindowVisible(*h).as_bool())
            .and_then(|h| {
                let mut rc = RECT::default();
                (GetWindowRect(h, &mut rc).is_ok() && rc.right > rc.left && rc.bottom > rc.top)
                    .then_some(rc)
            })
    };

    (primary_tray_rect, visible_overflow_rect)
}

/// Builds the exact Win11 x64 `shell32!Shell_NotifyIconGetRect` `WM_COPYDATA(dwData = 3)`
/// `(WPARAM, 40-byte payload)`: `WPARAM` MUST carry `hwnd` (matching `shell32.dll` on Win11 25H2,
/// which passes `WPARAM(0)` only for GUID-only queries where `hwnd == 0`).
#[inline]
pub(in crate::tray) fn build_explorer_rect_probe_payload(
    hwnd: isize,
    uid: u32,
    guid: GUID,
    msg: u32,
) -> (WPARAM, [u8; 40]) {
    let mut buf = [0u8; 40];
    buf[0..4].copy_from_slice(&SHELL_TRAY_DATA_SIGNATURE.to_le_bytes());
    buf[4..8].copy_from_slice(&msg.to_le_bytes());
    buf[8..12].copy_from_slice(&32u32.to_le_bytes());
    buf[16..20].copy_from_slice(&(hwnd as usize as u32).to_le_bytes());
    buf[20..24].copy_from_slice(&uid.to_le_bytes());
    buf[24..28].copy_from_slice(&guid.data1.to_le_bytes());
    buf[28..30].copy_from_slice(&guid.data2.to_le_bytes());
    buf[30..32].copy_from_slice(&guid.data3.to_le_bytes());
    buf[32..40].copy_from_slice(&guid.data4);
    (WPARAM(hwnd as usize), buf)
}

pub(in crate::tray) fn probe_explorer_notify_icon_rect_status(
    hwnd: isize,
    uid: u32,
    guid: GUID,
) -> ExplorerRectProbeResult {
    // While we borrow the native tray Explorer's taskbar / flyout are in an artificial state:
    // answer the neutral "registered, not on the taskbar" so no caller ever promotes, drops or
    // evicts an icon because of a layout Explorer only reports while WE present its windows.
    if crate::explorer_guard::is_native_tray_borrowed() {
        return ExplorerRectProbeResult::RegisteredInOverflow;
    }
    let Some(explorer_hwnd) = find_explorer_primary_tray_hwnd() else {
        return ExplorerRectProbeResult::NotRegistered;
    };
    let (primary_tray_rect, visible_overflow_rect) =
        query_explorer_rect_probe_context(explorer_hwnd);

    let probe_raw = |msg: u32| send_explorer_rect_probe(explorer_hwnd, hwnd, uid, guid, msg);

    let (sent_ok, size_res) = probe_raw(2);
    let size_probe = classify_explorer_rect_size_lresult(sent_ok, size_res);
    match size_probe {
        ExplorerRectSizeProbe::NotRegistered => ExplorerRectProbeResult::NotRegistered,
        ExplorerRectSizeProbe::CollapsedInOverflow => ExplorerRectProbeResult::RegisteredInOverflow,
        ExplorerRectSizeProbe::VisibleSize { .. } => {
            let (pos_ok, pos_res) = probe_raw(1);
            classify_explorer_rect_probe(
                size_probe,
                pos_ok,
                pos_res,
                primary_tray_rect,
                visible_overflow_rect,
            )
        }
    }
}

/// Checks whether Explorer currently hosts an icon identified by `guid`, returning whether it is
/// visible directly on `Shell_TrayWnd` or tucked in the overflow menu.
///
/// Important: On Windows, `Shell_NotifyIconGetRect` **ignores** `hWnd` and `uID` whenever
/// `guidItem` is non-zero! Therefore GUID probing must be done once per icon with `hWnd = 0`
/// and NEVER used to distinguish among candidate HWNDs of a process.
pub(super) fn probe_notify_icon_guid_rect_status(guid: GUID) -> ExplorerRectProbeResult {
    if guid.to_u128() == 0 {
        return ExplorerRectProbeResult::NotRegistered;
    }
    probe_explorer_notify_icon_rect_status(0, 0, guid)
}

pub(in crate::tray) fn probe_notify_icon_guid_rect(guid: GUID) -> bool {
    probe_notify_icon_guid_rect_status(guid).is_registered()
}

/// Returns the ordered `(candidates, len)` probe sequence for `probe_notify_icon_hwnd_rect_status`:
/// tries `[u]` first when `uid_opt` is `Some(u)` with `u != 0`, then falls back to `[0, 1, 2, 3]`
/// without duplicates so apps whose runtime `uID` drifted from `NotifyIconSettings` still probe.
pub(in crate::tray) fn rect_probe_uid_candidates(uid_opt: Option<u32>) -> ([u32; 6], usize) {
    match uid_opt {
        Some(u) if u != 0 => {
            let mut out = [0u32; 6];
            out[0] = u;
            let mut len = 1usize;
            for fallback in [0u32, 1, 2, 3] {
                if fallback != u {
                    out[len] = fallback;
                    len += 1;
                }
            }
            (out, len)
        }
        _ => ([0, 1, 2, 3, 100, 101], 6),
    }
}

/// Probes whether `hwnd` directly owns a `(hWnd, uID)` tray icon (with `guidItem = GUID_NULL`),
/// returning the matched `uID` together with its live `Shell_NotifyIconGetRect` status.
pub(in crate::tray) fn probe_notify_icon_hwnd_rect_status(
    hwnd: HWND,
    uid_opt: Option<u32>,
) -> Option<(u32, ExplorerRectProbeResult)> {
    if crate::explorer_guard::is_native_tray_borrowed() {
        return None; // neutral "unknown" — see `probe_explorer_notify_icon_rect_status`
    }
    let (candidates, len) = rect_probe_uid_candidates(uid_opt);
    for &u in &candidates[..len] {
        let status = probe_explorer_notify_icon_rect_status(hwnd.0 as isize, u, GUID::zeroed());
        if status.is_registered() {
            return Some((u, status));
        }
    }
    None
}

/// Probes whether `hwnd` directly owns a `(hWnd, uID)` tray icon (with `guidItem = GUID_NULL`).
pub(in crate::tray) fn probe_notify_icon_hwnd_rect(
    hwnd: HWND,
    uid_opt: Option<u32>,
) -> Option<u32> {
    probe_notify_icon_hwnd_rect_status(hwnd, uid_opt).map(|(u, _)| u)
}

pub(in crate::tray) fn probe_entry_explorer_rect_status(
    entry: &TrayIconEntry,
) -> ExplorerRectProbeResult {
    if let Some(guid) = entry.guid.as_deref().and_then(parse_guid_str) {
        return probe_notify_icon_guid_rect_status(guid);
    }
    if entry.hwnd != 0 {
        if entry.uid != 0 {
            return probe_explorer_notify_icon_rect_status(entry.hwnd, entry.uid, GUID::zeroed());
        }
        return probe_notify_icon_hwnd_rect_status(HWND(entry.hwnd as *mut c_void), None)
            .map(|(_, status)| status)
            .unwrap_or(ExplorerRectProbeResult::NotRegistered);
    }
    ExplorerRectProbeResult::NotRegistered
}

pub(in crate::tray) fn is_entry_registered_in_explorer(entry: &TrayIconEntry) -> bool {
    probe_entry_explorer_rect_status(entry).is_registered()
}

pub(in crate::tray) fn select_best_tray_helper_candidate(
    pids: &[u32],
    default_uid: u32,
    rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let mut best: Option<((u8, bool), ResolvedTrayOwner)> = None;
    for &pid in pids {
        if let Some(cands) = win_map.get(&pid) {
            for c in cands {
                if let Some((prio, cb_msg, ver, auth)) = classify_tray_helper_window_meta(
                    &c.class_name,
                    c.is_message_only,
                    c.is_visible,
                    c.width,
                    c.height,
                ) && best.is_none_or(|(best_key, _)| (prio, auth) > best_key)
                {
                    best = Some((
                        (prio, auth),
                        ResolvedTrayOwner {
                            hwnd: c.hwnd,
                            uid: default_uid,
                            callback_message: cb_msg,
                            version: ver,
                            rect_probe,
                            authoritative_class: auth,
                            priority: prio,
                        },
                    ));
                }
            }
        }
    }
    best.map(|(_, owner)| owner)
}

/// Fallback owner selector strictly for dedicated tray executables (`*_system_tray.exe`,
/// `*-tray.exe`, `ravcpl64.exe`, etc.) whose hidden MFC / WinUI host window may have a non-zero
/// bounding rect (so generic `0x0` classification skipped it). Never selects plumbing classes.
pub(in crate::tray) fn select_dedicated_tray_fallback_owner(
    pids: &[u32],
    default_uid: u32,
    rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let mut best: Option<(u8, ResolvedTrayOwner)> = None;
    for &pid in pids {
        let Some(cands) = win_map.get(&pid) else {
            continue;
        };
        for c in cands {
            let lower = c.class_name.trim().to_ascii_lowercase();
            if lower.is_empty() || is_plumbing_window_class(&lower) {
                continue;
            }
            let prio = if c.is_message_only {
                58
            } else if !c.is_visible {
                54
            } else {
                45
            };
            if best.is_none_or(|(best_prio, _)| prio > best_prio) {
                best = Some((
                    prio,
                    ResolvedTrayOwner {
                        hwnd: c.hwnd,
                        uid: default_uid,
                        callback_message: DEFAULT_TRAY_CALLBACK_MSG,
                        version: 0,
                        rect_probe,
                        authoritative_class: false,
                        priority: prio,
                    },
                ));
            }
        }
    }
    best.map(|(_, owner)| owner)
}

pub(in crate::tray) fn resolve_owner_from_candidates(
    pids: &[u32],
    uid_opt: Option<u32>,
    guid_opt: Option<GUID>,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let guid_rect_probe = guid_opt
        .map(probe_notify_icon_guid_rect_status)
        .unwrap_or(ExplorerRectProbeResult::NotRegistered);
    resolve_owner_from_candidates_with_guid_proof(pids, uid_opt, guid_rect_probe, win_map)
}

pub(super) fn resolve_owner_from_candidates_with_guid_proof(
    pids: &[u32],
    uid_opt: Option<u32>,
    guid_rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> Option<ResolvedTrayOwner> {
    let default_uid = uid_opt.unwrap_or(0);

    // 1. Probe non-plumbing candidate windows with `(hWnd, uID)` ONLY (`guidItem = 0`), because
    //    `Shell_NotifyIconGetRect` ignores `hWnd` when `guidItem != 0` and would otherwise falsely
    //    match the first `EnumWindows` window (e.g. `Default IME` or `Chrome_WidgetWin_1`) instead
    //    of the dedicated `HWND_MESSAGE` tray helper (`tray_icon_window`).
    let mut best_verified: Option<((u8, bool), ResolvedTrayOwner)> = None;
    for &pid in pids {
        if let Some(cands) = win_map.get(&pid) {
            for c in cands {
                if is_plumbing_window_class(&c.class_name.to_ascii_lowercase()) {
                    continue;
                }
                let hwnd = HWND(c.hwnd as *mut c_void);
                if let Some((verified_uid, hwnd_rect_probe)) =
                    probe_notify_icon_hwnd_rect_status(hwnd, uid_opt)
                {
                    let (prio, cb_msg, ver, auth) = classify_tray_helper_window_meta(
                        &c.class_name,
                        c.is_message_only,
                        c.is_visible,
                        c.width,
                        c.height,
                    )
                    .unwrap_or((50, DEFAULT_TRAY_CALLBACK_MSG, 0, false));
                    if best_verified.is_none_or(|(best_k, _)| (prio, auth) > best_k) {
                        let effective_probe = if hwnd_rect_probe.is_visible_on_primary_taskbar() {
                            hwnd_rect_probe
                        } else if guid_rect_probe.is_visible_on_primary_taskbar() {
                            guid_rect_probe
                        } else {
                            hwnd_rect_probe
                        };
                        best_verified = Some((
                            (prio, auth),
                            ResolvedTrayOwner {
                                hwnd: c.hwnd,
                                uid: verified_uid,
                                callback_message: cb_msg,
                                version: ver,
                                rect_probe: effective_probe,
                                authoritative_class: auth,
                                priority: prio,
                            },
                        ));
                    }
                }
            }
        }
    }

    if let Some((_, owner)) = best_verified {
        return Some(owner);
    }

    // 2. For GUID-identified icons (or when Shell_TrayWnd is hidden), select the highest-priority
    //    dedicated tray helper window across EnumWindows & HWND_MESSAGE, preserving GUID rect proof.
    select_best_tray_helper_candidate(pids, default_uid, guid_rect_probe, win_map)
}
