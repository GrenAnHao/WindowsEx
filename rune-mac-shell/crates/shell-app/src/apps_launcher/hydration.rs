// Viewport-prioritized STA/MTA icon hydration for the Apps Launcher grid and recents strip.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use shell_ui::{APPS_LAUNCHER_GRID_COLUMNS, MipmapIconHandle};
use shell_win32::ComGuard;

use crate::state::{ShellRuntime, resolve_uwp_aumid, should_load_uwp_logo_on_mta};

use super::catalog::{SessionIconHandles, session_icon_handle};

/// Viewport lookahead window (5 rows = 30 tiles) prioritized ahead of offscreen icons whenever the
/// user opens or scrolls the Apps Launcher grid.
const APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS: usize = APPS_LAUNCHER_GRID_COLUMNS * 5;
/// Maximum number of decoded offscreen icons batched into a single UI state update.
const APPS_LAUNCHER_OFFSCREEN_FLUSH_BATCH: usize = 8;

/// Pending Apps Launcher icon decode request carrying both `icon_path` and `launch_path` so
/// Explorer's shortcut fallback (`extract_icon_for_shortcut`) can resolve `.lnk` / `.url` / `.ico`.
#[derive(Debug, Clone)]
pub(super) struct LauncherIconMiss {
    /// `None` marks a tile in the top "Recently Launched" strip (highest priority); `Some(idx)` is
    /// the tile's 0-based index in the currently visible grid.
    pub(super) grid_idx: Option<usize>,
    pub(super) app_id: String,
    pub(super) icon_path: Option<PathBuf>,
    pub(super) launch_path: Option<PathBuf>,
    pub(super) aumid: Option<String>,
}

/// Picks the next icon to decode with strict viewport priority:
/// 1. Any pending tile in the top Recently Launched strip (`grid_idx.is_none()`),
/// 2. Any pending grid tile inside `[visible_start .. visible_start + 30]`,
/// 3. Otherwise the next remaining offscreen tile in catalog order.
///
/// Returns `(index_in_pending, is_priority_visible)`.
pub(super) fn pick_next_hydration_index(
    pending: &[LauncherIconMiss],
    visible_start: usize,
) -> Option<(usize, bool)> {
    if pending.is_empty() {
        return None;
    }
    if let Some(pos) = pending.iter().position(|m| m.grid_idx.is_none()) {
        return Some((pos, true));
    }
    let vis_end = visible_start.saturating_add(APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS);
    if let Some(pos) = pending
        .iter()
        .position(|m| m.grid_idx.is_some_and(|idx| idx >= visible_start && idx < vis_end))
    {
        return Some((pos, true));
    }
    Some((0, false))
}

/// Partitions icon misses into `(uwp_mta_misses, sta_shortcut_misses)` enforcing the strict
/// **MTA vs STA** COM apartment boundary: WinRT `GetLogo` runs ONLY on the MTA thread pool,
/// while `IShellItemImageFactory` / `.lnk` extraction runs ONLY on the dedicated STA thread.
pub(super) fn partition_launcher_misses(
    misses: Vec<LauncherIconMiss>,
) -> (Vec<LauncherIconMiss>, Vec<LauncherIconMiss>) {
    let mut uwp_mta = Vec::new();
    let mut sta_shortcut = Vec::new();
    for miss in misses {
        if should_load_uwp_logo_on_mta(
            miss.aumid.as_deref(),
            miss.icon_path.as_deref(),
            miss.launch_path.as_deref(),
        ) {
            uwp_mta.push(miss);
        } else {
            sta_shortcut.push(miss);
        }
    }
    (uwp_mta, sta_shortcut)
}

/// Hydrates packaged UWP/MSIX Apps Launcher tile icons strictly on the **MTA** thread pool via
/// WinRT `AppDisplayInfo::GetLogo(256)` + `normalize_icon_to_square` + `apply_squircle_tile`.
pub(super) fn hydrate_uwp_launcher_misses_on_mta(
    misses: Vec<LauncherIconMiss>,
    expected_gen: u64,
    gen_ref: &AtomicU64,
    open_ref: &AtomicBool,
    vis_ref: &AtomicUsize,
    rt: &Arc<ShellRuntime>,
    session: &SessionIconHandles,
) {
    if misses.is_empty() {
        return;
    }
    let mut pending = misses;
    let mut ready_batch: Vec<(String, MipmapIconHandle)> = Vec::new();
    let mut last_flush = Instant::now();

    let flush_batch = |batch: &mut Vec<(String, MipmapIconHandle)>, last: &mut Instant| {
        if batch.is_empty() {
            return;
        }
        let updates = std::mem::take(batch);
        rt.update_apps_launcher(move |state| {
            let _ = state.update_app_icon_handles_batch(updates);
        });
        *last = Instant::now();
    };

    while let Some((pick_pos, is_priority)) =
        pick_next_hydration_index(&pending, vis_ref.load(Ordering::Relaxed))
    {
        if gen_ref.load(Ordering::Acquire) != expected_gen || !open_ref.load(Ordering::Acquire) {
            break;
        }
        let miss = pending.remove(pick_pos);
        let Some(aumid) =
            resolve_uwp_aumid(miss.aumid.as_deref(), miss.launch_path.as_deref())
        else {
            continue;
        };
        if rt
            .icon_store
            .cache_launcher_uwp_logo_on_mta(&miss.app_id, &aumid)
            .is_some()
        {
            if gen_ref.load(Ordering::Acquire) != expected_gen || !open_ref.load(Ordering::Acquire)
            {
                break;
            }
            if let Some(handle) = session_icon_handle(session, rt, &miss.app_id) {
                ready_batch.push((miss.app_id, handle));
            }
            let should_flush = pending.is_empty()
                || (is_priority
                    && (ready_batch.len() >= 2
                        || last_flush.elapsed() >= Duration::from_millis(20)))
                || ready_batch.len() >= APPS_LAUNCHER_OFFSCREEN_FLUSH_BATCH
                || last_flush.elapsed() >= Duration::from_millis(50);
            if should_flush {
                flush_batch(&mut ready_batch, &mut last_flush);
            }
        }
    }

    if gen_ref.load(Ordering::Acquire) == expected_gen && open_ref.load(Ordering::Acquire) {
        flush_batch(&mut ready_batch, &mut last_flush);
    }
}

/// Hydrates pending Apps Launcher tile icons on a dedicated STA COM worker thread using the
/// 4-tier High-DPI icon pipeline (`extract_icon_for_shortcut` -> `normalize_icon_to_square` ->
/// `apply_squircle_tile`), prioritizing Recently Launched and currently visible viewport rows.
pub(super) fn hydrate_launcher_misses_on_sta(
    misses: Vec<LauncherIconMiss>,
    expected_gen: u64,
    gen_ref: &AtomicU64,
    open_ref: &AtomicBool,
    vis_ref: &AtomicUsize,
    rt: &Arc<ShellRuntime>,
    session: &SessionIconHandles,
) {
    if misses.is_empty() {
        return;
    }
    let _com = ComGuard::init_sta();
    let mut pending = misses;
    let mut mta_fallbacks: Vec<LauncherIconMiss> = Vec::new();
    let mut ready_batch: Vec<(String, MipmapIconHandle)> = Vec::new();
    let mut last_flush = Instant::now();

    let flush_batch = |batch: &mut Vec<(String, MipmapIconHandle)>, last: &mut Instant| {
        if batch.is_empty() {
            return;
        }
        let updates = std::mem::take(batch);
        rt.update_apps_launcher(move |state| {
            let _ = state.update_app_icon_handles_batch(updates);
        });
        *last = Instant::now();
    };

    while let Some((pick_pos, is_priority)) =
        pick_next_hydration_index(&pending, vis_ref.load(Ordering::Relaxed))
    {
        if gen_ref.load(Ordering::Acquire) != expected_gen || !open_ref.load(Ordering::Acquire) {
            break;
        }
        let miss = pending.remove(pick_pos);
        if rt
            .icon_store
            .extract_and_cache_launcher_icon_for_paths(
                &miss.app_id,
                miss.icon_path.as_deref(),
                miss.launch_path.as_deref(),
            )
            .is_some()
        {
            if gen_ref.load(Ordering::Acquire) != expected_gen || !open_ref.load(Ordering::Acquire)
            {
                break;
            }
            if let Some(handle) = session_icon_handle(session, rt, &miss.app_id) {
                ready_batch.push((miss.app_id, handle));
            }
            let should_flush = pending.is_empty()
                || (is_priority
                    && (ready_batch.len() >= 2
                        || last_flush.elapsed() >= Duration::from_millis(20)))
                || ready_batch.len() >= APPS_LAUNCHER_OFFSCREEN_FLUSH_BATCH
                || last_flush.elapsed() >= Duration::from_millis(50);
            if should_flush {
                flush_batch(&mut ready_batch, &mut last_flush);
            }
        } else if miss.aumid.is_some() {
            // Hybrid `.lnk` merged with a UWP AUMID whose shortcut icon failed: offload WinRT
            // `GetLogo` strictly to the MTA thread pool after STA loop finishes.
            mta_fallbacks.push(miss);
        } else {
            shell_win32::log_warn(format!(
                "apps launcher icon unresolved id='{}' icon={:?} launch={:?}",
                miss.app_id, miss.icon_path, miss.launch_path
            ));
        }
    }

    if gen_ref.load(Ordering::Acquire) == expected_gen && open_ref.load(Ordering::Acquire) {
        flush_batch(&mut ready_batch, &mut last_flush);
        if !mta_fallbacks.is_empty() {
            let rt_fb = Arc::clone(rt);
            let session_fb = Arc::clone(session);
            crate::os_services::thread_pool::submit_mta(move || {
                let mut updates = Vec::new();
                for miss in mta_fallbacks {
                    if let Some(aumid) =
                        resolve_uwp_aumid(miss.aumid.as_deref(), miss.launch_path.as_deref())
                        && rt_fb
                            .icon_store
                            .cache_launcher_uwp_logo_on_mta(&miss.app_id, &aumid)
                            .is_some()
                        && let Some(handle) = session_icon_handle(&session_fb, &rt_fb, &miss.app_id)
                    {
                        updates.push((miss.app_id, handle));
                    }
                }
                if !updates.is_empty() {
                    rt_fb.update_apps_launcher(move |state| {
                        let _ = state.update_app_icon_handles_batch(updates);
                    });
                }
            });
        }
    }
}
