// Page- and viewport-prioritized disk-cache + parallel STA/MTA icon hydration for the Apps
// Launcher grid, fullscreen Launchpad pages, and recents strip.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use shell_ui::{APPS_LAUNCHER_GRID_COLUMNS, MipmapIconHandle};
use shell_win32::ComGuard;

use crate::state::{
    LauncherHydrationToken, ShellRuntime, resolve_uwp_aumid, should_load_uwp_logo_on_mta,
};

use super::catalog::{SessionIconHandles, session_icon_handle};

/// Default viewport lookahead window (5 rows = 30 tiles) used in compact scrollable card mode.
pub(super) const APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS: usize = APPS_LAUNCHER_GRID_COLUMNS * 5;
/// Maximum number of decoded offscreen icons batched into a single UI state update.
const APPS_LAUNCHER_OFFSCREEN_FLUSH_BATCH: usize = 8;
/// Offscreen disk-cache parallel warm wave size (pure file I/O + CPU mipmaps).
const APPS_LAUNCHER_DISK_OFFSCREEN_WAVE: usize = 48;
/// Parallel MTA wave size for cold priority UWP/MSIX tile logos.
const APPS_LAUNCHER_UWP_PRIORITY_WAVE: usize = 8;
/// Parallel MTA wave size for cold offscreen UWP/MSIX tile logos.
const APPS_LAUNCHER_UWP_OFFSCREEN_WAVE: usize = 12;
/// Cold Win32 shortcut miss count above which a second STA worker thread joins the queue.
const APPS_LAUNCHER_STA_PARALLEL_THRESHOLD: usize = 8;
/// Upper bound on concurrent dedicated STA worker threads during interactive cold hydration.
const APPS_LAUNCHER_STA_MAX_WORKERS: usize = 2;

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

/// Shared cancellation, active page/viewport window, and runtime handles for one interactive
/// Apps Launcher open/filter hydration session.
#[derive(Clone)]
pub(super) struct HydrationSessionCtx {
    pub(super) expected_gen: u64,
    pub(super) gen_ref: Arc<AtomicU64>,
    pub(super) open_ref: Arc<AtomicBool>,
    pub(super) vis_ref: Arc<AtomicUsize>,
    pub(super) win_ref: Arc<AtomicUsize>,
    pub(super) rt: Arc<ShellRuntime>,
    pub(super) session: SessionIconHandles,
}

impl HydrationSessionCtx {
    #[inline]
    fn is_active(&self) -> bool {
        self.gen_ref.load(Ordering::Acquire) == self.expected_gen
            && self.open_ref.load(Ordering::Acquire)
    }

    #[inline]
    fn visible_start(&self) -> usize {
        self.vis_ref.load(Ordering::Relaxed)
    }

    #[inline]
    fn visible_window(&self) -> usize {
        let win = self.win_ref.load(Ordering::Relaxed);
        if win == 0 {
            APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS
        } else {
            win
        }
    }
}

/// Picks the next icon to decode using default compact-grid window priority.
#[cfg(test)]
pub(super) fn pick_next_hydration_index(
    pending: &[LauncherIconMiss],
    visible_start: usize,
) -> Option<(usize, bool)> {
    pick_next_hydration_index_with_window(
        pending,
        visible_start,
        APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS,
    )
}

/// Picks the next icon to decode with page- and viewport-aware priority:
/// 1. Any pending tile in the top Recently Launched strip (`grid_idx.is_none()`),
/// 2. Any pending grid tile inside the active page/viewport `[visible_start .. visible_start + win)`,
/// 3. Any pending grid tile inside the adjacent next page `[vis_end .. vis_end + win)`,
/// 4. Any pending grid tile inside the adjacent previous page `[visible_start - win .. visible_start)`,
/// 5. Otherwise the next remaining offscreen tile in catalog order.
///
/// Returns `(index_in_pending, is_priority_visible)`.
pub(super) fn pick_next_hydration_index_with_window(
    pending: &[LauncherIconMiss],
    visible_start: usize,
    window_items: usize,
) -> Option<(usize, bool)> {
    if pending.is_empty() {
        return None;
    }
    if let Some(pos) = pending.iter().position(|m| m.grid_idx.is_none()) {
        return Some((pos, true));
    }
    let win = window_items.max(1);
    let vis_end = visible_start.saturating_add(win);
    if let Some(pos) = pending
        .iter()
        .position(|m| m.grid_idx.is_some_and(|idx| idx >= visible_start && idx < vis_end))
    {
        return Some((pos, true));
    }
    let next_end = vis_end.saturating_add(win);
    if let Some(pos) = pending
        .iter()
        .position(|m| m.grid_idx.is_some_and(|idx| idx >= vis_end && idx < next_end))
    {
        return Some((pos, false));
    }
    if visible_start > 0 {
        let prev_start = visible_start.saturating_sub(win);
        if let Some(pos) = pending
            .iter()
            .position(|m| m.grid_idx.is_some_and(|idx| idx >= prev_start && idx < visible_start))
        {
            return Some((pos, false));
        }
    }
    Some((0, false))
}

/// Pops a priority-ordered wave of misses without mixing current-page priority items with
/// offscreen lookahead items so the visible page flushes as soon as it finishes.
pub(super) fn take_hydration_wave(
    pending: &mut Vec<LauncherIconMiss>,
    visible_start: usize,
    window_items: usize,
    priority_max: usize,
    offscreen_max: usize,
) -> (Vec<LauncherIconMiss>, bool) {
    let mut wave = Vec::new();
    let Some((first_pos, first_prio)) =
        pick_next_hydration_index_with_window(pending, visible_start, window_items)
    else {
        return (wave, false);
    };
    let limit = if first_prio {
        priority_max.max(1)
    } else {
        offscreen_max.max(1)
    };
    wave.push(pending.remove(first_pos));
    while wave.len() < limit {
        let Some((pos, is_prio)) =
            pick_next_hydration_index_with_window(pending, visible_start, window_items)
        else {
            break;
        };
        if first_prio && !is_prio {
            break;
        }
        wave.push(pending.remove(pos));
    }
    (wave, first_prio)
}

/// Partitions icon misses into `(uwp_mta_misses, sta_shortcut_misses)` enforcing the strict
/// **MTA vs STA** COM apartment boundary: WinRT `GetLogo` runs ONLY on the MTA thread pool,
/// while `IShellItemImageFactory` / `.lnk` extraction runs ONLY on dedicated STA threads.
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

/// Pure file-I/O + CPU-mipmap parallel warm pass over `wave` using `DiskIconCache` (zero COM,
/// zero WinRT, zero GDI — safe from any apartment).
pub(super) fn warm_disk_cache_wave_parallel(
    wave: &[LauncherIconMiss],
    rt: &ShellRuntime,
) -> Vec<bool> {
    let mut hits = vec![false; wave.len()];
    if wave.is_empty() || !rt.icon_store.has_launcher_disk_cache() {
        return hits;
    }
    windows_threading::for_each(wave.iter().zip(hits.iter_mut()), |(miss, hit)| {
        *hit = rt.icon_store.try_load_launcher_icon_from_disk_cache(
            &miss.app_id,
            miss.icon_path.as_deref(),
            miss.launch_path.as_deref(),
            miss.aumid.as_deref(),
        );
    });
    hits
}

fn hydrate_session_disk_cache_first(
    mut pending: Vec<LauncherIconMiss>,
    ctx: &HydrationSessionCtx,
) -> Vec<LauncherIconMiss> {
    if pending.is_empty() || !ctx.rt.icon_store.has_launcher_disk_cache() {
        return pending;
    }
    let mut cold_misses = Vec::new();
    while !pending.is_empty() {
        if !ctx.is_active() {
            return Vec::new();
        }
        let vis = ctx.visible_start();
        let win = ctx.visible_window();
        let priority_wave = win
            .saturating_add(6)
            .max(APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS);
        let (wave, _) = take_hydration_wave(
            &mut pending,
            vis,
            win,
            priority_wave,
            APPS_LAUNCHER_DISK_OFFSCREEN_WAVE.max(win),
        );
        let hits = warm_disk_cache_wave_parallel(&wave, &ctx.rt);
        if !ctx.is_active() {
            return Vec::new();
        }
        let mut ready_batch = Vec::new();
        for (miss, hit) in wave.into_iter().zip(hits) {
            if hit {
                if let Some(handle) = session_icon_handle(&ctx.session, &ctx.rt, &miss.app_id) {
                    ready_batch.push((miss.app_id, handle));
                }
            } else {
                cold_misses.push(miss);
            }
        }
        if !ready_batch.is_empty() && ctx.is_active() {
            ctx.rt.update_apps_launcher(move |state| {
                let _ = state.update_app_icon_handles_batch(ready_batch);
            });
        }
    }
    cold_misses
}

/// Hydrates packaged UWP/MSIX Apps Launcher tile icons strictly on the **MTA** thread pool in
/// priority-ordered parallel waves via WinRT `AppDisplayInfo::GetLogo(256)` + squircle bleed.
fn hydrate_uwp_launcher_misses_on_mta(
    mut pending: Vec<LauncherIconMiss>,
    ctx: &HydrationSessionCtx,
) {
    while !pending.is_empty() && ctx.is_active() {
        let (wave, _) = take_hydration_wave(
            &mut pending,
            ctx.visible_start(),
            ctx.visible_window(),
            APPS_LAUNCHER_UWP_PRIORITY_WAVE,
            APPS_LAUNCHER_UWP_OFFSCREEN_WAVE,
        );
        if wave.is_empty() {
            break;
        }
        let mut slots: Vec<(LauncherIconMiss, bool)> =
            wave.into_iter().map(|m| (m, false)).collect();
        crate::os_services::thread_pool::for_each_mut_mta(&mut slots, |(miss, ok)| {
            if !ctx.is_active() {
                return;
            }
            if ctx.rt.icon_store.has_cached_launcher_icon(&miss.app_id) {
                *ok = true;
                return;
            }
            if let Some(aumid) =
                resolve_uwp_aumid(miss.aumid.as_deref(), miss.launch_path.as_deref())
            {
                *ok = ctx
                    .rt
                    .icon_store
                    .cache_launcher_uwp_logo_on_mta(&miss.app_id, &aumid)
                    .is_some();
            }
        });
        if !ctx.is_active() {
            break;
        }
        let mut updates = Vec::new();
        for (miss, ok) in slots {
            if ok && let Some(handle) = session_icon_handle(&ctx.session, &ctx.rt, &miss.app_id) {
                updates.push((miss.app_id, handle));
            }
        }
        if !updates.is_empty() && ctx.is_active() {
            ctx.rt.update_apps_launcher(move |state| {
                let _ = state.update_app_icon_handles_batch(updates);
            });
        }
    }
}

fn dispatch_sta_mta_fallbacks(
    fallbacks: Vec<LauncherIconMiss>,
    ctx: HydrationSessionCtx,
    token: Arc<LauncherHydrationToken>,
) {
    if fallbacks.is_empty() || !ctx.is_active() {
        return;
    }
    crate::os_services::thread_pool::submit_mta(move || {
        let _token = token;
        let mut slots: Vec<(LauncherIconMiss, bool)> =
            fallbacks.into_iter().map(|m| (m, false)).collect();
        crate::os_services::thread_pool::for_each_mut_mta(&mut slots, |(miss, ok)| {
            if !ctx.is_active() {
                return;
            }
            if ctx.rt.icon_store.has_cached_launcher_icon(&miss.app_id) {
                *ok = true;
                return;
            }
            if let Some(aumid) =
                resolve_uwp_aumid(miss.aumid.as_deref(), miss.launch_path.as_deref())
            {
                *ok = ctx
                    .rt
                    .icon_store
                    .cache_launcher_uwp_logo_on_mta(&miss.app_id, &aumid)
                    .is_some();
            }
        });
        if !ctx.is_active() {
            return;
        }
        let mut updates = Vec::new();
        for (miss, ok) in slots {
            if ok && let Some(handle) = session_icon_handle(&ctx.session, &ctx.rt, &miss.app_id) {
                updates.push((miss.app_id, handle));
            }
        }
        if !updates.is_empty() && ctx.is_active() {
            ctx.rt.update_apps_launcher(move |state| {
                let _ = state.update_app_icon_handles_batch(updates);
            });
        }
    });
}

fn run_sta_hydrator_worker(
    pending: Arc<Mutex<Vec<LauncherIconMiss>>>,
    mta_fallbacks: Arc<Mutex<Vec<LauncherIconMiss>>>,
    remaining_workers: Arc<AtomicUsize>,
    ctx: HydrationSessionCtx,
    token: Arc<LauncherHydrationToken>,
) {
    let _com = ComGuard::init_sta();
    let mut ready_batch: Vec<(String, MipmapIconHandle)> = Vec::new();
    let mut last_flush = Instant::now();

    let flush_batch = |batch: &mut Vec<(String, MipmapIconHandle)>, last: &mut Instant| {
        if batch.is_empty() {
            return;
        }
        let updates = std::mem::take(batch);
        ctx.rt.update_apps_launcher(move |state| {
            let _ = state.update_app_icon_handles_batch(updates);
        });
        *last = Instant::now();
    };

    loop {
        if !ctx.is_active() {
            break;
        }
        let popped = {
            let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
            pick_next_hydration_index_with_window(
                &guard,
                ctx.visible_start(),
                ctx.visible_window(),
            )
            .map(|(pos, is_prio)| {
                let item = guard.remove(pos);
                (item, is_prio, guard.is_empty())
            })
        };
        let Some((miss, is_priority, queue_empty)) = popped else {
            break;
        };

        let cached = ctx.rt.icon_store.has_cached_launcher_icon(&miss.app_id)
            || ctx
                .rt
                .icon_store
                .extract_and_cache_launcher_icon_for_paths(
                    &miss.app_id,
                    miss.icon_path.as_deref(),
                    miss.launch_path.as_deref(),
                )
                .is_some();

        if cached {
            if !ctx.is_active() {
                break;
            }
            if let Some(handle) = session_icon_handle(&ctx.session, &ctx.rt, &miss.app_id) {
                ready_batch.push((miss.app_id, handle));
            }
            let should_flush = queue_empty
                || (is_priority
                    && (ready_batch.len() >= 2
                        || last_flush.elapsed() >= Duration::from_millis(20)))
                || ready_batch.len() >= APPS_LAUNCHER_OFFSCREEN_FLUSH_BATCH
                || last_flush.elapsed() >= Duration::from_millis(50);
            if should_flush {
                flush_batch(&mut ready_batch, &mut last_flush);
            }
        } else if miss.aumid.is_some() {
            mta_fallbacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(miss);
        } else {
            shell_win32::log_warn(format!(
                "apps launcher icon unresolved id='{}' icon={:?} launch={:?}",
                miss.app_id, miss.icon_path, miss.launch_path
            ));
        }
    }

    if ctx.is_active() {
        flush_batch(&mut ready_batch, &mut last_flush);
    }

    if remaining_workers.fetch_sub(1, Ordering::AcqRel) == 1 && ctx.is_active() {
        let fallbacks = std::mem::take(&mut *mta_fallbacks.lock().unwrap_or_else(|e| e.into_inner()));
        dispatch_sta_mta_fallbacks(fallbacks, ctx, token);
    }
}

fn spawn_sta_launcher_hydrator_workers(
    sta_misses: Vec<LauncherIconMiss>,
    ctx: HydrationSessionCtx,
    token: Arc<LauncherHydrationToken>,
) {
    if sta_misses.is_empty() {
        return;
    }
    let worker_count = if sta_misses.len() >= APPS_LAUNCHER_STA_PARALLEL_THRESHOLD {
        APPS_LAUNCHER_STA_MAX_WORKERS
    } else {
        1
    };
    let pending = Arc::new(Mutex::new(sta_misses));
    let mta_fallbacks = Arc::new(Mutex::new(Vec::<LauncherIconMiss>::new()));
    let remaining_workers = Arc::new(AtomicUsize::new(worker_count));

    for idx in 0..worker_count {
        let p = Arc::clone(&pending);
        let fb = Arc::clone(&mta_fallbacks);
        let rem = Arc::clone(&remaining_workers);
        let c = ctx.clone();
        let t = Arc::clone(&token);
        let spawned = thread::Builder::new()
            .name(format!("shell-apps-launcher-icons-{idx}"))
            .spawn(move || {
                run_sta_hydrator_worker(p, fb, rem, c, t);
            });
        if spawned.is_err() && remaining_workers.fetch_sub(1, Ordering::AcqRel) == 1 {
            let fallbacks =
                std::mem::take(&mut *mta_fallbacks.lock().unwrap_or_else(|e| e.into_inner()));
            dispatch_sta_mta_fallbacks(fallbacks, ctx.clone(), Arc::clone(&token));
        }
    }
}

/// Runs staged interactive icon hydration:
/// 1. Parallel multi-core `DiskIconCache` warm pass (visible page first, flushed in one batch),
/// 2. Concurrent cold extraction on parallel MTA waves (UWP/MSIX) + 1–2 dedicated STA workers
///    (Win32 shortcuts) pulling from a dynamic page-prioritized queue.
pub(super) fn spawn_staged_launcher_hydration(
    misses: Vec<LauncherIconMiss>,
    ctx: HydrationSessionCtx,
) {
    if misses.is_empty() {
        return;
    }
    let token = Arc::new(ctx.rt.icon_store.enter_launcher_hydration());
    crate::os_services::thread_pool::submit_mta(move || {
        let _token_guard = Arc::clone(&token);
        let cold_misses = hydrate_session_disk_cache_first(misses, &ctx);
        if cold_misses.is_empty() || !ctx.is_active() {
            return;
        }
        let (uwp_misses, sta_misses) = partition_launcher_misses(cold_misses);
        if !sta_misses.is_empty() {
            spawn_sta_launcher_hydrator_workers(sta_misses, ctx.clone(), Arc::clone(&token));
        }
        if !uwp_misses.is_empty() {
            hydrate_uwp_launcher_misses_on_mta(uwp_misses, &ctx);
        }
    });
}
