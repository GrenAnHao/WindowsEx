// Post-Frame-0 low-priority background pre-warming of Apps Launcher tile icons into both
// `UiIconStore::launcher_icons` (CPU mipmap cache, zero VRAM) and persistent `DiskIconCache`.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use shell_win32::{AppsRecentRecord, ComGuard, SpotlightEntry, log_info};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

use crate::os_services::is_process_shutting_down;
use crate::os_services::thread_pool::{
    StaticSingleFlightGuard, for_each_mut_mta, submit_mta, submit_mta_single_flight,
};
use crate::state::{ShellRuntime, UiIconStore, resolve_uwp_aumid, should_load_uwp_logo_on_mta};

use super::hydration::{
    LauncherIconMiss, partition_launcher_misses, warm_disk_cache_wave_parallel,
};

const PREWARM_INDEXER_WAIT_TIMEOUT: Duration = Duration::from_secs(15);
const PREWARM_POLL_INTERVAL: Duration = Duration::from_millis(50);
const PREWARM_YIELD_INTERVAL: Duration = Duration::from_millis(80);
const PREWARM_DISK_CHUNK_SIZE: usize = 48;
const PREWARM_UWP_WAVE_SIZE: usize = 8;
const PREWARM_STA_HELPER_THRESHOLD: usize = 16;

static STARTUP_PREWARM_ARMED: AtomicBool = AtomicBool::new(false);
static STARTUP_PREWARM_RUNNING: AtomicBool = AtomicBool::new(false);
static UWP_PREWARM_BUSY: AtomicBool = AtomicBool::new(false);

#[inline]
fn lower_current_thread_priority() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[inline]
fn should_stop_prewarm(stop_flag: &AtomicBool) -> bool {
    stop_flag.load(Ordering::Acquire) || is_process_shutting_down()
}

fn wait_while_interactive_hydration_active(rt: &ShellRuntime, stop_flag: &AtomicBool) -> bool {
    while rt.icon_store.has_active_launcher_hydration() {
        if should_stop_prewarm(stop_flag) {
            return false;
        }
        thread::sleep(PREWARM_YIELD_INTERVAL);
    }
    !should_stop_prewarm(stop_flag)
}

/// Collects uncached Apps Launcher icon requests in display priority order (recents first, then
/// merged catalog), deduplicated by `app_id`.
pub(super) fn collect_prewarm_misses(
    recents: &[AppsRecentRecord],
    catalog: &[SpotlightEntry],
    store: &UiIconStore,
) -> Vec<LauncherIconMiss> {
    let mut seen = HashSet::with_capacity(recents.len() + catalog.len());
    let mut out = Vec::new();
    for rec in recents {
        if !seen.insert(rec.id.clone()) || store.has_cached_launcher_icon(&rec.id) {
            continue;
        }
        if rec.icon_path.is_some() || rec.launch_path.is_some() || rec.aumid.is_some() {
            out.push(LauncherIconMiss {
                grid_idx: None,
                app_id: rec.id.clone(),
                icon_path: rec.icon_path.clone(),
                launch_path: rec.launch_path.clone(),
                aumid: rec.aumid.clone(),
            });
        }
    }
    for (idx, entry) in catalog.iter().enumerate() {
        if !seen.insert(entry.id.clone()) || store.has_cached_launcher_icon(&entry.id) {
            continue;
        }
        if entry.icon_path.is_some() || entry.launch_path.is_some() || entry.aumid.is_some() {
            out.push(LauncherIconMiss {
                grid_idx: Some(idx),
                app_id: entry.id.clone(),
                icon_path: entry.icon_path.clone(),
                launch_path: entry.launch_path.clone(),
                aumid: entry.aumid.clone(),
            });
        }
    }
    out
}

fn prewarm_disk_cache_pass(
    misses: Vec<LauncherIconMiss>,
    rt: &ShellRuntime,
    stop_flag: &AtomicBool,
) -> (Vec<LauncherIconMiss>, usize) {
    if misses.is_empty() || !rt.icon_store.has_launcher_disk_cache() {
        return (misses, 0);
    }
    let mut cold = Vec::new();
    let mut hits_total = 0usize;
    let mut iter = misses.into_iter();
    loop {
        if !wait_while_interactive_hydration_active(rt, stop_flag) {
            return (Vec::new(), hits_total);
        }
        let chunk: Vec<LauncherIconMiss> = iter.by_ref().take(PREWARM_DISK_CHUNK_SIZE).collect();
        if chunk.is_empty() {
            break;
        }
        let hits = warm_disk_cache_wave_parallel(&chunk, rt);
        for (miss, hit) in chunk.into_iter().zip(hits) {
            if hit {
                hits_total += 1;
            } else {
                cold.push(miss);
            }
        }
    }
    (cold, hits_total)
}

fn prewarm_uwp_cold_misses_on_mta(
    misses: Vec<LauncherIconMiss>,
    rt: &Arc<ShellRuntime>,
    stop_flag: &AtomicBool,
) -> usize {
    let mut warmed = 0usize;
    let mut iter = misses.into_iter();
    loop {
        if !wait_while_interactive_hydration_active(rt, stop_flag) {
            break;
        }
        let wave: Vec<LauncherIconMiss> = iter.by_ref().take(PREWARM_UWP_WAVE_SIZE).collect();
        if wave.is_empty() {
            break;
        }
        let mut slots: Vec<(LauncherIconMiss, bool)> =
            wave.into_iter().map(|m| (m, false)).collect();
        for_each_mut_mta(&mut slots, |(miss, ok)| {
            if should_stop_prewarm(stop_flag) || rt.icon_store.has_cached_launcher_icon(&miss.app_id)
            {
                return;
            }
            if let Some(aumid) =
                resolve_uwp_aumid(miss.aumid.as_deref(), miss.launch_path.as_deref())
            {
                *ok = rt
                    .icon_store
                    .cache_launcher_uwp_logo_on_mta(&miss.app_id, &aumid)
                    .is_some();
            }
        });
        warmed += slots.into_iter().filter(|(_, ok)| *ok).count();
    }
    warmed
}

fn drain_sta_prewarm_queue(
    queue: &Mutex<VecDeque<LauncherIconMiss>>,
    mta_fallbacks: &Mutex<Vec<LauncherIconMiss>>,
    warmed_count: &AtomicUsize,
    rt: &ShellRuntime,
    stop_flag: &AtomicBool,
) {
    let _com = ComGuard::init_sta();
    loop {
        if !wait_while_interactive_hydration_active(rt, stop_flag) {
            break;
        }
        let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        let Some(miss) = next else {
            break;
        };
        if rt.icon_store.has_cached_launcher_icon(&miss.app_id) {
            continue;
        }
        if rt
            .icon_store
            .extract_and_cache_launcher_icon_for_paths(
                &miss.app_id,
                miss.icon_path.as_deref(),
                miss.launch_path.as_deref(),
            )
            .is_some()
        {
            warmed_count.fetch_add(1, Ordering::Relaxed);
        } else if miss.aumid.is_some() {
            mta_fallbacks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(miss);
        }
    }
}

fn prewarm_sta_cold_misses(
    sta_misses: Vec<LauncherIconMiss>,
    rt: &Arc<ShellRuntime>,
    stop_flag: &Arc<AtomicBool>,
) -> usize {
    if sta_misses.is_empty() {
        return 0;
    }
    let spawn_helper = sta_misses.len() >= PREWARM_STA_HELPER_THRESHOLD;
    let queue = Arc::new(Mutex::new(VecDeque::from(sta_misses)));
    let mta_fallbacks = Arc::new(Mutex::new(Vec::<LauncherIconMiss>::new()));
    let warmed_count = Arc::new(AtomicUsize::new(0));

    let helper = if spawn_helper {
        let q = Arc::clone(&queue);
        let fb = Arc::clone(&mta_fallbacks);
        let w = Arc::clone(&warmed_count);
        let rt_h = Arc::clone(rt);
        let stop_h = Arc::clone(stop_flag);
        thread::Builder::new()
            .name("shell-apps-launcher-prewarm-sta".into())
            .spawn(move || {
                lower_current_thread_priority();
                drain_sta_prewarm_queue(&q, &fb, &w, &rt_h, &stop_h);
            })
            .ok()
    } else {
        None
    };

    drain_sta_prewarm_queue(&queue, &mta_fallbacks, &warmed_count, rt, stop_flag);
    if let Some(handle) = helper {
        let _ = handle.join();
    }

    let fallbacks =
        std::mem::take(&mut *mta_fallbacks.lock().unwrap_or_else(|e| e.into_inner()));
    if !fallbacks.is_empty() && !should_stop_prewarm(stop_flag) {
        let rt_fb = Arc::clone(rt);
        let stop_fb = Arc::clone(stop_flag);
        submit_mta(move || {
            let _ = prewarm_uwp_cold_misses_on_mta(fallbacks, &rt_fb, &stop_fb);
        });
    }
    warmed_count.load(Ordering::Relaxed)
}

/// Warms `misses` into `rt.icon_store` (CPU mipmap LRU + persistent `DiskIconCache`):
/// 1. Fast parallel disk-cache pass (zero COM/WinRT),
/// 2. Background MTA UWP extraction + below-normal STA shortcut extraction for cold misses.
pub(super) fn prewarm_launcher_misses_blocking(
    misses: Vec<LauncherIconMiss>,
    rt: &Arc<ShellRuntime>,
    stop_flag: &Arc<AtomicBool>,
) -> usize {
    let (cold_misses, disk_hits) = prewarm_disk_cache_pass(misses, rt, stop_flag);
    if cold_misses.is_empty() || should_stop_prewarm(stop_flag) {
        return disk_hits;
    }
    let (uwp_misses, sta_misses) = partition_launcher_misses(cold_misses);
    if !uwp_misses.is_empty() {
        let rt_uwp = Arc::clone(rt);
        let stop_uwp = Arc::clone(stop_flag);
        submit_mta(move || {
            let _ = prewarm_uwp_cold_misses_on_mta(uwp_misses, &rt_uwp, &stop_uwp);
        });
    }
    let sta_warmed = prewarm_sta_cold_misses(sta_misses, rt, stop_flag);
    disk_hits + sta_warmed
}

/// Starts a single post-Frame-0 below-normal background pre-warmer that waits for
/// `SpotlightIndexer::is_ready()` and populates `UiIconStore::launcher_icons` (plus
/// `DiskIconCache`) so the very first Launchpad open and every page switch render icons immediately.
pub(crate) fn spawn_startup_launcher_icon_prewarm(
    runtime: &Arc<ShellRuntime>,
    stop_flag: &Arc<AtomicBool>,
) {
    if runtime.is_headless || should_stop_prewarm(stop_flag) {
        return;
    }
    let Some(indexer) = runtime.spotlight_indexer.clone() else {
        return;
    };
    STARTUP_PREWARM_ARMED.store(true, Ordering::Release);
    let Some(guard) = StaticSingleFlightGuard::try_acquire(&STARTUP_PREWARM_RUNNING) else {
        return;
    };
    let rt = Arc::clone(runtime);
    let stop = Arc::clone(stop_flag);
    let _ = thread::Builder::new()
        .name("shell-apps-launcher-prewarm".into())
        .spawn(move || {
            let _guard = guard;
            lower_current_thread_priority();
            let deadline = Instant::now() + PREWARM_INDEXER_WAIT_TIMEOUT;
            while !indexer.is_ready() && Instant::now() < deadline {
                if should_stop_prewarm(&stop) {
                    return;
                }
                thread::sleep(PREWARM_POLL_INTERVAL);
            }
            if !indexer.is_ready() || should_stop_prewarm(&stop) {
                return;
            }
            let started = Instant::now();
            let recents = rt.apps_recent_records();
            let catalog = rt.merged_launcher_catalog(indexer.list_launcher_apps_snapshot());
            let misses = collect_prewarm_misses(&recents, &catalog, &rt.icon_store);
            let total = misses.len();
            if total == 0 {
                return;
            }
            let warmed = prewarm_launcher_misses_blocking(misses, &rt, &stop);
            log_info(format!(
                "apps launcher icon prewarm: warmed {warmed}/{total} icons in {} ms",
                started.elapsed().as_millis()
            ));
        });
}

/// Pre-warms newly discovered UWP/MSIX Launchpad icons when `OsServiceEvent::UwpAppsDiscovered`
/// arrives after `SpotlightIndexer` is already ready.
pub(crate) fn prewarm_discovered_uwp_launcher_icons(runtime: &Arc<ShellRuntime>) {
    if runtime.is_headless
        || !STARTUP_PREWARM_ARMED.load(Ordering::Acquire)
        || is_process_shutting_down()
    {
        return;
    }
    let Some(indexer) = runtime.spotlight_indexer.clone() else {
        return;
    };
    if !indexer.is_ready() {
        return;
    }
    let rt = Arc::clone(runtime);
    let _ = submit_mta_single_flight(&UWP_PREWARM_BUSY, move || {
        let catalog = rt.merged_launcher_catalog(indexer.list_launcher_apps_snapshot());
        let uwp_misses: Vec<LauncherIconMiss> = catalog
            .into_iter()
            .enumerate()
            .filter(|(_, e)| {
                should_load_uwp_logo_on_mta(
                    e.aumid.as_deref(),
                    e.icon_path.as_deref(),
                    e.launch_path.as_deref(),
                ) && !rt.icon_store.has_cached_launcher_icon(&e.id)
            })
            .map(|(idx, e)| LauncherIconMiss {
                grid_idx: Some(idx),
                app_id: e.id,
                icon_path: e.icon_path,
                launch_path: e.launch_path,
                aumid: e.aumid,
            })
            .collect();
        if uwp_misses.is_empty() {
            return;
        }
        let no_stop = AtomicBool::new(false);
        let (cold, _) = prewarm_disk_cache_pass(uwp_misses, &rt, &no_stop);
        if !cold.is_empty() {
            let _ = prewarm_uwp_cold_misses_on_mta(cold, &rt, &no_stop);
        }
    });
}
