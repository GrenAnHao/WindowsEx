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
static PREWARM_STOP_FLAG: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// Capacity-bounded Apps Launcher icon pre-warming plan keeping recents and initial pages
/// resident in RAM LRU even when the installed catalog exceeds `APPS_LAUNCHER_ICON_CACHE_CAPACITY`.
pub(super) struct PrewarmPlan {
    pub(super) misses: Vec<LauncherIconMiss>,
    pub(super) priority_ids: Vec<String>,
}

#[inline]
fn lower_current_thread_priority() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[inline]
fn should_stop_prewarm(rt: &ShellRuntime, stop_flag: &AtomicBool) -> bool {
    stop_flag.load(Ordering::Acquire) || rt.is_shell_quitting() || is_process_shutting_down()
}

fn resolve_prewarm_stop_flag(runtime: &ShellRuntime) -> Arc<AtomicBool> {
    if let Some(flag) = PREWARM_STOP_FLAG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return flag;
    }
    runtime
        .workarea_stop_flag()
        .unwrap_or_else(|| Arc::new(AtomicBool::new(false)))
}

fn wait_while_interactive_hydration_active(rt: &ShellRuntime, stop_flag: &AtomicBool) -> bool {
    while rt.icon_store.has_active_launcher_hydration() {
        if should_stop_prewarm(rt, stop_flag) {
            return false;
        }
        thread::sleep(PREWARM_YIELD_INTERVAL);
    }
    !should_stop_prewarm(rt, stop_flag)
}

/// Collects uncached Apps Launcher icon requests in display priority order (recents first, then
/// merged catalog), deduplicated by `app_id` and bounded to `store.launcher_icon_cache_capacity()`
/// so large catalogs (>512 apps) never evict recents or Page 1 from RAM LRU.
pub(super) fn collect_prewarm_plan(
    recents: &[AppsRecentRecord],
    catalog: &[SpotlightEntry],
    store: &UiIconStore,
) -> PrewarmPlan {
    let ram_cap = store.launcher_icon_cache_capacity().max(1);
    let hint = ram_cap.min(recents.len().saturating_add(catalog.len()));
    let mut seen = HashSet::with_capacity(hint);
    let mut misses = Vec::new();
    let mut priority_ids = Vec::with_capacity(hint);

    for rec in recents {
        if priority_ids.len() >= ram_cap {
            break;
        }
        if rec.icon_path.is_none() && rec.launch_path.is_none() && rec.aumid.is_none() {
            continue;
        }
        if !seen.insert(rec.id.clone()) {
            continue;
        }
        priority_ids.push(rec.id.clone());
        if !store.has_cached_launcher_icon(&rec.id) {
            misses.push(LauncherIconMiss {
                grid_idx: None,
                app_id: rec.id.clone(),
                icon_path: rec.icon_path.clone(),
                launch_path: rec.launch_path.clone(),
                aumid: rec.aumid.clone(),
            });
        }
    }
    for (idx, entry) in catalog.iter().enumerate() {
        if priority_ids.len() >= ram_cap {
            break;
        }
        if entry.icon_path.is_none() && entry.launch_path.is_none() && entry.aumid.is_none() {
            continue;
        }
        if !seen.insert(entry.id.clone()) {
            continue;
        }
        priority_ids.push(entry.id.clone());
        if !store.has_cached_launcher_icon(&entry.id) {
            misses.push(LauncherIconMiss {
                grid_idx: Some(idx),
                app_id: entry.id.clone(),
                icon_path: entry.icon_path.clone(),
                launch_path: entry.launch_path.clone(),
                aumid: entry.aumid.clone(),
            });
        }
    }
    PrewarmPlan {
        misses,
        priority_ids,
    }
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
            if should_stop_prewarm(rt, stop_flag)
                || rt.icon_store.has_cached_launcher_icon(&miss.app_id)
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
    priority_ids: &Arc<[String]>,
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
    if !fallbacks.is_empty() && !should_stop_prewarm(rt, stop_flag) {
        let rt_fb = Arc::clone(rt);
        let stop_fb = Arc::clone(stop_flag);
        let prio_fb = Arc::clone(priority_ids);
        submit_mta(move || {
            let _ = prewarm_uwp_cold_misses_on_mta(fallbacks, &rt_fb, &stop_fb);
            rt_fb.icon_store.promote_launcher_icons_priority(&prio_fb);
        });
    }
    warmed_count.load(Ordering::Relaxed)
}

/// Warms `plan.misses` into `rt.icon_store` (CPU mipmap LRU + persistent `DiskIconCache`) and
/// promotes `plan.priority_ids` in LRU recency order so recents & Page 1 never get evicted:
/// 1. Fast parallel disk-cache pass (zero COM/WinRT),
/// 2. Background MTA UWP extraction + below-normal STA shortcut extraction for cold misses.
pub(super) fn prewarm_launcher_plan_blocking(
    plan: PrewarmPlan,
    rt: &Arc<ShellRuntime>,
    stop_flag: &Arc<AtomicBool>,
) -> usize {
    let PrewarmPlan {
        misses,
        priority_ids,
    } = plan;
    let priority_ids: Arc<[String]> = Arc::from(priority_ids);
    rt.icon_store.promote_launcher_icons_priority(&priority_ids);

    let (cold_misses, disk_hits) = prewarm_disk_cache_pass(misses, rt, stop_flag);
    if cold_misses.is_empty() || should_stop_prewarm(rt, stop_flag) {
        rt.icon_store.promote_launcher_icons_priority(&priority_ids);
        return disk_hits;
    }
    let (uwp_misses, sta_misses) = partition_launcher_misses(cold_misses);
    if !uwp_misses.is_empty() {
        let rt_uwp = Arc::clone(rt);
        let stop_uwp = Arc::clone(stop_flag);
        let prio_uwp = Arc::clone(&priority_ids);
        submit_mta(move || {
            let _ = prewarm_uwp_cold_misses_on_mta(uwp_misses, &rt_uwp, &stop_uwp);
            rt_uwp.icon_store.promote_launcher_icons_priority(&prio_uwp);
        });
    }
    let sta_warmed = prewarm_sta_cold_misses(sta_misses, rt, stop_flag, &priority_ids);
    rt.icon_store.promote_launcher_icons_priority(&priority_ids);
    disk_hits + sta_warmed
}

/// Starts a single post-Frame-0 below-normal background pre-warmer that waits for
/// `SpotlightIndexer::is_ready()` and populates `UiIconStore::launcher_icons` (plus
/// `DiskIconCache`) so the very first Launchpad open and every page switch render icons immediately.
pub(crate) fn spawn_startup_launcher_icon_prewarm(
    runtime: &Arc<ShellRuntime>,
    stop_flag: &Arc<AtomicBool>,
) {
    if runtime.is_headless || should_stop_prewarm(runtime, stop_flag) {
        return;
    }
    let Some(indexer) = runtime.spotlight_indexer.clone() else {
        return;
    };
    *PREWARM_STOP_FLAG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(stop_flag));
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
                if should_stop_prewarm(&rt, &stop) {
                    return;
                }
                thread::sleep(PREWARM_POLL_INTERVAL);
            }
            if !indexer.is_ready() || should_stop_prewarm(&rt, &stop) {
                return;
            }
            let started = Instant::now();
            let recents = rt.apps_recent_records();
            let catalog = rt.merged_launcher_catalog(indexer.list_launcher_apps_snapshot());
            let plan = collect_prewarm_plan(&recents, &catalog, &rt.icon_store);
            let total = plan.misses.len();
            if total == 0 {
                return;
            }
            let warmed = prewarm_launcher_plan_blocking(plan, &rt, &stop);
            log_info(format!(
                "apps launcher icon prewarm: warmed {warmed}/{total} icons in {} ms",
                started.elapsed().as_millis()
            ));
        });
}

/// Pre-warms newly discovered UWP/MSIX Launchpad icons when `OsServiceEvent::UwpAppsDiscovered`
/// arrives after `SpotlightIndexer` is already ready, honoring shutdown cancellation and RAM LRU
/// capacity priority.
pub(crate) fn prewarm_discovered_uwp_launcher_icons(runtime: &Arc<ShellRuntime>) {
    if runtime.is_headless || !STARTUP_PREWARM_ARMED.load(Ordering::Acquire) {
        return;
    }
    let stop = resolve_prewarm_stop_flag(runtime);
    if should_stop_prewarm(runtime, &stop) {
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
        if should_stop_prewarm(&rt, &stop) {
            return;
        }
        let recents = rt.apps_recent_records();
        let catalog = rt.merged_launcher_catalog(indexer.list_launcher_apps_snapshot());
        let plan = collect_prewarm_plan(&recents, &catalog, &rt.icon_store);
        let uwp_misses: Vec<LauncherIconMiss> = plan
            .misses
            .into_iter()
            .filter(|m| {
                should_load_uwp_logo_on_mta(
                    m.aumid.as_deref(),
                    m.icon_path.as_deref(),
                    m.launch_path.as_deref(),
                )
            })
            .collect();
        if uwp_misses.is_empty() {
            return;
        }
        rt.icon_store
            .promote_launcher_icons_priority(&plan.priority_ids);
        let (cold, _) = prewarm_disk_cache_pass(uwp_misses, &rt, &stop);
        if !cold.is_empty() && !should_stop_prewarm(&rt, &stop) {
            let _ = prewarm_uwp_cold_misses_on_mta(cold, &rt, &stop);
        }
        rt.icon_store
            .promote_launcher_icons_priority(&plan.priority_ids);
    });
}
