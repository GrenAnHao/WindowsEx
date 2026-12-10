use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Instant;

use crate::explorer_guard::find_explorer_primary_tray_hwnd;
use crate::icons::{IconRgba, extract_tray_stage_c_fallback_icon};
use crate::window_tracker::{SystemLocale, detect_system_locale, normalize_path_key};

use super::super::core::{
    compute_tray_frame_hash, downscale_icon_rgba, icon_opaque_ratio,
    query_default_tray_icon_size_px,
};
use super::super::types::{
    BLANK_FRAME_HASH, DEFAULT_TRAY_CALLBACK_MSG, ExplorerAllowlistedTrayGuid, PNG_MAGIC,
    TrayIconEntry, classify_explorer_allowlisted_guid, decode_png_bytes_wic,
    default_tooltip_for_explorer_guid_locale, explorer_tray_is_rendering,
    find_bluetooth_notification_area_hwnd, fnv1a_hash_bytes,
    is_bluetooth_notification_area_enabled,
};
use super::super::uia::{
    ExplorerUiaTrayHint, match_explorer_uia_hint_status, query_explorer_live_uia_tray_hints,
};
use super::dedupe::{
    NisDedupeContext, NisItemMeta, classify_nis_rows, should_include_unmatched_nis_item,
};
use super::processes::{RunningProcessMap, snapshot_running_processes};
use super::rect_probe::{
    ExplorerRectProbeResult, ResolvedTrayOwner, deduplicate_shared_chevron_rect_coords,
    probe_notify_icon_guid_rect_status, resolve_owner_from_candidates_with_guid_proof,
    select_dedicated_tray_fallback_owner,
};
use super::registry::{
    RawNotifyIconRegEntry, build_nis_identity_order_and_promoted_maps, is_excluded_tray_exe,
    is_windows_show_all_tray_icons_enabled, nis_candidate_dedup_key,
    read_all_notify_icon_reg_entries, resolve_effective_nis_promoted, sanitize_tray_tooltip,
};
use super::windows::{
    CandidateWindow, collect_process_windows, is_background_non_tray_helper_exe,
    is_dedicated_tray_exe,
};

pub(in crate::tray) struct NisScanOutput {
    pub(in crate::tray) items: Vec<NisItemMeta>,
    pub(in crate::tray) ui_order_by_identity: HashMap<String, usize>,
    pub(in crate::tray) promoted_by_identity: HashMap<String, bool>,
    pub(in crate::tray) known_exe_names: HashSet<String>,
    pub(in crate::tray) live_exe_names: HashSet<String>,
    pub(in crate::tray) live_pids: HashSet<u32>,
    pub(in crate::tray) live_guids: HashSet<String>,
    pub(in crate::tray) active_path_keys: HashSet<String>,
    pub(in crate::tray) explorer_reachable: bool,
    /// `true` when Explorer's own XAML tray was rendering for the whole scan, i.e. its
    /// `Shell_NotifyIconGetRect` / UIA answers are real. While our shell keeps `Shell_TrayWnd`
    /// hidden every probe answers "not registered" and no verdict may be drawn from them.
    pub(in crate::tray) probes_honest: bool,
    pub(in crate::tray) uia_hints: Vec<ExplorerUiaTrayHint>,
    pub(in crate::tray) show_all_tray_icons: bool,
    /// Non-Explorer owning process PIDs keyed by `TrayIconEntry::id` for kernel
    /// `ProcessExitMonitor` registration (even for unbound `hwnd == 0` NIS rows).
    pub(in crate::tray) pids_by_id: HashMap<String, Vec<u32>>,
}

struct LiveNisCandidate {
    raw: RawNotifyIconRegEntry,
    file_name_lower: String,
    explorer_allowlisted: Option<ExplorerAllowlistedTrayGuid>,
    pids: Vec<u32>,
}

struct ScoredCandidate {
    score: (bool, bool, bool, bool, bool, bool, bool, bool, u64),
    rect_probe: ExplorerRectProbeResult,
    uia_verified: bool,
    uia_primary: bool,
    helper_verified: bool,
    dedicated_tray_verified: bool,
    has_icon_snapshot: bool,
    explorer_allowlisted_guid: Option<ExplorerAllowlistedTrayGuid>,
    bluetooth_live_verified: bool,
    process_live_verified: bool,
    raw: RawNotifyIconRegEntry,
    owner: Option<ResolvedTrayOwner>,
    dedup_key: String,
    pids: Vec<u32>,
}

struct NisBuiltRow {
    is_promoted: bool,
    explicit_reg_promoted: Option<bool>,
    ui_order: Option<usize>,
    rect_verified: bool,
    uia_verified: bool,
    helper_verified: bool,
    dedicated_tray_verified: bool,
    has_icon_snapshot: bool,
    explorer_allowlisted_guid: Option<ExplorerAllowlistedTrayGuid>,
    bluetooth_live_verified: bool,
    process_live_verified: bool,
    sort_label: String,
    pids: Vec<u32>,
    entry: TrayIconEntry,
}

fn query_uia_hints_when_unborrowed(explorer_reachable: bool) -> Vec<ExplorerUiaTrayHint> {
    if explorer_reachable && !crate::explorer_guard::is_native_tray_borrowed() {
        query_explorer_live_uia_tray_hints()
    } else {
        Vec::new()
    }
}

fn compute_filename_liveness(
    proc_map: &RunningProcessMap,
    known: &HashSet<String>,
) -> (HashSet<String>, HashSet<u32>) {
    let mut live_exes = HashSet::new();
    let mut live_pids_by_name = HashSet::new();
    for exe in known {
        if let Some(pids) = proc_map.by_file_name.get(exe) {
            live_exes.insert(exe.clone());
            for &p in pids {
                live_pids_by_name.insert(p);
            }
        }
    }
    (live_exes, live_pids_by_name)
}

fn collect_live_nis_candidates(
    raw_entries: Vec<RawNotifyIconRegEntry>,
    proc_map: &RunningProcessMap,
) -> (Vec<LiveNisCandidate>, HashSet<u32>, HashSet<String>) {
    // Match each registry record to live running PIDs first. Only admit non-running entries into
    // `known_exe_names` when they are not excluded background system helpers, and defer admitting
    // running entries into `known_exe_names` until after `is_excluded_tray_exe` succeeds.
    let mut live_candidates = Vec::new();
    let mut all_pids = HashSet::new();
    let mut known_exe_names = HashSet::new();

    for entry in raw_entries {
        let file_name_lower = entry
            .resolved_exe
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if file_name_lower.is_empty() || crate::tray::is_self_shell_exe(&file_name_lower) {
            continue;
        }
        let explorer_allowlisted = if file_name_lower == "explorer.exe" {
            let Some(kind) = classify_explorer_allowlisted_guid(entry.icon_guid.as_deref()) else {
                continue;
            };
            Some(kind)
        } else {
            None
        };
        let pids = proc_map.find_pids(&entry.resolved_exe);
        if pids.is_empty() {
            if explorer_allowlisted.is_none()
                && !is_excluded_tray_exe(
                    &file_name_lower,
                    entry.icon_guid.as_deref(),
                    entry.reg_is_promoted(),
                    false,
                )
            {
                known_exe_names.insert(file_name_lower);
            }
            continue;
        }
        // Skip adding `explorer.exe` PIDs to generic `collect_process_windows` scans: allowlisted
        // Explorer GUIDs use targeted O(1) class lookup (`BluetoothNotificationAreaIconWindowClass`)
        // and GUID rect/UIA probes so we never iterate hundreds of Explorer shell/folder HWNDs.
        if explorer_allowlisted.is_none() {
            for &p in &pids {
                all_pids.insert(p);
            }
        }
        live_candidates.push(LiveNisCandidate {
            raw: entry,
            file_name_lower,
            explorer_allowlisted,
            pids,
        });
    }

    (live_candidates, all_pids, known_exe_names)
}

fn resolve_nis_candidate_owner(
    explorer_allowlisted: Option<ExplorerAllowlistedTrayGuid>,
    file_name_lower: &str,
    pids: &[u32],
    raw: &RawNotifyIconRegEntry,
    guid_rect_probe: ExplorerRectProbeResult,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
) -> (Option<ResolvedTrayOwner>, bool, bool, bool) {
    if let Some(kind) = explorer_allowlisted {
        return match kind {
            ExplorerAllowlistedTrayGuid::Bluetooth => {
                let bt_hwnd = find_bluetooth_notification_area_hwnd(pids);
                let bt_live = is_bluetooth_notification_area_enabled() && bt_hwnd.is_some();
                let bt_owner = bt_hwnd.map(|h| ResolvedTrayOwner {
                    hwnd: h.0 as isize,
                    uid: raw.uid.unwrap_or(0),
                    callback_message: DEFAULT_TRAY_CALLBACK_MSG,
                    version: 0,
                    rect_probe: guid_rect_probe,
                    authoritative_class: false,
                    priority: 96,
                });
                (bt_owner, false, false, bt_live)
            }
            ExplorerAllowlistedTrayGuid::SafelyRemoveHardware => (None, false, false, false),
        };
    }

    let dedicated_tray = is_dedicated_tray_exe(file_name_lower);
    let resolved_owner =
        resolve_owner_from_candidates_with_guid_proof(pids, raw.uid, guid_rect_probe, win_map)
            .or_else(|| {
                dedicated_tray
                    .then(|| {
                        select_dedicated_tray_fallback_owner(
                            pids,
                            raw.uid.unwrap_or(0),
                            guid_rect_probe,
                            win_map,
                        )
                    })
                    .flatten()
            });
    let h_ok = resolved_owner.is_some_and(|o| o.authoritative_class || o.priority == 88);
    let d_ok = dedicated_tray && resolved_owner.is_some();
    (resolved_owner, h_ok, d_ok, false)
}

fn evaluate_nis_candidate(
    cand: LiveNisCandidate,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
    uia_hints: &[ExplorerUiaTrayHint],
    locale: SystemLocale,
    known_exe_names: &mut HashSet<String>,
    live_guids: &mut HashSet<String>,
) -> Option<ScoredCandidate> {
    let LiveNisCandidate {
        raw,
        file_name_lower,
        explorer_allowlisted,
        pids,
    } = cand;
    let guid_rect_probe = raw
        .parsed_guid
        .map(probe_notify_icon_guid_rect_status)
        .unwrap_or(ExplorerRectProbeResult::NotRegistered);

    let (owner, helper_ok, dedicated_tray_verified, bluetooth_live_verified) =
        resolve_nis_candidate_owner(
            explorer_allowlisted,
            &file_name_lower,
            &pids,
            &raw,
            guid_rect_probe,
            win_map,
        );

    // For GUID-less rows, only an owner probe whose matched `uID` equals the registry row's
    // `uID` (when present) may verify registration; a `[0..=3]` fallback match must never
    // silently verify a sibling icon slot (e.g. 火绒 uid=420 riding uid=421).
    let owner_uid_matches = owner.is_some_and(|o| raw.uid.is_none_or(|ru| ru == o.uid));
    let owner_probe = if raw.parsed_guid.is_none() && owner_uid_matches {
        owner
            .map(|o| o.rect_probe)
            .unwrap_or(ExplorerRectProbeResult::NotRegistered)
    } else {
        ExplorerRectProbeResult::NotRegistered
    };
    // A row that carries `IconGuid` is identified by Explorer through that GUID ALONE. The
    // owner resolution above probed `(hwnd, uid)` only to locate the window for click
    // forwarding, and that probe matches whichever icon the process registered in that slot —
    // a stale GUID row of an earlier version happily "verified" itself on the live GUID-less
    // icon of the same window (WeChat: three registry rows, one native icon, three rows
    // rect-verified and pinned). Only the GUID probe may verify a GUID row.
    let rect_probe = if raw.parsed_guid.is_some() {
        guid_rect_probe
    } else if owner_probe.is_visible_on_primary_taskbar() {
        owner_probe
    } else if guid_rect_probe.is_visible_on_primary_taskbar() {
        guid_rect_probe
    } else if owner_probe.is_registered() {
        owner_probe
    } else {
        guid_rect_probe
    };
    let rect_ok = rect_probe.is_registered();
    let rect_primary = rect_probe.is_visible_on_primary_taskbar();
    let sanitized_tip = sanitize_tray_tooltip(&raw.initial_tooltip);
    let (uia_tip, uia_exe_stem): (&str, &str) = if let Some(kind) = explorer_allowlisted {
        let fallback_tip = default_tooltip_for_explorer_guid_locale(kind, locale);
        let tip = if sanitized_tip.is_empty() {
            fallback_tip
        } else {
            sanitized_tip.as_str()
        };
        (tip, "")
    } else {
        let stem = raw
            .resolved_exe
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        (sanitized_tip.as_str(), stem)
    };
    let uia_match = match_explorer_uia_hint_status(
        raw.icon_guid.as_deref(),
        uia_tip,
        uia_exe_stem,
        uia_hints,
    );
    let uia_ok = uia_match.is_matched();
    let uia_primary = uia_match.is_primary_taskbar();
    if is_excluded_tray_exe(
        &file_name_lower,
        raw.icon_guid.as_deref(),
        raw.reg_is_promoted(),
        rect_ok || uia_ok,
    ) {
        return None;
    }
    if let Some(ref g) = raw.icon_guid {
        live_guids.insert(g.trim().trim_matches(['{', '}']).to_ascii_lowercase());
    }
    if explorer_allowlisted.is_none() {
        known_exe_names.insert(file_name_lower.clone());
    }

    let norm_exe = normalize_path_key(&raw.resolved_exe);
    let dedup_key = nis_candidate_dedup_key(
        raw.icon_guid.as_deref(),
        &norm_exe,
        &file_name_lower,
        raw.uid,
    );

    let has_icon_snapshot = raw.icon_snapshot.len() >= PNG_MAGIC.len()
        && &raw.icon_snapshot[..PNG_MAGIC.len()] == PNG_MAGIC;
    // Process-liveness: exact image path running + at least one top-level / message-only window.
    // Known background non-tray helpers and Explorer-hosted GUID icons never qualify.
    let process_live_verified = explorer_allowlisted.is_none()
        && has_icon_snapshot
        && !is_background_non_tray_helper_exe(&file_name_lower)
        && pids.iter().any(|p| win_map.get(p).is_some_and(|w| !w.is_empty()));

    let score = (
        rect_primary,
        rect_ok,
        uia_primary,
        uia_ok,
        raw.reg_is_promoted(),
        !raw.icon_snapshot.is_empty(),
        owner.is_some(),
        !raw.initial_tooltip.is_empty(),
        raw.reg_order,
    );

    let monitored_pids = if explorer_allowlisted.is_none() {
        pids
    } else {
        Vec::new()
    };

    Some(ScoredCandidate {
        score,
        rect_probe,
        uia_verified: uia_ok,
        uia_primary,
        helper_verified: helper_ok,
        dedicated_tray_verified,
        has_icon_snapshot,
        explorer_allowlisted_guid: explorer_allowlisted,
        bluetooth_live_verified,
        process_live_verified,
        raw,
        owner,
        dedup_key,
        pids: monitored_pids,
    })
}

fn score_and_dedupe_nis_candidates(
    live_candidates: Vec<LiveNisCandidate>,
    win_map: &HashMap<u32, Vec<CandidateWindow>>,
    uia_hints: &[ExplorerUiaTrayHint],
    locale: SystemLocale,
    known_exe_names: &mut HashSet<String>,
) -> (
    HashMap<String, ScoredCandidate>,
    HashMap<String, bool>,
    HashSet<String>,
) {
    // Score & deduplicate multiple historical NotifyIconSettings keys per distinct `(guid | exe#uid)`.
    let mut best_by_exe: HashMap<String, ScoredCandidate> = HashMap::new();
    let mut sibling_promoted_by_dedup: HashMap<String, bool> = HashMap::new();
    let mut live_guids = HashSet::new();

    for cand in live_candidates {
        let Some(scored) =
            evaluate_nis_candidate(cand, win_map, uia_hints, locale, known_exe_names, &mut live_guids)
        else {
            continue;
        };
        if scored.raw.reg_is_promoted() {
            sibling_promoted_by_dedup.insert(scored.dedup_key.clone(), true);
        }
        let replace = match best_by_exe.get(&scored.dedup_key) {
            Some(prev) => scored.score > prev.score,
            None => true,
        };
        if replace {
            best_by_exe.insert(scored.dedup_key.clone(), scored);
        }
    }

    (best_by_exe, sibling_promoted_by_dedup, live_guids)
}

struct NisIconCacheCtx<'a> {
    icon_target_px: u32,
    png_cache: &'a mut HashMap<u64, IconRgba>,
    path_icon_cache: &'a mut HashMap<String, Option<IconRgba>>,
}

fn resolve_nis_candidate_icon(
    cand: &ScoredCandidate,
    icon_ctx: &mut NisIconCacheCtx<'_>,
    active_png_hashes: &mut HashSet<u64>,
    active_path_keys: &mut HashSet<String>,
) -> Option<IconRgba> {
    if cand.has_icon_snapshot {
        let hash = fnv1a_hash_bytes(&cand.raw.icon_snapshot);
        active_png_hashes.insert(hash);
        if let Some(cached) = icon_ctx.png_cache.get(&hash) {
            return Some(cached.clone());
        }
        if let Ok(decoded) = decode_png_bytes_wic(&cand.raw.icon_snapshot) {
            let sized = downscale_icon_rgba(decoded, icon_ctx.icon_target_px);
            icon_ctx.png_cache.insert(hash, sized.clone());
            return Some(sized);
        }
    }

    if cand.explorer_allowlisted_guid.is_some() {
        return None;
    }
    let path_key = normalize_path_key(&cand.raw.resolved_exe);
    let cache_key = if path_key.is_empty() {
        cand.dedup_key.clone()
    } else {
        path_key
    };
    active_path_keys.insert(cache_key.clone());
    active_path_keys.insert(cand.raw.resolved_exe.to_string_lossy().into_owned());
    if let Some(cached_opt) = icon_ctx.path_icon_cache.get(&cache_key) {
        return cached_opt.clone();
    }
    let extracted = extract_tray_stage_c_fallback_icon(
        0,
        Some(&cand.raw.resolved_exe),
        icon_ctx.icon_target_px,
    );
    icon_ctx.path_icon_cache.insert(cache_key, extracted.clone());
    extracted
}

fn build_nis_built_row(
    cand: ScoredCandidate,
    rect_probe: ExplorerRectProbeResult,
    sibling_promoted: bool,
    show_all_tray_icons: bool,
    locale: SystemLocale,
    icon: Option<IconRgba>,
) -> NisBuiltRow {
    let rect_verified = rect_probe.is_registered();
    let rect_primary = rect_probe.is_visible_on_primary_taskbar();
    let effective_promoted = resolve_effective_nis_promoted(
        cand.raw.explicit_is_promoted,
        sibling_promoted,
        cand.uia_primary,
        rect_primary,
        show_all_tray_icons,
    );

    let sanitized_tip = sanitize_tray_tooltip(&cand.raw.initial_tooltip);
    let tooltip = if !sanitized_tip.is_empty() {
        sanitized_tip
    } else if let Some(kind) = cand.explorer_allowlisted_guid {
        default_tooltip_for_explorer_guid_locale(kind, locale).to_string()
    } else {
        cand.raw
            .resolved_exe
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Tray App")
            .to_string()
    };

    let (hwnd, uid, callback_message, version) = match cand.owner {
        Some(o) => {
            let uid = if cand.raw.icon_guid.is_some() {
                o.uid
            } else {
                cand.raw.uid.unwrap_or(o.uid)
            };
            (o.hwnd, uid, o.callback_message, o.version)
        }
        None => (0, cand.raw.uid.unwrap_or(0), 0, 0),
    };

    let id = if let Some(ref g) = cand.raw.icon_guid {
        format!("guid:{g}")
    } else {
        format!("nis:{}", cand.raw.reg_key)
    };

    let sort_label = if cand.explorer_allowlisted_guid.is_some() {
        tooltip.to_ascii_lowercase()
    } else {
        cand.raw
            .resolved_exe
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&id)
            .to_ascii_lowercase()
    };

    let frame_hash = compute_tray_frame_hash(icon.as_ref());
    let frame_revision = u64::from(frame_hash != BLANK_FRAME_HASH);
    NisBuiltRow {
        is_promoted: effective_promoted,
        explicit_reg_promoted: cand.raw.explicit_is_promoted,
        ui_order: cand.raw.ui_order,
        rect_verified,
        uia_verified: cand.uia_verified,
        helper_verified: cand.helper_verified,
        dedicated_tray_verified: cand.dedicated_tray_verified,
        has_icon_snapshot: cand.has_icon_snapshot,
        explorer_allowlisted_guid: cand.explorer_allowlisted_guid,
        bluetooth_live_verified: cand.bluetooth_live_verified,
        process_live_verified: cand.process_live_verified,
        sort_label,
        pids: cand.pids,
        entry: TrayIconEntry {
            id,
            hwnd,
            uid,
            callback_message,
            version,
            exe_name: cand.raw.resolved_exe.to_string_lossy().to_string(),
            tooltip,
            icon,
            guid: cand.raw.icon_guid,
            is_visible: true,
            is_promoted: effective_promoted,
            frame_hash,
            frame_revision,
            is_blank_frame: false,
            is_blinking: false,
            source_toolbar_hwnd: 0,
            toolbar_command_id: 0,
        },
    }
}

fn materialize_nis_rows(
    winners: Vec<ScoredCandidate>,
    deduped_probes: Vec<ExplorerRectProbeResult>,
    sibling_promoted_by_dedup: &HashMap<String, bool>,
    show_all_tray_icons: bool,
    locale: SystemLocale,
    mut icon_ctx: NisIconCacheCtx<'_>,
) -> (Vec<NisItemMeta>, HashSet<String>, HashMap<String, Vec<u32>>) {
    let mut results: Vec<NisBuiltRow> = Vec::with_capacity(winners.len());
    let mut active_png_hashes: HashSet<u64> = HashSet::new();
    let mut active_path_keys: HashSet<String> = HashSet::new();

    for (cand, rect_probe) in winners.into_iter().zip(deduped_probes) {
        let sibling_promoted = sibling_promoted_by_dedup
            .get(&cand.dedup_key)
            .copied()
            .unwrap_or(false);
        let icon = resolve_nis_candidate_icon(
            &cand,
            &mut icon_ctx,
            &mut active_png_hashes,
            &mut active_path_keys,
        );
        results.push(build_nis_built_row(
            cand,
            rect_probe,
            sibling_promoted,
            show_all_tray_icons,
            locale,
            icon,
        ));
    }

    icon_ctx
        .png_cache
        .retain(|hash, _| active_png_hashes.contains(hash));

    // Promoted icons first, ordered by Windows 11 `UIOrderList`, then stable alphabetical.
    results.sort_by(|a, b| {
        b.is_promoted
            .cmp(&a.is_promoted)
            .then_with(|| {
                a.ui_order
                    .unwrap_or(usize::MAX)
                    .cmp(&b.ui_order.unwrap_or(usize::MAX))
            })
            .then_with(|| a.sort_label.cmp(&b.sort_label))
            .then_with(|| a.entry.id.cmp(&b.entry.id))
    });

    let mut pids_by_id: HashMap<String, Vec<u32>> = HashMap::with_capacity(results.len());
    let items = results
        .into_iter()
        .map(|row| {
            if !row.pids.is_empty() {
                pids_by_id.insert(row.entry.id.clone(), row.pids);
            }
            NisItemMeta {
                is_promoted: row.is_promoted,
                explicit_reg_promoted: row.explicit_reg_promoted,
                ui_order: row.ui_order,
                rect_verified: row.rect_verified,
                uia_verified: row.uia_verified,
                helper_verified: row.helper_verified,
                dedicated_tray_verified: row.dedicated_tray_verified,
                has_icon_snapshot: row.has_icon_snapshot,
                explorer_allowlisted_guid: row.explorer_allowlisted_guid,
                bluetooth_live_verified: row.bluetooth_live_verified,
                process_live_verified: row.process_live_verified,
                entry: row.entry,
            }
        })
        .collect();

    (items, active_path_keys, pids_by_id)
}

pub(in crate::tray) fn enumerate_notify_icon_settings_cached(
    png_cache: &mut HashMap<u64, IconRgba>,
    path_icon_cache: &mut HashMap<String, Option<IconRgba>>,
    icon_target_px: u32,
) -> NisScanOutput {
    let explorer_reachable = find_explorer_primary_tray_hwnd().is_some();
    let probes_honest = explorer_tray_is_rendering();
    let show_all_tray_icons = is_windows_show_all_tray_icons_enabled();
    let raw_entries = read_all_notify_icon_reg_entries();
    let (ui_order_by_identity, promoted_by_identity) =
        build_nis_identity_order_and_promoted_maps(&raw_entries);
    if raw_entries.is_empty() {
        png_cache.clear();
        return NisScanOutput {
            items: Vec::new(),
            ui_order_by_identity,
            promoted_by_identity,
            known_exe_names: HashSet::new(),
            live_exe_names: HashSet::new(),
            live_pids: HashSet::new(),
            live_guids: HashSet::new(),
            active_path_keys: HashSet::new(),
            explorer_reachable,
            probes_honest,
            uia_hints: query_uia_hints_when_unborrowed(explorer_reachable),
            show_all_tray_icons,
            pids_by_id: HashMap::new(),
        };
    }

    let proc_map = snapshot_running_processes();
    let (live_candidates, all_pids, mut known_exe_names) =
        collect_live_nis_candidates(raw_entries, &proc_map);

    if live_candidates.is_empty() {
        png_cache.clear();
        let (live_exe_names, live_pids) = compute_filename_liveness(&proc_map, &known_exe_names);
        return NisScanOutput {
            items: Vec::new(),
            ui_order_by_identity,
            promoted_by_identity,
            known_exe_names,
            live_exe_names,
            live_pids,
            live_guids: HashSet::new(),
            active_path_keys: HashSet::new(),
            explorer_reachable,
            probes_honest,
            uia_hints: query_uia_hints_when_unborrowed(explorer_reachable),
            show_all_tray_icons,
            pids_by_id: HashMap::new(),
        };
    }

    let win_map = collect_process_windows(&all_pids);
    let uia_hints = query_uia_hints_when_unborrowed(explorer_reachable);
    let locale = detect_system_locale();

    let (best_by_exe, sibling_promoted_by_dedup, live_guids) = score_and_dedupe_nis_candidates(
        live_candidates,
        &win_map,
        &uia_hints,
        locale,
        &mut known_exe_names,
    );

    let winners: Vec<ScoredCandidate> = best_by_exe.into_values().collect();
    let mut deduped_probes: Vec<ExplorerRectProbeResult> =
        winners.iter().map(|c| c.rect_probe).collect();
    deduplicate_shared_chevron_rect_coords(&mut deduped_probes);

    let (items, active_path_keys, pids_by_id) = materialize_nis_rows(
        winners,
        deduped_probes,
        &sibling_promoted_by_dedup,
        show_all_tray_icons,
        locale,
        NisIconCacheCtx {
            icon_target_px,
            png_cache,
            path_icon_cache,
        },
    );
    let (live_exe_names, live_pids) = compute_filename_liveness(&proc_map, &known_exe_names);

    NisScanOutput {
        items,
        ui_order_by_identity,
        promoted_by_identity,
        known_exe_names,
        live_exe_names,
        live_pids,
        live_guids,
        active_path_keys,
        explorer_reachable,
        probes_honest,
        uia_hints,
        show_all_tray_icons,
        pids_by_id,
    }
}

/// One-shot enumeration of active Windows 11 `HKCU\Control Panel\NotifyIconSettings` tray icons.
/// Read-only diagnostic row for one live `HKCU\Control Panel\NotifyIconSettings` entry
/// (Tier 1 — the only tray source on XAML-only builds without `ToolbarWindow32`), produced by
/// [`diagnose_notify_icon_settings`] for `shell-app --list-tray`.
#[derive(Debug, Clone, PartialEq)]
pub struct NisRowDiag {
    pub reg_key: String,
    pub exe_path: String,
    /// Effective ¤uID¤ (registry ¤UID¤ or ¤0¤ when absent).
    pub uid: u32,
    pub guid: Option<String>,
    pub reg_is_promoted: Option<bool>,
    pub ui_order: Option<usize>,
    pub initial_tooltip: String,
    pub has_icon_snapshot: bool,
    pub icon_size: Option<(u32, u32)>,
    pub icon_opaque_ratio: f32,
    pub owner_hwnd: isize,
    pub rect_verified: bool,
    pub uia_verified: bool,
    pub helper_verified: bool,
    pub dedicated_tray_verified: bool,
    pub process_live_verified: bool,
    pub bluetooth_live_verified: bool,
    pub explorer_allowlisted: bool,
    pub effective_promoted: bool,
    /// Live-tracker decision (`strict_live_only = true`): row survives into the MenuBar.
    pub included: bool,
    /// Why the row was excluded (`None` when included).
    pub filter_reason: Option<&'static str>,
}

/// Full Tier-1 diagnostic snapshot for `--list-tray`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NisScanDiag {
    pub explorer_reachable: bool,
    /// `false` while our shell (or anything else) keeps Explorer's `Shell_TrayWnd` hidden: rect / UIA
    /// proofs are then unavailable for every row and the process-liveness fallback carries the list.
    pub explorer_tray_rendering: bool,
    pub show_all_tray_icons: bool,
    pub uia_hint_count: usize,
    pub rows: Vec<NisRowDiag>,
    pub scan_micros: u64,
}

/// Reason slug when a row fails [`should_include_unmatched_nis_item`] in strict live mode.
fn nis_filter_reason(meta: &NisItemMeta, strict_live_only: bool) -> Option<&'static str> {
    if should_include_unmatched_nis_item(strict_live_only, false, false, meta) {
        return None;
    }
    if meta.explorer_allowlisted_guid.is_some() {
        return Some("ExplorerAllowlistedUnverified");
    }
    if !strict_live_only {
        return None;
    }
    let file_name_lower = Path::new(&meta.entry.exe_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if is_background_non_tray_helper_exe(&file_name_lower) {
        return Some("BackgroundNonTrayHelper");
    }
    Some("NoLivenessProof")
}

/// Read-only enumeration of every live `NotifyIconSettings` row with the exact flags the live tracker
/// uses to admit or drop it. Never writes the registry or touches Explorer state.
pub fn diagnose_notify_icon_settings() -> NisScanDiag {
    let started = Instant::now();
    let mut png_cache = HashMap::new();
    let mut path_icon_cache = HashMap::new();
    let scan = enumerate_notify_icon_settings_cached(
        &mut png_cache,
        &mut path_icon_cache,
        query_default_tray_icon_size_px(),
    );
    // Mirror the live commit path: one row per icon (see `classify_nis_rows`), explorer
    // chrome dropped. A scan that saw Explorer's own tray may vouch for rows exactly like the
    // tracker does.
    let ctx = NisDedupeContext {
        explorer_verified_ids: if scan.probes_honest {
            scan.items
                .iter()
                .filter(|m| m.rect_verified || m.uia_verified)
                .map(|m| m.entry.id.clone())
                .collect()
        } else {
            HashSet::new()
        },
        ..Default::default()
    };
    let verdicts = classify_nis_rows(&scan.items, &ctx);
    let rows = scan
        .items
        .iter()
        .zip(&verdicts)
        .map(|(m, dup_reason)| {
            let is_duplicate = dup_reason.is_some();
            let included = !is_duplicate
                && should_include_unmatched_nis_item(true, false, false, m);
            NisRowDiag {
                reg_key: m.entry.id.strip_prefix("nis:").unwrap_or(&m.entry.id).to_string(),
                exe_path: m.entry.exe_name.clone(),
                uid: m.entry.uid,
                guid: m.entry.guid.clone(),
                reg_is_promoted: m.explicit_reg_promoted,
                ui_order: m.ui_order,
                initial_tooltip: m.entry.tooltip.clone(),
                has_icon_snapshot: m.has_icon_snapshot,
                icon_size: m.entry.icon.as_ref().map(|ic| (ic.width, ic.height)),
                icon_opaque_ratio: icon_opaque_ratio(m.entry.icon.as_ref()),
                owner_hwnd: m.entry.hwnd,
                rect_verified: m.rect_verified,
                uia_verified: m.uia_verified,
                helper_verified: m.helper_verified,
                dedicated_tray_verified: m.dedicated_tray_verified,
                process_live_verified: m.process_live_verified,
                bluetooth_live_verified: m.bluetooth_live_verified,
                explorer_allowlisted: m.explorer_allowlisted_guid.is_some(),
                effective_promoted: scan.show_all_tray_icons || m.is_promoted,
                included,
                filter_reason: dup_reason.or_else(|| nis_filter_reason(m, true)),
            }
        })
        .collect();
    NisScanDiag {
        explorer_reachable: scan.explorer_reachable,
        explorer_tray_rendering: explorer_tray_is_rendering(),
        show_all_tray_icons: scan.show_all_tray_icons,
        uia_hint_count: scan.uia_hints.len(),
        rows,
        scan_micros: started.elapsed().as_micros() as u64,
    }
}

pub fn enumerate_notify_icon_settings() -> Vec<TrayIconEntry> {
    let mut png_cache = HashMap::new();
    let mut path_cache = HashMap::new();
    let target_px = query_default_tray_icon_size_px();
    let scan = enumerate_notify_icon_settings_cached(&mut png_cache, &mut path_cache, target_px);
    scan.items
        .into_iter()
        .filter(|m| should_include_unmatched_nis_item(true, false, false, m))
        .map(|m| m.entry)
        .collect()
}
