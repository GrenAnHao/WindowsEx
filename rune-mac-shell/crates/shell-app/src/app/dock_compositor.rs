//! Singleton migrating Dock compositor attachment, VSync hit-test/poll bridge,
//! atomic multi-monitor Dock repositioning, and Dock click execution.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rune::{Cx, El, PointerPress, Tx, WindowHandle};
use shell_compositor::{
    BackdropRegion, BackdropStyle, ClickThroughSubclass, DisplayChangeKind,
    DockDragCaptureCancelReason, DockSurfaceEvent, HostBackdropController, InteractiveHitRegions,
    MAX_SAFE_WINDOW_EXTENT_PX, PendingDpiSlot, RectPx, configure_menubar_overlay_window,
    configure_shell_overlay_window, current_pointer_modifiers,
    ensure_menubar_overlay_topmost_interactive, ensure_shell_overlay_topmost, get_hwnd_dpi_scale,
    get_window_rect_px, notify_window_geometry_sync, notify_window_geometry_sync_at,
    register_tracked_dock_hwnd, reposition_window_px_atomic, sample_cursor_client_dip,
    set_drag_accept_files, set_shell_overlay_fullscreen_hidden, sync_window_click_through_ex_style,
};
use shell_ui::{
    DOCK_AUTO_HIDE_OFFSET_Y_DIP, DOCK_WINDOW_HEIGHT_DIP, DockBoundsDip, DockDragOutcome, DockState,
    compute_dock_pill_bounds_for_layout_with_metrics, dock_poll, dock_poll_with_cursor, dock_view,
    is_virtual_apps_launcher_id,
};
use shell_win32::{
    DockClickAction, DockModifiers, DropTargetEvent, DropZoneEffect, MinAnimateSuppressor,
    MonitorMetrics, OleDropTargetGuard, Win32WindowActionOps, cancel_previous_tray_menu_owner,
    capture_window_bgra, decide_dock_click, execute_dock_click, open_files_with_target,
    recycle_files, restore_or_reopen_hwnd,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LWIN, VK_RWIN, VK_SHIFT,
};

use crate::genie_actor::minimize_hwnd_group_direct;
use crate::layout::{ShellWindowLayout, validate_surface_size_px};
use crate::popovers::{
    PopoverController, open_dock_app_context_menu, open_dock_settings_menu,
    open_downloads_stack_context_menu, open_recycle_bin_context_menu,
};
use crate::startup_metrics;
use crate::state::{
    DOCK_FISHEYE_HEADROOM_DIP, DockSlotHit, ShellRuntime, is_dock_popover_open_global,
    should_trigger_drop_launch_bounce,
};

use super::menubar_compositor::{
    MENUBAR_COMPOSITOR_SLOT, secondary_menubar_compositor_for_monitor,
};

/// Extra vertical hit-test headroom (in DIPs) above the resting Dock squircle pill so
/// hovering the upper portion of 1.48x magnified icons never drops into `HTTRANSPARENT`.
pub(crate) const DOCK_HIT_HEADROOM_DIP: f32 = DOCK_FISHEYE_HEADROOM_DIP;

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
pub(crate) static DOCK_BLANK_RCLICK_SLOT: OnceLock<Mutex<Option<DockBlankRightClickCb>>> = OnceLock::new();

pub(crate) type MultiMonitorReconcileCb = Arc<dyn Fn() + Send + Sync>;

/// STA UI-thread multi-monitor MenuBar & topology reconciliation callback invoked from
/// [`shell_dock_poll`] whenever a debounced (`400 ms`) monitor hot-plug / DPI change comes due.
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

pub(crate) static PENDING_DOCK_REPOSITION: OnceLock<Mutex<Option<PendingDockReposition>>> = OnceLock::new();
pub(crate) static PENDING_DOCK_DPI_SYNC: OnceLock<Mutex<Option<PendingDockDpiSync>>> = OnceLock::new();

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
    if hwnd == 0 || width <= 0 || height <= 0 || width > MAX_SAFE_WINDOW_EXTENT_PX || height > MAX_SAFE_WINDOW_EXTENT_PX {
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
    for (_hmon, hi_hwnd) in runtime.all_home_indicator_hwnds_with_monitors() {
        if hi_hwnd == 0 {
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

/// Executes at most one queued Dock reposition OR deferred clean-turn DPI/surface resync on the
/// UI thread at top-level `WM_APP_STATE_UPDATED` (`DispatchMessageW`) with ZERO Rune borrows and
/// ZERO `Mutex` / `RwLock` / `RefCell` locks held across `SetWindowPos` or `sync_window_dpi_scale`.
#[allow(clippy::too_many_lines)]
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
        return;
    }

    // Phase 2: Deferred next-turn DPI / `wgpu` surface resync outside ALL locks.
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
    if pending_dpi.is_some() || deferred_dpi.is_some() || deferred_geom.is_some() {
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
        if let Some((tx, ty, w, h)) = target_rect
            && w > 0
            && h > 0
            && w <= MAX_SAFE_WINDOW_EXTENT_PX
            && h <= MAX_SAFE_WINDOW_EXTENT_PX
            && validate_surface_size_px(w as u32, h as u32)
        {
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
    }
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
    let (hwnd, dpi_slot_opt) = {
        let comp = comp_arc.lock().unwrap_or_else(|e| e.into_inner());
        (comp.hwnd, comp.pending_dpi_slot.clone())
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
        let _ = ensure_menubar_overlay_topmost_interactive(hwnd);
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

/// Lock-free VSync Dock input & hit-region bridge shared between Win32 subclassing,
/// `shell_dock_poll`, and `DockCompositorState` (zero locks per frame).
pub(crate) static DOCK_VSYNC_HWND: AtomicIsize = AtomicIsize::new(0);
pub(crate) static DOCK_VSYNC_DPI_BITS: AtomicU32 = AtomicU32::new(0);
pub(crate) static DOCK_VSYNC_HIDDEN: AtomicBool = AtomicBool::new(false);
pub(crate) static DOCK_VSYNC_POPOVER_OPEN: AtomicBool = AtomicBool::new(false);
pub(crate) static DOCK_VSYNC_ENTER_HINT: AtomicBool = AtomicBool::new(false);

pub(crate) struct DockVSyncUiHandles {
    pub(crate) pointer_dirty: Arc<AtomicBool>,
    pub(crate) dock_hovered: Arc<AtomicBool>,
    pub(crate) hit_regions: InteractiveHitRegions,
    pub(crate) last_hit_rect_px: Option<RectPx>,
}

thread_local! {
    pub(crate) static DOCK_VSYNC_HANDLES: RefCell<Option<DockVSyncUiHandles>> = const { RefCell::new(None) };
}

#[inline]
pub(crate) fn reset_dock_vsync_hit_cache() {
    let _ = DOCK_VSYNC_HANDLES.try_with(|cell| {
        if let Some(h) = cell.borrow_mut().as_mut() {
            h.last_hit_rect_px = None;
        }
    });
}

#[inline]
pub(crate) fn publish_dock_vsync_dpi(scale: f32) {
    if scale.is_finite() && scale >= 0.5 {
        DOCK_VSYNC_DPI_BITS.store(scale.to_bits(), Ordering::Release);
    }
}

#[inline]
pub(crate) fn current_dock_vsync_dpi() -> f32 {
    let s = f32::from_bits(DOCK_VSYNC_DPI_BITS.load(Ordering::Acquire));
    if s.is_finite() && s >= 0.5 { s } else { 1.0 }
}

#[inline]
pub(crate) fn compute_effective_dock_hit_rect_px(
    pill_bounds: DockBoundsDip,
    hit_rect_dip: DockBoundsDip,
    popover_open: bool,
    scale: f32,
) -> RectPx {
    if hit_rect_dip.width <= 0.0 || hit_rect_dip.height <= 0.0 {
        return RectPx::default();
    }
    let hit_x = hit_rect_dip.x.max(0.0);
    let hit_right = (hit_rect_dip.x + hit_rect_dip.width).max(hit_x);
    let hit_w = (hit_right - hit_x).max(0.0);
    if popover_open {
        // While an AboveDock popover (context menu, Window Fan, Downloads Stack) is open, clamp
        // upward hit headroom to the pill top so DockWindow never intercepts popover bottom rows.
        let hit_y = hit_rect_dip.y.max(pill_bounds.y).max(0.0);
        let hit_bottom =
            (hit_rect_dip.y + hit_rect_dip.height).max(pill_bounds.y + pill_bounds.height);
        let hit_h = (hit_bottom - hit_y).max(0.0);
        RectPx::from_dip(hit_x, hit_y, hit_w, hit_h, scale)
    } else {
        let hit_y = hit_rect_dip.y.max(0.0);
        let hit_bottom = (hit_rect_dip.y + hit_rect_dip.height).max(hit_y);
        let hit_h = (hit_bottom - hit_y).max(0.0);
        RectPx::from_dip(hit_x, hit_y, hit_w, hit_h, scale)
    }
}

/// Primary Dock `AppSpec::poll` wrapper: runs multi-monitor MenuBar reconciliation strictly on
/// Rune's STA UI thread, samples latest live cursor client coordinates once per display VSync
/// tick (`GetCursorPos` + `ScreenToClient`), advances `shell_ui::dock_poll_with_cursor`, and
/// immediately updates `InteractiveHitRegions` (including expanded edge hysteresis) with zero
/// `SetWindowPos` or `surface.configure` calls.
pub(crate) fn shell_dock_poll(s: &mut DockState, now: f64, tx: &mut Tx) -> bool {
    let _tick_probe = startup_metrics::MainThreadTickProbe::enter();
    if startup_metrics::global().is_dock_frame0_presented() {
        let cb = MULTI_MONITOR_RECONCILE_SLOT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(reconcile) = cb {
            reconcile();
        }
    }

    let icons_updated = {
        let drain_cb = DOCK_ICON_DRAIN_SLOT
            .get_or_init(|| Mutex::new(None))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        drain_cb.is_some_and(|drain| drain())
    };

    let hwnd = DOCK_VSYNC_HWND.load(Ordering::Acquire);
    if hwnd == 0 {
        return dock_poll(s, now, tx) || icons_updated;
    }
    s.set_external_cursor_sampling(true);

    let hidden = DOCK_VSYNC_HIDDEN.load(Ordering::Acquire);
    let scale = current_dock_vsync_dpi();
    let enter_hint = DOCK_VSYNC_ENTER_HINT.swap(false, Ordering::AcqRel);
    let (was_dirty, win32_hovered) = DOCK_VSYNC_HANDLES.with(|cell| {
        if let Some(h) = cell.borrow().as_ref() {
            (
                h.pointer_dirty.swap(false, Ordering::AcqRel),
                h.dock_hovered.load(Ordering::Acquire),
            )
        } else {
            (false, false)
        }
    });

    let cursor_dip = if hidden || s.is_dragging() {
        None
    } else if win32_hovered || was_dirty || enter_hint || s.is_hovering() {
        sample_cursor_client_dip(hwnd, scale).filter(|&(cx, cy)| {
            cx >= -64.0
                && cx <= s.window_size.0 + 64.0
                && cy >= -64.0
                && cy <= s.window_size.1 + 64.0
        })
    } else {
        None
    };

    let needs_rebuild = dock_poll_with_cursor(s, cursor_dip, now, tx);

    if !hidden {
        let pill_bounds = s.current_animated_bounds();
        let hit_rect_dip = s.current_pill_hit_rect();
        let popover_open =
            is_dock_popover_open_global() || DOCK_VSYNC_POPOVER_OPEN.load(Ordering::Acquire);
        let hit_px = compute_effective_dock_hit_rect_px(pill_bounds, hit_rect_dip, popover_open, scale);
        DOCK_VSYNC_HANDLES.with(|cell| {
            if let Some(h) = cell.borrow_mut().as_mut() {
                if !s.is_hovering() {
                    h.dock_hovered.store(false, Ordering::Release);
                }
                if h.last_hit_rect_px != Some(hit_px) {
                    h.last_hit_rect_px = Some(hit_px);
                    h.hit_regions.set_click_through_all(false);
                    if hit_px.is_empty() {
                        h.hit_regions.clear();
                    } else {
                        h.hit_regions.set_single_region(hit_px);
                    }
                }
            }
        });
    }

    needs_rebuild || icons_updated
}

/// Thin wrapper around `shell_ui::dock_view` adding blank-area secondary-click handling for the
/// Dock Settings menu without altering child app / Downloads Stack / Recycle Bin context menus.
pub(crate) fn shell_dock_view(s: &DockState, cx: &mut Cx<DockState>) -> El {
    dock_view(s, cx).on_secondary_press(|state: &mut DockState, pt: PointerPress, _| {
        if state.is_dragging() {
            return;
        }
        let rest = state.current_resting_bounds();
        let inside_pill = pt.x >= rest.x
            && pt.x <= rest.x + rest.width
            && pt.y >= rest.y
            && pt.y <= rest.y + rest.height;
        if inside_pill && state.hit_test_slot_dip(pt.x, pt.y).is_none() {
            let cb = DOCK_BLANK_RCLICK_SLOT
                .get_or_init(|| Mutex::new(None))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned();
            if let Some(cb) = cb {
                cb(pt.x);
            }
        }
    })
}

/// Live Win32 compositor attachment for the Dock window (retained for the lifetime of the app).
pub(crate) struct DockCompositorState {
    // Declare OLE drop guard before `window_handle` so `RevokeDragDrop` runs while the HWND is live.
    pub(crate) ole_drop_guard: Option<OleDropTargetGuard>,
    pub(crate) window_handle: Option<WindowHandle>,
    pub(crate) hwnd: isize,
    pub(crate) dpi_scale: f32,
    pub(crate) window_pos_px: (i32, i32),
    pub(crate) window_size_px: (i32, i32),
    pub(crate) auto_hidden: bool,
    pub(crate) fullscreen_hidden: bool,
    pub(crate) reduce_transparency: bool,
    pub(crate) hit_regions: InteractiveHitRegions,
    pub(crate) runtime: Option<Weak<ShellRuntime>>,
    pub(crate) subclass: Option<ClickThroughSubclass>,
    pub(crate) pending_dpi_slot: Option<Arc<PendingDpiSlot>>,
    pub(crate) backdrop: Option<HostBackdropController>,
    pub(crate) latest_bounds: Option<DockBoundsDip>,
    pub(crate) latest_hit_rect: Option<DockBoundsDip>,
    pub(crate) last_hit_rect_px: Option<RectPx>,
}

impl DockCompositorState {
    pub(crate) fn new() -> Self {
        Self {
            ole_drop_guard: None,
            window_handle: None,
            hwnd: 0,
            dpi_scale: 1.0,
            window_pos_px: (0, 0),
            window_size_px: (1920, DOCK_WINDOW_HEIGHT_DIP as i32),
            auto_hidden: false,
            fullscreen_hidden: false,
            reduce_transparency: false,
            hit_regions: InteractiveHitRegions::new(),
            runtime: None,
            subclass: None,
            pending_dpi_slot: None,
            backdrop: None,
            latest_bounds: None,
            latest_hit_rect: None,
            last_hit_rect_px: None,
        }
    }

    pub(crate) fn bind_runtime(&mut self, runtime: &Arc<ShellRuntime>) {
        self.hit_regions = runtime.dock_hit_regions.clone();
        self.runtime = Some(Arc::downgrade(runtime));
    }

    pub(crate) fn sync_vsync_hidden_flag(&self) {
        DOCK_VSYNC_HIDDEN.store(
            self.auto_hidden || self.fullscreen_hidden,
            Ordering::Release,
        );
    }

    pub(crate) fn sync_presented_hide_progress(&self, hide_progress: f32) {
        if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
            let prev = rt.dock_hide_progress();
            rt.set_dock_hide_progress(hide_progress);
            if prev < shell_ui::HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS
                && hide_progress >= shell_ui::HOME_INDICATOR_DOCK_RETRACT_EMERGE_PROGRESS
            {
                rt.notify_autohide_poller();
            }
        }
    }

    pub(crate) fn set_auto_hidden(&mut self, hidden: bool) {
        self.set_auto_hidden_with_topmost(hidden, true);
    }

    pub(crate) fn set_auto_hidden_with_topmost(&mut self, hidden: bool, allow_topmost: bool) {
        self.auto_hidden = hidden;
        self.sync_vsync_hidden_flag();
        self.last_hit_rect_px = None;
        reset_dock_vsync_hit_cache();
        self.hit_regions.set_click_through_all(hidden);
        if hidden {
            if let Some(sub) = self.subclass.as_ref()
                && sub.is_pointer_drag_capturing()
            {
                let _ = sub.end_pointer_drag_capture();
            }
            // Hidden Dock MUST return HTTRANSPARENT unconditionally across the ENTIRE Dock HWND
            // (including the bottom edge) so bottom scrollbars/status bars remain 100% clickable.
            self.hit_regions.clear();
            if self.hwnd != 0 {
                let _ = sync_window_click_through_ex_style(self.hwnd, true);
            }
        } else if self.hwnd != 0 && !self.fullscreen_hidden && allow_topmost {
            // Re-assert HWND_TOPMOST without moving, resizing, or activating (`SWP_NOMOVE |
            // SWP_NOSIZE`) so Bottom-Edge Peek rises above maximized windows with 0 surface resize.
            let _ = ensure_shell_overlay_topmost(self.hwnd);
            if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
                keep_open_popover_above_dock(&rt);
            }
        }
        if let Some(bounds) = self.latest_bounds {
            self.apply_bounds(bounds);
        }
    }

    #[inline]
    pub(crate) fn is_fullscreen_hidden(&self) -> bool {
        self.fullscreen_hidden
    }

    pub(crate) fn set_fullscreen_hidden(
        &mut self,
        hidden: bool,
        currently_auto_hidden: bool,
        resting_bounds: DockBoundsDip,
    ) {
        self.fullscreen_hidden = hidden;
        self.last_hit_rect_px = None;
        reset_dock_vsync_hit_cache();
        if self.hwnd == 0 {
            self.sync_vsync_hidden_flag();
            return;
        }
        if hidden {
            self.sync_vsync_hidden_flag();
            if let Some(sub) = self.subclass.as_ref() {
                sub.set_paint_suppressed(true);
                if sub.is_pointer_drag_capturing() {
                    let _ = sub.end_pointer_drag_capture();
                }
            }
            self.hit_regions.set_click_through_all(true);
            self.hit_regions.clear();
            if let Err(err) =
                set_shell_overlay_fullscreen_hidden(self.hwnd, true, self.backdrop.as_mut(), None)
            {
                eprintln!("[shell-app] Dock set_shell_overlay_fullscreen_hidden(true) failed: {err}");
            }
        } else {
            self.auto_hidden = currently_auto_hidden;
            self.sync_vsync_hidden_flag();
            if let Some(sub) = self.subclass.as_ref() {
                sub.set_paint_suppressed(false);
            }
            if let Err(err) =
                set_shell_overlay_fullscreen_hidden(self.hwnd, false, self.backdrop.as_mut(), None)
            {
                eprintln!(
                    "[shell-app] Dock set_shell_overlay_fullscreen_hidden(false) failed: {err}"
                );
            }
            if currently_auto_hidden {
                let settled = DockBoundsDip {
                    y: resting_bounds.y + DOCK_AUTO_HIDE_OFFSET_Y_DIP,
                    ..resting_bounds
                };
                self.latest_bounds = Some(settled);
                self.hit_regions.set_click_through_all(true);
                self.hit_regions.clear();
                let _ = sync_window_click_through_ex_style(self.hwnd, true);
                if let Some(backdrop) = self.backdrop.as_mut() {
                    let _ = backdrop.hide();
                }
            } else {
                self.hit_regions.set_click_through_all(false);
                let bounds = self.latest_bounds.unwrap_or(resting_bounds);
                self.apply_bounds(bounds);
            }
        }
    }

    /// Synchronizes DirectComposition `HostBackdrop` and `InteractiveHitRegions` strictly AFTER
    /// Rune presents the matching DX12 frame (`App::on_frame_drawn`), guaranteeing 1:1 lockstep
    /// dual-slot commits with zero mid-frame tearing and zero per-mousemove Win32 churn.
    pub(crate) fn sync_presented_frame(
        &mut self,
        bounds: DockBoundsDip,
        hit_rect_dip: DockBoundsDip,
        reduce_transparency: bool,
    ) {
        self.reduce_transparency = reduce_transparency;
        self.latest_bounds = Some(bounds);
        self.latest_hit_rect = Some(hit_rect_dip);
        let popover_open = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .map(|rt| {
                rt.publish_dock_anim_x_span(bounds.x, bounds.x + bounds.width);
                rt.publish_dock_pill_height_dip(bounds.height);
                rt.is_dock_popover_open()
            })
            .unwrap_or(false);
        DOCK_VSYNC_POPOVER_OPEN.store(popover_open, Ordering::Release);
        if self.fullscreen_hidden {
            return;
        }
        let scale = self.dpi_scale.max(0.5);

        if self.auto_hidden {
            self.hit_regions.set_click_through_all(true);
            self.hit_regions.clear();
            self.last_hit_rect_px = None;
            let window_h_dip = (self.window_size_px.1 as f32) / scale;
            let rt_reduce_motion = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .is_some_and(|rt| rt.effective_reduce_motion());
            if self.reduce_transparency || rt_reduce_motion || bounds.y >= window_h_dip - 1.0 {
                if let Some(backdrop) = self.backdrop.as_mut() {
                    let _ = backdrop.hide();
                }
            } else if let Some(backdrop) = self.backdrop.as_mut() {
                if backdrop.bounds_clip_size_px() != Some(self.window_size_px) {
                    let _ = backdrop.set_bounds_clip_px(
                        self.window_size_px.0 as f32,
                        self.window_size_px.1 as f32,
                    );
                }
                if let Some(region) = dock_backdrop_region(bounds, window_h_dip, scale) {
                    let _ = backdrop.update_circular_rounded_region(region, scale);
                } else {
                    let _ = backdrop.hide();
                }
            }
            return;
        }

        self.hit_regions.set_click_through_all(false);
        let hit_rect =
            compute_effective_dock_hit_rect_px(bounds, hit_rect_dip, popover_open, scale);
        if self.last_hit_rect_px != Some(hit_rect) {
            self.last_hit_rect_px = Some(hit_rect);
            if hit_rect.is_empty() {
                self.hit_regions.clear();
            } else {
                self.hit_regions.set_single_region(hit_rect);
            }
            DOCK_VSYNC_HANDLES.with(|cell| {
                if let Some(h) = cell.borrow_mut().as_mut() {
                    h.last_hit_rect_px = Some(hit_rect);
                }
            });
        }

        if let Some(backdrop) = self.backdrop.as_mut() {
            if backdrop.bounds_clip_size_px() != Some(self.window_size_px) {
                let _ = backdrop.set_bounds_clip_px(
                    self.window_size_px.0 as f32,
                    self.window_size_px.1 as f32,
                );
            }
            let window_h_dip = (self.window_size_px.1 as f32) / scale;
            if self.reduce_transparency {
                let _ = backdrop.hide();
            } else if let Some(region) = dock_backdrop_region(bounds, window_h_dip, scale) {
                if let Err(err) = backdrop.update_circular_rounded_region(region, scale) {
                    eprintln!(
                        "[shell-app] Dock HostBackdrop update_circular_rounded_region failed: {err}"
                    );
                }
            } else {
                let _ = backdrop.hide();
            }
        }
    }

    /// Lightweight `on_bounds_changed` metadata mirror: publishes live animated X span and pill
    /// height into `ShellRuntime` without forcing a pre-`Present` DirectComposition commit while
    /// active VSync frames synchronize `HostBackdrop` post-`Present` in `sync_presented_frame`.
    pub(crate) fn record_bounds_from_callback(&mut self, bounds: DockBoundsDip) {
        self.latest_bounds = Some(bounds);
        if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
            rt.publish_dock_anim_x_span(bounds.x, bounds.x + bounds.width);
            rt.publish_dock_pill_height_dip(bounds.height);
            self.reduce_transparency = rt.effective_reduce_transparency();
            DOCK_VSYNC_POPOVER_OPEN.store(rt.is_dock_popover_open(), Ordering::Release);
        }
        // Only apply immediately during auto-hide retraction teardown or headless mode; visible
        // hover/slide frames commit `HostBackdrop` strictly post-Present inside `on_frame_drawn`.
        if self.auto_hidden || self.hwnd == 0 {
            self.apply_bounds(bounds);
        }
    }

    pub(crate) fn apply_bounds(&mut self, bounds: DockBoundsDip) {
        let fallback_hit = self.latest_hit_rect.unwrap_or_else(|| {
            let headroom_dip = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .map(|rt| {
                    if rt.is_dock_popover_open() {
                        return 0.0;
                    }
                    let lay = rt.current_dock_layout();
                    let m = lay.dock_scale_metrics();
                    let lift =
                        (m.effective_icon_dip * (lay.dock_layout_config.max_scale - 1.0)).max(0.0);
                    (lift + 6.0).max(DOCK_HIT_HEADROOM_DIP)
                })
                .unwrap_or(DOCK_HIT_HEADROOM_DIP);
            let hit_y = (bounds.y - headroom_dip).max(0.0);
            DockBoundsDip {
                x: bounds.x,
                y: hit_y,
                width: bounds.width,
                height: bounds.height + (bounds.y - hit_y),
                radius: bounds.radius,
            }
        });
        let reduce_transparency = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .map_or(self.reduce_transparency, |rt| {
                rt.effective_reduce_transparency()
            });
        self.sync_presented_frame(bounds, fallback_hit, reduce_transparency);
    }

    #[allow(dead_code)]
    pub(crate) fn latest_horizontal_span_dip(&self, fallback: DockBoundsDip) -> (f32, f32) {
        self.latest_bounds
            .map_or((fallback.x, fallback.x + fallback.width), |b| {
                (b.x, b.x + b.width)
            })
    }

    #[allow(dead_code)]
    pub(crate) fn hit_contains_screen_point(&self, screen_x: i32, screen_y: i32) -> bool {
        let client_x = screen_x - self.window_pos_px.0;
        let client_y = screen_y - self.window_pos_px.1;
        self.hit_regions.contains_point(client_x, client_y)
    }

    /// Updates cached Dock compositor geometry metadata prior to a lock-free atomic `SetWindowPos`.
    /// NEVER invokes `SetWindowPos` while `&mut self` (`Mutex<DockCompositorState>`) is locked.
    pub(crate) fn apply_layout_metadata_only(
        &mut self,
        _layout: ShellWindowLayout,
        pos_px: (i32, i32),
        size_px: (i32, i32),
        dpi_scale: f32,
    ) {
        let clamped_scale = dpi_scale.max(0.5);
        let geometry_or_dpi_changed =
            self.window_size_px != size_px || (self.dpi_scale - clamped_scale).abs() > 1e-3;
        self.window_pos_px = pos_px;
        self.window_size_px = size_px;
        self.dpi_scale = clamped_scale;
        self.last_hit_rect_px = None;
        self.latest_hit_rect = None;
        if geometry_or_dpi_changed {
            self.latest_bounds = None;
        }
        if let Some(ref sub) = self.subclass {
            sub.set_cached_dpi_scale(self.dpi_scale);
        }
        if let Some(ref mut backdrop) = self.backdrop {
            let _ = backdrop.set_bounds_clip_px(size_px.0 as f32, size_px.1 as f32);
        }
    }

    pub(crate) fn post_state_updated(&self) -> bool {
        self.subclass
            .as_ref()
            .is_some_and(ClickThroughSubclass::post_state_updated)
    }

    pub(crate) fn set_anim_timer_active(&self, active: bool) {
        if let Some(ref sub) = self.subclass {
            sub.set_anim_timer_active(active);
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn attach_hwnd(
        &mut self,
        handle: &WindowHandle,
        hwnd: isize,
        layout: ShellWindowLayout,
        popovers: &Arc<Mutex<PopoverController>>,
    ) {
        self.window_handle = Some(handle.clone());
        self.hwnd = hwnd;
        register_tracked_dock_hwnd(hwnd);
        let (pos_x, pos_y, w_px, h_px) = layout
            .dock_hwnd_target_rect_px()
            .unwrap_or((
                layout.dock_pos_px.0,
                layout.dock_pos_px.1,
                layout.dock_size_px.0 as i32,
                layout.dock_size_px.1 as i32,
            ));
        self.window_pos_px = (pos_x, pos_y);
        self.window_size_px = (w_px, h_px);
        if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
            rt.publish_dock_window_pos((pos_x, pos_y));
            self.hit_regions = rt.dock_hit_regions.clone();
        }
        // NOTE: `configure_shell_overlay_window` and initial atomic `SetWindowPos` were already
        // executed OUTSIDE `Mutex<DockCompositorState>` by `prepare_dock_hwnd_unlocked`.
        self.dpi_scale = get_hwnd_dpi_scale(hwnd).max(0.5);
        DOCK_VSYNC_HWND.store(hwnd, Ordering::Release);
        publish_dock_vsync_dpi(self.dpi_scale);
        self.sync_vsync_hidden_flag();

        // Install zero-lag WM_NCHITTEST air click-through + 450ms LongPress + 8ms AnimTick +
        // PointerLeave + StateUpdated + File Drop subclass.
        let rt_hook = self.runtime.clone();
        let pop_hook = Arc::downgrade(popovers);
        let dock_event_hook: shell_compositor::DockSurfaceEventHook = Arc::new(move |ev| {
            let Some(rt) = rt_hook.as_ref().and_then(Weak::upgrade) else {
                return;
            };
            match ev {
                DockSurfaceEvent::PointerDown {
                    client_x_dip,
                    client_y_dip,
                    ..
                } => {
                    // Snapshot foreground window/app ownership at the exact `WM_LBUTTONDOWN`
                    // instant BEFORE any Rune/UI work so `WM_LBUTTONUP` click dispatch decides
                    // minimize vs. activate strictly from press-time focus (immune to focus drift).
                    rt.capture_dock_press_snapshot(client_x_dip, client_y_dip);
                    rt.dismiss_window_fan_visit();
                    rt.set_dock_long_press_consumed(false);
                    rt.set_dock_drag_click_suppressed(false);
                    rt.dock_handle.update(move |state, _| {
                        state.on_pointer_down_drag(client_x_dip, client_y_dip);
                    });
                    rt.wake_dock_surface();
                }
                DockSurfaceEvent::PointerMove {
                    client_x_dip,
                    client_y_dip,
                    modifiers,
                    ..
                } => {
                    if modifiers.left_button {
                        if rt.is_dock_drag_active() && is_escape_key_down() {
                            rt.cancel_active_dock_drag();
                            return;
                        }
                        let rt_move = Arc::clone(&rt);
                        rt.dock_handle.update_if(move |state, _| {
                            if state.is_drag_pending_or_active() {
                                let active =
                                    state.on_pointer_move_drag(client_x_dip, client_y_dip);
                                if active {
                                    if state.drag_drop_hover_index.is_some() {
                                        state.set_drag_drop_hover_index(None);
                                    }
                                    rt_move.sync_dock_live_hit_snapshot(state);
                                }
                                active
                            } else {
                                false
                            }
                        });
                    }
                }
                DockSurfaceEvent::PointerUp {
                    client_x_dip,
                    client_y_dip,
                    dragged,
                    ..
                } => {
                    let was_drag_active = rt.is_dock_drag_active();
                    if was_drag_active || dragged {
                        rt.clear_dock_press_snapshot();
                    } else {
                        // Keep the `PointerDown` foreground snapshot alive across `DefSubclassProc`
                        // -> Rune `on_press_tx` -> `execute_dock_app_click`, while stamping release
                        // time so orphaned off-icon releases expire cleanly.
                        rt.mark_dock_press_released();
                    }
                    if was_drag_active {
                        rt.set_dock_drag_click_suppressed(true);
                    }
                    let rt_up = Arc::clone(&rt);
                    rt.dock_handle.update_if(move |state, _| {
                        let mut changed = false;
                        if state.drag_drop_hover_index.is_some() {
                            state.set_drag_drop_hover_index(None);
                            changed = true;
                        }
                        if state.is_drag_pending_or_active() {
                            if state.is_dragging() {
                                let _ = state.on_pointer_move_drag(client_x_dip, client_y_dip);
                            }
                            let outcome = state.on_pointer_up_drag();
                            if outcome != DockDragOutcome::NotDragged {
                                rt_up.clear_dock_press_snapshot();
                                rt_up.set_dock_drag_click_suppressed(true);
                                changed = true;
                            }
                            rt_up.sync_dock_live_hit_snapshot(state);
                        }
                        changed
                    });
                    if was_drag_active {
                        rt.wake_dock_surface();
                    }
                }
                DockSurfaceEvent::PointerLeave => {
                    rt.dock_handle.update(|state, _| {
                        state.on_pointer_leave();
                    });
                    rt.dock_handle.wake();
                }
                DockSurfaceEvent::AnimTick => {
                    // Spring integration and live cursor sampling run strictly once per display
                    // frame in `shell_dock_poll`; only refresh slot hit snapshots when slots are
                    // entering/leaving or sliding during drag.
                    let rt_tick = Arc::clone(&rt);
                    rt.dock_handle.update_if(move |state, _| {
                        if state.has_active_presence_transitions() || state.has_active_drag_slide() {
                            rt_tick.sync_dock_live_hit_snapshot(state);
                        }
                        false
                    });
                    rt.dock_handle.wake();
                }
                DockSurfaceEvent::StateUpdated => {
                    flush_pending_dock_reposition_unlocked(&rt);
                    rt.dock_handle.wake();
                }
                DockSurfaceEvent::LongPress {
                    client_x_dip,
                    client_y_dip,
                    ..
                } => {
                    if rt.is_dock_drag_active() {
                        return;
                    }
                    let Some(pop_arc) = pop_hook.upgrade() else {
                        return;
                    };
                    let rt_lp = Arc::clone(&rt);
                    rt.dock_handle.update(move |state, _| {
                        if state.is_dragging() {
                            return;
                        }
                        if let Some(app_id) = state
                            .hit_test_app_id_dip(client_x_dip, client_y_dip)
                            .map(str::to_owned)
                            && let Some(slot_idx) = state.find_live_app_index(&app_id)
                        {
                            let anchor_x_dip = state.slot_anchor_x_dip(slot_idx);
                            rt_lp.clear_dock_press_snapshot();
                            rt_lp.set_dock_long_press_consumed(true);
                            open_dock_app_context_menu(&app_id, anchor_x_dip, &rt_lp, &pop_arc);
                        } else if let Some(dl_idx) = state.downloads_stack_slot_index()
                            && state.hit_test_slot_dip(client_x_dip, client_y_dip) == Some(dl_idx)
                        {
                            let anchor_x_dip = state.slot_anchor_x_dip(dl_idx);
                            rt_lp.clear_dock_press_snapshot();
                            rt_lp.set_dock_long_press_consumed(true);
                            open_downloads_stack_context_menu(anchor_x_dip, &rt_lp, &pop_arc);
                        } else if state.hit_test_slot_dip(client_x_dip, client_y_dip)
                            == Some(state.recycle_bin_slot_index())
                        {
                            let anchor_x_dip =
                                state.slot_anchor_x_dip(state.recycle_bin_slot_index());
                            rt_lp.clear_dock_press_snapshot();
                            rt_lp.set_dock_long_press_consumed(true);
                            open_recycle_bin_context_menu(anchor_x_dip, &rt_lp, &pop_arc);
                        } else {
                            let rest = state.current_resting_bounds();
                            let inside_pill = client_x_dip >= rest.x
                                && client_x_dip <= rest.x + rest.width
                                && client_y_dip >= rest.y
                                && client_y_dip <= rest.y + rest.height;
                            if inside_pill && state.hit_test_slot_dip(client_x_dip, client_y_dip).is_none()
                            {
                                rt_lp.clear_dock_press_snapshot();
                                rt_lp.set_dock_long_press_consumed(true);
                                open_dock_settings_menu(client_x_dip, &rt_lp, &pop_arc);
                            }
                        }
                    });
                }
                DockSurfaceEvent::DropFiles(drop_ev) => {
                    if drop_ev.paths.is_empty() {
                        return;
                    }
                    let cx_dip = drop_ev.client_x_dip;
                    let cy_dip = drop_ev.client_y_dip;
                    let paths = drop_ev.paths;
                    let rt_drop = Arc::clone(&rt);
                    rt.dock_handle.update(move |state, _| {
                        state.set_drag_drop_hover_index(None);
                        if let Some(app_id) =
                            state.hit_test_app_id_dip(cx_dip, cy_dip).map(str::to_owned)
                            && !is_virtual_apps_launcher_id(&app_id)
                            && let Some(entry) = rt_drop.find_dock_entry_by_app_id(&app_id)
                        {
                            if should_trigger_drop_launch_bounce(
                                entry.is_running,
                                rt_drop.effective_reduce_motion(),
                            ) && let Some(slot_idx) = state.find_live_app_index(&entry.app_id)
                            {
                                rt_drop.mark_app_launch_bouncing(&entry.app_id, true);
                                state.trigger_launch_bounce(slot_idx);
                            }
                            let target_path = entry
                                .launch_path
                                .filter(|p| p.exists())
                                .or(entry.exe_path);
                            let aumid = (!entry.app_id.is_empty()).then_some(entry.app_id);
                            thread::spawn(move || {
                                if let Err(err) = open_files_with_target(
                                    target_path.as_deref(),
                                    aumid.as_deref(),
                                    &paths,
                                ) {
                                    eprintln!("[shell-app] open_files_with_target failed: {err}");
                                }
                            });
                        } else if state.hit_test_slot_dip(cx_dip, cy_dip)
                            == Some(state.recycle_bin_slot_index())
                        {
                            let rt_recycle = Arc::clone(&rt_drop);
                            thread::spawn(move || {
                                if let Err(err) = recycle_files(&paths) {
                                    eprintln!("[shell-app] recycle_files failed: {err}");
                                }
                                rt_recycle.refresh_recycle_bin_with_followup();
                            });
                        }
                    });
                }
            }
        });
        match ClickThroughSubclass::install_with_events(
            hwnd,
            self.hit_regions.clone(),
            true,
            Some(dock_event_hook),
        ) {
            Ok(sub) => {
                sub.set_cached_dpi_scale(self.dpi_scale);
                sub.set_vsync_hover_sampling(true);
                let dirty_handle = sub.pointer_dirty_handle();
                let hovered_handle = sub.dock_hovered_handle();
                let hit_regions_handle = self.hit_regions.clone();
                DOCK_VSYNC_HANDLES.with(|cell| {
                    *cell.borrow_mut() = Some(DockVSyncUiHandles {
                        pointer_dirty: dirty_handle,
                        dock_hovered: hovered_handle,
                        hit_regions: hit_regions_handle,
                        last_hit_rect_px: None,
                    });
                });
                let capture_handle = sub.drag_capture_handle();
                if let Some(rt) = self.runtime.as_ref().and_then(Weak::upgrade) {
                    rt.set_dock_drag_capture_handle(Some(capture_handle));
                }
                let rt_cancel = self.runtime.clone();
                sub.set_drag_cancel_hook(Some(Arc::new(
                    move |_reason: DockDragCaptureCancelReason| {
                        if let Some(rt) = rt_cancel.as_ref().and_then(Weak::upgrade) {
                            rt.clear_dock_press_snapshot();
                            rt.set_dock_drag_active(false);
                            rt.set_dock_drag_click_suppressed(false);
                            let rt_ui = Arc::clone(&rt);
                            rt.dock_handle.update(move |state, _| {
                                state.cancel_drag();
                                rt_ui.sync_dock_live_hit_snapshot(state);
                            });
                            rt.wake_dock_surface();
                        }
                    },
                )));
                let rt_disp = self.runtime.clone();
                sub.set_display_change_hook(Some(Arc::new(move |kind: DisplayChangeKind| {
                    if kind != DisplayChangeKind::SettingChangeWorkArea
                        && let Some(rt) = rt_disp.as_ref().and_then(Weak::upgrade)
                    {
                        rt.mark_display_dirty();
                        rt.schedule_multi_monitor_reconcile();
                    }
                })));
                self.pending_dpi_slot = Some(sub.pending_dpi_slot());
                self.subclass = Some(sub);
            }
            Err(err) => eprintln!("[shell-app] Dock ClickThroughSubclass failed: {err}"),
        }

        // In live mode, disable legacy WM_DROPFILES right BEFORE registering our OLE IDropTarget so
        // per-slot COPY (App) / MOVE (Trash) / NONE feedback works without DRAGDROP conflicts.
        let is_headless_mode = self
            .runtime
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|rt| rt.is_headless);
        if !is_headless_mode && let Some(rt_weak) = self.runtime.clone() {
            let _ = set_drag_accept_files(hwnd, false);
            let handler: shell_win32::DropTargetHandler = Arc::new(move |ev| {
                let Some(rt) = rt_weak.upgrade() else {
                    return DropZoneEffect::None;
                };
                match ev {
                    DropTargetEvent::DragEnter {
                        client_x_px,
                        client_y_px,
                    }
                    | DropTargetEvent::DragOver {
                        client_x_px,
                        client_y_px,
                    } => {
                        let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
                        let cx_dip = client_x_px as f32 / scale;
                        let cy_dip = client_y_px as f32 / scale;
                        let effect = match rt.hit_test_dock_slot_dip(cx_dip, cy_dip) {
                            Some(DockSlotHit::App { ref entry, .. })
                                if !is_virtual_apps_launcher_id(&entry.app_id) =>
                            {
                                DropZoneEffect::OpenApp
                            }
                            Some(DockSlotHit::RecycleBin { .. }) => DropZoneEffect::RecycleBin,
                            _ => DropZoneEffect::None,
                        };
                        rt.dock_handle.update_if(move |state, _| {
                            let target_idx = state
                                .hit_test_slot_dip(cx_dip, cy_dip)
                                .filter(|&idx| state.accepts_file_drop_at_slot(idx));
                            if state.drag_drop_hover_index != target_idx {
                                state.set_drag_drop_hover_index(target_idx);
                                true
                            } else {
                                false
                            }
                        });
                        rt.wake_dock_surface();
                        effect
                    }
                    DropTargetEvent::DragLeave => {
                        rt.dock_handle.update_if(|state, _| {
                            if state.drag_drop_hover_index.is_some() {
                                state.set_drag_drop_hover_index(None);
                                true
                            } else {
                                false
                            }
                        });
                        rt.wake_dock_surface();
                        DropZoneEffect::None
                    }
                    DropTargetEvent::Drop {
                        client_x_px,
                        client_y_px,
                        files,
                    } => {
                        if files.is_empty() {
                            rt.dock_handle.update_if(|state, _| {
                                if state.drag_drop_hover_index.is_some() {
                                    state.set_drag_drop_hover_index(None);
                                    true
                                } else {
                                    false
                                }
                            });
                            rt.wake_dock_surface();
                            return DropZoneEffect::None;
                        }
                        let scale = get_hwnd_dpi_scale(hwnd).max(0.5);
                        let cx_dip = client_x_px as f32 / scale;
                        let cy_dip = client_y_px as f32 / scale;
                        let effect = match rt.hit_test_dock_slot_dip(cx_dip, cy_dip) {
                            Some(DockSlotHit::App { ref entry, .. })
                                if !is_virtual_apps_launcher_id(&entry.app_id) =>
                            {
                                DropZoneEffect::OpenApp
                            }
                            Some(DockSlotHit::RecycleBin { .. }) => DropZoneEffect::RecycleBin,
                            _ => DropZoneEffect::None,
                        };
                        let rt_drop = Arc::clone(&rt);
                        rt.dock_handle.update(move |state, _| {
                            if state.drag_drop_hover_index.is_some() {
                                state.set_drag_drop_hover_index(None);
                            }
                            if let Some(app_id) =
                                state.hit_test_app_id_dip(cx_dip, cy_dip).map(str::to_owned)
                                && let Some(entry) = rt_drop.find_dock_entry_by_app_id(&app_id)
                            {
                                if should_trigger_drop_launch_bounce(
                                    entry.is_running,
                                    rt_drop.effective_reduce_motion(),
                                ) && let Some(slot_index) = state.find_live_app_index(&entry.app_id)
                                {
                                    rt_drop.mark_app_launch_bouncing(&entry.app_id, true);
                                    state.trigger_launch_bounce(slot_index);
                                }
                                let target_path = entry
                                    .launch_path
                                    .filter(|p| p.exists())
                                    .or(entry.exe_path);
                                let aumid = (!entry.app_id.is_empty()).then_some(entry.app_id);
                                thread::spawn(move || {
                                    if let Err(err) = open_files_with_target(
                                        target_path.as_deref(),
                                        aumid.as_deref(),
                                        &files,
                                    ) {
                                        eprintln!(
                                            "[shell-app] OLE open_files_with_target failed: {err}"
                                        );
                                    }
                                });
                            } else if state.hit_test_slot_dip(cx_dip, cy_dip)
                                == Some(state.recycle_bin_slot_index())
                            {
                                let rt_recycle = Arc::clone(&rt_drop);
                                thread::spawn(move || {
                                    if let Err(err) = recycle_files(&files) {
                                        eprintln!("[shell-app] OLE recycle_files failed: {err}");
                                    }
                                    rt_recycle.refresh_recycle_bin_with_followup();
                                });
                            }
                        });
                        rt.wake_dock_surface();
                        effect
                    }
                }
            });
            match OleDropTargetGuard::register(hwnd, handler) {
                Ok(guard) => self.ole_drop_guard = Some(guard),
                Err(err) => {
                    eprintln!(
                        "[shell-app] OleDropTargetGuard::register failed (restoring WM_DROPFILES): {err}"
                    );
                    let _ = set_drag_accept_files(hwnd, true);
                }
            }
        }

        // Attach DirectComposition HostBackdrop (`BackdropStyle::dock_and_menubar()`) underneath UI
        // and lock its root ContainerVisual clip strictly to `[0, w] x [0, h]` (0 px below bottom).
        match HostBackdropController::attach_with_style(hwnd, BackdropStyle::dock_and_menubar()) {
            Ok(mut controller) => {
                if !controller.uses_effect_brush() {
                    eprintln!(
                        "[shell-app] warning: Dock HostBackdrop fell back to raw HostBackdropBrush (no D2D1 effect)"
                    );
                }
                let _ = controller.set_bounds_clip_px(
                    self.window_size_px.0 as f32,
                    self.window_size_px.1 as f32,
                );
                self.backdrop = Some(controller);
            }
            Err(err) => eprintln!("[shell-app] Dock HostBackdropController failed: {err}"),
        }

        let initial_bounds = self.latest_bounds.unwrap_or_else(|| {
            let app_count = self
                .runtime
                .as_ref()
                .and_then(Weak::upgrade)
                .and_then(|rt| rt.dock_entries.read().ok().map(|g| g.len()))
                .unwrap_or(4);
            let metrics = layout.dock_scale_metrics();
            compute_dock_pill_bounds_for_layout_with_metrics(
                layout.dock_size_dip.0,
                layout.dock_size_dip.1,
                app_count,
                &layout.dock_layout_config,
                &metrics,
            )
        });
        self.apply_bounds(initial_bounds);
    }
}

/// Shared macOS Dock app-icon click executor used by both the primary Dock and floating
/// multi-monitor secondary Docks (routes virtual `rune:apps` to the monitor-aware Apps Launcher,
/// dismisses any open Window Fan, and dispatches Genie minimize/restore or `decide_dock_click`).
#[allow(clippy::too_many_lines)]
pub(crate) fn execute_dock_app_click(
    app_id: &str,
    trigger_monitor: Option<MonitorMetrics>,
    rt_click: &Arc<ShellRuntime>,
    pop_for_dock_click: &Arc<Mutex<PopoverController>>,
    dock_handle: &rune::AppHandle<DockState>,
    wake_surface: &dyn Fn(),
) {
    rt_click.dismiss_window_fan_visit();
    // A Dock click closes the menu the previous tray owner may still be showing (Steam / CEF
    // custom menus do not observe `WM_ACTIVATE`).
    cancel_previous_tray_menu_owner();
    if rt_click.take_dock_long_press_consumed()
        || rt_click.is_dock_drag_active()
        || rt_click.take_dock_drag_click_suppressed()
    {
        rt_click.clear_dock_press_snapshot();
        dock_handle.update(|state, _| {
            let _ = state.take_suppressed_click();
        });
        return;
    }
    let press_snapshot = rt_click.take_dock_press_snapshot();
    if let Ok(mut ctrl) = pop_for_dock_click.lock() {
        ctrl.close(rt_click);
    }
    if is_virtual_apps_launcher_id(app_id) {
        rt_click.toggle_apps_launcher(trigger_monitor);
        return;
    }
    // Hardware micro-switch bounce (< 45 ms on the same icon) never reaches the Genie FSM.
    if !shell_win32::global_genie_click_bounce_filter_accept(app_id, Instant::now()) {
        return;
    }
    let mods_raw = current_pointer_modifiers();
    let win_down = unsafe {
        GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0 || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
    };
    let shift_down =
        mods_raw.shift || unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) < 0 };
    let modifiers = DockModifiers {
        alt: mods_raw.alt,
        ctrl: mods_raw.ctrl,
        win: win_down,
        shift: shift_down,
    };
    // Shift + Left Click explicitly requests a fresh instance (multi-instance escape hatch),
    // skipping Genie minimize/restore and Single-Instance Reuse wake checks.
    if modifiers.shift && !modifiers.ctrl && !modifiers.win && !modifiers.alt {
        let entry_opt = rt_click.find_dock_entry_by_app_id(app_id);
        let (title, exe_path, launch_path, is_running) = match entry_opt {
            Some(ref e) => (
                e.title.clone(),
                e.exe_path.clone(),
                e.launch_path.clone(),
                e.is_running,
            ),
            None => (app_id.to_string(), None, None, false),
        };
        let target = crate::os_services::AppTargetSpec {
            app_id: app_id.to_string(),
            title,
            exe_path,
            launch_path,
            ..Default::default()
        };
        if !is_running && !rt_click.effective_reduce_motion() {
            let bounce_id = app_id.to_string();
            rt_click.mark_app_launch_bouncing(&bounce_id, true);
            dock_handle.update(move |state, _| {
                if let Some(live_idx) = state.find_live_app_index(&bounce_id) {
                    state.trigger_launch_bounce(live_idx);
                }
            });
            wake_surface();
        }
        crate::os_services::launch_new_instance_async("Dock-ShiftClick", target);
        return;
    }
    // Genie FSM FIRST: a live session for any window of this app is reversed in place without
    // consulting the lagging IsIconic / GetForegroundWindow (which already flipped the instant the
    // previous SC_RESTORE was posted). Only an Idle HWND falls through to the Win32 PointerDown
    // snapshot decision below.
    if !rt_click.are_window_animations_disabled() {
        let hwnds = rt_click.dock_app_hwnds(app_id);
        if let Some(&primary) = hwnds.first() {
            let cfg = rt_click.current_motion_config();
            let intent = shell_win32::resolve_dock_click_genie_intent(
                shell_win32::global_genie_registry(),
                &hwnds,
                Duration::from_millis(u64::from(cfg.measured.minimize_genie_ms)),
                Duration::from_millis(u64::from(cfg.measured.unminimize_genie_ms)),
                Some(rt_click.dock_slot_screen_rect_px(Some(app_id), primary)),
            );
            if let Some(flip) = intent.flip() {
                // Dock indicator bookkeeping mirrors the new logical target.
                if flip.new_target == shell_win32::GenieTarget::Minimized {
                    rt_click.set_last_dock_activated_app(None);
                    rt_click.mark_dock_app_inactive(app_id);
                } else {
                    rt_click.set_last_dock_activated_app(Some(app_id));
                }
                return;
            }
        }
    }
    let Some((_slot_idx, input)) = rt_click.build_dock_click_input_with_press_snapshot(
        app_id,
        modifiers,
        press_snapshot.as_ref(),
    ) else {
        return;
    };
    let action = decide_dock_click(&input);
    if matches!(
        action,
        DockClickAction::LaunchApp { .. } | DockClickAction::ReopenEmptyRunningApp { .. }
    ) {
        let entry_opt = rt_click.find_dock_entry_by_app_id(&input.app_id);
        let title = entry_opt
            .as_ref()
            .map(|e| e.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| input.app_id.clone());
        let target = crate::os_services::AppTargetSpec {
            app_id: input.app_id.clone(),
            title,
            exe_path: input.exe_path.clone(),
            launch_path: input.launch_path.clone(),
            ..Default::default()
        };
        let on_cold_launch = (input.launch_anim_enabled && !input.is_foreground_app).then(|| {
            let rt_cold = Arc::clone(rt_click);
            let dh_cold = dock_handle.clone();
            let id_cold = input.app_id.clone();
            let cb: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
                rt_cold.mark_app_launch_bouncing(&id_cold, true);
                let id_ui = id_cold.clone();
                dh_cold.update(move |state, _| {
                    if let Some(live_idx) = state.find_live_app_index(&id_ui) {
                        state.trigger_launch_bounce(live_idx);
                    }
                });
                rt_cold.wake_dock_surface();
            });
            cb
        });
        crate::os_services::activate_or_launch_from_runtime(
            "Dock",
            Arc::clone(rt_click),
            target,
            false,
            on_cold_launch,
        );
        return;
    }
    let mut pre_hide_hwnds: Vec<isize> = Vec::new();
    let animations_disabled = rt_click.are_window_animations_disabled();
    let genie_client = if animations_disabled {
        None
    } else {
        rt_click.genie_client()
    };
    let dock_hwnd = rt_click.dock_hwnd();
    let relaunch_path = input.effective_launch_path().map(std::path::Path::to_path_buf);
    if let Some(ref client) = genie_client {
        match &action {
            DockClickAction::MinimizeForegroundApp {
                primary_hwnd,
                all_hwnds,
            } if *primary_hwnd != 0 => {
                rt_click.set_last_dock_activated_app(None);
                rt_click.mark_dock_app_inactive(&input.app_id);
                let p_hwnd = *primary_hwnd;
                let hwnds = all_hwnds.clone();
                let icon_rect = rt_click.dock_slot_screen_rect_px(Some(&input.app_id), p_hwnd);
                let duration_ms = rt_click.current_motion_config().measured.minimize_genie_ms;
                let client_min = client.clone();
                crate::os_services::thread_pool::submit_mta(move || {
                    if client_min.are_animations_disabled() {
                        let _suppress = MinAnimateSuppressor::suppress();
                        minimize_hwnd_group_direct(p_hwnd, &hwnds);
                        return;
                    }
                    let snap = capture_window_bgra(p_hwnd);
                    client_min.minimize_explicit(
                        p_hwnd,
                        hwnds,
                        snap,
                        icon_rect,
                        dock_hwnd,
                        duration_ms,
                        false,
                    );
                });
                return;
            }
            DockClickAction::RestoreMostRecentlyMinimized { hwnd } => {
                rt_click.set_last_dock_activated_app(Some(&input.app_id));
                let icon_rect = rt_click.dock_slot_screen_rect_px(Some(&input.app_id), *hwnd);
                let duration_ms = rt_click
                    .current_motion_config()
                    .measured
                    .unminimize_genie_ms;
                client.restore(
                    *hwnd,
                    relaunch_path,
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                    false,
                );
                return;
            }
            DockClickAction::ActivateAppPreservingZOrder {
                unhide_hwnds,
                z_order_back_to_front,
                focus_hwnd,
            } if !unhide_hwnds.is_empty() => {
                rt_click.set_last_dock_activated_app(Some(&input.app_id));
                let icon_rect = rt_click.dock_slot_screen_rect_px(Some(&input.app_id), *focus_hwnd);
                let duration_ms = rt_click
                    .current_motion_config()
                    .measured
                    .unminimize_genie_ms;
                client.unhide_and_focus(
                    *focus_hwnd,
                    unhide_hwnds.clone(),
                    z_order_back_to_front.clone(),
                    icon_rect,
                    dock_hwnd,
                    duration_ms,
                    false,
                );
                return;
            }
            DockClickAction::ActivateAppPreservingZOrder { .. } => {
                rt_click.set_last_dock_activated_app(Some(&input.app_id));
            }
            DockClickAction::HideForegroundAndSwitchPrevious { hide_hwnds, .. } => {
                pre_hide_hwnds.extend_from_slice(hide_hwnds);
            }
            DockClickAction::SingleAppFocus { hide_others, .. } => {
                for (_, hwnds) in hide_others {
                    pre_hide_hwnds.extend_from_slice(hwnds);
                }
            }
            _ => {}
        }
    } else {
        // 100% physical bypass path (window animations disabled or Genie inactive):
        // ZERO Genie overlay, ZERO thumbnail capture, ZERO WS_EX_LAYERED/SetLayeredWindowAttributes.
        match &action {
            DockClickAction::MinimizeForegroundApp {
                primary_hwnd,
                all_hwnds,
            } if *primary_hwnd != 0 => {
                rt_click.set_last_dock_activated_app(None);
                rt_click.mark_dock_app_inactive(&input.app_id);
                let p_hwnd = *primary_hwnd;
                let hwnds = all_hwnds.clone();
                crate::os_services::thread_pool::submit_mta(move || {
                    let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
                    minimize_hwnd_group_direct(p_hwnd, &hwnds);
                });
                return;
            }
            DockClickAction::RestoreMostRecentlyMinimized { .. }
            | DockClickAction::ActivateAppPreservingZOrder { .. } => {
                rt_click.set_last_dock_activated_app(Some(&input.app_id));
            }
            _ => {}
        }
    }
    let non_genie_restore_hwnd = match action {
        DockClickAction::RestoreMostRecentlyMinimized { hwnd } => Some(hwnd),
        _ => None,
    };
    thread::spawn(move || {
        if !animations_disabled
            && let Some(ref client) = genie_client
        {
            for h in pre_hide_hwnds {
                if let Some(snap) = capture_window_bgra(h) {
                    client.cache_pre_capture(h, snap);
                }
            }
        }
        if let Some(hwnd) = non_genie_restore_hwnd {
            let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
            if let Err(err) = restore_or_reopen_hwnd(hwnd, relaunch_path.as_deref()) {
                eprintln!("[shell-app] restore_or_reopen_hwnd failed: {err}");
            }
            return;
        }
        let _suppress = animations_disabled.then(MinAnimateSuppressor::suppress);
        let mut ops = Win32WindowActionOps;
        if let Err(err) = execute_dock_click(&mut ops, &input) {
            eprintln!("[shell-app] execute_dock_click failed: {err}");
        }
    });
}

/// Handles a middle-button (scroll-wheel) press on a Dock icon: enforces the `300 ms` debounce
/// guard and spawns a fresh application instance without hiding or toggling existing windows.
pub(crate) fn execute_dock_app_middle_click(
    app_id: &str,
    rt_click: &Arc<ShellRuntime>,
    pop_for_dock_click: &Arc<Mutex<PopoverController>>,
    dock_handle: &rune::AppHandle<DockState>,
    wake_surface: &dyn Fn(),
) {
    rt_click.dismiss_window_fan_visit();
    cancel_previous_tray_menu_owner();
    if rt_click.is_dock_drag_active() || is_virtual_apps_launcher_id(app_id) {
        return;
    }
    if let Ok(mut ctrl) = pop_for_dock_click.lock() {
        ctrl.close(rt_click);
    }

    let entry_opt = rt_click.find_dock_entry_by_app_id(app_id);
    let (title, exe_path, launch_path, is_running, is_bg_resident) = match entry_opt {
        Some(ref e) => (
            e.title.clone(),
            e.exe_path.clone(),
            e.launch_path.clone(),
            e.is_running,
            rt_click.is_entry_background_tray_resident(e),
        ),
        None => (app_id.to_string(), None, None, false, false),
    };
    let target = crate::os_services::AppTargetSpec::from_dock_fields(
        app_id.to_string(),
        title,
        exe_path,
        launch_path,
        None,
    );
    let keys = crate::os_services::target_lookup_keys(&target);
    if !rt_click.accept_middle_click_for_app(&keys, Instant::now()) {
        return;
    }
    if !is_running && !is_bg_resident && !rt_click.effective_reduce_motion() {
        let bounce_id = app_id.to_string();
        rt_click.mark_app_launch_bouncing(&bounce_id, true);
        dock_handle.update(move |state, _| {
            if let Some(live_idx) = state.find_live_app_index(&bounce_id) {
                state.trigger_launch_bounce(live_idx);
            }
        });
        wake_surface();
    }
    crate::os_services::launch_new_instance_async("Dock-MiddleClick", target);
}

/// Computes the `0.5` physical-pixel inset [`BackdropRegion`] for a Dock pill clipped strictly
/// within `[0.0 .. window_h_dip]` so neither DirectComposition `HostBackdrop` nor Rune's DX12
/// swapchain can EVER protrude `1 px` below `mon.rc_monitor.bottom` during retraction.
#[inline]
pub(crate) fn dock_backdrop_region(
    bounds: DockBoundsDip,
    window_h_dip: f32,
    dpi_scale: f32,
) -> Option<BackdropRegion> {
    let scale = if dpi_scale.is_finite() && dpi_scale > 0.0 {
        dpi_scale
    } else {
        1.0
    };
    let inset_dip = 1.0 / scale;
    let max_y = if window_h_dip.is_finite() && window_h_dip > 0.0 {
        window_h_dip
    } else {
        bounds.y + bounds.height
    };
    let top = bounds.y + inset_dip;
    let bottom = (bounds.y + bounds.height - inset_dip).min(max_y);
    let visible_h = bottom - top;
    let visible_w = bounds.width - 2.0 * inset_dip;
    if visible_w <= 1.0 || visible_h <= 1.0 {
        return None;
    }
    let radius = (bounds.radius - inset_dip).max(0.0).min(visible_h * 0.5);
    Some(BackdropRegion::new(
        bounds.x + inset_dip,
        top,
        visible_w,
        visible_h,
        radius,
    ))
}

/// Keeps any open `PopoverWindow` strictly above Dock windows in `HWND_TOPMOST` Z-order after
/// Dock layout reconfigurations or auto-hide peek reveals.
#[inline]
pub(crate) fn keep_open_popover_above_dock(runtime: &ShellRuntime) {
    if runtime.is_popover_open() {
        let pop_hwnd = runtime.popover_hwnd();
        if pop_hwnd != 0 {
            let _ = ensure_shell_overlay_topmost(pop_hwnd);
        }
    }
}

