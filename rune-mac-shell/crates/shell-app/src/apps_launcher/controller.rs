// `AppsLauncherController` state, open/close/query/launch/pin orchestration, and callbacks.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{FocusDismissSubclass, HostBackdropController, MenuSurfaceSubclass};
use shell_ui::{
    AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem, AppsLauncherState,
    POPOVER_SHADOW_MARGIN_DIP, UiLocale,
};
use shell_win32::{
    AppCategory, AppsRecentRecord, MonitorMetrics, PinnedShortcut, SpotlightEntry,
    allow_set_foreground_window_any, log_warn,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};

use crate::popovers::PopoverController;
use crate::state::{ShellRuntime, resolve_uwp_aumid};
use crate::watchdog::{UiStage, enter_ui_stage};

use super::catalog::{
    SessionIconHandles, build_apps_launcher_items_cached_only,
    build_recent_launcher_items_cached_only, clear_closed_launcher_state, filter_apps_for_launcher,
    resolve_pinned_launcher_item_ids,
};
use super::hydration::{
    LauncherIconMiss, hydrate_launcher_misses_on_sta, hydrate_uwp_launcher_misses_on_mta,
    partition_launcher_misses,
};
use super::window::begin_open_latency_trace;

/// Live Win32 compositor, focus-dismiss subclass, and catalog/icon coordinator for the dedicated
/// focusable `"apps_launcher"` Rune window.
pub struct AppsLauncherController {
    pub(super) window_handle: Option<WindowHandle>,
    pub(super) hwnd: isize,
    pub(super) dpi_scale: f32,
    pub(super) surface_subclass: Option<MenuSurfaceSubclass>,
    pub(super) backdrop: Option<HostBackdropController>,
    pub(super) focus_subclass: Option<FocusDismissSubclass>,
    pub(super) is_open: bool,
    pub(super) closing: bool,
    pub(super) is_open_flag: Arc<AtomicBool>,
    pub(super) reduce_transparency: bool,
    pub(super) query_gen: Arc<AtomicU64>,
    pub(super) visible_start_idx: Arc<AtomicUsize>,
    pub(super) release_on_close: bool,
    pub(super) pending_open: bool,
    pub(super) fullscreen: bool,
    pub(super) target_monitor: Option<MonitorMetrics>,
    pub(super) catalog: Vec<SpotlightEntry>,
    pub(super) last_ranked_entries: Vec<SpotlightEntry>,
    pub(super) self_weak: Option<Weak<Mutex<Self>>>,
    pub(super) last_query: String,
    pub(super) last_category: AppsLauncherCategory,
    pub(super) session_icons: SessionIconHandles,
}

impl AppsLauncherController {
    pub fn new(release_on_close: bool) -> Self {
        Self {
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            surface_subclass: None,
            backdrop: None,
            focus_subclass: None,
            is_open: false,
            closing: false,
            is_open_flag: Arc::new(AtomicBool::new(false)),
            reduce_transparency: false,
            query_gen: Arc::new(AtomicU64::new(0)),
            visible_start_idx: Arc::new(AtomicUsize::new(0)),
            release_on_close,
            pending_open: false,
            fullscreen: false,
            target_monitor: None,
            catalog: Vec::new(),
            last_ranked_entries: Vec::new(),
            self_weak: None,
            last_query: String::new(),
            last_category: AppsLauncherCategory::All,
            session_icons: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Clones the Rune `WindowHandle` and raw HWND for UI-thread scale resynchronization.
    pub(crate) fn window_handle_and_hwnd(&self) -> (Option<WindowHandle>, isize) {
        (self.window_handle.clone(), self.hwnd)
    }

    /// Returns a lock-free atomic handle updated by the UI when scrolling changes the first
    /// visible grid index, letting the background STA hydrator jump straight to the visible rows.
    pub(crate) fn visible_start_handle(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.visible_start_idx)
    }

    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub(super) fn set_open_state(&mut self, open: bool) {
        self.is_open = open;
        self.is_open_flag.store(open, Ordering::Release);
    }

    pub(super) fn resolved_monitor(&self, runtime: &ShellRuntime) -> MonitorMetrics {
        self.target_monitor
            .unwrap_or_else(|| runtime.current_dock_monitor_metrics())
    }

    /// Toggles Apps Launcher open or closed on `monitor` (defaults to primary display).
    pub fn toggle(
        &mut self,
        monitor: Option<MonitorMetrics>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        if self.is_open {
            self.close(runtime);
        } else {
            self.open(monitor, runtime, popovers);
        }
    }

    /// Opens Apps Launcher on `monitor`, populating immediately from the in-memory `SpotlightIndexer`
    /// snapshot (zero disk scan) and spawning a bounded background icon hydration batch.
    pub fn open(
        &mut self,
        monitor: Option<MonitorMetrics>,
        runtime: &Arc<ShellRuntime>,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 && !self.release_on_close {
            return;
        }
        let open_started = Instant::now();
        let resuming_from_close = self.closing && self.hwnd != 0;
        self.closing = false;
        if let Ok(mut pop) = popovers.lock() {
            pop.close(runtime);
        }

        self.target_monitor = monitor;
        self.last_query.clear();
        self.last_category = AppsLauncherCategory::All;
        self.visible_start_idx.store(0, Ordering::Release);

        runtime.ensure_uwp_discovery_started();
        let (catalog, waiting_for_initial_scan) = runtime
            .spotlight_indexer
            .as_ref()
            .map(|idx| {
                idx.ensure_scan_started();
                let raw_snap = idx.list_launcher_apps_snapshot();
                let waiting = raw_snap.is_empty() && !idx.is_ready();
                let merged = runtime.merged_launcher_catalog(raw_snap);
                (merged, waiting)
            })
            .unwrap_or_else(|| (runtime.merged_launcher_catalog(Vec::new()), false));
        self.catalog = catalog.clone();
        self.last_ranked_entries = catalog.clone();
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);

        let pinned_ids = runtime.pinned_app_id_set();
        let recents = runtime.apps_recent_records();
        let (recent_ui_items, mut misses) = build_recent_launcher_items_cached_only(
            &recents,
            &catalog,
            &pinned_ids,
            runtime,
            &self.session_icons,
        );
        let recent_miss_ids: HashSet<String> = misses.iter().map(|m| m.app_id.clone()).collect();
        let (all_ui_items, grid_misses) = build_apps_launcher_items_cached_only(
            &catalog,
            &pinned_ids,
            runtime,
            &self.session_icons,
        );
        misses.extend(
            grid_misses
                .into_iter()
                .filter(|m| !recent_miss_ids.contains(&m.app_id)),
        );

        let locale = runtime.locale();
        let cfg = runtime.current_motion_config();
        let rm = runtime.effective_reduce_motion();
        let rt_flag = runtime.effective_reduce_transparency();
        let backdrop_disabled = runtime.effective_backdrop_disabled();
        let ui_glass =
            crate::state::win32_to_ui_glass_style(runtime.effective_glass_effect_style());
        let refraction_strength = runtime.glass_refraction_strength();
        let fullscreen = runtime.launchpad_fullscreen();
        let grid_cols = runtime.launchpad_columns() as u8;
        let grid_rows = runtime.launchpad_rows() as u8;
        let mon = self.resolved_monitor(runtime);
        let mon_scale = mon.scale.max(0.5);
        let viewport_dip = (
            (mon.size_phys.0 as f32) / mon_scale,
            (mon.size_phys.1 as f32) / mon_scale,
        );
        let is_headless = runtime.is_headless;
        let dark = runtime.effective_dark_theme();
        self.reduce_transparency = backdrop_disabled;
        self.fullscreen = fullscreen;
        if let (Some(bd), Some(style)) = (
            self.backdrop.as_mut(),
            runtime.resolved_backdrop_style(shell_compositor::BackdropStyle::popover()),
        ) {
            let _ = bd.set_style(style);
        }
        let shadow_margin = if fullscreen || !self.release_on_close {
            0.0
        } else {
            POPOVER_SHADOW_MARGIN_DIP
        };
        runtime.update_apps_launcher(move |state| {
            state.set_locale(locale);
            if !is_headless {
                state.dark = dark;
            }
            state.set_motion_config(cfg);
            state.set_reduce_motion(rm);
            state.set_reduce_transparency(rt_flag);
            state.set_glass_effect_style(ui_glass);
            state.set_glass_refraction_strength(refraction_strength);
            state.set_fullscreen_launchpad(fullscreen);
            state.set_viewport_size_dip(viewport_dip.0, viewport_dip.1);
            state.set_launchpad_grid(grid_cols, grid_rows);
            state.set_shadow_margin_dip(shadow_margin);
            if resuming_from_close {
                state.resume_open_from_closing();
            } else {
                state.reset_for_open();
            }
            state.set_all_apps(all_ui_items);
            state.set_recent_apps(recent_ui_items);
        });

        self.show_or_request_open(runtime, resuming_from_close);
        if waiting_for_initial_scan {
            self.spawn_deferred_catalog_ready_hydrator(expected_gen, runtime);
        } else {
            self.spawn_icon_hydrator(misses, expected_gen, runtime);
        }
        begin_open_latency_trace(open_started);
    }

    /// Refreshes displayed locale when `UiLocale` switches globally.
    #[allow(dead_code)]
    pub fn refresh_locale(&mut self, locale: UiLocale, runtime: &Arc<ShellRuntime>) {
        if !self.is_open {
            runtime.update_apps_launcher(move |state| {
                state.set_locale(locale);
            });
            return;
        }
        let query = self.last_query.clone();
        let cat = self.last_category;
        self.apply_query_or_category(&query, cat, runtime);
        runtime.update_apps_launcher(move |state| {
            state.set_locale(locale);
        });
    }

    fn apply_query_or_category_inner(
        &mut self,
        query: &str,
        category: AppsLauncherCategory,
        runtime: &Arc<ShellRuntime>,
    ) -> Vec<AppsLauncherItem> {
        self.last_query = query.to_string();
        self.last_category = category;
        self.visible_start_idx.store(0, Ordering::Release);
        let expected_gen = self.query_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        let is_zh = runtime.is_zh();
        let ranked = filter_apps_for_launcher(runtime, &self.catalog, query, category, is_zh);
        self.last_ranked_entries = ranked.clone();
        if query.trim().is_empty() && category == AppsLauncherCategory::All && !ranked.is_empty() {
            self.catalog = ranked.clone();
        }
        let pinned_ids = runtime.pinned_app_id_set();
        let (ui_items, misses) = build_apps_launcher_items_cached_only(
            &ranked,
            &pinned_ids,
            runtime,
            &self.session_icons,
        );
        self.spawn_icon_hydrator(misses, expected_gen, runtime);
        ui_items
    }

    /// Synchronous query/category filter used inline inside `on_query_or_category_change_sync` so
    /// typing + immediate `Enter` always sees the newly filtered list and `last_ranked_entries`.
    pub fn apply_query_or_category_sync(
        &mut self,
        query: &str,
        category: AppsLauncherCategory,
        runtime: &Arc<ShellRuntime>,
    ) -> Vec<AppsLauncherItem> {
        self.apply_query_or_category_inner(query, category, runtime)
    }

    /// Updates filtered grid results using `SpotlightIndexer::search_apps_localized` (passing
    /// `AppCategory::All` whenever `!query.trim().is_empty()` per Batch 3 spec).
    pub fn apply_query_or_category(
        &mut self,
        query: &str,
        category: AppsLauncherCategory,
        runtime: &Arc<ShellRuntime>,
    ) {
        let ui_items = self.apply_query_or_category_inner(query, category, runtime);
        runtime.update_apps_launcher(move |state| {
            state.set_filtered_apps(ui_items);
        });
    }

    /// Resolves `app_id` across `last_ranked_entries`, `catalog`, live merged UWP+shortcut
    /// snapshot, recent launch history, or direct `uwp:<AUMID>` synthesis.
    pub fn resolve_entry_by_id(
        &self,
        app_id: &str,
        runtime: &ShellRuntime,
    ) -> Option<SpotlightEntry> {
        if let Some(found) = self
            .last_ranked_entries
            .iter()
            .find(|e| e.id == app_id)
            .cloned()
        {
            return Some(found);
        }
        if let Some(found) = self.catalog.iter().find(|e| e.id == app_id).cloned() {
            return Some(found);
        }
        let merged_live = runtime.merged_launcher_catalog(
            runtime
                .spotlight_indexer
                .as_ref()
                .map(|idx| idx.list_launcher_apps_snapshot())
                .unwrap_or_default(),
        );
        if let Some(found) = merged_live.into_iter().find(|e| e.id == app_id) {
            return Some(found);
        }
        if let Some(rec) = runtime
            .apps_recent_records()
            .into_iter()
            .find(|r| r.id == app_id)
        {
            return Some(SpotlightEntry {
                id: rec.id,
                title: rec.title,
                subtitle: String::new(),
                kind: shell_win32::SpotlightItemKind::Application,
                category: AppCategory::All,
                launch_path: rec.launch_path,
                hwnd: None,
                command_id: None,
                icon_path: rec.icon_path,
                aumid: rec.aumid,
            });
        }
        if let Some(aumid) = app_id
            .strip_prefix("uwp:")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(SpotlightEntry {
                id: app_id.to_string(),
                title: aumid.to_string(),
                subtitle: String::new(),
                kind: shell_win32::SpotlightItemKind::Application,
                category: AppCategory::Utilities,
                launch_path: Some(PathBuf::from(format!(r"shell:AppsFolder\{aumid}"))),
                hwnd: None,
                command_id: None,
                icon_path: None,
                aumid: Some(aumid.to_string()),
            });
        }
        None
    }

    /// Launches the selected application, records it in `AppsRecentStore` (atomic write on launch
    /// only, max 6 MRU), and dismisses the Apps Launcher **after** foreground permission handoff
    /// (`AllowSetForegroundWindow` + `ShellExecuteExW` / `ActivateApplication`) completes so
    /// Windows does not return the foreground lock to the previous window before launch.
    pub fn launch_app_by_id(&mut self, app_id: &str, runtime: &Arc<ShellRuntime>) {
        let entry_opt = self.resolve_entry_by_id(app_id, runtime);
        let Some(entry) = entry_opt else {
            self.close(runtime);
            let msg = format!("AppsLauncher launch_app_by_id unresolved app_id='{app_id}'");
            log_warn(&msg);
            eprintln!("[shell-app] {msg}");
            return;
        };
        let resolved_aumid =
            resolve_uwp_aumid(entry.aumid.as_deref(), entry.launch_path.as_deref());
        let effective_launch_path = entry.launch_path.clone().or_else(|| {
            resolved_aumid
                .as_ref()
                .map(|a| PathBuf::from(format!(r"shell:AppsFolder\{a}")))
        });
        let Some(launch_path) = effective_launch_path else {
            self.close(runtime);
            let msg = format!(
                "AppsLauncher launch_app_by_id missing launch_path/aumid app_id='{app_id}'"
            );
            log_warn(&msg);
            eprintln!("[shell-app] {msg}");
            return;
        };
        runtime.record_apps_launcher_launch(AppsRecentRecord {
            id: entry.id.clone(),
            title: entry.title.clone(),
            launch_path: Some(launch_path.clone()),
            icon_path: entry.icon_path.clone(),
            aumid: resolved_aumid.clone().or_else(|| entry.aumid.clone()),
        });
        let shift_held = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
        let target = crate::os_services::AppTargetSpec {
            app_id: entry.id.clone(),
            title: entry.title.clone(),
            exe_path: None,
            launch_path: Some(launch_path),
            aumid: resolved_aumid,
            ..Default::default()
        };

        // Grant foreground activation permission and register the launch transaction BEFORE
        // closing the overlay so Windows' foreground lock stays valid through `ShellExecuteExW` /
        // `ActivateApplication`.
        allow_set_foreground_window_any();
        let tx_id = runtime.begin_launch_transaction(&target);

        let deferred_close: Option<Box<dyn FnOnce() + Send + 'static>> =
            self.self_weak.clone().map(|weak| {
                let rt_close = Arc::clone(runtime);
                let cb: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
                    let rt_ui = Arc::clone(&rt_close);
                    rt_close.update_apps_launcher(move |state| {
                        if let Some(ctrl_arc) = weak.upgrade()
                            && let Ok(mut ctrl) = ctrl_arc.lock()
                            && ctrl.is_open
                        {
                            ctrl.close_with_state(state, &rt_ui);
                        }
                    });
                });
                cb
            });
        let close_inline_after_dispatch = deferred_close.is_none();

        crate::os_services::activate_or_launch_from_runtime_with_tx(
            "AppsLauncher",
            Arc::clone(runtime),
            target,
            shift_held,
            Some(tx_id),
            None,
            deferred_close,
        );
        if close_inline_after_dispatch {
            self.close(runtime);
        }
    }

    /// Toggles pinning/unpinning `app_id` in `ShellRuntime`'s single-writer `PinStore` and updates
    /// tile pin badges live WITHOUT closing the Apps Launcher window.
    pub fn toggle_pin_app(&self, app_id: &str, should_pin: bool, runtime: &Arc<ShellRuntime>) {
        let catalog_snapshot = if self.catalog.is_empty() {
            runtime
                .spotlight_indexer
                .as_ref()
                .map(|idx| runtime.merged_launcher_catalog(idx.list_launcher_apps_snapshot()))
                .unwrap_or_else(|| runtime.merged_launcher_catalog(Vec::new()))
        } else {
            self.catalog.clone()
        };
        let entry_opt = catalog_snapshot.iter().find(|e| e.id == app_id).cloned();
        if should_pin {
            if let Some(entry) = entry_opt
                && let Some(launch_path) = entry.launch_path.clone().or_else(|| {
                    entry
                        .aumid
                        .as_ref()
                        .map(|a| PathBuf::from(format!(r"shell:AppsFolder\{a}")))
                })
            {
                let exe_path = if launch_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    Some(launch_path.clone())
                } else {
                    entry.icon_path.clone().filter(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    })
                };
                let pin = PinnedShortcut {
                    app_id: entry.id.clone(),
                    title: entry.title.clone(),
                    exe_path,
                    launch_path,
                    profile_directory: None,
                };
                runtime.pin_app_from_apps_launcher(pin);
            }
        } else {
            let launch_path = entry_opt.as_ref().and_then(|e| e.launch_path.as_deref());
            runtime.unpin_app_from_apps_launcher(app_id, launch_path);
        }
        let normalized_pins = runtime.pinned_app_id_set();
        let recents = runtime.apps_recent_records();
        let matched_ids =
            resolve_pinned_launcher_item_ids(&catalog_snapshot, &recents, &normalized_pins);
        runtime.update_apps_launcher(move |state| {
            state.set_pinned_app_ids(&matched_ids);
        });
    }

    fn spawn_deferred_catalog_ready_hydrator(
        &self,
        expected_gen: u64,
        runtime: &Arc<ShellRuntime>,
    ) {
        let Some(indexer) = runtime.spotlight_indexer.clone() else {
            return;
        };
        let gen_ref = Arc::clone(&self.query_gen);
        let open_ref = Arc::clone(&self.is_open_flag);
        let vis_ref = Arc::clone(&self.visible_start_idx);
        let self_weak = self.self_weak.clone();
        let rt = Arc::clone(runtime);
        let session = Arc::clone(&self.session_icons);

        let _ = thread::Builder::new()
            .name("shell-apps-launcher-catalog-wait".into())
            .spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                while !indexer.is_ready() && Instant::now() < deadline {
                    if gen_ref.load(Ordering::Acquire) != expected_gen
                        || !open_ref.load(Ordering::Acquire)
                    {
                        return;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                if gen_ref.load(Ordering::Acquire) != expected_gen
                    || !open_ref.load(Ordering::Acquire)
                {
                    return;
                }
                let catalog = rt.merged_launcher_catalog(indexer.list_launcher_apps_snapshot());
                if catalog.is_empty() {
                    return;
                }
                if let Some(ctrl_arc) = self_weak.as_ref().and_then(Weak::upgrade)
                    && let Ok(mut ctrl) = ctrl_arc.lock()
                {
                    if ctrl.query_gen.load(Ordering::Acquire) != expected_gen || !ctrl.is_open {
                        return;
                    }
                    ctrl.catalog = catalog.clone();
                    ctrl.last_ranked_entries = catalog.clone();
                }
                let pinned_ids = rt.pinned_app_id_set();
                let recents = rt.apps_recent_records();
                let (recent_ui_items, mut misses) = build_recent_launcher_items_cached_only(
                    &recents,
                    &catalog,
                    &pinned_ids,
                    &rt,
                    &session,
                );
                let recent_miss_ids: HashSet<String> =
                    misses.iter().map(|m| m.app_id.clone()).collect();
                let (all_ui_items, grid_misses) =
                    build_apps_launcher_items_cached_only(&catalog, &pinned_ids, &rt, &session);
                misses.extend(
                    grid_misses
                        .into_iter()
                        .filter(|m| !recent_miss_ids.contains(&m.app_id)),
                );
                rt.update_apps_launcher(move |state| {
                    state.set_all_apps(all_ui_items);
                    state.set_recent_apps(recent_ui_items);
                });
                let (uwp_misses, sta_misses) = partition_launcher_misses(misses);
                if !uwp_misses.is_empty() {
                    let g_mta = Arc::clone(&gen_ref);
                    let o_mta = Arc::clone(&open_ref);
                    let v_mta = Arc::clone(&vis_ref);
                    let rt_mta = Arc::clone(&rt);
                    let s_mta = Arc::clone(&session);
                    crate::os_services::thread_pool::submit_mta(move || {
                        hydrate_uwp_launcher_misses_on_mta(
                            uwp_misses,
                            expected_gen,
                            &g_mta,
                            &o_mta,
                            &v_mta,
                            &rt_mta,
                            &s_mta,
                        );
                    });
                }
                hydrate_launcher_misses_on_sta(
                    sta_misses,
                    expected_gen,
                    &gen_ref,
                    &open_ref,
                    &vis_ref,
                    &rt,
                    &session,
                );
            });
    }

    fn spawn_icon_hydrator(
        &self,
        misses: Vec<LauncherIconMiss>,
        expected_gen: u64,
        runtime: &Arc<ShellRuntime>,
    ) {
        if misses.is_empty() {
            return;
        }
        let (uwp_misses, sta_misses) = partition_launcher_misses(misses);

        if !uwp_misses.is_empty() {
            let gen_ref = Arc::clone(&self.query_gen);
            let open_ref = Arc::clone(&self.is_open_flag);
            let vis_ref = Arc::clone(&self.visible_start_idx);
            let rt = Arc::clone(runtime);
            let session = Arc::clone(&self.session_icons);
            crate::os_services::thread_pool::submit_mta(move || {
                hydrate_uwp_launcher_misses_on_mta(
                    uwp_misses,
                    expected_gen,
                    &gen_ref,
                    &open_ref,
                    &vis_ref,
                    &rt,
                    &session,
                );
            });
        }

        if !sta_misses.is_empty() {
            let gen_ref = Arc::clone(&self.query_gen);
            let open_ref = Arc::clone(&self.is_open_flag);
            let vis_ref = Arc::clone(&self.visible_start_idx);
            let rt = Arc::clone(runtime);
            let session = Arc::clone(&self.session_icons);
            let _ = thread::Builder::new()
                .name("shell-apps-launcher-icons".into())
                .spawn(move || {
                    hydrate_launcher_misses_on_sta(
                        sta_misses,
                        expected_gen,
                        &gen_ref,
                        &open_ref,
                        &vis_ref,
                        &rt,
                        &session,
                    );
                });
        }
    }

    pub(super) fn clear_closed_catalog(&mut self) {
        self.catalog.clear();
        self.catalog.shrink_to_fit();
        self.last_ranked_entries.clear();
        self.last_ranked_entries.shrink_to_fit();
        let mut session = self.session_icons.lock().unwrap_or_else(|e| e.into_inner());
        session.clear();
        session.shrink_to_fit();
    }

    fn arm_animated_close(&mut self) {
        self.set_open_state(false);
        self.closing = true;
        self.pending_open = false;
        self.query_gen.fetch_add(1, Ordering::AcqRel);
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
    }

    pub fn finish_close_native(&mut self, runtime: &ShellRuntime) {
        if !self.closing {
            return;
        }
        self.closing = false;
        self.last_query.clear();
        self.last_category = AppsLauncherCategory::All;
        self.clear_closed_catalog();
        self.hide_and_release_native(runtime);
    }

    pub fn close_with_state(&mut self, state: &mut AppsLauncherState, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 {
            self.set_open_state(false);
            self.closing = false;
            self.query_gen.fetch_add(1, Ordering::AcqRel);
            self.pending_open = false;
            self.last_query.clear();
            self.last_category = AppsLauncherCategory::All;
            self.clear_closed_catalog();
            self.hide_and_release_native(runtime);
            clear_closed_launcher_state(state);
            return;
        }
        if self.closing || !self.is_open {
            return;
        }
        self.arm_animated_close();
        state.begin_close();
    }

    pub fn close(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        if self.hwnd == 0 {
            let was_open = self.is_open || self.pending_open;
            self.set_open_state(false);
            self.closing = false;
            self.query_gen.fetch_add(1, Ordering::AcqRel);
            self.pending_open = false;
            self.last_query.clear();
            self.last_category = AppsLauncherCategory::All;
            self.clear_closed_catalog();
            if was_open {
                self.hide_and_release_native(runtime);
                runtime.update_apps_launcher(clear_closed_launcher_state);
            }
            return;
        }
        if self.closing || !self.is_open {
            return;
        }
        self.arm_animated_close();
        runtime.update_apps_launcher(|state| state.begin_close());
    }
}

/// Builds [`AppsLauncherCallbacks`] routing search/category filtering, launch + recent tracking,
/// live Pin/Unpin, and Escape dismissal into `AppsLauncherController` and `ShellRuntime`.
pub fn build_apps_launcher_callbacks(
    runtime: Arc<ShellRuntime>,
    controller: Arc<Mutex<AppsLauncherController>>,
) -> AppsLauncherCallbacks {
    if let Ok(mut ctrl) = controller.lock() {
        ctrl.self_weak = Some(Arc::downgrade(&controller));
    }

    let rt_q = Arc::clone(&runtime);
    let ctrl_q = Arc::clone(&controller);
    let on_query_or_category_change_sync = Arc::new(move |query: &str, cat: AppsLauncherCategory| {
        if let Ok(mut ctrl) = ctrl_q.lock() {
            ctrl.apply_query_or_category_sync(query, cat, &rt_q)
        } else {
            Vec::new()
        }
    });

    let rt_launch = Arc::clone(&runtime);
    let ctrl_launch = Arc::clone(&controller);
    let on_launch_app = Arc::new(move |app_id: &str| {
        if let Ok(mut ctrl) = ctrl_launch.lock() {
            ctrl.launch_app_by_id(app_id, &rt_launch);
        }
    });

    let rt_pin = Arc::clone(&runtime);
    let ctrl_pin = Arc::clone(&controller);
    let on_toggle_pin_app = Arc::new(move |app_id: &str, should_pin: bool| {
        if let Ok(ctrl) = ctrl_pin.lock() {
            ctrl.toggle_pin_app(app_id, should_pin, &rt_pin);
        }
    });

    let rt_dismiss = Arc::clone(&runtime);
    let ctrl_dismiss = Arc::clone(&controller);
    let on_dismiss = Arc::new(move || {
        if let Ok(mut ctrl) = ctrl_dismiss.lock() {
            ctrl.close(&rt_dismiss);
        }
    });

    let rt_close_done = Arc::clone(&runtime);
    let ctrl_close_done = Arc::clone(&controller);
    let on_close_complete = Arc::new(move || {
        if let Ok(mut ctrl) = ctrl_close_done.lock() {
            ctrl.finish_close_native(&rt_close_done);
        }
    });

    let visible_start = controller
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .visible_start_handle();
    let on_visible_range_change = Arc::new(move |first_idx: usize| {
        visible_start.store(first_idx, Ordering::Relaxed);
    });

    AppsLauncherCallbacks {
        on_query_or_category_change: None,
        on_query_or_category_change_sync: Some(on_query_or_category_change_sync),
        on_launch_app: Some(on_launch_app),
        on_toggle_pin_app: Some(on_toggle_pin_app),
        on_dismiss: Some(on_dismiss),
        on_close_complete: Some(on_close_complete),
        on_visible_range_change: Some(on_visible_range_change),
    }
}
