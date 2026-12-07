// Apps Launcher catalog filtering, pin matching, session GPU icon cache, and item builders.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use shell_ui::{AppsLauncherCategory, AppsLauncherItem, AppsLauncherState, MipmapIconHandle};
use shell_win32::{AppCategory, AppsRecentRecord, SpotlightEntry, filter_and_rank_apps};

use crate::state::ShellRuntime;

use super::hydration::LauncherIconMiss;

/// Per-open-session `app_id -> MipmapIconHandle` map shared by the UI thread and icon hydrators.
/// Handles wrap CPU mips cached in `UiIconStore` (built once on decoder workers), so building
/// 100s of tiles costs O(1) per tile; clearing the map on close drops every handle so the shared
/// optical texture cache releases the launcher's VRAM.
pub(super) type SessionIconHandles = std::sync::Arc<Mutex<HashMap<String, MipmapIconHandle>>>;

/// Returns the session GPU icon handle for `app_id`, wrapping the cached mip payload on first use.
pub(super) fn session_icon_handle(
    session: &Mutex<HashMap<String, MipmapIconHandle>>,
    runtime: &ShellRuntime,
    app_id: &str,
) -> Option<MipmapIconHandle> {
    let mut map = session.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(handle) = map.get(app_id) {
        return Some(handle.clone());
    }
    let payload = runtime.icon_store.get_cached_launcher_icon_mips(app_id)?;
    let handle = MipmapIconHandle::from_payload(payload);
    map.insert(app_id.to_string(), handle.clone());
    Some(handle)
}

/// Maps `shell_win32::AppCategory` to `shell_ui::AppsLauncherCategory`.
#[inline]
pub const fn map_win32_category(cat: AppCategory) -> AppsLauncherCategory {
    match cat {
        AppCategory::All => AppsLauncherCategory::All,
        AppCategory::Productivity => AppsLauncherCategory::Productivity,
        AppCategory::Utilities => AppsLauncherCategory::Utilities,
        AppCategory::Developer => AppsLauncherCategory::Developer,
        AppCategory::Media => AppsLauncherCategory::Media,
        AppCategory::Social => AppsLauncherCategory::Social,
        AppCategory::Games => AppsLauncherCategory::Games,
        AppCategory::System => AppsLauncherCategory::System,
    }
}

/// Maps `shell_ui::AppsLauncherCategory` to `shell_win32::AppCategory`.
#[inline]
pub const fn map_ui_category(cat: AppsLauncherCategory) -> AppCategory {
    match cat {
        AppsLauncherCategory::All => AppCategory::All,
        AppsLauncherCategory::Productivity => AppCategory::Productivity,
        AppsLauncherCategory::Utilities => AppCategory::Utilities,
        AppsLauncherCategory::Developer => AppCategory::Developer,
        AppsLauncherCategory::Media => AppCategory::Media,
        AppsLauncherCategory::Social => AppCategory::Social,
        AppsLauncherCategory::Games => AppCategory::Games,
        AppsLauncherCategory::System => AppCategory::System,
    }
}

/// Filters and ranks installed applications for the Apps Launcher honoring the Batch 3 spec:
/// whenever `query` is non-empty (`!query.trim().is_empty()`), passes `AppCategory::All` so search
/// queries override any active category filter chip across all installed apps with zero disk I/O.
pub fn filter_apps_for_launcher(
    runtime: &ShellRuntime,
    fallback_catalog: &[SpotlightEntry],
    query: &str,
    category: AppsLauncherCategory,
    is_zh: bool,
) -> Vec<SpotlightEntry> {
    let effective_cat = if !query.trim().is_empty() {
        AppCategory::All
    } else {
        map_ui_category(category)
    };
    if let Some(ref idx) = runtime.spotlight_indexer {
        idx.ensure_scan_started();
        let uwp = runtime.discovered_uwp_apps_snapshot();
        if uwp.is_empty() {
            idx.search_launcher_apps_localized(query, effective_cat, is_zh)
        } else {
            let merged = runtime.merged_launcher_catalog(idx.list_launcher_apps_snapshot());
            filter_and_rank_apps(&merged, query, effective_cat, is_zh)
        }
    } else {
        let uwp = runtime.discovered_uwp_apps_snapshot();
        if uwp.is_empty() {
            filter_and_rank_apps(fallback_catalog, query, effective_cat, is_zh)
        } else {
            let merged = runtime.merged_launcher_catalog(fallback_catalog.to_vec());
            filter_and_rank_apps(&merged, query, effective_cat, is_zh)
        }
    }
}

/// Clears closed Apps Launcher UI lists and cached tile `Pixels` handles so hidden state retains
/// minimal heap/texture references (`open()` repopulates fresh items from `SpotlightIndexer`).
pub(super) fn clear_closed_launcher_state(state: &mut AppsLauncherState) {
    state.close();
    state.set_all_apps(Vec::new());
    state.set_recent_apps(Vec::new());
    state.filtered_apps = None;
    state.external_filtering = false;
}

/// Resolves the exact original-case item IDs from `catalog` and `recents` that match any entry in
/// `normalized_pinned` (case-insensitive `id` OR `launch_path`), so `AppsLauncherState::set_pinned_app_ids`
/// preserves pin badges on both mixed-case IDs and pre-existing Dock pins matched by `launch_path`.
pub fn resolve_pinned_launcher_item_ids(
    catalog: &[SpotlightEntry],
    recents: &[AppsRecentRecord],
    normalized_pinned: &HashSet<String>,
) -> HashSet<String> {
    let mut matched = HashSet::new();
    for entry in catalog {
        if entry_matches_pinned_set(entry, normalized_pinned) {
            matched.insert(entry.id.clone());
        }
    }
    for rec in recents {
        let id_match = normalized_pinned.contains(&rec.id.trim().to_ascii_lowercase());
        let path_match = rec.launch_path.as_ref().is_some_and(|lp| {
            normalized_pinned.contains(&lp.to_string_lossy().trim().to_ascii_lowercase())
        });
        if id_match || path_match {
            matched.insert(rec.id.clone());
        }
    }
    matched
}

fn entry_matches_pinned_set(entry: &SpotlightEntry, pinned_ids: &HashSet<String>) -> bool {
    if pinned_ids.contains(&entry.id.trim().to_ascii_lowercase()) {
        return true;
    }
    if let Some(ref lp) = entry.launch_path
        && pinned_ids.contains(&lp.to_string_lossy().trim().to_ascii_lowercase())
    {
        return true;
    }
    false
}

pub(super) fn build_apps_launcher_items_cached_only(
    entries: &[SpotlightEntry],
    pinned_ids: &HashSet<String>,
    runtime: &ShellRuntime,
    session: &Mutex<HashMap<String, MipmapIconHandle>>,
) -> (Vec<AppsLauncherItem>, Vec<LauncherIconMiss>) {
    let mut items = Vec::with_capacity(entries.len());
    let mut misses = Vec::new();
    for (grid_idx, entry) in entries.iter().enumerate() {
        let cat = map_win32_category(entry.category);
        let pinned = entry_matches_pinned_set(entry, pinned_ids);
        let mut item = AppsLauncherItem::new(entry.id.clone(), entry.title.clone(), cat)
            .with_subtitle(entry.subtitle.clone())
            .with_pinned(pinned);
        if let Some(handle) = session_icon_handle(session, runtime, &entry.id) {
            item.set_gpu_icon(handle);
        } else if entry.icon_path.is_some() || entry.launch_path.is_some() || entry.aumid.is_some()
        {
            misses.push(LauncherIconMiss {
                grid_idx: Some(grid_idx),
                app_id: entry.id.clone(),
                icon_path: entry.icon_path.clone(),
                launch_path: entry.launch_path.clone(),
                aumid: entry.aumid.clone(),
            });
        }
        items.push(item);
    }
    (items, misses)
}

pub(super) fn build_recent_launcher_items_cached_only(
    recents: &[AppsRecentRecord],
    catalog: &[SpotlightEntry],
    pinned_ids: &HashSet<String>,
    runtime: &ShellRuntime,
    session: &Mutex<HashMap<String, MipmapIconHandle>>,
) -> (Vec<AppsLauncherItem>, Vec<LauncherIconMiss>) {
    let mut items = Vec::with_capacity(recents.len());
    let mut misses = Vec::new();
    for rec in recents {
        let cat = catalog
            .iter()
            .find(|e| e.id == rec.id)
            .map(|e| map_win32_category(e.category))
            .unwrap_or(AppsLauncherCategory::All);
        let pinned = pinned_ids.contains(&rec.id.trim().to_ascii_lowercase())
            || rec.launch_path.as_ref().is_some_and(|lp| {
                pinned_ids.contains(&lp.to_string_lossy().trim().to_ascii_lowercase())
            });
        let mut item =
            AppsLauncherItem::new(rec.id.clone(), rec.title.clone(), cat).with_pinned(pinned);
        if let Some(handle) = session_icon_handle(session, runtime, &rec.id) {
            item.set_gpu_icon(handle);
        } else if rec.icon_path.is_some() || rec.launch_path.is_some() || rec.aumid.is_some() {
            misses.push(LauncherIconMiss {
                grid_idx: None,
                app_id: rec.id.clone(),
                icon_path: rec.icon_path.clone(),
                launch_path: rec.launch_path.clone(),
                aumid: rec.aumid.clone(),
            });
        }
        items.push(item);
    }
    (items, misses)
}
