use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use shell_compositor::{
    MAX_SAFE_WINDOW_EXTENT_PX, configure_menubar_overlay_window, configure_shell_overlay_window,
    ensure_menubar_overlay_topmost_interactive, ensure_shell_overlay_topmost, get_hwnd_dpi_scale,
    get_window_rect_px, notify_window_geometry_sync, notify_window_geometry_sync_at,
    reposition_window_px_atomic,
};
use shell_ui::compute_dock_pill_bounds_for_layout_with_metrics;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};

use crate::layout::{ShellWindowLayout, validate_surface_size_px};
use crate::state::ShellRuntime;

use super::super::menubar_compositor::{
    MENUBAR_COMPOSITOR_SLOT, secondary_menubar_compositor_for_monitor,
};
use super::state::DockCompositorState;
use super::vsync_bridge::{
    keep_open_popover_above_dock, publish_dock_vsync_dpi, reset_dock_vsync_hit_cache,
};

/// Explicit live primary-monitor width in DIPs (stored as `f32::to_bits`, `0` in headless
/// single-window mode) so `App::on_window_geometry` (plain `fn` pointer) always feeds the true
/// monitor width into `DockState::set_monitor_width_dip` instead of the bucketed SwapChain width.
pub(crate) static DOCK_LIVE_MONITOR_WIDTH_DIP_BITS: AtomicU32 = AtomicU32::new(0);

#[inline]
pub(crate) fn publish_live_dock_monitor_width_dip(monitor_width_dip: f32) {
    if monitor_width_dip.is_finite() && monitor_width_dip > 0.0 {
        DOCK_LIVE_MONITOR_WIDTH_DIP_BITS.store(monitor_width_dip.to_bits(), Ordering::Release);
    }
}

#[inline]
pub(crate) fn is_escape_key_down() -> bool {
    // SAFETY: Read-only key-state query; negative return indicates the MSB (`0x8000`) is set.
    unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) < 0 }
}

pub(crate) type DockBlankRightClickCb = Arc<dyn Fn(f32) + Send + Sync>;

/// Callback slot cleared on exit so right-clicking blank Dock pill area (dividers / end-cap
/// padding, outside any icon) opens the localized Dock Settings context menu on the triggering
/// monitor.
pub(crate) static DOCK_BLANK_RCLICK_SLOT: OnceLock<Mutex<Option<DockBlankRightClickCb>>> =
    OnceLock::new();

pub(crate) type MultiMonitorReconcileCb = Arc<dyn Fn() + Send + Sync>;

/// STA UI-thread multi-monitor MenuBar & topology reconciliation callback invoked from
/// [`super::vsync_bridge::shell_dock_poll`] whenever a debounced (`400 ms`) monitor hot-plug /
/// DPI change comes due.
pub(crate) static MULTI_MONITOR_RECONCILE_SLOT: OnceLock<Mutex<Option<MultiMonitorReconcileCb>>> =
    OnceLock::new();

pub(crate) type DockIconDrainCb = Arc<dyn Fn() -> bool + Send + Sync>;

/// Non-blocking callback draining freshly extracted background Dock/Trash/Downloads icons into
/// shared `rune::Pixels` textures on Rune's STA UI thread (zero Frame-0 stall).
pub(crate) static DOCK_ICON_DRAIN_SLOT: OnceLock<Mutex<Option<DockIconDrainCb>>> = OnceLock::new();

/// Global slot cleared on exit holding the singleton `DockCompositorState` so top-level
/// `WM_APP_STATE_UPDATED` (`DockSurfaceEvent::StateUpdated`) can execute lock-free atomic
/// `SetWindowPos` and deferred DPI/surface resync outside all `Mutex`/`RwLock`/`RefCell` borrows.
pub(crate) static DOCK_COMPOSITOR_SLOT: OnceLock<Mutex<Option<Arc<Mutex<DockCompositorState>>>>> =
    OnceLock::new();

/// Post-reposition visual state action applied cleanly after the Dock HWND settles atomically on
/// its target monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingDockPostAction {
    AnimatePresent { duration_ms: u32, fade_ms: u32 },
    WakeFromHomeIndicator,
    SnapHidden { remain_hidden: bool },
}

/// Lock-free queued atomic reposition request for the singleton Dock `HWND`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingDockReposition {
    pub(crate) layout: ShellWindowLayout,
    pub(crate) preserve_zorder: bool,
    pub(crate) post_action: Option<PendingDockPostAction>,
}

/// Deferred next-turn DPI / `wgpu::Surface` resync applied after atomic `SetWindowPos` completes
/// and all synchronous `WM_DPICHANGED` / `WM_SIZE` messages have settled.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingDockDpiSync {
    pub(crate) target_scale: f64,
    pub(crate) expected_rect_px: (i32, i32, i32, i32),
    pub(crate) target_size_dip: (f32, f32),
    pub(crate) target_monitor_width_dip: f32,
}

pub(crate) static PENDING_DOCK_REPOSITION: OnceLock<Mutex<Option<PendingDockReposition>>> =
    OnceLock::new();
pub(crate) static PENDING_DOCK_DPI_SYNC: OnceLock<Mutex<Option<PendingDockDpiSync>>> =
    OnceLock::new();

#[inline]
pub(crate) fn has_pending_dock_reposition_or_dpi_sync() -> bool {
    let has_repo = PENDING_DOCK_REPOSITION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some();
    if has_repo {
        return true;
    }
    PENDING_DOCK_DPI_SYNC
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

/// Executes a SINGLE atomic `SetWindowPos` applying both `(x, y)` and `(width, height)` together
/// under `shell_compositor::RepositionGuard` (`SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING`),
/// optionally re-asserting `HWND_TOPMOST` afterward when `!preserve_zorder`.
///
/// MUST ONLY be called with ZERO `Mutex` / `RwLock` / `RefCell` locks held on the calling thread.
pub(crate) fn atomic_set_window_rect_px_unlocked(
    hwnd: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    preserve_zorder: bool,
) -> bool {
    if hwnd == 0
        || width <= 0
        || height <= 0
        || width > MAX_SAFE_WINDOW_EXTENT_PX
        || height > MAX_SAFE_WINDOW_EXTENT_PX
    {
        return false;
    }
    if !validate_surface_size_px(width as u32, height as u32) {
        return false;
    }
    match reposition_window_px_atomic(hwnd, x, y, width, height) {
        Ok(()) => {
            if !preserve_zorder {
                let _ = ensure_shell_overlay_topmost(hwnd);
            }
            true
        }
        Err(err) => {
            eprintln!("[shell-app] reposition_window_px_atomic(hwnd=0x{hwnd:x}) failed: {err}");
            false
        }
    }
}

/// Configures overlay styles and initial physical pixel bounds for a newly created Dock `HWND`
/// BEFORE acquiring `Mutex<DockCompositorState>`.
pub(crate) fn prepare_dock_hwnd_unlocked(hwnd: isize, layout: ShellWindowLayout) {
    if hwnd == 0 {
        return;
    }
    if let Err(err) = configure_shell_overlay_window(hwnd) {
        eprintln!("[shell-app] Dock configure_shell_overlay_window failed: {err}");
    }
    if let Some((x, y, w, h)) = layout.dock_hwnd_target_rect_px() {
        let _ = atomic_set_window_rect_px_unlocked(hwnd, x, y, w, h, false);
    }
}

/// Re-asserts `HWND_TOPMOST` and zero `WS_EX_TRANSPARENT` on every live primary and secondary
/// `MenuBar` whose monitor is not currently hosting a TrueFullscreen window.
pub(crate) fn reassert_non_fullscreen_menubars_topmost(runtime: &ShellRuntime) {
    for (mb_hmon, mb_hwnd) in runtime.all_menubar_hwnds_with_monitors() {
        if !runtime.is_monitor_fullscreen(mb_hmon) {
            let _ = ensure_menubar_overlay_topmost_interactive(mb_hwnd);
        }
    }
}

/// Re-asserts `HWND_TOPMOST` (without activating) on every currently visible per-monitor
/// `HomeIndicator` overlay via `ensure_shell_overlay_topmost`'s idempotent `needs_topmost_raise`
/// precheck.
pub(crate) fn reassert_visible_home_indicators_topmost(runtime: &ShellRuntime) {
    for (hmon, hi_hwnd) in runtime.all_home_indicator_hwnds_with_monitors() {
        if hi_hwnd == 0 || runtime.is_game_mode_locked_on_monitor(hmon) {
            continue;
        }
        let visible = unsafe {
            windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(
                windows::Win32::Foundation::HWND(hi_hwnd as _),
            )
            .as_bool()
        };
        if visible {
            let _ = shell_compositor::ensure_shell_overlay_topmost(hi_hwnd);
        }
    }
}

/// Ensures an open fullscreen Launchpad window stays above persistent shell chrome (MenuBar,
/// HomeIndicator, Dock) after coalesced topmost reassertions.
pub(crate) fn keep_visible_fullscreen_launchpad_topmost(runtime: &ShellRuntime) {
    if !runtime.launchpad_fullscreen() {
        return;
    }
    let hwnd = runtime.apps_launcher_hwnd();
    if hwnd == 0 {
        return;
    }
    let visible = unsafe {
        windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(
            windows::Win32::Foundation::HWND(hwnd as _),
        )
        .as_bool()
    };
    if visible {
        let _ = shell_compositor::ensure_shell_overlay_topmost(hwnd);
    }
}

/// Configures overlay styles and initial physical pixel bounds for a newly created MenuBar `HWND`
/// BEFORE acquiring `Mutex<MenuBarCompositorState>`.
pub(crate) fn prepare_menubar_hwnd_unlocked(hwnd: isize, layout: ShellWindowLayout) {
    if hwnd == 0 {
        return;
    }
    if let Err(err) = configure_menubar_overlay_window(hwnd) {
        eprintln!("[shell-app] MenuBar configure_menubar_overlay_window failed: {err}");
    }
    if validate_surface_size_px(layout.menubar_size_px.0, layout.menubar_size_px.1) {
        let _ = atomic_set_window_rect_px_unlocked(
            hwnd,
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_size_px.0 as i32,
            layout.menubar_size_px.1 as i32,
            true,
        );
    }
    let _ = ensure_menubar_overlay_topmost_interactive(hwnd);
}

/// Enqueues an atomic UI-thread Dock reposition (`SetWindowPos`) executed outside ALL locks and
/// Rune borrows on the next `WM_APP_STATE_UPDATED` pump tick.
pub(crate) fn enqueue_dock_reposition(
    req: PendingDockReposition,
    dock_comp: Option<&Arc<Mutex<DockCompositorState>>>,
    runtime: &ShellRuntime,
) {
    {
        let mut slot = PENDING_DOCK_REPOSITION
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = Some(req);
    }
    if let Some(dc_arc) = dock_comp
        && let Ok(dc) = dc_arc.try_lock()
    {
        let _ = dc.post_state_updated();
        return;
    }
    runtime.wake_dock_surface();
}

fn apply_pending_dock_reposition_phase1(
    runtime: &Arc<ShellRuntime>,
    dc_arc: &Arc<Mutex<DockCompositorState>>,
    req: PendingDockReposition,
) {
    let Some((x, y, w, h)) = req.layout.dock_hwnd_target_rect_px() else {
        return;
    };
    let target_scale_f32 = (req.layout.scale as f32).max(0.5);
    let hwnd = {
        let mut dc = dc_arc.lock().unwrap_or_else(|e| e.into_inner());
        if dc.hwnd == 0 {
            return;
        }
        dc.apply_layout_metadata_only(req.layout, (x, y), (w, h), target_scale_f32);
        dc.hwnd
    };
    // ALL locks are now released!
    reset_dock_vsync_hit_cache();
    publish_dock_vsync_dpi(target_scale_f32);
    runtime.publish_dock_window_pos((x, y));

    let moved = atomic_set_window_rect_px_unlocked(hwnd, x, y, w, h, req.preserve_zorder);
    let live_scale = if moved {
        get_hwnd_dpi_scale(hwnd).max(0.5)
    } else {
        target_scale_f32
    };
    publish_dock_vsync_dpi(live_scale);

    {
        let mut dc = dc_arc.lock().unwrap_or_else(|e| e.into_inner());
        dc.dpi_scale = live_scale;
        if let Some(ref sub) = dc.subclass {
            sub.set_cached_dpi_scale(live_scale);
        }
        if let Some(post) = req.post_action {
            let resting_fallback = compute_dock_pill_bounds_for_layout_with_metrics(
                req.layout.dock_size_dip.0,
                req.layout.dock_size_dip.1,
                runtime.dock_entries.read().map(|g| g.len()).unwrap_or(0),
                &req.layout.dock_layout_config,
                &req.layout.dock_scale_metrics(),
            );
            match post {
                PendingDockPostAction::AnimatePresent { .. }
                | PendingDockPostAction::WakeFromHomeIndicator => {
                    dc.set_fullscreen_hidden(false, false, resting_fallback);
                    dc.set_auto_hidden(false);
                }
                PendingDockPostAction::SnapHidden { remain_hidden } => {
                    dc.set_fullscreen_hidden(false, remain_hidden, resting_fallback);
                    dc.set_auto_hidden(remain_hidden);
                }
            }
        } else if let Some(bounds) = dc.latest_bounds {
            dc.apply_bounds(bounds);
        }
    }

    // Queue pure Rune UI state update (NO `SetWindowPos` or compositor locks inside!).
    let rt_snap = Arc::clone(runtime);
    let (dw, dh) = req.layout.dock_size_dip;
    let mw = req.layout.monitor_width_dip();
    let post_action = req.post_action;
    runtime.dock_handle.update(move |state, _| {
        state.set_pixel_scale(live_scale);
        state.set_monitor_width_dip(mw);
        state.set_window_size(dw, dh);
        match post_action {
            Some(PendingDockPostAction::AnimatePresent {
                duration_ms,
                fade_ms,
            }) => {
                state.start_migration_present(duration_ms, fade_ms);
            }
            Some(PendingDockPostAction::WakeFromHomeIndicator) => {
                state.wake_from_home_indicator();
            }
            Some(PendingDockPostAction::SnapHidden { remain_hidden }) => {
                state.snap_auto_hidden(remain_hidden);
            }
            None => {}
        }
        rt_snap.sync_dock_live_hit_snapshot(state);
    });

    // Schedule deferred clean-turn DPI/surface resync on the next message-loop pump tick.
    {
        let mut dpi_slot = PENDING_DOCK_DPI_SYNC
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *dpi_slot = Some(PendingDockDpiSync {
            target_scale: req.layout.scale,
            expected_rect_px: (x, y, w, h),
            target_size_dip: (dw, dh),
            target_monitor_width_dip: mw,
        });
    }
    if let Ok(dc) = dc_arc.lock() {
        let _ = dc.post_state_updated();
    }
}

fn apply_pending_dock_dpi_sync_phase2(
    runtime: &Arc<ShellRuntime>,
    dc_arc: &Arc<Mutex<DockCompositorState>>,
) {
    // Consumes BOTH explicit `PENDING_DOCK_DPI_SYNC` and `ClickThroughSubclass`'s lock-free
    // `PendingDpiSlot` populated during `RepositionGuard`.
    let pending_dpi = PENDING_DOCK_DPI_SYNC
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let (hwnd, dpi_slot_opt) = {
        let dc = dc_arc.lock().unwrap_or_else(|e| e.into_inner());
        (dc.hwnd, dc.pending_dpi_slot.clone())
    };
    if hwnd == 0 {
        return;
    }
    let deferred_dpi = dpi_slot_opt
        .as_ref()
        .and_then(|s| s.take_pending_dpi_change());
    let deferred_geom = dpi_slot_opt
        .as_ref()
        .and_then(|s| s.take_pending_geometry_change());
    if pending_dpi.is_none() && deferred_dpi.is_none() && deferred_geom.is_none() {
        return;
    }
    let target_rect = pending_dpi.map(|s| s.expected_rect_px).or_else(|| {
        get_window_rect_px(hwnd)
            .map(|r| (r.left, r.top, r.width(), r.height()))
            .or_else(|| {
                deferred_geom.and_then(|g| {
                    let (w, h) = g.size_px?;
                    let (x, y) = g.pos_px.unwrap_or((0, 0));
                    Some((x, y, w, h))
                })
            })
    });
    let Some((tx, ty, w, h)) = target_rect else {
        return;
    };
    if w <= 0
        || h <= 0
        || w > MAX_SAFE_WINDOW_EXTENT_PX
        || h > MAX_SAFE_WINDOW_EXTENT_PX
        || !validate_surface_size_px(w as u32, h as u32)
    {
        return;
    }

    // Prefer authoritative `MonitorTopology` DPI from `pending_dpi` over any stale
    // intermediate `WM_DPICHANGED` captured while crossing seams.
    let target_dpi = pending_dpi
        .map(|s| (s.target_scale * 96.0).round().clamp(48.0, 960.0) as u32)
        .or_else(|| deferred_dpi.map(|d| d.dpi_y.clamp(48, 960)));
    let sync_res = if pending_dpi.is_some() {
        notify_window_geometry_sync_at(hwnd, tx, ty, w, h, target_dpi)
    } else {
        notify_window_geometry_sync(hwnd, w, h, target_dpi)
    };
    if let Err(err) = sync_res {
        eprintln!("[shell-app] Dock notify_window_geometry_sync failed: {err}");
    }
    // Drain any residual slot dirty markers so snap-back never triggers a self-echo turn.
    if let Some(ref slot) = dpi_slot_opt {
        let _ = slot.take_pending_dpi_change();
        let _ = slot.take_pending_geometry_change();
    }
    let live_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
    let reconciled_scale = pending_dpi
        .map(|s| (s.target_scale as f32).max(0.5))
        .unwrap_or(live_scale);
    publish_dock_vsync_dpi(reconciled_scale);
    runtime.publish_dock_window_pos((tx, ty));
    if let Ok(mut dc) = dc_arc.lock() {
        dc.window_pos_px = (tx, ty);
        dc.window_size_px = (w, h);
        dc.dpi_scale = reconciled_scale;
        if let Some(ref sub) = dc.subclass {
            sub.set_cached_dpi_scale(reconciled_scale);
        }
        if let Some(ref mut backdrop) = dc.backdrop {
            let _ = backdrop.set_bounds_clip_px(w as f32, h as f32);
        }
        if let Some(bounds) = dc.latest_bounds {
            dc.apply_bounds(bounds);
        }
    }
    if let Some(sync_meta) = pending_dpi {
        let rt_snap = Arc::clone(runtime);
        let (dw, dh) = sync_meta.target_size_dip;
        let mw = sync_meta.target_monitor_width_dip;
        runtime.dock_handle.update(move |state, _| {
            state.set_pixel_scale(reconciled_scale);
            state.set_monitor_width_dip(mw);
            state.set_window_size(dw, dh);
            rt_snap.sync_dock_live_hit_snapshot(state);
        });
        runtime.dock_handle.wake();
    }
    keep_open_popover_above_dock(runtime);
}

/// Executes at most one queued Dock reposition OR deferred clean-turn DPI/surface resync on the
/// UI thread at top-level `WM_APP_STATE_UPDATED` (`DispatchMessageW`) with ZERO Rune borrows and
/// ZERO `Mutex` / `RwLock` / `RefCell` locks held across `SetWindowPos` or `sync_window_dpi_scale`.
pub(crate) fn flush_pending_dock_reposition_unlocked(runtime: &Arc<ShellRuntime>) {
    let comp_arc = DOCK_COMPOSITOR_SLOT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .cloned();
    let Some(dc_arc) = comp_arc else {
        return;
    };

    // Phase 1: Single atomic `SetWindowPos` strictly outside ALL locks.
    let pending_req = PENDING_DOCK_REPOSITION
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(req) = pending_req {
        apply_pending_dock_reposition_phase1(runtime, &dc_arc, req);
        return;
    }

    // Phase 2: Deferred next-turn DPI / `wgpu` surface resync outside ALL locks.
    apply_pending_dock_dpi_sync_phase2(runtime, &dc_arc);
}

/// Executes a queued MenuBar atomic reconfigure & DPI resync strictly on the UI thread at top-level
/// `WM_APP_STATE_UPDATED` with ZERO `MenuBarCompositorState` locks held across `SetWindowPos` or
/// `notify_window_geometry_sync`.
pub(crate) fn flush_pending_menubar_reconfigure_unlocked(
    is_primary: bool,
    monitor_id: isize,
    pending_slot: &Arc<Mutex<Option<ShellWindowLayout>>>,
) {
    let next_layout = pending_slot
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    let comp_arc = if is_primary {
        MENUBAR_COMPOSITOR_SLOT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
    } else {
        secondary_menubar_compositor_for_monitor(monitor_id)
    };
    let Some(comp_arc) = comp_arc else {
        return;
    };
    let (hwnd, dpi_slot_opt, fullscreen_hidden) = {
        let comp = comp_arc.lock().unwrap_or_else(|e| e.into_inner());
        (comp.hwnd, comp.pending_dpi_slot.clone(), comp.fullscreen_hidden)
    };
    if hwnd == 0 {
        return;
    }

    if let Some(layout) = next_layout {
        if !validate_surface_size_px(layout.menubar_size_px.0, layout.menubar_size_px.1) {
            return;
        }
        // ALL locks released before atomic `SetWindowPos` & `notify_window_geometry_sync_at`!
        let _ = atomic_set_window_rect_px_unlocked(
            hwnd,
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_size_px.0 as i32,
            layout.menubar_size_px.1 as i32,
            true,
        );
        if !fullscreen_hidden {
            let _ = ensure_menubar_overlay_topmost_interactive(hwnd);
        }
        if let Some(ref slot) = dpi_slot_opt {
            let _ = slot.take_pending_dpi_change();
            let _ = slot.take_pending_geometry_change();
        }
        let target_dpi = (layout.scale * 96.0).round().clamp(48.0, 960.0) as u32;
        if let Err(err) = notify_window_geometry_sync_at(
            hwnd,
            layout.menubar_pos_px.0,
            layout.menubar_pos_px.1,
            layout.menubar_size_px.0 as i32,
            layout.menubar_size_px.1 as i32,
            Some(target_dpi),
        ) {
            eprintln!("[shell-app] MenuBar notify_window_geometry_sync failed: {err}");
        }
        if let Some(ref slot) = dpi_slot_opt {
            let _ = slot.take_pending_dpi_change();
            let _ = slot.take_pending_geometry_change();
        }
        if let Ok(mut comp) = comp_arc.lock() {
            comp.apply_geometry(
                layout.menubar_size_dip.0,
                layout.menubar_size_dip.1,
                layout.scale as f32,
            );
        }
        return;
    }

    // Even without an explicit reconfigure request, drain any OS-initiated DPI/geometry event
    // captured in `PendingDpiSlot` while `RepositionGuard` was active.
    let deferred_dpi = dpi_slot_opt
        .as_ref()
        .and_then(|s| s.take_pending_dpi_change());
    let deferred_geom = dpi_slot_opt
        .as_ref()
        .and_then(|s| s.take_pending_geometry_change());
    if deferred_dpi.is_some() || deferred_geom.is_some() {
        let live_size = get_window_rect_px(hwnd)
            .map(|r| (r.width(), r.height()))
            .or_else(|| deferred_geom.and_then(|g| g.size_px));
        if let Some((w, h)) = live_size
            && w > 0
            && h > 0
            && w <= MAX_SAFE_WINDOW_EXTENT_PX
            && h <= MAX_SAFE_WINDOW_EXTENT_PX
            && validate_surface_size_px(w as u32, h as u32)
        {
            let dpi_opt = deferred_dpi.map(|d| d.dpi_y.clamp(48, 960));
            let _ = notify_window_geometry_sync(hwnd, w, h, dpi_opt);
        }
    }
}
