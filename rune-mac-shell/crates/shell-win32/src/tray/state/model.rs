//! Core tray state data structures, record wrappers, and pure `NIM_DELETE` eviction / proxy
//! pruning predicates.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use windows::core::{GUID, PCWSTR};

use crate::icons::IconRgba;
use crate::pcwstr_to_string;

use super::super::core::{TrayBlinkTracker, TrayScanner};
use super::super::enumerate::NisItemMeta;
use super::super::types::{
    PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD, TrayIconEntry, TrayRuntimeKey,
};
use super::super::uia::ExplorerUiaTrayHint;

pub(in crate::tray) fn format_guid(g: &GUID) -> Option<String> {
    if g.to_u128() == 0 {
        return None;
    }
    Some(format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    ))
}

pub(in crate::tray) fn make_tray_id(hwnd: isize, uid: u32, guid: Option<&str>) -> String {
    if let Some(g) = guid {
        format!("guid:{g}")
    } else {
        format!("hwnd:{hwnd:#x}:uid:{uid}")
    }
}

pub(super) unsafe fn read_pwstr(ptr: *const u16) -> String {
    unsafe { pcwstr_to_string(PCWSTR(ptr)) }
}

pub(in crate::tray) type TrayChangeCallback = Arc<dyn Fn(Vec<TrayIconEntry>) + Send + Sync>;

#[derive(Clone)]
pub(in crate::tray) struct TapTrayRecord {
    pub(in crate::tray) entry: TrayIconEntry,
    /// Raw `NOTIFYICONDATAW::dwState` bitfield preserved across incremental `dwStateMask` updates.
    pub(in crate::tray) dw_state: u32,
    /// Straight-alpha RGBA8888 copy of the latest live icon for `ShellTrayBalloonEvent`.
    pub(in crate::tray) straight_icon_rgba: Option<(u32, u32, Vec<u8>)>,
}

#[derive(Clone)]
pub(in crate::tray) struct ProxyTrayRecord {
    pub(in crate::tray) entry: TrayIconEntry,
    pub(in crate::tray) explorer_synced: bool,
    pub(in crate::tray) explorer_missing_ticks: u8,
}

pub(in crate::tray) fn update_proxy_explorer_sync_state(
    rec: &mut ProxyTrayRecord,
    explorer_reachable: bool,
    registered_in_explorer: bool,
    hwnd_alive: bool,
) -> bool {
    if !explorer_reachable || !rec.entry.is_visible {
        rec.explorer_missing_ticks = 0;
        return false;
    }
    if registered_in_explorer {
        rec.explorer_synced = true;
        rec.explorer_missing_ticks = 0;
        return false;
    }
    // Never prune a proxy record whose owner HWND is still alive (`IsWindow(hwnd) == true`)
    // solely because hidden Win11 `Shell_TrayWnd` returned `NotRegistered` from
    // `GetScreenRectFromXamlElement`; only dead HWNDs (`!IsWindow`), unbound (`hwnd == 0`)
    // entries, or explicit `NIM_DELETE` messages may prune proxy entries.
    if rec.entry.hwnd != 0 && hwnd_alive {
        rec.explorer_missing_ticks = 0;
        return false;
    }
    if rec.explorer_synced {
        rec.explorer_missing_ticks = rec.explorer_missing_ticks.saturating_add(1);
    }
    rec.explorer_synced && rec.explorer_missing_ticks >= PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD
}

#[inline]
pub(in crate::tray) fn should_prune_proxy_record(
    rec: &ProxyTrayRecord,
    hwnd_alive: bool,
    unbound_dead: bool,
) -> bool {
    if rec.entry.hwnd != 0 {
        !hwnd_alive
    } else {
        unbound_dead
            || (rec.explorer_synced
                && rec.explorer_missing_ticks >= PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD)
    }
}

#[derive(Clone, Default)]
pub(in crate::tray) struct ProxyRectIdentity {
    pub(in crate::tray) id: String,
    pub(in crate::tray) hwnd: isize,
    pub(in crate::tray) uid: u32,
    pub(in crate::tray) guid: Option<String>,
    pub(in crate::tray) exe_key: String,
    pub(in crate::tray) pid: u32,
}

#[derive(Clone)]
pub(in crate::tray) struct LocalTrayLayoutEntry {
    pub(in crate::tray) entry: TrayIconEntry,
    pub(in crate::tray) ui_order: usize,
}

#[derive(Clone, Default)]
pub(in crate::tray) struct ProxyVisualState {
    pub(in crate::tray) has_ever_had_visible_icon: bool,
    pub(in crate::tray) last_visible_icon: Option<IconRgba>,
    pub(in crate::tray) ghost_hold_since_ms: Option<u64>,
    pub(in crate::tray) blink: TrayBlinkTracker,
}

#[derive(Clone)]
pub(in crate::tray) enum TrayClearBlinkTarget {
    RuntimeKey(TrayRuntimeKey),
    EntryId(String),
}

/// Inputs of the pure `NIM_DELETE` eviction decision for ONE cached `NotifyIconSettings` row
/// ([`nis_delete_evicts_row`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NisDeleteEvictionInput {
    pub row_hwnd: isize,
    pub row_uid: u32,
    pub row_has_guid: bool,
    pub row_guid_matches_deleted: bool,
    /// The row's executable equals the deleted icon's executable (normalized paths).
    pub row_same_exe: bool,
    pub del_hwnd: isize,
    pub del_uid: u32,
    pub del_has_guid: bool,
    /// Another icon of the same executable still exists in ANY source (proxy / toolbar / NIS).
    pub has_sibling_icon: bool,
    /// Explorer's own XAML tray is rendered, so `Shell_NotifyIconGetRect` answers are meaningful.
    pub explorer_rendering: bool,
    /// `Shell_NotifyIconGetRect` still reports the row's icon (only meaningful while rendering).
    pub row_registered_in_explorer: bool,
}

/// Pure decision: does a `NIM_DELETE` of `(del_hwnd, del_uid, del_guid)` evict this NIS row?
///
/// - The exact identity (matching GUID, or matching `hwnd + uid`, or the row's unbound
///   `hwnd + uid == 0` placeholder for the same `hwnd`) is always evicted.
/// - Executable-wide fallbacks (unbound rows, or rows Explorer no longer reports while its tray is
///   rendering) apply ONLY when the executable has no other icon anywhere: a transient delete of
///   one icon must never wipe its siblings (e.g. `uid = 1` when `uid = 99` is deleted).
#[inline]
pub(crate) fn nis_delete_evicts_row(i: &NisDeleteEvictionInput) -> bool {
    let guid_hit = i.row_guid_matches_deleted;
    let hwnd_exact_hit = i.del_hwnd != 0 && i.row_hwnd == i.del_hwnd && i.row_uid == i.del_uid;
    let hwnd_zero_uid_hit =
        i.del_hwnd != 0 && i.row_hwnd == i.del_hwnd && i.row_uid == 0 && !i.row_has_guid;
    let unbound_exe_hit = i.row_same_exe
        && !i.has_sibling_icon
        && (i.del_hwnd == 0 || (i.row_hwnd == 0 && (!i.del_has_guid || !i.row_has_guid)));
    let explorer_deleted_same_exe =
        i.row_same_exe && !i.has_sibling_icon && i.explorer_rendering && !i.row_registered_in_explorer;
    guid_hit || hwnd_exact_hit || hwnd_zero_uid_hit || unbound_exe_hit || explorer_deleted_same_exe
}

pub(in crate::tray) struct TrayState {
    pub(in crate::tray) tap_items: HashMap<String, TapTrayRecord>,
    pub(in crate::tray) tap_order: Vec<String>,
    pub(in crate::tray) tap_visuals: HashMap<String, ProxyVisualState>,
    pub(in crate::tray) tap_active: bool,
    pub(in crate::tray) proxy_items: HashMap<String, ProxyTrayRecord>,
    pub(in crate::tray) proxy_order: Vec<String>,
    pub(in crate::tray) proxy_visuals: HashMap<String, ProxyVisualState>,
    pub(in crate::tray) com_items: HashMap<String, TrayIconEntry>,
    pub(in crate::tray) com_order: Vec<String>,
    pub(in crate::tray) deleted_identities: HashSet<String>,
    pub(in crate::tray) toolbar_scanner: TrayScanner,
    pub(in crate::tray) png_cache: HashMap<u64, IconRgba>,
    pub(in crate::tray) path_icon_cache: HashMap<String, Option<IconRgba>>,
    pub(in crate::tray) cached_nis_items: Vec<NisItemMeta>,
    /// Registry rows Explorer verified (rect / UIA) during the latest scan that ran while its
    /// native tray was rendering — see [`NisDedupeContext::explorer_verified_ids`].
    pub(in crate::tray) nis_explorer_verified_ids: HashSet<String>,
    pub(in crate::tray) cached_ui_order_by_identity: HashMap<String, usize>,
    pub(in crate::tray) cached_promoted_by_identity: HashMap<String, bool>,
    pub(in crate::tray) cached_uia_hints: Vec<ExplorerUiaTrayHint>,
    pub(in crate::tray) cached_show_all_tray_icons: bool,
    pub(in crate::tray) local_order_hints: HashMap<String, usize>,
    pub(in crate::tray) pending_local_override: Arc<Mutex<Option<Vec<LocalTrayLayoutEntry>>>>,
    pub(in crate::tray) pending_blink_clears: Arc<Mutex<Vec<TrayClearBlinkTarget>>>,
    pub(in crate::tray) known_nis_exes: HashSet<String>,
    pub(in crate::tray) last_live_nis_exes: HashSet<String>,
    pub(in crate::tray) last_live_nis_pids: HashSet<u32>,
    /// Non-Explorer process PIDs associated with each cached `NotifyIconSettings` row (`entry.id`).
    pub(in crate::tray) nis_pids_by_id: HashMap<String, Vec<u32>>,
    /// Last known owner PID per live tray slot `id` so kernel exit events can evict icons even
    /// after `GetWindowThreadProcessId` on a destroyed `HWND` returns `0`.
    pub(in crate::tray) tracked_pids_by_id: HashMap<String, u32>,
    pub(in crate::tray) nis_initialized: bool,
    pub(in crate::tray) nis_explorer_reachable: bool,
    pub(in crate::tray) liveness_tick_counter: u32,
    pub(in crate::tray) strict_live_only: bool,
    pub(in crate::tray) initial_summary_logged: bool,
    pub(in crate::tray) last_logged_membership: Vec<String>,
    pub(in crate::tray) icon_target_px: u32,
    /// Test-only knob (`false` in production): never consult the live registry, process list or
    /// Explorer UIA for `NotifyIconSettings` liveness rescans, so a hand-built fixture
    /// (`cached_nis_items` / `cached_uia_hints`) stays exactly as written regardless of what is
    /// installed, running or pinned on the machine running the tests.
    pub(in crate::tray) hermetic_nis_cache: bool,
    pub(in crate::tray) shared_snapshot: Arc<RwLock<Vec<TrayIconEntry>>>,
    pub(in crate::tray) proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pub(in crate::tray) on_change: TrayChangeCallback,
}
