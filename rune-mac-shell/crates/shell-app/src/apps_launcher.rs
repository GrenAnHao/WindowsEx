//! Floating frosted-glass Dock Apps Launcher controller (`"apps_launcher"` Rune window):
//! focus-acquiring show/hide with `.windowless().release_gpu_when_closed()` (0 VRAM & 0 FPS when
//! closed), `FocusDismissSubclass` auto-dismiss on `WA_INACTIVE`, shared `SpotlightIndexer` zero-
//! rescan catalog + Pinyin search (non-empty query overrides category chips), bounded background
//! icon hydration, `AppsRecentStore` launch history (`<= 6` MRU), and live Pin/Unpin sync.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::WindowHandle;
use shell_compositor::{
    BackdropRegion, BackdropStyle, FocusDismissSubclass, HostBackdropController,
    MenuSurfaceSubclass, MonitorBoundsPx, POPOVER_ANCHOR_GAP_DIP, POPOVER_EDGE_MARGIN_DIP, RectPx,
    configure_spotlight_window, expand_card_rect_with_shadow_margin_px, get_hwnd_dpi_scale,
    hide_overlay_window, show_spotlight_window, sync_window_dpi_scale,
};
use shell_ui::{
    APPS_LAUNCHER_CORNER_RADIUS_DIP, APPS_LAUNCHER_GRID_COLUMNS, APPS_LAUNCHER_HEIGHT_DIP,
    APPS_LAUNCHER_WIDTH_DIP, AppsLauncherCallbacks, AppsLauncherCategory, AppsLauncherItem,
    AppsLauncherState, DOCK_BOTTOM_MARGIN_DIP, MipmapIconHandle, POPOVER_SHADOW_MARGIN_DIP,
    UiLocale,
};
use shell_win32::{
    AppCategory, AppsRecentRecord, ComGuard, MonitorMetrics, PinnedShortcut, SpotlightEntry,
    allow_set_foreground_window_any, filter_and_rank_apps, log_warn,
};

use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};

use crate::popovers::PopoverController;
use crate::state::{
    ShellRuntime, resolve_uwp_aumid, should_load_uwp_logo_on_mta,
};
use crate::watchdog::{UiStage, enter_ui_stage};

/// Viewport lookahead window (5 rows = 30 tiles) prioritized ahead of offscreen icons whenever the
/// user opens or scrolls the Apps Launcher grid.
const APPS_LAUNCHER_VISIBLE_WINDOW_ITEMS: usize = APPS_LAUNCHER_GRID_COLUMNS * 5;
/// Maximum number of decoded offscreen icons batched into a single UI state update.
const APPS_LAUNCHER_OFFSCREEN_FLUSH_BATCH: usize = 8;

/// Per-open-session `app_id -> MipmapIconHandle` map shared by the UI thread and icon hydrators.
/// Handles wrap CPU mips cached in `UiIconStore` (built once on decoder workers), so building
/// 100s of tiles costs O(1) per tile; clearing the map on close drops every handle so the shared
/// optical texture cache releases the launcher's VRAM.
type SessionIconHandles = Arc<Mutex<HashMap<String, MipmapIconHandle>>>;

/// Returns the session GPU icon handle for `app_id`, wrapping the cached mip payload on first use.
fn session_icon_handle(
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

/// Pending open-latency sample `(open() entered, UI-thread prepare time)`, consumed by the first
/// presented frame so every open logs one click-to-first-frame line in `rune-mac-shell.log`.
static OPEN_LATENCY_TRACE: Mutex<Option<(Instant, Duration)>> = Mutex::new(None);
static OPEN_LATENCY_PENDING: AtomicBool = AtomicBool::new(false);

fn begin_open_latency_trace(open_started: Instant) {
    let prepare = open_started.elapsed();
    *OPEN_LATENCY_TRACE.lock().unwrap_or_else(|e| e.into_inner()) = Some((open_started, prepare));
    OPEN_LATENCY_PENDING.store(true, Ordering::Release);
}

/// Invoked from the `"apps_launcher"` window's `on_frame_drawn` hook (cheap atomic check per frame).
pub(crate) fn note_apps_launcher_frame_drawn() {
    if !OPEN_LATENCY_PENDING.swap(false, Ordering::AcqRel) {
        return;
    }
    let Some((started, prepare)) = OPEN_LATENCY_TRACE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    shell_win32::log_info(format!(
        "apps launcher open: first frame {} ms (UI prepare {} ms)",
        started.elapsed().as_millis(),
        prepare.as_millis()
    ));
}

/// Pending Apps Launcher icon decode request carrying both `icon_path` and `launch_path` so
/// Explorer's shortcut fallback (`extract_icon_for_shortcut`) can resolve `.lnk` / `.url` / `.ico`.
#[derive(Debug, Clone)]
struct LauncherIconMiss {
    /// `None` marks a tile in the top "Recently Launched" strip (highest priority); `Some(idx)` is
    /// the tile's 0-based index in the currently visible grid.
    grid_idx: Option<usize>,
    app_id: String,
    icon_path: Option<PathBuf>,
    launch_path: Option<PathBuf>,
    aumid: Option<String>,
}

/// Picks the next icon to decode with strict viewport priority:
/// 1. Any pending tile in the top Recently Launched strip (`grid_idx.is_none()`),
/// 2. Any pending grid tile inside `[visible_start .. visible_start + 30]`,
/// 3. Otherwise the next remaining offscreen tile in catalog order.
///
/// Returns `(index_in_pending, is_priority_visible)`.
fn pick_next_hydration_index(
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

/// Computes the physical screen rect of the Apps Launcher card centered horizontally above the
/// Dock on `monitor`, clamped safely within `monitor` bounds with `6 DIP` edge clearance.
pub fn compute_apps_launcher_card_rect_px(
    monitor: MonitorMetrics,
    dock_pill_height_dip: f32,
) -> RectPx {
    let scale = monitor.scale.max(0.5);
    let bounds = MonitorBoundsPx::new(
        monitor.origin_phys.0,
        monitor.origin_phys.1,
        monitor.origin_phys.0 + monitor.size_phys.0,
        monitor.origin_phys.1 + monitor.size_phys.1,
    );
    let w_px = (APPS_LAUNCHER_WIDTH_DIP * scale).round().max(1.0) as i32;
    let h_px = (APPS_LAUNCHER_HEIGHT_DIP * scale).round().max(1.0) as i32;
    let margin_px = (POPOVER_EDGE_MARGIN_DIP * scale).round() as i32;
    let gap_px = ((POPOVER_ANCHOR_GAP_DIP + 6.0) * scale).round() as i32;
    let dock_reserve_px = ((dock_pill_height_dip + DOCK_BOTTOM_MARGIN_DIP) * scale).round() as i32;

    let raw_x = bounds.left + (bounds.width() - w_px) / 2;
    let raw_y = bounds.bottom - dock_reserve_px - gap_px - h_px;

    let min_x = bounds.left + margin_px;
    let max_x = (bounds.right - margin_px - w_px).max(min_x);
    let min_y = bounds.top + margin_px;
    let max_y = (bounds.bottom - margin_px - h_px).max(min_y);

    let x = raw_x.clamp(min_x, max_x);
    let y = raw_y.clamp(min_y, max_y);
    RectPx::new(x, y, x + w_px, y + h_px)
}

/// Live Win32 compositor, focus-dismiss subclass, and catalog/icon coordinator for the dedicated
/// focusable `"apps_launcher"` Rune window.
pub struct AppsLauncherController {
    window_handle: Option<WindowHandle>,
    hwnd: isize,
    dpi_scale: f32,
    surface_subclass: Option<MenuSurfaceSubclass>,
    backdrop: Option<HostBackdropController>,
    focus_subclass: Option<FocusDismissSubclass>,
    is_open: bool,
    is_open_flag: Arc<AtomicBool>,
    reduce_transparency: bool,
    query_gen: Arc<AtomicU64>,
    visible_start_idx: Arc<AtomicUsize>,
    release_on_close: bool,
    pending_open: bool,
    target_monitor: Option<MonitorMetrics>,
    catalog: Vec<SpotlightEntry>,
    last_ranked_entries: Vec<SpotlightEntry>,
    self_weak: Option<Weak<Mutex<Self>>>,
    last_query: String,
    last_category: AppsLauncherCategory,
    session_icons: SessionIconHandles,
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
            is_open_flag: Arc::new(AtomicBool::new(false)),
            reduce_transparency: false,
            query_gen: Arc::new(AtomicU64::new(0)),
            visible_start_idx: Arc::new(AtomicUsize::new(0)),
            release_on_close,
            pending_open: false,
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

    fn set_open_state(&mut self, open: bool) {
        self.is_open = open;
        self.is_open_flag.store(open, Ordering::Release);
    }

    fn resolved_monitor(&self, runtime: &ShellRuntime) -> MonitorMetrics {
        self.target_monitor
            .unwrap_or_else(|| runtime.current_dock_monitor_metrics())
    }

    /// Attaches native Win32 styling (`WS_EX_TOOLWINDOW`, focusable), `BackdropStyle::popover()`
    /// `HostBackdropController`, and `FocusDismissSubclass` (`WA_INACTIVE`) to the lazily created
    /// `"apps_launcher"` HWND on the STA UI thread.
    pub fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        runtime: &Arc<ShellRuntime>,
        self_arc: &Arc<Mutex<Self>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        self.self_weak = Some(Arc::downgrade(self_arc));
        runtime.register_own_hwnd(hwnd);

        if let Err(err) = configure_spotlight_window(hwnd) {
            eprintln!("[shell-app] AppsLauncher configure_spotlight_window failed: {err}");
        }
        match MenuSurfaceSubclass::install(hwnd, true, None, None) {
            Ok(sub) => self.surface_subclass = Some(sub),
            Err(err) => eprintln!("[shell-app] AppsLauncher MenuSurfaceSubclass failed: {err}"),
        }
        self.dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);

        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::popover()) {
            Ok(mut controller) => {
                let _ = controller.hide();
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] AppsLauncher HostBackdropController failed: {err}"),
        }

        let self_weak = Arc::downgrade(self_arc);
        let rt_weak = Arc::downgrade(runtime);
        let on_focus_lost = Arc::new(move || {
            let Some(rt_ui) = rt_weak.upgrade() else {
                return;
            };
            let weak_ui = self_weak.clone();
            let rt_for_cb = Arc::clone(&rt_ui);
            rt_ui.update_apps_launcher(move |state| {
                if let Some(ctrl_arc) = weak_ui.upgrade()
                    && let Ok(mut ctrl) = ctrl_arc.lock()
                    && ctrl.is_open
                {
                    ctrl.close_with_state(state, &rt_for_cb);
                }
            });
        });

        match FocusDismissSubclass::install(hwnd, on_focus_lost) {
            Ok(sub) => {
                sub.set_enabled(false);
                self.focus_subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] AppsLauncher FocusDismissSubclass failed: {err}"),
        }

        if self.pending_open {
            self.pending_open = false;
            let mon = self.resolved_monitor(runtime);
            self.show_on_monitor(mon, runtime.current_dock_pill_height_dip());
        } else if !self.is_open {
            let _ = hide_overlay_window(hwnd, self.backdrop.as_mut());
            if self.release_on_close {
                runtime.hide_apps_launcher_window();
            }
        }
    }

    /// Invoked by Rune's `on_window_released` hook right before `Host::release()` tears down the
    /// hidden Win32 HWND + DX12 SwapChain (0 VRAM & 0 FPS while closed).
    pub fn on_hwnd_released(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::WindowLifecycle);
        let old_hwnd = self.hwnd;
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        self.focus_subclass = None;
        self.backdrop = None;
        self.surface_subclass = None;
        self.hwnd = 0;
        self.window_handle = None;
        if old_hwnd != 0 {
            runtime.unregister_own_hwnd(old_hwnd);
        }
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
        self.reduce_transparency = rt_flag;
        let shadow_margin = if self.release_on_close {
            POPOVER_SHADOW_MARGIN_DIP
        } else {
            0.0
        };
        runtime.update_apps_launcher(move |state| {
            state.set_locale(locale);
            state.set_motion_config(cfg);
            state.set_reduce_motion(rm);
            state.set_reduce_transparency(rt_flag);
            state.set_shadow_margin_dip(shadow_margin);
            state.reset_for_open();
            state.set_all_apps(all_ui_items);
            state.set_recent_apps(recent_ui_items);
        });

        self.show_or_request_open(runtime);
        if waiting_for_initial_scan {
            self.spawn_deferred_catalog_ready_hydrator(expected_gen, runtime);
        } else {
            self.spawn_icon_hydrator(misses, expected_gen, runtime);
        }
        begin_open_latency_trace(open_started);
    }

    fn show_or_request_open(&mut self, runtime: &ShellRuntime) {
        let mon = self.resolved_monitor(runtime);
        let pill_h = runtime.current_dock_pill_height_dip();
        if self.hwnd == 0 {
            let scale = mon.scale.max(0.5);
            let card_rect = compute_apps_launcher_card_rect_px(mon, pill_h);
            let (outer_rect, _) = expand_card_rect_with_shadow_margin_px(
                card_rect,
                POPOVER_SHADOW_MARGIN_DIP,
                scale,
            );
            self.pending_open = true;
            self.set_open_state(true);
            runtime.open_apps_launcher_window_at((outer_rect.left, outer_rect.top));
            return;
        }
        runtime.open_apps_launcher_window();
        self.show_on_monitor(mon, pill_h);
    }

    fn show_on_monitor(&mut self, monitor: MonitorMetrics, dock_pill_height_dip: f32) {
        if self.hwnd == 0 {
            return;
        }
        let target_scale = monitor.scale.max(0.5);
        let current_scale = get_hwnd_dpi_scale(self.hwnd).max(0.5);
        if (current_scale - target_scale).abs() > 1e-3 {
            let _ = sync_window_dpi_scale(self.hwnd, monitor.dpi);
        }
        self.dpi_scale = target_scale;
        let card_rect = compute_apps_launcher_card_rect_px(monitor, dock_pill_height_dip);
        let (outer_rect, inner_card_client) = expand_card_rect_with_shadow_margin_px(
            card_rect,
            POPOVER_SHADOW_MARGIN_DIP,
            target_scale,
        );
        let outer_w_dip = (outer_rect.width() as f32) / target_scale;
        let outer_h_dip = (outer_rect.height() as f32) / target_scale;
        let card_offset_dip = (
            (inner_card_client.left as f32) / target_scale,
            (inner_card_client.top as f32) / target_scale,
        );

        if let Some(sub) = self.surface_subclass.as_ref() {
            sub.set_interactive_client_rect(Some(inner_card_client));
        }
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if let Some(wh) = &self.window_handle {
            wh.resize_instant((outer_w_dip, outer_h_dip));
            wh.set_position((outer_rect.left, outer_rect.top));
        }
        if let Some(bd) = self.backdrop.as_mut() {
            if self.reduce_transparency {
                let _ = bd.hide();
            } else {
                let inset_px = 0.5 / target_scale;
                let region = BackdropRegion::new(
                    card_offset_dip.0 + inset_px,
                    card_offset_dip.1 + inset_px,
                    (APPS_LAUNCHER_WIDTH_DIP - 2.0 * inset_px).max(0.0),
                    (APPS_LAUNCHER_HEIGHT_DIP - 2.0 * inset_px).max(0.0),
                    (APPS_LAUNCHER_CORNER_RADIUS_DIP - inset_px).max(0.0),
                );
                if let Err(err) = bd.update_circular_rounded_region(region, target_scale) {
                    eprintln!("[shell-app] AppsLauncher backdrop update failed: {err}");
                }
            }
        }
        if let Err(err) = show_spotlight_window(
            self.hwnd,
            outer_rect,
            APPS_LAUNCHER_CORNER_RADIUS_DIP,
            target_scale,
            None,
        ) {
            eprintln!("[shell-app] show_spotlight_window(AppsLauncher) failed: {err}");
            return;
        }
        self.set_open_state(true);
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(true);
        }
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
    /// only, max 6 MRU), and closes the Apps Launcher cleanly.
    pub fn launch_app_by_id(&mut self, app_id: &str, runtime: &Arc<ShellRuntime>) {
        let entry_opt = self.resolve_entry_by_id(app_id, runtime);
        allow_set_foreground_window_any();
        self.close(runtime);

        let Some(entry) = entry_opt else {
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
        crate::os_services::activate_or_launch_from_runtime(
            "AppsLauncher",
            Arc::clone(runtime),
            target,
            shift_held,
            None,
        );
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

    fn hide_and_release_native(&mut self, runtime: &ShellRuntime) {
        if let Some(sub) = self.focus_subclass.as_ref() {
            sub.set_enabled(false);
        }
        if self.hwnd != 0
            && let Err(err) = hide_overlay_window(self.hwnd, self.backdrop.as_mut())
        {
            eprintln!("[shell-app] AppsLauncher hide_overlay_window failed: {err}");
        }
        runtime.hide_apps_launcher_window();
    }

    fn clear_closed_catalog(&mut self) {
        self.catalog.clear();
        self.catalog.shrink_to_fit();
        self.last_ranked_entries.clear();
        self.last_ranked_entries.shrink_to_fit();
        let mut session = self.session_icons.lock().unwrap_or_else(|e| e.into_inner());
        session.clear();
        session.shrink_to_fit();
    }

    pub fn close_with_state(&mut self, state: &mut AppsLauncherState, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        self.set_open_state(false);
        self.query_gen.fetch_add(1, Ordering::AcqRel);
        self.pending_open = false;
        self.last_query.clear();
        self.last_category = AppsLauncherCategory::All;
        self.clear_closed_catalog();
        self.hide_and_release_native(runtime);
        clear_closed_launcher_state(state);
    }

    pub fn close(&mut self, runtime: &ShellRuntime) {
        let _stage = enter_ui_stage(UiStage::SpotlightToggle);
        let was_open = self.is_open || self.pending_open || self.hwnd != 0;
        self.set_open_state(false);
        self.query_gen.fetch_add(1, Ordering::AcqRel);
        self.pending_open = false;
        self.last_query.clear();
        self.last_category = AppsLauncherCategory::All;
        self.clear_closed_catalog();
        if was_open {
            self.hide_and_release_native(runtime);
            runtime.update_apps_launcher(clear_closed_launcher_state);
        }
    }
}

/// Partitions icon misses into `(uwp_mta_misses, sta_shortcut_misses)` enforcing the strict
/// **MTA vs STA** COM apartment boundary: WinRT `GetLogo` runs ONLY on the MTA thread pool,
/// while `IShellItemImageFactory` / `.lnk` extraction runs ONLY on the dedicated STA thread.
fn partition_launcher_misses(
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
fn hydrate_uwp_launcher_misses_on_mta(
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
fn hydrate_launcher_misses_on_sta(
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

/// Clears closed Apps Launcher UI lists and cached tile `Pixels` handles so hidden state retains
/// minimal heap/texture references (`open()` repopulates fresh items from `SpotlightIndexer`).
fn clear_closed_launcher_state(state: &mut AppsLauncherState) {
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

fn build_apps_launcher_items_cached_only(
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

fn build_recent_launcher_items_cached_only(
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
        on_visible_range_change: Some(on_visible_range_change),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_apps_launcher_releases_catalog_and_ui_item_vectors_and_reopens_cleanly() {
        let mut ctrl = AppsLauncherController::new(true);
        ctrl.catalog = (0..12)
            .map(|i| SpotlightEntry {
                id: format!("app-{i}"),
                title: format!("App {i}"),
                subtitle: String::new(),
                kind: shell_win32::SpotlightItemKind::Application,
                category: AppCategory::Utilities,
                launch_path: Some(PathBuf::from(format!("C:\\Apps\\app-{i}.exe"))),
                hwnd: None,
                command_id: None,
                icon_path: None,
                aumid: None,
            })
            .collect();
        assert_eq!(ctrl.catalog.len(), 12);

        let mut state = AppsLauncherState::new(AppsLauncherCallbacks::default());
        let mut item = AppsLauncherItem::new("app-0", "App 0", AppsLauncherCategory::Utilities);
        item.set_straight_rgba(4, 4, vec![255u8; 4 * 4 * 4]);
        state.set_all_apps(vec![item.clone()]);
        state.set_recent_apps(vec![item.clone()]);
        state.set_filtered_apps(vec![item]);
        assert!(state.is_open);
        assert_eq!(state.all_apps.len(), 1);
        assert_eq!(state.recent_apps.len(), 1);
        assert!(state.filtered_apps.is_some());
        assert!(state.external_filtering);

        ctrl.clear_closed_catalog();
        clear_closed_launcher_state(&mut state);

        assert!(ctrl.catalog.is_empty());
        assert_eq!(ctrl.catalog.capacity(), 0);
        assert!(!state.is_open);
        assert!(state.all_apps.is_empty());
        assert!(state.recent_apps.is_empty());
        assert!(state.filtered_apps.is_none());
        assert!(!state.external_filtering);

        // Reopening repopulates cleanly without stale external filtering flags.
        state.reset_for_open();
        state.set_all_apps(vec![AppsLauncherItem::new(
            "app-reopened",
            "Reopened App",
            AppsLauncherCategory::Productivity,
        )]);
        assert!(state.is_open);
        assert_eq!(state.visible_apps().len(), 1);
        assert_eq!(state.visible_apps()[0].id, "app-reopened");
    }

    #[test]
    fn hydrator_priority_serves_recents_then_scrolled_viewport_then_all_176_items() {
        let mut pending: Vec<LauncherIconMiss> = (0..176)
            .map(|i| LauncherIconMiss {
                grid_idx: Some(i),
                app_id: format!("app-{i}"),
                icon_path: None,
                launch_path: None,
                aumid: None,
            })
            .collect();
        pending.push(LauncherIconMiss {
            grid_idx: None,
            app_id: "recent-0".into(),
            icon_path: None,
            launch_path: None,
            aumid: None,
        });

        // 1. Recent item always wins even when scrolled to bottom (index 162).
        let (pos, prio) = pick_next_hydration_index(&pending, 162).expect("recent item");
        assert!(prio);
        assert_eq!(pending.remove(pos).app_id, "recent-0");

        // 2. While scrolled to bottom (`visible_start = 162`), all 14 bottom items (162..176)
        //    are prioritized immediately ahead of offscreen items 0..161!
        let mut bottom_order = Vec::new();
        for _ in 0..14 {
            let (p, is_prio) = pick_next_hydration_index(&pending, 162).expect("bottom item");
            assert!(is_prio);
            bottom_order.push(pending.remove(p).app_id);
        }
        assert_eq!(bottom_order.first().map(String::as_str), Some("app-162"));
        assert_eq!(bottom_order.last().map(String::as_str), Some("app-175"));

        // 3. Remaining 162 offscreen items still drain completely (zero truncation at 36).
        let mut rest = 0usize;
        while let Some((p, is_prio)) = pick_next_hydration_index(&pending, 162) {
            assert!(!is_prio);
            pending.remove(p);
            rest += 1;
        }
        assert_eq!(rest, 162);
        assert!(pending.is_empty());
    }

    #[test]
    fn apps_launcher_sync_filter_increments_query_gen_and_resolves_stale_catalog_and_uwp() {
        use shell_ui::{DockState, MenuBarState, PopoverState, SpotlightState};
        use shell_win32::{PinStore, ShellSettingsStore, SpotlightIndexer};

        let pid = std::process::id();
        let base = std::env::temp_dir().join(format!("rune_apps_launcher_test_{pid}"));
        let pin_path = base.with_extension("pins.json");
        let settings_path = base.with_extension("settings.json");
        let _ = std::fs::remove_file(&pin_path);
        let _ = std::fs::remove_file(&settings_path);

        let layout = crate::layout::compute_shell_layout_from_metrics(MonitorMetrics::from_raw(
            0, 0, 1920, 1080, 96,
        ));
        let mb_app = rune::App::new(rune::AppSpec::new(
            "Test MB",
            layout.menubar_size_dip,
            MenuBarState::default,
            shell_ui::menubar_view,
        ));
        let dock_app = rune::App::new(rune::AppSpec::new(
            "Test Dock",
            layout.dock_size_dip,
            DockState::default,
            shell_ui::dock_view,
        ));
        let pop_app = rune::App::new(rune::AppSpec::new(
            "Test Pop",
            (320.0, 240.0),
            PopoverState::default,
            shell_ui::popover_view,
        ));
        let sp_app = rune::App::new(rune::AppSpec::new(
            "Test Spotlight",
            (640.0, 64.0),
            SpotlightState::default,
            shell_ui::spotlight_view,
        ));

        let indexed_app = SpotlightEntry {
            id: "app:c:\\apps\\alpha.exe".into(),
            title: "AlphaTool".into(),
            subtitle: "Application".into(),
            kind: shell_win32::SpotlightItemKind::Application,
            category: AppCategory::Utilities,
            launch_path: Some(PathBuf::from(r"C:\Apps\alpha.exe")),
            hwnd: None,
            command_id: None,
            icon_path: None,
            aumid: None,
        };
        let indexer = SpotlightIndexer::with_preloaded_apps(vec![indexed_app.clone()]);
        let runtime = Arc::new(ShellRuntime::new(
            layout,
            true,
            Arc::new(crate::state::UiIconStore::default()),
            mb_app.handle(),
            dock_app.handle(),
            pop_app.handle(),
            sp_app.handle(),
            Vec::new(),
            PinStore::load_or_seed_at(pin_path.clone(), Vec::new),
            ShellSettingsStore::load_or_default_at(settings_path.clone()),
            UiLocale::EnUs,
            false,
            Some(indexer),
        ));

        // Inject a UWP app into `discovered_uwp_apps` AFTER `ctrl.catalog` is empty/stale.
        runtime.set_discovered_uwp_apps(vec![crate::os_services::AppLaunchEntry {
            aumid: "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".into(),
            display_name: "Terminal".into(),
            description: "Modern Terminal".into(),
            package_family_name: "Microsoft.WindowsTerminal_8wekyb3d8bbwe".into(),
            install_dir: None,
            shell_launch_path: PathBuf::from(
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            ),
            logo_rgba: None,
        }]);

        let mut ctrl = AppsLauncherController::new(true);
        assert!(ctrl.catalog.is_empty());
        let gen0 = ctrl.query_gen.load(Ordering::Acquire);

        // Filtering with 0 icon misses (already cached or iconless) still increments `query_gen`.
        let filtered =
            ctrl.apply_query_or_category_sync("terminal", AppsLauncherCategory::All, &runtime);
        let gen1 = ctrl.query_gen.load(Ordering::Acquire);
        assert!(gen1 > gen0, "0-miss filter must increment query_gen");
        assert_eq!(filtered.len(), 1);
        assert_eq!(
            filtered[0].id,
            "uwp:microsoft.windowsterminal_8wekyb3d8bbwe!app"
        );

        // Even with empty `ctrl.catalog` AND empty `last_ranked_entries`, `resolve_entry_by_id`
        // finds both the live UWP entry and synthesized `uwp:<AUMID>`.
        ctrl.catalog.clear();
        ctrl.last_ranked_entries.clear();
        let resolved_uwp = ctrl
            .resolve_entry_by_id("uwp:microsoft.windowsterminal_8wekyb3d8bbwe!app", &runtime)
            .expect("live merged UWP entry");
        assert_eq!(
            resolved_uwp.aumid.as_deref(),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        );

        let synth_uwp = ctrl
            .resolve_entry_by_id("uwp:Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", &runtime)
            .expect("synthesized uwp fallback");
        assert_eq!(
            synth_uwp.launch_path.as_deref(),
            Some(std::path::Path::new(
                r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
            ))
        );
        assert_eq!(
            ctrl.resolve_entry_by_id(&indexed_app.id, &runtime)
                .map(|e| e.id),
            Some(indexed_app.id)
        );

        let _ = std::fs::remove_file(pin_path);
        let _ = std::fs::remove_file(settings_path);
    }
}
