//! Persistent Dock slot-order tracker merging pinned shortcuts, Recent Apps, and live windows.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::identity::{
    aumid_family_stem, canonical_app_family_stem, exe_stem_lowercase,
    extract_msix_package_family_name, friendly_app_name, helper_base_stem,
    is_generic_wrapper_stem, is_packaged_msix_aumid, is_protected_windows_apps_package_path,
    normalize_app_id, normalize_explorer_display_title, normalize_helper_exe_path,
    normalize_optional_aumid, normalize_optional_profile, normalize_path_key,
};
use super::matching::best_pinned_match_with_resolved;
use super::shortcuts::resolve_lnk_if_existing;
use super::types::{
    DockAppEntry, DockWindowItem, LnkResolvedMeta, PinnedShortcut, RunningWindowInfo,
};

/// Persistent order & slot tracker enforcing strict macOS Dock slot invariants:
///
/// 1. Pinned apps (`0..pinned.len()`) keep the exact array index from `dock_pins.json` at all times,
///    never reordering on launch, focus, Z-order changes, or window close.
/// 2. Running HWNDs bind back to their owning pinned slot via 4-tier anti-ambiguity specificity
///    scoring (`pinned_match_score` + unique-max tie rejection in `best_pinned_match`), covering
///    Chromium multi-profile isolation, window/process AUMID priority, normalized paths, Squirrel
///    `Update.exe` stubs, and Windows launcher/host aliases.
/// 3. Unpinned running apps always trail behind all pinned slots (before the Trash divider) sorted
///    strictly ascending by their monotonic first-discovery sequence `first_seen_seq`, never by
///    real-time `EnumWindows` focus Z-order.
#[derive(Debug, Default)]
pub struct DockOrderTracker {
    next_seq: u64,
    unpinned_first_seen: HashMap<String, u64>,
    lnk_target_cache: HashMap<PathBuf, LnkResolvedMeta>,
    /// Runtime-discovered `exe_path` remembered for pinned slots whose shortcut / `shell:AppsFolder`
    /// pin has no static executable path (e.g. Store/MSIX apps that close to system tray).
    pinned_runtime_exe: HashMap<String, PathBuf>,
}

#[derive(Default)]
struct UnpinnedMergeState {
    entries: Vec<DockAppEntry>,
    id_to_idx: HashMap<String, usize>,
    pfn_to_idx: HashMap<String, usize>,
    exe_to_idx: HashMap<String, usize>,
    stem_to_idx: HashMap<String, usize>,
    active_keys: HashSet<String>,
    seeded_recent_count: usize,
}

struct RunningWindowSignals {
    effective_exe: Option<PathBuf>,
    is_helper: bool,
    win_aumid: Option<String>,
    proc_aumid: Option<String>,
    norm_id: String,
    norm_exe: Option<String>,
    raw_norm_exe: Option<String>,
    win_pfn: Option<String>,
    helper_stem: Option<String>,
    fam_stem: Option<String>,
    profile_key: Option<String>,
}

impl DockOrderTracker {
    /// Creates a new [`DockOrderTracker`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of cached pinned `.lnk` target entries currently retained.
    #[doc(hidden)]
    pub fn cached_lnk_count(&self) -> usize {
        self.lnk_target_cache.len()
    }

    /// Returns `.lnk` paths from `pinned` not yet present in `lnk_target_cache` so COM STA
    /// callers can pre-resolve them outside any `RefCell::borrow_mut` scope.
    pub(in crate::window_tracker) fn missing_lnk_paths(
        &self,
        pinned: &[PinnedShortcut],
    ) -> Vec<PathBuf> {
        let mut missing = Vec::new();
        for p in pinned {
            if !self.lnk_target_cache.contains_key(&p.launch_path)
                && !missing.contains(&p.launch_path)
            {
                missing.push(p.launch_path.clone());
            }
        }
        missing
    }

    /// Inserts pre-resolved `.lnk` target metadata entries into `lnk_target_cache`.
    pub(in crate::window_tracker) fn insert_pre_resolved_lnks(
        &mut self,
        entries: Vec<(PathBuf, LnkResolvedMeta)>,
    ) {
        for (path, meta) in entries {
            self.lnk_target_cache.entry(path).or_insert(meta);
        }
    }

    fn resolve_pin_lnk_cached(&mut self, launch_path: &Path) -> LnkResolvedMeta {
        if let Some(cached) = self.lnk_target_cache.get(launch_path) {
            return cached.clone();
        }
        let resolved = resolve_lnk_if_existing(launch_path);
        self.lnk_target_cache
            .insert(launch_path.to_path_buf(), resolved.clone());
        resolved
    }

    /// Merges pinned shortcuts and currently running windows while holding pinned slot order and
    /// unpinned discovery order 100% invariant.
    pub fn merge(
        &mut self,
        pinned: &[PinnedShortcut],
        running: &[RunningWindowInfo],
        foreground_hwnd: isize,
        flashing_hwnds: &HashSet<isize>,
    ) -> Vec<DockAppEntry> {
        self.merge_with_recents(pinned, &[], running, foreground_hwnd, flashing_hwnds)
    }

    /// Merges pinned shortcuts, persisted Recent Apps (`recents`, placed before newly opened
    /// unpinned windows so launching a recent app reuses its exact slot in place), and live running
    /// windows while holding pinned slot order `0..pinned.len()` 100% invariant.
    pub fn merge_with_recents(
        &mut self,
        pinned: &[PinnedShortcut],
        recents: &[crate::dock_store::RecentAppRecord],
        running: &[RunningWindowInfo],
        foreground_hwnd: isize,
        flashing_hwnds: &HashSet<isize>,
    ) -> Vec<DockAppEntry> {
        let (mut pinned_entries, resolved_meta) = self.build_pinned_entries(pinned);
        let mut unpinned = seed_recent_unpinned_entries(recents, &pinned_entries);

        for w in running {
            let sig = extract_running_window_signals(w);
            let matched_pin_idx = best_pinned_match_with_resolved(pinned, &resolved_meta, w);

            let target_entry = if let Some(pin_idx) = matched_pin_idx {
                if let Some(ref exe) = sig.effective_exe {
                    let pin_key = normalize_app_id(&pinned_entries[pin_idx].app_id);
                    if !pin_key.is_empty() {
                        self.pinned_runtime_exe.insert(pin_key, exe.clone());
                    }
                }
                &mut pinned_entries[pin_idx]
            } else {
                let uidx = match find_matching_unpinned_idx(&unpinned, &sig) {
                    Some(existing) => existing,
                    None => insert_new_unpinned_entry(
                        &mut self.next_seq,
                        &mut self.unpinned_first_seen,
                        &mut unpinned,
                        w,
                        &sig,
                    ),
                };
                if let Some(key) = unpinned.entries.get(uidx).map(|e| e.app_id.clone()) {
                    unpinned.active_keys.insert(key);
                }
                &mut unpinned.entries[uidx]
            };

            attach_window_to_entry(
                target_entry,
                w,
                sig.effective_exe.as_deref(),
                foreground_hwnd,
                flashing_hwnds,
            );
        }

        self.unpinned_first_seen
            .retain(|k, _| unpinned.active_keys.contains(k));

        // Preserve seeded recent app order (`0..seeded_recent_count`), and sort newly discovered
        // unpinned running apps (`seeded_recent_count..`) strictly ascending by monotonic
        // `first_seen_seq` (NEVER by real-time `EnumWindows` focus Z-order).
        unpinned.entries[unpinned.seeded_recent_count..].sort_by(|a, b| {
            a.first_seen_seq
                .cmp(&b.first_seen_seq)
                .then_with(|| a.app_id.cmp(&b.app_id))
        });

        pinned_entries.extend(unpinned.entries);
        pinned_entries
    }

    fn build_pinned_entries(
        &mut self,
        pinned: &[PinnedShortcut],
    ) -> (Vec<DockAppEntry>, Vec<LnkResolvedMeta>) {
        let mut pinned_entries: Vec<DockAppEntry> = Vec::with_capacity(pinned.len());
        let mut resolved_meta: Vec<LnkResolvedMeta> = Vec::with_capacity(pinned.len());

        for p in pinned {
            let meta = self.resolve_pin_lnk_cached(&p.launch_path);
            let norm_id = normalize_app_id(&p.app_id);
            let effective_pin_exe = p
                .exe_path
                .clone()
                .or_else(|| meta.exe_path.clone())
                .or_else(|| {
                    (!norm_id.is_empty())
                        .then(|| self.pinned_runtime_exe.get(&norm_id).cloned())
                        .flatten()
                });

            pinned_entries.push(DockAppEntry {
                app_id: if norm_id.is_empty() {
                    effective_pin_exe
                        .as_deref()
                        .map(normalize_path_key)
                        .unwrap_or_else(|| normalize_path_key(&p.launch_path))
                } else {
                    norm_id
                },
                title: normalize_explorer_display_title(
                    &p.title,
                    &p.app_id,
                    effective_pin_exe.as_deref(),
                    Some(&p.launch_path),
                ),
                exe_path: effective_pin_exe,
                launch_path: Some(p.launch_path.clone()),
                hwnds: Vec::new(),
                windows: Vec::new(),
                is_pinned: true,
                is_running: false,
                is_active: false,
                is_flashing: false,
                unread_count: 0,
                first_seen_seq: 0,
            });
            resolved_meta.push(meta);
        }

        if !self.lnk_target_cache.is_empty() {
            self.lnk_target_cache
                .retain(|path, _| pinned.iter().any(|p| p.launch_path == *path));
        }
        if !self.pinned_runtime_exe.is_empty() {
            self.pinned_runtime_exe.retain(|id, _| {
                pinned_entries
                    .iter()
                    .any(|e| normalize_app_id(&e.app_id) == *id)
            });
        }

        (pinned_entries, resolved_meta)
    }
}

fn seed_recent_unpinned_entries(
    recents: &[crate::dock_store::RecentAppRecord],
    pinned_entries: &[DockAppEntry],
) -> UnpinnedMergeState {
    let mut state = UnpinnedMergeState::default();

    // Seed non-pinned recent apps first so launching a recent app attaches to its exact slot
    // in place without jumping or creating a duplicate icon.
    for rec in recents.iter().take(crate::dock_store::MAX_RECENT_APPS) {
        let rec_id = normalize_app_id(&rec.app_id);
        if rec_id.is_empty() {
            continue;
        }
        let rec_norm_exe = rec.exe_path.as_deref().map(normalize_path_key);
        let is_already_pinned = pinned_entries.iter().any(|pe| {
            normalize_app_id(&pe.app_id) == rec_id
                || (!rec_id.contains("::profile=")
                    && rec_norm_exe.as_ref().is_some_and(|re| {
                        !re.is_empty()
                            && pe
                                .exe_path
                                .as_deref()
                                .is_some_and(|p| normalize_path_key(p) == *re)
                    }))
        });
        if is_already_pinned || state.id_to_idx.contains_key(&rec_id) {
            continue;
        }

        let idx = state.entries.len();
        state.id_to_idx.insert(rec_id.clone(), idx);
        if !rec_id.contains("::profile=") {
            if let Some(ref exe) = rec_norm_exe
                && !exe.is_empty()
            {
                state.exe_to_idx.entry(exe.clone()).or_insert(idx);
            }
            if let Some(stem) = rec
                .exe_path
                .as_deref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
            {
                let fstem = canonical_app_family_stem(&stem.to_ascii_lowercase());
                if !fstem.is_empty() && !is_generic_wrapper_stem(&fstem) {
                    state.stem_to_idx.entry(fstem).or_insert(idx);
                }
            }
        }
        state.active_keys.insert(rec_id.clone());
        state.entries.push(DockAppEntry {
            app_id: rec_id,
            title: normalize_explorer_display_title(
                &rec.title,
                &rec.app_id,
                rec.exe_path.as_deref(),
                rec.launch_path.as_deref(),
            ),
            exe_path: rec.exe_path.clone(),
            launch_path: rec.launch_path.clone().or_else(|| rec.exe_path.clone()),
            hwnds: Vec::new(),
            windows: Vec::new(),
            is_pinned: false,
            is_running: false,
            is_active: false,
            is_flashing: false,
            unread_count: 0,
            first_seen_seq: 0,
        });
        state.seeded_recent_count += 1;
    }

    state
}

fn extract_running_window_signals(w: &RunningWindowInfo) -> RunningWindowSignals {
    let helper_parent_exe = w.exe_path.as_deref().and_then(normalize_helper_exe_path);
    let is_helper = helper_parent_exe.is_some();
    let effective_exe = helper_parent_exe.or_else(|| w.exe_path.clone());

    let win_aumid = normalize_optional_aumid(w.window_aumid.as_deref());
    let proc_aumid = normalize_optional_aumid(w.process_aumid.as_deref());
    let norm_id = win_aumid
        .clone()
        .or_else(|| proc_aumid.clone())
        .unwrap_or_else(|| normalize_app_id(&w.app_id));
    let win_aumid_fam = aumid_family_stem(&norm_id);
    let norm_exe = effective_exe.as_deref().map(normalize_path_key);
    let raw_norm_exe = w.exe_path.as_deref().map(normalize_path_key);
    let win_pfn = win_aumid
        .as_deref()
        .and_then(extract_msix_package_family_name)
        .or_else(|| proc_aumid.as_deref().and_then(extract_msix_package_family_name))
        .or_else(|| extract_msix_package_family_name(&norm_id))
        .or_else(|| norm_exe.as_deref().and_then(extract_msix_package_family_name))
        .or_else(|| raw_norm_exe.as_deref().and_then(extract_msix_package_family_name));
    let helper_stem = w.exe_path.as_deref().and_then(helper_base_stem);
    let raw_stem = effective_exe
        .as_deref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    let fam_stem = raw_stem
        .as_deref()
        .map(canonical_app_family_stem)
        .or(win_aumid_fam);
    let win_profile = normalize_optional_profile(w.profile_directory.as_deref());
    let profile_key = win_profile.as_ref().and_then(|prof| {
        norm_exe
            .as_deref()
            .or(raw_norm_exe.as_deref())
            .map(|exe| format!("{exe}::profile={prof}"))
    });

    RunningWindowSignals {
        effective_exe,
        is_helper,
        win_aumid,
        proc_aumid,
        norm_id,
        norm_exe,
        raw_norm_exe,
        win_pfn,
        helper_stem,
        fam_stem,
        profile_key,
    }
}

fn find_matching_unpinned_idx(
    state: &UnpinnedMergeState,
    sig: &RunningWindowSignals,
) -> Option<usize> {
    if let Some(ref pk) = sig.profile_key {
        return state.id_to_idx.get(pk).copied();
    }
    (!sig.norm_id.is_empty())
        .then(|| state.id_to_idx.get(&sig.norm_id).copied())
        .flatten()
        .or_else(|| {
            sig.win_pfn
                .as_ref()
                .and_then(|pfn| state.pfn_to_idx.get(pfn).copied())
        })
        .or_else(|| {
            sig.norm_exe
                .as_ref()
                .and_then(|exe| state.exe_to_idx.get(exe).copied())
        })
        .or_else(|| {
            sig.raw_norm_exe
                .as_ref()
                .and_then(|exe| state.exe_to_idx.get(exe).copied())
        })
        .or_else(|| {
            sig.helper_stem
                .as_ref()
                .and_then(|st| state.stem_to_idx.get(st).copied())
        })
        .or_else(|| {
            sig.fam_stem
                .as_ref()
                .and_then(|st| state.stem_to_idx.get(st).copied())
        })
}

fn insert_new_unpinned_entry(
    next_seq: &mut u64,
    unpinned_first_seen: &mut HashMap<String, u64>,
    state: &mut UnpinnedMergeState,
    w: &RunningWindowInfo,
    sig: &RunningWindowSignals,
) -> usize {
    let canonical_id = if let Some(pk) = sig.profile_key.clone() {
        pk
    } else if !sig.norm_id.is_empty() && (sig.win_aumid.is_some() || sig.proc_aumid.is_some()) {
        sig.norm_id.clone()
    } else if sig.is_helper {
        sig.norm_exe
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| (!sig.norm_id.is_empty()).then_some(sig.norm_id.clone()))
            .unwrap_or_else(|| format!("hwnd:{}", w.hwnd))
    } else if !sig.norm_id.is_empty() {
        sig.norm_id.clone()
    } else if let Some(ref exe) = sig.norm_exe {
        exe.clone()
    } else {
        format!("hwnd:{}", w.hwnd)
    };

    let seq = if let Some(&existing_seq) = unpinned_first_seen.get(&canonical_id) {
        existing_seq
    } else {
        *next_seq = next_seq.saturating_add(1);
        unpinned_first_seen.insert(canonical_id.clone(), *next_seq);
        *next_seq
    };
    state.active_keys.insert(canonical_id.clone());

    let new_idx = state.entries.len();
    if sig.profile_key.is_some() {
        state.id_to_idx.entry(canonical_id.clone()).or_insert(new_idx);
    } else {
        if !sig.norm_id.is_empty() {
            state.id_to_idx.entry(sig.norm_id.clone()).or_insert(new_idx);
        }
        if let Some(ref pfn) = sig.win_pfn
            && !pfn.is_empty()
        {
            state.pfn_to_idx.entry(pfn.clone()).or_insert(new_idx);
        }
        if let Some(ref exe) = sig.norm_exe
            && !exe.is_empty()
        {
            state.exe_to_idx.entry(exe.clone()).or_insert(new_idx);
        }
        if let Some(ref raw_exe) = sig.raw_norm_exe
            && !raw_exe.is_empty()
        {
            state.exe_to_idx.entry(raw_exe.clone()).or_insert(new_idx);
        }
        if let Some(ref fstem) = sig.fam_stem {
            state.stem_to_idx.entry(fstem.clone()).or_insert(new_idx);
        }
    }

    let entry_title = if sig.is_helper {
        friendly_app_name(sig.effective_exe.as_deref(), &w.title)
    } else if !w.app_name.is_empty() {
        w.app_name.clone()
    } else if !w.title.is_empty() {
        w.title.clone()
    } else {
        "Application".to_string()
    };

    let entry_title = normalize_explorer_display_title(
        &entry_title,
        &canonical_id,
        sig.effective_exe.as_deref(),
        sig.effective_exe.as_deref(),
    );
    let packaged_aumid = sig
        .win_aumid
        .as_deref()
        .or(sig.proc_aumid.as_deref())
        .or(Some(canonical_id.as_str()))
        .filter(|id| is_packaged_msix_aumid(id));
    let launch_path = if sig.effective_exe.as_deref().is_some_and(|p| {
        is_protected_windows_apps_package_path(p)
            || exe_stem_lowercase(p).as_deref() == Some("applicationframehost")
    }) && let Some(aumid) = packaged_aumid
    {
        Some(PathBuf::from(format!(r"shell:AppsFolder\{aumid}")))
    } else {
        sig.effective_exe.clone()
    };

    state.entries.push(DockAppEntry {
        app_id: canonical_id,
        title: entry_title,
        exe_path: sig.effective_exe.clone(),
        launch_path,
        hwnds: Vec::new(),
        windows: Vec::new(),
        is_pinned: false,
        is_running: true,
        is_active: false,
        is_flashing: false,
        unread_count: 0,
        first_seen_seq: seq,
    });
    new_idx
}

fn attach_window_to_entry(
    target_entry: &mut DockAppEntry,
    w: &RunningWindowInfo,
    effective_exe: Option<&Path>,
    foreground_hwnd: isize,
    flashing_hwnds: &HashSet<isize>,
) {
    let is_win_active = w.hwnd == foreground_hwnd;
    if !target_entry.hwnds.contains(&w.hwnd) {
        target_entry.hwnds.push(w.hwnd);
        target_entry.windows.push(DockWindowItem {
            hwnd: w.hwnd,
            title: if w.title.is_empty() {
                target_entry.title.clone()
            } else {
                w.title.clone()
            },
            is_active: is_win_active,
            is_minimized: w.is_minimized,
        });
    }
    target_entry.is_running = true;
    if is_win_active {
        target_entry.is_active = true;
    }
    if flashing_hwnds.contains(&w.hwnd) {
        target_entry.is_flashing = true;
    }
    if target_entry.exe_path.is_none()
        && let Some(exe) = effective_exe
    {
        target_entry.exe_path = Some(exe.to_path_buf());
    }
    if target_entry.title.is_empty() && !w.title.is_empty() {
        target_entry.title = w.title.clone();
    }
}

/// Merges pinned taskbar shortcuts with live running windows into a deduplicated,
/// stably ordered list of [`DockAppEntry`] items preserving 100% of `pinned` slot order.
pub fn merge_pinned_and_running(
    pinned: &[PinnedShortcut],
    running: &[RunningWindowInfo],
    foreground_hwnd: isize,
    flashing_hwnds: &HashSet<isize>,
) -> Vec<DockAppEntry> {
    DockOrderTracker::new().merge(pinned, running, foreground_hwnd, flashing_hwnds)
}
