//! Registry-record and raw/merged `ToolbarWindow32` button types plus the pure 3-container merger
//! that deduplicates by the runtime `(owner_hwnd, uid)` key, enriches from
//! `HKCU\Control Panel\NotifyIconSettings`, and drops only buttons hidden in every container.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::icons::IconRgba;
use crate::window_tracker::normalize_path_key;

use super::super::core::compute_tray_frame_hash;
use super::super::layout_store::TrayStableKey;
use super::super::state::{format_guid, make_tray_id};
use super::diagnostics::{TBSTATE_HIDDEN_FLAG, TrayMergeReport, TrayToolbarContainer};
use super::path_resolve::{parse_guid_str, resolve_notify_icon_exe_path};
use super::{BLANK_FRAME_HASH, TrayIconEntry};

/// Lightweight metadata entry read from `HKCU\Control Panel\NotifyIconSettings\*` without decoding
/// `IconSnapshot` blobs, used for initial `IsPromoted` classification, `IconGuid` enrichment, and
/// asynchronous registry writeback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifyIconRegRecord {
    pub subkey_name: String,
    pub resolved_exe: PathBuf,
    pub uid: Option<u32>,
    pub icon_guid: Option<String>,
    pub is_promoted: bool,
    /// `InitialTooltip` REG_SZ recorded by Explorer when the icon was first registered.
    pub initial_tooltip: String,
}

/// Raw button metadata extracted from one of the three `ToolbarWindow32` containers before
/// filtering hidden/invalid entries and deduplicating by `(owner_hwnd, uid)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawToolbarTrayItem {
    pub container: TrayToolbarContainer,
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub hicon: isize,
    pub tooltip: String,
    pub exe_path: String,
    pub guid: Option<String>,
    pub tb_state: u8,
    pub hwnd_valid: bool,
    pub icon: Option<IconRgba>,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

/// Deduplicated system tray item merged across all three `ToolbarWindow32` containers, preserving
/// complete callback metadata (`owner_hwnd`, `uid`, `callback_message`, `version`, `hicon`,
/// `tooltip`, `exe_path`, `guid`) and its highest-priority container source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedToolbarTrayItem {
    pub container: TrayToolbarContainer,
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_message: u32,
    pub version: u32,
    pub hicon: isize,
    pub tooltip: String,
    pub exe_path: String,
    pub guid: Option<String>,
    pub icon: Option<IconRgba>,
    pub is_promoted: bool,
    /// `TBBUTTON.fsState` of the preferred raw record (bit `0x08` = `TBSTATE_HIDDEN`, kept for
    /// diagnostics only — never a drop criterion).
    pub tb_state: u8,
    /// `ToolbarWindow32` HWND (owned by `explorer.exe`) hosting this icon's button, recorded at
    /// enumeration time so a UIPI-blocked (`ERROR_ACCESS_DENIED`) click can be relayed through
    /// explorer's own Medium-IL toolbar instead of being dropped.
    pub source_toolbar_hwnd: isize,
    /// `TBBUTTON.idCommand` of this icon's button inside `source_toolbar_hwnd`.
    pub toolbar_command_id: u32,
}

impl MergedToolbarTrayItem {
    /// Computes the cross-reboot [`TrayStableKey`] for this merged toolbar tray item.
    pub fn stable_key(&self) -> TrayStableKey {
        let fallback = make_tray_id(self.owner_hwnd, self.uid, self.guid.as_deref());
        TrayStableKey::from_parts(
            self.guid.as_deref(),
            &self.exe_path,
            self.uid,
            Some(&fallback),
        )
    }

    /// Converts a cloned view into a public [`TrayIconEntry`].
    pub fn to_tray_entry(&self) -> TrayIconEntry {
        self.clone().into_tray_entry()
    }

    /// Consumes this item into a public [`TrayIconEntry`] (`is_visible = true` for all surviving
    /// non-hidden buttons across all 3 containers).
    pub fn into_tray_entry(self) -> TrayIconEntry {
        let id = make_tray_id(self.owner_hwnd, self.uid, self.guid.as_deref());
        let frame_hash = compute_tray_frame_hash(self.icon.as_ref());
        let frame_revision = u64::from(frame_hash != BLANK_FRAME_HASH);
        TrayIconEntry {
            id,
            hwnd: self.owner_hwnd,
            uid: self.uid,
            callback_message: self.callback_message,
            version: self.version,
            exe_name: self.exe_path,
            tooltip: self.tooltip,
            icon: self.icon,
            guid: self.guid,
            is_visible: true,
            is_promoted: self.is_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame: false,
            is_blinking: false,
            source_toolbar_hwnd: self.source_toolbar_hwnd,
            toolbar_command_id: self.toolbar_command_id,
        }
    }

    /// `true` when the preferred raw record folded into this item carried `TBSTATE_HIDDEN`.
    #[inline]
    pub fn is_tb_hidden(&self) -> bool {
        self.tb_state & TBSTATE_HIDDEN_FLAG != 0
    }
}

/// Determines the initial `is_promoted` (Pinned vs Collapsible) zone for a newly discovered tray
/// icon:
/// - `true` (Pinned) if discovered in Container 1 (`SysPagerPromoted`) OR if its matching
///   `HKCU\Control Panel\NotifyIconSettings\*` entry has `IsPromoted == 1`;
/// - `false` (Collapsible) otherwise (including Container 3 `NotifyIconOverflowWindow`).
#[inline]
pub fn default_is_promoted_for_source(
    container: Option<TrayToolbarContainer>,
    registry_is_promoted: Option<bool>,
) -> bool {
    matches!(container, Some(TrayToolbarContainer::SysPagerPromoted))
        || registry_is_promoted == Some(true)
}

pub(in crate::tray) fn normalized_guid_string(raw: Option<&str>) -> Option<String> {
    raw.and_then(parse_guid_str)
        .and_then(|g| format_guid(&g))
}

pub(in crate::tray) fn normalized_exe_key_from_str(exe_path: &str) -> String {
    let trimmed = exe_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    normalize_path_key(&resolve_notify_icon_exe_path(trimmed))
}

pub(in crate::tray) fn find_matching_reg_record<'a>(
    records: &'a [NotifyIconRegRecord],
    guid: Option<&str>,
    exe_path: &str,
    uid: u32,
) -> Option<&'a NotifyIconRegRecord> {
    if records.is_empty() {
        return None;
    }
    if let Some(target_guid) = normalized_guid_string(guid)
        && let Some(hit) = records
            .iter()
            .find(|r| normalized_guid_string(r.icon_guid.as_deref()).as_deref() == Some(target_guid.as_str()))
    {
        return Some(hit);
    }

    let norm_exe = normalized_exe_key_from_str(exe_path);
    if norm_exe.is_empty() {
        return None;
    }

    // 1. Exact `ExecutablePath` + `UID` match.
    if let Some(hit) = records.iter().find(|r| {
        normalize_path_key(&r.resolved_exe) == norm_exe && r.uid == Some(uid)
    }) {
        return Some(hit);
    }

    // 2. Single-icon process fallback on `ExecutablePath` (only when the registry does not record
    //    multiple distinct icon identities for this executable).
    let same_exe: Vec<&NotifyIconRegRecord> = records
        .iter()
        .filter(|r| normalize_path_key(&r.resolved_exe) == norm_exe)
        .collect();
    if same_exe.is_empty() {
        return None;
    }
    let distinct_identities: HashSet<(Option<u32>, Option<String>)> = same_exe
        .iter()
        .map(|r| (r.uid, normalized_guid_string(r.icon_guid.as_deref())))
        .collect();
    if same_exe.len() == 1 || distinct_identities.len() <= 1 {
        same_exe.into_iter().next()
    } else if uid == 0 {
        same_exe
            .iter()
            .copied()
            .find(|r| r.uid.is_none() || r.uid == Some(0))
    } else {
        None
    }
}

/// Pure 3-container merger (visibility is decided earlier by
/// `classify_toolbar_tray_button`, never here):
/// - Drops only structurally dead buttons (`owner_hwnd == 0` or `!hwnd_valid`); a `TBSTATE_HIDDEN`
///   flag on a third-party button is **not** a drop criterion (Win11 22H2+ XAML hosts flag live
///   promoted / overflow buttons hidden while `Shell_TrayWnd` is hidden);
/// - Deduplicates strictly by the **runtime** key `(normalized_owner_hwnd, uid)` — never by
///   `(exe_path, uid)`, which collides on empty paths / `"class:<Name>"` identities of elevated
///   siblings and would swallow all but one of them;
/// - When the same key appears in several containers, keeps the highest-priority container
///   (`SysPagerPromoted > TrayNotifyDirect > OverflowWindow`) and prefers the record that has
///   `h_icon != 0` and is not `TBSTATE_HIDDEN`, enriching every missing field;
/// - Enriches `guid` and initial `is_promoted` from `reg_records` (`SysPagerPromoted` or registry
///   `IsPromoted == 1` -> Pinned; `OverflowWindow` -> Collapsible).
pub fn merge_toolbar_tray_items(
    raw_items: Vec<RawToolbarTrayItem>,
    reg_records: &[NotifyIconRegRecord],
) -> Vec<MergedToolbarTrayItem> {
    merge_toolbar_tray_items_with_report(raw_items, reg_records).0
}

/// `raw` is a strictly better primary record than what has been stored so far: it carries a real
/// `hIcon` where the stored one has none, or it is not `TBSTATE_HIDDEN` where the stored one is.
#[inline]
fn raw_tray_record_is_preferred(raw: &RawToolbarTrayItem, dst: &MergedToolbarTrayItem) -> bool {
    (dst.hicon == 0 && raw.hicon != 0) || (dst.is_tb_hidden() && !raw_is_tb_hidden(raw))
}

#[inline]
fn raw_is_tb_hidden(raw: &RawToolbarTrayItem) -> bool {
    raw.tb_state & TBSTATE_HIDDEN_FLAG != 0
}

/// Report-returning variant of [`merge_toolbar_tray_items`] used by `--list-tray` to prove zero
/// key collisions swallowed an icon.
pub fn merge_toolbar_tray_items_with_report(
    raw_items: Vec<RawToolbarTrayItem>,
    reg_records: &[NotifyIconRegRecord],
) -> (Vec<MergedToolbarTrayItem>, Vec<TrayMergeReport>) {
    let mut index_by_key: HashMap<(isize, u32), usize> = HashMap::new();
    let mut merged: Vec<MergedToolbarTrayItem> = Vec::new();
    let mut merges: Vec<TrayMergeReport> = Vec::new();

    for raw in raw_items {
        if raw.owner_hwnd == 0 || !raw.hwnd_valid {
            continue;
        }
        let norm_guid = normalized_guid_string(raw.guid.as_deref());
        let key = (raw.owner_hwnd, raw.uid);
        if let Some(&idx) = index_by_key.get(&key) {
            let dst = &mut merged[idx];
            let preferred = raw_tray_record_is_preferred(&raw, dst);
            if raw.container.priority() > dst.container.priority() {
                dst.container = raw.container;
            }
            if preferred || dst.callback_message == 0 {
                dst.callback_message = raw.callback_message;
            }
            if preferred || dst.version == 0 {
                dst.version = raw.version;
            }
            if preferred || dst.hicon == 0 {
                dst.hicon = raw.hicon;
            }
            if preferred || dst.tooltip.is_empty() {
                dst.tooltip = raw.tooltip.clone();
            }
            if preferred || dst.exe_path.is_empty() {
                dst.exe_path = raw.exe_path.clone();
            }
            if dst.icon.is_none() && raw.icon.is_some() {
                dst.icon = raw.icon.clone();
            }
            // Only a strictly better record (non-hidden where the stored one is hidden) may
            // decide the folded state: a later hidden twin must never clobber a visible one, or
            // the "hidden in every container" rule below would drop live icons.
            if preferred {
                dst.tb_state = raw.tb_state;
            }
            if dst.guid.is_none() && norm_guid.is_some() {
                dst.guid = norm_guid.clone();
            }
            if dst.source_toolbar_hwnd == 0 || preferred {
                dst.source_toolbar_hwnd = raw.source_toolbar_hwnd;
                dst.toolbar_command_id = raw.toolbar_command_id;
            }
            match merges
                .iter_mut()
                .find(|m| m.owner_hwnd == raw.owner_hwnd && m.uid == raw.uid)
            {
                Some(report) => {
                    report.absorbed_from.push(raw.container);
                    if preferred {
                        report.preferred_source = Some(raw.container);
                    }
                }
                None => merges.push(TrayMergeReport {
                    owner_hwnd: raw.owner_hwnd,
                    uid: raw.uid,
                    kept_container: dst.container,
                    absorbed_from: vec![raw.container],
                    preferred_source: preferred.then_some(raw.container),
                }),
            }
        } else {
            let idx = merged.len();
            index_by_key.insert(key, idx);
            merged.push(MergedToolbarTrayItem {
                container: raw.container,
                owner_hwnd: raw.owner_hwnd,
                uid: raw.uid,
                callback_message: raw.callback_message,
                version: raw.version,
                hicon: raw.hicon,
                tooltip: raw.tooltip,
                exe_path: raw.exe_path,
                guid: norm_guid,
                icon: raw.icon,
                is_promoted: raw.container.default_is_promoted(),
                tb_state: raw.tb_state,
                source_toolbar_hwnd: raw.source_toolbar_hwnd,
                toolbar_command_id: raw.toolbar_command_id,
            });
        }
    }

    for item in &mut merged {
        let reg_hit = find_matching_reg_record(
            reg_records,
            item.guid.as_deref(),
            &item.exe_path,
            item.uid,
        );
        if item.guid.is_none()
            && let Some(hit) = reg_hit
            && let Some(g) = normalized_guid_string(hit.icon_guid.as_deref())
        {
            item.guid = Some(g);
        }
        item.is_promoted =
            default_is_promoted_for_source(Some(item.container), reg_hit.map(|r| r.is_promoted));
    }

    // Visible in at least one container, or gone: a button hidden everywhere is an application
    // helper icon Explorer never shows (the second WeChat / NVIDIA icon). Explorer-owned hidden
    // buttons were already classified away upstream, so every survivor here is third-party.
    merged.retain(|item| !item.is_tb_hidden());

    (merged, merges)
}
