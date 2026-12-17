//! Main `T4` Stage Manager orchestrator thread (`MsgWaitForMultipleObjectsEx` `0.0% CPU` idle
//! loop), atomic `%APPDATA%\rune-mac-shell\stage_manager.json` persistence, and [`StageManagerHandle`].

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use shell_compositor::is_left_mouse_button_down;
use shell_ui::{
    STAGE_SIDEBAR_MAX_VISIBLE_GROUPS, STAGE_SIDEBAR_WINDOW_WIDTH_DIP, SidebarEdge, Spring1D,
    StageManagerConfig, StageManagerEngine, compute_physical_swapchain_size,
};
use shell_win32::dpi::ThreadDpiAwarenessGuard;
use shell_win32::{is_effective_drag_active, query_system_reduce_motion};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetCursorPos, GetWindowRect, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, SWP_NOACTIVATE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, TranslateMessage,
};

use super::bus::{BusEvent, LockFreeShellBus, SeamBarrierSnapshot, rect_phys_to_dip};
use super::cloak::{
    ActiveFlightController, WindowCloakTable, reveal_incoming_group_atomically,
};
use super::drag_overlay::StageDragVisualState;
use super::filter::enumerate_stage_windows;
use super::flight_wnd::StageFlightCanvasWindow;
use super::icon_extractor::{DockIconLookupFn, IconArrayGpuCache, StaIconWorker};
use super::mouse_hook::MouseSeamHookGuard;
use super::overlay_scene::StageGpuShared;
use super::overlay_wnd::{OverlayHostSet, StageSidebarWindow};
use super::process_watch::ProcessExitWatcher;
use super::drag_freeze::poll_external_drag_sample;
use super::service_events::{
    apply_effects, cloak_and_freeze_if_minimized, handle_bus_event, prune_dead_windows,
    register_record_bookkeeping,
};
use super::service_render::{
    any_spring_active, render_all_monitors, sync_wgc_tiers, tick_springs,
};
use super::shm_watchdog::WatchdogShmGuard;
use super::sidebar_fan::MonitorSidebarAnimState;
use super::topology::{
    MonitorStageTopology, build_multi_monitor_topology, clamp_window_rect_to_monitor_work_area,
    detect_rdp_or_remote_session, enumerate_monitor_geo_inputs,
};
use super::wgc_capture::WgcCapturePool;
use super::winevent_pump::WinEventPumpGuard;

pub type DismissPopoversFn = Arc<dyn Fn() + Send + Sync>;

pub fn decode_stage_config_json(raw: &str) -> StageManagerConfig {
    serde_json::from_str::<StageManagerConfig>(raw).unwrap_or_default()
}

pub fn encode_stage_config_json(cfg: &StageManagerConfig) -> String {
    serde_json::to_string_pretty(cfg).unwrap_or_else(|_| "{}".to_string())
}

fn config_file_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("rune-mac-shell").join("stage_manager.json"))
}

fn load_config_from_disk() -> StageManagerConfig {
    config_file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| decode_stage_config_json(&s))
        .unwrap_or_default()
}

pub(super) fn save_config_to_disk(cfg: &StageManagerConfig) {
    let Some(path) = config_file_path() else {
        return;
    };
    let json = encode_stage_config_json(cfg);
    let _ = shell_win32::atomic_write_text_file(&path, &json, "stage_manager.json");
}

/// Lock-free runtime handle cloned across UI callbacks, hotkey listener, Dock click router, and safety teardown.
#[derive(Clone)]
pub struct StageManagerHandle {
    pub(super) bus: Arc<LockFreeShellBus>,
    pub(super) config: Arc<ArcSwap<StageManagerConfig>>,
    pub(super) own_hwnds: Arc<Mutex<HashSet<isize>>>,
    pub(super) sidebar_app_keys: Arc<ArcSwap<HashSet<(String, String)>>>,
    pub(super) active_app_keys: Arc<ArcSwap<HashSet<(String, String)>>>,
    pub(super) managed_hwnds: Arc<ArcSwap<HashSet<isize>>>,
    pub(super) hwnd_to_monitor: Arc<ArcSwap<HashMap<isize, String>>>,
    pub(super) shell_anchors: Arc<ArcSwap<Vec<isize>>>,
    pub(super) popover_hwnd: Arc<AtomicIsize>,
    pub(super) desktop_widgets_hwnd: Arc<AtomicIsize>,
    pub(super) desktop_widgets_hwnds: Arc<ArcSwap<Vec<isize>>>,
}

impl StageManagerHandle {
    pub fn current_config(&self) -> StageManagerConfig {
        StageManagerConfig::clone(&self.config.load())
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.config.load().enabled
    }

    pub fn update_config(&self, cfg: StageManagerConfig) {
        self.config.store(Arc::new(cfg.clone()));
        save_config_to_disk(&cfg);
        self.bus.post(BusEvent::ConfigUpdated(cfg));
    }

    pub fn toggle_enabled(&self) -> StageManagerConfig {
        let mut cfg = self.current_config();
        cfg.enabled = !cfg.enabled;
        self.update_config(cfg.clone());
        cfg
    }

    pub fn on_dock_app_click(&self, monitor: &str, app_key: &str, alt_held: bool) {
        self.bus.post(BusEvent::DockAppClick {
            monitor: monitor.to_string(),
            app_key: app_key.to_string(),
            alt_held,
        });
    }

    pub fn eject_or_stash_active_app(&self, monitor: &str, app_key: &str) {
        self.bus.post(BusEvent::DockStashActiveApp {
            monitor: monitor.to_string(),
            app_key: app_key.to_string(),
        });
    }

    pub fn notify_display_changed(&self) {
        self.bus.post(BusEvent::DisplayTopologyChanged);
    }

    pub fn notify_hotkey_toggle(&self) {
        self.bus.post(BusEvent::HotkeyToggleStageManager);
    }

    /// Notifies Stage Manager that active window geometry may have changed (e.g. maximize/restore
    /// or Snap via `Win+Up`), passing `0` to inspect all active-stage windows across monitors.
    pub fn notify_active_window_geometry_changed(&self, hwnd: isize) {
        if !self.is_enabled() {
            return;
        }
        self.bus.post(BusEvent::ActiveWindowGeometryChanged(hwnd));
    }

    pub fn register_own_hwnd(&self, hwnd: isize) {
        if hwnd != 0
            && let Ok(mut set) = self.own_hwnds.lock()
        {
            set.insert(hwnd);
        }
    }

    pub fn unregister_own_hwnd(&self, hwnd: isize) {
        if hwnd != 0
            && let Ok(mut set) = self.own_hwnds.lock()
        {
            set.remove(&hwnd);
        }
    }

    /// Returns `true` wait-free when Stage Manager is enabled and actively manages `hwnd`.
    #[inline]
    pub fn is_enabled_and_manages(&self, hwnd: isize) -> bool {
        self.config.load().enabled && self.managed_hwnds.load().contains(&hwnd)
    }

    #[inline]
    pub fn monitor_for_tracked_hwnd(&self, hwnd: isize) -> Option<String> {
        self.hwnd_to_monitor.load().get(&hwnd).cloned()
    }

    #[inline]
    pub fn is_app_in_active_stage(&self, monitor: &str, app_key: &str) -> bool {
        self.active_app_keys
            .load()
            .contains(&(monitor.to_string(), app_key.to_string()))
    }

    pub fn is_app_in_background_sidebar(&self, monitor: &str, app_key: &str) -> bool {
        self.sidebar_app_keys
            .load()
            .contains(&(monitor.to_string(), app_key.to_string()))
    }

    pub fn shutdown(&self) {
        self.bus.request_shutdown();
    }

    pub fn set_shell_anchors(&self, menubar: isize, dock: isize, popover: isize) {
        self.set_shell_overlay_anchors(vec![menubar, dock, popover], popover);
    }

    pub fn set_shell_overlay_anchors(&self, anchors: Vec<isize>, popover_hwnd: isize) {
        self.popover_hwnd.store(popover_hwnd, Ordering::Release);
        super::winevent_pump::set_popover_open_hint(popover_hwnd != 0);
        let mut dedup = Vec::with_capacity(anchors.len());
        for h in anchors {
            if h != 0 && !dedup.contains(&h) {
                dedup.push(h);
            }
        }
        self.shell_anchors.store(Arc::new(dedup));
    }

    pub fn set_reduce_motion_override(&self, enabled: bool) {
        self.bus.set_reduce_motion_override(enabled);
        self.bus.post(BusEvent::ThemeOrMotionChanged);
    }

    pub fn notify_theme_changed(&self) {
        self.bus.post(BusEvent::ThemeOrMotionChanged);
    }

    pub fn set_desktop_widgets_hwnd(&self, hwnd: isize) {
        self.desktop_widgets_hwnd.store(hwnd, Ordering::Release);
    }

    pub fn set_desktop_widgets_hwnds(&self, hwnds: Vec<isize>) {
        let primary = hwnds.first().copied().unwrap_or(0);
        self.desktop_widgets_hwnd.store(primary, Ordering::Release);
        self.desktop_widgets_hwnds.store(Arc::new(hwnds));
    }

    /// Asynchronously asks desktop widgets to verify Z-order after wallpaper clicks or Stage Manager reveal-desktop.
    pub fn notify_desktop_revealed(&self) {
        let hwnds = self.desktop_widgets_hwnds.load();
        if !hwnds.is_empty() {
            for &hwnd in hwnds.iter() {
                if hwnd != 0 {
                    let _ = shell_compositor::post_desktop_widgets_zorder_sync(hwnd);
                }
            }
            return;
        }
        let hwnd = self.desktop_widgets_hwnd.load(Ordering::Acquire);
        if hwnd != 0 {
            let _ = shell_compositor::post_desktop_widgets_zorder_sync(hwnd);
        }
    }

    pub fn set_overlay_yield_state(
        &self,
        screenshot_yielded: bool,
        non_topmost_target_hwnd: Option<isize>,
        fullscreen_monitor_rects: Vec<(i32, i32, i32, i32)>,
    ) {
        self.bus.set_screenshot_yielded(screenshot_yielded);
        self.bus.post(BusEvent::OverlayYieldChanged {
            screenshot_yielded,
            non_topmost_target_hwnd,
            fullscreen_monitor_rects,
        });
    }

    #[inline]
    pub(super) fn shell_anchors(&self) -> Arc<Vec<isize>> {
        self.shell_anchors.load_full()
    }

    #[inline]
    pub(super) fn popover_hwnd(&self) -> isize {
        self.popover_hwnd.load(Ordering::Acquire)
    }
}

/// Owns the running Stage Manager `T1..T4` worker architecture and joins `T4` on drop.
pub struct StageManagerService {
    handle: StageManagerHandle,
    t4_join: Option<JoinHandle<()>>,
}

impl StageManagerService {
    pub fn start(
        initial_own_hwnds: Vec<isize>,
        dock_icon_lookup: Option<DockIconLookupFn>,
        dismiss_popovers: Option<DismissPopoversFn>,
    ) -> Result<Self, String> {
        let bus = LockFreeShellBus::new().map_err(|e| format!("LockFreeShellBus::new: {e}"))?;
        let initial_cfg = load_config_from_disk();
        let config = Arc::new(ArcSwap::from_pointee(initial_cfg));
        let own_set: HashSet<isize> = initial_own_hwnds.into_iter().filter(|&h| h != 0).collect();
        let own_hwnds = Arc::new(Mutex::new(own_set));
        let sidebar_app_keys = Arc::new(ArcSwap::from_pointee(HashSet::new()));
        let active_app_keys = Arc::new(ArcSwap::from_pointee(HashSet::new()));
        let managed_hwnds = Arc::new(ArcSwap::from_pointee(HashSet::new()));
        let hwnd_to_monitor = Arc::new(ArcSwap::from_pointee(HashMap::new()));
        let shell_anchors = Arc::new(ArcSwap::from_pointee(Vec::new()));
        let popover_hwnd = Arc::new(AtomicIsize::new(0));
        let desktop_widgets_hwnd = Arc::new(AtomicIsize::new(0));
        let desktop_widgets_hwnds = Arc::new(ArcSwap::from_pointee(Vec::new()));

        let handle = StageManagerHandle {
            bus: Arc::clone(&bus),
            config: Arc::clone(&config),
            own_hwnds: Arc::clone(&own_hwnds),
            sidebar_app_keys,
            active_app_keys,
            managed_hwnds,
            hwnd_to_monitor,
            shell_anchors,
            popover_hwnd,
            desktop_widgets_hwnd,
            desktop_widgets_hwnds,
        };
        let t4_handle = handle.clone();
        let t4_join = thread::Builder::new()
            .name("stage-dcomp-t4".into())
            .spawn(move || run_t4_orchestrator(t4_handle, dock_icon_lookup, dismiss_popovers))
            .map_err(|e| format!("spawn stage-dcomp-t4: {e}"))?;

        Ok(Self { handle, t4_join: Some(t4_join) })
    }

    #[inline]
    pub fn handle(&self) -> StageManagerHandle {
        self.handle.clone()
    }
}

impl Drop for StageManagerService {
    fn drop(&mut self) {
        self.handle.shutdown();
        if let Some(j) = self.t4_join.take() {
            let _ = j.join();
        }
    }
}

pub(super) struct OrchestratorState {
    pub(super) handle: StageManagerHandle,
    pub(super) gpu: StageGpuShared,
    pub(super) icons: IconArrayGpuCache,
    pub(super) wgc: WgcCapturePool,
    pub(super) overlays: OverlayHostSet,
    pub(super) cloaks: WindowCloakTable,
    pub(super) flights: ActiveFlightController,
    pub(super) engine: StageManagerEngine,
    pub(super) topo: Vec<MonitorStageTopology>,
    pub(super) is_rdp: bool,
    pub(super) hovered_slot: HashMap<String, Option<usize>>,
    pub(super) hover_springs: HashMap<String, [Spring1D; STAGE_SIDEBAR_MAX_VISIBLE_GROUPS]>,
    pub(super) slot_y_springs: HashMap<String, [Option<Spring1D>; STAGE_SIDEBAR_MAX_VISIBLE_GROUPS]>,
    pub(super) slide_springs: HashMap<String, Spring1D>,
    pub(super) anim_states: HashMap<String, MonitorSidebarAnimState>,
    pub(super) rdp_peek_revealed: HashMap<String, bool>,
    pub(super) wake_expanded: HashMap<String, bool>,
    pub(super) wake_collapse_deadline: HashMap<String, Instant>,
    pub(super) pending_cloak_after_frame0: Vec<(String, Vec<isize>, Instant)>,
    pub(super) drag_visuals: StageDragVisualState,
    pub(super) last_drag_sample_at: Option<Instant>,
    pub(super) wgc_resume_after: Option<Instant>,
    pub(super) pending_post_drag_wgc_hwnd: Option<isize>,
    pub(super) proc_watch: ProcessExitWatcher,
    pub(super) saved_desk_rect_px: HashMap<isize, (i32, i32, i32, i32)>,
    pub(super) last_liveness_sweep_at: Instant,
    pub(super) dismiss_popovers: Option<DismissPopoversFn>,
    pub(super) dirty_monitors: HashSet<String>,
    pub(super) screenshot_yielded: bool,
    pub(super) screenshot_non_topmost_target: Option<isize>,
    pub(super) fullscreen_monitor_rects: Vec<(i32, i32, i32, i32)>,
    pub(super) wal: Option<WatchdogShmGuard>,
    pub(super) _icon_worker: StaIconWorker,
    pub(super) _winevent_guard: WinEventPumpGuard,
    pub(super) mouse_hook: MouseSeamHookGuard,
}

impl OrchestratorState {
    #[inline]
    pub(super) fn mark_monitor_dirty(&mut self, monitor: &str) {
        if !monitor.is_empty() {
            self.dirty_monitors.insert(monitor.to_string());
        }
    }

    pub(super) fn mark_all_monitors_dirty(&mut self) {
        for m in &self.topo {
            self.dirty_monitors.insert(m.device.clone());
        }
    }

    #[inline]
    pub(super) fn effective_reduce_motion(&self) -> bool {
        self.handle.bus.is_reduce_motion_override() || query_system_reduce_motion()
    }
}

fn run_t4_orchestrator(
    handle: StageManagerHandle,
    dock_icon_lookup: Option<DockIconLookupFn>,
    dismiss_popovers: Option<DismissPopoversFn>,
) {
    let _dpi_guard = ThreadDpiAwarenessGuard::enter_per_monitor_v2();
    let Ok(gpu) = StageGpuShared::new() else {
        return;
    };
    let Ok(icons) = IconArrayGpuCache::new(&gpu) else {
        return;
    };

    let wal = WatchdogShmGuard::create_and_spawn().ok();
    let icon_worker = StaIconWorker::spawn(Arc::clone(&handle.bus), dock_icon_lookup);
    let winevent_guard = WinEventPumpGuard::start(Arc::clone(&handle.bus));
    let mouse_hook = MouseSeamHookGuard::start(Arc::clone(&handle.bus));
    let initial_cfg = handle.current_config();

    handle.bus.set_stage_enabled(initial_cfg.enabled);
    let mut st = OrchestratorState {
        wgc: WgcCapturePool::new(Arc::clone(&handle.bus)),
        gpu,
        icons,
        overlays: OverlayHostSet::new(),
        cloaks: WindowCloakTable::default(),
        flights: ActiveFlightController::default(),
        engine: StageManagerEngine::new(initial_cfg.clone()),
        topo: Vec::new(),
        is_rdp: detect_rdp_or_remote_session(),
        hovered_slot: HashMap::new(),
        hover_springs: HashMap::new(),
        slot_y_springs: HashMap::new(),
        slide_springs: HashMap::new(),
        anim_states: HashMap::new(),
        rdp_peek_revealed: HashMap::new(),
        wake_expanded: HashMap::new(),
        wake_collapse_deadline: HashMap::new(),
        pending_cloak_after_frame0: Vec::new(),
        drag_visuals: StageDragVisualState::default(),
        last_drag_sample_at: None,
        wgc_resume_after: None,
        pending_post_drag_wgc_hwnd: None,
        proc_watch: ProcessExitWatcher::default(),
        saved_desk_rect_px: HashMap::new(),
        last_liveness_sweep_at: Instant::now(),
        dismiss_popovers,
        dirty_monitors: HashSet::new(),
        screenshot_yielded: false,
        screenshot_non_topmost_target: None,
        fullscreen_monitor_rects: Vec::new(),
        wal,
        _icon_worker: icon_worker,
        _winevent_guard: winevent_guard,
        mouse_hook,
        handle,
    };

    rebuild_topology_and_hosts(&mut st);
    if initial_cfg.enabled {
        sync_all_windows_initial(&mut st);
        let eff = st.engine.enable_all();
        apply_effects(&mut st, eff);
    }

    run_t4_event_loop(&mut st);

    shell_compositor::set_shell_overlay_topmost_drag_paused(false);
    st.handle.bus.set_wgc_drag_paused(false);
    st.handle.bus.set_screenshot_yielded(false);
    let eff = st.engine.disable_all();
    apply_effects(&mut st, eff);
    let lingering = st.cloaks.cloaked_hwnds();
    if !lingering.is_empty() {
        reveal_incoming_group_atomically(&lingering, None, &mut st.cloaks, st.wal.as_ref());
    }
    st.proc_watch.clear_all();
    if st.overlays.hide_all() {
        st.gpu.commit_dcomp();
    }
    st.wgc.close_all();
}

#[inline]
pub(super) fn should_prune_before_bus_event(ev: &BusEvent, in_move_size: bool) -> bool {
    !in_move_size
        && !matches!(
            ev,
            BusEvent::Shutdown
                | BusEvent::ExternalPointerDown { .. }
                | BusEvent::ExternalPointerClick { .. }
                | BusEvent::OverlayHoverMove { .. }
                | BusEvent::OverlayHoverMovePx { .. }
                | BusEvent::OverlayHoverLeave { .. }
                | BusEvent::WinMoveSizeStart(_)
                | BusEvent::WinMoveSizeEnd(_)
                | BusEvent::ActiveWindowGeometryChanged(_)
                | BusEvent::ThemeOrMotionChanged
                | BusEvent::OverlayYieldChanged { .. }
        )
}

/// Computes the next wake timeout in milliseconds for the T4 orchestrator wait loop.
fn compute_t4_wait_timeout_ms(
    st: &OrchestratorState,
    now_wait: Instant,
    in_move_size: bool,
    titlebar_drag: bool,
) -> u32 {
    if titlebar_drag {
        return 32;
    }
    if in_move_size {
        return INFINITE;
    }
    let animating = st.flights.is_animating()
        || any_spring_active(st)
        || !st.pending_cloak_after_frame0.is_empty();
    if animating {
        return 8;
    }
    let mut next_ms: Option<u32> = st.wake_collapse_deadline.values().min().map(|&dl| {
        dl.saturating_duration_since(now_wait).as_millis().clamp(8, 260) as u32
    });
    if let Some(resume_dl) = st.wgc_resume_after {
        let wgc_ms = resume_dl
            .saturating_duration_since(now_wait)
            .as_millis()
            .clamp(8, 1200) as u32;
        next_ms = Some(next_ms.map_or(wgc_ms, |w| w.min(wgc_ms)));
    }
    if st.engine.config.enabled && !st.engine.windows.is_empty() {
        let sweep_due = st.last_liveness_sweep_at + Duration::from_millis(1000);
        let sweep_ms = sweep_due
            .saturating_duration_since(now_wait)
            .as_millis()
            .clamp(8, 1000) as u32;
        next_ms = Some(next_ms.map_or(sweep_ms, |w| w.min(sweep_ms)));
    }
    next_ms.unwrap_or(INFINITE)
}

fn run_t4_event_loop(st: &mut OrchestratorState) {
    let mut last_tick = Instant::now();
    loop {
        let now_wait = Instant::now();
        let in_move_size = st.drag_visuals.external.is_some();
        let titlebar_drag = st
            .drag_visuals
            .external
            .as_ref()
            .is_some_and(|e| e.intent == super::drag_overlay::DragIntent::TitlebarMove);
        let timeout_ms = compute_t4_wait_timeout_ms(st, now_wait, in_move_size, titlebar_drag);
        let wake_handles = [st.handle.bus.wake_handle()];
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(
                Some(&wake_handles),
                timeout_ms,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
        pump_t4_thread_messages();
        if st.handle.bus.is_shutdown() {
            break;
        }

        let mut should_break = false;
        let mut pruned_this_batch = false;
        while let Some(ev) = st.handle.bus.try_pop_event() {
            if matches!(ev, BusEvent::Shutdown) {
                should_break = true;
                break;
            }
            if matches!(ev, BusEvent::ExternalPointerDown { .. }) && st.handle.popover_hwnd() == 0 {
                continue;
            }
            if !pruned_this_batch
                && should_prune_before_bus_event(&ev, st.drag_visuals.external.is_some())
            {
                prune_dead_windows(st);
                pruned_this_batch = true;
            }
            handle_bus_event(st, ev);
        }
        if should_break || st.handle.bus.is_shutdown() {
            break;
        }

        let now = Instant::now();
        let in_move_size_now = st.drag_visuals.external.is_some();
        if st.engine.config.enabled
            && !in_move_size_now
            && !st.engine.windows.is_empty()
            && now.saturating_duration_since(st.last_liveness_sweep_at) >= Duration::from_millis(1000)
        {
            prune_dead_windows(st);
        }
        let dt = now.saturating_duration_since(last_tick).as_secs_f32().clamp(0.001, 0.064);
        last_tick = now;

        drain_pending_cloaks_after_frame0(st, now);
        if st
            .drag_visuals
            .external
            .as_ref()
            .is_some_and(|e| e.intent == super::drag_overlay::DragIntent::TitlebarMove)
            && st
                .last_drag_sample_at
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(32))
        {
            st.last_drag_sample_at = Some(now);
            poll_external_drag_sample(st);
        }

        process_wake_collapse_deadlines(st, now);
        if !in_move_size_now {
            super::service_sidebar_input::reconcile_stale_sidebar_hover(st);
        }
        if !in_move_size_now && st.wgc_resume_after.is_some() {
            let cancelled = is_effective_drag_active()
                || is_left_mouse_button_down()
                || super::drag_freeze::was_resize_wgc_cancelled_by_pointer();
            if cancelled {
                super::drag_freeze::disarm_resize_wgc_debounce();
                st.wgc_resume_after = None;
                st.pending_post_drag_wgc_hwnd = None;
                if !is_effective_drag_active() {
                    st.wgc.resume_after_drag(None);
                }
            } else if st.wgc_resume_after.is_some_and(|dl| now >= dl) {
                super::drag_freeze::disarm_resize_wgc_debounce();
                st.wgc_resume_after = None;
                let refresh_hwnd = st.pending_post_drag_wgc_hwnd.take();
                st.wgc.resume_after_drag(refresh_hwnd);
            }
        }
        if st.engine.config.enabled && !in_move_size_now && st.wgc_resume_after.is_none() {
            sync_wgc_tiers(st, now);
            let updated_hwnds = st.wgc.drain_dirty_slots(&st.gpu, now);
            for h in updated_hwnds {
                if let Some(mon) = st.engine.windows.get(&h).map(|r| r.monitor_device.clone())
                    && st.overlays.sidebars.get(&mon).is_some_and(|s| s.is_visible_expanded())
                {
                    st.mark_monitor_dirty(&mon);
                }
            }
        }

        let reduce_motion = st.effective_reduce_motion();
        let (arrived_in_by_mon, arrived_out) = st.flights.tick(dt, reduce_motion, &st.wgc, now);
        process_flight_arrivals(st, arrived_in_by_mon, arrived_out);

        for mon in tick_springs(st, dt, reduce_motion) {
            st.mark_monitor_dirty(&mon);
        }
        let flight_mons: Vec<String> = st.flights.flights.iter().map(|fw| fw.monitor.clone()).collect();
        for mon in flight_mons {
            st.mark_monitor_dirty(&mon);
        }
        if !in_move_size_now {
            let visible_flights: Vec<String> = st
                .overlays
                .flights
                .iter()
                .filter(|&(_, win)| win.is_visible())
                .map(|(mon, _)| mon.clone())
                .collect();
            for mon in visible_flights {
                st.mark_monitor_dirty(&mon);
            }
        }

        if !st.dirty_monitors.is_empty() {
            render_all_monitors(st);
        }
    }
}

fn drain_pending_cloaks_after_frame0(st: &mut OrchestratorState, now: Instant) {
    if st.pending_cloak_after_frame0.is_empty() {
        return;
    }
    let mut keep = Vec::new();
    let items = std::mem::take(&mut st.pending_cloak_after_frame0);
    for (mon, hwnds, armed_at) in items {
        if now.saturating_duration_since(armed_at) >= Duration::from_millis(4) {
            for h in hwnds {
                let _ = cloak_and_freeze_if_minimized(st, h);
            }
            st.mark_monitor_dirty(&mon);
        } else {
            keep.push((mon, hwnds, armed_at));
        }
    }
    st.pending_cloak_after_frame0 = keep;
}

fn process_wake_collapse_deadlines(st: &mut OrchestratorState, now: Instant) {
    let due: Vec<String> = st
        .wake_collapse_deadline
        .iter()
        .filter_map(|(mon, &dl)| if now >= dl { Some(mon.clone()) } else { None })
        .collect();
    if due.is_empty() {
        return;
    }
    let mut pt = POINT::default();
    let has_pt = unsafe { GetCursorPos(&mut pt) }.is_ok();
    for mon in due {
        if has_pt && let Some(topo) = st.topo.iter().find(|t| t.device == mon) {
            let scale = topo.scale.max(0.5);
            let mx_dip = (pt.x - topo.monitor_rect_phys.0) as f32 / scale;
            let my_dip = (pt.y - topo.monitor_rect_phys.1) as f32 / scale;
            let mon_w = topo.monitor_rect_dip.width();
            let mon_h = topo.monitor_rect_dip.height();
            let active_w = st
                .anim_states
                .get(&mon)
                .map_or(STAGE_SIDEBAR_WINDOW_WIDTH_DIP, |a| a.expanded_canvas_w_dip)
                + 24.0;
            let keep_open = (0.0..=mon_h).contains(&my_dip)
                && match topo.edge {
                    SidebarEdge::Left => (-4.0..=active_w).contains(&mx_dip),
                    SidebarEdge::Right => ((mon_w - active_w)..=(mon_w + 4.0)).contains(&mx_dip),
                };
            if keep_open {
                st.wake_collapse_deadline
                    .insert(mon, now + Duration::from_millis(120));
                continue;
            }
        }
        st.wake_collapse_deadline.remove(&mon);
        st.wake_expanded.insert(mon.clone(), false);
        st.mark_monitor_dirty(&mon);
    }
}

fn process_flight_arrivals(
    st: &mut OrchestratorState,
    arrived_in_by_mon: Vec<(String, Vec<isize>)>,
    arrived_out: Vec<isize>,
) {
    let now_ms = now_epoch_ms();
    for (mon, in_hwnds) in arrived_in_by_mon {
        if !in_hwnds.is_empty() {
            let (ordered_hwnds, focus) =
                super::flight_ctrl::resolve_landing_zorder_and_focus(&st.engine, &mon, &in_hwnds);
            st.engine.on_flight_landing(&mon, &ordered_hwnds, now_ms);
            reveal_incoming_group_atomically(
                &ordered_hwnds,
                focus,
                &mut st.cloaks,
                st.wal.as_ref(),
            );
            if let Some(topo) = st.topo.iter().find(|t| t.device == mon).cloned() {
                for &h in &ordered_hwnds {
                    if let Some(rec) = st.engine.windows.get_mut(&h) {
                        let mut rc = RECT::default();
                        if unsafe { GetWindowRect(HWND(h as *mut std::ffi::c_void), &mut rc) }.is_ok() {
                            let cur_px = (rc.left, rc.top, rc.right, rc.bottom);
                            if let Some(fix_px) = clamp_window_rect_to_monitor_work_area(
                                cur_px,
                                st.saved_desk_rect_px.get(&h).copied(),
                                topo.work_rect_phys,
                            ) {
                                unsafe {
                                    let _ = SetWindowPos(
                                        HWND(h as *mut std::ffi::c_void),
                                        None,
                                        fix_px.0,
                                        fix_px.1,
                                        (fix_px.2 - fix_px.0).max(120),
                                        (fix_px.3 - fix_px.1).max(80),
                                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                                    );
                                }
                                st.saved_desk_rect_px.insert(h, fix_px);
                                rec.desktop_rect_dip = rect_phys_to_dip(
                                    fix_px.0,
                                    fix_px.1,
                                    fix_px.2,
                                    fix_px.3,
                                    rec.dpi_scale,
                                );
                            }
                        }
                    }
                }
            }
            for &h in &ordered_hwnds {
                st.wgc.unfreeze_thumbnail(h);
            }
            st.mark_monitor_dirty(&mon);
        }
    }
    for h in arrived_out {
        let _ = cloak_and_freeze_if_minimized(st, h);
        if let Some(mon) = st.engine.windows.get(&h).map(|r| r.monitor_device.clone()) {
            st.mark_monitor_dirty(&mon);
        }
    }
    let active_mons: Vec<String> = st.engine.workspaces.keys().cloned().collect();
    for mon in active_mons {
        if let Some(ws) = st.engine.workspaces.get_mut(&mon)
            && ws.transition_in_progress
            && !st.flights.is_animating_monitor(&mon)
        {
            ws.transition_in_progress = false;
            ws.transition_started_ms = 0;
        }
    }
}

fn pump_t4_thread_messages() {
    let mut msg = MSG::default();
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
}

pub(super) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn snapshot_own_hwnds(st: &OrchestratorState) -> HashSet<isize> {
    let mut set = st
        .handle
        .own_hwnds
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    st.overlays.collect_own_hwnds(&mut set);
    set
}

pub(super) fn sync_all_windows_initial(st: &mut OrchestratorState) {
    let own = snapshot_own_hwnds(st);
    let cloaked_set: HashSet<isize> = st.cloaks.cloaked_hwnds().into_iter().collect();
    for rec in enumerate_stage_windows(&own, &cloaked_set) {
        register_record_bookkeeping(st, &rec);
        let eff = st.engine.upsert_window(rec);
        apply_effects(st, eff);
    }
}

pub(super) fn rebuild_topology_and_hosts(st: &mut OrchestratorState) {
    st.topo = build_multi_monitor_topology(
        &enumerate_monitor_geo_inputs(),
        st.engine.config.force_left_on_all_monitors,
    );
    let active_names: Vec<String> = st.topo.iter().map(|m| m.device.clone()).collect();
    st.overlays.retain_monitors(&active_names);
    for m in &st.topo {
        let preset = st.engine.config.spring_preset;
        st.hover_springs.entry(m.device.clone()).or_insert_with(|| {
            std::array::from_fn(|_| Spring1D::hover_for_preset(0.0, preset))
        });
        st.anim_states
            .entry(m.device.clone())
            .or_insert_with(|| MonitorSidebarAnimState::new(preset));
        st.slide_springs
            .entry(m.device.clone())
            .or_insert_with(|| Spring1D::sidebar_slide(1.0));
        if !st.overlays.sidebars.contains_key(&m.device)
            && let Ok(sidebar) = StageSidebarWindow::new(
                &st.gpu,
                m.device.clone(),
                (m.monitor_rect_phys.0, m.monitor_rect_phys.1),
                m.scale,
                Arc::clone(&st.handle.bus),
            )
        {
            st.overlays.sidebars.insert(m.device.clone(), sidebar);
        }
        if !st.overlays.flights.contains_key(&m.device) {
            let size_phys = compute_physical_swapchain_size(
                m.monitor_rect_dip.width(),
                m.monitor_rect_dip.height(),
                m.scale,
            );
            if let Ok(flight) = StageFlightCanvasWindow::new(
                &st.gpu,
                (m.monitor_rect_phys.0, m.monitor_rect_phys.1),
                size_phys,
            ) {
                st.overlays.flights.insert(m.device.clone(), flight);
            }
        }
    }
    st.mark_all_monitors_dirty();
    publish_seams_to_bus(st);
}

pub(super) fn publish_seams_to_bus(st: &OrchestratorState) {
    let barriers = st.topo.iter().filter_map(|m| m.barrier).collect::<Vec<_>>();
    let want_hook = st.engine.config.enabled
        && (!barriers.is_empty() || st.engine.config.click_wallpaper_to_reveal_desktop);
    st.handle.bus.publish_seams(SeamBarrierSnapshot {
        enabled: st.engine.config.enabled,
        is_rdp_session: st.is_rdp,
        is_elevated_drag_exempt: false,
        barriers,
    });
    st.mouse_hook
        .sync_requirements(want_hook, st.engine.config.click_wallpaper_to_reveal_desktop);
}

pub(super) fn handle_overlay_yield_changed(
    st: &mut OrchestratorState,
    screenshot_yielded: bool,
    non_topmost_target_hwnd: Option<isize>,
    fullscreen_monitor_rects: Vec<(i32, i32, i32, i32)>,
) {
    st.handle.bus.set_screenshot_yielded(screenshot_yielded);
    let was_yielded = st.screenshot_yielded;
    let prev_target = st.screenshot_non_topmost_target;
    let fs_changed = st.fullscreen_monitor_rects != fullscreen_monitor_rects;

    st.screenshot_yielded = screenshot_yielded;
    st.screenshot_non_topmost_target = non_topmost_target_hwnd;
    st.fullscreen_monitor_rects = fullscreen_monitor_rects;

    if screenshot_yielded {
        let mons: Vec<String> = st.topo.iter().map(|t| t.device.clone()).collect();
        for mon in mons {
            super::service_sidebar_input::clear_monitor_sidebar_hover_state(st, &mon);
        }
        if !was_yielded || prev_target != non_topmost_target_hwnd {
            st.overlays.demote_all_below_screenshot(non_topmost_target_hwnd);
        }
        if !was_yielded || fs_changed {
            st.mark_all_monitors_dirty();
        }
    } else if was_yielded {
        let anchors = st.handle.shell_anchors();
        st.overlays.restore_all_zorder_below_shell(&anchors);
        st.mark_all_monitors_dirty();
    } else if fs_changed {
        st.mark_all_monitors_dirty();
    }
}
