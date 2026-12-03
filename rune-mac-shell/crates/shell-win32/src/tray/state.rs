use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION, NOTIFYICON_VERSION_4};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow};
use windows::core::{GUID, PCWSTR};
use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::icons::{IconRgba, extract_tray_stage_c_fallback_icon};
use crate::pcwstr_to_string;
use crate::window_tracker::normalize_path_key;

use super::click::{attach_version_to_verified_callback, forget_tray_reregister_useless, is_hwnd_token_alive, normalize_tray_protocol_version, prune_verified_tray_callbacks, record_verified_tray_callback};
use super::core::{TrayBlinkTracker, TrayIconFrame, TrayScanner, compute_tray_frame_hash, decode_tray_hicon_frame};
use super::enumerate::{ExplorerRectProbeResult, NisDedupeContext, NisItemMeta, classify_nis_rows, dedupe_nis_rows, deduplicate_shared_chevron_rect_coords, enumerate_notify_icon_settings_cached, find_notify_icon_snapshot_icon, is_entry_registered_in_explorer, is_windows_show_all_tray_icons_enabled, log_nis_merge_drops, lookup_cached_identity_value, probe_entry_explorer_rect_status, probe_notify_icon_guid_rect, sanitize_tray_tooltip, should_include_unmatched_nis_item, snapshot_running_exe_pids};
use super::proxy::{ParsedShellTrayEvent, is_excluded_proxy_exe};
use super::tap_protocol::{
    TAP_NIF_ICON, TAP_NIF_INFO, TAP_NIF_MESSAGE, TAP_NIF_STATE, TAP_NIF_TIP, TAP_NIM_ADD,
    TAP_NIM_DELETE, TAP_NIM_MODIFY, TAP_NIM_SETFOCUS, TAP_NIM_SETVERSION, TAP_NIS_HIDDEN,
    TapNotifyIcon, guid_from_windows_bytes,
};
use super::tracker::NotifyItem;
use super::types::{BLANK_FRAME_HASH, EXPLORER_SYNC_PROBE_STRIDE, EXPLORER_UIA_ONLY_PROBE_STRIDE, NIF_ICON_FLAG, NIF_MESSAGE_FLAG, NIF_STATE_FLAG, NIF_TIP_FLAG, NIS_HIDDEN_FLAG, NOTIFYICON_VERSION_3, PROXY_EXPLORER_MISSING_PRUNE_THRESHOLD, ShellTrayBalloonEvent, TRAY_GHOST_HOLD_MS, TrayIconEntry, TrayRuntimeKey, classify_explorer_allowlisted_guid, explorer_tray_is_rendering, find_bluetooth_notification_area_hwnd, is_bluetooth_notification_area_enabled, monotonic_ms_now, normalized_guid_string, parse_guid_str, resolve_notify_icon_exe_path, within_taskbar_created_grace};
use super::uia::{ExplorerUiaTrayHint, LAST_MODIFY_LABEL_LEARN_MS, learned_overflow_tray_labels, match_explorer_uia_hint_status, matches_explorer_uia_hint, normalized_exe_label_key, persist_tray_label, query_explorer_live_uia_tray_hints, uia_match_exe_stem};

// ---------------------------------------------------------------------------
// INotificationCb COM Object & Multi-Tier Live TrayTracker
// ---------------------------------------------------------------------------

pub(super) fn format_guid(g: &GUID) -> Option<String> {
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

pub(super) fn make_tray_id(hwnd: isize, uid: u32, guid: Option<&str>) -> String {
    if let Some(g) = guid {
        format!("guid:{g}")
    } else {
        format!("hwnd:{hwnd:#x}:uid:{uid}")
    }
}

unsafe fn read_pwstr(ptr: *const u16) -> String {
    unsafe { pcwstr_to_string(PCWSTR(ptr)) }
}

pub(super) type TrayChangeCallback = Arc<dyn Fn(Vec<TrayIconEntry>) + Send + Sync>;

#[derive(Clone)]
pub(super) struct TapTrayRecord {
    pub(super) entry: TrayIconEntry,
    /// Raw `NOTIFYICONDATAW::dwState` bitfield preserved across incremental `dwStateMask` updates.
    pub(super) dw_state: u32,
    /// Straight-alpha RGBA8888 copy of the latest live icon for `ShellTrayBalloonEvent`.
    pub(super) straight_icon_rgba: Option<(u32, u32, Vec<u8>)>,
}

#[derive(Clone)]
pub(super) struct ProxyTrayRecord {
    pub(super) entry: TrayIconEntry,
    pub(super) explorer_synced: bool,
    pub(super) explorer_missing_ticks: u8,
}

pub(super) fn update_proxy_explorer_sync_state(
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
pub(super) fn should_prune_proxy_record(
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
pub(super) struct ProxyRectIdentity {
    pub(super) id: String,
    pub(super) hwnd: isize,
    pub(super) uid: u32,
    pub(super) guid: Option<String>,
    pub(super) exe_key: String,
    pub(super) pid: u32,
    pub(super) tid: u32,
}

#[derive(Clone)]
pub(super) struct LocalTrayLayoutEntry {
    pub(super) entry: TrayIconEntry,
    pub(super) ui_order: usize,
}

#[derive(Clone, Default)]
pub(super) struct ProxyVisualState {
    pub(super) has_ever_had_visible_icon: bool,
    pub(super) last_visible_icon: Option<IconRgba>,
    pub(super) ghost_hold_since_ms: Option<u64>,
    pub(super) blink: TrayBlinkTracker,
}

#[derive(Clone)]
pub(super) enum TrayClearBlinkTarget {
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

pub(super) struct TrayState {
    pub(super) tap_items: HashMap<String, TapTrayRecord>,
    pub(super) tap_order: Vec<String>,
    pub(super) tap_visuals: HashMap<String, ProxyVisualState>,
    pub(super) tap_active: bool,
    pub(super) proxy_items: HashMap<String, ProxyTrayRecord>,
    pub(super) proxy_order: Vec<String>,
    pub(super) proxy_visuals: HashMap<String, ProxyVisualState>,
    pub(super) com_items: HashMap<String, TrayIconEntry>,
    pub(super) com_order: Vec<String>,
    pub(super) deleted_identities: HashSet<String>,
    pub(super) toolbar_scanner: TrayScanner,
    pub(super) png_cache: HashMap<u64, IconRgba>,
    pub(super) path_icon_cache: HashMap<String, Option<IconRgba>>,
    pub(super) cached_nis_items: Vec<NisItemMeta>,
    /// Registry rows Explorer verified (rect / UIA) during the latest scan that ran while its
    /// native tray was rendering — see [`NisDedupeContext::explorer_verified_ids`].
    pub(super) nis_explorer_verified_ids: HashSet<String>,
    pub(super) cached_ui_order_by_identity: HashMap<String, usize>,
    pub(super) cached_promoted_by_identity: HashMap<String, bool>,
    pub(super) cached_uia_hints: Vec<ExplorerUiaTrayHint>,
    pub(super) cached_show_all_tray_icons: bool,
    pub(super) local_order_hints: HashMap<String, usize>,
    pub(super) pending_local_override: Arc<Mutex<Option<Vec<LocalTrayLayoutEntry>>>>,
    pub(super) pending_blink_clears: Arc<Mutex<Vec<TrayClearBlinkTarget>>>,
    pub(super) known_nis_exes: HashSet<String>,
    pub(super) last_live_nis_exes: HashSet<String>,
    pub(super) last_live_nis_pids: HashSet<u32>,
    pub(super) nis_initialized: bool,
    pub(super) nis_explorer_reachable: bool,
    pub(super) liveness_tick_counter: u32,
    pub(super) strict_live_only: bool,
    pub(super) initial_summary_logged: bool,
    pub(super) last_logged_membership: Vec<String>,
    pub(super) icon_target_px: u32,
    /// Test-only knob (`false` in production): never consult the live registry, process list or
    /// Explorer UIA for `NotifyIconSettings` liveness rescans, so a hand-built fixture
    /// (`cached_nis_items` / `cached_uia_hints`) stays exactly as written regardless of what is
    /// installed, running or pinned on the machine running the tests.
    pub(super) hermetic_nis_cache: bool,
    pub(super) shared_snapshot: Arc<RwLock<Vec<TrayIconEntry>>>,
    pub(super) proxy_identities: Arc<RwLock<Vec<ProxyRectIdentity>>>,
    pub(super) on_change: TrayChangeCallback,
}

impl TrayState {
    pub(super) fn identity_tokens(hwnd: isize, uid: u32, guid_str: Option<&str>, exe_name: &str) -> Vec<String> {
        let mut out = Vec::with_capacity(2);
        if let Some(g) = guid_str
            && !g.is_empty()
        {
            out.push(format!("guid:{}", g.trim().trim_matches(['{', '}']).to_ascii_lowercase()));
        }
        if hwnd != 0 {
            out.push(format!("hwnd:{hwnd:#x}:uid:{uid}"));
        }
        // Only fall back to an executable-wide token when neither `guid` nor `hwnd` identifies
        // the specific tray icon, preventing a transient `NIM_DELETE` from tombstoning sibling
        // or recreated icons of the same process.
        if out.is_empty() {
            let norm_exe = normalize_path_key(Path::new(exe_name));
            if !norm_exe.is_empty() {
                out.push(format!("exe:{norm_exe}"));
            }
        }
        out
    }

    /// Live proxy registrations in the shape [`classify_nis_rows`] compares them against
    /// the cached registry rows.
    pub(super) fn nis_dedupe_context(&self) -> NisDedupeContext {
        let mut ctx = NisDedupeContext {
            explorer_verified_ids: self.nis_explorer_verified_ids.clone(),
            ..Default::default()
        };
        for rec in self.tap_items.values() {
            let e = &rec.entry;
            if !e.is_visible {
                // Explicitly hidden via `NIS_HIDDEN`: suppress matching exact NIS row so a hidden
                // app icon does not reappear through stale registry snapshots.
                if (rec.dw_state & TAP_NIS_HIDDEN) != 0 {
                    if let Some(g) = normalized_guid_string(e.guid.as_deref()).filter(|g| !g.is_empty()) {
                        ctx.proxy_guids.insert(g);
                    } else if e.hwnd != 0 {
                        ctx.proxy_slots.insert((e.hwnd, e.uid));
                    }
                }
                continue;
            }
            let file_name = Path::new(&e.exe_name)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let norm_exe = normalize_path_key(Path::new(&e.exe_name));
            if !file_name.is_empty() {
                ctx.proxy_file_names.insert(file_name.clone());
            }
            if !norm_exe.is_empty() {
                ctx.proxy_exes.insert(norm_exe);
            }
            match normalized_guid_string(e.guid.as_deref()).filter(|g| !g.is_empty()) {
                Some(g) => {
                    ctx.proxy_guids.insert(g);
                }
                None => {
                    if e.hwnd != 0 {
                        ctx.proxy_slots.insert((e.hwnd, e.uid));
                    }
                    if !file_name.is_empty() {
                        ctx.proxy_exe_uids.insert((file_name, e.uid));
                    }
                }
            }
        }
        for rec in self.proxy_items.values() {
            if !rec.entry.is_visible {
                continue;
            }
            let e = &rec.entry;
            let file_name = Path::new(&e.exe_name)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let norm_exe = normalize_path_key(Path::new(&e.exe_name));
            if !file_name.is_empty() {
                ctx.proxy_file_names.insert(file_name.clone());
            }
            if !norm_exe.is_empty() {
                ctx.proxy_exes.insert(norm_exe);
            }
            match normalized_guid_string(e.guid.as_deref()).filter(|g| !g.is_empty()) {
                Some(g) => {
                    ctx.proxy_guids.insert(g);
                }
                None => {
                    if e.hwnd != 0 {
                        ctx.proxy_slots.insert((e.hwnd, e.uid));
                    }
                    if !file_name.is_empty() {
                        ctx.proxy_exe_uids.insert((file_name, e.uid));
                    }
                }
            }
        }
        ctx
    }

    pub(super) fn is_entry_tombstoned(&self, entry: &TrayIconEntry) -> bool {
        if self.deleted_identities.is_empty() {
            return false;
        }
        Self::identity_tokens(entry.hwnd, entry.uid, entry.guid.as_deref(), &entry.exe_name)
            .iter()
            .any(|tok| self.deleted_identities.contains(tok))
    }

    pub(super) fn set_tap_active(&mut self, active: bool) {
        self.tap_active = active;
    }

    pub(super) fn find_tap_key(&self, hwnd: isize, uid: u32, guid_str: Option<&str>) -> String {
        let preferred = make_tray_id(hwnd, uid, guid_str);
        if self.tap_items.contains_key(&preferred) {
            return preferred;
        }
        if let Some(g) = guid_str
            && let Some((existing_key, _)) = self
                .tap_items
                .iter()
                .find(|(_, rec)| rec.entry.guid.as_deref() == Some(g))
        {
            return existing_key.clone();
        }
        if hwnd != 0
            && let Some((existing_key, _)) = self
                .tap_items
                .iter()
                .find(|(_, rec)| rec.entry.hwnd == hwnd && rec.entry.uid == uid)
        {
            return existing_key.clone();
        }
        preferred
    }

    /// Merges an authoritative `Shell_NotifyIconW` event received from `tray_tap.dll` into
    /// [`TrayState`], returning `(optional_updated_snapshot, optional_balloon_event)`.
    pub(super) fn apply_tap_event(
        &mut self,
        ev: &TapNotifyIcon,
        exe_name: String,
    ) -> (Option<Vec<TrayIconEntry>>, Option<ShellTrayBalloonEvent>) {
        let hwnd = ev.owner_hwnd as isize;
        let guid_str = ev
            .guid_bytes
            .as_ref()
            .map(guid_from_windows_bytes)
            .and_then(|g| format_guid(&g));
        if hwnd == 0 && guid_str.is_none() {
            return (None, None);
        }
        if !exe_name.is_empty() && is_excluded_proxy_exe(&exe_name, guid_str.as_deref()) {
            return (None, None);
        }

        let key = self.find_tap_key(hwnd, ev.uid, guid_str.as_deref());

        if ev.dw_message == TAP_NIM_DELETE {
            let removed_tap = self.tap_items.remove(&key);
            if removed_tap.is_some() {
                self.tap_order.retain(|k| k != &key);
            }
            self.tap_visuals.remove(&key);

            let proxy_key = self.find_proxy_key(hwnd, ev.uid, guid_str.as_deref());
            if self.proxy_items.remove(&proxy_key).is_some() {
                self.proxy_order.retain(|k| k != &proxy_key);
            }
            self.proxy_visuals.remove(&proxy_key);

            let transient_rereg =
                within_taskbar_created_grace(monotonic_ms_now()) && !explorer_tray_is_rendering();
            if transient_rereg {
                crate::logger::log_info(format!(
                    "tray tap NIM_DELETE hwnd=0x{hwnd:x} uid={} exe='{exe_name}' treated as TaskbarCreated re-registration (registry row kept)",
                    ev.uid
                ));
                return (self.rebuild_and_commit(false, false, false), None);
            }

            let effective_exe = if !exe_name.is_empty() {
                exe_name
            } else if let Some(exe) = removed_tap
                .as_ref()
                .map(|r| r.entry.exe_name.clone())
                .filter(|s| !s.is_empty())
            {
                exe
            } else {
                self.cached_nis_items
                    .iter()
                    .find(|m| {
                        !m.entry.exe_name.is_empty()
                            && ((guid_str.is_some() && m.entry.guid == guid_str)
                                || (hwnd != 0 && m.entry.hwnd == hwnd))
                    })
                    .map(|m| m.entry.exe_name.clone())
                    .unwrap_or_default()
            };

            let norm_del_exe = normalize_path_key(Path::new(&effective_exe));
            let is_deleted_identity = |h: isize, u: u32, g: Option<&str>| {
                (guid_str.is_some() && g == guid_str.as_deref()) || (hwnd != 0 && h == hwnd && u == ev.uid)
            };
            let has_sibling_icon = !norm_del_exe.is_empty()
                && (self.tap_items.values().any(|rec| {
                    rec.entry.is_visible
                        && normalize_path_key(Path::new(&rec.entry.exe_name)) == norm_del_exe
                        && !is_deleted_identity(
                            rec.entry.hwnd,
                            rec.entry.uid,
                            rec.entry.guid.as_deref(),
                        )
                }) || self.proxy_items.values().any(|rec| {
                    rec.entry.is_visible
                        && normalize_path_key(Path::new(&rec.entry.exe_name)) == norm_del_exe
                        && !is_deleted_identity(
                            rec.entry.hwnd,
                            rec.entry.uid,
                            rec.entry.guid.as_deref(),
                        )
                }) || self.com_items.values().any(|item| {
                    normalize_path_key(Path::new(&item.exe_name)) == norm_del_exe
                        && !is_deleted_identity(item.hwnd, item.uid, item.guid.as_deref())
                }) || self.cached_nis_items.iter().any(|meta| {
                    let row_guid = meta.entry.guid.as_deref();
                    let identifiable = (meta.entry.hwnd != 0 || row_guid.is_some())
                        && (meta.entry.uid != 0 || row_guid.is_some());
                    identifiable
                        && normalize_path_key(Path::new(&meta.entry.exe_name)) == norm_del_exe
                        && !is_deleted_identity(meta.entry.hwnd, meta.entry.uid, row_guid)
                }));

            let exe_for_tombstone = if has_sibling_icon {
                ""
            } else {
                effective_exe.as_str()
            };
            for tok in Self::identity_tokens(hwnd, ev.uid, guid_str.as_deref(), exe_for_tombstone) {
                self.deleted_identities.insert(tok);
            }

            let matching_com: Vec<String> = self
                .com_items
                .iter()
                .filter(|(_, item)| {
                    (guid_str.is_some() && item.guid == guid_str)
                        || (hwnd != 0 && item.hwnd == hwnd && item.uid == ev.uid)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for ck in matching_com {
                self.com_items.remove(&ck);
                self.com_order.retain(|k| k != &ck);
            }

            let explorer_rendering = explorer_tray_is_rendering();
            let mut evicted_nis_tokens: Vec<String> = Vec::new();
            self.cached_nis_items.retain(|meta| {
                let same_exe = !norm_del_exe.is_empty()
                    && normalize_path_key(Path::new(&meta.entry.exe_name)) == norm_del_exe;
                let should_evict = nis_delete_evicts_row(&NisDeleteEvictionInput {
                    row_hwnd: meta.entry.hwnd,
                    row_uid: meta.entry.uid,
                    row_has_guid: meta.entry.guid.is_some(),
                    row_guid_matches_deleted: guid_str.is_some() && meta.entry.guid == guid_str,
                    row_same_exe: same_exe,
                    del_hwnd: hwnd,
                    del_uid: ev.uid,
                    del_has_guid: guid_str.is_some(),
                    has_sibling_icon,
                    explorer_rendering,
                    row_registered_in_explorer: explorer_rendering
                        && same_exe
                        && !has_sibling_icon
                        && is_entry_registered_in_explorer(&meta.entry),
                });
                if should_evict {
                    let norm_evicted_exe =
                        normalize_path_key(&resolve_notify_icon_exe_path(&meta.entry.exe_name));
                    let norm_evicted_guid = normalized_guid_string(meta.entry.guid.as_deref());
                    if let Some(ord) = meta.ui_order {
                        if let Some(ref g) = norm_evicted_guid {
                            self.cached_ui_order_by_identity
                                .entry(format!("guid:{g}"))
                                .or_insert(ord);
                        }
                        if !norm_evicted_exe.is_empty() {
                            self.cached_ui_order_by_identity
                                .entry(format!("exe_uid:{norm_evicted_exe}#{}", meta.entry.uid))
                                .or_insert(ord);
                            if meta.explorer_allowlisted_guid.is_none() {
                                self.cached_ui_order_by_identity
                                    .entry(format!("exe:{norm_evicted_exe}"))
                                    .or_insert(ord);
                            }
                        }
                    }
                    if let Some(promo) = meta.explicit_reg_promoted {
                        if let Some(ref g) = norm_evicted_guid {
                            self.cached_promoted_by_identity
                                .entry(format!("guid:{g}"))
                                .or_insert(promo);
                        }
                        if !norm_evicted_exe.is_empty() {
                            self.cached_promoted_by_identity
                                .entry(format!("exe_uid:{norm_evicted_exe}#{}", meta.entry.uid))
                                .or_insert(promo);
                            if meta.explorer_allowlisted_guid.is_none() {
                                self.cached_promoted_by_identity
                                    .entry(format!("exe:{norm_evicted_exe}"))
                                    .or_insert(promo);
                            }
                        }
                    }
                    evicted_nis_tokens.extend(Self::identity_tokens(
                        meta.entry.hwnd,
                        meta.entry.uid,
                        meta.entry.guid.as_deref(),
                        &meta.entry.exe_name,
                    ));
                }
                !should_evict
            });
            for tok in evicted_nis_tokens {
                self.deleted_identities.insert(tok);
            }

            return (self.rebuild_and_commit(false, false, false), None);
        }

        if ev.dw_message == TAP_NIM_SETFOCUS {
            return (None, None);
        }

        if ev.dw_message == TAP_NIM_SETVERSION {
            let ver = normalize_tray_protocol_version(ev.u_timeout_or_version);
            let mut updated_any = false;
            if let Some(rec) = self.tap_items.get_mut(&key) {
                if rec.entry.version != ver {
                    rec.entry.version = ver;
                    updated_any = true;
                }
                if rec.entry.callback_message != 0 {
                    record_verified_tray_callback(
                        &rec.entry.id,
                        rec.entry.hwnd,
                        rec.entry.uid,
                        rec.entry.callback_message,
                        ver,
                        true,
                    );
                }
            }
            let proxy_key = self.find_proxy_key(hwnd, ev.uid, guid_str.as_deref());
            if let Some(rec) = self.proxy_items.get_mut(&proxy_key) {
                if rec.entry.version != ver {
                    rec.entry.version = ver;
                    updated_any = true;
                }
                if rec.entry.callback_message != 0 {
                    record_verified_tray_callback(
                        &rec.entry.id,
                        rec.entry.hwnd,
                        rec.entry.uid,
                        rec.entry.callback_message,
                        ver,
                        true,
                    );
                }
            }
            for meta in &mut self.cached_nis_items {
                if (guid_str.is_some() && meta.entry.guid == guid_str)
                    || (hwnd != 0 && meta.entry.hwnd == hwnd && meta.entry.uid == ev.uid)
                {
                    if meta.entry.version != ver {
                        meta.entry.version = ver;
                        updated_any = true;
                    }
                    attach_version_to_verified_callback(&meta.entry, ver);
                }
            }
            let commit = if updated_any {
                self.rebuild_and_commit(false, false, false)
            } else {
                None
            };
            return (commit, None);
        }

        if ev.dw_message != TAP_NIM_ADD && ev.dw_message != TAP_NIM_MODIFY {
            return (None, None);
        }

        let prev_rec = self.tap_items.get(&key).cloned();
        let prev = prev_rec.as_ref().map(|r| &r.entry);

        // Resolve executable path (prefer live PID query -> previous tap record -> matching NIS/COM/Proxy).
        let resolved_exe = if !exe_name.is_empty() {
            exe_name
        } else if let Some(exe) = prev.map(|e| e.exe_name.clone()).filter(|s| !s.is_empty()) {
            exe
        } else {
            self.cached_nis_items
                .iter()
                .find(|m| {
                    !m.entry.exe_name.is_empty()
                        && ((guid_str.is_some() && m.entry.guid == guid_str)
                            || (hwnd != 0 && m.entry.hwnd == hwnd && (m.entry.uid == ev.uid || m.entry.uid == 0)))
                })
                .map(|m| m.entry.exe_name.clone())
                .unwrap_or_default()
        };
        if !resolved_exe.is_empty() && is_excluded_proxy_exe(&resolved_exe, guid_str.as_deref()) {
            return (None, None);
        }

        if ev.dw_message == TAP_NIM_ADD {
            self.retire_explorer_seed_rows_of_owner(hwnd, ev.uid, guid_str.as_deref());
        }

        let prev_dw_state = prev_rec.as_ref().map(|r| r.dw_state).unwrap_or(0);
        let next_dw_state = if (ev.u_flags & TAP_NIF_STATE) != 0 {
            let mask = ev.dw_state_mask;
            (prev_dw_state & !mask) | (ev.dw_state & mask)
        } else {
            prev_dw_state
        };
        let requested_visible = (next_dw_state & TAP_NIS_HIDDEN) == 0;

        if ev.dw_message == TAP_NIM_ADD || (prev.is_some() && requested_visible) {
            for tok in Self::identity_tokens(hwnd, ev.uid, guid_str.as_deref(), &resolved_exe) {
                self.deleted_identities.remove(&tok);
            }
            if ev.dw_message == TAP_NIM_ADD && !resolved_exe.is_empty() {
                let norm_add_exe = normalize_path_key(Path::new(&resolved_exe));
                if !norm_add_exe.is_empty() {
                    self.deleted_identities.remove(&format!("exe:{norm_add_exe}"));
                }
            }
        }

        let callback_message = if (ev.u_flags & TAP_NIF_MESSAGE) != 0 && ev.u_callback_message != 0 {
            ev.u_callback_message
        } else {
            prev.map(|e| e.callback_message).unwrap_or(0)
        };
        let mut version = prev.map(|e| e.version).unwrap_or(0);
        if version == 0 && ev.dw_message == TAP_NIM_ADD {
            let norm_v = normalize_tray_protocol_version(ev.u_timeout_or_version);
            if norm_v == NOTIFYICON_VERSION_3 || norm_v == NOTIFYICON_VERSION_4 {
                version = norm_v;
            }
        }

        let tooltip = if (ev.u_flags & TAP_NIF_TIP) != 0 {
            let cleaned = sanitize_tray_tooltip(&ev.tip);
            if !cleaned.is_empty() {
                cleaned
            } else {
                prev.map(|e| e.tooltip.clone()).unwrap_or_default()
            }
        } else {
            prev.map(|e| e.tooltip.clone()).unwrap_or_default()
        };

        let final_hwnd = if hwnd != 0 {
            hwnd
        } else {
            prev.map(|e| e.hwnd).unwrap_or(0)
        };
        let merged_guid = guid_str.or_else(|| prev.and_then(|e| e.guid.clone()));

        let now_ms = monotonic_ms_now();
        let mut straight_icon_rgba = prev_rec
            .as_ref()
            .and_then(|r| r.straight_icon_rgba.clone());

        let (icon, is_blank_frame, is_visible, frame_hash) = if (ev.u_flags & TAP_NIF_ICON) != 0 {
            let visual = self.tap_visuals.entry(key.clone()).or_default();
            if let Some(ref tap_ic) = ev.icon_rgba {
                let premul = IconRgba::from_straight_rgba(
                    tap_ic.width as u32,
                    tap_ic.height as u32,
                    &tap_ic.pixels,
                );
                let h = compute_tray_frame_hash(Some(&premul));
                if h != BLANK_FRAME_HASH {
                    visual.has_ever_had_visible_icon = true;
                    visual.last_visible_icon = Some(premul.clone());
                    visual.ghost_hold_since_ms = None;
                    straight_icon_rgba = Some((
                        tap_ic.width as u32,
                        tap_ic.height as u32,
                        tap_ic.pixels.clone(),
                    ));
                    (Some(premul), false, requested_visible, h)
                } else {
                    visual.ghost_hold_since_ms = None;
                    (None, true, requested_visible, BLANK_FRAME_HASH)
                }
            } else if visual.has_ever_had_visible_icon {
                // DLL sets `has_icon_rgba = 0` when an app swaps in a fully transparent blink-off
                // icon (`all(a == 0)`): preserve intentional blank frame without Stage-C fallback.
                visual.ghost_hold_since_ms = None;
                (None, true, requested_visible, BLANK_FRAME_HASH)
            } else {
                let fallback_icon = prev.and_then(|e| e.icon.clone()).or_else(|| {
                    if self.hermetic_nis_cache {
                        None
                    } else {
                        find_notify_icon_snapshot_icon(
                            final_hwnd,
                            ev.uid,
                            merged_guid.as_deref(),
                            self.icon_target_px,
                        )
                        .or_else(|| self.resolve_cached_path_icon(&resolved_exe))
                    }
                });
                let h = compute_tray_frame_hash(fallback_icon.as_ref());
                (fallback_icon, false, requested_visible, h)
            }
        } else {
            let visual = self.tap_visuals.entry(key.clone()).or_default();
            if !requested_visible {
                // Explicit `NIS_HIDDEN` via `NIF_STATE` hides the icon immediately.
                visual.ghost_hold_since_ms = None;
                let ic = prev.and_then(|e| e.icon.clone());
                let h = compute_tray_frame_hash(ic.as_ref());
                (ic, false, false, h)
            } else if prev.is_some_and(|p| p.is_blank_frame) {
                (None, true, true, BLANK_FRAME_HASH)
            } else {
                let ic = prev.and_then(|e| e.icon.clone()).or_else(|| {
                    if self.hermetic_nis_cache {
                        None
                    } else {
                        find_notify_icon_snapshot_icon(
                            final_hwnd,
                            ev.uid,
                            merged_guid.as_deref(),
                            self.icon_target_px,
                        )
                        .or_else(|| self.resolve_cached_path_icon(&resolved_exe))
                    }
                });
                let h = compute_tray_frame_hash(ic.as_ref());
                (ic, false, true, h)
            }
        };

        let visual = self.tap_visuals.entry(key.clone()).or_default();
        let (frame_revision, is_blinking) = if let Some(prev_entry) = prev {
            let mut rev = prev_entry.frame_revision.max(1);
            if frame_hash != prev_entry.frame_hash {
                rev = rev.saturating_add(1);
                let _ = visual.blink.record_transition(now_ms);
            }
            (rev, visual.blink.is_blinking)
        } else {
            (1, false)
        };

        if (ev.u_flags & TAP_NIF_MESSAGE) != 0 && callback_message != 0 {
            let version_verified =
                version == NOTIFYICON_VERSION_3 || version == NOTIFYICON_VERSION_4;
            record_verified_tray_callback(
                &key,
                final_hwnd,
                ev.uid,
                callback_message,
                version,
                version_verified,
            );
            if !resolved_exe.is_empty() {
                forget_tray_reregister_useless(&resolved_exe);
            }
        }

        let norm_exe_for_promo = if resolved_exe.is_empty() {
            String::new()
        } else {
            normalize_path_key(Path::new(&resolved_exe))
        };
        let is_explorer_allowlisted =
            classify_explorer_allowlisted_guid(merged_guid.as_deref()).is_some();
        let exe_stem_for_promo = uia_match_exe_stem(merged_guid.as_deref(), &resolved_exe);
        let initial_promoted = prev.map(|e| e.is_promoted).unwrap_or(false)
            || self.cached_show_all_tray_icons
            || lookup_cached_identity_value(
                &self.cached_promoted_by_identity,
                merged_guid.as_deref(),
                &resolved_exe,
                ev.uid,
            )
            .unwrap_or(false)
            || self.cached_nis_items.iter().any(|m| {
                m.is_promoted
                    && ((merged_guid.is_some() && m.entry.guid == merged_guid)
                        || (final_hwnd != 0 && m.entry.hwnd == final_hwnd && m.entry.uid == ev.uid)
                        || (!is_explorer_allowlisted
                            && !norm_exe_for_promo.is_empty()
                            && normalize_path_key(Path::new(&m.entry.exe_name))
                                == norm_exe_for_promo
                            && (m.entry.uid == 0 || ev.uid == 0 || m.entry.uid == ev.uid)))
            })
            || match_explorer_uia_hint_status(
                merged_guid.as_deref(),
                &tooltip,
                exe_stem_for_promo,
                &self.cached_uia_hints,
            )
            .is_primary_taskbar();

        let balloon_event = if (ev.u_flags & TAP_NIF_INFO) != 0 {
            let balloon_icon = straight_icon_rgba.clone().or_else(|| {
                icon.as_ref()
                    .map(|ic| (ic.width, ic.height, ic.to_straight_rgba()))
            });
            Some(ShellTrayBalloonEvent {
                owner_hwnd: final_hwnd,
                uid: ev.uid,
                callback_message,
                protocol_version: version,
                exe_name: resolved_exe.clone(),
                title: ev.info_title.clone(),
                body: ev.info.clone(),
                info_flags: ev.dw_info_flags,
                icon_rgba: balloon_icon,
            })
        } else {
            None
        };

        let entry = TrayIconEntry {
            id: key.clone(),
            hwnd: final_hwnd,
            uid: ev.uid,
            callback_message,
            version,
            exe_name: resolved_exe,
            tooltip,
            icon,
            guid: merged_guid,
            is_visible,
            is_promoted: initial_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame,
            is_blinking,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        if !self.tap_items.contains_key(&key) {
            self.tap_order.push(key.clone());
        }
        self.tap_items.insert(
            key,
            TapTrayRecord {
                entry,
                dw_state: next_dw_state,
                straight_icon_rgba,
            },
        );
        let commit = self.rebuild_and_commit(false, false, false);
        (commit, balloon_event)
    }

    /// Removes all authoritative tap (and matching proxy/COM) entries owned by a crashed `HWND`.
    pub(super) fn remove_tap_owner(&mut self, owner_hwnd: isize) -> Option<Vec<TrayIconEntry>> {
        if owner_hwnd == 0 {
            return None;
        }
        let dead_tap: Vec<String> = self
            .tap_items
            .iter()
            .filter(|(_, rec)| rec.entry.hwnd == owner_hwnd)
            .map(|(k, _)| k.clone())
            .collect();
        let dead_proxy: Vec<String> = self
            .proxy_items
            .iter()
            .filter(|(_, rec)| rec.entry.hwnd == owner_hwnd)
            .map(|(k, _)| k.clone())
            .collect();
        let dead_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, item)| item.hwnd == owner_hwnd)
            .map(|(k, _)| k.clone())
            .collect();
        if dead_tap.is_empty() && dead_proxy.is_empty() && dead_com.is_empty() {
            return None;
        }
        for key in dead_tap {
            self.tap_items.remove(&key);
            self.tap_visuals.remove(&key);
            self.tap_order.retain(|k| k != &key);
        }
        for key in dead_proxy {
            self.proxy_items.remove(&key);
            self.proxy_visuals.remove(&key);
            self.proxy_order.retain(|k| k != &key);
        }
        for key in dead_com {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
        self.cached_nis_items
            .retain(|meta| meta.entry.hwnd != owner_hwnd);
        self.rebuild_and_commit(false, false, false)
    }

    pub(super) fn find_proxy_key(&self, hwnd: isize, uid: u32, guid_str: Option<&str>) -> String {
        let preferred = make_tray_id(hwnd, uid, guid_str);
        if self.proxy_items.contains_key(&preferred) {
            return preferred;
        }
        if let Some(g) = guid_str
            && let Some((existing_key, _)) = self
                .proxy_items
                .iter()
                .find(|(_, rec)| rec.entry.guid.as_deref() == Some(g))
        {
            return existing_key.clone();
        }
        if hwnd != 0
            && let Some((existing_key, _)) = self
                .proxy_items
                .iter()
                .find(|(_, rec)| rec.entry.hwnd == hwnd && rec.entry.uid == uid)
        {
            return existing_key.clone();
        }
        preferred
    }

    /// Seed hand-off on a live `NIM_ADD`: drops every Explorer seed row (`com_items`, i.e. the
    /// `ToolbarWindow32` snapshot) whose owner belongs to the same process as `live_hwnd` but
    /// describes a different `(hwnd, uid, guid)` registration. When an application answers
    /// `TaskbarCreated` by re-creating its tray window, the old seed row would otherwise linger
    /// next to the fresh live record as a duplicate icon.
    pub(super) fn retire_explorer_seed_rows_of_owner(
        &mut self,
        live_hwnd: isize,
        live_uid: u32,
        live_guid: Option<&str>,
    ) {
        if live_hwnd == 0 {
            return;
        }
        let mut owner_pid: u32 = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(
                HWND(live_hwnd as *mut c_void),
                Some(&mut owner_pid),
            );
        }
        if owner_pid == 0 {
            return;
        }
        let live_probe = TrayIconEntry {
            hwnd: live_hwnd,
            uid: live_uid,
            guid: live_guid.map(str::to_string),
            ..Default::default()
        };
        let stale: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, com)| {
                if com.hwnd == 0 || (com.hwnd == live_hwnd && com.uid == live_uid) {
                    return false;
                }
                let mut pid: u32 = 0;
                unsafe {
                    let _ = GetWindowThreadProcessId(
                        HWND(com.hwnd as *mut c_void),
                        Some(&mut pid),
                    );
                }
                pid == owner_pid && !Self::entries_match(com, &live_probe)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in stale {
            crate::logger::log_info(format!(
                "tray seed retired: Explorer seed row '{key}' superseded by live NIM_ADD of pid {owner_pid}"
            ));
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
    }

    pub(super) fn resolve_cached_path_icon(&mut self, exe_path: &str) -> Option<IconRgba> {
        if exe_path.is_empty() {
            return None;
        }
        let target_px = self.icon_target_px;
        self.path_icon_cache
            .entry(exe_path.to_string())
            .or_insert_with(|| {
                extract_tray_stage_c_fallback_icon(0, Some(Path::new(exe_path)), target_px)
            })
            .clone()
    }

    pub(super) fn is_id_tombstoned(&self, hwnd: isize, uid: u32, guid_str: Option<&str>) -> bool {
        if self.deleted_identities.is_empty() {
            return false;
        }
        if let Some(g) = guid_str
            && !g.is_empty()
        {
            let g_tok = format!(
                "guid:{}",
                g.trim().trim_matches(['{', '}']).to_ascii_lowercase()
            );
            if self.deleted_identities.contains(&g_tok) {
                return true;
            }
        }
        hwnd != 0
            && self
                .deleted_identities
                .contains(&format!("hwnd:{hwnd:#x}:uid:{uid}"))
    }

    pub(super) fn upsert_from_proxy(
        &mut self,
        ev: &ParsedShellTrayEvent,
        decoded_frame: Option<TrayIconFrame>,
        exe_name: String,
        explorer_accepted: bool,
    ) -> Option<Vec<TrayIconEntry>> {
        let guid_str = ev.guid.as_ref().and_then(format_guid);
        if ev.hwnd == 0 && guid_str.is_none() {
            return None;
        }
        if !exe_name.is_empty() && is_excluded_proxy_exe(&exe_name, guid_str.as_deref()) {
            return None;
        }
        let key = self.find_proxy_key(ev.hwnd, ev.uid, guid_str.as_deref());

        if ev.dw_message == NIM_DELETE.0 {
            let removed_proxy = self.proxy_items.remove(&key);
            if removed_proxy.is_some() {
                self.proxy_order.retain(|k| k != &key);
            }
            self.proxy_visuals.remove(&key);
            // Transient ¤TaskbarCreated¤ re-registration cycle: the application (still running — it is
            // the caller of this very ¤Shell_NotifyIcon¤) answers our synthetic broadcast with
            // ¤NIM_DELETE¤ + ¤NIM_ADD¤. While Explorer's tray is hidden its registration state cannot be
            // probed, and the follow-up ¤NIM_ADD¤ may bypass the proxy (Explorer re-stacks its own
            // ¤Shell_TrayWnd¤ on top while absorbing the burst). On XAML-only trays there is no
            // ¤ToolbarWindow32¤ to re-discover the button, so evicting + tombstoning the durable
            // ¤NotifyIconSettings¤ row here lost 火绒 / Realtek / 汽水音乐 until the app restarted.
            // Keep the registry row (zone, order, snapshot) and only drop the proxy record; a matching
            // ¤NIM_ADD¤ that does reach us simply re-creates the proxy record and merges back.
            let transient_rereg =
                within_taskbar_created_grace(monotonic_ms_now()) && !explorer_tray_is_rendering();
            if transient_rereg {
                crate::logger::log_info(format!(
                    "tray proxy NIM_DELETE hwnd=0x{:x} uid={} exe='{}' treated as TaskbarCreated re-registration (registry row kept)",
                    ev.hwnd, ev.uid, exe_name
                ));
                return self.rebuild_and_commit(false, false, false);
            }
            let effective_exe = if !exe_name.is_empty() {
                exe_name
            } else if let Some(exe) = removed_proxy
                .as_ref()
                .map(|r| r.entry.exe_name.clone())
                .filter(|s| !s.is_empty())
            {
                exe
            } else if let Some(exe) = self
                .cached_nis_items
                .iter()
                .find(|m| {
                    !m.entry.exe_name.is_empty()
                        && ((guid_str.is_some() && m.entry.guid == guid_str)
                            || (ev.hwnd != 0 && m.entry.hwnd == ev.hwnd))
                })
                .map(|m| m.entry.exe_name.clone())
            {
                exe
            } else if let Some(exe) = self
                .com_items
                .values()
                .find(|item| {
                    !item.exe_name.is_empty()
                        && ((guid_str.is_some() && item.guid == guid_str)
                            || (ev.hwnd != 0 && item.hwnd == ev.hwnd))
                })
                .map(|item| item.exe_name.clone())
            {
                exe
            } else {
                self.proxy_identities
                    .read()
                    .ok()
                    .and_then(|ids| {
                        ids.iter()
                            .find(|id| {
                                !id.exe_key.is_empty()
                                    && ((guid_str.is_some() && id.guid == guid_str)
                                        || (ev.hwnd != 0 && id.hwnd == ev.hwnd))
                            })
                            .map(|id| id.exe_key.clone())
                    })
                    .unwrap_or_default()
            };
            let norm_del_exe = normalize_path_key(Path::new(&effective_exe));
            // A transient `NIM_DELETE` of ONE icon must never evict or tombstone its siblings:
            // look for any OTHER icon of the same executable across EVERY source (proxy records
            // registered through our `Shell_TrayWnd` proxy, Explorer `ToolbarWindow32` rows and
            // cached `NotifyIconSettings` rows) — not only `proxy_items`, which misses apps whose
            // icons were all registered before the shell started (registry-only rows).
            let is_deleted_identity = |hwnd: isize, uid: u32, guid: Option<&str>| {
                (guid_str.is_some() && guid == guid_str.as_deref())
                    || (ev.hwnd != 0 && hwnd == ev.hwnd && uid == ev.uid)
            };
            let has_sibling_icon = !norm_del_exe.is_empty()
                && (self.proxy_items.values().any(|rec| {
                    rec.entry.is_visible
                        && normalize_path_key(Path::new(&rec.entry.exe_name)) == norm_del_exe
                        && !is_deleted_identity(
                            rec.entry.hwnd,
                            rec.entry.uid,
                            rec.entry.guid.as_deref(),
                        )
                }) || self.com_items.values().any(|item| {
                    normalize_path_key(Path::new(&item.exe_name)) == norm_del_exe
                        && !is_deleted_identity(item.hwnd, item.uid, item.guid.as_deref())
                }) || self.cached_nis_items.iter().any(|meta| {
                    let row_guid = meta.entry.guid.as_deref();
                    // Only an IDENTIFIABLE registry row (bound `hwnd` or GUID, and a real
                    // `uid` or GUID) proves a distinct sibling icon; unbound (`hwnd == 0`)
                    // and `uid == 0` placeholder rows describe the very icon being deleted.
                    let identifiable = (meta.entry.hwnd != 0 || row_guid.is_some())
                        && (meta.entry.uid != 0 || row_guid.is_some());
                    identifiable
                        && normalize_path_key(Path::new(&meta.entry.exe_name)) == norm_del_exe
                        && !is_deleted_identity(meta.entry.hwnd, meta.entry.uid, row_guid)
                }));
            let exe_for_tombstone = if has_sibling_icon {
                ""
            } else {
                effective_exe.as_str()
            };
            for tok in
                Self::identity_tokens(ev.hwnd, ev.uid, guid_str.as_deref(), exe_for_tombstone)
            {
                self.deleted_identities.insert(tok);
            }

            let matching_com: Vec<String> = self
                .com_items
                .iter()
                .filter(|(_, item)| {
                    (guid_str.is_some() && item.guid == guid_str)
                        || (ev.hwnd != 0 && item.hwnd == ev.hwnd && item.uid == ev.uid)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for ck in matching_com {
                self.com_items.remove(&ck);
                self.com_order.retain(|k| k != &ck);
            }

            // ¤explorer_deleted_same_exe¤ below trusts ¤Shell_NotifyIconGetRect¤; it is only meaningful
            // while Explorer's XAML tray is actually rendered (hidden tray => every row "missing").
            let explorer_rendering = explorer_tray_is_rendering();
            let mut evicted_nis_tokens: Vec<String> = Vec::new();
            self.cached_nis_items.retain(|meta| {
                let same_exe = !norm_del_exe.is_empty()
                    && normalize_path_key(Path::new(&meta.entry.exe_name)) == norm_del_exe;
                let should_evict = nis_delete_evicts_row(&NisDeleteEvictionInput {
                    row_hwnd: meta.entry.hwnd,
                    row_uid: meta.entry.uid,
                    row_has_guid: meta.entry.guid.is_some(),
                    row_guid_matches_deleted: guid_str.is_some() && meta.entry.guid == guid_str,
                    row_same_exe: same_exe,
                    del_hwnd: ev.hwnd,
                    del_uid: ev.uid,
                    del_has_guid: guid_str.is_some(),
                    has_sibling_icon,
                    explorer_rendering,
                    row_registered_in_explorer: explorer_rendering
                        && same_exe
                        && !has_sibling_icon
                        && is_entry_registered_in_explorer(&meta.entry),
                });
                if should_evict {
                    // Preserve `UIOrderList` and explicit `IsPromoted` metadata across transient
                    // `NIM_DELETE` + `NIM_ADD` cycles (e.g. Wallpaper Engine `wallpaper64` on
                    // `TaskbarCreated`) so re-added proxy icons keep their original order & zone.
                    let norm_evicted_exe =
                        normalize_path_key(&resolve_notify_icon_exe_path(&meta.entry.exe_name));
                    let norm_evicted_guid = normalized_guid_string(meta.entry.guid.as_deref());
                    if let Some(ord) = meta.ui_order {
                        if let Some(ref g) = norm_evicted_guid {
                            self.cached_ui_order_by_identity
                                .entry(format!("guid:{g}"))
                                .or_insert(ord);
                        }
                        if !norm_evicted_exe.is_empty() {
                            self.cached_ui_order_by_identity
                                .entry(format!("exe_uid:{norm_evicted_exe}#{}", meta.entry.uid))
                                .or_insert(ord);
                            if meta.explorer_allowlisted_guid.is_none() {
                                self.cached_ui_order_by_identity
                                    .entry(format!("exe:{norm_evicted_exe}"))
                                    .or_insert(ord);
                            }
                        }
                    }
                    if let Some(promo) = meta.explicit_reg_promoted {
                        if let Some(ref g) = norm_evicted_guid {
                            self.cached_promoted_by_identity
                                .entry(format!("guid:{g}"))
                                .or_insert(promo);
                        }
                        if !norm_evicted_exe.is_empty() {
                            self.cached_promoted_by_identity
                                .entry(format!("exe_uid:{norm_evicted_exe}#{}", meta.entry.uid))
                                .or_insert(promo);
                            if meta.explorer_allowlisted_guid.is_none() {
                                self.cached_promoted_by_identity
                                    .entry(format!("exe:{norm_evicted_exe}"))
                                    .or_insert(promo);
                            }
                        }
                    }
                    evicted_nis_tokens.extend(Self::identity_tokens(
                        meta.entry.hwnd,
                        meta.entry.uid,
                        meta.entry.guid.as_deref(),
                        &meta.entry.exe_name,
                    ));
                    if !has_sibling_icon
                        && !norm_del_exe.is_empty()
                        && meta.entry.hwnd == 0
                        && meta.entry.guid.is_none()
                    {
                        evicted_nis_tokens.push(format!("exe:{norm_del_exe}"));
                    }
                }
                !should_evict
            });
            for tok in evicted_nis_tokens {
                self.deleted_identities.insert(tok);
            }

            return self.rebuild_and_commit(false, false, false);
        }

        if ev.dw_message == NIM_SETFOCUS.0 {
            return None;
        }

        if ev.dw_message == NIM_SETVERSION.0 {
            let mut updated_any = false;
            if let Some(ver) = ev.version {
                if let Some(rec) = self.proxy_items.get_mut(&key) {
                    if rec.entry.version != ver {
                        rec.entry.version = ver;
                        updated_any = true;
                    }
                    // The proxy record's callback is authoritative (learned from the application's
                    // own `NIM_ADD` / `NIM_MODIFY`), so the version binds to it directly.
                    record_verified_tray_callback(
                        &rec.entry.id,
                        rec.entry.hwnd,
                        rec.entry.uid,
                        rec.entry.callback_message,
                        ver,
                        true,
                    );
                }
                for meta in &mut self.cached_nis_items {
                    if (guid_str.is_some() && meta.entry.guid == guid_str)
                        || (ev.hwnd != 0 && meta.entry.hwnd == ev.hwnd && meta.entry.uid == ev.uid)
                    {
                        if meta.entry.version != ver {
                            meta.entry.version = ver;
                            updated_any = true;
                        }
                        // A registry row carries NO callback: its `callback_message` is the generic
                        // `WM_USER + 1` guess. Binding the version to that guess (and stamping it
                        // `verified`) overwrote — under the very same `hwnd:` key — the REAL callback
                        // the application's `NIM_ADD` had just taught us, so every later click was
                        // posted to `0x401` with "verified" confidence (Gemini, Realtek, every
                        // `NIM_SETVERSION` caller). Only an already-verified callback may receive
                        // the version.
                        attach_version_to_verified_callback(&meta.entry, ver);
                    }
                }
            }
            if updated_any {
                return self.rebuild_and_commit(false, false, false);
            }
            return None;
        }

        if ev.dw_message != NIM_ADD.0 && ev.dw_message != NIM_MODIFY.0 {
            return None;
        }

        let prev = self.proxy_items.get(&key).map(|r| r.entry.clone());

        // Never allow a trailing `NIM_MODIFY` after `NIM_DELETE` (or a `NIM_MODIFY` rejected by
        // Explorer for an unknown icon) to clear deletion tombstones and resurrect a closed icon.
        if ev.dw_message == NIM_MODIFY.0
            && prev.is_none()
            && (self.is_id_tombstoned(ev.hwnd, ev.uid, guid_str.as_deref()) || !explorer_accepted)
        {
            // Exception: a NIM_MODIFY that carries a decodable NIF_ICON from a live caller window
            // is a full refresh of an icon Explorer refuses to vouch for — e.g. an application
            // that was running before the shell and never re-registered with us (an elevated
            // owner's windows cannot receive our TaskbarCreated broadcast: UIPI blocks it), so
            // Explorer's hidden tray answers 0 for every one of its updates. Dropping them left
            // such icons frozen on their registry snapshot (Clash Verge stuck on the purple
            // startup icon after toggling TUN). Accept it as the live registration instead.
            let carries_icon = (ev.flags & NIF_ICON_FLAG) != 0
                && matches!(decoded_frame.as_ref(), Some(TrayIconFrame::Visible(_)));
            let caller_alive = ev.hwnd != 0
                && unsafe { IsWindow(Some(HWND(ev.hwnd as *mut c_void))) }.as_bool();
            if self.is_id_tombstoned(ev.hwnd, ev.uid, guid_str.as_deref())
                || !(carries_icon && caller_alive)
            {
                return None;
            }
        }

        let resolved_exe = if !exe_name.is_empty() {
            exe_name
        } else {
            prev.as_ref().map(|e| e.exe_name.clone()).unwrap_or_default()
        };
        if !resolved_exe.is_empty() && is_excluded_proxy_exe(&resolved_exe, guid_str.as_deref()) {
            return None;
        }

        let callback_message = if (ev.flags & NIF_MESSAGE_FLAG) != 0 && ev.callback_message != 0 {
            ev.callback_message
        } else {
            prev.as_ref().map(|e| e.callback_message).unwrap_or(0)
        };
        let mut version = prev.as_ref().map(|e| e.version).unwrap_or(0);
        if version == 0
            && ev.dw_message == NIM_ADD.0
            && let Some(v) = ev.version
            && (v == NOTIFYICON_VERSION_3 || v == NOTIFYICON_VERSION_4)
        {
            version = v;
        }
        let tooltip = if (ev.flags & NIF_TIP_FLAG) != 0 {
            match ev.tooltip.as_deref() {
                Some(t) if !t.is_empty() => t.to_string(),
                _ => prev.as_ref().map(|e| e.tooltip.clone()).unwrap_or_default(),
            }
        } else {
            prev.as_ref().map(|e| e.tooltip.clone()).unwrap_or_default()
        };
        let requested_visible = if (ev.flags & NIF_STATE_FLAG) != 0
            && let (Some(st), Some(mask)) = (ev.dw_state, ev.dw_state_mask)
            && (mask & NIS_HIDDEN_FLAG) != 0
        {
            (st & NIS_HIDDEN_FLAG) == 0
        } else {
            prev.as_ref().map(|e| e.is_visible).unwrap_or(true)
        };

        if ev.dw_message == NIM_MODIFY.0
            && prev.is_none()
            && (ev.flags & NIF_TIP_FLAG) != 0
            && !tooltip.trim().is_empty()
        {
            // `NIM_MODIFY` for an icon we only know from the registry (no proxy record): the
            // application itself announces its CURRENT tooltip — exactly the label Explorer's
            // overflow flyout shows for it (e.g. xgTrayIcon.exe -> " Incredibuild Agent -
            // Unsubscribed"). Remember it, so the Explorer-delivered click can match by label.
            let key = normalized_exe_label_key(&resolved_exe);
            if !key.is_empty() {
                persist_tray_label(&resolved_exe, &tooltip);
                if let Ok(mut map) = learned_overflow_tray_labels().write()
                    && map.len() < 256
                {
                    map.insert((ev.hwnd, ev.uid), tooltip.clone());
                }
                let now_ms = monotonic_ms_now();
                let last = LAST_MODIFY_LABEL_LEARN_MS.load(Ordering::Acquire);
                if last == 0 || now_ms.saturating_sub(last) > 10_000 {
                    let _ = LAST_MODIFY_LABEL_LEARN_MS.compare_exchange(
                        last,
                        now_ms,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                    crate::logger::log_info(format!(
                        "tray proxy NIM_MODIFY tooltip learned for registry-only icon hwnd=0x{:x} uid={} exe='{}' tip={:?}",
                        ev.hwnd, ev.uid, resolved_exe, tooltip
                    ));
                }
            }
        } else if ev.dw_message == NIM_MODIFY.0 && prev.is_none() {
            let now_ms = monotonic_ms_now();
            let last = LAST_MODIFY_LABEL_LEARN_MS.load(Ordering::Acquire);
            if last == 0 || now_ms.saturating_sub(last) > 10_000 {
                let _ = LAST_MODIFY_LABEL_LEARN_MS.compare_exchange(
                    last,
                    now_ms,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                crate::logger::log_info(format!(
                    "tray proxy NIM_MODIFY dropped for registry-only icon hwnd=0x{:x} uid={} flags=0x{:x} cb=0x{:x} ver={:?} tip={:?} exe='{}'",
                    ev.hwnd, ev.uid, ev.flags, ev.callback_message, ev.version, tooltip, resolved_exe
                ));
            }
        }

        if ev.dw_message == NIM_ADD.0 {
            // Seed hand-off: the application just announced its CURRENT registration. Any
            // Explorer seed row (ToolbarWindow32 snapshot) still belonging to this owner pid
            // but describing ANOTHER (hwnd, uid, guid) is a stale registration (the app
            // re-created its tray window) and would render as a duplicate icon.
            self.retire_explorer_seed_rows_of_owner(ev.hwnd, ev.uid, guid_str.as_deref());
        }
        if ev.dw_message == NIM_ADD.0 || (prev.is_some() && requested_visible) {
            for tok in
                Self::identity_tokens(ev.hwnd, ev.uid, guid_str.as_deref(), &resolved_exe)
            {
                self.deleted_identities.remove(&tok);
            }
            if ev.dw_message == NIM_ADD.0 && !resolved_exe.is_empty() {
                let norm_add_exe = normalize_path_key(Path::new(&resolved_exe));
                if !norm_add_exe.is_empty() {
                    self.deleted_identities.remove(&format!("exe:{norm_add_exe}"));
                }
            }
        }

        let now_ms = monotonic_ms_now();
        let fallback_stage_c_needed = match &decoded_frame {
            Some(TrayIconFrame::InvalidOrMissing) => {
                !self
                    .proxy_visuals
                    .get(&key)
                    .is_some_and(|v| v.has_ever_had_visible_icon)
                    && prev.as_ref().and_then(|e| e.icon.as_ref()).is_none()
            }
            None => {
                requested_visible
                    && !prev.as_ref().is_some_and(|p| p.is_blank_frame)
                    && prev.as_ref().and_then(|e| e.icon.as_ref()).is_none()
                    && !self
                        .proxy_visuals
                        .get(&key)
                        .is_some_and(|v| v.ghost_hold_since_ms.is_some())
            }
            Some(TrayIconFrame::Visible(_)) | Some(TrayIconFrame::IntentionalBlank) => false,
        };
        let stage_c_icon = if fallback_stage_c_needed {
            // An app re-registering after TaskbarCreated often sends NIM_ADD with NIF_MESSAGE
            // only (QQ) and never re-posts its current icon: the icon Explorer last snapshotted
            // for THIS registration (NotifyIconSettings IconSnapshot) is the real tray glyph,
            // while the executable's own icon is a different picture (the purple clash-verge.exe
            // icon instead of the status icon).
            find_notify_icon_snapshot_icon(
                if ev.hwnd != 0 {
                    ev.hwnd
                } else {
                    prev.as_ref().map(|e| e.hwnd).unwrap_or(0)
                },
                ev.uid,
                guid_str.as_deref(),
                self.icon_target_px,
            )
            .or_else(|| self.resolve_cached_path_icon(&resolved_exe))
        } else {
            None
        };

        let visual = self.proxy_visuals.entry(key.clone()).or_default();
        let frame_kind = match decoded_frame.as_ref() {
            Some(TrayIconFrame::Visible(_)) => "visible",
            Some(TrayIconFrame::IntentionalBlank) => "blank",
            Some(TrayIconFrame::InvalidOrMissing) => "invalid",
            None => "none",
        };
        let (icon, is_blank_frame, is_visible, frame_hash) = match decoded_frame {
            Some(TrayIconFrame::Visible(ic)) => {
                let h = compute_tray_frame_hash(Some(&ic));
                if h != BLANK_FRAME_HASH {
                    visual.has_ever_had_visible_icon = true;
                    visual.last_visible_icon = Some(ic.clone());
                    visual.ghost_hold_since_ms = None;
                    (Some(ic), false, requested_visible, h)
                } else {
                    visual.ghost_hold_since_ms = None;
                    (None, true, requested_visible, BLANK_FRAME_HASH)
                }
            }
            Some(TrayIconFrame::IntentionalBlank) => {
                // STRICTLY FORBIDDEN to trigger Stage C fallback on intentional blank blink frames.
                visual.ghost_hold_since_ms = None;
                (None, true, requested_visible, BLANK_FRAME_HASH)
            }
            Some(TrayIconFrame::InvalidOrMissing) => {
                if visual.has_ever_had_visible_icon {
                    let since = *visual.ghost_hold_since_ms.get_or_insert(now_ms);
                    let still_held = now_ms.saturating_sub(since) <= TRAY_GHOST_HOLD_MS;
                    (None, true, still_held, BLANK_FRAME_HASH)
                } else {
                    let ic = prev
                        .as_ref()
                        .and_then(|e| e.icon.clone())
                        .or(stage_c_icon);
                    let h = compute_tray_frame_hash(ic.as_ref());
                    (ic, false, requested_visible, h)
                }
            }
            None => {
                if !requested_visible && visual.has_ever_had_visible_icon {
                    let since = *visual.ghost_hold_since_ms.get_or_insert(now_ms);
                    let still_held = now_ms.saturating_sub(since) <= TRAY_GHOST_HOLD_MS;
                    (None, true, still_held, BLANK_FRAME_HASH)
                } else if requested_visible && visual.ghost_hold_since_ms.is_some() {
                    visual.ghost_hold_since_ms = None;
                    let ic = visual
                        .last_visible_icon
                        .clone()
                        .or_else(|| prev.as_ref().and_then(|e| e.icon.clone()));
                    let h = compute_tray_frame_hash(ic.as_ref());
                    (ic, false, true, h)
                } else if prev.as_ref().is_some_and(|p| p.is_blank_frame) {
                    (None, true, requested_visible, BLANK_FRAME_HASH)
                } else {
                    let ic = prev
                        .as_ref()
                        .and_then(|e| e.icon.clone())
                        .or(stage_c_icon);
                    let h = compute_tray_frame_hash(ic.as_ref());
                    (ic, false, requested_visible, h)
                }
            }
        };

        let matching_com_rev = self
            .com_items
            .values()
            .filter(|e| {
                (guid_str.is_some() && e.guid == guid_str)
                    || (ev.hwnd != 0 && e.hwnd == ev.hwnd && e.uid == ev.uid)
            })
            .map(|e| e.frame_revision)
            .max()
            .unwrap_or(0);
        let (frame_revision, is_blinking) = if let Some(ref prev_entry) = prev {
            let mut rev = prev_entry.frame_revision.max(matching_com_rev).max(1);
            if frame_hash != prev_entry.frame_hash {
                rev = rev.saturating_add(1);
                let _ = visual.blink.record_transition(now_ms);
            }
            (rev, visual.blink.is_blinking)
        } else {
            (matching_com_rev.saturating_add(1).max(1), false)
        };

        let final_hwnd = if ev.hwnd != 0 {
            ev.hwnd
        } else {
            prev.as_ref().map(|e| e.hwnd).unwrap_or(0)
        };
        if (ev.flags & NIF_MESSAGE_FLAG) != 0 && callback_message != 0 {
            let explicit_ver_in_add = ev.dw_message == NIM_ADD.0
                && matches!(
                    ev.version,
                    Some(NOTIFYICON_VERSION_3 | NOTIFYICON_VERSION_4)
                );
            record_verified_tray_callback(
                &key,
                final_hwnd,
                ev.uid,
                callback_message,
                version,
                explicit_ver_in_add,
            );
            // The application registers through our proxy with a real callback: it does cooperate.
            forget_tray_reregister_useless(&resolved_exe);
        }

        let merged_guid = guid_str.or_else(|| prev.as_ref().and_then(|e| e.guid.clone()));
        let norm_exe_for_promo = if resolved_exe.is_empty() {
            String::new()
        } else {
            normalize_path_key(Path::new(&resolved_exe))
        };
        let is_explorer_allowlisted =
            classify_explorer_allowlisted_guid(merged_guid.as_deref()).is_some();
        let exe_stem_for_promo = uia_match_exe_stem(merged_guid.as_deref(), &resolved_exe);
        let initial_promoted = prev.as_ref().map(|e| e.is_promoted).unwrap_or(false)
            || self.cached_show_all_tray_icons
            || lookup_cached_identity_value(
                &self.cached_promoted_by_identity,
                merged_guid.as_deref(),
                &resolved_exe,
                ev.uid,
            )
            .unwrap_or(false)
            || self.cached_nis_items.iter().any(|m| {
                m.is_promoted
                    && ((merged_guid.is_some() && m.entry.guid == merged_guid)
                        || (final_hwnd != 0 && m.entry.hwnd == final_hwnd && m.entry.uid == ev.uid)
                        || (!is_explorer_allowlisted
                            && !norm_exe_for_promo.is_empty()
                            && normalize_path_key(Path::new(&m.entry.exe_name))
                                == norm_exe_for_promo
                            && (m.entry.uid == 0 || ev.uid == 0 || m.entry.uid == ev.uid)))
            })
            || match_explorer_uia_hint_status(
                merged_guid.as_deref(),
                &tooltip,
                exe_stem_for_promo,
                &self.cached_uia_hints,
            )
            .is_primary_taskbar();

        let entry = TrayIconEntry {
            id: key.clone(),
            hwnd: final_hwnd,
            uid: ev.uid,
            callback_message,
            version,
            exe_name: resolved_exe,
            tooltip,
            icon,
            guid: merged_guid,
            is_visible,
            is_promoted: initial_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame,
            is_blinking,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        let prev_synced = self
            .proxy_items
            .get(&key)
            .is_some_and(|r| r.explorer_synced);
        if !self.proxy_items.contains_key(&key) {
            self.proxy_order.push(key.clone());
        }
        crate::logger::log_info(format!(
            "tray proxy upsert {} hwnd=0x{:x} uid={} flags=0x{:x} frame={} icon={} blank={} blinking={} rev={} hash={:#x} visible={} prev={}",
            if ev.dw_message == NIM_ADD.0 { "NIM_ADD" } else { "NIM_MODIFY" },
            final_hwnd,
            ev.uid,
            ev.flags,
            frame_kind,
            entry.icon.as_ref().map(|i| (i.width, i.height)).map(|(w, h)| format!("{w}x{h}")).unwrap_or_else(|| "-".into()),
            entry.is_blank_frame,
            entry.is_blinking,
            entry.frame_revision,
            entry.frame_hash,
            entry.is_visible,
            prev.is_some(),
        ));
        self.proxy_items.insert(
            key,
            ProxyTrayRecord {
                entry,
                explorer_synced: prev_synced,
                explorer_missing_ticks: 0,
            },
        );
        self.rebuild_and_commit(false, false, false)
    }

    pub(super) fn upsert_from_notify(
        &mut self,
        dw_message: u32,
        item: &NotifyItem,
    ) -> Option<Vec<TrayIconEntry>> {
        let hwnd_raw = item.h_wnd.0 as isize;
        let guid = format_guid(&item.guid_item);
        let id = make_tray_id(hwnd_raw, item.u_id, guid.as_deref());

        if dw_message == NIM_DELETE.0 {
            let prev = self.com_items.remove(&id);
            self.com_order.retain(|k| k != &id);
            let del_exe = prev.map(|p| p.exe_name).unwrap_or_default();
            for tok in Self::identity_tokens(hwnd_raw, item.u_id, guid.as_deref(), &del_exe) {
                self.deleted_identities.insert(tok);
            }
            self.cached_nis_items.retain(|meta| {
                let guid_hit = guid.is_some() && meta.entry.guid == guid;
                let hwnd_hit =
                    hwnd_raw != 0 && meta.entry.hwnd == hwnd_raw && meta.entry.uid == item.u_id;
                !(guid_hit || hwnd_hit)
            });
            return self.rebuild_and_commit(false, false, true);
        }

        if dw_message != NIM_ADD.0 && dw_message != NIM_MODIFY.0 {
            return None;
        }

        if hwnd_raw == 0 && guid.is_none() {
            return None;
        }

        let raw_exe = unsafe { read_pwstr(item.psz_exe_name) };
        let exe_name = if raw_exe.is_empty() {
            String::new()
        } else {
            resolve_notify_icon_exe_path(&raw_exe)
                .to_string_lossy()
                .to_string()
        };
        let tooltip = sanitize_tray_tooltip(&unsafe { read_pwstr(item.psz_tip) });

        let existing = self.com_items.get(&id).cloned();
        let target_px = self.icon_target_px;
        let decoded_frame = if !item.h_icon.0.is_null() {
            decode_tray_hicon_frame(item.h_icon, target_px)
        } else {
            TrayIconFrame::InvalidOrMissing
        };
        let (icon, is_blank_frame, frame_hash) = match decoded_frame {
            TrayIconFrame::Visible(ic) => {
                let h = compute_tray_frame_hash(Some(&ic));
                if h == BLANK_FRAME_HASH {
                    (None, true, BLANK_FRAME_HASH)
                } else {
                    (Some(ic), false, h)
                }
            }
            TrayIconFrame::IntentionalBlank => (None, true, BLANK_FRAME_HASH),
            TrayIconFrame::InvalidOrMissing => {
                // Explorer did not hand us a live `hIcon` (tooltip / preference-only change).
                // Prefer the icon Explorer itself last snapshotted for THIS registration
                // (`NotifyIconSettings\\<id>\\IconSnapshot` — the real tray icon in its last
                // state, e.g. an agent's "unsubscribed" glyph) over the executable's generic
                // stage-C icon, which is a different picture altogether.
                let snapshot_icon = self.cached_nis_items.iter().find(|meta| {
                    meta.entry.hwnd == hwnd_raw
                        && (meta.entry.uid == item.u_id || meta.entry.uid == 0 || item.u_id == 0)
                        && (guid.is_none()
                            || meta.entry.guid.is_none()
                            || meta.entry.guid.as_deref() == guid.as_deref())
                        && meta.entry.icon.is_some()
                });
                let snapshot_icon = match snapshot_icon {
                    Some(meta) => meta.entry.icon.clone(),
                    None => {
                        // The registry scan has not run yet: read just this row's snapshot now.
                        find_notify_icon_snapshot_icon(hwnd_raw, item.u_id, guid.as_deref(), target_px)
                    }
                };
                let ic = existing
                    .as_ref()
                    .and_then(|e| e.icon.clone())
                    .or(snapshot_icon)
                    .or_else(|| {
                        let exe_path = (!exe_name.is_empty()).then(|| Path::new(&exe_name));
                        extract_tray_stage_c_fallback_icon(hwnd_raw, exe_path, target_px)
                    });
                let h = compute_tray_frame_hash(ic.as_ref());
                (ic, false, h)
            }
        };
        let frame_revision = if let Some(ref prev) = existing {
            let base = prev.frame_revision.max(1);
            if frame_hash != prev.frame_hash {
                base.saturating_add(1)
            } else {
                base
            }
        } else {
            1
        };

        let (callback_message, version, prev_promoted) = existing
            .as_ref()
            .map(|e| (e.callback_message, e.version, e.is_promoted))
            .unwrap_or((0, 0, false));
        let is_promoted =
            prev_promoted || item.dw_preference == 2 || self.cached_show_all_tray_icons;

        let is_visible = item.dw_preference != 1;
        if dw_message == NIM_ADD.0 || is_visible {
            for tok in Self::identity_tokens(hwnd_raw, item.u_id, guid.as_deref(), &exe_name) {
                self.deleted_identities.remove(&tok);
            }
        }

        let entry = TrayIconEntry {
            id: id.clone(),
            hwnd: hwnd_raw,
            uid: item.u_id,
            callback_message,
            version,
            exe_name: if exe_name.is_empty() {
                existing
                    .as_ref()
                    .map(|e| e.exe_name.clone())
                    .unwrap_or_default()
            } else {
                exe_name
            },
            tooltip: if tooltip.is_empty() {
                existing
                    .as_ref()
                    .map(|e| e.tooltip.clone())
                    .unwrap_or_default()
            } else {
                tooltip
            },
            icon,
            guid,
            is_visible,
            is_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame,
            is_blinking: existing.as_ref().is_some_and(|e| e.is_blinking),
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        };

        if !self.com_items.contains_key(&id) {
            self.com_order.push(id.clone());
        }
        self.com_items.insert(id, entry);
        self.rebuild_and_commit(false, false, true)
    }

    pub(super) fn needs_nis_liveness_rescan(
        &self,
        check_explorer_rects: bool,
        check_explorer_uia_only: bool,
    ) -> bool {
        if self.hermetic_nis_cache {
            return false;
        }
        if !self.nis_initialized {
            return true;
        }
        if is_windows_show_all_tray_icons_enabled() != self.cached_show_all_tray_icons {
            return true;
        }
        // Fast check 1: did any previously discovered tray helper HWND close?
        for meta in &self.cached_nis_items {
            if meta.entry.hwnd != 0
                && !unsafe { IsWindow(Some(HWND(meta.entry.hwnd as *mut c_void))) }.as_bool()
            {
                return true;
            }
        }
        // Fast check 2: zero-I/O process-name + exact PID snapshot intersected with both
        // `known_nis_exes` and every currently cached NIS item's executable name.
        if !self.known_nis_exes.is_empty() || !self.cached_nis_items.is_empty() {
            let running_map = snapshot_running_exe_pids();
            for meta in &self.cached_nis_items {
                if !meta.entry.exe_name.is_empty() {
                    let fname = resolve_notify_icon_exe_path(&meta.entry.exe_name)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !fname.is_empty() && !running_map.contains_key(&fname) {
                        return true;
                    }
                }
            }
            if !self.known_nis_exes.is_empty() {
                let mut current_live_exes = HashSet::new();
                let mut current_live_pids = HashSet::new();
                for exe in &self.known_nis_exes {
                    if let Some(pids) = running_map.get(exe) {
                        current_live_exes.insert(exe.clone());
                        for &p in pids {
                            current_live_pids.insert(p);
                        }
                    }
                }
                if current_live_exes != self.last_live_nis_exes
                    || current_live_pids != self.last_live_nis_pids
                {
                    return true;
                }
            }
        }
        // Fast check 3 (every ~1.5s when Explorer is reachable): verify that previously
        // Explorer-rect-verified NIS items are still registered in Explorer, and that
        // Bluetooth's registry + `BluetoothNotificationAreaIconWindowClass` liveness holds.
        if check_explorer_rects && find_explorer_primary_tray_hwnd().is_some() {
            for meta in &self.cached_nis_items {
                if meta.rect_verified && !is_entry_registered_in_explorer(&meta.entry) {
                    return true;
                }
                if meta.bluetooth_live_verified
                    && (!is_bluetooth_notification_area_enabled()
                        || find_bluetooth_notification_area_hwnd(&[]).is_none())
                {
                    return true;
                }
            }
        }
        // Fast check 4 (every ~3.0s, only if any UIA-only NIS item exists): verify UIA presence.
        if check_explorer_uia_only
            && find_explorer_primary_tray_hwnd().is_some()
            && self
                .cached_nis_items
                .iter()
                .any(|m| m.uia_verified && !m.rect_verified)
        {
            let hints = query_explorer_live_uia_tray_hints();
            for meta in &self.cached_nis_items {
                if meta.uia_verified && !meta.rect_verified {
                    let exe_stem =
                        uia_match_exe_stem(meta.entry.guid.as_deref(), &meta.entry.exe_name);
                    if !matches_explorer_uia_hint(
                        meta.entry.guid.as_deref(),
                        &meta.entry.tooltip,
                        exe_stem,
                        &hints,
                    ) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn entries_match(a: &TrayIconEntry, b: &TrayIconEntry) -> bool {
        if a.id == b.id {
            return true;
        }
        if let (Some(ga), Some(gb)) = (&a.guid, &b.guid) {
            return ga == gb;
        }
        if a.hwnd != 0 && b.hwnd != 0 && a.hwnd == b.hwnd {
            if a.uid == b.uid {
                return true;
            }
            if a.uid != 0 && b.uid != 0 {
                return false;
            }
        }
        let na = normalize_path_key(Path::new(&a.exe_name));
        let nb = normalize_path_key(Path::new(&b.exe_name));
        if na.ends_with(r"\explorer.exe") && (a.guid.is_some() || b.guid.is_some()) {
            return false;
        }
        !na.is_empty()
            && na == nb
            && (a.hwnd == 0 || b.hwnd == 0 || a.uid == 0 || b.uid == 0 || a.uid == b.uid)
    }

    pub(super) fn merge_enrichment(dst: &mut TrayIconEntry, src: &TrayIconEntry, is_promoted: bool) {
        if is_promoted {
            dst.is_promoted = true;
        }
        // NEVER overwrite an intentional blank blink-off frame or ghost-held blank frame with a
        // stale Tier-1 `NotifyIconSettings` static snapshot!
        if dst.icon.is_none() && !dst.is_blank_frame && src.icon.is_some() {
            dst.icon = src.icon.clone();
            if dst.frame_hash == BLANK_FRAME_HASH {
                dst.frame_hash = compute_tray_frame_hash(dst.icon.as_ref());
            }
            if dst.frame_revision == 0 && dst.frame_hash != BLANK_FRAME_HASH {
                dst.frame_revision = src.frame_revision.max(1);
            }
        }
        if src.is_blinking {
            dst.is_blinking = true;
        }
        if dst.tooltip.is_empty() && !src.tooltip.is_empty() {
            dst.tooltip = src.tooltip.clone();
        }
        if dst.exe_name.is_empty() && !src.exe_name.is_empty() {
            dst.exe_name = src.exe_name.clone();
        }
        if dst.hwnd == 0 && src.hwnd != 0 {
            dst.hwnd = src.hwnd;
            dst.uid = src.uid;
        }
        if dst.callback_message == 0 && src.callback_message != 0 {
            dst.callback_message = src.callback_message;
        }
        if dst.version == 0 && src.version != 0 {
            dst.version = src.version;
        }
        if dst.guid.is_none() && src.guid.is_some() {
            dst.guid = src.guid.clone();
        }
    }

    /// Propagates live `TrayScanner` (`ToolbarWindow32`) frame state (`icon`, `frame_hash`,
    /// `frame_revision`, `is_blank_frame`, `is_blinking`) onto a matching `proxy_items` row when
    /// `NIM_MODIFY` bypassed the `Shell_TrayWnd` proxy and updated Explorer's toolbar directly.
    pub(super) fn merge_live_toolbar_frame(
        dst: &mut TrayIconEntry,
        src: &TrayIconEntry,
        toolbar_updated: bool,
    ) {
        if toolbar_updated || src.frame_revision > dst.frame_revision {
            dst.icon = src.icon.clone();
            dst.frame_hash = src.frame_hash;
            dst.frame_revision = src.frame_revision;
            dst.is_blank_frame = src.is_blank_frame;
            dst.is_blinking = src.is_blinking;
        }
    }

    pub(super) fn prune_expired_toolbar_com_slots(&mut self, removed_slots: &[TrayRuntimeKey]) {
        if removed_slots.is_empty() {
            return;
        }
        let removed_set: HashSet<TrayRuntimeKey> = removed_slots.iter().copied().collect();
        let expired_com: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, e)| removed_set.contains(&(e.hwnd, e.uid)))
            .map(|(k, _)| k.clone())
            .collect();
        for key in expired_com {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }
    }

    pub(super) fn advance_proxy_visual_timers(&mut self, now_ms: u64) {
        for (tap_key, rec) in &mut self.tap_items {
            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                if let Some(since) = vis.ghost_hold_since_ms
                    && now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS
                {
                    vis.ghost_hold_since_ms = None;
                    let _ = vis.blink.clear_on_click();
                    rec.entry.is_visible = false;
                    rec.entry.is_blinking = false;
                }
                if vis.blink.sweep_idle(now_ms) == Some(false) {
                    rec.entry.is_blinking = false;
                }
            }
        }
        for (proxy_key, rec) in &mut self.proxy_items {
            if let Some(vis) = self.proxy_visuals.get_mut(proxy_key) {
                if let Some(since) = vis.ghost_hold_since_ms
                    && now_ms.saturating_sub(since) > TRAY_GHOST_HOLD_MS
                {
                    vis.ghost_hold_since_ms = None;
                    let _ = vis.blink.clear_on_click();
                    rec.entry.is_visible = false;
                    rec.entry.is_blinking = false;
                }
                if vis.blink.sweep_idle(now_ms) == Some(false) {
                    rec.entry.is_blinking = false;
                }
            }
        }
    }

    pub(super) fn absorb_pending_blink_clears(&mut self) -> bool {
        let targets = {
            let mut guard = self
                .pending_blink_clears
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.is_empty() {
                return false;
            }
            std::mem::take(&mut *guard)
        };
        let mut cleared_any = false;
        for target in targets {
            match target {
                TrayClearBlinkTarget::RuntimeKey(key) => {
                    cleared_any |= self.toolbar_scanner.notify_slot_clicked(key);
                    for (tap_key, rec) in &mut self.tap_items {
                        if rec.entry.hwnd == key.0 && rec.entry.uid == key.1 {
                            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for (proxy_key, rec) in &mut self.proxy_items {
                        if rec.entry.hwnd == key.0 && rec.entry.uid == key.1 {
                            if let Some(vis) = self.proxy_visuals.get_mut(proxy_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for com_entry in self.com_items.values_mut() {
                        if com_entry.hwnd == key.0
                            && com_entry.uid == key.1
                            && com_entry.is_blinking
                        {
                            com_entry.is_blinking = false;
                            cleared_any = true;
                        }
                    }
                }
                TrayClearBlinkTarget::EntryId(id) => {
                    cleared_any |= self.toolbar_scanner.notify_entry_id_clicked(&id);
                    for (tap_key, rec) in &mut self.tap_items {
                        if rec.entry.id == id || tap_key == &id {
                            if let Some(vis) = self.tap_visuals.get_mut(tap_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for (proxy_key, rec) in &mut self.proxy_items {
                        if rec.entry.id == id || proxy_key == &id {
                            if let Some(vis) = self.proxy_visuals.get_mut(proxy_key) {
                                cleared_any |= vis.blink.clear_on_click();
                            }
                            if rec.entry.is_blinking {
                                rec.entry.is_blinking = false;
                                cleared_any = true;
                            }
                        }
                    }
                    for com_entry in self.com_items.values_mut() {
                        if com_entry.id == id && com_entry.is_blinking {
                            com_entry.is_blinking = false;
                            cleared_any = true;
                        }
                    }
                }
            }
        }
        cleared_any
    }

    pub(super) fn absorb_pending_local_override(&mut self) -> bool {
        let pending = self
            .pending_local_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let Some(overrides) = pending else {
            return false;
        };
        self.local_order_hints.clear();
        for ov in &overrides {
            self.local_order_hints
                .insert(ov.entry.id.clone(), ov.ui_order);
            for rec in self.tap_items.values_mut() {
                if Self::entries_match(&rec.entry, &ov.entry) {
                    rec.entry.is_promoted = ov.entry.is_promoted;
                    self.local_order_hints
                        .insert(rec.entry.id.clone(), ov.ui_order);
                }
            }
            for rec in self.proxy_items.values_mut() {
                if Self::entries_match(&rec.entry, &ov.entry) {
                    rec.entry.is_promoted = ov.entry.is_promoted;
                    self.local_order_hints
                        .insert(rec.entry.id.clone(), ov.ui_order);
                }
            }
            for com_entry in self.com_items.values_mut() {
                if Self::entries_match(com_entry, &ov.entry) {
                    com_entry.is_promoted = ov.entry.is_promoted;
                    self.local_order_hints
                        .insert(com_entry.id.clone(), ov.ui_order);
                }
            }
            for meta in &mut self.cached_nis_items {
                if Self::entries_match(&meta.entry, &ov.entry) {
                    meta.is_promoted = ov.entry.is_promoted;
                    meta.entry.is_promoted = ov.entry.is_promoted;
                    meta.explicit_reg_promoted = Some(ov.entry.is_promoted);
                    meta.ui_order = Some(ov.ui_order);
                    self.local_order_hints
                        .insert(meta.entry.id.clone(), ov.ui_order);
                }
            }
        }
        true
    }

    pub(super) fn rebuild_and_commit(
        &mut self,
        toolbar_only_mode: bool,
        force_nis_registry_read: bool,
        allow_nis_rescan: bool,
    ) -> Option<Vec<TrayIconEntry>> {
        let _ = self.absorb_pending_local_override();
        let _ = self.absorb_pending_blink_clears();
        let now_ms = monotonic_ms_now();
        let toolbar_poll = self.toolbar_scanner.poll_live(now_ms);
        for entry in &toolbar_poll.entries {
            if entry.callback_message != 0 {
                record_verified_tray_callback(
                    &entry.id,
                    entry.hwnd,
                    entry.uid,
                    entry.callback_message,
                    entry.version,
                    true,
                );
            }
        }

        // Advance `1200 ms` Ghost Hold expiration & `2.2 s` blink idle auto-clear for Win11
        // `Shell_TrayWnd` proxy items on every `120 ms` tick.
        self.advance_proxy_visual_timers(now_ms);

        let toolbar_updated_keys: HashSet<TrayRuntimeKey> = toolbar_poll
            .changed_revisions
            .iter()
            .map(|(k, _)| *k)
            .chain(toolbar_poll.blinking_changes.iter().map(|(k, _)| *k))
            .collect();

        let mut check_explorer_rects = false;
        let mut check_explorer_uia_only = false;
        if allow_nis_rescan && !force_nis_registry_read {
            self.liveness_tick_counter = self.liveness_tick_counter.wrapping_add(1);
            check_explorer_rects =
                self.liveness_tick_counter.is_multiple_of(EXPLORER_SYNC_PROBE_STRIDE);
            check_explorer_uia_only =
                self.liveness_tick_counter.is_multiple_of(EXPLORER_UIA_ONLY_PROBE_STRIDE);
        }

        let explorer_reachable = find_explorer_primary_tray_hwnd().is_some();
        if !explorer_reachable {
            for rec in self.proxy_items.values_mut() {
                let hwnd_alive = rec.entry.hwnd != 0
                    && unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool();
                update_proxy_explorer_sync_state(rec, false, false, hwnd_alive);
            }
        } else if check_explorer_rects {
            for rec in self.proxy_items.values_mut() {
                let hwnd_alive = rec.entry.hwnd != 0
                    && unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool();
                let reg = rec.entry.is_visible && is_entry_registered_in_explorer(&rec.entry);
                update_proxy_explorer_sync_state(rec, true, reg, hwnd_alive);
            }
        }

        // Prune dead HWNDs (and unbound `hwnd == 0` entries whose process/GUID exited) from proxy
        // and COM/Toolbar entries. Never prune a live `IsWindow(hwnd)` proxy entry solely because
        // hidden Explorer returned `NotRegistered`.
        let has_unbound_proxy_or_com = self.proxy_items.values().any(|r| r.entry.hwnd == 0)
            || self.com_items.values().any(|e| e.hwnd == 0);
        let live_exe_pids_opt = has_unbound_proxy_or_com.then(snapshot_running_exe_pids);
        let is_unbound_entry_dead = |entry: &TrayIconEntry| -> bool {
            if !entry.exe_name.is_empty() {
                let fname = resolve_notify_icon_exe_path(&entry.exe_name)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !fname.is_empty()
                    && let Some(ref map) = live_exe_pids_opt
                    && !map.contains_key(&fname)
                {
                    return true;
                }
            }
            if explorer_reachable
                && let Some(guid) = entry.guid.as_deref().and_then(parse_guid_str)
                && !probe_notify_icon_guid_rect(guid)
            {
                return true;
            }
            false
        };

        if !self.hermetic_nis_cache {
            let dead_tap_keys: Vec<String> = self
                .tap_items
                .iter()
                .filter(|(_, rec)| {
                    if rec.entry.hwnd != 0 {
                        !unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool()
                    } else {
                        is_unbound_entry_dead(&rec.entry)
                    }
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in dead_tap_keys {
                self.tap_items.remove(&key);
                self.tap_visuals.remove(&key);
                self.tap_order.retain(|k| k != &key);
            }
        }

        let dead_proxy_keys: Vec<String> = self
            .proxy_items
            .iter()
            .filter(|(_, rec)| {
                let hwnd_alive = rec.entry.hwnd != 0
                    && unsafe { IsWindow(Some(HWND(rec.entry.hwnd as *mut c_void))) }.as_bool();
                let unbound_dead = rec.entry.hwnd == 0 && is_unbound_entry_dead(&rec.entry);
                should_prune_proxy_record(rec, hwnd_alive, unbound_dead)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_proxy_keys {
            self.proxy_items.remove(&key);
            self.proxy_visuals.remove(&key);
            self.proxy_order.retain(|k| k != &key);
        }

        let dead_keys: Vec<String> = self
            .com_items
            .iter()
            .filter(|(_, e)| {
                if e.hwnd != 0 {
                    !unsafe { IsWindow(Some(HWND(e.hwnd as *mut c_void))) }.as_bool()
                } else {
                    is_unbound_entry_dead(e)
                }
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in dead_keys {
            self.com_items.remove(&key);
            self.com_order.retain(|k| k != &key);
        }

        if toolbar_only_mode {
            let mut active_ids = Vec::with_capacity(toolbar_poll.entries.len());
            for mut entry in toolbar_poll.entries {
                let id = entry.id.clone();
                active_ids.push(id.clone());
                if let Some(prev) = self.com_items.get(&id) {
                    if entry.exe_name.is_empty() {
                        entry.exe_name = prev.exe_name.clone();
                    }
                    if entry.tooltip.is_empty() {
                        entry.tooltip = prev.tooltip.clone();
                    }
                    if entry.guid.is_none() {
                        entry.guid = prev.guid.clone();
                    }
                }
                // IMPORTANT: Do NOT fall back to `prev.icon` — `TrayScanner` authoritatively
                // owns `IntentionalBlank` / `1200 ms` Ghost Hold blank frames (`icon = None`,
                // `is_blank_frame = true`, `frame_hash = 0`).
                if !self.com_items.contains_key(&id) {
                    self.com_order.push(id.clone());
                }
                self.com_items.insert(id, entry);
            }
            let stale: Vec<String> = self
                .com_items
                .keys()
                .filter(|k| !active_ids.contains(k))
                .cloned()
                .collect();
            for key in stale {
                self.com_items.remove(&key);
                self.com_order.retain(|k| k != &key);
            }
        } else {
            // Evict slots whose `> 1200 ms` Ghost Hold expired in `TrayScanner` even when the
            // owning `HWND` is still alive (`IsWindow == true`).
            self.prune_expired_toolbar_com_slots(&toolbar_poll.removed_slots);
            for entry in toolbar_poll.entries {
                if let Some(existing) = self
                    .com_items
                    .values_mut()
                    .find(|e| e.hwnd == entry.hwnd && e.uid == entry.uid)
                {
                    if existing.callback_message == 0 && entry.callback_message != 0 {
                        existing.callback_message = entry.callback_message;
                    }
                    if existing.version == 0 && entry.version != 0 {
                        existing.version = entry.version;
                    }
                    if existing.exe_name.is_empty() && !entry.exe_name.is_empty() {
                        existing.exe_name = entry.exe_name;
                    }
                    if existing.tooltip.is_empty() && !entry.tooltip.is_empty() {
                        existing.tooltip = entry.tooltip;
                    }
                    if existing.guid.is_none() && entry.guid.is_some() {
                        existing.guid = entry.guid;
                    }
                    if entry.is_promoted {
                        existing.is_promoted = true;
                    }
                    // Always synchronize live frame state from `TrayScanner` (respecting blank frames).
                    existing.icon = entry.icon;
                    existing.frame_hash = entry.frame_hash;
                    existing.frame_revision = entry.frame_revision;
                    existing.is_blank_frame = entry.is_blank_frame;
                    existing.is_blinking = entry.is_blinking;
                } else {
                    let id = entry.id.clone();
                    if !self.com_items.contains_key(&id) {
                        self.com_order.push(id.clone());
                    }
                    self.com_items.insert(id, entry);
                }
            }
        }

        // Always prune tombstones for destroyed `!IsWindow` HWNDs on every commit so transient
        // tray helper windows never accumulate in `deleted_identities`.
        self.deleted_identities.retain(|tok| {
            if tok.starts_with("hwnd:") {
                is_hwnd_token_alive(tok)
            } else {
                true
            }
        });

        // Refresh Tier 1 (`HKCU\Control Panel\NotifyIconSettings`) for `IsPromoted`, fallback icons,
        // live Explorer UIA primary-tray hints, and Explorer-rect-verified live icons.
        let mut did_nis_scan = false;
        if force_nis_registry_read
            || (allow_nis_rescan
                && self.needs_nis_liveness_rescan(check_explorer_rects, check_explorer_uia_only))
        {
            did_nis_scan = true;
            let scan = enumerate_notify_icon_settings_cached(
                &mut self.png_cache,
                &mut self.path_icon_cache,
                self.icon_target_px,
            );
            if scan.probes_honest {
                // Only a scan that saw Explorer's own tray may vouch for a row; the verdict is
                // kept until the next such scan so blind rescans never undo it.
                self.nis_explorer_verified_ids = scan
                    .items
                    .iter()
                    .filter(|m| m.rect_verified || m.uia_verified)
                    .map(|m| m.entry.id.clone())
                    .collect();
            }
            let dedupe_ctx = self.nis_dedupe_context();
            let scanned_rows = scan.items.len();
            let tombstoned: Vec<String> = scan
                .items
                .iter()
                .filter(|m| self.is_entry_tombstoned(&m.entry))
                .map(|m| m.entry.id.clone())
                .collect();
            let candidates: Vec<NisItemMeta> = scan
                .items
                .into_iter()
                .filter(|m| !self.is_entry_tombstoned(&m.entry))
                .collect();
            let dropped: Vec<String> = classify_nis_rows(&candidates, &dedupe_ctx)
                .iter()
                .zip(&candidates)
                .filter_map(|(v, m)| v.map(|r| format!("{}:{r}", m.entry.id)))
                .collect();
            self.cached_nis_items = dedupe_nis_rows(candidates, &dedupe_ctx);
            if !tombstoned.is_empty() || !dropped.is_empty() {
                crate::logger::log_info(format!(
                    "tray nis rescan: rows={scanned_rows} honest={} kept={} tombstoned={tombstoned:?} dropped={dropped:?}",
                    scan.probes_honest,
                    self.cached_nis_items.len(),
                ));
            }
            self.cached_ui_order_by_identity = scan.ui_order_by_identity;
            self.cached_promoted_by_identity = scan.promoted_by_identity;
            self.cached_uia_hints = scan.uia_hints;
            self.cached_show_all_tray_icons = scan.show_all_tray_icons;
            self.local_order_hints.clear();

            if force_nis_registry_read {
                for rec in self.tap_items.values_mut() {
                    if let Some(meta) = self
                        .cached_nis_items
                        .iter()
                        .find(|m| Self::entries_match(&rec.entry, &m.entry))
                    {
                        if meta.is_promoted || self.cached_show_all_tray_icons {
                            rec.entry.is_promoted = true;
                        } else if meta.explicit_reg_promoted == Some(false) {
                            rec.entry.is_promoted = false;
                        }
                    } else if self.cached_show_all_tray_icons {
                        rec.entry.is_promoted = true;
                    }
                }
                for rec in self.proxy_items.values_mut() {
                    if let Some(meta) = self
                        .cached_nis_items
                        .iter()
                        .find(|m| Self::entries_match(&rec.entry, &m.entry))
                    {
                        if meta.is_promoted || self.cached_show_all_tray_icons {
                            rec.entry.is_promoted = true;
                        } else if meta.explicit_reg_promoted == Some(false) {
                            rec.entry.is_promoted = false;
                        }
                    } else if self.cached_show_all_tray_icons {
                        rec.entry.is_promoted = true;
                    }
                }
                for com_entry in self.com_items.values_mut() {
                    if let Some(meta) = self
                        .cached_nis_items
                        .iter()
                        .find(|m| Self::entries_match(com_entry, &m.entry))
                    {
                        if meta.is_promoted || self.cached_show_all_tray_icons {
                            com_entry.is_promoted = true;
                        } else if meta.explicit_reg_promoted == Some(false) {
                            com_entry.is_promoted = false;
                        }
                    } else if self.cached_show_all_tray_icons {
                        com_entry.is_promoted = true;
                    }
                }
            }
            // Prune tombstones and cached path icons for executables that are no longer running.
            let live_proxy_com_guids: HashSet<String> = self
                .tap_items
                .values()
                .filter_map(|r| r.entry.guid.as_deref())
                .chain(self.proxy_items.values().filter_map(|r| r.entry.guid.as_deref()))
                .chain(self.com_items.values().filter_map(|e| e.guid.as_deref()))
                .map(|g| g.trim().trim_matches(['{', '}']).to_ascii_lowercase())
                .collect();
            self.deleted_identities.retain(|tok| {
                if let Some(norm_exe) = tok.strip_prefix("exe:") {
                    let fname = Path::new(norm_exe)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    scan.live_exe_names.contains(&fname)
                } else if let Some(guid) = tok.strip_prefix("guid:") {
                    scan.live_guids.contains(guid) || live_proxy_com_guids.contains(guid)
                } else {
                    is_hwnd_token_alive(tok)
                }
            });
            let mut keep_paths = scan.active_path_keys;
            for rec in self.tap_items.values() {
                if !rec.entry.exe_name.is_empty() {
                    keep_paths.insert(rec.entry.exe_name.clone());
                    keep_paths.insert(normalize_path_key(Path::new(&rec.entry.exe_name)));
                }
            }
            for rec in self.proxy_items.values() {
                if !rec.entry.exe_name.is_empty() {
                    keep_paths.insert(rec.entry.exe_name.clone());
                    keep_paths.insert(normalize_path_key(Path::new(&rec.entry.exe_name)));
                }
            }
            for item in self.com_items.values() {
                if !item.exe_name.is_empty() {
                    keep_paths.insert(item.exe_name.clone());
                    keep_paths.insert(normalize_path_key(Path::new(&item.exe_name)));
                }
            }
            self.path_icon_cache.retain(|k, _| keep_paths.contains(k));

            self.known_nis_exes = scan.known_exe_names;
            self.last_live_nis_exes = scan.live_exe_names;
            self.last_live_nis_pids = scan.live_pids;
            self.nis_explorer_reachable = scan.explorer_reachable;
            self.nis_initialized = true;
        }
        if self.path_icon_cache.len() > 128 {
            let live_exes: HashSet<&str> = self
                .tap_items
                .values()
                .map(|r| r.entry.exe_name.as_str())
                .chain(self.proxy_items.values().map(|r| r.entry.exe_name.as_str()))
                .chain(self.com_items.values().map(|e| e.exe_name.as_str()))
                .chain(self.cached_nis_items.iter().map(|m| m.entry.exe_name.as_str()))
                .collect();
            self.path_icon_cache
                .retain(|k, _| live_exes.contains(k.as_str()));
        }
        // Re-judge the cached registry rows against the tap/proxy records that exist RIGHT NOW: an
        // application that just re-registered through the tap/proxy (`NIM_ADD`) immediately ghosts
        // every stale registry row of its window, without waiting for the next registry rescan.
        let dedupe_ctx = self.nis_dedupe_context();
        let merge_verdicts = classify_nis_rows(&self.cached_nis_items, &dedupe_ctx);
        log_nis_merge_drops(&self.cached_nis_items, &merge_verdicts);
        let nis_metas: Vec<NisItemMeta> = self
            .cached_nis_items
            .iter()
            .zip(merge_verdicts)
            .filter(|(_, v)| v.is_none())
            .map(|(m, _)| m.clone())
            .collect();

        // Authoritative priority order:
        //   1. `tap_items` (real-time read-only bypass on Explorer's `Shell_TrayWnd`),
        //   2. `proxy_items` (overlay proxy),
        //   3. `com_items` (`ToolbarWindow32` / `ITrayNotify`),
        //   4. `nis_metas` (`NotifyIconSettings` registry fallback).
        let mut merged_rows: Vec<(TrayIconEntry, Option<usize>, bool)> = self
            .tap_order
            .iter()
            .filter_map(|k| {
                self.tap_items.get(k).map(|r| {
                    let ord = self.local_order_hints.get(&r.entry.id).copied().or_else(|| {
                        lookup_cached_identity_value(
                            &self.cached_ui_order_by_identity,
                            r.entry.guid.as_deref(),
                            &r.entry.exe_name,
                            r.entry.uid,
                        )
                    });
                    (r.entry.clone(), ord, false)
                })
            })
            .collect();

        for k in &self.proxy_order {
            if let Some(rec) = self.proxy_items.get(k) {
                if let Some((existing, ui_ord, _)) = merged_rows
                    .iter_mut()
                    .find(|(e, _, _)| Self::entries_match(e, &rec.entry))
                {
                    Self::merge_enrichment(existing, &rec.entry, rec.entry.is_promoted);
                    if ui_ord.is_none() {
                        *ui_ord = self.local_order_hints.get(&rec.entry.id).copied().or_else(|| {
                            lookup_cached_identity_value(
                                &self.cached_ui_order_by_identity,
                                rec.entry.guid.as_deref(),
                                &rec.entry.exe_name,
                                rec.entry.uid,
                            )
                        });
                    }
                } else {
                    let ord = self.local_order_hints.get(&rec.entry.id).copied().or_else(|| {
                        lookup_cached_identity_value(
                            &self.cached_ui_order_by_identity,
                            rec.entry.guid.as_deref(),
                            &rec.entry.exe_name,
                            rec.entry.uid,
                        )
                    });
                    merged_rows.push((rec.entry.clone(), ord, false));
                }
            }
        }

        for k in &self.com_order {
            if let Some(com_entry) = self.com_items.get(k) {
                if self.is_entry_tombstoned(com_entry) {
                    continue;
                }
                if let Some((existing, ui_ord, _)) = merged_rows
                    .iter_mut()
                    .find(|(e, _, _)| Self::entries_match(e, com_entry))
                {
                    let owned_by_tap = self.tap_items.contains_key(&existing.id);
                    Self::merge_enrichment(existing, com_entry, com_entry.is_promoted);
                    if !owned_by_tap {
                        let toolbar_updated =
                            toolbar_updated_keys.contains(&(com_entry.hwnd, com_entry.uid));
                        Self::merge_live_toolbar_frame(existing, com_entry, toolbar_updated);
                    }
                    if ui_ord.is_none() {
                        *ui_ord = self.local_order_hints.get(&com_entry.id).copied().or_else(
                            || {
                                lookup_cached_identity_value(
                                    &self.cached_ui_order_by_identity,
                                    com_entry.guid.as_deref(),
                                    &com_entry.exe_name,
                                    com_entry.uid,
                                )
                            },
                        );
                    }
                } else {
                    let ord = self
                        .local_order_hints
                        .get(&com_entry.id)
                        .copied()
                        .or_else(|| {
                            lookup_cached_identity_value(
                                &self.cached_ui_order_by_identity,
                                com_entry.guid.as_deref(),
                                &com_entry.exe_name,
                                com_entry.uid,
                            )
                        });
                    merged_rows.push((com_entry.clone(), ord, false));
                }
            }
        }

        for meta in nis_metas {
            if self.is_entry_tombstoned(&meta.entry) {
                continue;
            }
            let explicit_demoted = meta.explicit_reg_promoted == Some(false);
            if let Some((existing, ui_ord, demoted)) = merged_rows
                .iter_mut()
                .find(|(e, _, _)| Self::entries_match(e, &meta.entry))
            {
                // A tap/proxy record's identity is exactly what the application registered. A
                // registry row that merely resolves to the same window must never lend it a GUID.
                let unbound_live = existing.guid.is_none()
                    && (self.tap_items.contains_key(&existing.id)
                        || self.proxy_items.contains_key(&existing.id));
                Self::merge_enrichment(existing, &meta.entry, meta.is_promoted);
                if unbound_live {
                    existing.guid = None;
                }
                if ui_ord.is_none() {
                    *ui_ord = meta.ui_order.or_else(|| {
                        lookup_cached_identity_value(
                            &self.cached_ui_order_by_identity,
                            meta.entry.guid.as_deref(),
                            &meta.entry.exe_name,
                            meta.entry.uid,
                        )
                    });
                }
                if explicit_demoted {
                    *demoted = true;
                }
            } else if should_include_unmatched_nis_item(
                self.strict_live_only,
                self.nis_explorer_reachable,
                &meta,
            ) {
                let ord = self
                    .local_order_hints
                    .get(&meta.entry.id)
                    .copied()
                    .or(meta.ui_order)
                    .or_else(|| {
                        lookup_cached_identity_value(
                            &self.cached_ui_order_by_identity,
                            meta.entry.guid.as_deref(),
                            &meta.entry.exe_name,
                            meta.entry.uid,
                        )
                    });
                merged_rows.push((meta.entry, ord, explicit_demoted));
            }
        }

        // Post-merge live promotion enrichment using each merged icon's live tooltip, `(hwnd, uid)`,
        // GUID, cached Windows 11 `Shell_TrayWnd` UIA hints, and live `Shell_NotifyIconGetRect`
        // (with shared-chevron coordinate deduplication so overflow icons never false-promote).
        // Explicit `IsPromoted == 0` registry demotions are respected so unpinning an icon never
        // bounces back due to stale hidden-`Shell_TrayWnd` rects.
        let mut live_promoted_ids: Vec<TrayIconEntry> = Vec::new();
        for (entry, _, explicit_demoted) in &mut merged_rows {
            if !entry.is_visible {
                continue;
            }
            if self.cached_show_all_tray_icons {
                entry.is_promoted = true;
                continue;
            }
            if !entry.is_promoted && !*explicit_demoted && !self.cached_uia_hints.is_empty() {
                let exe_stem = uia_match_exe_stem(entry.guid.as_deref(), &entry.exe_name);
                if match_explorer_uia_hint_status(
                    entry.guid.as_deref(),
                    &entry.tooltip,
                    exe_stem,
                    &self.cached_uia_hints,
                )
                .is_primary_taskbar()
                {
                    entry.is_promoted = true;
                    live_promoted_ids.push(entry.clone());
                }
            }
        }
        if explorer_reachable
            && (did_nis_scan || check_explorer_rects)
            && !merged_rows.is_empty()
            && !crate::explorer_guard::is_native_tray_borrowed()
        {
            let mut probes: Vec<ExplorerRectProbeResult> = merged_rows
                .iter()
                .map(|(entry, _, _)| {
                    if entry.is_visible {
                        probe_entry_explorer_rect_status(entry)
                    } else {
                        ExplorerRectProbeResult::NotRegistered
                    }
                })
                .collect();
            deduplicate_shared_chevron_rect_coords(&mut probes);
            for ((entry, _, explicit_demoted), probe) in merged_rows.iter_mut().zip(probes) {
                if entry.is_visible
                    && !entry.is_promoted
                    && !*explicit_demoted
                    && probe.is_visible_on_primary_taskbar()
                {
                    entry.is_promoted = true;
                    live_promoted_ids.push(entry.clone());
                }
            }
        }
        for promoted in &live_promoted_ids {
            for rec in self.tap_items.values_mut() {
                if Self::entries_match(&rec.entry, promoted) {
                    rec.entry.is_promoted = true;
                }
            }
            for rec in self.proxy_items.values_mut() {
                if Self::entries_match(&rec.entry, promoted) {
                    rec.entry.is_promoted = true;
                }
            }
            for com_entry in self.com_items.values_mut() {
                if Self::entries_match(com_entry, promoted) {
                    com_entry.is_promoted = true;
                }
            }
        }

        // Sync identity lookup table for `Shell_NotifyIconGetRect` (`dwData == 3`) and `EVENT_OBJECT_DESTROY`
        // liveness watch before visibility filtering so hidden or unbound (`hwnd == 0`) icons remain tracked.
        let build_rect_identity = |e: &TrayIconEntry| -> ProxyRectIdentity {
            let (pid, tid) = if e.hwnd != 0 {
                let mut p: u32 = 0;
                let t = unsafe {
                    GetWindowThreadProcessId(HWND(e.hwnd as *mut c_void), Some(&mut p))
                };
                (p, t)
            } else {
                (0, 0)
            };
            let exe_key = if !e.exe_name.is_empty() {
                normalize_path_key(&resolve_notify_icon_exe_path(&e.exe_name))
            } else {
                String::new()
            };
            ProxyRectIdentity {
                id: e.id.clone(),
                hwnd: e.hwnd,
                uid: e.uid,
                guid: e.guid.clone(),
                exe_key,
                pid,
                tid,
            }
        };
        let mut identities =
            Vec::with_capacity(self.tap_items.len() + self.proxy_items.len() + merged_rows.len());
        for rec in self.tap_items.values() {
            identities.push(build_rect_identity(&rec.entry));
        }
        for rec in self.proxy_items.values() {
            if !self.tap_items.contains_key(&rec.entry.id) {
                identities.push(build_rect_identity(&rec.entry));
            }
        }
        for (e, _, _) in &merged_rows {
            if !self.tap_items.contains_key(&e.id) && !self.proxy_items.contains_key(&e.id) {
                identities.push(build_rect_identity(e));
            }
        }
        if let Ok(mut id_guard) = self.proxy_identities.write() {
            *id_guard = identities;
        }

        merged_rows.retain(|(e, _, _)| e.is_visible);

        // Ensure deterministic deduplication by `id` and sort promoted icons LAST (rightmost in UI),
        // preserving Windows 11 `UIOrderList` order within BOTH the collapsible and promoted zones.
        let mut seen_ids = HashSet::with_capacity(merged_rows.len());
        merged_rows.retain(|(e, _, _)| seen_ids.insert(e.id.clone()));
        merged_rows.sort_by_key(|(entry, ui_ord, _)| {
            (entry.is_promoted, ui_ord.unwrap_or(usize::MAX))
        });
        let list: Vec<TrayIconEntry> = merged_rows.into_iter().map(|(e, _, _)| e).collect();
        prune_verified_tray_callbacks(&seen_ids);

        let mut snap = self
            .shared_snapshot
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let changed = *snap != list;
        let current_membership: Vec<String> = list.iter().map(|e| e.id.clone()).collect();
        let membership_changed = current_membership != self.last_logged_membership;
        if !self.initial_summary_logged || (changed && membership_changed) {
            self.initial_summary_logged = true;
            self.last_logged_membership = current_membership;
            let explorer_raw = find_explorer_primary_tray_hwnd().map_or(0, |h| h.0 as isize);
            crate::logger::log_info(format!(
                "tray sync summary: explorer=0x{explorer_raw:x} tap={} proxy={} com={} nis_total={} committed={} strict_live={}",
                self.tap_items.len(),
                self.proxy_items.len(),
                self.com_items.len(),
                self.cached_nis_items.len(),
                list.len(),
                self.strict_live_only
            ));
        }
        if !changed {
            return None;
        }
        *snap = list.clone();
        Some(list)
    }
}

#[cfg(test)]
mod tap_state_tests {
    use super::*;
    use crate::tray::tap_protocol::{TAP_NIF_GUID, TapIconRgba};

    fn make_hermetic_state() -> TrayState {
        TrayState {
            tap_items: HashMap::new(),
            tap_order: Vec::new(),
            tap_visuals: HashMap::new(),
            tap_active: true,
            proxy_items: HashMap::new(),
            proxy_order: Vec::new(),
            proxy_visuals: HashMap::new(),
            com_items: HashMap::new(),
            com_order: Vec::new(),
            deleted_identities: HashSet::new(),
            toolbar_scanner: TrayScanner::new(32),
            png_cache: HashMap::new(),
            path_icon_cache: HashMap::new(),
            cached_nis_items: Vec::new(),
            nis_explorer_verified_ids: HashSet::new(),
            cached_ui_order_by_identity: HashMap::new(),
            cached_promoted_by_identity: HashMap::new(),
            cached_uia_hints: Vec::new(),
            cached_show_all_tray_icons: false,
            local_order_hints: HashMap::new(),
            pending_local_override: Arc::new(Mutex::new(None)),
            pending_blink_clears: Arc::new(Mutex::new(Vec::new())),
            known_nis_exes: HashSet::new(),
            last_live_nis_exes: HashSet::new(),
            last_live_nis_pids: HashSet::new(),
            nis_initialized: true,
            nis_explorer_reachable: false,
            liveness_tick_counter: 0,
            strict_live_only: true,
            initial_summary_logged: true,
            last_logged_membership: Vec::new(),
            icon_target_px: 32,
            hermetic_nis_cache: true,
            shared_snapshot: Arc::new(RwLock::new(Vec::new())),
            proxy_identities: Arc::new(RwLock::new(Vec::new())),
            on_change: Arc::new(|_| {}),
        }
    }

    #[test]
    fn tap_authoritative_merge_handles_incremental_flags_state_mask_version_and_delete() {
        let mut state = make_hermetic_state();
        let hwnd: isize = 0x0042_1234;
        let uid: u32 = 9;

        // Seed a stale NIS row with wrong guessed callback/tooltip but persisted `is_promoted = true`.
        state.cached_nis_items.push(NisItemMeta {
            entry: TrayIconEntry {
                id: format!("hwnd:{hwnd:#x}:uid:{uid}"),
                hwnd,
                uid,
                callback_message: 0x0401,
                version: 0,
                exe_name: r"C:\Apps\WeChat\WeChat.exe".into(),
                tooltip: "Stale Registry Tip".into(),
                is_visible: true,
                is_promoted: true,
                ..Default::default()
            },
            is_promoted: true,
            explicit_reg_promoted: Some(true),
            ui_order: Some(3),
            rect_verified: true,
            uia_verified: false,
            helper_verified: false,
            dedicated_tray_verified: false,
            has_icon_snapshot: false,
            explorer_allowlisted_guid: None,
            bluetooth_live_verified: false,
            process_live_verified: true,
        });

        // 1. NIM_ADD from tap with authoritative callback, tooltip, and straight RGBA icon.
        let red_2x2 = TapIconRgba {
            width: 2,
            height: 2,
            pixels: vec![
                255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
            ],
        };
        let add = TapNotifyIcon {
            dw_message: TAP_NIM_ADD,
            uid,
            owner_hwnd: hwnd as i64,
            u_flags: TAP_NIF_MESSAGE | TAP_NIF_TIP | TAP_NIF_ICON,
            u_callback_message: 0x0499,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: "微信".into(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: Some(red_2x2),
        };
        let (list, balloon) = state.apply_tap_event(&add, r"C:\Apps\WeChat\WeChat.exe".into());
        assert!(balloon.is_none());
        let list = list.expect("NIM_ADD must commit snapshot");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].callback_message, 0x0499);
        assert_eq!(list[0].tooltip, "微信");
        assert!(list[0].is_promoted, "must preserve persisted NIS promoted zone");
        assert_eq!(list[0].icon.as_ref().map(|i| (i.width, i.height)), Some((2, 2)));

        // 2. NIM_SETVERSION upgrades protocol version to NOTIFYICON_VERSION_4.
        let set_ver = TapNotifyIcon {
            dw_message: TAP_NIM_SETVERSION,
            uid,
            owner_hwnd: hwnd as i64,
            u_flags: 0,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: NOTIFYICON_VERSION_4,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        };
        let (list, _) = state.apply_tap_event(&set_ver, String::new());
        let list = list.expect("NIM_SETVERSION must commit updated version");
        assert_eq!(list[0].version, NOTIFYICON_VERSION_4);
        assert_eq!(list[0].callback_message, 0x0499);

        // 3. NIM_MODIFY with NIF_STATE + NIS_HIDDEN hides icon (even with stale NIS row present).
        let hide = TapNotifyIcon {
            dw_message: TAP_NIM_MODIFY,
            uid,
            owner_hwnd: hwnd as i64,
            u_flags: TAP_NIF_STATE,
            u_callback_message: 0,
            dw_state: TAP_NIS_HIDDEN,
            dw_state_mask: TAP_NIS_HIDDEN,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        };
        let (list, _) = state.apply_tap_event(&hide, String::new());
        let list = list.expect("hiding icon must commit empty visible list");
        assert!(list.is_empty(), "hidden tap icon must not reappear via NIS");

        // 4. NIM_MODIFY clearing NIS_HIDDEN restores visibility while keeping tip/callback/version.
        let show = TapNotifyIcon {
            dw_message: TAP_NIM_MODIFY,
            uid,
            owner_hwnd: hwnd as i64,
            u_flags: TAP_NIF_STATE,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: TAP_NIS_HIDDEN,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        };
        let (list, _) = state.apply_tap_event(&show, String::new());
        let list = list.expect("unhiding icon must restore it");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].tooltip, "微信");
        assert_eq!(list[0].callback_message, 0x0499);
        assert_eq!(list[0].version, NOTIFYICON_VERSION_4);

        // 5. NIF_INFO emits ShellTrayBalloonEvent for both non-empty show and empty-body withdraw.
        let show_balloon = TapNotifyIcon {
            dw_message: TAP_NIM_MODIFY,
            uid,
            owner_hwnd: hwnd as i64,
            u_flags: TAP_NIF_INFO,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0x1,
            guid_bytes: None,
            tip: String::new(),
            info: "收到新消息".into(),
            info_title: "微信".into(),
            icon_rgba: None,
        };
        let (_, balloon_ev) = state.apply_tap_event(&show_balloon, String::new());
        let balloon_ev = balloon_ev.expect("NIF_INFO must emit ShellTrayBalloonEvent");
        assert_eq!(balloon_ev.owner_hwnd, hwnd);
        assert_eq!(balloon_ev.uid, uid);
        assert_eq!(balloon_ev.callback_message, 0x0499);
        assert_eq!(balloon_ev.protocol_version, NOTIFYICON_VERSION_4);
        assert_eq!(balloon_ev.title, "微信");
        assert_eq!(balloon_ev.body, "收到新消息");
        assert!(balloon_ev.icon_rgba.is_some());

        let withdraw_balloon = TapNotifyIcon {
            info: String::new(),
            info_title: String::new(),
            ..show_balloon
        };
        let (_, withdraw_ev) = state.apply_tap_event(&withdraw_balloon, String::new());
        let withdraw_ev = withdraw_ev.expect("empty NIF_INFO must emit withdraw event");
        assert!(withdraw_ev.body.is_empty());

        // 6. NIM_DELETE removes the icon cleanly.
        let del = TapNotifyIcon {
            dw_message: TAP_NIM_DELETE,
            uid,
            owner_hwnd: hwnd as i64,
            u_flags: TAP_NIF_GUID,
            u_callback_message: 0,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: String::new(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        };
        let (list, _) = state.apply_tap_event(&del, String::new());
        assert_eq!(list.unwrap_or_default().len(), 0);
    }

    #[test]
    fn remove_tap_owner_evicts_crashed_app_icons() {
        let mut state = make_hermetic_state();
        let hwnd: isize = 0x0055_0001;
        let add = TapNotifyIcon {
            dw_message: TAP_NIM_ADD,
            uid: 1,
            owner_hwnd: hwnd as i64,
            u_flags: TAP_NIF_MESSAGE | TAP_NIF_TIP,
            u_callback_message: 0x0401,
            dw_state: 0,
            dw_state_mask: 0,
            u_timeout_or_version: 0,
            dw_info_flags: 0,
            guid_bytes: None,
            tip: "Crashed App".into(),
            info: String::new(),
            info_title: String::new(),
            icon_rgba: None,
        };
        let (list, _) = state.apply_tap_event(&add, r"C:\Apps\Crash.exe".into());
        assert_eq!(list.unwrap().len(), 1);

        let after_crash = state.remove_tap_owner(hwnd).expect("crash eviction commits");
        assert!(after_crash.is_empty());
    }
}

