// Page- and viewport-prioritized disk-cache + parallel STA/MTA icon hydration for the Apps
// Launcher grid, fullscreen Launchpad pages, and recents strip.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use shell_ui::{APPS_LAUNCHER_GRID_COLUMNS, MipmapIconHandle};
use shell_win32::ComGuard;

use crate::os_services::is_process_shutting_down;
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
            && !self.rt.is_shell_quitting()
            && !is_process_shutting_down()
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

/// Pops all currently prioritized items (recents + active visible page/viewport) in display order
/// while leaving offscreen pages untouched in `pending`.
pub(super) fn take_priority_hydration_items(
    pending: &mut Vec<LauncherIconMiss>,
    visible_start: usize,
    window_items: usize,
) -> Vec<LauncherIconMiss> {
    let mut out = Vec::new();
    while let Some((pos, true)) =
        pick_next_hydration_index_with_window(pending, visible_start, window_items)
    {
        out.push(pending.remove(pos));
    }
    out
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
/// zero WinRT, zero GDI). Returns a per-item boolean vector indicating cache hits.
pub(super) fn warm_disk_cache_wave_parallel(
    wave: &[LauncherIconMiss],
    rt: &ShellRuntime,
) -> Vec<bool> {
    if wave.is_empty() || !rt.icon_store.has_launcher_disk_cache() {
        return vec![false; wave.len()];
    }
    let mut hits = vec![false; wave.len()];
    windows_threading::for_each(0..wave.len(), |idx| {
        let miss = &wave[idx];
        let hit = rt.icon_store.try_load_launcher_icon_from_disk_cache(
            &miss.app_id,
            miss.icon_path.as_deref(),
            miss.launch_path.as_deref(),
            miss.aumid.as_deref(),
        );
        // SAFETY: `windows_threading::for_each` visits each unique `idx` in `0..wave.len()`
        // exactly once across worker threads; `hits` is not reallocated during the call.
        unsafe {
            *hits.as_ptr().add(idx).cast_mut() = hit;
        }
    });
    hits
}

fn warm_disk_wave_and_flush(
    wave: Vec<LauncherIconMiss>,
    ctx: &HydrationSessionCtx,
    cold_out: &mut Vec<LauncherIconMiss>,
) {
    if wave.is_empty() || !ctx.is_active() {
        return;
    }
    let hits = warm_disk_cache_wave_parallel(&wave, &ctx.rt);
    if !ctx.is_active() {
        return;
    }
    let mut ready_batch = Vec::new();
    for (miss, hit) in wave.into_iter().zip(hits) {
        if hit {
            if let Some(handle) = session_icon_handle(&ctx.session, &ctx.rt, &miss.app_id) {
                ready_batch.push((miss.app_id, handle));
            }
        } else {
            cold_out.push(miss);
        }
    }
    if !ready_batch.is_empty() && ctx.is_active() {
        ctx.rt.update_apps_launcher(move |state| {
            let _ = state.update_app_icon_handles_batch(ready_batch);
        });
    }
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
        let _token_guard = token;
        let mut slots: Vec<(LauncherIconMiss, bool)> =
            fallbacks.into_iter().map(|m| (m, false)).collect();
        crate::os_services::thread_pool::for_each_mut_mta(&mut slots, |(miss, ok)| {
            if !ctx.is_active() {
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

struct StaQueueState {
    pending: Vec<LauncherIconMiss>,
    closed: bool,
}

/// Reusable 1–2 worker dedicated STA pool for one hydration session so visible-page cold shortcuts
/// begin extracting immediately while offscreen pages continue warming from `DiskIconCache`.
struct StaHydrationPool {
    queue: Arc<(Mutex<StaQueueState>, Condvar)>,
    mta_fallbacks: Arc<Mutex<Vec<LauncherIconMiss>>>,
    remaining_workers: Arc<AtomicUsize>,
    spawned_workers: usize,
    ctx: HydrationSessionCtx,
    token: Arc<LauncherHydrationToken>,
}

impl StaHydrationPool {
    fn new(ctx: HydrationSessionCtx, token: Arc<LauncherHydrationToken>) -> Self {
        Self {
            queue: Arc::new((
                Mutex::new(StaQueueState {
                    pending: Vec::new(),
                    closed: false,
                }),
                Condvar::new(),
            )),
            mta_fallbacks: Arc::new(Mutex::new(Vec::new())),
            // Hold 1 count for the producer until `Drop` closes the queue.
            remaining_workers: Arc::new(AtomicUsize::new(1)),
            spawned_workers: 0,
            ctx,
            token,
        }
    }

    fn push_and_ensure_workers(&mut self, items: Vec<LauncherIconMiss>) {
        if items.is_empty() || !self.ctx.is_active() {
            return;
        }
        let (lock, cv) = &*self.queue;
        let queued_len = {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.pending.extend(items);
            guard.pending.len()
        };
        cv.notify_all();

        let desired = if queued_len >= APPS_LAUNCHER_STA_PARALLEL_THRESHOLD {
            APPS_LAUNCHER_STA_MAX_WORKERS
        } else {
            1
        };
        while self.spawned_workers < desired {
            let idx = self.spawned_workers;
            self.spawned_workers += 1;
            self.remaining_workers.fetch_add(1, Ordering::AcqRel);
            let q = Arc::clone(&self.queue);
            let fb = Arc::clone(&self.mta_fallbacks);
            let rem = Arc::clone(&self.remaining_workers);
            let c = self.ctx.clone();
            let t = Arc::clone(&self.token);
            let spawned = thread::Builder::new()
                .name(format!("shell-apps-launcher-icons-{idx}"))
                .spawn(move || {
                    run_sta_hydrator_worker(q, fb, rem, c, t);
                });
            if spawned.is_err() {
                self.remaining_workers.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }
}

impl Drop for StaHydrationPool {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.closed = true;
        }
        cv.notify_all();
        if self.remaining_workers.fetch_sub(1, Ordering::AcqRel) == 1 && self.ctx.is_active() {
            let fallbacks = std::mem::take(
                &mut *self.mta_fallbacks.lock().unwrap_or_else(|e| e.into_inner()),
            );
            dispatch_sta_mta_fallbacks(fallbacks, self.ctx.clone(), Arc::clone(&self.token));
        }
    }
}

fn flush_sta_batch(
    batch: &mut Vec<(String, MipmapIconHandle)>,
    last_flush: &mut Instant,
    rt: &ShellRuntime,
) {
    if batch.is_empty() {
        return;
    }
    let updates = std::mem::take(batch);
    rt.update_apps_launcher(move |state| {
        let _ = state.update_app_icon_handles_batch(updates);
    });
    *last_flush = Instant::now();
}

fn pop_next_sta_miss(
    queue: &(Mutex<StaQueueState>, Condvar),
    ctx: &HydrationSessionCtx,
    ready_batch: &mut Vec<(String, MipmapIconHandle)>,
    last_flush: &mut Instant,
) -> Option<(LauncherIconMiss, bool, bool)> {
    let (lock, cv) = queue;
    loop {
        if !ctx.is_active() {
            return None;
        }
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((pos, is_prio)) = pick_next_hydration_index_with_window(
            &guard.pending,
            ctx.visible_start(),
            ctx.visible_window(),
        ) {
            let item = guard.pending.remove(pos);
            return Some((item, is_prio, guard.pending.is_empty()));
        }
        if guard.closed {
            return None;
        }
        if !ready_batch.is_empty() {
            drop(guard);
            flush_sta_batch(ready_batch, last_flush, &ctx.rt);
            continue;
        }
        let _ = cv
            .wait_timeout(guard, Duration::from_millis(50))
            .unwrap_or_else(|e| e.into_inner());
    }
}

fn run_sta_hydrator_worker(
    queue: Arc<(Mutex<StaQueueState>, Condvar)>,
    mta_fallbacks: Arc<Mutex<Vec<LauncherIconMiss>>>,
    remaining_workers: Arc<AtomicUsize>,
    ctx: HydrationSessionCtx,
    token: Arc<LauncherHydrationToken>,
) {
    let _com = ComGuard::init_sta();
    let mut ready_batch: Vec<(String, MipmapIconHandle)> = Vec::new();
    let mut last_flush = Instant::now();

    while let Some((miss, is_priority, queue_empty)) =
        pop_next_sta_miss(&queue, &ctx, &mut ready_batch, &mut last_flush)
    {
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
                flush_sta_batch(&mut ready_batch, &mut last_flush, &ctx.rt);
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
        flush_sta_batch(&mut ready_batch, &mut last_flush, &ctx.rt);
    }

    if remaining_workers.fetch_sub(1, Ordering::AcqRel) == 1 && ctx.is_active() {
        let fallbacks =
            std::mem::take(&mut *mta_fallbacks.lock().unwrap_or_else(|e| e.into_inner()));
        dispatch_sta_mta_fallbacks(fallbacks, ctx, token);
    }
}

fn dispatch_priority_uwp_on_mta(
    uwp_misses: Vec<LauncherIconMiss>,
    ctx: &HydrationSessionCtx,
    token: &Arc<LauncherHydrationToken>,
) {
    if uwp_misses.is_empty() || !ctx.is_active() {
        return;
    }
    let ctx_uwp = ctx.clone();
    let tok_uwp = Arc::clone(token);
    crate::os_services::thread_pool::submit_mta(move || {
        let _tok = tok_uwp;
        hydrate_uwp_launcher_misses_on_mta(uwp_misses, &ctx_uwp);
    });
}

/// Runs staged interactive icon hydration without visible-page priority inversion:
/// 1. Parallel multi-core `DiskIconCache` warm pass on recents + active visible page, flushed in
///    one UI batch, with immediate STA/MTA cold extraction for any visible-page misses;
/// 2. Parallel offscreen `DiskIconCache` warm waves (next page -> prev page -> rest, dynamically
///    reacting if the user flips pages) concurrently with visible-page cold extraction;
/// 3. Remaining offscreen cold extraction fed into the same bounded 1–2 STA worker pool + MTA waves.
pub(super) fn spawn_staged_launcher_hydration(
    mut misses: Vec<LauncherIconMiss>,
    ctx: HydrationSessionCtx,
) {
    if misses.is_empty() || !ctx.is_active() {
        return;
    }
    let token = Arc::new(ctx.rt.icon_store.enter_launcher_hydration());
    crate::os_services::thread_pool::submit_mta(move || {
        let _token_guard = Arc::clone(&token);
        let mut sta_pool = StaHydrationPool::new(ctx.clone(), Arc::clone(&token));

        if !ctx.rt.icon_store.has_launcher_disk_cache() {
            let (uwp_misses, sta_misses) = partition_launcher_misses(misses);
            sta_pool.push_and_ensure_workers(sta_misses);
            drop(sta_pool);
            if !uwp_misses.is_empty() {
                hydrate_uwp_launcher_misses_on_mta(uwp_misses, &ctx);
            }
            return;
        }

        // Phase 1: Visible page + recents disk-cache pass -> immediate cold extraction for misses.
        let prio_items =
            take_priority_hydration_items(&mut misses, ctx.visible_start(), ctx.visible_window());
        let mut prio_cold = Vec::new();
        warm_disk_wave_and_flush(prio_items, &ctx, &mut prio_cold);
        if !ctx.is_active() {
            return;
        }
        if !prio_cold.is_empty() {
            let (prio_uwp, prio_sta) = partition_launcher_misses(prio_cold);
            sta_pool.push_and_ensure_workers(prio_sta);
            dispatch_priority_uwp_on_mta(prio_uwp, &ctx, &token);
        }

        // Phase 2: Offscreen disk-cache lookahead (reacts immediately if the user flips pages).
        let mut offscreen_cold = Vec::new();
        while !misses.is_empty() && ctx.is_active() {
            let vis = ctx.visible_start();
            let win = ctx.visible_window();
            let prio_max = win
                .saturating_add(6)
                .max(APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS);
            let (wave, is_prio) = take_hydration_wave(
                &mut misses,
                vis,
                win,
                prio_max,
                APPS_LAUNCHER_DISK_OFFSCREEN_WAVE.max(win),
            );
            let cold_before = offscreen_cold.len();
            warm_disk_wave_and_flush(wave, &ctx, &mut offscreen_cold);
            if is_prio && offscreen_cold.len() > cold_before && ctx.is_active() {
                let newly_cold = offscreen_cold.split_off(cold_before);
                let (new_uwp, new_sta) = partition_launcher_misses(newly_cold);
                sta_pool.push_and_ensure_workers(new_sta);
                dispatch_priority_uwp_on_mta(new_uwp, &ctx, &token);
            }
        }
        if !ctx.is_active() {
            return;
        }

        // Phase 3: Feed remaining offscreen cold misses into the STA pool & run MTA UWP waves.
        let (off_uwp, off_sta) = partition_launcher_misses(offscreen_cold);
        sta_pool.push_and_ensure_workers(off_sta);
        drop(sta_pool);
        if !off_uwp.is_empty() {
            hydrate_uwp_launcher_misses_on_mta(off_uwp, &ctx);
        }
    });
}
