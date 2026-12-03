use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW};
use windows::core::HSTRING;
use crate::dock_store::json_escape_str;
use crate::{Result, ShellWin32Error};

use super::types::{TRAY_LAYOUT_SCHEMA_VERSION, TrayIconEntry, TrayRuntimeKey, normalized_exe_key_from_str, normalized_guid_string};

// ---------------------------------------------------------------------------
// Stable Key (`TrayStableKey`), Dual-Zone Partitioning & `tray_layout.json`
// ---------------------------------------------------------------------------

/// Cross-reboot stable identifier for a system tray icon.
///
/// Format precedence:
/// 1. Normalized GUID (`"guid:<lowercase-hyphenated>"`) when a valid non-zero GUID is present;
/// 2. `lowercase(resolved_exe_path) + "#" + uID` (e.g. `c:\program files\app\app.exe#1`);
/// 3. Fallback `"id:<lower-id>"` or `"uid:<uid>"` if neither GUID nor executable path is available.
///
/// For single-tray-icon processes whose `uID` changes dynamically across restarts,
/// [`TrayStableKey::exe_fallback_key`] extracts `lowercase(resolved_exe_path)` so persisted zone
/// and ordering are preserved seamlessly.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrayStableKey(String);

impl TrayStableKey {
    /// Builds the canonical [`TrayStableKey`] for a live [`TrayIconEntry`].
    pub fn from_entry(entry: &TrayIconEntry) -> Self {
        Self::from_parts(
            entry.guid.as_deref(),
            &entry.exe_name,
            entry.uid,
            Some(&entry.id),
        )
    }

    /// Builds a canonical [`TrayStableKey`] from optional GUID, executable path, `uID`, and
    /// optional fallback ID string.
    pub fn from_parts(
        guid: Option<&str>,
        exe_path: &str,
        uid: u32,
        fallback_id: Option<&str>,
    ) -> Self {
        if let Some(norm_guid) = normalized_guid_string(guid) {
            return Self(format!("guid:{norm_guid}"));
        }
        let norm_exe = normalized_exe_key_from_str(exe_path);
        if !norm_exe.is_empty() {
            return Self(format!("{norm_exe}#{uid}"));
        }
        if let Some(fid) = fallback_id {
            let trimmed = fid.trim();
            if let Some(after) = trimmed
                .strip_prefix("guid:")
                .or_else(|| trimmed.strip_prefix("GUID:"))
                && let Some(norm_guid) = normalized_guid_string(Some(after))
            {
                return Self(format!("guid:{norm_guid}"));
            }
            if !trimmed.is_empty() {
                return Self(format!("id:{}", trimmed.to_ascii_lowercase()));
            }
        }
        Self(format!("uid:{uid}"))
    }

    /// Normalizes a persisted key string from `tray_layout.json` into canonical form.
    pub fn normalize_raw(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self(String::new());
        }
        if let Some(after) = trimmed
            .strip_prefix("guid:")
            .or_else(|| trimmed.strip_prefix("GUID:"))
        {
            if let Some(norm_guid) = normalized_guid_string(Some(after)) {
                return Self(format!("guid:{norm_guid}"));
            }
            return Self(format!(
                "guid:{}",
                after.trim().trim_matches(['{', '}']).to_ascii_lowercase()
            ));
        }
        if let Some(norm_guid) = normalized_guid_string(Some(trimmed)) {
            return Self(format!("guid:{norm_guid}"));
        }
        if let Some(after) = trimmed
            .strip_prefix("id:")
            .or_else(|| trimmed.strip_prefix("ID:"))
        {
            return Self(format!("id:{}", after.trim().to_ascii_lowercase()));
        }
        if let Some(after) = trimmed
            .strip_prefix("uid:")
            .or_else(|| trimmed.strip_prefix("UID:"))
        {
            return Self(format!("uid:{}", after.trim()));
        }
        if let Some((prefix, suffix)) = trimmed.rsplit_once('#')
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && let Ok(uid) = suffix.parse::<u32>()
        {
            let norm_exe = normalized_exe_key_from_str(prefix);
            if !norm_exe.is_empty() {
                return Self(format!("{norm_exe}#{uid}"));
            }
        }
        let norm_exe = normalized_exe_key_from_str(trimmed);
        if !norm_exe.is_empty() {
            Self(norm_exe)
        } else {
            Self(trimmed.to_ascii_lowercase())
        }
    }

    /// Returns the canonical string slice representation.
    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes this key and returns its underlying canonical `String`.
    #[inline]
    pub fn into_string(self) -> String {
        self.0
    }

    /// Returns `true` if this key is backed by a normalized GUID.
    #[inline]
    pub fn is_guid(&self) -> bool {
        self.0.starts_with("guid:")
    }

    /// Returns the `lowercase(exe_path)` fallback key when this key is executable-backed
    /// (`"<exe>#<uid>"` or bare `"<exe>"`), or `None` for GUID/id/uid-only keys.
    pub fn exe_fallback_key(&self) -> Option<&str> {
        if self.0.is_empty()
            || self.0.starts_with("guid:")
            || self.0.starts_with("id:")
            || self.0.starts_with("uid:")
        {
            return None;
        }
        if let Some((prefix, suffix)) = self.0.rsplit_once('#')
            && !prefix.is_empty()
            && !suffix.is_empty()
            && suffix.bytes().all(|b| b.is_ascii_digit())
            && suffix.parse::<u32>().is_ok()
        {
            return Some(prefix);
        }
        Some(self.0.as_str())
    }

    /// Returns `true` when this key matches `entry` either exactly or (for single-tray-icon
    /// processes with dynamic `uID`) via `lowercase(exe_path)`.
    pub fn matches_entry(&self, entry: &TrayIconEntry, single_icon_process: bool) -> bool {
        let entry_key = Self::from_entry(entry);
        if self == &entry_key {
            return true;
        }
        if single_icon_process
            && let Some(key_exe) = self.exe_fallback_key()
        {
            let entry_exe = normalized_exe_key_from_str(&entry.exe_name);
            if !entry_exe.is_empty() && key_exe == entry_exe {
                return true;
            }
        }
        false
    }
}

impl fmt::Display for TrayStableKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for TrayStableKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<String> for TrayStableKey {
    fn from(value: String) -> Self {
        Self::normalize_raw(&value)
    }
}

impl TrayIconEntry {
    /// Computes the cross-reboot [`TrayStableKey`] for this tray icon.
    pub fn stable_key(&self) -> TrayStableKey {
        TrayStableKey::from_entry(self)
    }

    /// Runtime slot key `(normalized_owner_hwnd, uid)`.
    #[inline]
    pub const fn runtime_key(&self) -> TrayRuntimeKey {
        (self.hwnd, self.uid)
    }

    /// Deterministic non-zero 64-bit runtime slot ID derived from `(hwnd, uid)` when `hwnd != 0`,
    /// falling back to `id` when `hwnd == 0` (unbound `NotifyIconSettings` entries).
    #[inline]
    pub fn runtime_id(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        if self.hwnd != 0 {
            for b in (self.hwnd as u64).to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            for b in self.uid.to_le_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        } else {
            for &b in self.id.as_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        if h == 0 { 1 } else { h }
    }
}

/// Dual-zone MenuBar tray partition: `[ › ] [ Collapsible ] │ [ Pinned ]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrayZone {
    Collapsible,
    Pinned,
}

/// Persisted dual-zone tray ordering and expansion state stored in
/// `%APPDATA%\rune-mac-shell\tray_layout.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLayoutConfig {
    pub schema_version: u32,
    pub pinned_keys: Vec<String>,
    pub collapsible_keys: Vec<String>,
    pub is_expanded: bool,
}

impl Default for TrayLayoutConfig {
    fn default() -> Self {
        Self {
            schema_version: TRAY_LAYOUT_SCHEMA_VERSION,
            pinned_keys: Vec::new(),
            collapsible_keys: Vec::new(),
            is_expanded: false,
        }
    }
}

impl TrayLayoutConfig {
    /// Normalizes all persisted keys, deduplicates within each zone, and resolves any cross-zone
    /// duplicate deterministically in favor of `pinned_keys`.
    pub fn normalized(mut self) -> Self {
        if self.schema_version == 0 {
            self.schema_version = TRAY_LAYOUT_SCHEMA_VERSION;
        }
        let mut seen = HashSet::new();
        let mut pinned = Vec::with_capacity(self.pinned_keys.len());
        for raw in self.pinned_keys {
            let norm = TrayStableKey::normalize_raw(&raw).into_string();
            if !norm.is_empty() && seen.insert(norm.clone()) {
                pinned.push(norm);
            }
        }
        let mut collapsible = Vec::with_capacity(self.collapsible_keys.len());
        for raw in self.collapsible_keys {
            let norm = TrayStableKey::normalize_raw(&raw).into_string();
            if !norm.is_empty() && seen.insert(norm.clone()) {
                collapsible.push(norm);
            }
        }
        self.pinned_keys = pinned;
        self.collapsible_keys = collapsible;
        self
    }
}

/// Ordered dual-zone output produced by [`partition_tray_icons`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayLayoutPartition {
    /// Left-hand collapsible tray icons (`is_promoted == false`), ordered left-to-right.
    pub collapsible: Vec<TrayIconEntry>,
    /// Right-hand pinned tray icons (`is_promoted == true`), ordered left-to-right.
    pub pinned: Vec<TrayIconEntry>,
    /// Persisted expansion preference copied from [`TrayLayoutConfig::is_expanded`].
    pub is_expanded: bool,
}

impl TrayLayoutPartition {
    /// Returns a flattened icon list in UI order (`collapsible` first, `pinned` last).
    pub fn into_ordered_entries(mut self) -> Vec<TrayIconEntry> {
        self.collapsible.extend(self.pinned);
        self.collapsible
    }

    /// Clones a flattened icon list in UI order (`collapsible` first, `pinned` last).
    pub fn ordered_entries(&self) -> Vec<TrayIconEntry> {
        let mut out = Vec::with_capacity(self.collapsible.len() + self.pinned.len());
        out.extend(self.collapsible.iter().cloned());
        out.extend(self.pinned.iter().cloned());
        out
    }
}

/// Outcome of applying a drag reorder or cross-divider zone switch via [`apply_tray_drag_reorder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayDragCommitResult {
    pub config: TrayLayoutConfig,
    pub moved_key: TrayStableKey,
    pub from_zone: TrayZone,
    pub to_zone: TrayZone,
    pub crossed_divider: bool,
    pub changed: bool,
}

struct PartitionInternal {
    collapsible: Vec<TrayIconEntry>,
    pinned: Vec<TrayIconEntry>,
    matched_pinned_slots: HashSet<usize>,
    matched_collapsible_slots: HashSet<usize>,
    norm_pinned_keys: Vec<TrayStableKey>,
    norm_collapsible_keys: Vec<TrayStableKey>,
}

fn partition_tray_icons_internal(
    live_entries: &[TrayIconEntry],
    config: &TrayLayoutConfig,
) -> PartitionInternal {
    let norm_cfg = config.clone().normalized();
    let norm_pinned_keys: Vec<TrayStableKey> = norm_cfg
        .pinned_keys
        .iter()
        .map(|k| TrayStableKey::normalize_raw(k))
        .collect();
    let norm_collapsible_keys: Vec<TrayStableKey> = norm_cfg
        .collapsible_keys
        .iter()
        .map(|k| TrayStableKey::normalize_raw(k))
        .collect();

    let live_keys: Vec<TrayStableKey> = live_entries
        .iter()
        .map(TrayStableKey::from_entry)
        .collect();
    let live_exes: Vec<String> = live_entries
        .iter()
        .map(|e| normalized_exe_key_from_str(&e.exe_name))
        .collect();
    let mut live_count_by_exe: HashMap<&str, usize> = HashMap::new();
    for exe in &live_exes {
        if !exe.is_empty() {
            *live_count_by_exe.entry(exe.as_str()).or_insert(0) += 1;
        }
    }

    let mut assignments: Vec<Option<(TrayZone, usize)>> = vec![None; live_entries.len()];
    let mut matched_pinned_slots: HashSet<usize> = HashSet::new();
    let mut matched_collapsible_slots: HashSet<usize> = HashSet::new();

    // Phase 1: Exact `TrayStableKey` match (`guid:<...>` or `lowercase(exe_path)#uID`) across
    // both zones before any dynamic-uID fallback runs.
    for (idx, key) in live_keys.iter().enumerate() {
        if let Some(slot) = norm_pinned_keys
            .iter()
            .enumerate()
            .find(|(s, k)| !matched_pinned_slots.contains(s) && *k == key)
            .map(|(s, _)| s)
        {
            matched_pinned_slots.insert(slot);
            assignments[idx] = Some((TrayZone::Pinned, slot));
        } else if let Some(slot) = norm_collapsible_keys
            .iter()
            .enumerate()
            .find(|(s, k)| !matched_collapsible_slots.contains(s) && *k == key)
            .map(|(s, _)| s)
        {
            matched_collapsible_slots.insert(slot);
            assignments[idx] = Some((TrayZone::Collapsible, slot));
        }
    }

    // Phase 2: Dynamic `uID` fallback for single-tray-icon processes (`live_count_by_exe == 1`).
    for idx in 0..live_entries.len() {
        if assignments[idx].is_some() {
            continue;
        }
        let exe = live_exes[idx].as_str();
        if exe.is_empty() || live_count_by_exe.get(exe).copied().unwrap_or(0) != 1 {
            continue;
        }
        if let Some(slot) = norm_pinned_keys
            .iter()
            .enumerate()
            .find(|(s, k)| {
                !matched_pinned_slots.contains(s) && k.exe_fallback_key() == Some(exe)
            })
            .map(|(s, _)| s)
        {
            matched_pinned_slots.insert(slot);
            assignments[idx] = Some((TrayZone::Pinned, slot));
        } else if let Some(slot) = norm_collapsible_keys
            .iter()
            .enumerate()
            .find(|(s, k)| {
                !matched_collapsible_slots.contains(s) && k.exe_fallback_key() == Some(exe)
            })
            .map(|(s, _)| s)
        {
            matched_collapsible_slots.insert(slot);
            assignments[idx] = Some((TrayZone::Collapsible, slot));
        }
    }

    // Phase 3: Materialize ordered zones, appending newly discovered icons according to their
    // initial default `is_promoted` (Container 1 `SysPager` or registry `IsPromoted == 1` ->
    // Pinned; Container 3 `OverflowWindow` -> Collapsible).
    let mut persisted_pinned: Vec<(usize, TrayIconEntry)> = Vec::new();
    let mut persisted_collapsible: Vec<(usize, TrayIconEntry)> = Vec::new();
    let mut new_pinned: Vec<TrayIconEntry> = Vec::new();
    let mut new_collapsible: Vec<TrayIconEntry> = Vec::new();

    for (idx, entry) in live_entries.iter().enumerate() {
        let mut cloned = entry.clone();
        match assignments[idx] {
            Some((TrayZone::Pinned, slot)) => {
                cloned.is_promoted = true;
                persisted_pinned.push((slot, cloned));
            }
            Some((TrayZone::Collapsible, slot)) => {
                cloned.is_promoted = false;
                persisted_collapsible.push((slot, cloned));
            }
            None => {
                if cloned.is_promoted {
                    new_pinned.push(cloned);
                } else {
                    new_collapsible.push(cloned);
                }
            }
        }
    }

    persisted_pinned.sort_by_key(|(slot, _)| *slot);
    persisted_collapsible.sort_by_key(|(slot, _)| *slot);

    let mut pinned: Vec<TrayIconEntry> = persisted_pinned.into_iter().map(|(_, e)| e).collect();
    pinned.extend(new_pinned);
    let mut collapsible: Vec<TrayIconEntry> =
        persisted_collapsible.into_iter().map(|(_, e)| e).collect();
    collapsible.extend(new_collapsible);

    PartitionInternal {
        collapsible,
        pinned,
        matched_pinned_slots,
        matched_collapsible_slots,
        norm_pinned_keys,
        norm_collapsible_keys,
    }
}

/// Pure layout merger: groups and orders `live_entries` into `(collapsible, pinned)` using
/// `config` (`pinned_keys`, `collapsible_keys`, `is_expanded`), with GUID priority,
/// `lowercase(exe_path)#uID`, single-process dynamic `uID` fallback, and initial `is_promoted`
/// placement for newly discovered icons.
pub fn partition_tray_icons(
    live_entries: &[TrayIconEntry],
    config: &TrayLayoutConfig,
) -> TrayLayoutPartition {
    let internal = partition_tray_icons_internal(live_entries, config);
    TrayLayoutPartition {
        collapsible: internal.collapsible,
        pinned: internal.pinned,
        is_expanded: config.is_expanded,
    }
}

/// Pure Windows-authoritative layout reconciler:
/// - Places every live icon with `entry.is_promoted == true` into `Pinned` and every live icon
///   with `entry.is_promoted == false` into `Collapsible`, preserving Windows' live order
///   (`UIOrderList`) within each zone so Windows taskbar external/overflow state always mirrors
///   1:1 onto the MenuBar even if `tray_layout.json` held stale zones;
/// - Preserves all currently offline persisted keys in `config`;
/// - Returns `(partition, Some(next_config))` when `config` changed, or `(partition, None)` if
///   already in sync.
pub fn sync_tray_layout_with_windows(
    config: &TrayLayoutConfig,
    live_entries: &[TrayIconEntry],
) -> (TrayLayoutPartition, Option<TrayLayoutConfig>) {
    let internal = partition_tray_icons_internal(live_entries, config);
    let mut live_collapsible = Vec::new();
    let mut live_pinned = Vec::new();
    for entry in live_entries {
        if entry.is_promoted {
            live_pinned.push(entry.clone());
        } else {
            live_collapsible.push(entry.clone());
        }
    }
    let next_config =
        rebuild_config_preserving_offline(config, &internal, &live_collapsible, &live_pinned);
    let normalized_prev = config.clone().normalized();
    let changed = next_config != normalized_prev;
    let partition = TrayLayoutPartition {
        collapsible: live_collapsible,
        pinned: live_pinned,
        is_expanded: config.is_expanded,
    };
    (partition, changed.then_some(next_config))
}

fn rebuild_config_preserving_offline(
    base_config: &TrayLayoutConfig,
    internal: &PartitionInternal,
    live_collapsible: &[TrayIconEntry],
    live_pinned: &[TrayIconEntry],
) -> TrayLayoutConfig {
    let mut pinned_keys = Vec::with_capacity(live_pinned.len() + internal.norm_pinned_keys.len());
    let mut collapsible_keys =
        Vec::with_capacity(live_collapsible.len() + internal.norm_collapsible_keys.len());
    let mut live_seen = HashSet::new();

    for entry in live_pinned {
        let k = entry.stable_key().into_string();
        if !k.is_empty() && live_seen.insert(k.clone()) {
            pinned_keys.push(k);
        }
    }
    for entry in live_collapsible {
        let k = entry.stable_key().into_string();
        if !k.is_empty() && live_seen.insert(k.clone()) {
            collapsible_keys.push(k);
        }
    }

    // Preserve currently offline (unmatched) persisted keys in their respective zones.
    for (slot, k) in internal.norm_pinned_keys.iter().enumerate() {
        if !internal.matched_pinned_slots.contains(&slot)
            && !k.as_str().is_empty()
            && live_seen.insert(k.as_str().to_string())
        {
            pinned_keys.push(k.as_str().to_string());
        }
    }
    for (slot, k) in internal.norm_collapsible_keys.iter().enumerate() {
        if !internal.matched_collapsible_slots.contains(&slot)
            && !k.as_str().is_empty()
            && live_seen.insert(k.as_str().to_string())
        {
            collapsible_keys.push(k.as_str().to_string());
        }
    }

    TrayLayoutConfig {
        schema_version: base_config.schema_version.max(TRAY_LAYOUT_SCHEMA_VERSION),
        pinned_keys,
        collapsible_keys,
        is_expanded: base_config.is_expanded,
    }
    .normalized()
}

/// Pure drag-drop commit helper: moves `dragged_id_or_key` (matching either `entry.id` or
/// `entry.stable_key()`) into `(target_zone, target_index)` (`target_index` is the final slot
/// index in `target_zone` after removal, clamped to `0..=dest_len`), preserving all offline
/// persisted keys and reporting whether the icon crossed the `│` divider.
pub fn apply_tray_drag_reorder(
    config: &TrayLayoutConfig,
    live_entries: &[TrayIconEntry],
    dragged_id_or_key: &str,
    target_zone: TrayZone,
    target_index: usize,
) -> Option<TrayDragCommitResult> {
    let mut internal = partition_tray_icons_internal(live_entries, config);
    let needle_norm = TrayStableKey::normalize_raw(dragged_id_or_key);

    let matches_target = |e: &TrayIconEntry| -> bool {
        e.id == dragged_id_or_key || e.stable_key() == needle_norm
    };

    let (from_zone, from_index, mut moved_entry) = if let Some(pos) =
        internal.pinned.iter().position(matches_target)
    {
        (TrayZone::Pinned, pos, internal.pinned.remove(pos))
    } else {
        let pos = internal.collapsible.iter().position(matches_target)?;
        (TrayZone::Collapsible, pos, internal.collapsible.remove(pos))
    };

    let moved_key = moved_entry.stable_key();
    let dest = match target_zone {
        TrayZone::Pinned => {
            moved_entry.is_promoted = true;
            &mut internal.pinned
        }
        TrayZone::Collapsible => {
            moved_entry.is_promoted = false;
            &mut internal.collapsible
        }
    };
    let insert_idx = target_index.min(dest.len());
    dest.insert(insert_idx, moved_entry);

    let crossed_divider = from_zone != target_zone;
    let changed = crossed_divider || from_index != insert_idx;
    let next_config = rebuild_config_preserving_offline(
        config,
        &internal,
        &internal.collapsible,
        &internal.pinned,
    );

    Some(TrayDragCommitResult {
        config: next_config,
        moved_key,
        from_zone,
        to_zone: target_zone,
        crossed_divider,
        changed,
    })
}

/// Pure helper rebuilding [`TrayLayoutConfig`] from UI-computed ordered ID lists for both zones
/// (`collapsible_ids`, `pinned_ids`), while preserving offline persisted keys.
pub fn apply_tray_zone_lists(
    config: &TrayLayoutConfig,
    live_entries: &[TrayIconEntry],
    collapsible_ids: &[String],
    pinned_ids: &[String],
) -> TrayLayoutConfig {
    let internal = partition_tray_icons_internal(live_entries, config);
    let mut by_id: HashMap<&str, &TrayIconEntry> = HashMap::with_capacity(live_entries.len());
    let mut by_key: HashMap<TrayStableKey, &TrayIconEntry> =
        HashMap::with_capacity(live_entries.len());
    for entry in live_entries {
        by_id.insert(entry.id.as_str(), entry);
        by_key.insert(entry.stable_key(), entry);
    }

    let mut used_ids: HashSet<&str> = HashSet::new();
    let mut new_pinned = Vec::with_capacity(pinned_ids.len());
    for tok in pinned_ids {
        let found = by_id
            .get(tok.as_str())
            .copied()
            .or_else(|| by_key.get(&TrayStableKey::normalize_raw(tok)).copied());
        if let Some(entry) = found
            && used_ids.insert(entry.id.as_str())
        {
            let mut cloned = entry.clone();
            cloned.is_promoted = true;
            new_pinned.push(cloned);
        }
    }

    let mut new_collapsible = Vec::with_capacity(collapsible_ids.len());
    for tok in collapsible_ids {
        let found = by_id
            .get(tok.as_str())
            .copied()
            .or_else(|| by_key.get(&TrayStableKey::normalize_raw(tok)).copied());
        if let Some(entry) = found
            && used_ids.insert(entry.id.as_str())
        {
            let mut cloned = entry.clone();
            cloned.is_promoted = false;
            new_collapsible.push(cloned);
        }
    }

    // Any live entry omitted from both caller slices keeps its partitioned zone.
    for entry in &internal.pinned {
        if used_ids.insert(entry.id.as_str()) {
            new_pinned.push(entry.clone());
        }
    }
    for entry in &internal.collapsible {
        if used_ids.insert(entry.id.as_str()) {
            new_collapsible.push(entry.clone());
        }
    }

    rebuild_config_preserving_offline(config, &internal, &new_collapsible, &new_pinned)
}

/// Returns the default `%APPDATA%\rune-mac-shell\tray_layout.json` storage path.
pub fn default_tray_layout_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("rune-mac-shell")
            .join("tray_layout.json"),
    )
}

/// Serializes [`TrayLayoutConfig`] into formatted UTF-8 JSON.
pub fn encode_tray_layout_json(config: &TrayLayoutConfig) -> String {
    let norm = config.clone().normalized();
    let mut out = format!(
        "{{\n  \"schema_version\": {},\n  \"is_expanded\": {},\n  \"pinned_keys\": [",
        norm.schema_version.max(TRAY_LAYOUT_SCHEMA_VERSION),
        if norm.is_expanded { "true" } else { "false" }
    );
    if !norm.pinned_keys.is_empty() {
        out.push('\n');
        for (idx, key) in norm.pinned_keys.iter().enumerate() {
            out.push_str("    ");
            json_escape_str(key, &mut out);
            if idx + 1 < norm.pinned_keys.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("],\n  \"collapsible_keys\": [");
    if !norm.collapsible_keys.is_empty() {
        out.push('\n');
        for (idx, key) in norm.collapsible_keys.iter().enumerate() {
            out.push_str("    ");
            json_escape_str(key, &mut out);
            if idx + 1 < norm.collapsible_keys.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("]\n}\n");
    out
}

struct TrayJsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> TrayJsonCursor<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(ShellWin32Error::InvalidState(format!(
                "tray_layout JSON syntax error at byte {}: expected '{}', got {:?}",
                self.pos, expected as char, other
            ))),
        }
    }

    fn parse_hex4(&mut self) -> Result<u16> {
        if self.pos + 4 > self.bytes.len() {
            return Err(ShellWin32Error::InvalidState(
                "unexpected EOF in JSON \\uXXXX escape".into(),
            ));
        }
        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| ShellWin32Error::InvalidState("invalid UTF-8 in \\uXXXX escape".into()))?;
        let val = u16::from_str_radix(hex, 16)
            .map_err(|_| ShellWin32Error::InvalidState(format!("invalid hex escape '\\u{hex}'")))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_string(&mut self) -> Result<String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                if self.pos >= self.bytes.len() {
                    return Err(ShellWin32Error::InvalidState(
                        "unexpected EOF in JSON string escape".into(),
                    ));
                }
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.pos + 2 <= self.bytes.len()
                                && self.bytes[self.pos] == b'\\'
                                && self.bytes[self.pos + 1] == b'u'
                            {
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let combined = 0x10000
                                        + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    if let Some(ch) = char::from_u32(combined) {
                                        out.push(ch);
                                        continue;
                                    }
                                }
                            }
                            return Err(ShellWin32Error::InvalidState(
                                "invalid UTF-16 surrogate pair in tray_layout JSON".into(),
                            ));
                        }
                        if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(ShellWin32Error::InvalidState(format!(
                            "unsupported JSON escape '\\{}'",
                            other as char
                        )));
                    }
                }
            } else {
                let start = self.pos - 1;
                let rest = std::str::from_utf8(&self.bytes[start..]).map_err(|_| {
                    ShellWin32Error::InvalidState("invalid UTF-8 in tray_layout JSON string".into())
                })?;
                let ch = rest.chars().next().ok_or_else(|| {
                    ShellWin32Error::InvalidState("unexpected EOF in tray_layout JSON string".into())
                })?;
                out.push(ch);
                self.pos = start + ch.len_utf8();
            }
        }
        Err(ShellWin32Error::InvalidState(
            "unterminated string in tray_layout JSON".into(),
        ))
    }

    fn parse_bool(&mut self) -> Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(ShellWin32Error::InvalidState(format!(
                "expected JSON boolean at byte {}",
                self.pos
            )))
        }
    }

    fn parse_u32(&mut self) -> Result<u32> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == start {
            return Err(ShellWin32Error::InvalidState(format!(
                "expected unsigned integer at byte {}",
                self.pos
            )));
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| ShellWin32Error::InvalidState("invalid UTF-8 integer".into()))?;
        s.parse::<u32>()
            .map_err(|e| ShellWin32Error::InvalidState(format!("invalid u32 '{s}': {e}")))
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.parse_string()?);
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                other => {
                    return Err(ShellWin32Error::InvalidState(format!(
                        "expected ',' or ']' in string array at byte {}, got {:?}",
                        self.pos, other
                    )));
                }
            }
        }
    }

    fn skip_value(&mut self, depth: usize) -> Result<()> {
        if depth > 32 {
            return Err(ShellWin32Error::InvalidState(
                "JSON nesting depth exceeded".into(),
            ));
        }
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => {
                self.pos += 1;
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    let _ = self.parse_string()?;
                    self.expect_byte(b':')?;
                    self.skip_value(depth + 1)?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        other => {
                            return Err(ShellWin32Error::InvalidState(format!(
                                "invalid object separator at byte {}: {:?}",
                                self.pos, other
                            )));
                        }
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        other => {
                            return Err(ShellWin32Error::InvalidState(format!(
                                "invalid array separator at byte {}: {:?}",
                                self.pos, other
                            )));
                        }
                    }
                }
            }
            Some(b't') if self.bytes[self.pos..].starts_with(b"true") => {
                self.pos += 4;
                Ok(())
            }
            Some(b'f') if self.bytes[self.pos..].starts_with(b"false") => {
                self.pos += 5;
                Ok(())
            }
            Some(b'n') if self.bytes[self.pos..].starts_with(b"null") => {
                self.pos += 4;
                Ok(())
            }
            Some(b'-' | b'0'..=b'9') => {
                if self.bytes[self.pos] == b'-' {
                    self.pos += 1;
                }
                let digit_start = self.pos;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
                if self.pos == digit_start {
                    return Err(ShellWin32Error::InvalidState("invalid JSON number".into()));
                }
                if self.bytes.get(self.pos) == Some(&b'.') {
                    self.pos += 1;
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                }
                if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
                    self.pos += 1;
                    if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                        self.pos += 1;
                    }
                }
                Ok(())
            }
            other => Err(ShellWin32Error::InvalidState(format!(
                "unexpected JSON token at byte {}: {:?}",
                self.pos, other
            ))),
        }
    }
}

/// Parses [`TrayLayoutConfig`] from UTF-8 JSON produced by [`encode_tray_layout_json`].
pub fn decode_tray_layout_json(input: &str) -> Result<TrayLayoutConfig> {
    let mut cur = TrayJsonCursor::new(input);
    cur.expect_byte(b'{')?;
    let mut out = TrayLayoutConfig::default();
    if cur.peek() == Some(b'}') {
        cur.pos += 1;
        if cur.peek().is_some() {
            return Err(ShellWin32Error::InvalidState(
                "unexpected trailing tokens after tray_layout JSON object".into(),
            ));
        }
        return Ok(out.normalized());
    }

    loop {
        let key = cur.parse_string()?;
        cur.expect_byte(b':')?;
        match key.as_str() {
            "schema_version" => out.schema_version = cur.parse_u32()?,
            "is_expanded" => out.is_expanded = cur.parse_bool()?,
            "pinned_keys" => out.pinned_keys = cur.parse_string_array()?,
            "collapsible_keys" => out.collapsible_keys = cur.parse_string_array()?,
            _ => cur.skip_value(0)?,
        }
        match cur.peek() {
            Some(b',') => cur.pos += 1,
            Some(b'}') => {
                cur.pos += 1;
                break;
            }
            other => {
                return Err(ShellWin32Error::InvalidState(format!(
                    "expected ',' or '}}' in tray_layout JSON at byte {}, got {:?}",
                    cur.pos, other
                )));
            }
        }
    }

    if cur.peek().is_some() {
        return Err(ShellWin32Error::InvalidState(
            "unexpected trailing tokens after tray_layout JSON object".into(),
        ));
    }
    Ok(out.normalized())
}

/// Safely loads [`TrayLayoutConfig`] from `path`, gracefully falling back to
/// [`TrayLayoutConfig::default`] when the file is missing, unreadable, or malformed.
pub fn load_tray_layout_from_path(path: &Path) -> TrayLayoutConfig {
    if !path.exists() {
        return TrayLayoutConfig::default();
    }
    match std::fs::read_to_string(path) {
        Ok(text) => match decode_tray_layout_json(&text) {
            Ok(cfg) => cfg,
            Err(err) => {
                crate::logger::log_warn(format!(
                    "tray_layout.json at '{}' is corrupted ({err}); falling back to defaults",
                    path.display()
                ));
                TrayLayoutConfig::default()
            }
        },
        Err(err) => {
            crate::logger::log_warn(format!(
                "failed to read tray_layout.json at '{}' ({err}); falling back to defaults",
                path.display()
            ));
            TrayLayoutConfig::default()
        }
    }
}

/// Safely loads [`TrayLayoutConfig`] from `%APPDATA%\rune-mac-shell\tray_layout.json`.
pub fn load_tray_layout() -> TrayLayoutConfig {
    match default_tray_layout_path() {
        Some(path) => load_tray_layout_from_path(&path),
        None => TrayLayoutConfig::default(),
    }
}

static TRAY_LAYOUT_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Atomically writes `config` to `path` via a sibling temporary file +
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
pub fn save_tray_layout_atomic(path: &Path, config: &TrayLayoutConfig) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            ShellWin32Error::InvalidState(format!(
                "create tray_layout dir {}: {e}",
                parent.display()
            ))
        })?;
    }

    let json = encode_tray_layout_json(config);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tray_layout.json");
    let seq = TRAY_LAYOUT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!("{file_name}.tmp.{}.{seq}", std::process::id());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };

    if let Err(e) = std::fs::write(&tmp_path, json) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::InvalidState(format!(
            "write temp {}: {e}",
            tmp_path.display()
        )));
    }

    let wide_src = HSTRING::from(tmp_path.as_os_str());
    let wide_dst = HSTRING::from(path.as_os_str());
    if let Err(e) = unsafe {
        MoveFileExW(
            &wide_src,
            &wide_dst,
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ShellWin32Error::win32("MoveFileExW(save_tray_layout_atomic)", e));
    }

    Ok(())
}

struct TrayLayoutAsyncWriter {
    state: Mutex<TrayLayoutWriteQueue>,
    cv: Condvar,
}

#[derive(Default)]
struct TrayLayoutWriteQueue {
    pending: Vec<(PathBuf, TrayLayoutConfig)>,
    in_flight: bool,
}

fn tray_layout_async_writer() -> &'static Arc<TrayLayoutAsyncWriter> {
    static WRITER: OnceLock<Arc<TrayLayoutAsyncWriter>> = OnceLock::new();
    WRITER.get_or_init(|| {
        Arc::new(TrayLayoutAsyncWriter {
            state: Mutex::new(TrayLayoutWriteQueue::default()),
            cv: Condvar::new(),
        })
    })
}

fn drain_tray_layout_writes(writer: Arc<TrayLayoutAsyncWriter>) {
    loop {
        let next = {
            let mut guard = writer.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.pending.is_empty() {
                guard.in_flight = false;
                writer.cv.notify_all();
                break;
            }
            guard.pending.remove(0)
        };
        let (path, config) = next;
        if let Err(err) = save_tray_layout_atomic(&path, &config) {
            crate::logger::log_warn(format!(
                "async tray_layout.json save failed for '{}': {err}",
                path.display()
            ));
        }
    }
}

/// Enqueues an atomic write of `config` to `path` on a serialized Windows threadpool worker
/// (strict FIFO order, latest-wins coalesced per path, never blocking the UI thread).
pub fn save_tray_layout_to_path_async(path: PathBuf, config: TrayLayoutConfig) {
    let writer = tray_layout_async_writer();
    let should_submit = {
        let mut guard = writer.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = guard.pending.iter_mut().find(|(p, _)| p == &path) {
            existing.1 = config;
        } else {
            guard.pending.push((path, config));
        }
        if !guard.in_flight {
            guard.in_flight = true;
            true
        } else {
            false
        }
    };
    if should_submit {
        let worker_ref = Arc::clone(writer);
        windows_threading::submit(move || drain_tray_layout_writes(worker_ref));
    }
}

/// Enqueues an atomic write of `config` to `%APPDATA%\rune-mac-shell\tray_layout.json` on the
/// background I/O thread.
pub fn save_tray_layout_async(config: TrayLayoutConfig) {
    if let Some(path) = default_tray_layout_path() {
        save_tray_layout_to_path_async(path, config);
    } else {
        crate::logger::log_warn("APPDATA unavailable; skipping tray_layout.json save");
    }
}

/// Waits up to `timeout` for all queued asynchronous [`save_tray_layout_async`] writes to finish.
pub fn flush_pending_tray_layout_writes(timeout: Duration) -> bool {
    let writer = tray_layout_async_writer();
    let deadline = Instant::now() + timeout;
    let mut guard = writer.state.lock().unwrap_or_else(|e| e.into_inner());
    while !guard.pending.is_empty() || guard.in_flight {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let (next_guard, _) = writer
            .cv
            .wait_timeout(guard, deadline.saturating_duration_since(now))
            .unwrap_or_else(|e| e.into_inner());
        guard = next_guard;
    }
    true
}

/// Stateful helper owning `%APPDATA%\rune-mac-shell\tray_layout.json` with atomic async saves.
#[derive(Debug, Clone)]
pub struct TrayLayoutStore {
    path: PathBuf,
    config: TrayLayoutConfig,
}

impl TrayLayoutStore {
    /// Loads `%APPDATA%\rune-mac-shell\tray_layout.json` (falling back safely to default state).
    pub fn load_default() -> Self {
        let path = default_tray_layout_path()
            .unwrap_or_else(|| PathBuf::from("rune-mac-shell-tray-layout.json"));
        Self::load_at(path)
    }

    /// Loads [`TrayLayoutConfig`] from a custom `path` (falling back safely on missing/corrupt).
    pub fn load_at(path: PathBuf) -> Self {
        let config = load_tray_layout_from_path(&path);
        Self { path, config }
    }

    /// Returns the backing JSON file path.
    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the current in-memory [`TrayLayoutConfig`].
    #[inline]
    pub fn config(&self) -> &TrayLayoutConfig {
        &self.config
    }

    /// Partitions `live_entries` according to the current persisted layout.
    pub fn partition(&self, live_entries: &[TrayIconEntry]) -> TrayLayoutPartition {
        partition_tray_icons(live_entries, &self.config)
    }

    /// Reconciles persisted zones and order against Windows' live `live_entries` (`is_promoted`
    /// and `UIOrderList` ordering), updates in-memory state, and atomically persists
    /// `tray_layout.json` when `persist == true` and the layout changed.
    pub fn sync_with_windows_and_partition(
        &mut self,
        live_entries: &[TrayIconEntry],
        persist: bool,
    ) -> TrayLayoutPartition {
        let (partition, next_config) = sync_tray_layout_with_windows(&self.config, live_entries);
        if let Some(cfg) = next_config {
            self.config = cfg;
            if persist {
                self.save_async();
            }
        }
        partition
    }

    /// Updates `is_expanded` and enqueues an atomic async save when the value changed.
    pub fn set_expanded(&mut self, expanded: bool) -> bool {
        if self.config.is_expanded == expanded {
            return false;
        }
        self.config.is_expanded = expanded;
        self.save_async();
        true
    }

    /// Replaces the in-memory layout config (normalizing keys) and enqueues an atomic async save.
    pub fn set_config(&mut self, config: TrayLayoutConfig) {
        self.config = config.normalized();
        self.save_async();
    }

    /// Applies a drag reorder / cross-divider zone switch, updates in-memory state, and enqueues
    /// an atomic async save when the layout changed.
    pub fn apply_drag_reorder(
        &mut self,
        live_entries: &[TrayIconEntry],
        dragged_id_or_key: &str,
        target_zone: TrayZone,
        target_index: usize,
    ) -> Option<TrayDragCommitResult> {
        let commit = apply_tray_drag_reorder(
            &self.config,
            live_entries,
            dragged_id_or_key,
            target_zone,
            target_index,
        )?;
        if commit.changed {
            self.config = commit.config.clone();
            self.save_async();
        }
        Some(commit)
    }

    /// Updates both zone orders from UI-computed ID lists (preserving offline persisted keys) and
    /// enqueues an atomic async save when the persisted config changed.
    pub fn apply_zone_lists(
        &mut self,
        live_entries: &[TrayIconEntry],
        collapsible_ids: &[String],
        pinned_ids: &[String],
    ) -> bool {
        let next = apply_tray_zone_lists(&self.config, live_entries, collapsible_ids, pinned_ids);
        if next == self.config {
            return false;
        }
        self.config = next;
        self.save_async();
        true
    }

    /// Synchronously writes the current config atomically to disk.
    pub fn save_sync(&self) -> Result<()> {
        save_tray_layout_atomic(&self.path, &self.config)
    }

    /// Asynchronously writes the current config atomically on the background I/O worker.
    pub fn save_async(&self) {
        save_tray_layout_to_path_async(self.path.clone(), self.config.clone());
    }
}

