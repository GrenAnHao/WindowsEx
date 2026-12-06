use std::collections::{HashMap, HashSet};

use super::super::types::{TRAY_LAYOUT_SCHEMA_VERSION, TrayIconEntry, normalized_exe_key_from_str};
use super::keys::{
    TrayDragCommitResult, TrayLayoutConfig, TrayLayoutPartition, TrayStableKey, TrayZone,
};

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
